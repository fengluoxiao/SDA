//! Per-object convolution; shares measured assets with the speaker renderer.
use crate::{
    convolution::{DEFAULT_PARTITION, StereoPartitionedConvolver},
    hrtf::NativeHrtfSet,
    vbap,
};
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

type Route = (
    vbap::LayoutId,
    [f32; vbap::MAX_BUS_COUNT],
    [f32; vbap::MAX_BUS_COUNT],
    u32,
);
type FilterBank = Vec<[Arc<crate::convolution::PreparedStereoFilter>; 2]>;

const LARGE_SCENE_OBJECTS: usize = 64;
const ORDINARY_OBJECT_WORKERS: usize = 4;
// A dense ADM render still needs a real-time output callback, the render
// coordinator, and often a desktop/video encoder. Filling every logical CPU
// with Rayon workers creates a barrier-latency spike exactly when those
// threads need to run. Four workers matches the physical-core budget of the
// supported Windows host while keeping the remaining logical CPUs available
// for the non-convolution real-time work.
const LARGE_SCENE_OBJECT_WORKERS: usize = 4;

fn large_scene_worker_cap() -> usize {
    if (cfg!(target_os = "ios") || crate::realtime::android_audio_policy()) { return 2; }
    #[cfg(test)]
    if let Ok(value) = std::env::var("SDA_TEST_OBJECT_WORKERS") {
        if let Ok(value) = value.parse::<usize>() {
            return value.clamp(1, LARGE_SCENE_OBJECT_WORKERS);
        }
    }
    LARGE_SCENE_OBJECT_WORKERS
}

pub(super) fn workers() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let available = if crate::realtime::android_audio_policy() { crate::cpu_budget::available() }
            else { std::thread::available_parallelism().map_or(1,usize::from) };
        let count = available.clamp(1, large_scene_worker_cap());
        if count == 1 {
            return None;
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(count)
            .thread_name(|id| format!("sda-object-hrtf-{id}"))
            .start_handler(|_| crate::realtime::promote_current_thread())
            .build()
            .ok()
    })
    .as_ref()
}

pub(super) fn worker_count_for_sources(source_count: usize) -> usize {
    let available = if crate::realtime::android_audio_policy() { crate::cpu_budget::available() }
        else { std::thread::available_parallelism().map_or(1,usize::from) };
    worker_count_for_sources_with_available(source_count, available)
}

fn worker_count_for_sources_with_available(source_count: usize, available: usize) -> usize {
    if cfg!(target_os = "ios") {
        return ios_worker_count(source_count, available);
    }
    if crate::realtime::android_audio_policy() { return android_worker_count(source_count, available); }
    if source_count >= LARGE_SCENE_OBJECTS {
        // Dense ADM convolvers are independent, but their end-of-block join is
        // deadline-sensitive. Keep a core budget for audio callbacks and the
        // host UI/remote encoder instead of occupying every logical processor.
        available.clamp(1, large_scene_worker_cap())
    } else {
        available
            .saturating_sub(2)
            .clamp(1, ORDINARY_OBJECT_WORKERS)
    }
}

pub(super) fn android_worker_count(source_count: usize, available: usize) -> usize {
    if source_count < 8 { 1 } else { available.clamp(1, 3) }
}

fn ios_worker_count(source_count: usize, available: usize) -> usize {
    // Small scenes avoid a pool handoff; larger scenes leave CPU capacity for
    // the coordinator, audio callback and competing foreground app animation.
    if source_count < 8 { 1 } else { available.clamp(1, 2) }
}

#[cfg(test)]
mod worker_policy_tests {
    use super::worker_count_for_sources_with_available;
    #[test]
    fn android_reserves_capacity_on_qualcomm_and_mediatek_core_counts() {
        for cores in [1,2,4,6,8,10] {
            assert_eq!(super::android_worker_count(7,cores),1);
            assert_eq!(super::android_worker_count(16,cores),cores.min(3));
            assert_eq!(super::android_worker_count(128,cores),cores.min(3));
        }
    }
    #[test]
    fn ios_small_scenes_inline_and_large_scenes_bound_parallelism() {
        assert_eq!(super::ios_worker_count(2, 6), 1);
        assert_eq!(super::ios_worker_count(7, 6), 1);
        assert_eq!(super::ios_worker_count(13, 6), 2);
        assert_eq!(super::ios_worker_count(109, 6), 2);
        assert_eq!(super::ios_worker_count(109, 1), 1);
    }

    #[test]
    fn large_object_scenes_reserve_host_capacity_without_changing_ordinary_scenes() {
        let expected = if (cfg!(target_os = "ios") || crate::realtime::android_audio_policy()) { 2 } else { 4 };
        let ordinary = if crate::realtime::android_audio_policy() { 3 } else { expected };
        assert_eq!(worker_count_for_sources_with_available(16, 8), ordinary);
        let dense=if crate::realtime::android_audio_policy(){3}else{expected};
        assert_eq!(worker_count_for_sources_with_available(109, 8), dense);
        assert_eq!(worker_count_for_sources_with_available(109, 4), dense);
    }
}

