//! Fixed-block uniform partitioned stereo convolution for the native renderer.
//!
//! Filter preparation happens before the audio callback. `process_block` reuses
//! every buffer it owns and accepts exactly one fixed PCM block, so the callback
//! can run FFT convolution without allocations or HRTF file access.

use std::sync::{Arc, Mutex, OnceLock};

use rustfft::{Fft, FftPlanner, num_complex::Complex32};

// Long per-object room FIRs need 1024-frame partitions for large ADM masters.
// Two stages add 42.67 ms at 48 kHz; authored routing still ticks every 128
// samples, independently of the convolution partition.
pub const DEFAULT_PARTITION: usize = 1024;

/// Duration used when a continuously moving object retargets its HRTF. This
/// bounds phase cancellation between two valid but differently delayed HRIRs.
pub const DIRECTIONAL_FILTER_TRANSITION_SAMPLES: usize = DEFAULT_PARTITION / 8;

/// Prepared spectral filters for one measured direction. Runtime state lives
/// in `StereoPartitionedConvolver`; a set of these partitions is therefore
/// reusable when multiple source directions map to the same HRTF.
#[derive(Debug, Clone, Default)]
pub struct PreparedStereoFilter {
    filters_left: Vec<Vec<Complex32>>,
    filters_right: Vec<Vec<Complex32>>,
}

/// Truncated stereo taps packed as `left + i * right`. The convolver turns
/// these into a prepared filter in its reusable forward-FFT workspace, while
/// asynchronous preparation can materialize the same filter independently.
#[derive(Debug, Clone)]
pub(crate) struct PackedStereoTime {
    taps: Vec<Complex32>,
    partitions: usize,
}

impl PackedStereoTime {
    pub(crate) fn new(taps: Vec<Complex32>, partitions: usize) -> Self {
        assert!(!taps.is_empty());
        assert!(partitions > 0);
        Self { taps, partitions }
    }

    pub(crate) fn into_prepared_filter(self, partition: usize) -> PreparedStereoFilter {
        PreparedStereoFilter::from_packed_time(self.taps, partition, self.partitions)
    }
}

impl PreparedStereoFilter {
    pub(crate) fn from_pair(left: &[f32], right: &[f32], partition: usize) -> Self {
        let fft_len = partition * 2;
        let forward = forward_plan(fft_len);
        let (filters_left, filters_right) = prepare_filters_stereo(left, right, partition, fft_len, &forward);
        Self { filters_left, filters_right }
    }
    /// Build a filter from packed time-domain taps, where the real and
    /// imaginary parts are the left and right channels. The first partition
    /// is transformed in place, so an interpolator can avoid materializing
    /// separate time-domain channels before the convolver's forward FFT.
    pub(crate) fn from_packed_time(
        mut packed: Vec<Complex32>,
        partition: usize,
        partitions: usize,
    ) -> Self {
        assert!(!packed.is_empty() && packed.len() <= partition);
        assert!(partitions > 0);
        let fft_len = partition * 2;
        let forward = forward_plan(fft_len);
        packed.resize(fft_len, Complex32::new(0.0, 0.0));
        let mut scratch = vec![Complex32::new(0.0, 0.0); forward.get_inplace_scratch_len()];
        forward.process_with_scratch(&mut packed, &mut scratch);
        let (mut filters_left, mut filters_right) = (Vec::new(), Vec::new());
        unpack_packed_spectrum_into(
            &packed,
            fft_len,
            partitions,
            &mut filters_left,
            &mut filters_right,
        );
        Self {
            filters_left,
            filters_right,
        }
    }
    pub fn clear(&mut self) {
        for partition in self.filters_left.iter_mut().chain(&mut self.filters_right) {
            partition.fill(Complex32::new(0.0, 0.0));
        }
    }

    pub fn add_scaled(&mut self, other: &Self, gain: f32) {
        for (current, target) in [
            (&mut self.filters_left, &other.filters_left),
            (&mut self.filters_right, &other.filters_right),
        ] {
            if target.len() > current.len() {
                let bins = target.first().map_or(0, Vec::len);
                current.resize_with(target.len(), || vec![Complex32::new(0., 0.); bins]);
            }
            for (values, source) in current.iter_mut().zip(target) {
                for (value, source) in values.iter_mut().zip(source) {
                    *value += *source * gain;
                }
            }
        }
    }

    pub fn scale(&mut self, gain: f32) {
        for value in self
            .filters_left
            .iter_mut()
            .chain(self.filters_right.iter_mut())
            .flatten()
        {
            *value *= gain;
        }
    }

    pub fn blend(&mut self, other: &Self, weight: f32) {
        for (current, target) in [
            (&mut self.filters_left, &other.filters_left),
            (&mut self.filters_right, &other.filters_right),
        ] {
            let fft_len = current[0].len();
            current.resize_with(current.len().max(target.len()), || {
                vec![Complex32::new(0.0, 0.0); fft_len]
            });
            for (partition, values) in current.iter_mut().enumerate() {
                for (bin, value) in values.iter_mut().enumerate() {
                    let target = target
                        .get(partition)
                        .map_or(Complex32::new(0.0, 0.0), |values| values[bin]);
                    *value += (target - *value) * weight;
                }
            }
        }
    }
}

pub struct StereoPartitionedConvolver {
    partition: usize,
    fft_len: usize,
    spectral_identity: u64,
    spectral_revision: u64,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    filters_left: Vec<Vec<Complex32>>,
    filters_right: Vec<Vec<Complex32>>,
    history: Vec<Vec<Complex32>>,
    history_cursor: usize,
    previous_input: Vec<f32>,
    input_spectrum: Vec<Complex32>,
    work: Vec<Complex32>,
    sum_left: Vec<Complex32>,
    sum_right: Vec<Complex32>,
    output_left: Vec<Complex32>,
    output_right: Vec<Complex32>,
    fft_scratch: Vec<Complex32>,
    // Filter retargeting occurs before process_block on the same source. Keep
    // its packed forward-FFT workspace here so dense moving ADM objects do not
    // allocate one per route update.
    filter_work: Vec<Complex32>,
    silent_blocks: usize,
    block_prepared: bool,
    transition: Option<(PreparedStereoFilter, usize, usize)>,
    spare_filter: Option<PreparedStereoFilter>,
}

