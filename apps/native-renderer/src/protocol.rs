use super::*;

/// Desktop decoder hosts can consume file controls without routing PCM through JS.
pub trait ControlExtension: Send + Sync {
    fn handle(&self, value: &serde_json::Value) -> bool;
}
static CONTROL_EXTENSION: std::sync::RwLock<Option<Arc<dyn ControlExtension>>> =
    std::sync::RwLock::new(None);
pub fn install_control_extension(handler: Arc<dyn ControlExtension>) {
    *CONTROL_EXTENSION.write().expect("control extension lock") = Some(handler);
}
pub fn has_control_extension() -> bool {
    CONTROL_EXTENSION
        .read()
        .expect("control extension lock")
        .is_some()
}

fn apply_object_events(state: &mut Engine, events: Vec<NativeObjectEvent>) {
    for event in events {
        let id = format!("obj:{}", event.id);
        if state.sources.contains_key(&id) {
            let applies_now = event.sample_pos <= state.sample_pos;
            let elapsed = state.sample_pos.saturating_sub(event.sample_pos);
            let ramp = event.ramp_duration;
            {
                let source = state.sources.get_mut(&id).expect("checked above");
                apply_object_event(source, state.sample_pos, event);
            }
            if applies_now {
                if elapsed > 0 {
                    let source = state.sources.get_mut(&id).expect("source still exists");
                    Engine::advance_source_envelopes(source, elapsed.min(u32::MAX as u64) as u32);
                }
                let _ =
                    state.route_source_now(&id, ramp.min(convolution::DEFAULT_PARTITION as u32));
            }
        } else {
            // Decoders can emit OAMD before the matching PCM declaration.
            // Preserve the codec timestamp and apply it when addSource arrives.
            state
                .pending_object_events
                .entry(id)
                .or_default()
                .push(event);
        }
    }
}