fn prepare_bank(
    set: &mut NativeHrtfSet,
    solver: &vbap::VbapSolver,
    wet: f32,
) -> Result<FilterBank, String> {
    let _perf = crate::performance::span(
        "hrtf.bank_prepare",
        solver.layout().as_str(),
        vbap::speakers(solver.layout()).len() as u64,
    );
    vbap::speakers(solver.layout())
        .iter()
        .map(|speaker| {
            Ok([
                set.prepared_focus_speaker(
                    speaker.name,
                    solver.layout().as_str(),
                    speaker.azimuth as f64,
                    speaker.elevation as f64,
                    wet,
                    false,
                )?,
                set.prepared_focus_speaker(
                    speaker.name,
                    solver.layout().as_str(),
                    speaker.azimuth as f64,
                    speaker.elevation as f64,
                    wet,
                    true,
                )?,
            ])
        })
        .collect()
}

/// Populate the exact legacy/near-reference banks while configuring the room,
/// before the first audible object needs them on the render deadline.
pub(super) fn warm_banks(
    set: &mut NativeHrtfSet,
    solver: &vbap::VbapSolver,
    wet: f32,
) -> Result<(), String> {
    prepare_bank(set, solver, wet)?;
    prepare_bank(set, solver, 0.0)?;
    for speaker in vbap::speakers(solver.layout()) {
        for background in [false, true] {
            set.prepared_reflection_speaker(
                speaker.name, solver.layout().as_str(),
                speaker.azimuth as f64, speaker.elevation as f64,
                wet, background,
            )?;
        }
    }
    Ok(())
}

// A pair of long room filters can cost more than many short HRTFs. Keep
// small dry scenes inline, but share independent long-tail work before the
// next audio deadline. Silent histories do not justify a pool handoff.
fn parallel_finish_workload(active_sources: usize, partitions: usize) -> bool {
    active_sources >= 16 || (active_sources >= 2 && partitions >= 32)
}

pub(super) fn finish_sources<'a>(
    sources: impl Iterator<Item = &'a mut DirectSource>,
    set: &mut NativeHrtfSet,
    solver: &vbap::VbapSolver,
    wet: f32,
) -> Result<(), String> {
    let mut sources: Vec<_> = sources.collect();
    let prepare = |source: &mut &mut DirectSource| -> Result<(), String> {
        if source.needs_processing() {
            let route = source.pending_route.or(source.idle_route).or(source.route);
            let changed = source.direction != source.applied_direction;
            if (changed || source.pending_route.is_some() || source.idle_route.is_some())
                && (source.direction.is_some() || source.applied_direction.is_some())
            {
                if let Some((layout, gains, amounts, _)) = route {
                    source.direction_filter = if let Some(direction) = source.direction {
                        let (left, right) =
                            set.directional_dry(direction, layout, gains, amounts)?;
                        Some(source.convolver.prepare_pair(&left, &right))
                    } else {
                        None
                    };
                    source.applied_direction = source.direction;
                    source.pending_route = route;
                    if let Some(reference) = &mut source.near_reference {
                        reference.override_filter = source.direction_filter.clone();
                        reference.override_dirty = true;
                    }
                }
            }
        }
        Ok(())
    };
    let worker_count = worker_count_for_sources(sources.len());
    if (cfg!(target_os = "ios") || crate::realtime::android_audio_policy()) {
        crate::audio_executor::run(&mut sources, prepare)?;
    } else if let Some(pool) = workers().filter(|_| sources.len() >= 8 && worker_count > 1) {
        let chunk = sources.len().div_ceil(worker_count);
        pool.install(|| {
            sources
                .par_chunks_mut(chunk)
                .try_for_each(|sources| sources.iter_mut().try_for_each(prepare))
        })?;
    } else {
        sources.iter_mut().try_for_each(prepare)?;
    }
    // A separate dry reference lets the correction modify direct sound only.
    // Full BRIR + (corrected dry - dry) retains the original room residual.
    for source in &mut sources {
        let route = source.pending_route.or(source.idle_route).or(source.route);
        if let Some(reference) = &mut source.near_reference {
            if crate::performance::enabled() && reference.perf_id.is_empty() {
                reference.perf_id = format!("{}:near-reference", source.perf_id);
            }
            reference.input = source.input;
            if reference.route.is_none() {
                reference.override_filter = source.direction_filter.clone();
            }
            if let Some((layout, gains, amounts, _)) = route {
                reference.schedule_focus(layout, 0.0, gains, amounts);
                if reference.override_dirty {
                    reference.pending_route = Some((layout, gains, amounts, 0.0_f32.to_bits()));
                    reference.override_dirty = false;
                }
            }
        }
    }
    let references: Vec<_> = sources
        .iter_mut()
        .filter_map(|source| source.near_reference.as_deref_mut())
        .collect();
    if !references.is_empty() {
        finish_sources(references.into_iter(), set, solver, 0.0)?;
    }
    let bank = if sources.iter().any(|source| {
        source.needs_processing() && (source.pending_route.is_some() || source.idle_route.is_some())
    }) {
        prepare_bank(set, solver, wet).map(Some)
    } else {
        Ok(None)
    };
    let residual_bank = if sources
        .iter()
        .any(|s| s.direction_filter.is_some() && s.pending_route.is_some())
    {
        Some(
            vbap::speakers(solver.layout())
                .iter()
                .map(|s| {
                    Ok([
                        set.prepared_reflection_speaker(
                            s.name,
                            solver.layout().as_str(),
                            s.azimuth as f64,
                            s.elevation as f64,
                            wet,
                            false,
                        )?,
                        set.prepared_reflection_speaker(
                            s.name,
                            solver.layout().as_str(),
                            s.azimuth as f64,
                            s.elevation as f64,
                            wet,
                            true,
                        )?,
                    ])
                })
                .collect::<Result<FilterBank, String>>()?,
        )
    } else {
        None
    };
    let finish = |source: &mut &mut DirectSource| {
        let _perf = crate::performance::span(
            "hrtf.object.legacy",
            &source.perf_id,
            DEFAULT_PARTITION as u64,
        );
        if !source.needs_processing() {
            if let Some(route) = source.pending_route.take() {
                source.idle_route = Some(route);
            }
        } else if let Ok(Some(bank)) = &bank {
            if let Some(route) = source.idle_route.take() {
                // No history remains, but the last silent block's direction
                // still defines the starting filter of an audible crossfade.
                source.route = None;
                source.update_from_bank(bank, residual_bank.as_ref(), route);
            }
            if let Some(route) = source.pending_route.take() {
                source.update_from_bank(bank, residual_bank.as_ref(), route);
            }
        }
        source.finish_block();
    };
    let worker_count = worker_count_for_sources(sources.len());
    let (active_sources, partitions) = sources.iter()
        .filter(|source| source.needs_processing())
        .fold((0, 0), |(count, parts), source| {
            (count + 1, parts + source.convolver.spectral_shape().0)
        });
    if (cfg!(target_os = "ios") || crate::realtime::android_audio_policy()) {
        crate::audio_executor::run(&mut sources, |source| -> Result<(), String> { finish(source); Ok(()) })?;
    } else if let Some(pool) = workers().filter(|_| {
        worker_count > 1 && parallel_finish_workload(active_sources, partitions)
    }) {
        // Independent histories stay with their sources; summation order in
        // the engine is unchanged. Join before publishing the next PCM block.
        let chunk = sources.len().div_ceil(worker_count);
        pool.install(|| {
            sources
                .par_chunks_mut(chunk)
                .for_each(|sources| sources.iter_mut().for_each(finish))
        });
    } else {
        sources.iter_mut().for_each(finish);
    }
    bank.map(|_| ())
}