impl StereoPartitionedConvolver {
    pub fn new(left: &[f32], right: &[f32], partition: usize) -> Result<Self, String> {
        if partition == 0 || !partition.is_power_of_two() {
            return Err("partition size must be a non-zero power of two".into());
        }
        if left.is_empty() || left.len() != right.len() {
            return Err("stereo IR ears must have matching non-zero lengths".into());
        }
        if !left.iter().chain(right).all(|sample| sample.is_finite()) {
            return Err("stereo IR contains non-finite samples".into());
        }
        let fft_len = partition * 2;
        let count = left.len().div_ceil(partition);
        // Plans are immutable and shared across objects. Replanning the same
        // transform for every newly declared ADM object creates a startup spike.
        static PLANNER: OnceLock<Mutex<FftPlanner<f32>>> = OnceLock::new();
        let (forward, inverse) = {
            let mut planner = PLANNER
                .get_or_init(|| Mutex::new(FftPlanner::new()))
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                plan_fft(&mut planner, fft_len, rustfft::FftDirection::Forward),
                plan_fft(&mut planner, fft_len, rustfft::FftDirection::Inverse),
            )
        };
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        let (filters_left, filters_right) =
            prepare_filters_stereo(left, right, partition, fft_len, &forward);
        static NEXT_SPECTRAL_ID: std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
        Ok(Self {
            spectral_identity:NEXT_SPECTRAL_ID.fetch_add(1,std::sync::atomic::Ordering::Relaxed),spectral_revision:0,
            partition,
            fft_len,
            forward,
            inverse,
            filters_left,
            filters_right,
            history: vec![vec![Complex32::new(0.0, 0.0); fft_len]; count],
            history_cursor: 0,
            previous_input: vec![0.0; partition],
            input_spectrum: vec![Complex32::new(0.0, 0.0); fft_len],
            work: vec![Complex32::new(0.0, 0.0); fft_len],
            sum_left: vec![Complex32::new(0.0, 0.0); fft_len],
            sum_right: vec![Complex32::new(0.0, 0.0); fft_len],
            output_left: vec![Complex32::new(0.0, 0.0); fft_len],
            output_right: vec![Complex32::new(0.0, 0.0); fft_len],
            fft_scratch: vec![Complex32::new(0.0, 0.0); scratch_len],
            filter_work: vec![Complex32::new(0.0, 0.0); fft_len],
            silent_blocks: count + 1,
            block_prepared: false,
            transition: None,
            spare_filter: None,
        })
    }

    pub fn partition(&self) -> usize {
        self.partition
    }
    pub fn latency_samples(&self) -> usize {
        self.partition
    }
    /// Reuses the convolver's allocated history/output state with a prepared
    /// direction filter, avoiding allocation while sources move.
    pub fn set_prepared_filter(&mut self, mut filter: PreparedStereoFilter) {
        self.extend_history(filter.filters_left.len());
        self.pad_filter(&mut filter);
        self.transition = None;
        self.filters_left = filter.filters_left;
        self.filters_right = filter.filters_right;
        self.reset();
    }
    pub fn prepared_filter(&self) -> PreparedStereoFilter {
        PreparedStereoFilter {
            filters_left: self.filters_left.clone(),
            filters_right: self.filters_right.clone(),
        }
    }
    /// Compare immutable active responses without copying taps or spectra.
    /// Used only when selecting headphone profiles, not on the sample path.
    pub(crate) fn same_static_response(&self, other: &Self) -> bool {
        self.partition == other.partition
            && self.transition.is_none()
            && other.transition.is_none()
            && self.filters_left == other.filters_left
            && self.filters_right == other.filters_right
    }
    pub(crate) fn accepts_prepared_filter(&self, filter: &PreparedStereoFilter) -> bool {
        let bins = self.fft_len / 2 + 1;
        filter.filters_left.len() == self.history.len()
            && filter.filters_right.len() == self.history.len()
            && filter.filters_left.iter().chain(&filter.filters_right).all(|part| part.len() == bins)
    }
    pub fn prepare_pair(&mut self, left: &[f32], right: &[f32]) -> PreparedStereoFilter {
        let mut filter = self.spare_filter.take().unwrap_or_default();
        self.prepare_pair_into(left, right, &mut filter);
        filter
    }
    pub fn take_spare_filter(&mut self) -> Option<PreparedStereoFilter> {
        self.spare_filter.take()
    }
    pub fn tail_is_silent(&self) -> bool {
        self.silent_blocks >= self.history.len() + 1
    }
    fn commit_filter(&mut self, filter: PreparedStereoFilter) {
        self.spectral_revision=self.spectral_revision.wrapping_add(1);
        self.spare_filter = Some(PreparedStereoFilter {
            filters_left: std::mem::replace(&mut self.filters_left, filter.filters_left),
            filters_right: std::mem::replace(&mut self.filters_right, filter.filters_right),
        });
    }
    fn pad_filter(&self, filter: &mut PreparedStereoFilter) {
        let bins = self.fft_len / 2 + 1;
        for parts in [&mut filter.filters_left, &mut filter.filters_right] {
            parts.resize_with(self.history.len(), || vec![Complex32::new(0., 0.); bins]);
        }
    }
    /// Configuration changes may need longer fixed room filters. Keep every
    /// available input spectrum at the same age, along with the overlap; older
    /// unavailable room history starts silent and enters through the crossfade.
    fn extend_history(&mut self, count: usize) {
        if count <= self.history.len() { return; }
        let bins = self.fft_len / 2 + 1;
        let mut previous = std::mem::take(&mut self.history);
        let old_count = previous.len();
        let mut history = vec![vec![Complex32::new(0., 0.); self.fft_len]; count];
        for age in 0..old_count {
            let source = (self.history_cursor + old_count - 1 - age) % old_count;
            history[count - 1 - age] = std::mem::take(&mut previous[source]);
        }
        self.history = history;
        self.history_cursor = 0;
        self.filters_left.resize_with(count, || vec![Complex32::new(0., 0.); bins]);
        self.filters_right.resize_with(count, || vec![Complex32::new(0., 0.); bins]);
        if let Some((filter, _, _)) = &mut self.transition {
            filter.filters_left.resize_with(count, || vec![Complex32::new(0., 0.); bins]);
            filter.filters_right.resize_with(count, || vec![Complex32::new(0., 0.); bins]);
        }
    }
    /// Retarget without discarding the overlap or the partition history.
    pub fn transition_to(&mut self, mut filter: PreparedStereoFilter, samples: usize) {
        self.spectral_revision=self.spectral_revision.wrapping_add(1);
        self.extend_history(filter.filters_left.len());
        self.pad_filter(&mut filter);
        if let Some((old, elapsed, duration)) = self.transition.take() {
            let mix = elapsed as f32 / duration as f32;
            for (current, target) in self
                .filters_left
                .iter_mut()
                .flatten()
                .zip(old.filters_left.iter().flatten())
            {
                *current += (*target - *current) * mix;
            }
            for (current, target) in self
                .filters_right
                .iter_mut()
                .flatten()
                .zip(old.filters_right.iter().flatten())
            {
                *current += (*target - *current) * mix;
            }
        }
        self.transition = Some((filter, 0, samples.max(1)));
    }
    /// Same retargeting math as `prepare_pair` followed by `transition_to`,
    /// but reuse the abandoned transition target when a moving object changes
    /// direction again before its prior handoff completes.
    pub fn transition_to_pair(&mut self, left: &[f32], right: &[f32], samples: usize) {
        self.spectral_revision=self.spectral_revision.wrapping_add(1);
        let mut target = self.recycled_transition_target();
        self.prepare_pair_into(left, right, &mut target);
        // Live tuning banks may cross a convolution-partition boundary in
        // either direction. Preserve all existing input spectra, allocate any
        // new partition, and zero-pad a shorter target so both the active and
        // transition paths always cover the same history length.
        self.extend_history(target.filters_left.len());
        self.pad_filter(&mut target);
        self.transition = Some((target, 0, samples.max(1)));
    }
    /// Retarget from packed stereo time taps while reusing the convolver's
    /// forward-FFT workspace and abandoned transition target.
    pub(crate) fn transition_to_packed_time(
        &mut self,
        packed: PackedStereoTime,
        samples: usize,
    ) {
        self.spectral_revision = self.spectral_revision.wrapping_add(1);
        let mut target = self.recycled_transition_target();
        self.prepare_packed_time_into(&packed.taps, packed.partitions, &mut target);
        self.extend_history(target.filters_left.len());
        self.pad_filter(&mut target);
        self.transition = Some((target, 0, samples.max(1)));
    }
    /// Install a first filter from packed stereo time taps using the
    /// convolver's reusable forward-FFT workspace.
    pub(crate) fn set_packed_time(&mut self, packed: PackedStereoTime) {
        let mut filter = self.spare_filter.take().unwrap_or_default();
        self.prepare_packed_time_into(&packed.taps, packed.partitions, &mut filter);
        self.extend_history(filter.filters_left.len());
        self.pad_filter(&mut filter);
        self.transition = None;
        self.filters_left = filter.filters_left;
        self.filters_right = filter.filters_right;
        self.reset();
    }
    fn recycled_transition_target(&mut self) -> PreparedStereoFilter {
        if let Some((old, elapsed, duration)) = self.transition.take() {
            let mix = elapsed as f32 / duration as f32;
            for (current, target) in self
                .filters_left
                .iter_mut()
                .flatten()
                .zip(old.filters_left.iter().flatten())
            {
                *current += (*target - *current) * mix;
            }
            for (current, target) in self
                .filters_right
                .iter_mut()
                .flatten()
                .zip(old.filters_right.iter().flatten())
            {
                *current += (*target - *current) * mix;
            }
            old
        } else {
            self.spare_filter.take().unwrap_or_default()
        }
    }
    fn prepare_pair_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        filter: &mut PreparedStereoFilter,
    ) {
        prepare_filters_stereo_into(
            left,
            right,
            self.partition,
            self.fft_len,
            &self.forward,
            &mut self.filter_work,
            &mut self.fft_scratch,
            &mut filter.filters_left,
            &mut filter.filters_right,
        );
    }
    fn prepare_packed_time_into(
        &mut self,
        taps: &[Complex32],
        partitions: usize,
        filter: &mut PreparedStereoFilter,
    ) {
        assert!(!taps.is_empty() && taps.len() <= self.partition);
        assert!(partitions > 0);
        self.filter_work.fill(Complex32::new(0.0, 0.0));
        self.filter_work[..taps.len()].copy_from_slice(taps);
        self.forward
            .process_with_scratch(&mut self.filter_work, &mut self.fft_scratch);
        unpack_packed_spectrum_into(
            &self.filter_work,
            self.fft_len,
            partitions,
            &mut filter.filters_left,
            &mut filter.filters_right,
        );
    }
    pub fn reset(&mut self) {
        self.spectral_revision=self.spectral_revision.wrapping_add(1);
        self.block_prepared = false;
        self.previous_input.fill(0.0);
        for spectrum in &mut self.history {
            spectrum.fill(Complex32::new(0.0, 0.0));
        }
        self.history_cursor = 0;
        self.silent_blocks = self.history.len() + 1;
        if let Some((filter, _, _)) = self.transition.take() {
            self.filters_left = filter.filters_left;
            self.filters_right = filter.filters_right;
        }
    }

    /// Adds the convolved stereo result into the supplied output buffers.
    pub fn process_block(
        &mut self,
        input: &[f32],
        left: &mut [f32],
        right: &mut [f32],
    ) -> Result<(), String> {
        if input.len() != self.partition
            || left.len() != self.partition
            || right.len() != self.partition
        {
            return Err("partitioned convolver block length mismatch".into());
        }
        if !self.begin_block(input)? { return Ok(()); }
        self.calculate_spectra();
        self.finish_prepared_block(input, left, right);
        Ok(())
    }

    /// Advance overlap/history once, before CPU or accelerator accumulation.
    pub(crate) fn begin_block(&mut self, input: &[f32]) -> Result<bool, String> {
        if input.len() != self.partition { return Err("partitioned convolver input length mismatch".into()); }
        self.block_prepared = false;
        // Overlap-save keeps the preceding block in each history spectrum.
        // Drain that overlap and every filter partition before skipping silence.
        if input.iter().all(|sample| *sample == 0.0) {
            if self.silent_blocks >= self.history.len() + 1 {
                if let Some((filter, _, _)) = self.transition.take() {
                    self.commit_filter(filter);
                }
                return Ok(false);
            }
            self.silent_blocks += 1;
        } else {
            self.silent_blocks = 0;
        }
        for index in 0..self.partition {
            self.work[index] = Complex32::new(self.previous_input[index], 0.0);
            self.work[index + self.partition] = Complex32::new(input[index], 0.0);
        }
        self.forward
            .process_with_scratch(&mut self.work, &mut self.fft_scratch);
        self.input_spectrum.copy_from_slice(&self.work);
        self.history[self.history_cursor].copy_from_slice(&self.input_spectrum);
        self.block_prepared = true;
        Ok(true)
    }

    pub(crate) fn block_is_prepared(&self) -> bool { self.block_prepared }

    pub(crate) fn spectral_shape(&self) -> (usize, usize) {
        (self.history.len(), self.fft_len / 2 + 1)
    }

    pub(crate) fn pack_spectra(&self, batch: &mut crate::spectral_accelerator::Batch, row: usize) {
        if !self.block_prepared { return; }
        batch.row(row,self.spectral_identity,self.spectral_revision,false);
        if self.transition.is_some(){batch.row(row+1,self.spectral_identity,self.spectral_revision,true);}
        for part in 0..self.history.len() {
            let input = &self.history[(self.history_cursor + self.history.len() - part) % self.history.len()];
            batch.pack(row, part, input, &self.filters_left[part], &self.filters_right[part]);
            if let Some((filter, _, _)) = &self.transition {
                batch.pack(row + 1, part, input, &filter.filters_left[part], &filter.filters_right[part]);
            }
        }
    }

    pub(crate) fn export_spectra(&self, batch: &mut crate::spectral_accelerator::Batch, row: usize) {
        if !self.block_prepared { return; }
        batch.store_reference(row, &self.output_left, &self.output_right);
        if self.transition.is_some() { batch.store_reference(row + 1, &self.sum_left, &self.sum_right); }
    }

    pub(crate) fn import_spectra(&mut self, batch: &crate::spectral_accelerator::Batch, row: usize) {
        if !self.block_prepared { return; }
        batch.load_output(row, &mut self.output_left, &mut self.output_right);
        if self.transition.is_some() { batch.load_output(row + 1, &mut self.sum_left, &mut self.sum_right); }
    }

    pub(crate) fn calculate_spectra(&mut self) {
        if !self.block_prepared { return; }
        self.sum_left.fill(Complex32::new(0.0, 0.0));
        self.sum_right.fill(Complex32::new(0.0, 0.0));
        for filter_index in 0..self.history.len() {
            let history_index =
                (self.history_cursor + self.history.len() - filter_index) % self.history.len();
            let spectrum = &self.history[history_index];
            let filter_left = &self.filters_left[filter_index];
            let filter_right = &self.filters_right[filter_index];
            accumulate_stereo(
                &mut self.sum_left,
                &mut self.sum_right,
                spectrum,
                filter_left,
                filter_right,
            );
        }
        self.output_left.copy_from_slice(&self.sum_left);
        self.output_right.copy_from_slice(&self.sum_right);
        if let Some((target, _, _)) = &self.transition {
            self.sum_left.fill(Complex32::new(0.0, 0.0));
            self.sum_right.fill(Complex32::new(0.0, 0.0));
            for part in 0..self.history.len() {
                let spectrum = &self.history
                    [(self.history_cursor + self.history.len() - part) % self.history.len()];
                accumulate_stereo(
                    &mut self.sum_left,
                    &mut self.sum_right,
                    spectrum,
                    &target.filters_left[part],
                    &target.filters_right[part],
                );
            }
        }
    }

    pub(crate) fn finish_prepared_block(&mut self, input: &[f32], left: &mut [f32], right: &mut [f32]) {
        if !self.block_prepared { return; }
        inverse_stereo(
            &mut self.output_left,
            &mut self.output_right,
            &self.inverse,
            &mut self.fft_scratch,
        );
        let scale = 1.0 / self.fft_len as f32;
        if let Some((_, elapsed, duration)) = &mut self.transition {
            inverse_stereo(
                &mut self.sum_left,
                &mut self.sum_right,
                &self.inverse,
                &mut self.fft_scratch,
            );
            for index in 0..self.partition {
                let mix = ((*elapsed + index) as f32 / *duration as f32).min(1.0);
                let bin = index + self.partition;
                self.output_left[bin] =
                    self.output_left[bin] * (1.0 - mix) + self.sum_left[bin] * mix;
                self.output_right[bin] =
                    self.output_right[bin] * (1.0 - mix) + self.sum_right[bin] * mix;
            }
            *elapsed += self.partition;
        }
        for index in 0..self.partition {
            left[index] += self.output_left[index + self.partition].re * scale;
            right[index] += self.output_right[index + self.partition].re * scale;
        }
        if self
            .transition
            .as_ref()
            .is_some_and(|(_, elapsed, duration)| elapsed >= duration)
        {
            let (filter, _, _) = self.transition.take().unwrap();
            self.commit_filter(filter);
        }
        self.previous_input.copy_from_slice(input);
        self.history_cursor = (self.history_cursor + 1) % self.history.len();
        self.block_prepared = false;
    }
}