fn handle_command(
    state: &mut Engine,
    command: Command,
    fifo: &stereo_fifo::StereoFifo,
    telemetry: &RuntimeTelemetry,
) -> bool {
    let _perf = crate::performance::span("native.command", command_name(&command), 1);
    if state.authored.enabled
        && matches!(
            command_name(&command),
            "setHrtf"
                | "setReferenceMonitor"
                | "setCinema"
                | "setNearField"
                | "setSourceExtent"
                | "setObjectHrtf"
                | "setObjectRendering"
                | "setDirectionalHrtf"
                | "setStereoMode"
                | "setBinauralEq"
                | "clearHeadphoneCompensation"
                | "setMasterPreamp"
                | "setSpatialLayerGain"
                | "setComparisonGain"
                | "setSpeakerMutes"
                | "setMuted"
                | "setGain"
                | "setLfeMuted"
        )
    {
        write_event(&Event::Ack {
            command: command_name(&command),
            accepted: false,
            detail: Some("rendering is controlled by the current SDAR file"),
        });
        return true;
    }
    match command {
        Command::SetDownmixTrims { updates } => {
            let result = state.downmix_trims.queue(updates);
            write_event(&Event::Ack {
                command: "setDownmixTrims",
                accepted: result.is_ok(),
                detail: result.as_ref().err().map(String::as_str),
            });
        }
        Command::SetPerformance { enabled, path } => {
            let result = crate::performance::configure(enabled, path);
            write_event(&Event::Ack {
                command: "setPerformance",
                accepted: result.is_ok(),
                detail: result.as_ref().err().map(String::as_str),
            });
        }
        Command::SetRemoteSync {
            enabled,
            start_at_ms,
            stop_at_ms,
            buffer_ms,
        } => {
            let accepted = remote_sync::configure(enabled, start_at_ms, stop_at_ms);
            if accepted {
                remote_sync::set_buffer_ms(buffer_ms);
            }
            write_event(&Event::Ack {
                command: "setRemoteSync",
                accepted,
                detail: (!accepted).then_some("playout deadline is too late"),
            });
        }
        Command::SetRemoteEnd { sample } => {
            remote_audio::END_SAMPLE.store(sample, Ordering::Release);
            write_event(&Event::Ack {
                command: "setRemoteEnd",
                accepted: true,
                detail: None,
            });
        }
        Command::SetRemoteLocalMute { muted } => {
            remote_audio::LOCAL_MUTED.store(muted, Ordering::Release);
            write_event(&Event::Ack {
                command: "setRemoteLocalMute",
                accepted: true,
                detail: None,
            });
        }
        Command::SetRemoteOutput { address, token } => {
            output_manager::remote_request(address, token)
        }
        Command::ListOutputDevices => output_manager::request(None),
        Command::OpenAsioControlPanel => output_manager::control_panel(),
        Command::SetOutputDevice { settings } => output_manager::request(Some(settings)),
        Command::Hello { protocol } => write_event(&Event::Ack {
            command: "hello",
            accepted: protocol == PROTOCOL,
            detail: (protocol != PROTOCOL).then_some("protocol mismatch"),
        }),
        Command::Configure {
            sample_rate,
            channels,
        } => {
            let matches_device =
                sample_rate == state.output_sample_rate && channels == state.output_channels;
            write_event(&Event::Ack {
                command: "configure",
                accepted: matches_device,
                detail: (!matches_device)
                    .then_some("device format is fixed for this sidecar instance"),
            });
        }
        Command::AddSource { id, at, bed_label } => {
            if state.sources.len() >= MAX_SOURCES && !state.sources.contains_key(&id) {
                write_event(&Event::Ack {
                    command: "addSource",
                    accepted: false,
                    detail: Some("source limit"),
                });
            } else {
                let sample_pos = state.sample_pos;
                let source_id = id.clone();
                let object_id = source_id
                    .strip_prefix("obj:")
                    .and_then(|value| value.parse::<u32>().ok());
                let is_object = object_id.is_some();
                let pending = if is_object {
                    state
                        .pending_object_events
                        .remove(&source_id)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let authored_position = state
                    .authored
                    .bed_positions
                    .iter()
                    .find(|channel| channel.id == source_id)
                    .map(|channel| channel.position);
                let bed_route = (!is_object).then(|| {
                    bed_route_custom(
                        bed_label.as_deref().unwrap_or(""),
                        &state.vbap,
                        state.head_pose,
                        authored_position,
                    )
                });
                if let Some(existing) = state.sources.get_mut(&source_id) {
                    existing.remove_at = None;
                    if !is_object
                        && at.is_some_and(|at| at > sample_pos)
                        && existing.bed_label != bed_label
                    {
                        existing.bed_events.insert(
                            at.unwrap(),
                            bed_label.clone().unwrap_or_else(|| "Bed_0".into()),
                        );
                        write_event(&Event::Ack {
                            command: "addSource",
                            accepted: true,
                            detail: None,
                        });
                        return true;
                    }
                }
                let source = state.sources.entry(id).or_insert_with(|| Source {
                    gain: 1.0,
                    target_gain: 1.0,
                    ..Source::default()
                });
                source.kind = if is_object {
                    SourceKind::Object
                } else {
                    SourceKind::Bed
                };
                source.object_id = object_id;
                source.authored_bed_position = authored_position;
                if state.authored.enabled {
                    source.muted = state.authored.muted_sources.contains(&source_id);
                    if let Some(channel) = state
                        .authored
                        .bed_positions
                        .iter()
                        .find(|ch| ch.id == source_id)
                    {
                        source.gain = cinema::db(channel.gain_db);
                        source.target_gain = source.gain;
                        source.ramp_remaining = 0;
                    }
                }
                source.bed_label =
                    (!is_object).then(|| bed_label.unwrap_or_else(|| "Bed_0".into()));
                source.dolby_trim = Default::default();
                // Grace window: a brand-new source must survive the render
                // gate until its first PCM block proves activity, otherwise
                // object sources start muted forever (activity only renews
                // while a block actually renders).
                source.activity_until =
                    sample_pos + (state.output_sample_rate as f64 * 0.2).round() as u64;
                if is_object {
                    for event in pending {
                        apply_object_event(source, sample_pos, event);
                    }
                } else if let Some(route) = bed_route {
                    let is_new_route = source.bus_gains == [0.0; vbap::MAX_BUS_COUNT]
                        && source.bus_targets == [0.0; vbap::MAX_BUS_COUNT]
                        && source.lfe_gain == 0.0
                        && source.lfe_target == 0.0;
                    // Bed declarations may arrive before their first PCM block.
                    // The ring itself already gates audibility at the codec `at`
                    // timestamp, so apply the semantic route now rather than
                    // retaining a precomputed vector whose indices may become
                    // stale if the user changes the virtual room first.
                    Engine::set_source_route(source, route, if is_new_route { 0 } else { 32 });
                }
                let routed = if is_object {
                    state.route_source_now(&source_id, 0)
                } else {
                    Ok(())
                };
                // The final object declarations reveal whether an ADM master
                // needs the bounded shared-room capacity path.
                state.refresh_directional_hrtf();
                state.refresh_programme_output_makeup(!state.output_active || state.paused);
                write_event(&Event::Ack {
                    command: "addSource",
                    accepted: routed.is_ok(),
                    detail: routed.err().as_deref(),
                });
            }
        }
        Command::ObjectEvents { events } => {
            if events
                .iter()
                .any(|event| event.zone_exclusion.iter().any(|zone| !zone.valid()))
            {
                write_event(&Event::Ack {
                    command: "objectEvents",
                    accepted: false,
                    detail: Some("invalid ADM exclusion bounds"),
                });
                return true;
            }
            apply_object_events(state, events);
            write_event(&Event::Ack {
                command: "objectEvents",
                accepted: true,
                detail: None,
            });
        }
        Command::RemoveSource { id, at } => {
            if let Some(source) = state.sources.get_mut(&id) {
                source.remove_at = Some(at);
            }
            write_event(&Event::Ack {
                command: "removeSource",
                accepted: true,
                detail: None,
            });
        }
        Command::Feed { id, start, samples } => {
            ingest_pcm(state, &id, start, samples);
        }
        Command::HeadPose { orientation } => {
            let accepted = state.accept_head_pose(
                orientation,
                std::time::Instant::now(),
                0.0,
                fifo.available_read(),
            );
            write_event(&Event::Ack {
                command: "headPose",
                accepted,
                detail: (!accepted).then_some("invalid quaternion"),
            });
        }
        Command::SetHrtf { set, wet_weight } => {
            let personal = set.strip_prefix("hrtf-personal-").is_some_and(|id| {
                id.len() == 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
            let safe = matches!(
                set.strip_suffix("-dense")
                    .filter(|s| s.starts_with("hrtf-h") || *s == "hrtf-d2")
                    .unwrap_or(set.as_str()),
                "hrtf"
                    | "hrtf-dense"
                    | "hrtf-raw"
                    | "hrtf-dense-raw"
                    | "hrtf-ku100-reference"
                    | "hrtf-ku100-reference-dense"
                    | "hrtf-d2"
                    | "hrtf-h3"
                    | "hrtf-h4"
                    | "hrtf-h5"
                    | "hrtf-h6"
                    | "hrtf-h7"
                    | "hrtf-h8"
                    | "hrtf-h9"
                    | "hrtf-h10"
                    | "hrtf-h11"
                    | "hrtf-h12"
                    | "hrtf-h13"
                    | "hrtf-h14"
                    | "hrtf-h15"
                    | "hrtf-h16"
                    | "hrtf-h17"
                    | "hrtf-h18"
                    | "hrtf-h19"
                    | "hrtf-h20"
            );
            if !(safe || personal) || !wet_weight.is_finite() {
                write_event(&Event::Ack {
                    command: "setHrtf",
                    accepted: false,
                    detail: Some("invalid HRTF set or wet weight"),
                });
            } else {
                let root = if personal {
                    std::env::var_os("SDA_PERSONAL_HRTF_ROOT")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| Engine::hrtf_root().join("personal"))
                } else {
                    Engine::hrtf_root()
                };
                let manifest = root.join(&set).join("hrtf-set.json");
                match hrtf::NativeHrtfSet::load_calibrated(&manifest) {
                    Ok(loaded) if loaded.sample_rate == 48_000 => {
                        let prepared = state.replace_hrtf(loaded, wet_weight.clamp(0.0, 1.0));
                        write_event(&Event::Ack {
                            command: "setHrtf",
                            accepted: prepared.is_ok(),
                            detail: prepared.err().as_deref(),
                        });
                    }
                    Ok(_) => write_event(&Event::Ack {
                        command: "setHrtf",
                        accepted: false,
                        detail: Some("native renderer requires 48k HRTF assets"),
                    }),
                    Err(error) => write_event(&Event::Ack {
                        command: "setHrtf",
                        accepted: false,
                        detail: Some(&error),
                    }),
                }
            }
        }
        Command::SetSourceExtent { settings } => {
            let accepted = settings.valid();
            if accepted {
                state.source_extent = settings;
                let ids: Vec<_> = state.sources.keys().cloned().collect();
                for id in ids {
                    let _ = state.route_source_now(&id, 9600);
                }
            }
            write_event(&Event::Ack {
                command: "setSourceExtent",
                accepted,
                detail: if accepted {
                    None
                } else {
                    Some("invalid extent settings")
                },
            });
        }
        Command::SetBinauralEnabled { enabled } => {
            state.set_binaural_enabled(enabled);
            write_event(&Event::Ack {
                command: "setBinauralEnabled",
                accepted: true,
                detail: None,
            });
        }
        Command::SetObjectRendering { enabled } => {
            let result = state.set_object_rendering(enabled);
            write_event(&Event::Ack {
                command: "setObjectRendering",
                accepted: result.is_ok(),
                detail: result.as_ref().err().map(String::as_str),
            });
        }
        Command::SetDirectionalHrtf { enabled } => {
            state.set_directional_hrtf(enabled);
            write_event(&Event::Ack {
                command: "setDirectionalHrtf",
                accepted: true,
                detail: None,
            });
        }
        Command::SetProgramCodec { codec } => {
            let codec = codec.trim().to_ascii_lowercase();
            let accepted = !codec.is_empty()
                && codec.len() <= 32
                && codec
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
            if accepted {
                state.set_program_codec(codec);
            }
            write_event(&Event::Ack {
                command: "setProgramCodec",
                accepted,
                detail: (!accepted).then_some("invalid codec name"),
            });
        }
        Command::SetNearField { settings } => {
            let result = state.configure_near_field(settings);
            write_event(&Event::Ack {
                command: "setNearField",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetObjectHrtf { enabled } => {
            let result = state.set_direct_objects(enabled);
            write_event(&Event::Ack {
                command: "setObjectHrtf",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetStereoMode { mode } => {
            state.stereo_mode = mode;
            write_event(&Event::Ack {
                command: "setStereoMode",
                accepted: true,
                detail: None,
            });
        }
        Command::SetCinema { settings, profile } => {
            let result = profile
                .as_deref()
                .map(cinema::RoomProfile::load)
                .transpose()
                .and_then(|room| state.configure_room(settings, room.map(Arc::new)));
            write_event(&Event::Ack {
                command: "setCinema",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetLayout { layout } => {
            match vbap::LayoutId::parse(&layout) {
                Some(layout) => match state.set_layout(layout) {
                    Ok(()) => {
                        // Keep already synchronized program samples; the new graph
                        // takes effect on audio that has not been rendered yet.
                        if !remote_sync::ENABLED.load(Ordering::Acquire) {
                            state.render_epoch = state.render_epoch.wrapping_add(1);
                        }
                        write_event(&Event::Ack {
                            command: "setLayout",
                            accepted: true,
                            detail: None,
                        });
                    }
                    Err(error) => write_event(&Event::Ack {
                        command: "setLayout",
                        accepted: false,
                        detail: Some(&error),
                    }),
                },
                None => write_event(&Event::Ack {
                    command: "setLayout",
                    accepted: false,
                    detail: Some("unsupported virtual speaker layout"),
                }),
            }
        }
        Command::SetOutputActive { active } => {
            let accepted = !active || state.active_hrtf_set.is_some();
            if accepted && state.output_active != active {
                state.output_active = active;
                state.render_epoch = state.render_epoch.wrapping_add(1);
            }
            write_event(&Event::Ack {
                command: "setOutputActive",
                accepted,
                detail: (!accepted)
                    .then_some("configure a calibrated HRTF before enabling native output"),
            });
        }
        Command::StartAt { origin } => {
            let accepted = state.active_hrtf_set.is_some() && !state.sources.is_empty();
            if accepted {
                crate::performance::reset();
                state.sample_pos = origin;
                state.block_offset = 0;
                state.output_active = true;
                state.paused = false;
                // SeekReset published paused=true before startup PCM arrived.
                // StartAt must publish its resume too, including source activity.
                telemetry.paused.store(false, Ordering::Release);
                state.render_epoch = state.render_epoch.wrapping_add(1);
                if let Some(bus_renderer) = &mut state.bus_renderer {
                    bus_renderer.reset();
                }
                state.lfe_path.reset();
                state.hardware_lfe.reset();
                for chain in &mut state.hardware_stereo {
                    chain.reset();
                }
                for source in state.sources.values_mut() {
                    source.availability = 0.0;
                    source.availability_target = 0.0;
                    source.availability_ramp_remaining = 0;
                }
            }
            write_event(&Event::Ack {
                command: "startAt",
                accepted,
                detail: (!accepted).then_some("configure sources, calibrated HRTF, and prebuffer before starting native output"),
            });
        }
        Command::ClearHeadPose => {
            state.pose_predictor.reset();
            state.head_pose = None;
            state.pending_pose = None;
            state.last_pose_apply = None;
            state.pose_route_base = None;
            let ramp = if state.output_active && !state.paused {
                convolution::DEFAULT_PARTITION as u32
            } else {
                0
            };
            let ids: Vec<String> = state.sources.iter().map(|(id, _)| id.clone()).collect();
            for id in ids {
                let _ = state.route_source_now(&id, ramp);
            }
            write_event(&Event::Ack {
                command: "clearHeadPose",
                accepted: true,
                detail: None,
            });
        }
        Command::SetGain { id, gain, ramp, at } => {
            let sample_pos = state.sample_pos;
            if let Some(source) = state.sources.get_mut(&id) {
                let at = at.unwrap_or(sample_pos);
                if at > sample_pos {
                    source.gain_events.insert(
                        at,
                        GainEvent {
                            gain,
                            ramp: ramp.max(1),
                        },
                    );
                } else {
                    source.target_gain = gain;
                    source.ramp_remaining = ramp.max(1);
                    source.ramp_step = (gain - source.gain) / source.ramp_remaining as f32;
                }
                write_event(&Event::Ack {
                    command: "setGain",
                    accepted: true,
                    detail: None,
                });
            } else {
                write_event(&Event::Ack {
                    command: "setGain",
                    accepted: false,
                    detail: Some("unknown source"),
                });
            }
        }
        Command::SetMuted { id, muted, at } => {
            let sample_pos = state.sample_pos;
            if let Some(source) = state.sources.get_mut(&id) {
                let at = at.unwrap_or(sample_pos);
                if at > sample_pos {
                    source.mute_events.insert(at, muted);
                } else {
                    source.muted = muted;
                }
                write_event(&Event::Ack {
                    command: "setMuted",
                    accepted: true,
                    detail: None,
                });
            } else {
                write_event(&Event::Ack {
                    command: "setMuted",
                    accepted: false,
                    detail: Some("unknown source"),
                });
            }
        }
        Command::SetSpeakerMutes { names, focus } => {
            let focus = match focus {
                Some(super::SpeakerFocus::Single(name)) => vec![name],
                Some(super::SpeakerFocus::Multiple(names)) => names,
                None => Vec::new(),
            };
            state.set_speaker_monitor(names, focus);
            write_event(&Event::Ack {
                command: "setSpeakerMutes",
                accepted: true,
                detail: None,
            });
        }
        Command::SetLfeMuted { muted } => {
            state.lfe_muted = muted;
            // LFE is a direct path; clear its delayed/filter state so mute takes
            // effect at the control boundary instead of leaking a stale tail.
            if muted {
                state.lfe_path.reset();
            }
            write_event(&Event::Ack {
                command: "setLfeMuted",
                accepted: true,
                detail: None,
            });
        }
        Command::SetComparisonGain { gain_db } => {
            let accepted = gain_db.is_finite() && (-40.0..=0.0).contains(&gain_db);
            if accepted {
                state.comparison_target = cinema::db(gain_db);
            }
            write_event(&Event::Ack {
                command: "setComparisonGain",
                accepted,
                detail: None,
            });
        }
        Command::ConfigureAuthoredScene { scene } => {
            let result = state.configure_authored_scene(scene);
            write_event(&Event::Ack {
                command: "configureAuthoredScene",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetAuthoredProcessing { settings } => {
            let result = state.configure_authored_processing(settings);
            write_event(&Event::Ack {
                command: "setAuthoredProcessing",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetReferenceMonitor {
            id,
            layout,
            set,
            gain,
        } => {
            let listening = state.listening.settings();
            let result = prepare_reference_monitor(
                &set,
                &layout,
                &id,
                gain,
                listening.diffuse_field_tuning,
                listening.per_source_diffuse_field,
            )
            .and_then(|update| state.apply_spatial_cue_update(update));
            telemetry.publish_rendering_state(state);
            write_event(&Event::Ack {
                command: "setReferenceMonitor",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetListeningProfile { settings } => {
            let result = state.set_listening_profile(settings);
            write_event(&Event::Ack {
                command: "setListeningProfile",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetSpatialEnhancement { enabled } => {
            let result = state.set_spatial_enhancement(enabled);
            write_event(&Event::Ack {
                command: "setSpatialEnhancement",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetSpatialLayerGain { gain_db } => {
            let result = state.set_spatial_layer_gain_db(gain_db);
            write_event(&Event::Ack {
                command: "setSpatialLayerGain",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetMasterPreamp { gain_db } => {
            let result = state.set_master_preamp_db(gain_db);
            write_event(&Event::Ack {
                command: "setMasterPreamp",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
        }
        Command::SetVolume { volume } => {
            if volume.is_finite() {
                state.set_output_volume(volume, !state.output_active);
                write_event(&Event::Ack {
                    command: "setVolume",
                    accepted: true,
                    detail: None,
                });
            } else {
                write_event(&Event::Ack {
                    command: "setVolume",
                    accepted: false,
                    detail: Some("invalid volume"),
                });
            }
        }
        Command::SetAppleLoudness { enabled } => {
            state.apple_loudness = enabled;
            state.refresh_programme_output_makeup(!state.output_active || state.paused);
            write_event(&Event::Ack {
                command: "setAppleLoudness",
                accepted: true,
                detail: None,
            });
        }
        Command::SetProgramEnabled { enabled } => {
            state.program_enabled = if state.authored.enabled {
                !state.authored.programme_handled
            } else {
                enabled
            };
            state.set_program_target(state.program_metadata_gain, !state.output_active);
            write_event(&Event::Ack {
                command: "setProgramEnabled",
                accepted: true,
                detail: None,
            });
        }
        Command::SetProgramGain { gain, at } => {
            if !gain.is_finite() {
                write_event(&Event::Ack {
                    command: "setProgramGain",
                    accepted: false,
                    detail: Some("invalid program gain"),
                });
            } else {
                let gain = gain.clamp(0.0, 1000.0);
                let at = at.unwrap_or(state.sample_pos);
                if at > state.sample_pos {
                    state.program_events.insert(at, ProgramGainEvent { gain });
                } else {
                    state.program_metadata_gain = gain;
                    let immediate = !state.output_active;
                    state.set_program_target(gain, immediate);
                    if !immediate {
                        state.fast_forward_program_envelope(state.sample_pos.saturating_sub(at));
                    }
                }
                write_event(&Event::Ack {
                    command: "setProgramGain",
                    accepted: true,
                    detail: None,
                });
            }
        }
        Command::SetOutputDeviceProfile { profile } => {
            let result = state.set_output_device_profile(profile);
            write_event(&Event::Ack {
                command: "setOutputDeviceProfile",
                accepted: result.is_ok(),
                detail: Some(profile.id()),
            });
        }
        Command::ClearHeadphoneCompensation => match headphone::HeadphoneCompensation::bypass() {
            Ok(compensation) => {
                state
                    .headphone
                    .transition_to(compensation, state.output_sample_rate);
                if !remote_sync::ENABLED.load(Ordering::Acquire) {
                    state.render_epoch = state.render_epoch.wrapping_add(1);
                }
                write_event(&Event::Ack {
                    command: "clearHeadphoneCompensation",
                    accepted: true,
                    detail: None,
                });
            }
            Err(error) => write_event(&Event::Ack {
                command: "clearHeadphoneCompensation",
                accepted: false,
                detail: Some(&error),
            }),
        },
        Command::SetBinauralEq {
            low,
            mid,
            high,
            low_cut,
        } => {
            if !low.is_finite() || !mid.is_finite() || !high.is_finite() {
                write_event(&Event::Ack {
                    command: "setBinauralEq",
                    accepted: false,
                    detail: Some("invalid binaural EQ"),
                });
            } else {
                match StereoEq::new(state.output_sample_rate, [low, mid, high], low_cut) {
                    Ok(eq) => {
                        state.binaural_eq = eq;
                        write_event(&Event::Ack {
                            command: "setBinauralEq",
                            accepted: true,
                            detail: None,
                        });
                    }
                    Err(error) => write_event(&Event::Ack {
                        command: "setBinauralEq",
                        accepted: false,
                        detail: Some(&error),
                    }),
                }
            }
        }
        Command::Pause { paused } => {
            telemetry.paused.store(paused, Ordering::Release);
            if state.paused != paused {
                state.paused = paused;
                if remote_sync::ENABLED.load(Ordering::Acquire) {
                    // Keep both copies of queued program audio. The shared clock
                    // schedules the real consumers; pausing must not create an epoch.
                } else if remote_audio::HOST_SELECTED.load(Ordering::Acquire)
                    && !remote_audio::MIRROR_SELECTED.load(Ordering::Acquire)
                {
                    // Remote pause takes effect after the negotiated network
                    // buffer, preserving both queued program audio and FIFO.
                    telemetry.callback_output_enabled.store(
                        !paused && fifo.available_read() >= remote_audio::FRAMES,
                        Ordering::Release,
                    );
                } else {
                    // Pause freezes consumption; queued audio and the DSP
                    // envelopes already describe the same future samples.
                    // An epoch flush here skipped that reserve and resumed at
                    // the render head with a different loudness/limiter state.
                    // Re-enable an existing reserve even when it is already
                    // full (the render worker will not render another block).
                    telemetry.callback_output_enabled.store(
                        !paused && state.output_active && fifo.available_read() > 0,
                        Ordering::Release,
                    );
                }
            }
            write_event(&Event::Ack {
                command: "pause",
                accepted: true,
                detail: None,
            });
        }
        Command::SeekReset { origin, target } => {
            let accepted = target >= origin;
            if accepted {
                telemetry.clear_object_activity();
                remote_audio::END_SAMPLE.store(u64::MAX, Ordering::Release);
                state.reset_seek(origin, target);
                // A paused seek does not emit StartAt/Pause again. Publish its
                // reset state even when no render block will run while paused.
                telemetry.paused.store(true, Ordering::Release);
            }
            write_event(&Event::Ack {
                command: "seekReset",
                accepted,
                detail: (!accepted).then_some("seek target precedes preroll"),
            });
        }
        Command::Reset { origin } => {
            telemetry.clear_object_activity();
            remote_audio::END_SAMPLE.store(u64::MAX, Ordering::Release);
            state.reset_session(origin);
            write_event(&Event::Ack {
                command: "reset",
                accepted: true,
                detail: None,
            });
        }
        Command::Health => {
            let health = state.health(fifo, telemetry);
            state.level_probe_bed_sum = 0.0;
            state.level_probe_bed_samples = 0;
            state.level_probe_object_sum = 0.0;
            state.level_probe_object_samples = 0;
            write_event(&Event::Health(health));
        }
        Command::Shutdown => {
            output_manager::stop();
            write_event(&Event::Ack {
                command: "shutdown",
                accepted: true,
                detail: None,
            });
            return false;
        }
    }
    telemetry.publish_rendering_state(state);
    true
}

pub(super) fn apply_render_command(
    state: &mut Engine,
    command: render_command::RenderCommand,
    fifo: &stereo_fifo::StereoFifo,
    telemetry: &RuntimeTelemetry,
) -> bool {
    match command {
        render_command::RenderCommand::Command(command) => {
            handle_command(state, command, fifo, telemetry)
        }
        render_command::RenderCommand::TrackedHeadPose {
            orientation,
            sampled_at,
            output_latency_seconds,
        } => {
            state.accept_head_pose(
                orientation,
                sampled_at,
                output_latency_seconds,
                fifo.available_read(),
            );
            telemetry.publish_rendering_state(state);
            true
        }
        render_command::RenderCommand::OutputProfile { bank } => {
            let revision = bank.revision();
            let result = state.set_output_profile_bank(*bank);
            if result.is_err() {
                telemetry
                    .output_device_rejected_revision
                    .store(revision, Ordering::Release);
            }
            telemetry.publish_rendering_state(state);
            write_event(&Event::Ack {
                command: "setSdaHeadphone",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
            true
        }
        render_command::RenderCommand::ResetTrackingPrediction => {
            state.pose_predictor.reset();
            true
        }
        render_command::RenderCommand::TransportReset { epoch, command } => {
            state.transport_epoch = epoch;
            handle_command(state, command, fifo, telemetry)
        }
        render_command::RenderCommand::ObjectRendering {
            direct,
            directional,
        } => {
            if direct == directional {
                handle_command(
                    state,
                    Command::SetObjectRendering { enabled: direct },
                    fifo,
                    telemetry,
                )
            } else {
                state.bed_compatibility = false;
                handle_command(
                    state,
                    Command::SetDirectionalHrtf {
                        enabled: directional,
                    },
                    fifo,
                    telemetry,
                );
                handle_command(
                    state,
                    Command::SetObjectHrtf { enabled: direct },
                    fifo,
                    telemetry,
                )
            }
        }
        render_command::RenderCommand::AuthoredScene { scene, reply } => {
            let result = state.configure_authored_scene(*scene);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::HrtfPreset {
            set,
            wet,
            direct,
            directional,
            reply,
        } => {
            let result = state.configure_hrtf_preset(*set, wet, direct, directional);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::ListeningProfile { settings, reply } => {
            let result = state.set_listening_profile(settings);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::ReferenceMonitor { update } => {
            let result = if state.authored.enabled {
                Err("rendering is controlled by the current SDAR file".into())
            } else {
                state.apply_spatial_cue_update(*update)
            };
            telemetry.publish_rendering_state(state);
            write_event(&Event::Ack {
                command: "setReferenceMonitor",
                accepted: result.is_ok(),
                detail: result.err().as_deref(),
            });
            true
        }
        render_command::RenderCommand::SpatialCueGain { update, reply } => {
            let result = state.apply_spatial_cue_update(*update);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::Room {
            settings,
            profile,
            reply,
        } => {
            let result = state.configure_room(settings, profile);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::NearField { settings, reply } => {
            let result = state.configure_near_field(settings);
            telemetry.publish_rendering_state(state);
            let _ = reply.send(result);
            true
        }
        render_command::RenderCommand::Pcm { id, start, samples } => {
            ingest_pcm(state, &id, start, samples);
            true
        }
        render_command::RenderCommand::PcmBatch { start, entries } => {
            ingest_pcm_batch(state, start, entries);
            true
        }
        render_command::RenderCommand::PcmFrame {
            start,
            entries,
            events,
        } => {
            accept_pcm_frame(state, start, entries, events);
            true
        }
        render_command::RenderCommand::PcmFrameWithAck {
            start,
            entries,
            events,
            reply,
        } => {
            let accepted = accept_pcm_frame(state, start, entries, events);
            let _ = reply.send(accepted);
            true
        }
        render_command::RenderCommand::PcmFrameWithCompatibility {
            start,
            entries,
            events,
            compatibility,
            reply,
        } => {
            let accepted =
                accept_pcm_frame_with_compatibility(state, start, entries, events, compatibility);
            if let Some(reply) = reply {
                let _ = reply.send(accepted);
            }
            true
        }
        render_command::RenderCommand::HeadphoneFir {
            preamp,
            left,
            right,
        } => {
            match headphone::HeadphoneCompensation::new(&left, &right, preamp).and_then(
                |compensation| {
                    if compensation.active() && state.output_device.active() {
                        Err("output_profile_conflict: disable sdaheadphone first".into())
                    } else {
                        Ok(compensation)
                    }
                },
            ) {
                Ok(compensation) => {
                    state
                        .headphone
                        .transition_to(compensation, state.output_sample_rate);
                    if !remote_sync::ENABLED.load(Ordering::Acquire) {
                        state.render_epoch = state.render_epoch.wrapping_add(1);
                    }
                    write_event(&Event::Ack {
                        command: "setHeadphoneFir",
                        accepted: true,
                        detail: None,
                    });
                }
                Err(error) => write_event(&Event::Ack {
                    command: "setHeadphoneFir",
                    accepted: false,
                    detail: Some(&error),
                }),
            }
            true
        }
    }
}

fn object_scalar_gain(gain_db: f32) -> f32 {
    if gain_db <= -128.0 {
        return 0.0;
    }
    10.0_f32.powf(gain_db / 20.0)
}

fn apply_object_event(source: &mut Source, sample_pos: u64, event: NativeObjectEvent) {
    let ramp = event.ramp_duration;
    let distance_m = if event.distance_infinite {
        None
    } else {
        event
            .distance_m
            .filter(|distance| distance.is_finite() && *distance > 0.0)
    };
    if event.has_pos && event.pos.iter().all(|value| value.is_finite()) {
        let spatial = SpatialEvent {
            position: event.pos,
            spread: spatial::spread_from_size(event.size),
            extent: event.size.map(|v| {
                if v.is_finite() {
                    v.abs().clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }),
            diffuse: if event.diffuse.is_finite() {
                event.diffuse.clamp(0.0, 1.0)
            } else {
                0.0
            },
            horizontal_only: event.horizontal_only,
            zone_exclusion: event.zone_exclusion.into(),
            distance_infinite: event.distance_infinite,
            depth_only: false,
            distance_m,
            ramp,
        };
        if event.sample_pos > sample_pos {
            source.spatial_events.insert(event.sample_pos, spatial);
        } else {
            Engine::start_source_motion(source, spatial);
        }
    } else if event.distance_m.is_some() || event.distance_infinite {
        // A codec may update physical depth without changing the authored
        // bearing. Keep the current spatial fields and apply only depth.
        let spatial = SpatialEvent {
            position: source.position,
            spread: source.spread,
            extent: source.extent,
            diffuse: source.diffuse,
            horizontal_only: source.horizontal_only,
            zone_exclusion: source.zone_exclusion.clone(),
            distance_infinite: event.distance_infinite,
            depth_only: true,
            distance_m,
            ramp,
        };
        if event.sample_pos > sample_pos {
            source.spatial_events.insert(event.sample_pos, spatial);
        } else {
            Engine::start_source_motion(source, spatial);
        }
    }
    if event.gain_db.is_finite() {
        let gain = object_scalar_gain(event.gain_db);
        if event.sample_pos > sample_pos {
            source
                .gain_events
                .insert(event.sample_pos, GainEvent { gain, ramp });
        } else {
            source.target_gain = gain;
            source.ramp_remaining = ramp;
            source.ramp_step = if ramp == 0 {
                source.gain = gain;
                0.0
            } else {
                (gain - source.gain) / ramp as f32
            };
        }
    }
}

fn accept_pcm_frame_with_compatibility(
    state: &mut Engine,
    start: u64,
    entries: Vec<(String, Vec<f32>)>,
    events: Vec<NativeObjectEvent>,
    compatibility: [Vec<f32>; 2],
) -> bool {
    let samples = entries.first().map_or(0, |(_, pcm)| pcm.len());
    let valid = compatibility
        .iter()
        .all(|ear| ear.len() == samples && ear.iter().all(|v| v.is_finite()))
        && state
            .compatible_pcm
            .as_ref()
            .is_none_or(|plain| plain.can_write(state.sample_pos, start, samples));
    if !valid {
        write_event(&Event::BatchAck {
            start,
            samples: samples as u32,
            accepted: false,
            detail: Some("invalid compatible PCM"),
        });
        return false;
    }
    if !accept_pcm_frame(state, start, entries, events) {
        return false;
    }
    if start.saturating_add(samples as u64) > state.sample_pos {
        let plain = state
            .compatible_pcm
            .get_or_insert_with(crate::compatible_pcm::CompatiblePcm::new);
        plain.write(state.sample_pos, start, &compatibility);
    }
    true
}

// Both desktop IPC and mobile submission use this exact validation/commit path.
fn accept_pcm_frame(
    state: &mut Engine,
    start: u64,
    entries: Vec<(String, Vec<f32>)>,
    events: Vec<NativeObjectEvent>,
) -> bool {
    let samples = entries.first().map_or(0, |(_, pcm)| pcm.len());
    // Validate the entire transaction before changing metadata or PCM.
    let valid = events.len() <= 4096
        && events
            .iter()
            .all(|event| event.zone_exclusion.iter().all(|zone| zone.valid()))
        && !entries.is_empty()
        && entries.len() <= MAX_SOURCES
        && samples > 0
        && entries.iter().all(|(id, pcm)| {
            pcm.len() == samples
                && pcm.iter().all(|v| v.is_finite())
                && state.sources.get(id).is_some_and(|source| {
                    source.samples.can_write(state.sample_pos, start, pcm.len())
                })
        });
    if !valid {
        let keys: Vec<String> = state.sources.keys().take(4).cloned().collect();
        eprintln!(
            "batchAckState total={} keys={:?} want={:?}",
            state.sources.len(),
            keys,
            entries.first().map(|(id, _)| id.clone()),
        );
        let reason = if events.len() > 4096 {
            "events>4096"
        } else if let Some(event) = events
            .iter()
            .find(|event| !event.zone_exclusion.iter().all(|zone| zone.valid()))
        {
            "invalid zone"
        } else if entries.is_empty() {
            "empty entries"
        } else if entries.len() > MAX_SOURCES {
            "too many entries"
        } else if samples == 0 {
            "zero samples"
        } else {
            let mut detail = "ring/can_write";
            for (id, pcm) in &entries {
                if pcm.len() != samples {
                    detail = "len mismatch";
                    break;
                }
                if pcm.iter().any(|v| !v.is_finite()) {
                    detail = "non-finite";
                    break;
                }
                if state.sources.get(id).is_none() {
                    detail = "unknown source";
                    break;
                }
            }
            eprintln!("batchAckReject start={start} detail={detail}");
            detail
        };
        write_event(&Event::BatchAck {
            start,
            samples: samples as u32,
            accepted: false,
            detail: Some(&reason),
        });
    } else {
        // Do not reapply metadata when acknowledging a completed replay.
        if start.saturating_add(samples as u64) > state.sample_pos {
            apply_object_events(state, events);
        }
        ingest_pcm_batch(state, start, entries);
    }
    valid
}

fn ingest_pcm_batch(state: &mut Engine, start: u64, entries: Vec<(String, Vec<f32>)>) {
    let samples = entries.first().map_or(0, |(_, pcm)| pcm.len());
    let batch_samples = u32::try_from(samples).unwrap_or(u32::MAX);
    if entries.is_empty()
        || entries.len() > MAX_SOURCES
        || samples == 0
        || entries.iter().any(|(_, pcm)| pcm.len() != samples)
    {
        write_event(&Event::BatchAck {
            start,
            samples: batch_samples,
            accepted: false,
            detail: Some("invalid batch"),
        });
        return;
    }
    // A replayed batch whose every sample is already behind the codec clock is an
    // ACK race, not an error: the render worker consumed the earlier copy, the
    // reply may have been lost, and the player retried. Accept it idempotently
    // (writing is a no-op for consumed slots) instead of rejecting it and making
    // the player drop the frame's objects audibly.
    let fully_stale = state.sample_pos.saturating_sub(start)
        >= entries.first().map_or(0, |(_, pcm)| pcm.len() as u64)
        && entries
            .iter()
            .all(|(id, pcm)| pcm.len() <= MAX_PENDING_SAMPLES && state.sources.contains_key(id));
    if fully_stale {
        write_event(&Event::BatchAck {
            start,
            samples: batch_samples,
            accepted: true,
            detail: Some("stale replay accepted idempotently"),
        });
        return;
    }
    let known_sources = entries
        .iter()
        .all(|(id, pcm)| pcm.len() <= MAX_PENDING_SAMPLES && state.sources.contains_key(id));
    // A batch straddling the codec clock can still commit its future part. A
    // batch that is wholly unwritable ahead of the clock is a capacity error;
    // anything else unknown remains a source error.
    let valid =
        known_sources
            && entries.iter().all(|(id, pcm)| {
                state.sources.get(id).is_some_and(|source| {
                    source.samples.can_write(state.sample_pos, start, pcm.len())
                }) || state.sample_pos >= start + pcm.len() as u64
            });
    if !valid {
        write_event(&Event::BatchAck {
            start,
            samples: batch_samples,
            accepted: false,
            detail: Some("unknown source or source ring capacity"),
        });
        return;
    }
    state.pcm_coverage.insert(
        start.max(state.sample_pos),
        start.saturating_add(samples as u64),
    );
    for (id, _) in &entries {
        mark_source_arriving(state, id);
    }
    for (id, pcm) in entries {
        crate::performance::ingress(&id, start.max(state.sample_pos));
        crate::performance::sample(
            "pcm.scheduled_lead_ms",
            &id,
            start.saturating_sub(state.sample_pos) as f64 / 48.0,
            pcm.len() as u64,
        );
        let _perf = crate::performance::span("pcm.source_ingest", &id, pcm.len() as u64);
        let source = state
            .sources
            .get_mut(&id)
            .expect("batch pre-validation retains source");
        source.samples.write(state.sample_pos, start, &pcm);
    }
    write_event(&Event::BatchAck {
        start,
        samples: batch_samples,
        accepted: true,
        detail: None,
    });
}

/// PCM arrival means the host is feeding this source audibly: raise its
/// availability through the de-pop ramp. The desktop flow drives this from
/// the player's feed loop; engine-only hosts (mobile) rely on ingest itself.
fn mark_source_arriving(state: &mut Engine, id: &str) {
    if let Some(source) = state.sources.get_mut(id) {
        if source.availability_target < 1.0 {
            source.availability_target = 1.0;
            if source.availability_ramp_remaining == 0 {
                source.availability_ramp_remaining = 32;
                source.availability_step = (1.0 - source.availability) / 32.0;
            }
        }
    }
}

fn ingest_pcm(state: &mut Engine, id: &str, start: u64, samples: Vec<f32>) {
    let _perf = crate::performance::span("pcm.source_ingest", id, samples.len() as u64);
    crate::performance::ingress(id, start.max(state.sample_pos));
    let Some(source) = state.sources.get_mut(id) else {
        write_event(&Event::Ack {
            command: "feed",
            accepted: false,
            detail: Some("unknown source"),
        });
        return;
    };
    if !source
        .samples
        .can_write(state.sample_pos, start, samples.len())
    {
        write_event(&Event::Ack {
            command: "feed",
            accepted: false,
            detail: Some("source ring capacity"),
        });
        return;
    }
    source.samples.write(state.sample_pos, start, &samples);
    state.pcm_coverage.insert(
        start.max(state.sample_pos),
        start.saturating_add(samples.len() as u64),
    );
    mark_source_arriving(state, id);
    write_event(&Event::Ack {
        command: "feed",
        accepted: true,
        detail: None,
    });
}

fn read_exact_or_eof(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    let mut offset = 0;
    while offset < bytes.len() {
        let read = input.read(&mut bytes[offset..])?;
        if read == 0 {
            return Ok(offset == 0);
        }
        offset += read;
    }
    Ok(false)
}

fn read_u16(input: &mut impl Read) -> io::Result<u16> {
    let mut bytes = [0; 2];
    input.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(input: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    input.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn read_f32_taps(input: &mut impl Read, count: usize) -> io::Result<Vec<f32>> {
    let mut raw = vec![0_u8; count * 4];
    input.read_exact(&mut raw)?;
    let taps: Vec<f32> = raw
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect();
    if taps.iter().all(|tap| tap.is_finite()) {
        Ok(taps)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "non-finite headphone FIR tap",
        ))
    }
}

pub(super) fn read_frames(
    input: &mut impl Read,
    commands: &Arc<render_command::RenderCommandQueue>,
    telemetry: &RuntimeTelemetry,
) -> io::Result<()> {
    fn enqueue(
        queue: &render_command::RenderCommandQueue,
        command: render_command::RenderCommand,
    ) -> bool {
        queue.push(command).is_ok()
    }
    loop {
        let mut kind = [0_u8; 1];
        if read_exact_or_eof(input, &mut kind)? {
            return Ok(());
        }
        // A malformed frame used to bubble up and terminate the process, taking
        // playback with it. The writer can emit a torn frame under pipe
        // backpressure, so instead of exiting we report the frame and continue
        // with the next type byte: control commands self-heal on the next
        // submission, and PCM gaps fade through the availability ramp.
        let frame = read_frame(input, commands, telemetry, enqueue, kind[0]);
        if let Err(error) = frame {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                return Ok(());
            }
            write_event(&Event::Error {
                detail: format!("frame dropped: {error}"),
            });
        }
    }
}

/// Reads one frame. Returns Ok(false) when the shutdown command was processed.
fn read_frame(
    input: &mut impl Read,
    commands: &Arc<render_command::RenderCommandQueue>,
    telemetry: &RuntimeTelemetry,
    enqueue: fn(&render_command::RenderCommandQueue, render_command::RenderCommand) -> bool,
    kind: u8,
) -> io::Result<bool> {
    {
        match kind {
            FRAME_JSON => {
                let length = read_u32(input)? as usize;
                if length > NATIVE_RENDERER_MAX_JSON_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "JSON frame exceeds limit",
                    ));
                }
                let mut bytes = vec![0; length];
                input.read_exact(&mut bytes)?;
                let value: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                if value["type"] == "setSdaHeadphone" {
                    let revision = value["revision"].as_u64().unwrap_or(0);
                    let result = (|| -> Result<(), String> {
                        let bank = if value["path"].is_null() {
                            crate::output_device::Bank::identity(revision)
                        } else {
                            let path = value["path"].as_str().ok_or("invalid profile path")?;
                            let p = sda_headphone::read(std::path::Path::new(path))?;
                            crate::output_device::Bank::prepared(&p.prepared, revision)
                        };
                        commands
                            .push(render_command::RenderCommand::OutputProfile {
                                bank: Box::new(bank),
                            })
                            .map_err(|_| "output profile queue full".into())
                    })();
                    if let Err(e) = result {
                        write_event(&Event::Ack {
                            command: "setSdaHeadphone",
                            accepted: false,
                            detail: Some(&e),
                        });
                    }
                    return Ok(true);
                }
                if CONTROL_EXTENSION
                    .read()
                    .expect("control extension lock")
                    .as_ref()
                    .is_some_and(|handler| handler.handle(&value))
                {
                    return Ok(true);
                }
                let command = serde_json::from_value::<Command>(value)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                if let Command::Hello { protocol } = command {
                    write_event(&Event::Ack {
                        command: "hello",
                        accepted: protocol == PROTOCOL,
                        detail: (protocol != PROTOCOL).then_some("protocol mismatch"),
                    });
                    return Ok(true);
                }
                if let Command::SetRemoteSync {
                    enabled,
                    start_at_ms,
                    stop_at_ms,
                    buffer_ms,
                } = command
                {
                    // Clock gates must not wait behind convolution/profile builds.
                    let accepted = remote_sync::configure(enabled, start_at_ms, stop_at_ms);
                    if accepted {
                        remote_sync::set_buffer_ms(buffer_ms);
                    }
                    write_event(&Event::Ack {
                        command: "setRemoteSync",
                        accepted,
                        detail: (!accepted).then_some("playout deadline is too late"),
                    });
                    return Ok(true);
                }
                if let Command::SetReferenceMonitor {
                    id,
                    layout,
                    set,
                    gain,
                } = &command
                {
                    // HRIR parsing and FFT preparation stay on the control
                    // thread. The renderer publishes the applied DFE selection
                    // atomically; a racing update is rejected as stale by
                    // apply_spatial_cue_update instead of blocking audio.
                    let diffuse_field_mode = telemetry
                        .diffuse_field_mode
                        .load(Ordering::Acquire);
                    let diffuse_field_tuning = diffuse_field_mode != 0;
                    let per_source_diffuse_field = diffuse_field_mode == 2;
                    match prepare_reference_monitor(
                        set,
                        layout,
                        id,
                        *gain,
                        diffuse_field_tuning,
                        per_source_diffuse_field,
                    ) {
                        Ok(update) => {
                            if !enqueue(
                                commands,
                                render_command::RenderCommand::ReferenceMonitor {
                                    update: Box::new(update),
                                },
                            ) {
                                write_event(&Event::Ack {
                                    command: "setReferenceMonitor",
                                    accepted: false,
                                    detail: Some("render command queue is full"),
                                });
                            }
                        }
                        Err(error) => {
                            write_event(&Event::Ack {
                                command: "setReferenceMonitor",
                                accepted: false,
                                detail: Some(&error),
                            });
                        }
                    }
                    return Ok(true);
                }
                let name = command_name(&command);
                let shutdown = matches!(command, Command::Shutdown);
                if !enqueue(commands, render_command::RenderCommand::Command(command)) {
                    write_event(&Event::Ack {
                        command: name,
                        accepted: false,
                        detail: Some("render command queue is full"),
                    });
                } else if shutdown {
                    return Ok(false);
                }
            }
            FRAME_PCM => {
                let id_length = read_u16(input)? as usize;
                let start = read_u64(input)?;
                let count = read_u32(input)? as usize;
                if id_length == 0 || id_length > 128 || count > MAX_PENDING_SAMPLES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid PCM frame header",
                    ));
                }
                let mut raw_id = vec![0; id_length];
                input.read_exact(&mut raw_id)?;
                let id = String::from_utf8(raw_id)
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid source id"))?;
                let mut raw = vec![0; count * 4];
                input.read_exact(&mut raw)?;
                let samples: Vec<f32> = raw
                    .chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    .collect();
                if !enqueue(
                    commands,
                    render_command::RenderCommand::Pcm { id, start, samples },
                ) {
                    write_event(&Event::Ack {
                        command: "feed",
                        accepted: false,
                        detail: Some("render command queue is full"),
                    });
                }
            }
            FRAME_PCM_BATCH | b'F' => {
                let events = if kind == b'F' {
                    let length = read_u32(input)? as usize;
                    if length > 1024 * 1024 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "frame metadata exceeds limit",
                        ));
                    }
                    let mut bytes = vec![0; length];
                    input.read_exact(&mut bytes)?;
                    Some(
                        serde_json::from_slice::<Vec<NativeObjectEvent>>(&bytes)
                            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
                    )
                } else {
                    None
                };
                let start = read_u64(input)?;
                let entry_count = read_u16(input)? as usize;
                if entry_count == 0 || entry_count > MAX_SOURCES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid PCM batch entry count",
                    ));
                }
                let mut entries = Vec::with_capacity(entry_count);
                for _ in 0..entry_count {
                    let id_length = read_u16(input)? as usize;
                    let count = read_u32(input)? as usize;
                    if id_length == 0
                        || id_length > 128
                        || count == 0
                        || count > MAX_PENDING_SAMPLES
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid PCM batch entry header",
                        ));
                    }
                    let mut raw_id = vec![0; id_length];
                    input.read_exact(&mut raw_id)?;
                    let id = String::from_utf8(raw_id).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "invalid source id")
                    })?;
                    let mut raw = vec![0; count * 4];
                    input.read_exact(&mut raw)?;
                    let samples: Vec<f32> = raw
                        .chunks_exact(4)
                        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                        .collect();
                    entries.push((id, samples));
                }
                let samples = u32::try_from(entries.first().map_or(0, |(_, pcm)| pcm.len()))
                    .unwrap_or(u32::MAX);
                if !enqueue(
                    commands,
                    match events {
                        Some(events) => render_command::RenderCommand::PcmFrame {
                            start,
                            entries,
                            events,
                        },
                        None => render_command::RenderCommand::PcmBatch { start, entries },
                    },
                ) {
                    write_event(&Event::BatchAck {
                        start,
                        samples,
                        accepted: false,
                        detail: Some("render command queue is full"),
                    });
                }
            }
            FRAME_HEADPHONE_FIR => {
                let mut preamp_bytes = [0_u8; 4];
                input.read_exact(&mut preamp_bytes)?;
                let preamp = f32::from_le_bytes(preamp_bytes);
                let left_count = read_u32(input)? as usize;
                let right_count = read_u32(input)? as usize;
                if !preamp.is_finite()
                    || preamp <= 0.0
                    || left_count < 2
                    || right_count < 2
                    || left_count > MAX_HEADPHONE_FIR_TAPS
                    || right_count > MAX_HEADPHONE_FIR_TAPS
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid headphone FIR header",
                    ));
                }
                let left = read_f32_taps(input, left_count)?;
                let right = read_f32_taps(input, right_count)?;
                if !enqueue(
                    commands,
                    render_command::RenderCommand::HeadphoneFir {
                        preamp,
                        left,
                        right,
                    },
                ) {
                    write_event(&Event::Ack {
                        command: "setHeadphoneFir",
                        accepted: false,
                        detail: Some("render command queue is full"),
                    });
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unknown frame kind",
                ));
            }
        }
        Ok(true)
    }
}

fn prepare_reference_monitor(
    set: &str,
    layout: &str,
    id: &str,
    gain: f32,
    diffuse_field_tuning: bool,
    per_source_diffuse_field: bool,
) -> Result<crate::live_spatial_cues::PreparedCueUpdate, String> {
    if !matches!(set, "hrtf" | "hrtf-dense") {
        return Err("Reference monitor requires the shared HRTF profile".into());
    }
    let path = Engine::hrtf_root().join(set).join("hrtf-set.json");
    crate::live_spatial_cues::PreparedCueUpdate::load_reference_with_diffuse_field_mode(
        &path.to_string_lossy(),
        layout,
        id,
        gain,
        diffuse_field_tuning,
        per_source_diffuse_field,
    )
}

fn command_name(command: &Command) -> &'static str {
    match command {
        Command::SetDownmixTrims { .. } => "setDownmixTrims",
        Command::Hello { .. } => "hello",
        Command::Configure { .. } => "configure",
        Command::AddSource { .. } => "addSource",
        Command::RemoveSource { .. } => "removeSource",
        Command::Feed { .. } => "feed",
        Command::SetGain { .. } => "setGain",
        Command::SetMuted { .. } => "setMuted",
        Command::SetLfeMuted { .. } => "setLfeMuted",
        Command::SetSpeakerMutes { .. } => "setSpeakerMutes",
        Command::SetVolume { .. } => "setVolume",
        Command::SetMasterPreamp { .. } => "setMasterPreamp",
        Command::SetSpatialLayerGain { .. } => "setSpatialLayerGain",
        Command::SetSpatialEnhancement { .. } => "setSpatialEnhancement",
        Command::SetListeningProfile { .. } => "setListeningProfile",
        Command::SetAuthoredProcessing { .. } => "setAuthoredProcessing",
        Command::ConfigureAuthoredScene { .. } => "configureAuthoredScene",
        Command::SetComparisonGain { .. } => "setComparisonGain",
        Command::SetAppleLoudness { .. } => "setAppleLoudness",
        Command::SetProgramEnabled { .. } => "setProgramEnabled",
        Command::SetProgramGain { .. } => "setProgramGain",
        Command::SetBinauralEq { .. } => "setBinauralEq",
        Command::ClearHeadphoneCompensation => "clearHeadphoneCompensation",
        Command::SetOutputDeviceProfile { .. } => "setOutputDeviceProfile",
        Command::ObjectEvents { .. } => "objectEvents",
        Command::HeadPose { .. } => "headPose",
        Command::SetHrtf { .. } => "setHrtf",
        Command::SetReferenceMonitor { .. } => "setReferenceMonitor",
        Command::SetLayout { .. } => "setLayout",
        Command::SetProgramCodec { .. } => "setProgramCodec",
        Command::SetSourceExtent { .. } => "setSourceExtent",
        Command::SetNearField { .. } => "setNearField",
        Command::SetDirectionalHrtf { .. } => "setDirectionalHrtf",
        Command::SetBinauralEnabled { .. } => "setBinauralEnabled",
        Command::SetObjectRendering { .. } => "setObjectRendering",
        Command::SetObjectHrtf { .. } => "setObjectHrtf",
        Command::SetStereoMode { .. } => "setStereoMode",
        Command::SetCinema { .. } => "setCinema",
        Command::SetOutputActive { .. } => "setOutputActive",
        Command::StartAt { .. } => "startAt",
        Command::ClearHeadPose => "clearHeadPose",
        Command::Pause { .. } => "pause",
        Command::Reset { .. } => "reset",
        Command::SeekReset { .. } => "seekReset",
        Command::Health => "health",
        Command::Shutdown => "shutdown",
        Command::SetRemoteLocalMute { .. } => "setRemoteLocalMute",
        Command::SetRemoteEnd { .. } => "setRemoteEnd",
        Command::SetRemoteSync { .. } => "setRemoteSync",
        Command::SetRemoteOutput { .. } => "setRemoteOutput",
        Command::ListOutputDevices => "listOutputDevices",
        Command::OpenAsioControlPanel => "openAsioControlPanel",
        Command::SetPerformance { .. } => "setPerformance",
        Command::SetOutputDevice { .. } => "setOutputDevice",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pending_pose_waits_for_block_boundary_without_rebasing_audio() {
        let mut engine = Engine::new(48_000, 2);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        engine
            .replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
            .unwrap();
        engine.output_active = true;
        engine.paused = false;
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let old = [0.0, 0.0, 0.0, 1.0];
        let latest = [0.0, 0.0, 0.5, 0.8660254];
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: old },
            &fifo,
            &telemetry,
        );
        engine.render_into(&mut [0.0; 200], 2);
        assert_eq!(engine.block_offset, 100);
        let clock = engine.sample_pos;
        let epoch = engine.render_epoch;
        engine.last_pose_apply = Some(std::time::Instant::now());
        handle_command(
            &mut engine,
            Command::HeadPose {
                orientation: latest,
            },
            &fifo,
            &telemetry,
        );
        engine.last_pose_apply =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(21));
        let remaining = convolution::DEFAULT_PARTITION - engine.block_offset;
        engine.render_into(&mut vec![0.0; remaining * 2], 2);
        assert_eq!(engine.block_offset, 0);
        assert_eq!(engine.head_pose, Some(old));
        assert!(engine.pending_pose.is_some());
        assert_eq!(engine.sample_pos, clock + remaining as u64);
        engine.render_into(&mut [0.0; 2], 2);
        assert_eq!(engine.head_pose, spatial::normalize_quaternion(latest));
        assert!(engine.pending_pose.is_none());
        assert_eq!(engine.sample_pos, clock + remaining as u64 + 1);
        assert_eq!(
            engine.render_epoch, epoch,
            "pose update must not flush/rebase PCM"
        );
    }
    #[test]
    fn pending_pose_audio_matches_immediate_pose_at_same_render_boundary() {
        let make = || {
            let mut e = Engine::new(48_000, 2);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
            e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
                .unwrap();
            e.set_direct_objects(true).unwrap();
            e.set_directional_hrtf(true);
            e.set_program_codec("eac3".into());
            e.direct_mix = 1.0;
            e.output_active = true;
            e.paused = false;
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(10),
                position: [0.0, 1.0, 0.4],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            let samples: Vec<_> = (0..16384)
                .map(|n| ((n as f32 * 0.071).sin() + 0.3 * (n as f32 * 0.193).sin()) * 0.001)
                .collect();
            source.samples.write(0, 0, &samples);
            e.sources.insert("obj:10".into(), source);
            e.route_source_now("obj:10", 0).unwrap();
            e
        };
        let mut pending = make();
        let mut immediate = make();
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let old = [0.0, 0.0, 0.0, 1.0];
        let latest = [0.0, 0.0, 0.5, 0.8660254];
        for e in [&mut pending, &mut immediate] {
            handle_command(e, Command::HeadPose { orientation: old }, &fifo, &telemetry);
            e.render_into(&mut [0.0; 8192], 2);
        }
        let clock = pending.sample_pos;
        pending.last_pose_apply = Some(std::time::Instant::now());
        handle_command(
            &mut pending,
            Command::HeadPose {
                orientation: latest,
            },
            &fifo,
            &telemetry,
        );
        pending.last_pose_apply =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(21));
        immediate.last_pose_apply = None;
        handle_command(
            &mut immediate,
            Command::HeadPose {
                orientation: latest,
            },
            &fifo,
            &telemetry,
        );
        let mut a = vec![0.0; 16384];
        let mut b = a.clone();
        pending.render_into(&mut a, 2);
        immediate.render_into(&mut b, 2);
        assert_eq!(pending.sample_pos, clock + 8192);
        assert_eq!(pending.sample_pos, immediate.sample_pos);
        assert!(a.iter().all(|v| v.is_finite()));
        assert!(a.iter().any(|v| v.abs() > 1e-6));
        let error = a
            .iter()
            .zip(&b)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            error < 1e-6,
            "pending delivery changed audio vs equivalent immediate pose: {error}"
        );
    }
    #[test]
    fn pending_pose_latest_invalid_pause_resume_and_clear_contract() {
        let mut engine = Engine::new(48_000, 2);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        engine
            .replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
            .unwrap();
        engine.output_active = true;
        engine.paused = false;
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let old = [0.0, 0.0, 0.0, 1.0];
        let first = [0.0, 0.0, 0.25, 0.9682458];
        let latest = [0.0, 0.0, 0.5, 0.8660254];
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: old },
            &fifo,
            &telemetry,
        );
        engine.last_pose_apply = Some(std::time::Instant::now());
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: first },
            &fifo,
            &telemetry,
        );
        handle_command(
            &mut engine,
            Command::HeadPose {
                orientation: latest,
            },
            &fifo,
            &telemetry,
        );
        handle_command(
            &mut engine,
            Command::HeadPose {
                orientation: [f32::NAN, 0.0, 0.0, 1.0],
            },
            &fifo,
            &telemetry,
        );
        assert_eq!(engine.pending_pose, spatial::normalize_quaternion(latest));
        engine.last_pose_apply =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(21));
        engine.paused = true;
        let clock = engine.sample_pos;
        let mut output = [1.0; 2048];
        engine.render_into(&mut output, 2);
        assert!(output.iter().all(|v| *v == 0.0));
        assert_eq!(engine.sample_pos, clock);
        assert_eq!(engine.head_pose, Some(old));
        assert_eq!(engine.pending_pose, spatial::normalize_quaternion(latest));
        engine.paused = false;
        engine.render_into(&mut output, 2);
        assert_eq!(engine.head_pose, spatial::normalize_quaternion(latest));
        assert!(engine.pending_pose.is_none());
        engine.last_pose_apply = Some(std::time::Instant::now());
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: first },
            &fifo,
            &telemetry,
        );
        assert!(engine.pending_pose.is_some());
        handle_command(&mut engine, Command::ClearHeadPose, &fifo, &telemetry);
        engine.render_into(&mut output, 2);
        assert!(engine.head_pose.is_none());
        assert!(engine.pending_pose.is_none());
    }
    #[test]
    fn throttled_final_pose_is_applied_by_render_without_another_message() {
        let mut engine = Engine::new(48_000, 2);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        engine
            .replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
            .unwrap();
        engine.output_active = true;
        engine.paused = false;
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let old = [0.0, 0.0, 0.0, 1.0];
        let newest = [0.0, 0.0, 0.5, 0.8660254];
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: old },
            &fifo,
            &telemetry,
        );
        // Force the second delivery into the throttle window, without relying
        // on scheduler speed or a sleep in the regression.
        engine.last_pose_apply = Some(std::time::Instant::now());
        handle_command(
            &mut engine,
            Command::HeadPose {
                orientation: newest,
            },
            &fifo,
            &telemetry,
        );
        assert_eq!(engine.head_pose, Some(old));
        assert_eq!(engine.pending_pose, spatial::normalize_quaternion(newest));
        engine.last_pose_apply =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(21));
        engine.render_into(&mut [0.0; 2048], 2);
        assert_eq!(
            engine.head_pose,
            spatial::normalize_quaternion(newest),
            "last throttled pose stuck after motion stops"
        );
        assert!(engine.pending_pose.is_none());
    }
    #[test]
    fn live_hrtf_preset_preserves_clock_pause_pcm_and_epoch() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/native-renderer/hrtf-assets");
        let mut engine = Engine::new(48000, 2);
        engine.sample_pos = 12345;
        engine.render_epoch = 77;
        engine.paused = true;
        engine.head_pose = Some([0.0, 0.2, 0.0, 0.98]);
        engine.output_gain = 0.72;
        engine.near_field.enabled = true;
        engine.sources.insert(
            "obj:7".into(),
            Source {
                gain: 0.8,
                target_gain: 0.8,
                ..Source::default()
            },
        );
        engine
            .sources
            .get_mut("obj:7")
            .unwrap()
            .samples
            .write(12345, 12345, &[0.3, -0.2]);
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        for (directory, wet, direct, directional) in [
            ("hrtf-dense-raw", 0.0, true, true),
            ("hrtf", 0.04, true, true),
            ("hrtf-dense", 0.04, true, true),
        ] {
            let set =
                hrtf::NativeHrtfSet::load_calibrated(&root.join(directory).join("hrtf-set.json"))
                    .unwrap();
            let (reply, ack) = std::sync::mpsc::channel();
            assert!(apply_render_command(
                &mut engine,
                render_command::RenderCommand::HrtfPreset {
                    set: Box::new(set),
                    wet,
                    direct,
                    directional,
                    reply
                },
                &fifo,
                &telemetry
            ));
            ack.recv().unwrap().unwrap();
            assert_eq!(engine.sample_pos, 12345);
            assert_eq!(
                engine.render_epoch, 77,
                "preset must not trigger a FIFO flush or rebase"
            );
            assert!(engine.paused);
            assert_eq!(engine.head_pose, Some([0.0, 0.2, 0.0, 0.98]));
            assert_eq!(engine.output_gain, 0.72);
            assert_eq!(engine.sources["obj:7"].gain, 0.8);
            assert!(engine.sources["obj:7"].samples.has_at(12345));
            assert!(engine.sources["obj:7"].samples.has_at(12346));
            assert!(
                !engine.near_field.enabled
                    && !engine.cinema.enabled
                    && engine.room_profile.is_none()
            );
            assert_eq!(engine.hrtf_wet_weight, wet);
            assert_eq!(engine.direct_objects, direct);
            assert_eq!(engine.directional_hrtf, directional);
        }
    }

    #[test]
    fn clear_pose_removes_old_throttle_and_accepts_new_reference_immediately() {
        let mut engine = Engine::new(48_000, 2);
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let old = [0.0, 0.0, 0.5, 0.8660254];
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: old },
            &fifo,
            &telemetry,
        );
        handle_command(&mut engine, Command::ClearHeadPose, &fifo, &telemetry);
        assert!(engine.head_pose.is_none());
        assert!(engine.pending_pose.is_none());
        assert!(engine.last_pose_apply.is_none());
        assert!(engine.pose_route_base.is_none());
        let zero = [0.0, 0.0, 0.0, 1.0];
        handle_command(
            &mut engine,
            Command::HeadPose { orientation: zero },
            &fifo,
            &telemetry,
        );
        assert_eq!(engine.head_pose, Some(zero));
        assert_eq!(engine.pose_route_base, Some(zero));
    }

    #[test]
    fn remote_clock_gate_bypasses_the_render_command_queue() {
        let json = br#"{"type":"setRemoteSync","enabled":false}"#;
        let mut bytes = (json.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(json);
        let queue = Arc::new(render_command::RenderCommandQueue::new(1));
        assert!(
            read_frame(
                &mut bytes.as_slice(),
                &queue,
                &RuntimeTelemetry::default(),
                |_, _| panic!("clock gate entered DSP queue"),
                FRAME_JSON
            )
            .unwrap()
        );
        assert_eq!(queue.len(), 0);
    }
    #[test]
    fn reference_monitor_is_prepared_before_entering_the_render_queue() {
        let json = br#"{"type":"setReferenceMonitor","id":"","layout":"2.0","set":"hrtf","gain":1.0}"#;
        let mut bytes = (json.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(json);
        let queue = Arc::new(render_command::RenderCommandQueue::new(2));
        assert!(
            read_frame(
                &mut bytes.as_slice(),
                &queue,
                &RuntimeTelemetry::default(),
                |queue, command| queue.push(command).is_ok(),
                FRAME_JSON
            )
            .unwrap()
        );
        assert!(matches!(
            queue.pop(),
            Some(render_command::RenderCommand::ReferenceMonitor { .. })
        ));
        assert_eq!(queue.len(), 0);
    }
    #[test]
    fn authored_extent_preserves_axes_and_event_clock() {
        let mut source = crate::Source::default();
        let event: crate::NativeObjectEvent = serde_json::from_value(serde_json::json!({
            "id":7,"samplePos":48000,"hasPos":true,"pos":[0,1,0],"gainDb":0,
            "size":[0.2,0.4,0.8],"diffuse":0.3,"rampDuration":128
        }))
        .unwrap();
        super::apply_object_event(&mut source, 0, event);
        assert_eq!(source.extent, [0.0; 3]);
        let queued = source.spatial_events.remove(&48000).unwrap();
        assert_eq!(queued.extent, [0.2, 0.4, 0.8]);
        crate::Engine::start_source_motion(&mut source, queued);
        crate::Engine::advance_source_envelopes(&mut source, 64);
        assert_eq!(source.extent, [0.1, 0.2, 0.4]);
        crate::Engine::advance_source_envelopes(&mut source, 64);
        assert_eq!(source.extent, [0.2, 0.4, 0.8]);
    }
    use super::*;

    #[test]
    #[ignore = "requires SDA_ADM_BENCHMARK metadata from a local 24-bit ADM WAV"]
    fn benchmark_adm_file() {
        use std::io::{Read, Seek, SeekFrom, Write};
        let metadata_path = std::env::var("SDA_ADM_BENCHMARK")
            .expect("set SDA_ADM_BENCHMARK to the BwfMetadata JSON path");
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(metadata_path).unwrap()).unwrap();
        assert_eq!(metadata["format"]["bits"], 24);
        assert_eq!(metadata["format"]["sampleRate"], 48000);
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut engine = Engine::new(48000, 2);
        engine.set_program_codec("adm".into());
        engine.active_hrtf_set = Some(
            hrtf::NativeHrtfSet::load_calibrated(&root.join("apps/web/public/hrtf/hrtf-set.json"))
                .unwrap(),
        );
        engine.rebuild_bus_renderer().unwrap();
        engine.output_active = true;
        engine.directional_hrtf = std::env::var_os("SDA_ADM_CONTINUOUS").is_some();
        let labels: Vec<String> = serde_json::from_value(metadata["labels"].clone()).unwrap();
        let object_channels = metadata["adm"]["objectChannels"].as_array().unwrap();
        let mut ids = Vec::new();
        for (channel, label) in labels.iter().enumerate() {
            let object = object_channels
                .iter()
                .find(|o| o["channel"].as_u64() == Some(channel as u64));
            let object_id = object.map(|o| o["id"].as_u64().unwrap() as u32);
            let id = object_id.map_or_else(|| format!("bed:{channel}"), |id| format!("obj:{id}"));
            let mut source = Source {
                kind: if object_id.is_some() {
                    SourceKind::Object
                } else {
                    SourceKind::Bed
                },
                object_id,
                bed_label: object_id.is_none().then(|| label.clone()),
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            };
            if object_id.is_none() {
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
            }
            engine.sources.insert(id.clone(), source);
            ids.push(id);
        }
        // The production protocol refreshes this after every source
        // declaration. This offline fixture inserts directly, so mirror the
        // final declaration boundary before preparing renderers.
        engine.refresh_directional_hrtf();
        let seconds = std::env::var("SDA_ADM_BENCHMARK_SECONDS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(20);
        let frames = (seconds * 48000)
            .min(metadata["dataSize"].as_u64().unwrap() as usize / (labels.len() * 3));
        let events: Vec<NativeObjectEvent> =
            serde_json::from_value(metadata["adm"]["events"].clone()).unwrap();
        for event in events.into_iter().filter(|e| e.sample_pos < frames as u64) {
            apply_object_event(
                engine
                    .sources
                    .get_mut(&format!("obj:{}", event.id))
                    .unwrap(),
                0,
                event,
            );
        }
        for id in &ids {
            engine.route_source_now(id, 0).unwrap();
        }
        engine.set_direct_objects(true).unwrap();
        engine.direct_mix = 1.0;
        let mut file = std::fs::File::open(root.join(metadata["path"].as_str().unwrap())).unwrap();
        file.seek(SeekFrom::Start(metadata["dataOffset"].as_u64().unwrap()))
            .unwrap();
        let mut bytes = vec![0_u8; convolution::DEFAULT_PARTITION * labels.len() * 3];
        let mut times = Vec::new();
        let mut checksum = 0.0_f64;
        let mut dump = std::env::var("SDA_ADM_DUMP")
            .ok()
            .map(|path| std::io::BufWriter::new(std::fs::File::create(path).unwrap()));
        let solo = std::env::var("SDA_ADM_SOLO").ok();
        for block in 0..frames / convolution::DEFAULT_PARTITION {
            file.read_exact(&mut bytes).unwrap();
            for (channel, id) in ids.iter().enumerate() {
                let pcm: [f32; convolution::DEFAULT_PARTITION] = std::array::from_fn(|i| {
                    let offset = (i * labels.len() + channel) * 3;
                    let value = i32::from_le_bytes([
                        0,
                        bytes[offset],
                        bytes[offset + 1],
                        bytes[offset + 2],
                    ]) >> 8;
                    value as f32 / 8388608.0
                });
                let pcm = if solo.as_ref().is_some_and(|solo| solo != id) {
                    [0.0; convolution::DEFAULT_PARTITION]
                } else {
                    pcm
                };
                engine.sources.get_mut(id).unwrap().samples.write(
                    engine.sample_pos,
                    engine.sample_pos,
                    &pcm,
                );
            }
            let mut output = [0.0; convolution::DEFAULT_PARTITION * 2];
            let start = Instant::now();
            engine.render_into(&mut output, 2);
            if block >= 20 {
                times.push(start.elapsed().as_secs_f64() * 1e6);
            }
            assert!(output.iter().all(|v| v.is_finite()));
            checksum += output.iter().map(|v| *v as f64).sum::<f64>();
            if let Some(dump) = &mut dump {
                for value in output {
                    dump.write_all(&value.to_le_bytes()).unwrap();
                }
            }
        }
        eprintln!("render stages ms: {:?}", engine.profile_ms);
        times.sort_by(f64::total_cmp);
        eprintln!(
            "ADM file sources={} seconds={seconds} mean_us={:.1} p95_us={:.1} max_us={:.1} budget_us={:.1} checksum={checksum:.9}",
            ids.len(),
            times.iter().sum::<f64>() / times.len() as f64,
            times[times.len() * 95 / 100],
            times[times.len() - 1],
            convolution::DEFAULT_PARTITION as f64 / 48000.0 * 1e6
        );
    }

    #[test]
    fn zones_validate_before_mutation_and_preserve_scheduled_state() {
        let mut engine = Engine::new(48_000, 2);
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let value = serde_json::json!({"id": 7, "samplePos": 128, "hasPos": true, "pos": [-1, 1, 0], "gainDb": 0,
            "size": [0,0,0], "rampDuration": 0, "zoneExclusion": [{"type":"cartesian","min":[-1,-1,-1],"max":[-0.1,1,1]}]});
        let event: NativeObjectEvent = serde_json::from_value(value.clone()).unwrap();
        let mut source = Source {
            kind: SourceKind::Object,
            ..Default::default()
        };
        apply_object_event(&mut source, 0, event);
        assert!(source.zone_exclusion.is_empty());
        let scheduled = source.spatial_events.remove(&128).unwrap();
        assert!(Engine::start_source_motion(&mut source, scheduled));
        let zone = source.zone_exclusion.clone();
        let gains =
            bus_renderer::route_zoned(&engine.vbap, source.position, None, 0.0, 0.0, false, &zone);
        for (i, gain) in gains.iter().enumerate().take(engine.vbap.bus_count()) {
            let (az, el) = engine.vbap.speaker_direction(i);
            if zone[0].contains(az, el) {
                assert_eq!(*gain, 0.0);
            }
        }
        engine.sources.insert("obj:7".into(), source);
        let mut invalid = value;
        invalid["zoneExclusion"][0]["max"][0] = serde_json::json!(-2);
        assert!(handle_command(
            &mut engine,
            Command::ObjectEvents {
                events: vec![serde_json::from_value(invalid).unwrap()]
            },
            &fifo,
            &telemetry
        ));
        assert_eq!(engine.sources["obj:7"].zone_exclusion, zone);
    }

    #[test]
    fn repeated_bed_labels_preserve_independent_pcm_sources() {
        let mut engine = Engine::new(48_000, 2);
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        for id in ["bed:0", "bed:1"] {
            handle_command(
                &mut engine,
                Command::AddSource {
                    id: id.into(),
                    at: Some(0),
                    bed_label: Some("L".into()),
                },
                &fifo,
                &telemetry,
            );
        }
        ingest_pcm_batch(
            &mut engine,
            0,
            vec![("bed:0".into(), vec![0.1]), ("bed:1".into(), vec![0.2])],
        );
        assert_eq!(engine.sources.len(), 2);
        assert_eq!(
            engine.sources["bed:0"].bus_gains,
            engine.sources["bed:1"].bus_gains
        );
        assert_eq!(
            engine.sources.get_mut("bed:0").unwrap().samples.take(0),
            Some(0.1)
        );
        assert_eq!(
            engine.sources.get_mut("bed:1").unwrap().samples.take(0),
            Some(0.2)
        );
    }

    #[test]
    fn adm_128_tracks_accept_an_atomic_pcm_batch() {
        let mut engine = Engine::new(48_000, 2);
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        for id in 0..128 {
            handle_command(
                &mut engine,
                Command::AddSource {
                    id: format!("obj:{id}"),
                    at: Some(0),
                    bed_label: None,
                },
                &fifo,
                &telemetry,
            );
        }
        assert_eq!(engine.sources.len(), 128);
        ingest_pcm_batch(
            &mut engine,
            0,
            (0..128)
                .map(|id| (format!("obj:{id}"), vec![0.25]))
                .collect(),
        );
        for source in engine.sources.values_mut() {
            assert_eq!(source.samples.take(0), Some(0.25));
        }
        handle_command(
            &mut engine,
            Command::AddSource {
                id: "obj:128".into(),
                at: Some(0),
                bed_label: None,
            },
            &fifo,
            &telemetry,
        );
        assert_eq!(engine.sources.len(), 128);
    }

    #[test]
    fn object_event_default_duration_preserves_explicit_adm_jumps() {
        let mut value = serde_json::json!({
            "id": 7, "samplePos": 0, "hasPos": true, "pos": [1, 0, 0],
            "gainDb": -6, "size": [0, 0, 0]
        });
        let legacy: NativeObjectEvent = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(legacy.ramp_duration, DEFAULT_OBJECT_RAMP);
        value["rampDuration"] = serde_json::json!(0);
        let jump: NativeObjectEvent = serde_json::from_value(value).unwrap();
        assert_eq!(jump.ramp_duration, 0);

        let mut source = Source::default();
        apply_object_event(&mut source, 0, jump);
        assert_eq!(source.position, [1.0, 0.0, 0.0]);
        assert!(source.motion.is_none());
        assert!((source.gain - 10.0_f32.powf(-6.0 / 20.0)).abs() < 1e-6);
        assert_eq!(source.ramp_remaining, 0);
        assert_eq!(source.ramp_step, 0.0);
    }

    #[test]
    fn direction_only_atmos_coordinates_do_not_change_authored_loudness() {
        for pos in [[0.0, -0.25, 0.0], [1.0, -1.0, 0.0]] {
            let event: NativeObjectEvent = serde_json::from_value(serde_json::json!({
                "id": 12, "samplePos": 0, "hasPos": true, "pos": pos,
                "gainDb": 0, "size": [0, 0, 0], "rampDuration": 0
            }))
            .unwrap();
            let mut source = Source {
                kind: SourceKind::Object,
                ..Source::default()
            };
            apply_object_event(&mut source, 0, event);
            assert_eq!(source.distance_m, None);
            assert!((source.gain - 1.0).abs() < 1e-6, "position={pos:?}");
            Engine::advance_distance_gain(&mut source, 48_000);
            assert!(
                (source.distance_gain - 1.0).abs() < 1e-6,
                "position={pos:?}"
            );
        }
    }

    #[test]
    fn explicit_atmos_distance_controls_depth_without_using_direction_length() {
        let event: NativeObjectEvent = serde_json::from_value(serde_json::json!({
            "id": 12, "samplePos": 0, "hasPos": true, "pos": [1, -1, 0],
            "gainDb": 0, "size": [0, 0, 0], "distanceM": 0.5,
            "rampDuration": 0
        }))
        .unwrap();
        let mut source = Source {
            kind: SourceKind::Object,
            ..Source::default()
        };
        apply_object_event(&mut source, 0, event);
        assert_eq!(source.distance_m, Some(0.5));
        assert!((source.gain - 1.0).abs() < 1e-6);
        Engine::advance_distance_gain(&mut source, 48_000);
        assert!((source.distance_gain - 2.0).abs() < 1e-5);
    }

    #[test]
    fn explicit_infinite_distance_cannot_become_near_when_manual_mapping_is_enabled() {
        for has_pos in [false, true] {
            for disable_fast in [false, true] {
                let mut engine = Engine::new(48000, 2);
                let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../web/public/hrtf/hrtf-set.json");
                engine
                    .replace_hrtf(
                        hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap(),
                        0.0,
                    )
                    .unwrap();
                engine.set_direct_objects(true).unwrap();
                engine.set_directional_hrtf(true);
                engine
                    .configure_near_field(near_field::Settings {
                        enabled: true,
                        metres_per_unit: 1.0,
                    })
                    .unwrap();
                engine.paused = false;
                engine.output_active = true;
                engine.direct_mix = 1.0;
                engine.disable_fast_objects = disable_fast;
                let mut source = Source {
                    kind: SourceKind::Object,
                    position: [0.25, 0.0, 0.0],
                    distance_m: Some(0.3),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Default::default()
                };
                let samples: Vec<_> = (0..8192).map(|i| 0.01 * (i as f32 * 0.05).sin()).collect();
                source.samples.write(0, 0, &samples);
                let event: NativeObjectEvent = serde_json::from_value(serde_json::json!({
                    "id":1,"samplePos":0,"hasPos":has_pos,"pos":[0.25,0,0],
                    "gainDb":0,"size":[0,0,0],"distanceInfinite":true,"rampDuration":0
                }))
                .unwrap();
                apply_object_event(&mut source, 0, event);
                engine.sources.insert("obj:1".into(), source);
                engine.route_source_now("obj:1", 0).unwrap();
                let mut output = vec![0.0; 16384];
                engine.render_into(&mut output, 2);
                assert_eq!(engine.sources["obj:1"].distance_m, None);
                assert_eq!(
                    engine.sources["obj:1"].near_target, [1.0; 2],
                    "explicit infinity was reinterpreted as close ADM coordinates; hasPos={has_pos}"
                );
                assert!(engine.sources["obj:1"].distance_infinite);
            }
        }
    }

    #[test]
    fn queued_distance_only_update_preserves_the_existing_object_trajectory() {
        for infinite in [false, true] {
            for scheduled in [false, true] {
                let mut source = Source {
                    kind: SourceKind::Object,
                    position: [0.0, 1.0, 0.0],
                    ..Default::default()
                };
                let moving: NativeObjectEvent = serde_json::from_value(serde_json::json!({
                    "id":1,"samplePos":0,"hasPos":true,"pos":[1,0,0],
                    "gainDb":0,"size":[0,0,0],"rampDuration":1024
                }))
                .unwrap();
                apply_object_event(&mut source, 0, moving);
                let depth: NativeObjectEvent = serde_json::from_value(serde_json::json!({
                    "id":1,"samplePos":if scheduled{512}else{0},"hasPos":false,"pos":[0,0,0],
                    "gainDb":0,"size":[0,0,0],"distanceM":if infinite{None}else{Some(0.5)},
                    "distanceInfinite":infinite,"rampDuration":128
                }))
                .unwrap();
                apply_object_event(&mut source, 0, depth);
                if scheduled {
                    assert!(!source.distance_infinite);
                    assert_eq!(source.distance_m, None);
                }
                Engine::advance_source_envelopes(&mut source, 512);
                assert_eq!(source.position, [0.5, 0.5, 0.0]);
                if scheduled {
                    let (at, event) = source.spatial_events.pop_first().unwrap();
                    assert_eq!(at, 512);
                    Engine::start_source_motion(&mut source, event);
                }
                assert_eq!(source.motion.as_ref().unwrap().ramp, 512);
                Engine::advance_source_envelopes(&mut source, 512);
                assert_eq!(
                    source.position,
                    [1.0, 0.0, 0.0],
                    "depth-only metadata reset the authored Cartesian motion"
                );
                assert_eq!(source.distance_m, if infinite { None } else { Some(0.5) });
                assert_eq!(source.distance_infinite, infinite);
            }
        }
    }

    #[test]
    fn rejected_pcm_batch_does_not_partially_write_any_source() {
        let mut engine = Engine::new(48_000, 2);
        engine.sources.insert("obj:1".into(), Source::default());

        ingest_pcm_batch(
            &mut engine,
            100,
            vec![("obj:1".into(), vec![0.25]), ("unknown".into(), vec![0.5])],
        );

        assert_eq!(
            engine.sources.get_mut("obj:1").unwrap().samples.take(100),
            None
        );
    }
}

#[cfg(test)]
mod near_field_tests {
    use super::*;
    use crate::near_field::Settings;
    #[test]
    fn near_field_protocol_validates_and_preserves_direct_preference() {
        let mut e = crate::Engine::new(48000, 2);
        let fifo = crate::stereo_fifo::StereoFifo::new(48000);
        let telemetry = crate::RuntimeTelemetry::default();
        handle_command(
            &mut e,
            crate::Command::SetNearField {
                settings: Settings {
                    enabled: true,
                    metres_per_unit: 0.5,
                },
            },
            &fifo,
            &telemetry,
        );
        assert!(e.near_field.enabled);
        assert!(!e.direct_objects);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        e.replace_hrtf(
            crate::hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(),
            0.0,
        )
        .unwrap();
        assert!(e.near_field.enabled);
        assert_eq!(e.near_field.metres_per_unit, 0.5);
        handle_command(
            &mut e,
            crate::Command::SetNearField {
                settings: Settings {
                    enabled: false,
                    metres_per_unit: f32::NAN,
                },
            },
            &fifo,
            &telemetry,
        );
        assert!(e.near_field.enabled);
        assert_eq!(e.near_field.metres_per_unit, 0.5);
    }
}

#[cfg(test)]
mod mobile_frame_ack_tests {
    use super::*;

    #[test]
    fn mobile_ack_validates_the_whole_desktop_transaction_before_metadata_changes() {
        let mut engine = Engine::new(48000, 2);
        let fifo = crate::stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        handle_command(
            &mut engine,
            Command::AddSource {
                id: "obj:42".into(),
                at: Some(0),
                bed_label: None,
            },
            &fifo,
            &telemetry,
        );
        let original = engine.sources["obj:42"].position;
        for accepted in [false, true] {
            let (reply, received) = std::sync::mpsc::channel();
            let id = if accepted { "obj:42" } else { "obj:missing" };
            let event = NativeObjectEvent::from_decoder_contract(
                42,
                0,
                true,
                [0.25, -0.5, 0.0],
                -6.0,
                [0.0; 3],
                Some(0.35),
                false,
                128,
            );
            assert!(apply_render_command(
                &mut engine,
                render_command::RenderCommand::PcmFrameWithAck {
                    start: 0,
                    entries: vec![(id.into(), vec![0.25; 1536])],
                    events: vec![event],
                    reply,
                },
                &fifo,
                &telemetry
            ));
            assert_eq!(received.recv().unwrap(), accepted);
            if !accepted {
                assert_eq!(engine.sources["obj:42"].position, original);
            }
            assert_eq!(
                engine.pcm_coverage.available(0, 1536),
                if accepted { 1536 } else { 0 }
            );
        }
    }
}

// Shared by the desktop protocol and mobile commands; retain one room DSP graph.
impl Engine {
    pub fn configure_room(
        &mut self,
        settings: cinema::Settings,
        room: Option<Arc<cinema::RoomProfile>>,
    ) -> Result<(), String> {
        let candidate = self.active_hrtf_set.clone().ok_or("HRTF is not ready")?;
        self.configure_room_with_hrtf(settings, room, candidate, self.hrtf_wet_weight)?;
        // An explicit desktop menu action supersedes the portable override.
        self.profile_monitor_active = false;
        self.profile_monitor_baseline = None;
        write_event(&Event::MonitorState {
            settings: &self.cinema.monitor,
            profile_owned: false,
        });
        Ok(())
    }

    /// Existing mobile presets all disable room/near-field. Build the complete
    /// replacement graph before publishing; retain sources, PCM, pause and clocks.
    pub fn configure_hrtf_preset(
        &mut self,
        candidate: crate::hrtf::NativeHrtfSet,
        wet: f32,
        direct: bool,
        directional: bool,
    ) -> Result<(), String> {
        if !wet.is_finite() || !(0.0..=1.0).contains(&wet) {
            return Err("invalid HRTF wet weight".into());
        }
        let epoch = self.render_epoch;
        let mut settings = cinema::Settings::default();
        if self.profile_monitor_active {
            settings.monitor = self.cinema.monitor.clone();
        }
        self.configure_room_with_hrtf(settings, None, candidate, wet)?;
        // A preset swap is not a seek: do not flush PCM or rebase callback clocks.
        self.render_epoch = epoch;
        self.near_field.enabled = false;
        self.bed_compatibility = !direct && !directional;
        self.set_directional_hrtf(directional);
        // Source renderers are rebuilt lazily at the next audio block, just as
        // after configure_room. No fallible mutation after publishing the graph.
        self.direct_objects = direct;
        self.bed_compatibility = !direct && !directional;
        self.lfe_path.reset();
        Ok(())
    }

    pub(crate) fn configure_room_with_hrtf(
        &mut self,
        settings: cinema::Settings,
        room: Option<Arc<cinema::RoomProfile>>,
        mut candidate: crate::hrtf::NativeHrtfSet,
        wet: f32,
    ) -> Result<(), String> {
        settings.validate()?;
        let settings = settings.for_render();
        let listening = self.listening.settings();
        candidate.set_diffuse_field_mode(
            listening.diffuse_field_tuning,
            listening.per_source_diffuse_field,
        )?;
        candidate.configure_cinema(settings.clone(), room.clone());
        candidate.configure_spatial_cues(self.layout)?;
        let wet = candidate.effective_wet(wet);
        let bus = bus_renderer::BusRenderer::new(&candidate, &self.vbap, wet)?;
        self.apply_hrtf_presentation_defaults(&candidate)?;
        self.hrtf_wet_weight = wet;
        self.cinema = settings;
        self.hardware_lfe = crate::hardware::Chain::new(&self.cinema.monitor.hardware);
        self.hardware_stereo =
            std::array::from_fn(|_| crate::hardware::Chain::new(&self.cinema.monitor.hardware));
        let sub_delay = (if self.cinema.enabled {
            self.cinema
                .speakers
                .get("LFE")
                .map_or(0, |s| (s.delay_ms * 48.0).round() as usize)
        } else {
            0
        }) + self.cinema.monitor.delay("LFE");
        self.cinema_sub_delay = vec![0.0; sub_delay];
        self.cinema_sub_cursor = 0;
        self.cinema_bass_delay.fill(0.0);
        self.room_profile = room;
        self.publish_hrtf_set(candidate);
        self.bus_renderer = Some(bus);
        self.stereo_dry_bus = None;
        for source in self.sources.values_mut() {
            source.direct = None;
            source.continuous = None;
            source.continuous_mix = 0.0;
            source.bass_split = None;
        }
        self.direct_mix = 0.0;
        if !remote_sync::ENABLED.load(Ordering::Acquire) {
            self.render_epoch = self.render_epoch.wrapping_add(1);
        }
        Ok(())
    }
}

impl Engine {
    pub fn configure_near_field(
        &mut self,
        settings: crate::near_field::Settings,
    ) -> Result<(), String> {
        if !settings.valid() {
            return Err("invalid near-field settings".into());
        }
        if settings.enabled && self.active_hrtf_set.is_some() {
            let preference = self.direct_objects;
            let result = self.set_direct_objects(true);
            self.direct_objects = preference;
            result?;
        }
        self.near_field = settings;
        Ok(())
    }
}

#[cfg(test)]
mod pause_resume_tests {
    use super::*;
    fn wait_for(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "render worker acknowledgement timed out"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    struct StopWorker(Arc<RuntimeTelemetry>);
    impl Drop for StopWorker {
        fn drop(&mut self) {
            self.0.shutdown_requested.store(true, Ordering::Release);
        }
    }
    #[test]
    fn pause_resume_retains_exact_queued_audio_and_presentation_clock() {
        let fifo = Arc::new(stereo_fifo::StereoFifo::new(4096));
        let commands = Arc::new(render_command::RenderCommandQueue::new(32));
        let telemetry = Arc::new(RuntimeTelemetry::default());
        let _stop = StopWorker(telemetry.clone());
        let expected: Vec<f32> = (0..2048)
            .flat_map(|i| {
                let x = (i as f32 * 0.13).sin() * 0.02;
                [x, -x * 0.7]
            })
            .collect();
        assert_eq!(fifo.push(&expected), 2048);
        telemetry
            .callback_output_enabled
            .store(true, Ordering::Release);
        telemetry
            .callback_consumed_sample_pos
            .store(12000, Ordering::Release);
        let mut engine = Engine::new(48000, 2);
        engine.output_active = true;
        // Represents rendered reserve ahead of the audible cursor.
        engine.sample_pos = 14048;
        spawn_render_worker(engine, commands.clone(), fifo.clone(), telemetry.clone());
        assert!(
            commands
                .push(render_command::RenderCommand::Command(Command::Pause {
                    paused: true
                }))
                .is_ok()
        );
        wait_for(|| {
            telemetry.paused.load(Ordering::Acquire)
                && !telemetry.callback_output_enabled.load(Ordering::Acquire)
        });
        assert_eq!(
            telemetry
                .callback_consumed_sample_pos
                .load(Ordering::Acquire),
            12000,
            "pause must not jump the audible cursor to the render head"
        );
        assert!(
            !fifo.apply_flush_from_consumer(),
            "pause must not discard rendered programme audio"
        );
        assert_eq!(fifo.available_read(), 2048);
        let mut callback = callback_output::CallbackOutput::new(48000, 1024);
        let mut silence = vec![[1.; 2]; 480];
        assert_eq!(callback.fill(&fifo, false, 480, |i, v| silence[i] = v), 0);
        assert!(silence.iter().all(|v| *v == [0.; 2]));
        assert_eq!(fifo.available_read(), 2048);
        assert!(
            commands
                .push(render_command::RenderCommand::Command(Command::Pause {
                    paused: false
                }))
                .is_ok()
        );
        wait_for(|| {
            !telemetry.paused.load(Ordering::Acquire)
                && telemetry.callback_output_enabled.load(Ordering::Acquire)
        });
        assert!(!fifo.apply_flush_from_consumer());
        let mut actual = vec![0.; expected.len()];
        let count = callback.fill(&fifo, true, 2048, |i, v| {
            actual[i * 2..i * 2 + 2].copy_from_slice(&v)
        });
        assert_eq!(count, 2048);
        assert_eq!(
            actual, expected,
            "resume must retain full pre-pause gain and queued samples"
        );
        record_callback(&telemetry, Instant::now(), 2048, count, true);
        assert_eq!(
            telemetry
                .callback_consumed_sample_pos
                .load(Ordering::Acquire),
            14048
        );
    }
    #[test]
    fn pause_preserves_loudness_envelopes_and_only_reset_creates_a_new_epoch() {
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        let mut e = Engine::new(48000, 2);
        e.set_spatial_enhancement(true).unwrap();
        e.program_enabled = true;
        e.set_program_target(0.25, true);
        for i in 0..48000 {
            let x = (i as f32 * 0.13).sin() * 0.9;
            e.process_final_output([x, -x * 0.7]);
        }
        e.output_active = true;
        e.paused = false;
        let clock = e.sample_pos;
        let epoch = e.render_epoch;
        let gain = e.output_dynamics.gain_db();
        let program = e.program_gain;
        let peak = e.peak_guard.diagnostic_gain();
        for paused in [true, true, false, false, true, false] {
            handle_command(&mut e, Command::Pause { paused }, &fifo, &telemetry);
            assert_eq!(e.sample_pos, clock);
            assert_eq!(e.render_epoch, epoch);
            assert_eq!(e.output_dynamics.gain_db(), gain);
            assert_eq!(e.program_gain, program);
            assert_eq!(e.peak_guard.diagnostic_gain(), peak);
        }
        assert!(
            !telemetry.callback_output_enabled.load(Ordering::Acquire),
            "empty reserve must await normal prebuffer"
        );
        handle_command(&mut e, Command::Reset { origin: 20000 }, &fifo, &telemetry);
        assert_ne!(
            e.render_epoch, epoch,
            "seek/reset must still flush stale audio"
        );
    }
}

#[cfg(test)]
mod monitor_master_gate_tests {
    use super::*;
    fn configured(master: bool, hardware: bool) -> Engine {
        let mut e = Engine::new(48000, 2);
        let mut settings = cinema::Settings::default();
        settings.monitor.enabled = master;
        settings.monitor.hardware.enabled = hardware;
        settings.monitor.hardware.input_db = 3.;
        e.configure_room_with_hrtf(
            settings,
            None,
            crate::hrtf::NativeHrtfSet::synthetic(16, 128, 128).unwrap(),
            0.04,
        )
        .unwrap();
        e
    }
    #[test]
    fn monitor_master_off_bypasses_stored_hardware_gain_and_keeps_output_protection() {
        let mut saved = cinema::Settings::default();
        saved.monitor.hardware.enabled = true;
        saved.monitor.hardware.input_db = 3.;
        assert!(!saved.clone().for_render().monitor.hardware.enabled);
        assert!(saved.monitor.hardware.enabled);
        assert_eq!(saved.monitor.hardware.input_db, 3.);
        let mut stale = configured(false, true);
        let mut bypass = configured(false, false);
        assert!(!stale.cinema.monitor.hardware.enabled);
        assert!(
            !stale
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .cinema
                .monitor
                .hardware
                .enabled
        );
        for i in 0..8192 {
            let x = (i as f32 * 0.13).sin() * 0.9;
            assert_eq!(stale.hardware_stereo[0].process(x), x);
            assert_eq!(stale.hardware_lfe.process(x), x);
            assert_eq!(
                stale.process_final_output([x, x * 0.7]),
                bypass.process_final_output([x, x * 0.7])
            );
        }
    }
    #[test]
    fn monitor_master_on_keeps_the_explicit_hardware_effect() {
        let mut e = configured(true, true);
        assert!(e.cinema.monitor.hardware.enabled);
        let mut last = 0.;
        for _ in 0..4096 {
            last = e.hardware_stereo[0].process(0.1);
        }
        assert!(
            last > 0.13 && last < 0.16,
            "explicit +3 dB should remain active: {last}"
        );
    }
}

#[cfg(test)]
mod diffuse_field_hrtf_publish_tests {
    use super::*;

    #[test]
    fn preset_and_room_publication_preserve_prepared_diffuse_field_bank() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine
            .replace_hrtf(
                crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(),
                0.0,
            )
            .unwrap();
        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        let source = Source {
            kind: SourceKind::Bed,
            bed_label: Some("FrontLeft".into()),
            ..Default::default()
        };
        engine.sources.insert("bed:left".into(), source);
        engine.route_source_now("bed:left", 0).unwrap();

        engine
            .configure_hrtf_preset(
                crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(),
                0.0,
                true,
                false,
            )
            .unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );

        engine
            .configure_room_with_hrtf(
                cinema::Settings::default(),
                None,
                crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(),
                0.0,
            )
            .unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
    }
}