pub(super) struct DirectSource {
    pub perf_id: String,
    convolver: StereoPartitionedConvolver,
    route: Option<Route>,
    pending_route: Option<Route>,
    idle_route: Option<Route>,
    pub input: [f32; DEFAULT_PARTITION],
    pub near_targets: [crate::near_field::Target; DEFAULT_PARTITION],
    /// Per-ear occlusion amounts for the current block (1 = open), fed by the
    /// engine's pairwise pass; applied to the binaural output next to near-field.
    pub occlusion_targets: [f32; 2],
    occlusion: crate::occlusion::Shadow,
    near_filter: crate::near_field::Filter,
    pub near_reference: Option<Box<DirectSource>>,
    pub direction: Option<crate::directional::Direction>,
    applied_direction: Option<crate::directional::Direction>,
    direction_filter: Option<crate::convolution::PreparedStereoFilter>,
    override_filter: Option<crate::convolution::PreparedStereoFilter>,
    override_dirty: bool,
    pub left: [f32; DEFAULT_PARTITION],
    pub right: [f32; DEFAULT_PARTITION],
}

/// Fully prepared cue-filter replacement for one direct source. Building this
/// value may populate the candidate HRTF set, but it cannot mutate the active
/// convolver. Applying it is therefore infallible and preserves source history.
pub(crate) struct PreparedCueRefresh {
    route: Route,
    bank: FilterBank,
    residual_bank: FilterBank,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus_renderer;

    #[test]
    fn long_room_work_is_shared_without_dispatching_small_or_silent_scenes() {
        assert!(!parallel_finish_workload(0, 128));
        assert!(!parallel_finish_workload(1, 128));
        assert!(!parallel_finish_workload(2, 4));
        assert!(!parallel_finish_workload(2, 31));
        assert!(parallel_finish_workload(2, 32));
        assert!(parallel_finish_workload(16, 16));
    }