fn plan_fft(planner: &mut FftPlanner<f32>, length: usize, direction: rustfft::FftDirection) -> Arc<dyn Fft<f32>> {
    #[cfg(target_vendor = "apple")]
    {
        type Plans = std::collections::HashMap<(usize, bool), Arc<dyn Fft<f32>>>;
        static PLANS: OnceLock<Mutex<Plans>> = OnceLock::new();
        let mut plans = PLANS.get_or_init(|| Mutex::new(Plans::new())).lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (length, direction == rustfft::FftDirection::Forward);
        if let Some(plan) = plans.get(&key) { return plan.clone(); }
        if let Some(plan) = crate::apple_fft::plan(length, direction) {
            plans.insert(key, plan.clone());
            return plan;
        }
    }
    planner.plan_fft(length, direction)
}

fn forward_plan(fft_len: usize) -> Arc<dyn Fft<f32>> {
    static PLANNER: OnceLock<Mutex<FftPlanner<f32>>> = OnceLock::new();
    let mut planner = PLANNER
        .get_or_init(|| Mutex::new(FftPlanner::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    plan_fft(&mut planner, fft_len, rustfft::FftDirection::Forward)
}

fn unpack_packed_spectrum_into(
    packed: &[Complex32],
    fft_len: usize,
    partitions: usize,
    filters_left: &mut Vec<Vec<Complex32>>,
    filters_right: &mut Vec<Vec<Complex32>>,
) {
    assert_eq!(packed.len(), fft_len);
    assert!(partitions > 0);
    let bins = fft_len / 2 + 1;
    let zero = Complex32::new(0.0, 0.0);
    for filters in [&mut *filters_left, &mut *filters_right] {
        filters.resize_with(partitions, || vec![zero; bins]);
        for partition in filters.iter_mut() {
            if partition.len() != bins {
                partition.resize(bins, zero);
            }
        }
        for partition in &mut filters[1..] {
            partition.fill(zero);
        }
    }
    for bin in 0..bins {
        let a = packed[bin];
        let b = packed[(fft_len - bin) % fft_len];
        filters_left[0][bin] =
            Complex32::new((a.re + b.re) * 0.5, (a.im - b.im) * 0.5);
        filters_right[0][bin] =
            Complex32::new((a.im + b.im) * 0.5, (b.re - a.re) * 0.5);
    }
}

fn accumulate_stereo(
    left: &mut [Complex32],
    right: &mut [Complex32],
    input: &[Complex32],
    filter_left: &[Complex32],
    filter_right: &[Complex32],
) {
    let count = filter_left.len();
    assert!(
        left.len() >= count
            && right.len() >= count
            && input.len() >= count
            && filter_right.len() >= count
    );
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx") {
        // The checked slices contain at least count complex values; the AVX
        // loop reads four at a time and handles the final bins separately.
        unsafe {
            accumulate_stereo_avx(left, right, input, filter_left, filter_right, count);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        // NEON is available on the supported ARM64 iOS/Android targets.
        unsafe { accumulate_stereo_neon(left, right, input, filter_left, filter_right, count); }
        return;
    }
    #[cfg(not(target_arch = "aarch64"))]
    for bin in 0..count {
        left[bin] += input[bin] * filter_left[bin];
        right[bin] += input[bin] * filter_right[bin];
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn accumulate_stereo_neon(
    left: &mut [Complex32], right: &mut [Complex32], input: &[Complex32],
    filter_left: &[Complex32], filter_right: &[Complex32], count: usize,
) {
    use std::arch::aarch64::*;
    let end = count / 4 * 4;
    // Deinterleave four complex bins. Separate mul/add operations intentionally
    // avoid fused rounding differences relative to the scalar complex product.
    unsafe {
        for bin in (0..end).step_by(4) {
            let x = vld2q_f32(input.as_ptr().add(bin).cast());
            for (out, filter) in [(left.as_mut_ptr(), filter_left.as_ptr()),
                                  (right.as_mut_ptr(), filter_right.as_ptr())] {
                let h = vld2q_f32(filter.add(bin).cast());
                let old = vld2q_f32(out.add(bin).cast());
                let real = vsubq_f32(vmulq_f32(x.0, h.0), vmulq_f32(x.1, h.1));
                let imag = vaddq_f32(vmulq_f32(x.0, h.1), vmulq_f32(x.1, h.0));
                vst2q_f32(out.add(bin).cast(), float32x4x2_t(
                    vaddq_f32(old.0, real), vaddq_f32(old.1, imag)));
            }
        }
    }
    for bin in end..count {
        left[bin] += input[bin] * filter_left[bin];
        right[bin] += input[bin] * filter_right[bin];
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn accumulate_stereo_avx(
    left: &mut [Complex32],
    right: &mut [Complex32],
    input: &[Complex32],
    filter_left: &[Complex32],
    filter_right: &[Complex32],
    count: usize,
) {
    use std::arch::x86_64::*;
    let end = count / 4 * 4;
    // Complex32 is repr(C), with contiguous real/imaginary f32 components.
    // Unaligned loads also support histories and filters at any offset.
    unsafe {
        for bin in (0..end).step_by(4) {
            let x = _mm256_loadu_ps(input.as_ptr().add(bin).cast());
            let re = _mm256_moveldup_ps(x);
            let im = _mm256_movehdup_ps(x);
            for (out, filter) in [
                (left.as_mut_ptr(), filter_left.as_ptr()),
                (right.as_mut_ptr(), filter_right.as_ptr()),
            ] {
                let h = _mm256_loadu_ps(filter.add(bin).cast());
                let product = _mm256_addsub_ps(
                    _mm256_mul_ps(re, h),
                    _mm256_mul_ps(im, _mm256_permute_ps(h, 0xb1)),
                );
                let sum = _mm256_add_ps(_mm256_loadu_ps(out.add(bin).cast()), product);
                _mm256_storeu_ps(out.add(bin).cast(), sum);
            }
        }
    }
    for bin in end..count {
        left[bin] += input[bin] * filter_left[bin];
        right[bin] += input[bin] * filter_right[bin];
    }
}

// Real PCM has conjugate-symmetric spectra. Store and multiply only the unique
// bins; reconstruct their conjugates once before each inverse FFT.
fn inverse_stereo(
    left: &mut [Complex32],
    right: &mut [Complex32],
    inverse: &Arc<dyn Fft<f32>>,
    scratch: &mut [Complex32],
) {
    // Pack two real time-domain outputs into one complex inverse transform:
    // IFFT(L + iR) = left PCM + i * right PCM. The inputs' positive-frequency
    // halves define the negative halves by conjugate symmetry. This halves
    // inverse FFT work without changing the per-sample filter crossfade.
    let length = left.len();
    for bin in 0..=length / 2 {
        let l = left[bin];
        let r = right[bin];
        if bin == 0 || bin == length / 2 {
            left[bin] = Complex32::new(l.re, r.re);
        } else {
            left[bin] = Complex32::new(l.re - r.im, l.im + r.re);
            left[length - bin] = Complex32::new(l.re + r.im, -l.im + r.re);
        }
    }
    inverse.process_with_scratch(left, scratch);
    for (l, r) in left.iter_mut().zip(right) {
        *r = Complex32::new(l.im, 0.0);
        l.im = 0.0;
    }
}

fn prepare_filters_stereo(
    left: &[f32],
    right: &[f32],
    partition: usize,
    fft_len: usize,
    forward: &Arc<dyn Fft<f32>>,
) -> (Vec<Vec<Complex32>>, Vec<Vec<Complex32>>) {
    let mut work = vec![Complex32::new(0.0, 0.0); fft_len];
    let mut scratch = vec![Complex32::new(0.0, 0.0); forward.get_inplace_scratch_len()];
    let mut filters_left = Vec::new();
    let mut filters_right = Vec::new();
    prepare_filters_stereo_into(
        left,
        right,
        partition,
        fft_len,
        forward,
        &mut work,
        &mut scratch,
        &mut filters_left,
        &mut filters_right,
    );
    (filters_left, filters_right)
}

fn prepare_filters_stereo_into(
    left: &[f32],
    right: &[f32],
    partition: usize,
    fft_len: usize,
    forward: &Arc<dyn Fft<f32>>,
    work: &mut [Complex32],
    scratch: &mut [Complex32],
    filters_left: &mut Vec<Vec<Complex32>>,
    filters_right: &mut Vec<Vec<Complex32>>,
) {
    assert_eq!(left.len(), right.len());
    let count = left.len().div_ceil(partition);
    let bins = fft_len / 2 + 1;
    assert_eq!(work.len(), fft_len);
    filters_left.resize_with(count, || vec![Complex32::new(0.0, 0.0); bins]);
    filters_right.resize_with(count, || vec![Complex32::new(0.0, 0.0); bins]);
    for part in 0..count {
        let begin = part * partition;
        let end = (begin + partition).min(left.len());
        work.fill(Complex32::new(0.0, 0.0));
        for (i, (&l, &r)) in left[begin..end].iter().zip(&right[begin..end]).enumerate() {
            work[i] = Complex32::new(l, r);
        }
        if work[..end - begin]
            .iter()
            .any(|x| x.re != 0.0 || x.im != 0.0)
        {
            forward.process_with_scratch(work, scratch);
        }
        // Recover the two real-input transforms from conjugate mirror bins.
        for bin in 0..bins {
            let a = work[bin];
            let b = work[(fft_len - bin) % fft_len];
            filters_left[part][bin] = Complex32::new((a.re + b.re) * 0.5, (a.im - b.im) * 0.5);
            filters_right[part][bin] = Complex32::new((a.im + b.im) * 0.5, (b.re - a.re) * 0.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_inverse_preserves_independent_ears_and_silence() {
        for length in [2, 8, 2048] {
            for silent_right in [false, true] {
                let expected_l: Vec<_> = (0..length)
                    .map(|i| (i as f32 * 0.137).sin() * 0.4)
                    .collect();
                let expected_r: Vec<_> = (0..length)
                    .map(|i| {
                        if silent_right {
                            0.0
                        } else {
                            (i as f32 * 0.219).cos() * 0.2
                        }
                    })
                    .collect();
                let mut left: Vec<_> = expected_l.iter().map(|&x| Complex32::new(x, 0.0)).collect();
                let mut right: Vec<_> =
                    expected_r.iter().map(|&x| Complex32::new(x, 0.0)).collect();
                let mut planner = FftPlanner::new();
                let forward = planner.plan_fft_forward(length);
                let inverse = planner.plan_fft_inverse(length);
                forward.process(&mut left);
                forward.process(&mut right);
                let mut scratch = vec![Complex32::new(0.0, 0.0); inverse.get_inplace_scratch_len()];
                inverse_stereo(&mut left, &mut right, &inverse, &mut scratch);
                for i in 0..length {
                    assert!((left[i].re / length as f32 - expected_l[i]).abs() < 2e-6);
                    assert!((right[i].re / length as f32 - expected_r[i]).abs() < 2e-6);
                }
            }
        }
    }

    #[test]
    fn spectral_accumulation_matches_scalar_for_unaligned_and_partial_vectors() {
        for count in [0, 1, 3, 4, 7, 8, 17, 257, 513] {
            let input: Vec<_> = (0..count + 1)
                .map(|i| Complex32::new((i as f32 * 0.7).sin(), (i as f32 * 0.3).cos()))
                .collect();
            let hl: Vec<_> = input.iter().map(|v| *v * 0.17).collect();
            let hr: Vec<_> = input.iter().map(|v| v.conj() * -0.23).collect();
            let mut left = vec![Complex32::new(0.03, -0.02); count + 1];
            let mut right = left.clone();
            let mut expected_left = left.clone();
            let mut expected_right = right.clone();
            for _ in 0..5 {
                accumulate_stereo(
                    &mut left[1..],
                    &mut right[1..],
                    &input[1..],
                    &hl[1..],
                    &hr[1..],
                );
                for i in 1..=count {
                    expected_left[i] += input[i] * hl[i];
                    expected_right[i] += input[i] * hr[i];
                }
            }
            assert_eq!(left, expected_left, "left count={count}");
            assert_eq!(right, expected_right, "right count={count}");
        }
    }

    #[test]
    fn filter_transition_preserves_history_and_retargets_continuously() {
        let a = [1.0, 0.0, 0.5, 0.2, -0.3, 0.4, 0.2, 0.1];
        let b = [0.3, -0.2, 0.1, 0.4, 0.2, 0.1, -0.3, 0.5];
        let mut actual = StereoPartitionedConvolver::new(&a, &a, 4).unwrap();
        let mut reference_a = StereoPartitionedConvolver::new(&a, &a, 4).unwrap();
        let mut reference_b = StereoPartitionedConvolver::new(&b, &b, 4).unwrap();
        for block in 0..6 {
            if block == 1 {
                actual.transition_to(reference_b.prepared_filter(), 16);
            }
            if block == 3 {
                actual.transition_to(reference_a.prepared_filter(), 8);
            }
            let input = if block < 2 {
                [0.2, -0.3, 0.5, 0.1]
            } else {
                [0.0; 4]
            };
            let (mut out, mut right, mut out_a, mut right_a, mut out_b, mut right_b) =
                ([0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4]);
            actual.process_block(&input, &mut out, &mut right).unwrap();
            reference_a
                .process_block(&input, &mut out_a, &mut right_a)
                .unwrap();
            reference_b
                .process_block(&input, &mut out_b, &mut right_b)
                .unwrap();
            for i in 0..4 {
                let mix = match block {
                    0 => 0.0,
                    1 | 2 => ((block - 1) * 4 + i) as f32 / 16.0,
                    3 | 4 => 0.5 * (1.0 - ((block - 3) * 4 + i) as f32 / 8.0),
                    _ => 0.0,
                };
                let expected = out_a[i] * (1.0 - mix) + out_b[i] * mix;
                assert!((out[i] - expected).abs() < 1e-6, "block={block} sample={i}");
                assert!((right[i] - expected).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn short_directional_transition_avoids_a_block_length_phase_null() {
        let partition = 64;
        let initial = [1.0, 0.0, 0.0, 0.0];
        // At 8 kHz/48 kHz this three-sample delay is 180 degrees from initial.
        let target = [0.0, 0.0, 0.0, 1.0];
        let mut convolver = StereoPartitionedConvolver::new(&initial, &initial, partition).unwrap();
        let target = convolver.prepare_pair(&target, &target);
        let mut phase = 0.0_f32;
        let step = std::f32::consts::TAU / 6.0;
        let mut render = |convolver: &mut StereoPartitionedConvolver| {
            let input: Vec<_> = (0..partition)
                .map(|_| {
                    let sample = phase.sin();
                    phase += step;
                    sample
                })
                .collect();
            let mut left = vec![0.0; partition];
            let mut right = vec![0.0; partition];
            convolver
                .process_block(&input, &mut left, &mut right)
                .unwrap();
            left
        };
        render(&mut convolver);
        render(&mut convolver);
        convolver.transition_to(target, partition / 8);
        let moving = render(&mut convolver);
        let settled = render(&mut convolver);
        let rms = |samples: &[f32]| {
            (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32)
                .sqrt()
        };
        assert!(
            rms(&moving) / rms(&settled) > 0.9,
            "short motion transition still produced a broad phase null"
        );
    }

    #[test]
    fn reused_directional_preparation_matches_allocating_transitions() {
        let initial = [0.7, -0.2, 0.15, 0.05, -0.1, 0.03, 0.02, -0.01];
        let routes = [
            [0.2, 0.1, -0.3, 0.4, 0.05, -0.08, 0.02, 0.01],
            [-0.1, 0.3, 0.2, -0.25, 0.09, 0.04, -0.03, 0.02],
            [0.05, -0.07, 0.19, 0.08, -0.22, 0.06, 0.01, -0.04],
        ];
        let mut allocating = StereoPartitionedConvolver::new(&initial, &initial, 4).unwrap();
        let mut reused = StereoPartitionedConvolver::new(&initial, &initial, 4).unwrap();
        for (block, route) in routes.iter().enumerate() {
            let target = allocating.prepare_pair(route, route);
            allocating.transition_to(target, 7);
            reused.transition_to_pair(route, route, 7);
            let input: [f32; 4] =
                std::array::from_fn(|sample| ((block * 4 + sample) as f32 * 0.41).sin());
            let (mut expected_left, mut expected_right) = ([0.0; 4], [0.0; 4]);
            let (mut actual_left, mut actual_right) = ([0.0; 4], [0.0; 4]);
            allocating
                .process_block(&input, &mut expected_left, &mut expected_right)
                .unwrap();
            reused
                .process_block(&input, &mut actual_left, &mut actual_right)
                .unwrap();
            for ear in [
                (&expected_left, &actual_left),
                (&expected_right, &actual_right),
            ] {
                for (expected, actual) in ear.0.iter().zip(ear.1) {
                    assert!(
                        (expected - actual).abs() < 1e-6,
                        "expected={expected}, actual={actual}"
                    );
                }
            }
        }
    }

    fn direct(input: &[f32], ir: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; input.len() + ir.len() - 1];
        for (i, x) in input.iter().enumerate() {
            for (j, h) in ir.iter().enumerate() {
                out[i + j] += x * h;
            }
        }
        out
    }

    #[test]
    fn partitioned_stereo_matches_direct_convolution_across_blocks() {
        let left = vec![0.25, -0.5, 1.0, 0.125, -0.0625, 0.03, -0.01];
        let right = vec![-0.2, 0.75, 0.1, -0.25, 0.05, 0.02, 0.01];
        let input: Vec<f32> = (0..23)
            .map(|n| ((n * 17 % 11) as f32 - 5.0) / 7.0)
            .collect();
        let mut convolver = StereoPartitionedConvolver::new(&left, &right, 4).unwrap();
        let padded = input.len().next_multiple_of(4) + left.len().next_multiple_of(4);
        let mut rendered_l = Vec::new();
        let mut rendered_r = Vec::new();
        for offset in (0..padded).step_by(4) {
            let mut block = [0.0; 4];
            for index in 0..4 {
                block[index] = *input.get(offset + index).unwrap_or(&0.0);
            }
            let mut out_l = [0.0; 4];
            let mut out_r = [0.0; 4];
            convolver
                .process_block(&block, &mut out_l, &mut out_r)
                .unwrap();
            rendered_l.extend(out_l);
            rendered_r.extend(out_r);
        }
        for (actual, expected) in rendered_l.iter().zip(direct(&input, &left)) {
            assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
        }
        for (actual, expected) in rendered_r.iter().zip(direct(&input, &right)) {
            assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
        }
    }

    #[test]
    fn silence_drains_full_tail_and_preserves_reentry_and_additive_output() {
        let partition = 8;
        let left: Vec<f32> = (0..37).map(|n| (n as f32 * 0.7).sin() / 40.0).collect();
        let right: Vec<f32> = left.iter().rev().map(|sample| -*sample).collect();
        let mut input = vec![0.0; 256];
        input[3] = 0.8;
        input[9] = -0.4;
        input[151] = 0.7;
        input[159] = -0.2;
        let expected_left = direct(&input, &left);
        let expected_right = direct(&input, &right);
        let mut convolver = StereoPartitionedConvolver::new(&left, &right, partition).unwrap();
        for (block_index, block) in input.chunks_exact(partition).enumerate() {
            let mut out_left = vec![0.25; partition];
            let mut out_right = vec![-0.5; partition];
            convolver
                .process_block(block, &mut out_left, &mut out_right)
                .unwrap();
            for index in 0..partition {
                let at = block_index * partition + index;
                assert!(
                    (out_left[index] - 0.25 - expected_left[at]).abs() < 1e-5,
                    "left at {at}"
                );
                assert!(
                    (out_right[index] + 0.5 - expected_right[at]).abs() < 1e-5,
                    "right at {at}"
                );
            }
        }
        assert_eq!(convolver.silent_blocks, convolver.history.len() + 1);
        assert!(
            convolver
                .history
                .iter()
                .flatten()
                .all(|bin| *bin == Complex32::new(0.0, 0.0))
        );
    }

    #[test]
    fn reset_drops_tail_and_wakes_on_the_first_nonzero_sample() {
        let left = [0.5; 23];
        let right = [-0.25; 23];
        let mut convolver = StereoPartitionedConvolver::new(&left, &right, 8).unwrap();
        let mut out_left = [0.0; 8];
        let mut out_right = [0.0; 8];
        convolver
            .process_block(&[1.0; 8], &mut out_left, &mut out_right)
            .unwrap();
        convolver.reset();
        out_left.fill(0.0);
        out_right.fill(0.0);
        convolver
            .process_block(&[0.0; 8], &mut out_left, &mut out_right)
            .unwrap();
        assert_eq!(out_left, [0.0; 8]);
        assert_eq!(out_right, [0.0; 8]);
        convolver
            .process_block(
                &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                &mut out_left,
                &mut out_right,
            )
            .unwrap();
        assert!(out_left.iter().all(|sample| (*sample - 0.5).abs() < 1e-5));
        assert!(out_right.iter().all(|sample| (*sample + 0.25).abs() < 1e-5));
    }
}

#[cfg(test)]
mod reference_history_tests {
    use super::*;
    #[test]
    fn growing_to_a_real_delayed_tail_and_returning_to_dry_keeps_recent_history() {
        let mut long=vec![0.;80];long[0]=1.;long[31]=0.2;long[73]=-0.1;
        let half:Vec<_>=long.iter().map(|x|x*0.5).collect();
        let mut dry=StereoPartitionedConvolver::new(&[1.],&[0.5],16).unwrap();
        let mut wet=StereoPartitionedConvolver::new(&long,&half,16).unwrap();
        let mut switched=StereoPartitionedConvolver::new(&[1.],&[0.5],16).unwrap();
        for block in 0..22 {
            if block==3 {let f=switched.prepare_pair(&long,&half);switched.transition_to(f,32);}
            if block==13 {let f=switched.prepare_pair(&[1.],&[0.5]);switched.transition_to(f,32);}
            let input:Vec<_>=(0..16).map(|i|((block*16+i)as f32*0.19).cos()*0.03).collect();
            let mut outputs=Vec::new();
            for c in [&mut dry,&mut wet,&mut switched] {
                let(mut l,mut r)=(vec![0.;16],vec![0.;16]);c.process_block(&input,&mut l,&mut r).unwrap();outputs.push([l,r]);
            }
            let expected=if (9..13).contains(&block){Some(1)}else if block>=17{Some(0)}else{None};
            if let Some(expected)=expected {for(a,b)in outputs[expected].iter().flatten().zip(outputs[2].iter().flatten()){assert!((a-b).abs()<1e-7,"delayed tail/overlap mismatch in block {block}");}}
        }
    }
    #[test]
    fn padded_room_filter_growth_and_return_keep_overlap_and_samples() {
        let mut a=StereoPartitionedConvolver::new(&[1.],&[0.5],16).unwrap();
        let mut b=StereoPartitionedConvolver::new(&[1.],&[0.5],16).unwrap();
        let mut long=vec![0.;80];long[0]=1.;let mut half=long.clone();half[0]=0.5;
        for block in 0..18 {
            if block==3 {let f=b.prepare_pair(&long,&half);b.transition_to(f,32);}
            if block==11 {let f=b.prepare_pair(&[1.],&[0.5]);b.transition_to(f,32);}
            let x:Vec<_>=(0..16).map(|i|((block*16+i)as f32*0.13).sin()*0.1).collect();
            let(mut al,mut ar,mut bl,mut br)=(vec![0.;16],vec![0.;16],vec![0.;16],vec![0.;16]);
            a.process_block(&x,&mut al,&mut ar).unwrap();b.process_block(&x,&mut bl,&mut br).unwrap();
            for (x,y) in al.iter().chain(&ar).zip(bl.iter().chain(&br)){assert!((x-y).abs()<1e-7,"history lost in block {block}: {x}/{y}");}
        }
        assert_eq!(b.history.len(),5);
    }
}