#[cfg(test)]
mod seek_activity_restart_tests {
    use super::*;
    #[test]
    fn seek_restart_publishes_running_state_before_activity_is_polled() {
        let mut state = Engine::new(48000, 2);
        state
            .replace_hrtf(hrtf::NativeHrtfSet::synthetic(16, 128, 128).unwrap(), 0.0)
            .unwrap();
        let fifo = stereo_fifo::StereoFifo::new(4096);
        let telemetry = RuntimeTelemetry::default();
        handle_command(
            &mut state,
            Command::SeekReset {
                origin: 96000,
                target: 102144,
            },
            &fifo,
            &telemetry,
        );
        assert!(telemetry.paused.load(Ordering::Acquire));
        handle_command(
            &mut state,
            Command::AddSource {
                id: "obj:7".into(),
                at: None,
                bed_label: None,
            },
            &fifo,
            &telemetry,
        );
        handle_command(
            &mut state,
            Command::StartAt { origin: 96000 },
            &fifo,
            &telemetry,
        );
        assert!(!state.paused);
        assert!(
            !telemetry.paused.load(Ordering::Acquire),
            "audible resumed transport must not suppress sounding IDs as paused"
        );
        let source = state.sources.get_mut("obj:7").unwrap();
        source.activity_until = 103000;
        state.queue_object_activity_snapshot(102144);
        state.emit_consumed_object_activity(102144, &telemetry);
        assert_eq!(
            telemetry.sounding_object_ids(),
            vec![7],
            "activity must reach the UI without a second user pause/resume"
        );
    }
}

#[cfg(test)]
#[path = "head_tracking_audio_tests.rs"]
mod head_tracking_audio_tests;