    #[test]
    fn two_long_room_sources_match_serial_during_motion_and_tail_drain() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        let speakers = vbap::speakers(solver.layout()).iter().map(|s| {
            let mut left = vec![0.0; 32768];
            let mut right = left.clone();
            left[128] = 0.5;
            right[135] = 0.3;
            let mut room_left = left.clone();
            let mut room_right = right.clone();
            room_left[24000] = 0.1;
            room_right[24007] = 0.05;
            crate::cinema::RoomSpeaker {
                name: s.name.into(), azimuth: s.azimuth, elevation: s.elevation,
                onset_sample: 128, direct_left: left, direct_right: right,
                room_left, room_right,
            }
        }).collect();
        set.configure_cinema(crate::cinema::Settings { enabled: true, ..Default::default() },
            Some(Arc::new(crate::cinema::RoomProfile {
                version: 1, name: "Long room scheduling regression".into(),
                source: "Synthetic test".into(), layout: "7.1.4".into(),
                license: "Test".into(), measurement: "dummy-head".into(), simulation: None,
                sample_rate: 48000, speakers,
            })));
        let mut actual: Vec<_> = (0..2).map(|_| DirectSource::new(&set, 0.04).unwrap()).collect();
        let mut expected: Vec<_> = (0..2).map(|_| DirectSource::new(&set, 0.04).unwrap()).collect();
        let mut late_tail = false;
        for block in 0..70 {
            for (id, (a, b)) in actual.iter_mut().zip(&mut expected).enumerate() {
                let phase = (block + id) as f32 * 0.03;
                let gains = bus_renderer::route(&solver, [phase.cos()*0.7, phase.sin()*0.7, 0.4], None, 0.3);
                let amounts = [if block < 8 {0.0} else {0.5}; vbap::MAX_BUS_COUNT];
                a.schedule_focus(solver.layout(), 0.04, gains, amounts);
                b.update_focus(&mut set, &solver, 0.04, gains, amounts).unwrap();
                let input = std::array::from_fn(|i| if block < 8 || block == 45 {
                    ((block * DEFAULT_PARTITION + i + id) as f32 * 0.17).sin() * 0.01
                } else { 0.0 });
                a.input = input; b.input = input; b.finish_block();
            }
            if block == 0 {
                assert!(parallel_finish_workload(actual.len(), actual.iter().map(|s| s.convolver.spectral_shape().0).sum()));
            }
            finish_sources(actual.iter_mut(), &mut set, &solver, 0.04).unwrap();
            for (a, b) in actual.iter().zip(&expected) {
                assert_eq!(a.left, b.left, "left block={block}");
                assert_eq!(a.right, b.right, "right block={block}");
                if (23..32).contains(&block) && a.left.iter().any(|v| v.abs() > 1e-6) { late_tail = true; }
            }
        }
        assert!(late_tail, "late room tail must remain audible");
    }

    #[test]
    fn near_field_corrects_direct_but_preserves_room_reflections() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Stereo2_0);
        let speakers = vbap::speakers(solver.layout())
            .iter()
            .map(|s| {
                let mut left = vec![0.0; 16384];
                let mut right = left.clone();
                left[128] = 0.5;
                right[135] = 0.3;
                let mut room_left = left.clone();
                let mut room_right = right.clone();
                room_left[12000] = 0.1;
                room_right[12007] = 0.05;
                crate::cinema::RoomSpeaker {
                    name: s.name.into(),
                    azimuth: s.azimuth,
                    elevation: s.elevation,
                    onset_sample: 128,
                    direct_left: left,
                    direct_right: right,
                    room_left,
                    room_right,
                }
            })
            .collect();
        set.configure_cinema(
            crate::cinema::Settings {
                enabled: true,
                ..Default::default()
            },
            Some(Arc::new(crate::cinema::RoomProfile {
                version: 1,
                name: "Near-field regression".into(),
                source: "Synthetic test".into(),
                license: "Test".into(),
                measurement: "dummy-head".into(),
                sample_rate: 48000,
                layout: "2.0".into(),
                speakers,
                simulation: None,
            })),
        );
        for directional in [false, true] {
            let mut original = DirectSource::new(&set, 0.04).unwrap();
            let mut near = DirectSource::new(&set, 0.04).unwrap();
            near.near_reference = Some(Box::new(DirectSource::new(&set, 0.0).unwrap()));
            if directional {
                near.direction = Some(crate::directional::Direction { perceptual_width: false,
                    diffuse: 0.0,
                    horizontal_only: false,
                    position: [0.7, -0.4, 0.3],
                    head: None,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                });
            }
            let mut gains = [0.0; vbap::MAX_BUS_COUNT];
            gains[0] = 1.0;
            let mut direct_changed = false;
            let mut reflection_found = false;
            for block in 0..80 {
                for source in [&mut original, &mut near] {
                    source.schedule_focus(solver.layout(), 0.04, gains, [0.0; vbap::MAX_BUS_COUNT]);
                    source.input.fill(0.0);
                    if block == 20 {
                        source.input[0] = 0.1;
                    }
                }
                near.near_targets
                    .fill(crate::near_field::Target::from_gains([1.3, 0.6]));
                finish_sources(
                    [&mut original, &mut near].into_iter(),
                    &mut set,
                    &solver,
                    0.04,
                )
                .unwrap();
                for i in 0..DEFAULT_PARTITION {
                    let at = block * DEFAULT_PARTITION + i;
                    let difference = (near.left[i] - original.left[i]).abs()
                        + (near.right[i] - original.right[i]).abs();
                    if at < 20 * DEFAULT_PARTITION + 4000 && difference > 0.001 {
                        direct_changed = true;
                    }
                    if at > 20 * DEFAULT_PARTITION + 4000 {
                        assert!(
                            difference < 1e-7,
                            "reflection changed at {at}: {difference}"
                        );
                        if original.left[i].abs() > 0.001 {
                            reflection_found = true;
                        }
                    }
                }
            }
            assert!(direct_changed);
            assert!(reflection_found);
        }
    }

    #[test]
    #[ignore = "offline performance measurement"]
    fn benchmark_adm_direct_objects() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        let mut sources: Vec<_> = (0..108)
            .map(|_| DirectSource::new(&set, 0.04).unwrap())
            .collect();
        for moving in [false, true] {
            let mut routing = std::time::Duration::ZERO;
            let mut convolution = std::time::Duration::ZERO;
            let mut checksum = 0.0_f64;
            for block in 0..220 {
                let start = std::time::Instant::now();
                for (id, source) in sources.iter_mut().enumerate() {
                    let phase = id as f32 * 0.17 + if moving { block as f32 * 0.01 } else { 0.0 };
                    let gains = bus_renderer::route(
                        &solver,
                        [phase.cos() * 0.7, phase.sin() * 0.7, 0.4],
                        None,
                        0.3,
                    );
                    source.schedule_focus(solver.layout(), 0.04, gains, [0.0; vbap::MAX_BUS_COUNT]);
                    source.input = std::array::from_fn(|i| {
                        ((block * DEFAULT_PARTITION + i + id) as f32 * 0.13).sin() * 0.01
                    });
                }
                if block >= 20 {
                    routing += start.elapsed();
                }
                let start = std::time::Instant::now();
                finish_sources(sources.iter_mut(), &mut set, &solver, 0.04).unwrap();
                if block >= 20 {
                    convolution += start.elapsed();
                }
                for source in &sources {
                    checksum += source
                        .left
                        .iter()
                        .chain(&source.right)
                        .map(|v| *v as f64)
                        .sum::<f64>();
                }
            }
            eprintln!(
                "108 objects moving={moving} schedule_us={:.1} filters_and_convolution_us={:.1} checksum={checksum:.9}",
                routing.as_secs_f64() * 1e6 / 200.0,
                convolution.as_secs_f64() * 1e6 / 200.0
            );
        }
    }

    #[test]
    fn batched_motion_focus_and_silent_tails_match_serial_sources() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        // Exercise both sides of the parallel threshold with the same inputs.
        for count in [3, 24] {
            let mut actual: Vec<_> = (0..count)
                .map(|_| DirectSource::new(&set, 0.04).unwrap())
                .collect();
            let mut expected: Vec<_> = (0..count)
                .map(|_| DirectSource::new(&set, 0.04).unwrap())
                .collect();
            for block in 0..130 {
                for (id, (a, b)) in actual.iter_mut().zip(&mut expected).enumerate() {
                    let phase = (block + id) as f32 * 0.03;
                    let gains = bus_renderer::route(
                        &solver,
                        [phase.cos() * 0.7, phase.sin() * 0.7, 0.4],
                        None,
                        0.3,
                    );
                    let amounts = std::array::from_fn(|bus| {
                        if bus == id % solver.bus_count() {
                            0.0
                        } else {
                            (block as f32 / 30.0).min(1.0)
                        }
                    });
                    a.schedule_focus(solver.layout(), 0.04, gains, amounts);
                    b.update_focus(&mut set, &solver, 0.04, gains, amounts)
                        .unwrap();
                    let input = std::array::from_fn(|i| {
                        if block < 20 || block == 110 {
                            ((block * DEFAULT_PARTITION + i + id) as f32 * 0.17).sin() * 0.01
                        } else {
                            0.0
                        }
                    });
                    a.input = input;
                    b.input = input;
                    b.finish_block();
                }
                finish_sources(actual.iter_mut(), &mut set, &solver, 0.04).unwrap();
                for (a, b) in actual.iter().zip(&expected) {
                    assert_eq!(a.left, b.left, "left count={count} block={block}");
                    assert_eq!(a.right, b.right, "right count={count} block={block}");
                }
            }
        }
    }

    #[test]
    fn focus_single_convolver_matches_split_paths_during_motion_and_toggle() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        let mut actual = DirectSource::new(&set, 0.04).unwrap();
        let mut foreground = DirectSource::new(&set, 0.04).unwrap();
        let mut background = DirectSource::new(&set, 0.04).unwrap();
        let mut lowpass = crate::focus::BackgroundFilter::default();
        let mut max_error = 0.0_f32;
        for block in 0..160 {
            let gains = bus_renderer::route(
                &solver,
                [0.6, (block as f32 * 0.04).sin() * 0.7, 0.6],
                None,
                0.4,
            );
            let amounts = std::array::from_fn(|i| {
                if i == 7 {
                    0.0
                } else if (20..120).contains(&block) {
                    1.0
                } else {
                    0.0
                }
            });
            actual
                .update_focus(&mut set, &solver, 0.04, gains, amounts)
                .unwrap();
            foreground
                .update(
                    &mut set,
                    &solver,
                    0.04,
                    std::array::from_fn(|i| gains[i] * (1.0 - amounts[i])),
                )
                .unwrap();
            background
                .update(
                    &mut set,
                    &solver,
                    0.04,
                    std::array::from_fn(|i| gains[i] * amounts[i]),
                )
                .unwrap();
            for i in 0..DEFAULT_PARTITION {
                let sample = if block < 130 {
                    ((block * DEFAULT_PARTITION + i) as f32 * 0.19).sin() * 0.1
                } else {
                    0.0
                };
                actual.input[i] = sample;
                foreground.input[i] = sample;
                background.input[i] = lowpass.process(sample);
            }
            actual.finish_block();
            foreground.finish_block();
            background.finish_block();
            for i in 0..DEFAULT_PARTITION {
                max_error =
                    max_error.max((actual.left[i] - foreground.left[i] - background.left[i]).abs());
                max_error = max_error
                    .max((actual.right[i] - foreground.right[i] - background.right[i]).abs());
            }
        }
        assert!(max_error < 2e-6, "focus split-path error {max_error}");
    }

    #[test]
    fn cinema_measured_filters_match_independent_and_bus_paths_with_calibration() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Stereo2_0);
        let speakers = vbap::speakers(solver.layout())
            .iter()
            .enumerate()
            .map(|(index, s)| {
                let mut left = vec![0.0; 16384];
                let mut right = left.clone();
                left[128 + index * 4] = 0.5;
                right[135 + index * 4] = 0.3;
                let mut room_left = left.clone();
                let mut room_right = right.clone();
                room_left[12000] = 0.1;
                room_right[12007] = 0.05;
                crate::cinema::RoomSpeaker {
                    name: s.name.into(),
                    azimuth: s.azimuth,
                    elevation: s.elevation,
                    onset_sample: 128,
                    direct_left: left,
                    direct_right: right,
                    room_left,
                    room_right,
                }
            })
            .collect();
        let profile = crate::cinema::RoomProfile {
            version: 1,
            name: "Synthetic regression fixture".into(),
            source: "Test".into(),
            license: "Test".into(),
            measurement: "dummy-head".into(),
            sample_rate: 48000,
            layout: "2.0".into(),
            speakers,
            simulation: None,
        };
        profile.validate().unwrap();
        let mut settings = crate::cinema::Settings {
            enabled: true,
            late_db: -3.0,
            ..Default::default()
        };
        settings.speakers.insert(
            "FrontLeft".into(),
            crate::cinema::SpeakerCalibration {
                delay_ms: 2.0,
                gain_db: -3.0,
                ..Default::default()
            },
        );
        settings.speakers.insert(
            "FrontRight".into(),
            crate::cinema::SpeakerCalibration {
                delay_ms: 7.0,
                high_db: -2.0,
                ..Default::default()
            },
        );
        settings.monitor.enabled = true;
        settings.monitor.outputs.insert(
            "FrontLeft".into(),
            crate::monitor::Output {
                trim_db: -4.0,
                delay_ms: 3.0,
                invert: true,
                muted: false,
            },
        );
        set.configure_cinema(settings, Some(std::sync::Arc::new(profile)));
        let mut bus = bus_renderer::BusRenderer::new(&set, &solver, 0.04).unwrap();
        let mut direct = DirectSource::new(&set, 0.04).unwrap();
        let mut gains = [0.0; vbap::MAX_BUS_COUNT];
        gains[0] = 0.6;
        gains[1] = 0.8;
        direct.update(&mut set, &solver, 0.04, gains).unwrap();
        let mut tail = false;
        for block in 0..150 {
            bus.begin_block();
            for i in 0..DEFAULT_PARTITION {
                let sample = if block == 0 && i == 0 { 0.1 } else { 0.0 };
                bus.add(sample, &gains, i);
                direct.input[i] = sample;
            }
            bus.finish_block().unwrap();
            direct.finish_block();
            for i in 0..DEFAULT_PARTITION {
                let expected = bus.output_at(i);
                assert!((expected[0] - direct.left[i]).abs() < 1e-6);
                assert!((expected[1] - direct.right[i]).abs() < 1e-6);
                if block * DEFAULT_PARTITION + i > 11520 && direct.left[i].abs() > 1e-4 {
                    tail = true;
                }
            }
        }
        assert!(tail, "imported late tail was truncated");
        let fallback = set
            .mixed_speaker("FrontLeft", "7.1.4", 30.0, 0.0, 0.04)
            .unwrap();
        assert_ne!(
            fallback.0[128], 0.5,
            "mismatched room must not replace another layout"
        );
    }

    #[test]
    fn independent_object_matches_speaker_sum_and_changes_with_layout() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let mut direct = DirectSource::new(&set, 0.04).unwrap();
        let mut outputs = Vec::new();
        for layout in [vbap::LayoutId::Dolby5_1_2, vbap::LayoutId::Dolby9_1_6] {
            let solver = vbap::VbapSolver::with_layout(layout);
            let position = [0.7, -0.4, 0.8];
            let gains = bus_renderer::route(&solver, position, None, 0.3);
            let mut buses = bus_renderer::BusRenderer::new(&set, &solver, 0.04).unwrap();
            direct.update(&mut set, &solver, 0.04, gains).unwrap();
            // Drain history and finish any layout-transition crossfade.
            for _ in 0..80 {
                direct.finish_block();
            }
            let mut output = Vec::new();
            for block in 0..32 {
                buses.begin_block();
                for sample in 0..DEFAULT_PARTITION {
                    let x = if block == 0 && sample == 0 { 0.1 } else { 0.0 };
                    direct.input[sample] = x;
                    buses.add(x, &gains, sample);
                }
                direct.finish_block();
                buses.finish_block().unwrap();
                for sample in 0..DEFAULT_PARTITION {
                    let expected = buses.output_at(sample);
                    let actual = [direct.left[sample], direct.right[sample]];
                    for ear in 0..2 {
                        assert!(
                            (actual[ear] - expected[ear]).abs() < 1e-6,
                            "layout {layout:?} sample {sample} ear {ear}"
                        );
                    }
                    output.extend(actual);
                }
            }
            outputs.push(output);
        }
        let difference: f32 = outputs[0]
            .iter()
            .zip(&outputs[1])
            .map(|(a, b)| (a - b).abs())
            .sum();
        assert!(
            difference > 1e-4,
            "layout selection must change independent-object audio"
        );
    }
}

impl DirectSource {
    pub fn is_idle(&self) -> bool {
        !self.needs_processing() && self.left.iter().chain(&self.right).all(|x| *x == 0.0)
    }
    pub fn release_near_reference_when_silent(&mut self) {
        if !self.needs_processing() {
            self.near_reference = None;
        }
    }
    pub fn release_near_reference_when_bypassed(&mut self) {
        if self.near_filter.is_bypassed() {
            self.near_reference = None;
        }
    }
    pub fn new(set: &NativeHrtfSet, wet: f32) -> Result<Self, String> {
        let (_, _, mut left, mut right) = set.mixed_nearest(0.0, 0.0, wet)?;
        left.resize(set.speaker_filter_len() + DEFAULT_PARTITION, 0.0);
        right.resize(set.speaker_filter_len() + DEFAULT_PARTITION, 0.0);
        Ok(Self {
            perf_id: String::new(),
            convolver: StereoPartitionedConvolver::new(&left, &right, DEFAULT_PARTITION)?,
            route: None,
            pending_route: None,
            idle_route: None,
            near_targets: [crate::near_field::Target::identity(); DEFAULT_PARTITION],
            near_filter: Default::default(),
            occlusion_targets: [1.0; 2],
            occlusion: Default::default(),
            near_reference: None,
            direction: None,
            applied_direction: None,
            direction_filter: None,
            override_filter: None,
            override_dirty: false,
            input: [0.0; DEFAULT_PARTITION],
            left: [0.0; DEFAULT_PARTITION],
            right: [0.0; DEFAULT_PARTITION],
        })
    }

    pub fn update(
        &mut self,
        set: &mut NativeHrtfSet,
        solver: &vbap::VbapSolver,
        wet: f32,
        gains: [f32; vbap::MAX_BUS_COUNT],
    ) -> Result<(), String> {
        self.update_focus(set, solver, wet, gains, [0.0; vbap::MAX_BUS_COUNT])
    }

    pub fn update_focus(
        &mut self,
        set: &mut NativeHrtfSet,
        solver: &vbap::VbapSolver,
        wet: f32,
        gains: [f32; vbap::MAX_BUS_COUNT],
        amounts: [f32; vbap::MAX_BUS_COUNT],
    ) -> Result<(), String> {
        let route = (solver.layout(), gains, amounts, wet.to_bits());
        if self.route == Some(route) {
            return Ok(());
        }
        let bank = prepare_bank(set, solver, wet)?;
        self.update_from_bank(&bank, None, route);
        Ok(())
    }

    pub(crate) fn prepare_cue_filters(
        &self,
        set: &mut NativeHrtfSet,
        solver: &vbap::VbapSolver,
        wet: f32,
    ) -> Result<Option<PreparedCueRefresh>, String> {
        let Some(route) = self.pending_route.or(self.idle_route).or(self.route) else {
            return Ok(None);
        };
        let bank = prepare_bank(set, solver, wet)?;
        let residual_bank = vbap::speakers(solver.layout())
            .iter()
            .map(|s| {
                Ok([
                    set.prepared_reflection_speaker(
                        s.name,
                        solver.layout().as_str(),
                        s.azimuth as f64,
                        s.elevation as f64,
                        wet,
                        false,
                    )?,
                    set.prepared_reflection_speaker(
                        s.name,
                        solver.layout().as_str(),
                        s.azimuth as f64,
                        s.elevation as f64,
                        wet,
                        true,
                    )?,
                ])
            })
            .collect::<Result<FilterBank, String>>()?;
        Ok(Some(PreparedCueRefresh {
            route,
            bank,
            residual_bank,
        }))
    }

    pub(crate) fn apply_prepared_cue_filters(&mut self, prepared: Option<PreparedCueRefresh>) {
        if let Some(prepared) = prepared {
            self.update_from_bank(
                &prepared.bank,
                Some(&prepared.residual_bank),
                prepared.route,
            );
        }
    }

    #[cfg(test)]
    pub(crate) fn refresh_cue_filters(
        &mut self,
        set: &mut NativeHrtfSet,
        solver: &vbap::VbapSolver,
        wet: f32,
    ) -> Result<(), String> {
        let prepared = self.prepare_cue_filters(set, solver, wet)?;
        self.apply_prepared_cue_filters(prepared);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn same_active_filter_as(&self, other: &Self) -> bool {
        self.convolver.same_static_response(&other.convolver)
    }

    pub fn schedule_focus(
        &mut self,
        layout: vbap::LayoutId,
        wet: f32,
        gains: [f32; vbap::MAX_BUS_COUNT],
        amounts: [f32; vbap::MAX_BUS_COUNT],
    ) {
        let route = (layout, gains, amounts, wet.to_bits());
        self.pending_route = (self.idle_route.or(self.route) != Some(route)).then_some(route);
    }

    fn needs_processing(&self) -> bool {
        !self.convolver.tail_is_silent() || self.input.iter().any(|sample| *sample != 0.0)
    }

    fn update_from_bank(
        &mut self,
        bank: &FilterBank,
        residual_bank: Option<&FilterBank>,
        route: Route,
    ) {
        if let Some(filter) = &self.override_filter {
            if self.route.is_none() {
                self.convolver.set_prepared_filter(filter.clone());
            } else {
                self.convolver
                    .transition_to(filter.clone(), DEFAULT_PARTITION);
            }
            self.route = Some(route);
            return;
        }
        let bank = if self.direction_filter.is_some() {
            residual_bank.unwrap_or(bank)
        } else {
            bank
        };
        let (_, gains, amounts, _) = route;
        let mut combined = self.convolver.take_spare_filter();
        if let Some(filter) = &mut combined {
            filter.clear();
        }
        // Sum speaker filters with the actual VBAP amplitudes, preserving the
        // room layout while retaining this object's own convolution history.
        for (bus, &gain) in gains.iter().take(bank.len()).enumerate() {
            if gain <= 0.0 {
                continue;
            }
            let amount = amounts[bus];
            for (background, weight) in [(false, gain * (1.0 - amount)), (true, gain * amount)] {
                if weight == 0.0 {
                    continue;
                }
                let filter = &bank[bus][usize::from(background)];
                if let Some(current) = &mut combined {
                    current.add_scaled(filter, weight);
                } else {
                    let mut first = (**filter).clone();
                    first.scale(weight);
                    combined = Some(first);
                }
            }
        }
        let mut filter = match combined {
            Some(filter) => filter,
            None => {
                let mut silent = (*bank[0][0]).clone();
                silent.clear();
                silent
            }
        };
        if let (Some(directional), Some(_)) = (&self.direction_filter, residual_bank) {
            filter.add_scaled(directional, 1.0);
        }
        if self.route.is_none() {
            self.convolver.set_prepared_filter(filter);
        } else {
            // The engine already interpolates codec-timed routes. Only bridge
            // adjacent render blocks here; do not impose another 32 ms motion.
            self.convolver.transition_to(filter, DEFAULT_PARTITION);
        }
        self.route = Some(route);
    }

    pub fn finish_block(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.convolver
            .process_block(&self.input, &mut self.left, &mut self.right)
            .expect("fixed block dimensions");
        let occlusion_targets = self.occlusion_targets;
        for i in 0..DEFAULT_PARTITION {
            let dry = self
                .near_reference
                .as_ref()
                .map_or([self.left[i], self.right[i]], |r| [r.left[i], r.right[i]]);
            let output = self.near_filter.process(dry, self.near_targets[i]);
            let shaded = self.occlusion.process(output, occlusion_targets);
            self.left[i] += shaded[0] - dry[0];
            self.right[i] += shaded[1] - dry[1];
        }
        self.near_targets
            .fill(crate::near_field::Target::identity());
        self.occlusion_targets = [1.0; 2];
        self.input.fill(0.0);
    }
}
