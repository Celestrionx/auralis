use crate::model::{
    AutomationCurve, AutomationLane, AutomationPoint, AutomationTarget, Bus, DrumKitPreset,
    DrumVoice, EqBand, EqBandKind, FilterEnvelope, FilterSweepMode, FxAutomationParam, FxConfig,
    GlideMode, InstrumentConfig, MetalNetworkConfig, MultibandBandConfig, NoteEvent, Send, SendTap,
    Song, SynthTimbre, TailTrimConfig, Track, Waveform,
};
use crate::sampler::{
    cubic_interpolate, get_or_load_sample, render_sample_track, render_sampler_track,
};
use crate::soundfont::render_soundfont_track;
use crate::synth::{
    DeterministicNoise, bandlimited_pulse, calculate_envelope, drum_kit_default_voices,
    generate_bandlimited_sample, naive_triangle, transient_click_sample,
};
use hound::{WavSpec, WavWriter};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, SQRT_2};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_OGG_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct RenderedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>, // interleaved: [L0, R0, L1, R1, ...]
    pub loop_samples: Option<(u32, u32)>,
}

fn render_raw_track(
    t_idx: usize,
    track: &Track,
    events: &[NoteEvent],
    sample_rate: u32,
    sec_per_beat: f32,
    total_samples: usize,
) -> (Vec<f32>, Vec<f32>) {
    match &track.instrument {
        InstrumentConfig::SoundFont {
            soundfont_path,
            bank,
            preset,
        } => match render_soundfont_track(
            events,
            soundfont_path,
            *bank,
            *preset,
            sample_rate,
            sec_per_beat,
            total_samples,
        ) {
            Ok(buffers) => buffers,
            Err(err) => {
                eprintln!(
                    "Warning: Failed to render soundfont track '{}' ({}): {}",
                    track.id, soundfont_path, err
                );
                (vec![0.0; total_samples], vec![0.0; total_samples])
            }
        },
        InstrumentConfig::Sample {
            wav_path,
            root_midi,
        } => match render_sample_track(
            events,
            wav_path,
            *root_midi,
            sample_rate,
            sec_per_beat,
            total_samples,
        ) {
            Ok(buffers) => buffers,
            Err(err) => {
                eprintln!(
                    "Warning: Failed to render sample track '{}' ({}): {}",
                    track.id, wav_path, err
                );
                (vec![0.0; total_samples], vec![0.0; total_samples])
            }
        },
        InstrumentConfig::Sampler { zones } => {
            render_sampler_track(events, zones, sample_rate, sec_per_beat, total_samples)
        }
        InstrumentConfig::DrumKit { kit, voices } => render_drum_kit_track(
            *kit,
            voices,
            events,
            sample_rate,
            sec_per_beat,
            total_samples,
            t_idx as u32,
        ),
        InstrumentConfig::Synth { .. } => render_synth_track(
            &track.instrument,
            events,
            sample_rate,
            sec_per_beat,
            total_samples,
            t_idx as u32,
        ),
    }
}

fn interleave_stereo(left: &[f32], right: &[f32]) -> Vec<f32> {
    let mut interleaved = Vec::with_capacity(left.len() * 2);
    for (&l, &r) in left.iter().zip(right.iter()) {
        interleaved.push(l);
        interleaved.push(r);
    }
    interleaved
}

#[derive(Debug, Clone)]
struct PreparedLane {
    points: Vec<AutomationPoint>,
}

impl PreparedLane {
    fn value_at(&self, beat: f32) -> f32 {
        let first = &self.points[0];
        if beat <= first.beat {
            return first.value;
        }
        let last = &self.points[self.points.len() - 1];
        if beat >= last.beat {
            return last.value;
        }
        let right_idx = self.points.partition_point(|p| p.beat <= beat);
        let left = &self.points[right_idx - 1];
        let right = &self.points[right_idx];
        let span = right.beat - left.beat;
        if span <= 0.0 {
            return right.value;
        }
        let t = ((beat - left.beat) / span).clamp(0.0, 1.0);
        match left.curve {
            AutomationCurve::Linear => left.value + (right.value - left.value) * t,
            AutomationCurve::Step => left.value,
            AutomationCurve::Smooth => {
                let s = t * t * (3.0 - 2.0 * t);
                left.value + (right.value - left.value) * s
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct NodeAutomation {
    gain_db: Option<PreparedLane>,
    pan: Option<PreparedLane>,
    sends: HashMap<String, PreparedLane>,
    fx_params: HashMap<(usize, FxAutomationParam), PreparedLane>,
}

impl NodeAutomation {
    fn send_lane(&self, bus: &str) -> Option<&PreparedLane> {
        self.sends.get(bus)
    }

    fn fx_lane(&self, fx_index: usize, param: FxAutomationParam) -> Option<&PreparedLane> {
        self.fx_params.get(&(fx_index, param))
    }

    fn has_fx_automation(&self, fx_index: usize) -> bool {
        self.fx_params.keys().any(|&(idx, _)| idx == fx_index)
    }
}

fn prepare_lane(lane: &AutomationLane, owner: &str, target_desc: &str) -> Option<PreparedLane> {
    let mut points = Vec::with_capacity(lane.points.len());
    for point in &lane.points {
        if point.beat.is_finite() && point.value.is_finite() {
            points.push(*point);
        } else {
            eprintln!(
                "Warning: Automation lane {} on {} has a non-finite point; point ignored",
                target_desc, owner
            );
        }
    }
    if points.is_empty() {
        eprintln!(
            "Warning: Automation lane {} on {} has no valid points; lane ignored",
            target_desc, owner
        );
        return None;
    }
    points.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    Some(PreparedLane { points })
}

fn prepare_node_automation(
    lanes: &[AutomationLane],
    owner: &str,
    send_buses: &HashSet<&str>,
    fx_list: &[FxConfig],
) -> NodeAutomation {
    let mut prepared = NodeAutomation::default();
    let mut seen: HashSet<String> = HashSet::new();
    for lane in lanes {
        let target_desc = match &lane.target {
            AutomationTarget::GainDb => "gain_db".to_string(),
            AutomationTarget::Pan => "pan".to_string(),
            AutomationTarget::Send { bus } => format!("send:{}", bus),
            AutomationTarget::FxParam { fx_index, param } => {
                format!("fx:{}:{}", fx_index, param.as_str())
            }
        };
        if !seen.insert(target_desc.clone()) {
            eprintln!(
                "Warning: Duplicate automation lane {} on {} ignored",
                target_desc, owner
            );
            continue;
        }
        match &lane.target {
            AutomationTarget::Send { bus } if !send_buses.contains(bus.as_str()) => {
                eprintln!(
                    "Warning: Automation lane for {} targets unknown send bus '{}'; ignored",
                    owner, bus
                );
                continue;
            }
            AutomationTarget::FxParam { fx_index, param } => {
                let valid = fx_list
                    .get(*fx_index)
                    .is_some_and(|fx| fx.supports_automation_param(*param));
                if !valid {
                    eprintln!(
                        "Warning: Automation lane {} on {} targets invalid fx index or unsupported param; ignored",
                        target_desc, owner
                    );
                    continue;
                }
            }
            _ => {}
        }
        let Some(prepared_lane) = prepare_lane(lane, owner, &target_desc) else {
            continue;
        };
        match &lane.target {
            AutomationTarget::GainDb => prepared.gain_db = Some(prepared_lane),
            AutomationTarget::Pan => prepared.pan = Some(prepared_lane),
            AutomationTarget::Send { bus } => {
                prepared.sends.insert(bus.clone(), prepared_lane);
            }
            AutomationTarget::FxParam { fx_index, param } => {
                prepared
                    .fx_params
                    .insert((*fx_index, *param), prepared_lane);
            }
        }
    }
    prepared
}

fn channel_pan_gains(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    if pan == 0.0 {
        (1.0, 1.0)
    } else if pan <= -1.0 {
        (SQRT_2, 0.0)
    } else if pan >= 1.0 {
        (0.0, SQRT_2)
    } else {
        let theta = (pan + 1.0) * (PI / 4.0);
        (theta.cos() * SQRT_2, theta.sin() * SQRT_2)
    }
}

fn apply_channel_strip(
    left: &mut [f32],
    right: &mut [f32],
    base_gain_db: f32,
    base_pan: f32,
    automation: &NodeAutomation,
    sample_rate: u32,
    sec_per_beat: f32,
) {
    let base_gain_db = base_gain_db.clamp(-60.0, 36.0);
    let base_pan = base_pan.clamp(-1.0, 1.0);
    if automation.gain_db.is_none() && automation.pan.is_none() {
        if base_gain_db == 0.0 && base_pan == 0.0 {
            return;
        }
        let linear_gain = 10.0_f32.powf(base_gain_db / 20.0);
        let (pan_l, pan_r) = channel_pan_gains(base_pan);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            *l *= linear_gain * pan_l;
            *r *= linear_gain * pan_r;
        }
        return;
    }

    let static_gain = 10.0_f32.powf(base_gain_db / 20.0);
    let static_pan = channel_pan_gains(base_pan);
    let sr = sample_rate.max(1) as f32;
    let spb = sec_per_beat.max(1e-6);
    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        let beat = (i as f32 / sr) / spb;
        let linear_gain = match &automation.gain_db {
            Some(lane) => {
                let gain_db = lane.value_at(beat).clamp(-60.0, 36.0);
                10.0_f32.powf(gain_db / 20.0)
            }
            None => static_gain,
        };
        let (pan_l, pan_r) = match &automation.pan {
            Some(lane) => channel_pan_gains(lane.value_at(beat)),
            None => static_pan,
        };
        *l *= linear_gain * pan_l;
        *r *= linear_gain * pan_r;
    }
}

enum SendGain<'a> {
    Static(f32),
    Automated(&'a PreparedLane),
}

impl<'a> SendGain<'a> {
    fn resolve(send: &Send, lane: Option<&'a PreparedLane>) -> Self {
        match lane {
            None => Self::Static(send.amount.clamp(0.0, 1.0)),
            Some(lane) => Self::Automated(lane),
        }
    }
}

fn add_send_to_bus(
    src_left: &[f32],
    src_right: &[f32],
    dst_left: &mut [f32],
    dst_right: &mut [f32],
    gain: SendGain<'_>,
    sample_rate: u32,
    sec_per_beat: f32,
) {
    match gain {
        SendGain::Static(amount) => {
            if amount <= 0.0 {
                return;
            }
            for i in 0..src_left.len() {
                dst_left[i] += amount * src_left[i];
                dst_right[i] += amount * src_right[i];
            }
        }
        SendGain::Automated(lane) => {
            let sr = sample_rate.max(1) as f32;
            let spb = sec_per_beat.max(1e-6);
            for i in 0..src_left.len() {
                let beat = (i as f32 / sr) / spb;
                let amount = lane.value_at(beat).clamp(0.0, 1.0);
                dst_left[i] += amount * src_left[i];
                dst_right[i] += amount * src_right[i];
            }
        }
    }
}

fn add_buffer(dst_left: &mut [f32], dst_right: &mut [f32], src_left: &[f32], src_right: &[f32]) {
    for i in 0..src_left.len() {
        dst_left[i] += src_left[i];
        dst_right[i] += src_right[i];
    }
}

fn accepted_edge_creates_cycle(adjacency: &[Vec<usize>], source: usize, target: usize) -> bool {
    if source == target {
        return true;
    }
    let n = adjacency.len();
    let mut visited = vec![false; n];
    let mut stack = vec![target];
    while let Some(node) = stack.pop() {
        if node == source {
            return true;
        }
        if visited[node] {
            continue;
        }
        visited[node] = true;
        for &next in &adjacency[node] {
            if !visited[next] {
                stack.push(next);
            }
        }
    }
    false
}

fn compile_song_internal(
    song: &Song,
    include_stems: bool,
) -> (RenderedAudio, Vec<(String, RenderedAudio)>) {
    let sample_rate = song.sample_rate.unwrap_or(44100);
    let sec_per_beat = 60.0 / song.tempo.max(1.0);

    let resolved_events: Vec<Vec<NoteEvent>> = song
        .tracks
        .iter()
        .map(|track| track.resolved_events(&song.patterns))
        .collect();

    let mut total_duration_sec = 0.0_f32;
    for (track, events) in song.tracks.iter().zip(resolved_events.iter()) {
        let release = match &track.instrument {
            InstrumentConfig::Synth { adsr, .. } => adsr.release_sec,
            InstrumentConfig::SoundFont { .. } => 0.5,
            InstrumentConfig::DrumKit { .. } => 0.6,
            InstrumentConfig::Sample { .. } | InstrumentConfig::Sampler { .. } => 0.05,
        };
        for ev in events {
            let note_end = (ev.start_beats + ev.duration_beats) * sec_per_beat + release;
            if note_end > total_duration_sec {
                total_duration_sec = note_end;
            }
        }
    }

    let mut tail_sec = 0.1_f32;
    if song.loop_points.is_none() {
        let chain_tail = |fx_list: &[FxConfig]| -> f32 {
            let spatial = if has_spatial_fx(fx_list) { 1.0 } else { 0.0 };
            spatial + convolve_ir_tail_sec(fx_list)
        };
        let mut max_fx_tail = chain_tail(&song.master_fx);
        for track in &song.tracks {
            max_fx_tail = max_fx_tail.max(chain_tail(&track.fx));
        }
        for bus in &song.buses {
            max_fx_tail = max_fx_tail.max(chain_tail(&bus.fx));
        }
        tail_sec = tail_sec.max(max_fx_tail);
    }

    let total_samples = ((total_duration_sec + tail_sec) * sample_rate as f32).ceil() as usize;

    // Pass 1: Parallel stem synthesis via std::thread::scope
    let mut track_buffers: Vec<(Vec<f32>, Vec<f32>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = song
            .tracks
            .iter()
            .zip(resolved_events.iter())
            .enumerate()
            .map(|(t_idx, (track, events))| {
                scope.spawn(move || {
                    render_raw_track(
                        t_idx,
                        track,
                        events,
                        sample_rate,
                        sec_per_beat,
                        total_samples,
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("Track render thread panicked"))
            .collect()
    });

    // Extract mono detector signals only for tracks referenced by Sidechain FX
    let sc_targets: HashSet<&str> = song
        .tracks
        .iter()
        .flat_map(|t| t.fx.iter())
        .chain(song.buses.iter().flat_map(|b| b.fx.iter()))
        .chain(song.master_fx.iter())
        .filter_map(|fx| match fx {
            FxConfig::Sidechain { source_track, .. } => Some(source_track.as_str()),
            _ => None,
        })
        .collect();

    let sidechain_refs: HashMap<String, Vec<f32>> = if sc_targets.is_empty() {
        HashMap::new()
    } else {
        song.tracks
            .iter()
            .zip(track_buffers.iter())
            .filter(|(t, _)| sc_targets.contains(t.id.as_str()))
            .map(|(t, (l, r))| {
                let mono: Vec<f32> = l
                    .iter()
                    .zip(r.iter())
                    .map(|(&lv, &rv)| lv.abs().max(rv.abs()))
                    .collect();
                (t.id.clone(), mono)
            })
            .collect()
    };

    // Resolve active buses: first occurrence of each bus id wins.
    let mut bus_indices: HashMap<&str, usize> = HashMap::new();
    let mut active_buses: Vec<&Bus> = Vec::new();
    for bus in &song.buses {
        if bus_indices.contains_key(bus.id.as_str()) {
            eprintln!("Warning: Duplicate bus id '{}' ignored", bus.id);
            continue;
        }
        let idx = active_buses.len();
        bus_indices.insert(bus.id.as_str(), idx);
        active_buses.push(bus);
    }
    let active_bus_ids: HashSet<&str> = active_buses.iter().map(|b| b.id.as_str()).collect();
    let bus_count = active_buses.len();

    let track_automations: Vec<NodeAutomation> = song
        .tracks
        .iter()
        .map(|track| {
            prepare_node_automation(
                &track.automation,
                &format!("track '{}'", track.id),
                &active_bus_ids,
                &track.fx,
            )
        })
        .collect();
    let bus_automations: Vec<NodeAutomation> = active_buses
        .iter()
        .map(|bus| {
            prepare_node_automation(
                &bus.automation,
                &format!("bus '{}'", bus.id),
                &active_bus_ids,
                &bus.fx,
            )
        })
        .collect();
    let empty_bus_targets: HashSet<&str> = HashSet::new();
    let master_automation = prepare_node_automation(
        &song.master_automation,
        "master",
        &empty_bus_targets,
        &song.master_fx,
    );

    let any_track_solo = song.tracks.iter().any(|t| t.solo);
    let track_muted: Vec<bool> = song
        .tracks
        .iter()
        .map(|t| t.mute || (any_track_solo && !t.solo))
        .collect();

    // Pass 2: Parallel track FX chains (muted tracks zeroed after sidechain extraction)
    std::thread::scope(|scope| {
        let sc_map = &sidechain_refs;
        for ((track, (left, right)), (auto, &muted)) in song
            .tracks
            .iter()
            .zip(track_buffers.iter_mut())
            .zip(track_automations.iter().zip(track_muted.iter()))
        {
            scope.spawn(move || {
                if muted {
                    left.fill(0.0);
                    right.fill(0.0);
                } else {
                    apply_stereo_fx(
                        left,
                        right,
                        &track.fx,
                        sample_rate,
                        sec_per_beat,
                        sc_map,
                        auto,
                    );
                }
            });
        }
    });

    let loop_samples = song.loop_points.map(|lp| {
        let start_sample = (lp.start_beat * sec_per_beat * sample_rate as f32).round() as u32;
        let end_sample = match lp.end_beat {
            Some(eb) => (eb * sec_per_beat * sample_rate as f32).round() as u32,
            None => total_samples as u32,
        };
        (start_sample, end_sample)
    });

    let default_master_bus = match &song.master_output {
        None => None,
        Some(target) => match bus_indices.get(target.as_str()) {
            Some(&idx) => Some(idx),
            None => {
                eprintln!(
                    "Warning: Song master_output targets unknown bus '{}'; falling back to master",
                    target
                );
                None
            }
        },
    };

    // Greedy cycle-edge acceptance in manifest order, then deterministic Kahn order
    // (manifest-index tie-break) for bus processing.
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); bus_count];
    let mut bus_main_dest: Vec<Option<usize>> = vec![None; bus_count];
    let mut bus_send_dests: Vec<Vec<Option<usize>>> = active_buses
        .iter()
        .map(|bus| vec![None; bus.sends.len()])
        .collect();

    for (src_idx, bus) in active_buses.iter().enumerate() {
        if let Some(target) = &bus.output {
            match bus_indices.get(target.as_str()) {
                Some(&dst) => {
                    if accepted_edge_creates_cycle(&adjacency, src_idx, dst) {
                        eprintln!(
                            "Warning: Bus '{}' output to '{}' would create a routing cycle; edge dropped, routing to master",
                            bus.id, target
                        );
                    } else {
                        adjacency[src_idx].push(dst);
                        bus_main_dest[src_idx] = Some(dst);
                    }
                }
                None => eprintln!(
                    "Warning: Bus '{}' output targets unknown bus '{}'; routing to master",
                    bus.id, target
                ),
            }
        }
        for (send_idx, send) in bus.sends.iter().enumerate() {
            match bus_indices.get(send.bus.as_str()) {
                Some(&dst) => {
                    if accepted_edge_creates_cycle(&adjacency, src_idx, dst) {
                        eprintln!(
                            "Warning: Bus '{}' send to '{}' would create a routing cycle; send ignored",
                            bus.id, send.bus
                        );
                    } else {
                        adjacency[src_idx].push(dst);
                        bus_send_dests[src_idx][send_idx] = Some(dst);
                    }
                }
                None => eprintln!(
                    "Warning: Bus '{}' send targets unknown bus '{}'; send ignored",
                    bus.id, send.bus
                ),
            }
        }
    }

    let mut indegree = vec![0usize; bus_count];
    for edges in &adjacency {
        for &dst in edges {
            indegree[dst] += 1;
        }
    }
    let mut topo_order: Vec<usize> = Vec::with_capacity(bus_count);
    let mut visited = vec![false; bus_count];
    while topo_order.len() < bus_count {
        let Some(next) = (0..bus_count).find(|&i| !visited[i] && indegree[i] == 0) else {
            for (i, &was_visited) in visited.iter().enumerate() {
                if !was_visited {
                    eprintln!(
                        "Warning: Bus routing cycle detected; processing remaining buses in manifest order"
                    );
                    topo_order.push(i);
                }
            }
            break;
        };
        visited[next] = true;
        topo_order.push(next);
        for &dst in &adjacency[next] {
            indegree[dst] = indegree[dst].saturating_sub(1);
        }
    }

    let mut bus_buffers: Vec<(Vec<f32>, Vec<f32>)> = (0..bus_count)
        .map(|_| (vec![0.0_f32; total_samples], vec![0.0_f32; total_samples]))
        .collect();
    let mut master_left = vec![0.0_f32; total_samples];
    let mut master_right = vec![0.0_f32; total_samples];

    // Track channel strips, sends, and output routing.
    for (t_idx, (track, (left, right))) in
        song.tracks.iter().zip(track_buffers.iter_mut()).enumerate()
    {
        let automation = &track_automations[t_idx];
        let has_pre_fader_send = track
            .sends
            .iter()
            .any(|send| matches!(send.tap, SendTap::PreFader));
        let pre_fader = if has_pre_fader_send {
            Some((left.clone(), right.clone()))
        } else {
            None
        };
        apply_channel_strip(
            left,
            right,
            track.gain_db,
            track.pan,
            automation,
            sample_rate,
            sec_per_beat,
        );

        for send in &track.sends {
            let Some(&dst_idx) = bus_indices.get(send.bus.as_str()) else {
                eprintln!(
                    "Warning: Track '{}' sends to unknown bus '{}'; send ignored",
                    track.id, send.bus
                );
                continue;
            };
            let (src_left, src_right): (&[f32], &[f32]) = match send.tap {
                SendTap::PreFader => match &pre_fader {
                    Some((pl, pr)) => (pl.as_slice(), pr.as_slice()),
                    None => (left.as_slice(), right.as_slice()),
                },
                SendTap::PostFader => (left.as_slice(), right.as_slice()),
            };
            let (dst_left, dst_right) = &mut bus_buffers[dst_idx];
            add_send_to_bus(
                src_left,
                src_right,
                dst_left,
                dst_right,
                SendGain::resolve(send, automation.send_lane(&send.bus)),
                sample_rate,
                sec_per_beat,
            );
        }

        let track_output_bus = match &track.output {
            None => default_master_bus,
            Some(target) => match bus_indices.get(target.as_str()) {
                Some(&idx) => Some(idx),
                None => {
                    eprintln!(
                        "Warning: Track '{}' output targets unknown bus '{}'; routing to master",
                        track.id, target
                    );
                    default_master_bus
                }
            },
        };
        match track_output_bus {
            Some(dst_idx) => {
                let (dst_left, dst_right) = &mut bus_buffers[dst_idx];
                add_buffer(dst_left, dst_right, left, right);
            }
            None => add_buffer(&mut master_left, &mut master_right, left, right),
        }
    }

    // Stems are per-track channel-strip outputs before routing, sends, and bus FX.
    let mut stems = if include_stems {
        song.tracks
            .iter()
            .zip(track_buffers.iter())
            .map(|(track, (left, right))| {
                (
                    track.id.clone(),
                    RenderedAudio {
                        sample_rate,
                        channels: 2,
                        samples: interleave_stereo(left, right),
                        loop_samples,
                    },
                )
            })
            .collect()
    } else {
        Vec::new()
    };

    // Process buses in deterministic topological order.
    let any_bus_solo = active_buses.iter().any(|b| b.solo);
    for &bus_idx in &topo_order {
        let bus = active_buses[bus_idx];
        let bus_muted = bus.mute || (any_bus_solo && !bus.solo);
        let (mut left, mut right) = std::mem::take(&mut bus_buffers[bus_idx]);
        if bus_muted {
            left.fill(0.0);
            right.fill(0.0);
        } else if !bus.fx.is_empty() {
            apply_stereo_fx(
                &mut left,
                &mut right,
                &bus.fx,
                sample_rate,
                sec_per_beat,
                &sidechain_refs,
                &bus_automations[bus_idx],
            );
        }
        let has_pre_fader_send = bus
            .sends
            .iter()
            .any(|send| matches!(send.tap, SendTap::PreFader));
        let pre_fader = if has_pre_fader_send {
            Some((left.clone(), right.clone()))
        } else {
            None
        };
        apply_channel_strip(
            &mut left,
            &mut right,
            bus.gain_db,
            bus.pan,
            &bus_automations[bus_idx],
            sample_rate,
            sec_per_beat,
        );

        for (send_idx, send) in bus.sends.iter().enumerate() {
            let Some(dst_idx) = bus_send_dests[bus_idx][send_idx] else {
                continue;
            };
            let (src_left, src_right): (&[f32], &[f32]) = match send.tap {
                SendTap::PreFader => match &pre_fader {
                    Some((pl, pr)) => (pl.as_slice(), pr.as_slice()),
                    None => (left.as_slice(), right.as_slice()),
                },
                SendTap::PostFader => (left.as_slice(), right.as_slice()),
            };
            let (dst_left, dst_right) = &mut bus_buffers[dst_idx];
            add_send_to_bus(
                src_left,
                src_right,
                dst_left,
                dst_right,
                SendGain::resolve(send, bus_automations[bus_idx].send_lane(&send.bus)),
                sample_rate,
                sec_per_beat,
            );
        }

        match bus_main_dest[bus_idx] {
            Some(dst_idx) => {
                let (dst_left, dst_right) = &mut bus_buffers[dst_idx];
                add_buffer(dst_left, dst_right, &left, &right);
            }
            None => add_buffer(&mut master_left, &mut master_right, &left, &right),
        }
    }

    if !song.master_fx.is_empty() {
        apply_stereo_fx(
            &mut master_left,
            &mut master_right,
            &song.master_fx,
            sample_rate,
            sec_per_beat,
            &sidechain_refs,
            &master_automation,
        );
    }
    apply_channel_strip(
        &mut master_left,
        &mut master_right,
        song.master_gain_db,
        song.master_pan,
        &master_automation,
        sample_rate,
        sec_per_beat,
    );
    if let Some(trim_cfg) = song.tail_trim {
        let fade_frames = trim_silence_tail(
            &mut master_left,
            &mut master_right,
            trim_cfg,
            sample_rate,
            loop_samples,
        );
        let trimmed_frames = master_left.len();
        for (_, stem_audio) in &mut stems {
            stem_audio.samples.truncate(trimmed_frames * 2);
            apply_tail_fade_interleaved(&mut stem_audio.samples, fade_frames);
        }
    }
    apply_master_target_lufs(
        &mut master_left,
        &mut master_right,
        song.master_target_lufs,
        sample_rate,
    );
    apply_master_target_rms_db(
        &mut master_left,
        &mut master_right,
        song.master_target_rms_db,
        sample_rate,
    );

    let full_mix = RenderedAudio {
        sample_rate,
        channels: 2,
        samples: interleave_stereo(&master_left, &master_right),
        loop_samples,
    };

    (full_mix, stems)
}

pub fn compile_song(song: &Song) -> RenderedAudio {
    compile_song_internal(song, false).0
}

pub fn compile_stems(song: &Song) -> Vec<(String, RenderedAudio)> {
    compile_song_internal(song, true).1
}

pub fn compile_song_with_stems(song: &Song) -> (RenderedAudio, Vec<(String, RenderedAudio)>) {
    compile_song_internal(song, true)
}

/// Builds the deterministic per-track stem file path alongside `output`.
pub fn stem_output_path(output: &Path, track_id: &str) -> PathBuf {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base = output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let ext = output.extension().and_then(|e| e.to_str()).unwrap_or("wav");
    let safe_id: String = track_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    parent.join(format!("{}_{}.{}", base, safe_id, ext))
}

fn has_spatial_fx(fx_list: &[FxConfig]) -> bool {
    fx_list
        .iter()
        .any(|fx| matches!(fx, FxConfig::Delay { .. } | FxConfig::Reverb { .. }))
}

fn convolve_ir_tail_sec(fx_list: &[FxConfig]) -> f32 {
    fx_list
        .iter()
        .filter_map(|fx| match fx {
            FxConfig::Convolve { ir_path, .. } => get_or_load_sample(ir_path)
                .ok()
                .map(|sample| sample.left.len() as f32 / sample.sample_rate.max(1) as f32),
            _ => None,
        })
        .sum()
}

fn render_synth_track(
    instrument: &InstrumentConfig,
    events: &[NoteEvent],
    sample_rate: u32,
    sec_per_beat: f32,
    total_samples: usize,
    track_seed: u32,
) -> (Vec<f32>, Vec<f32>) {
    let (waveform, adsr, pitch_env, unison, lfo, fm, filter_env, timbre) = match instrument {
        InstrumentConfig::Synth {
            waveform,
            adsr,
            pitch_env,
            unison,
            lfo,
            fm,
            filter_env,
            timbre,
        } => (
            *waveform,
            adsr,
            pitch_env.as_ref(),
            unison.as_ref(),
            lfo.as_ref(),
            fm.as_ref(),
            filter_env.as_ref(),
            timbre.as_ref(),
        ),
        _ => return (vec![0.0; total_samples], vec![0.0; total_samples]),
    };

    // Synth oscillators run at 2x sample rate (PolyBLEP at 2x) and are decimated with a
    // steep halfband kernel, pushing alias energy >30 dB below the naive oscillator floor.
    let render_sr = sample_rate * 2;
    let upsampled_len = total_samples * 2;
    let mut left_buf = vec![0.0_f32; upsampled_len];
    let mut right_buf = vec![0.0_f32; upsampled_len];
    let mut noise_gen = DeterministicNoise::new(track_seed + 1);
    let two_pi = 2.0 * PI;

    let voice_count = unison.map(|u| u.voices.clamp(1, 7) as usize).unwrap_or(1);
    let detune_cents = unison
        .map(|u| u.detune_cents.clamp(0.0, 200.0))
        .unwrap_or(0.0);
    let stereo_spread = unison
        .map(|u| u.stereo_spread.clamp(0.0, 1.0))
        .unwrap_or(0.0);
    let unison_norm = 1.0 / (voice_count as f32).sqrt();
    let voice_params: Vec<(f32, f32, f32)> = (0..voice_count)
        .map(|v| {
            let (detune_semi, pan) = if voice_count == 1 {
                (0.0, 0.0)
            } else {
                let frac = (v as f32 / (voice_count - 1) as f32) * 2.0 - 1.0;
                ((frac * detune_cents * 0.5) / 100.0, frac * stereo_spread)
            };
            let theta = (pan + 1.0) * (PI / 4.0);
            (detune_semi, theta.cos(), theta.sin())
        })
        .collect();

    for (ev_idx, ev) in events.iter().enumerate() {
        let start_sec = ev.start_beats * sec_per_beat;
        let duration_sec = ev.duration_beats * sec_per_beat;
        let glide_dur_sec = ev.glide_beats.unwrap_or(ev.duration_beats).max(0.0001) * sec_per_beat;
        let notes = ev.notes();
        let note_count = notes.len().max(1) as f32;
        let velocity_per_voice = (ev.velocity / note_count.sqrt()) * unison_norm;

        let start_sample = (start_sec * render_sr as f32) as usize;
        let note_total_sec = duration_sec + adsr.release_sec;
        let note_total_samples = (note_total_sec * render_sr as f32).ceil() as usize;
        let end_sample = (start_sample + note_total_samples).min(upsampled_len);
        let note_len = end_sample.saturating_sub(start_sample);
        if note_len == 0 {
            continue;
        }

        let mut note_l = if filter_env.is_some() {
            vec![0.0_f32; note_len]
        } else {
            Vec::new()
        };
        let mut note_r = if filter_env.is_some() {
            vec![0.0_f32; note_len]
        } else {
            Vec::new()
        };

        for &midi in &notes {
            for (v_idx, &(detune_semi, pan_l, pan_r)) in voice_params.iter().enumerate() {
                let mut phase_cycles = v_idx as f32 / voice_count as f32;
                let mut sub_phase_cycles = phase_cycles;
                let mut mod_phase = 0.0_f32;
                let mut tri_state = naive_triangle(phase_cycles);

                for offset in 0..note_len {
                    let t = offset as f32 / render_sr as f32;

                    let base_midi = if let Some(target_midi) = ev.slide_to_midi {
                        let frac = match ev.glide_mode {
                            GlideMode::Onset => (t / glide_dur_sec).clamp(0.0, 1.0),
                            GlideMode::Tail => {
                                let glide_start = (duration_sec - glide_dur_sec).max(0.0);
                                let span = (duration_sec - glide_start).max(0.0001);
                                if t <= glide_start {
                                    0.0
                                } else {
                                    ((t - glide_start) / span).clamp(0.0, 1.0)
                                }
                            }
                        };
                        midi as f32 + (target_midi as f32 - midi as f32) * frac
                    } else {
                        midi as f32
                    };

                    let pitch_drop = if let Some(penv) = pitch_env {
                        if penv.decay_sec > 0.0001 && t <= penv.decay_sec {
                            let factor = 1.0 - (t / penv.decay_sec);
                            penv.drop_semitones * factor
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };

                    let lfo_semi = if let Some(lfo_cfg) = lfo {
                        lfo_cfg.depth_semitones * (two_pi * lfo_cfg.rate_hz.max(0.0) * t).sin()
                    } else {
                        0.0
                    };

                    let effective_midi =
                        (base_midi + pitch_drop + detune_semi + lfo_semi).clamp(0.0, 127.0);
                    let freq = 440.0 * 2.0_f32.powf((effective_midi - 69.0) / 12.0);

                    let dt_cycles = freq / render_sr as f32;
                    let mod_dt_cycles = match fm {
                        Some(fm_cfg) => dt_cycles * fm_cfg.mod_ratio.max(0.01),
                        None => 0.0,
                    };
                    let fm_mod_cycles = match fm {
                        Some(fm_cfg) => fm_cfg.mod_index * mod_phase.sin() / two_pi,
                        None => 0.0,
                    };
                    let effective_cycles = phase_cycles + fm_mod_cycles;
                    let fm_derivative = match fm {
                        Some(fm_cfg) => fm_cfg.mod_index * mod_phase.cos() * mod_dt_cycles,
                        None => 0.0,
                    };
                    let instant_dt = dt_cycles + fm_derivative;

                    let main_sample = if waveform == Waveform::Square
                        && let Some(duty) = timbre.and_then(|tb: &SynthTimbre| tb.pwm_duty)
                    {
                        bandlimited_pulse(effective_cycles, instant_dt, duty)
                    } else {
                        generate_bandlimited_sample(
                            waveform,
                            effective_cycles,
                            instant_dt,
                            &mut tri_state,
                            &mut noise_gen,
                        )
                    };
                    let raw_sample = if let Some(tb) = timbre {
                        let mut combined = main_sample;
                        if tb.sub_osc_mix > 0.0 {
                            combined +=
                                tb.sub_osc_mix.clamp(0.0, 1.0) * (two_pi * sub_phase_cycles).sin();
                            sub_phase_cycles = (sub_phase_cycles + 0.5 * dt_cycles).rem_euclid(1.0);
                        }
                        if tb.noise_mix > 0.0 {
                            combined += tb.noise_mix.clamp(0.0, 1.0) * noise_gen.next_sample();
                        }
                        if tb.transient_click > 0.0 {
                            combined += tb.transient_click.clamp(0.0, 1.0)
                                * transient_click_sample(t, &mut noise_gen);
                        }
                        combined
                    } else {
                        main_sample
                    };
                    phase_cycles = (phase_cycles + dt_cycles).rem_euclid(1.0);
                    if let Some(fm_cfg) = fm {
                        mod_phase =
                            (mod_phase + two_pi * dt_cycles * fm_cfg.mod_ratio.max(0.01)) % two_pi;
                    }
                    let env = calculate_envelope(t, duration_sec, adsr);
                    let mono_val = raw_sample * env * velocity_per_voice;
                    if filter_env.is_some() {
                        note_l[offset] += mono_val * pan_l;
                        note_r[offset] += mono_val * pan_r;
                    } else {
                        let s_idx = start_sample + offset;
                        left_buf[s_idx] += mono_val * pan_l;
                        right_buf[s_idx] += mono_val * pan_r;
                    }
                }
            }
        }

        if let Some(fe) = filter_env {
            let max_musical_cutoff_hz = (sample_rate as f32 * 0.45).min(18_000.0);
            let scaled_fe =
                keytracked_filter_envelope(fe, ev.velocity, ev.midi_note, max_musical_cutoff_hz);
            apply_filter_envelope(&mut note_l, &mut note_r, render_sr, &scaled_fe);
            for offset in 0..note_len {
                left_buf[start_sample + offset] += note_l[offset];
                right_buf[start_sample + offset] += note_r[offset];
            }
        }

        noise_gen = DeterministicNoise::new(track_seed.wrapping_add(ev_idx as u32 * 31 + 7));
    }

    if total_samples == 0 {
        return (Vec::new(), Vec::new());
    }
    (
        downsample_2x::<16>(&left_buf),
        downsample_2x::<16>(&right_buf),
    )
}

fn render_drum_kit_track(
    kit: DrumKitPreset,
    overrides: &std::collections::BTreeMap<u8, DrumVoice>,
    events: &[NoteEvent],
    sample_rate: u32,
    sec_per_beat: f32,
    total_samples: usize,
    track_seed: u32,
) -> (Vec<f32>, Vec<f32>) {
    let mut left_buf = vec![0.0_f32; total_samples];
    let mut right_buf = vec![0.0_f32; total_samples];
    if total_samples == 0 || events.is_empty() {
        return (left_buf, right_buf);
    }

    let mut voices = drum_kit_default_voices(kit);
    for (&midi, &voice) in overrides {
        voices.insert(midi, voice);
    }

    struct Trigger<'a> {
        start_sample: usize,
        midi: u8,
        velocity: f32,
        voice: DrumVoice,
        _ev: &'a NoteEvent,
    }

    let sr = sample_rate.max(1) as f32;
    let mut triggers = Vec::new();
    for ev in events {
        let start_sample = ((ev.start_beats * sec_per_beat).max(0.0) * sr).round() as usize;
        if start_sample >= total_samples {
            continue;
        }
        for midi in ev.notes() {
            let voice = voices.get(&midi).copied().unwrap_or_default();
            triggers.push(Trigger {
                start_sample,
                midi,
                velocity: ev.velocity.clamp(0.0, 2.0),
                voice,
                _ev: ev,
            });
        }
    }
    triggers.sort_by_key(|t| (t.start_sample, t.midi));

    let choke_fade_samples = ((0.004 * sr).round() as usize).max(1);
    for (idx, trig) in triggers.iter().enumerate() {
        let v = trig.voice;
        let max_decay = v
            .body_decay_sec
            .max(v.noise_decay_sec)
            .max(v.metal.map_or(0.0, |m| m.decay_sec))
            .clamp(0.02, 2.5);
        let voice_len = ((max_decay * 2.5) * sr).ceil() as usize;
        let mut end_sample = (trig.start_sample + voice_len).min(total_samples);

        // Choke group attenuation: cut off when a strictly later event shares the same choke_group
        let mut choke_at: Option<usize> = None;
        if let Some(group) = v.choke_group {
            for next in &triggers[(idx + 1)..] {
                if next.start_sample > trig.start_sample && next.voice.choke_group == Some(group) {
                    choke_at = Some(next.start_sample);
                    end_sample = end_sample.min(next.start_sample + choke_fade_samples);
                    break;
                }
            }
        }

        let len = end_sample.saturating_sub(trig.start_sample);
        if len == 0 {
            continue;
        }

        let mut noise = DeterministicNoise::new(
            track_seed.wrapping_add((idx as u32 + 1) * 97 + trig.midi as u32),
        );
        let (b0, b1, b2, a1, a2) = rbj_biquad_coeffs(
            sample_rate,
            v.noise_cutoff_hz.clamp(80.0, sr * 0.45),
            v.noise_q.clamp(0.3, 12.0),
            FilterSweepMode::BandPass,
        );
        let mut nz1 = 0.0_f32;
        let mut nz2 = 0.0_f32;
        let mut phase = 0.0_f32;
        let mut tri_state = naive_triangle(0.0);

        let body_decay = v.body_decay_sec.max(0.005);
        let noise_decay = v.noise_decay_sec.max(0.005);
        let pitch_decay = v.pitch_decay_sec.max(0.002);
        let drive = v.drive.clamp(0.5, 10.0);
        let drive_norm = if drive > 1.0 {
            drive.tanh().max(1e-4)
        } else {
            1.0
        };
        let gain_lin = 10.0_f32.powf(v.gain_db.clamp(-60.0, 24.0) / 20.0);
        let theta = (v.pan.clamp(-1.0, 1.0) + 1.0) * (PI / 4.0);
        let pan_l = theta.cos();
        let pan_r = theta.sin();
        let mut metal_synth = v.metal.map(|cfg| FmMetalVoice::new(cfg, sample_rate));

        for offset in 0..len {
            let t = offset as f32 / sr;
            let attack = (t / 0.0015).min(1.0);
            let pitch_env = v.pitch_drop_semitones * (-t / pitch_decay * 3.0).exp();
            let freq =
                (v.body_freq_hz.max(20.0) * 2.0_f32.powf(pitch_env / 12.0)).clamp(15.0, sr * 0.45);
            let dt = freq / sr;
            let body =
                generate_bandlimited_sample(v.body_waveform, phase, dt, &mut tri_state, &mut noise)
                    * (-t / body_decay * 3.5).exp()
                    * attack;
            phase = (phase + dt).rem_euclid(1.0);

            let raw_n = noise.next_sample();
            let bp_n = b0 * raw_n + nz1;
            nz1 = b1 * raw_n - a1 * bp_n + nz2;
            nz2 = b2 * raw_n - a2 * bp_n;
            let noise_part = v.noise_mix.clamp(0.0, 2.0) * bp_n * (-t / noise_decay * 3.5).exp();

            let click = v.click_amount.clamp(0.0, 2.0) * transient_click_sample(t, &mut noise);
            let metal_part = match metal_synth.as_mut() {
                Some(ms) => ms.next_sample(t, attack),
                None => 0.0,
            };
            let mut sample = body + noise_part + click + metal_part;
            if drive > 1.0 {
                sample = (sample * drive).tanh() / drive_norm;
            }
            let choke_gain = match choke_at {
                Some(cs) if trig.start_sample + offset >= cs => {
                    let rem = (trig.start_sample + offset - cs) as f32 / choke_fade_samples as f32;
                    (1.0 - rem).clamp(0.0, 1.0)
                }
                _ => 1.0,
            };
            let out = sample * trig.velocity * gain_lin * choke_gain;
            let dst = trig.start_sample + offset;
            left_buf[dst] += out * pan_l;
            right_buf[dst] += out * pan_r;
        }
    }

    (left_buf, right_buf)
}

struct FmMetalVoice {
    cfg: MetalNetworkConfig,
    sr: f32,
    freqs: [f32; 6],
    phases: [f32; 6],
    hp_coeffs: (f32, f32, f32, f32, f32),
    hp_z1: f32,
    hp_z2: f32,
}

impl FmMetalVoice {
    fn new(cfg: MetalNetworkConfig, sample_rate: u32) -> Self {
        const METAL_RATIOS: [f32; 6] = [1.0, 1.483, 1.932, 2.546, 3.071, 4.184];
        let sr = sample_rate.max(1) as f32;
        let nyquist = sr * 0.45;
        let base = cfg.base_freq_hz.clamp(60.0, 4000.0);
        let inh = cfg.inharmonicity.clamp(0.2, 2.5);
        let mut freqs = [0.0_f32; 6];
        for (i, r) in METAL_RATIOS.iter().enumerate() {
            let scaled_ratio = 1.0 + (*r - 1.0) * inh;
            freqs[i] = (base * scaled_ratio).clamp(40.0, nyquist);
        }
        let hp_hz = (base * 4.5).clamp(600.0, nyquist);
        let hp_coeffs = rbj_biquad_coeffs(sample_rate, hp_hz, 0.9, FilterSweepMode::HighPass);
        Self {
            cfg,
            sr,
            freqs,
            phases: [0.0; 6],
            hp_coeffs,
            hp_z1: 0.0,
            hp_z2: 0.0,
        }
    }

    fn next_sample(&mut self, t: f32, attack: f32) -> f32 {
        let mix = self.cfg.mix.clamp(0.0, 2.0);
        if mix <= 0.0 {
            return 0.0;
        }
        for i in 0..6 {
            self.phases[i] = (self.phases[i] + self.freqs[i] / self.sr).rem_euclid(1.0);
        }
        let mod_idx = self.cfg.mod_index.clamp(0.0, 12.0);
        let mut sum = 0.0_f32;
        for pair in 0..3 {
            let m = (2.0 * PI * self.phases[pair * 2]).sin();
            let c = (2.0 * PI * self.phases[pair * 2 + 1] + mod_idx * m).sin();
            sum += c;
        }
        let raw = sum * (1.0 / 3.0);
        let (b0, b1, b2, a1, a2) = self.hp_coeffs;
        let hp = b0 * raw + self.hp_z1;
        self.hp_z1 = b1 * raw - a1 * hp + self.hp_z2;
        self.hp_z2 = b2 * raw - a2 * hp;

        let decay = self.cfg.decay_sec.max(0.005);
        let bursts = self.cfg.burst_count.clamp(1, 8);
        let env = if bursts == 1 {
            (-t / decay * 3.5).exp() * attack
        } else {
            let gap = 0.011_f32;
            let mut multi = 0.0_f32;
            for b in 0..(bursts - 1) {
                let dt = t - (b as f32) * gap;
                if dt >= 0.0 {
                    multi += (-dt / 0.006 * 3.5).exp();
                }
            }
            let tail_t = t - ((bursts - 1) as f32) * gap;
            if tail_t >= 0.0 {
                multi += (-tail_t / decay * 3.5).exp();
            }
            multi.min(1.3) * attack
        };
        hp * mix * env
    }
}

fn rbj_biquad_coeffs(
    sample_rate: u32,
    cutoff_hz: f32,
    q: f32,
    mode: FilterSweepMode,
) -> (f32, f32, f32, f32, f32) {
    let nyquist_guard = (sample_rate as f32 * 0.45).max(100.0);
    let freq = cutoff_hz.clamp(20.0, nyquist_guard);
    let q_clamped = q.clamp(0.1, 20.0);
    let w0 = 2.0 * PI * freq / sample_rate as f32;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q_clamped);
    let a0 = 1.0 + alpha;

    let (b0, b1, b2) = match mode {
        FilterSweepMode::LowPass => {
            let c = (1.0 - cos_w0) * 0.5;
            (c / a0, (1.0 - cos_w0) / a0, c / a0)
        }
        FilterSweepMode::HighPass => {
            let c = (1.0 + cos_w0) * 0.5;
            (c / a0, -(1.0 + cos_w0) / a0, c / a0)
        }
        FilterSweepMode::BandPass => (alpha / a0, 0.0, -alpha / a0),
    };
    let a1 = (-2.0 * cos_w0) / a0;
    let a2 = (1.0 - alpha) / a0;
    (b0, b1, b2, a1, a2)
}

fn apply_biquad_channel(samples: &mut [f32], b0: f32, b1: f32, b2: f32, a1: f32, a2: f32) {
    let (mut x1, mut x2, mut y1, mut y2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for s in samples.iter_mut() {
        let x0 = *s;
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        *s = y0;
    }
}

fn apply_biquad_filter(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    cutoff_hz: f32,
    q: f32,
    mode: FilterSweepMode,
) {
    let (b0, b1, b2, a1, a2) = rbj_biquad_coeffs(sample_rate, cutoff_hz, q, mode);
    apply_biquad_channel(left, b0, b1, b2, a1, a2);
    apply_biquad_channel(right, b0, b1, b2, a1, a2);
}

fn eq_band_coeffs(sample_rate: u32, band: &EqBand) -> (f32, f32, f32, f32, f32) {
    let nyquist_guard = (sample_rate as f32 * 0.45).max(100.0);
    let freq = band.freq_hz.clamp(20.0, nyquist_guard);
    let q = band.q.clamp(0.1, 20.0);
    let gain_db = band.gain_db.clamp(-36.0, 36.0);
    let a = 10.0_f32.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * freq / sample_rate as f32;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q);

    let (b0, b1, b2, a0, a1, a2) = match band.kind {
        EqBandKind::Peak => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqBandKind::LowShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        EqBandKind::HighShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
    };
    (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
}

fn apply_eq_band(left: &mut [f32], right: &mut [f32], sample_rate: u32, band: &EqBand) {
    let (b0, b1, b2, a1, a2) = eq_band_coeffs(sample_rate, band);
    apply_biquad_channel(left, b0, b1, b2, a1, a2);
    apply_biquad_channel(right, b0, b1, b2, a1, a2);
}

const CONV_BLOCK: usize = 1024;

fn resample_ir(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    if src_rate == dst_rate || src_rate == 0 || dst_rate == 0 {
        return samples.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let last = samples.len() - 1;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx0 = (src_pos.floor() as usize).min(last);
        let frac = (src_pos - idx0 as f64) as f32;
        let im1 = idx0.saturating_sub(1);
        let ip1 = (idx0 + 1).min(last);
        let ip2 = (idx0 + 2).min(last);
        out.push(cubic_interpolate(
            samples[im1],
            samples[idx0],
            samples[ip1],
            samples[ip2],
            frac,
        ));
    }
    out
}

/// Uniform partitioned overlap-save convolution with 1024-sample IR partitions.
fn convolve_channel(input: &[f32], ir: &[f32]) -> Vec<f32> {
    if input.is_empty() || ir.is_empty() {
        return vec![0.0_f32; input.len()];
    }
    let block = CONV_BLOCK;
    let fft_len = block * 2;
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(fft_len);
    let ifft = planner.plan_fft_inverse(fft_len);

    let partitions = ir.len().div_ceil(block);
    let mut ir_spectra: Vec<Vec<Complex<f32>>> = Vec::with_capacity(partitions);
    for p in 0..partitions {
        let mut buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_len];
        let start = p * block;
        let end = (start + block).min(ir.len());
        for (i, &v) in ir[start..end].iter().enumerate() {
            buf[i] = Complex::new(v, 0.0);
        }
        fft.process(&mut buf);
        ir_spectra.push(buf);
    }

    let mut history: Vec<Vec<Complex<f32>>> =
        vec![vec![Complex::new(0.0_f32, 0.0_f32); fft_len]; partitions];
    let num_blocks = input.len().div_ceil(block);
    let mut output = Vec::with_capacity(num_blocks * block);
    let mut x_buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_len];
    let mut y_buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_len];
    let mut prev_input = vec![0.0_f32; block];
    let inv_len = 1.0_f32 / fft_len as f32;

    for b in 0..num_blocks {
        let start = b * block;
        let end = (start + block).min(input.len());
        for i in 0..block {
            let cur = if start + i < end {
                input[start + i]
            } else {
                0.0
            };
            x_buf[i] = Complex::new(prev_input[i], 0.0);
            x_buf[block + i] = Complex::new(cur, 0.0);
            prev_input[i] = cur;
        }
        fft.process(&mut x_buf);
        history.rotate_right(1);
        history[0].copy_from_slice(&x_buf);

        y_buf.fill(Complex::new(0.0_f32, 0.0_f32));
        for p in 0..partitions {
            let h = &ir_spectra[p];
            let x = &history[p];
            for i in 0..fft_len {
                y_buf[i] += x[i] * h[i];
            }
        }
        ifft.process(&mut y_buf);
        for i in 0..block {
            output.push(y_buf[block + i].re * inv_len);
        }
    }
    output.truncate(input.len());
    output
}

struct ConvolveParams<'a> {
    ir_path: &'a str,
    mix: f32,
    gain_db: f32,
    sample_rate: u32,
    sec_per_beat: f32,
    mix_lane: Option<&'a PreparedLane>,
    gain_lane: Option<&'a PreparedLane>,
}

fn apply_convolution_fx(left: &mut [f32], right: &mut [f32], params: ConvolveParams<'_>) {
    if params.mix_lane.is_none() && params.mix.clamp(0.0, 1.0) <= 0.0 {
        return;
    }
    let sample = match get_or_load_sample(params.ir_path) {
        Ok(sample) => sample,
        Err(err) => {
            eprintln!("Warning: Failed to load IR '{}': {}", params.ir_path, err);
            return;
        }
    };
    if sample.left.is_empty() || sample.right.is_empty() {
        eprintln!(
            "Warning: IR '{}' is empty; bypassing convolve",
            params.ir_path
        );
        return;
    }

    let ir_left = resample_ir(&sample.left, sample.sample_rate, params.sample_rate);
    let ir_right = resample_ir(&sample.right, sample.sample_rate, params.sample_rate);
    let wet_left = convolve_channel(left, &ir_left);
    let wet_right = convolve_channel(right, &ir_right);

    if params.mix_lane.is_none() && params.gain_lane.is_none() {
        let wet = params.mix.clamp(0.0, 1.0);
        let dry = 1.0 - wet;
        let gain = 10.0_f32.powf(params.gain_db.clamp(-60.0, 36.0) / 20.0);
        for i in 0..left.len() {
            left[i] = left[i] * dry + wet_left[i] * (gain * wet);
            right[i] = right[i] * dry + wet_right[i] * (gain * wet);
        }
        return;
    }

    let sr = params.sample_rate.max(1) as f32;
    let spb = params.sec_per_beat.max(1e-6);
    let mut mix_sm = ParamSmoother::new(
        params
            .mix_lane
            .map_or(params.mix, |l| l.value_at(0.0))
            .clamp(0.0, 1.0),
        params.sample_rate,
    );
    let mut gain_sm = ParamSmoother::new(
        params
            .gain_lane
            .map_or(params.gain_db, |l| l.value_at(0.0))
            .clamp(-60.0, 36.0),
        params.sample_rate,
    );
    for i in 0..left.len() {
        let beat = (i as f32 / sr) / spb;
        let wet = mix_sm.step(
            params
                .mix_lane
                .map_or(params.mix, |l| l.value_at(beat))
                .clamp(0.0, 1.0),
        );
        let gain_db_cur = gain_sm.step(
            params
                .gain_lane
                .map_or(params.gain_db, |l| l.value_at(beat))
                .clamp(-60.0, 36.0),
        );
        let gain = 10.0_f32.powf(gain_db_cur / 20.0);
        let dry = 1.0 - wet;
        left[i] = left[i] * dry + wet_left[i] * (gain * wet);
        right[i] = right[i] * dry + wet_right[i] * (gain * wet);
    }
}

struct ParamSmoother {
    state: f32,
    alpha: f32,
}

impl ParamSmoother {
    fn new(init: f32, sample_rate: u32) -> Self {
        let tau_sec = 0.005_f32;
        let alpha = (-1.0 / (tau_sec * sample_rate.max(1) as f32)).exp();
        Self { state: init, alpha }
    }

    fn step(&mut self, target: f32) -> f32 {
        self.state += (1.0 - self.alpha) * (target - self.state);
        self.state
    }
}

fn apply_time_varying_biquad<F>(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    mode: FilterSweepMode,
    block_size: usize,
    params_at: F,
) where
    F: Fn(usize) -> (f32, f32),
{
    let (mut lx1, mut lx2, mut ly1, mut ly2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let (mut rx1, mut rx2, mut ry1, mut ry2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let (c0, q0) = params_at(0);
    let (mut b0, mut b1, mut b2, mut a1, mut a2) = rbj_biquad_coeffs(sample_rate, c0, q0, mode);

    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        if i > 0 && i % block_size == 0 {
            let (ci, qi) = params_at(i);
            (b0, b1, b2, a1, a2) = rbj_biquad_coeffs(sample_rate, ci, qi, mode);
        }
        let lx0 = *l;
        let ly0 = b0 * lx0 + b1 * lx1 + b2 * lx2 - a1 * ly1 - a2 * ly2;
        lx2 = lx1;
        lx1 = lx0;
        ly2 = ly1;
        ly1 = ly0;
        *l = ly0;

        let rx0 = *r;
        let ry0 = b0 * rx0 + b1 * rx1 + b2 * rx2 - a1 * ry1 - a2 * ry2;
        rx2 = rx1;
        rx1 = rx0;
        ry2 = ry1;
        ry1 = ry0;
        *r = ry0;
    }
}

fn soft_knee_cutoff(cutoff_hz: f32, knee_start_hz: f32, ceiling_hz: f32) -> f32 {
    if cutoff_hz <= knee_start_hz || ceiling_hz <= knee_start_hz {
        return cutoff_hz.min(ceiling_hz);
    }
    let span = ceiling_hz - knee_start_hz;
    let over = cutoff_hz - knee_start_hz;
    knee_start_hz + span * (over / (over + span))
}

pub fn keytracked_filter_envelope(
    fe: &FilterEnvelope,
    velocity: f32,
    midi_note: u8,
    max_cutoff_hz: f32,
) -> FilterEnvelope {
    let vel_octaves = 1.5 * (velocity.clamp(0.0, 1.0) - 0.8);
    let key_octaves = 0.5 * ((midi_note as f32 - 60.0) / 12.0);
    let scale = 2.0_f32.powf(vel_octaves + key_octaves);
    let clamp_hz = max_cutoff_hz.max(20.0);
    let knee_start_hz = fe.start_cutoff_hz.max(9_500.0);
    let soft_ceiling_hz = fe.start_cutoff_hz.max(14_000.0).min(clamp_hz);
    FilterEnvelope {
        start_cutoff_hz: soft_knee_cutoff(
            (fe.start_cutoff_hz * scale).clamp(20.0, clamp_hz),
            knee_start_hz,
            soft_ceiling_hz,
        ),
        end_cutoff_hz: soft_knee_cutoff(
            (fe.end_cutoff_hz * scale).clamp(20.0, clamp_hz),
            knee_start_hz,
            soft_ceiling_hz,
        ),
        decay_sec: fe.decay_sec,
        q: fe.q,
    }
}

fn apply_filter_envelope(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    fe: &FilterEnvelope,
) {
    let max_hz = sample_rate as f32 * 0.45;
    let start_hz = fe.start_cutoff_hz.clamp(20.0, max_hz);
    let end_hz = fe.end_cutoff_hz.clamp(20.0, max_hz);
    let decay = fe.decay_sec.max(0.001);
    let ratio = end_hz / start_hz;
    apply_time_varying_biquad(
        left,
        right,
        sample_rate,
        FilterSweepMode::LowPass,
        16,
        |i| {
            let t = i as f32 / sample_rate as f32;
            let frac = (t / decay).clamp(0.0, 1.0);
            (start_hz * ratio.powf(frac), fe.q)
        },
    );
}

struct FilterSweepParams {
    start_hz: f32,
    end_hz: f32,
    start_beat: f32,
    end_beat: f32,
    q: f32,
    mode: FilterSweepMode,
}

fn apply_filter_sweep(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    params: FilterSweepParams,
) {
    let s0 = params.start_hz.max(20.0);
    let e0 = params.end_hz.max(20.0);
    let ratio = e0 / s0;
    let start_sec = params.start_beat * sec_per_beat;
    let span_sec = ((params.end_beat - params.start_beat) * sec_per_beat).max(0.001);

    apply_time_varying_biquad(left, right, sample_rate, params.mode, 32, |i| {
        let t = i as f32 / sample_rate as f32;
        let frac = ((t - start_sec) / span_sec).clamp(0.0, 1.0);
        (s0 * ratio.powf(frac), params.q)
    });
}

struct DelayAutomationParams<'a> {
    delay_beats: f32,
    feedback: f32,
    mix: f32,
    fb_lane: Option<&'a PreparedLane>,
    mix_lane: Option<&'a PreparedLane>,
}

fn apply_stereo_delay_automated(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    params: DelayAutomationParams<'_>,
) {
    let delay_samples = (params.delay_beats.max(0.01) * sec_per_beat * sample_rate as f32)
        .round()
        .max(1.0) as usize;
    let mut buf_l = vec![0.0_f32; delay_samples];
    let mut buf_r = vec![0.0_f32; delay_samples];
    let mut idx = 0usize;

    let sr = sample_rate.max(1) as f32;
    let spb = sec_per_beat.max(1e-6);
    let mut fb_sm = ParamSmoother::new(
        params
            .fb_lane
            .map_or(params.feedback, |l| l.value_at(0.0))
            .clamp(0.0, 0.92),
        sample_rate,
    );
    let mut wet_sm = ParamSmoother::new(
        params
            .mix_lane
            .map_or(params.mix, |l| l.value_at(0.0))
            .clamp(0.0, 1.0),
        sample_rate,
    );

    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        let beat = (i as f32 / sr) / spb;
        let fb = fb_sm.step(
            params
                .fb_lane
                .map_or(params.feedback, |ln| ln.value_at(beat))
                .clamp(0.0, 0.92),
        );
        let wet = wet_sm.step(
            params
                .mix_lane
                .map_or(params.mix, |ln| ln.value_at(beat))
                .clamp(0.0, 1.0),
        );
        let dry = 1.0 - wet;

        let in_l = *l;
        let in_r = *r;
        let del_l = buf_l[idx];
        let del_r = buf_r[idx];

        buf_l[idx] = in_l + del_r * fb;
        buf_r[idx] = in_r * 0.7 + del_l * fb;
        idx = (idx + 1) % delay_samples;

        *l = in_l * dry + del_l * wet;
        *r = in_r * dry + del_r * wet;
    }
}

fn apply_stereo_delay(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    delay_beats: f32,
    feedback: f32,
    mix: f32,
) {
    let delay_samples = (delay_beats.max(0.01) * sec_per_beat * sample_rate as f32)
        .round()
        .max(1.0) as usize;
    let fb = feedback.clamp(0.0, 0.92);
    let wet = mix.clamp(0.0, 1.0);
    let dry = 1.0 - wet;

    let mut buf_l = vec![0.0_f32; delay_samples];
    let mut buf_r = vec![0.0_f32; delay_samples];
    let mut idx = 0usize;

    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        let in_l = *l;
        let in_r = *r;
        let del_l = buf_l[idx];
        let del_r = buf_r[idx];

        // Cross-feed ping-pong gives stereo motion while preserving exact beat timing
        buf_l[idx] = in_l + del_r * fb;
        buf_r[idx] = in_r * 0.7 + del_l * fb;
        idx = (idx + 1) % delay_samples;

        *l = in_l * dry + del_l * wet;
        *r = in_r * dry + del_r * wet;
    }
}

struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * damp2 + self.filter_store * damp1;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

fn process_schroeder_channel(
    samples: &mut [f32],
    sr_scale: f32,
    spread: usize,
    feedback: f32,
    damp1: f32,
    damp2: f32,
    wet: f32,
) {
    let mut combs = [
        CombFilter::new(((1116.0 * sr_scale) as usize) + spread),
        CombFilter::new(((1188.0 * sr_scale) as usize) + spread),
        CombFilter::new(((1277.0 * sr_scale) as usize) + spread),
        CombFilter::new(((1356.0 * sr_scale) as usize) + spread),
    ];
    let mut allpasses = [
        AllpassFilter::new(((556.0 * sr_scale) as usize) + spread),
        AllpassFilter::new(((441.0 * sr_scale) as usize) + spread),
    ];

    let dry = 1.0 - wet;
    for s in samples.iter_mut() {
        let inp = *s;
        let scaled = inp * 0.15;
        let mut acc = 0.0_f32;
        for c in &mut combs {
            acc += c.process(scaled, feedback, damp1, damp2);
        }
        for ap in &mut allpasses {
            acc = ap.process(acc);
        }
        *s = inp * dry + acc * wet;
    }
}

fn apply_schroeder_reverb(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    room_size: f32,
    damping: f32,
    mix: f32,
) {
    let sr_scale = sample_rate as f32 / 44100.0;
    let feedback = 0.70 + room_size.clamp(0.0, 0.98) * 0.26;
    let damp1 = damping.clamp(0.0, 1.0) * 0.45;
    let damp2 = 1.0 - damp1;
    let wet = mix.clamp(0.0, 1.0);

    process_schroeder_channel(left, sr_scale, 0, feedback, damp1, damp2, wet);
    process_schroeder_channel(right, sr_scale, 23, feedback, damp1, damp2, wet);
}

struct ReverbAutomationParams<'a> {
    room_size: f32,
    damping: f32,
    mix: f32,
    room_lane: Option<&'a PreparedLane>,
    damp_lane: Option<&'a PreparedLane>,
    mix_lane: Option<&'a PreparedLane>,
}

fn apply_schroeder_reverb_automated(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    params: ReverbAutomationParams<'_>,
) {
    let sr_scale = sample_rate.max(1) as f32 / 44100.0;
    let sr = sample_rate.max(1) as f32;
    let spb = sec_per_beat.max(1e-6);

    let process_ch = |samples: &mut [f32], spread: usize| {
        let mut combs = [
            CombFilter::new(((1116.0 * sr_scale) as usize) + spread),
            CombFilter::new(((1188.0 * sr_scale) as usize) + spread),
            CombFilter::new(((1277.0 * sr_scale) as usize) + spread),
            CombFilter::new(((1356.0 * sr_scale) as usize) + spread),
        ];
        let mut allpasses = [
            AllpassFilter::new(((556.0 * sr_scale) as usize) + spread),
            AllpassFilter::new(((441.0 * sr_scale) as usize) + spread),
        ];
        let mut room_sm = ParamSmoother::new(
            params
                .room_lane
                .map_or(params.room_size, |l| l.value_at(0.0))
                .clamp(0.0, 0.98),
            sample_rate,
        );
        let mut damp_sm = ParamSmoother::new(
            params
                .damp_lane
                .map_or(params.damping, |l| l.value_at(0.0))
                .clamp(0.0, 1.0),
            sample_rate,
        );
        let mut wet_sm = ParamSmoother::new(
            params
                .mix_lane
                .map_or(params.mix, |l| l.value_at(0.0))
                .clamp(0.0, 1.0),
            sample_rate,
        );

        for (i, s) in samples.iter_mut().enumerate() {
            let beat = (i as f32 / sr) / spb;
            let rs = room_sm.step(
                params
                    .room_lane
                    .map_or(params.room_size, |l| l.value_at(beat))
                    .clamp(0.0, 0.98),
            );
            let dp = damp_sm.step(
                params
                    .damp_lane
                    .map_or(params.damping, |l| l.value_at(beat))
                    .clamp(0.0, 1.0),
            );
            let wet = wet_sm.step(
                params
                    .mix_lane
                    .map_or(params.mix, |l| l.value_at(beat))
                    .clamp(0.0, 1.0),
            );
            let feedback = 0.70 + rs * 0.26;
            let damp1 = dp * 0.45;
            let damp2 = 1.0 - damp1;
            let dry = 1.0 - wet;

            let inp = *s;
            let scaled = inp * 0.15;
            let mut acc = 0.0_f32;
            for c in &mut combs {
                acc += c.process(scaled, feedback, damp1, damp2);
            }
            for ap in &mut allpasses {
                acc = ap.process(acc);
            }
            *s = inp * dry + acc * wet;
        }
    };

    process_ch(left, 0);
    process_ch(right, 23);
}

struct DynamicsParams<'a> {
    threshold_db: f32,
    slope: f32,
    slope_lane: Option<&'a PreparedLane>,
    sec_per_beat: f32,
    attack_sec: f32,
    release_sec: f32,
    makeup_db: f32,
}

fn apply_envelope_dynamics(
    left: &mut [f32],
    right: &mut [f32],
    detector_signal: Option<&[f32]>,
    sample_rate: u32,
    params: DynamicsParams<'_>,
) {
    let atk_coeff = (-1.0 / (params.attack_sec.max(0.0005) * sample_rate as f32)).exp();
    let rel_coeff = (-1.0 / (params.release_sec.max(0.005) * sample_rate as f32)).exp();
    let mut env = 0.0_f32;
    let sr = sample_rate.max(1) as f32;
    let spb = params.sec_per_beat.max(1e-6);

    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        let det = match detector_signal {
            Some(sig) => sig.get(i).copied().unwrap_or(0.0),
            None => l.abs().max(r.abs()),
        };
        let coeff = if det > env { atk_coeff } else { rel_coeff };
        env = coeff * env + (1.0 - coeff) * det;

        let slope = match params.slope_lane {
            Some(lane) => lane.value_at((i as f32 / sr) / spb).clamp(0.0, 1.0),
            None => params.slope,
        };
        let env_db = 20.0 * env.max(1e-6).log10();
        let excess_db = (env_db - params.threshold_db).max(0.0);
        let gain_db = -excess_db * slope + params.makeup_db;
        let gain = 10.0_f32.powf(gain_db / 20.0);
        *l *= gain;
        *r *= gain;
    }
}

fn midpoint_interp_taps() -> [f32; 8] {
    let mut taps = [0.0_f32; 8];
    let half_width = 8.0_f32;
    for (m, tap) in taps.iter_mut().enumerate() {
        let d = m as f32 + 0.5;
        let x = PI * d;
        let sinc = x.sin() / x;
        let w = 0.42 + 0.5 * (PI * d / half_width).cos() + 0.08 * (2.0 * PI * d / half_width).cos();
        *tap = sinc * w;
    }
    let norm: f32 = taps.iter().map(|t| 2.0 * t).sum();
    for tap in &mut taps {
        *tap /= norm;
    }
    taps
}

fn decimation_taps<const PAIRS: usize>() -> (f32, [f32; PAIRS]) {
    let mut pairs = [0.0_f32; PAIRS];
    let half_width = (2 * PAIRS - 1) as f32;
    for (m, pair) in pairs.iter_mut().enumerate() {
        let d = (2 * m + 1) as f32;
        let x = 0.5 * PI * d;
        let sinc = x.sin() / x;
        let w = 0.42 + 0.5 * (PI * d / half_width).cos() + 0.08 * (2.0 * PI * d / half_width).cos();
        *pair = 0.5 * sinc * w;
    }
    let center = 0.5_f32;
    let norm = center + 2.0 * pairs.iter().sum::<f32>();
    for pair in &mut pairs {
        *pair /= norm;
    }
    (center / norm, pairs)
}

fn upsample_2x(input: &[f32]) -> Vec<f32> {
    let taps = midpoint_interp_taps();
    let n = input.len();
    let mut out = vec![0.0_f32; n * 2];
    let at = |idx: isize| -> f32 {
        if idx >= 0 && (idx as usize) < n {
            input[idx as usize]
        } else {
            0.0
        }
    };
    for (i, &sample) in input.iter().enumerate() {
        out[2 * i] = sample;
        let mut acc = 0.0_f32;
        for (m, &c) in taps.iter().enumerate() {
            acc += c * (at(i as isize - m as isize) + at(i as isize + 1 + m as isize));
        }
        out[2 * i + 1] = acc;
    }
    out
}

fn downsample_2x<const PAIRS: usize>(input: &[f32]) -> Vec<f32> {
    let (center, pairs) = decimation_taps::<PAIRS>();
    let n_in = input.len();
    let n_out = n_in / 2;
    let mut out = vec![0.0_f32; n_out];
    let at = |idx: isize| -> f32 {
        if idx >= 0 && (idx as usize) < n_in {
            input[idx as usize]
        } else {
            0.0
        }
    };
    for (i, out_sample) in out.iter_mut().enumerate() {
        let idx = 2 * i;
        let mut acc = center * input[idx];
        for (m, &coef) in pairs.iter().enumerate() {
            let d = (2 * m + 1) as isize;
            acc += coef * (at(idx as isize - d) + at(idx as isize + d));
        }
        *out_sample = acc;
    }
    out
}

fn apply_shaper_channel(samples: &mut [f32], drive: Option<(f32, f32)>) {
    if samples.is_empty() {
        return;
    }
    let mut up = upsample_2x(samples);
    match drive {
        Some((d, norm)) => {
            let inv_norm = 1.0 / norm;
            for v in &mut up {
                *v = (*v * d).tanh() * inv_norm;
            }
        }
        None => {
            for v in &mut up {
                *v = v.tanh();
            }
        }
    }
    let down = downsample_2x::<16>(&up);
    samples.copy_from_slice(&down[..samples.len()]);
}

fn apply_shaper_channel_automated(
    samples: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    drive_lane: &PreparedLane,
) {
    if samples.is_empty() {
        return;
    }
    let mut up = upsample_2x(samples);
    let sr2 = sample_rate.max(1) as f32 * 2.0;
    let spb = sec_per_beat.max(1e-6);
    let mut drive_sm =
        ParamSmoother::new(drive_lane.value_at(0.0).clamp(0.1, 20.0), sample_rate * 2);
    for (i, v) in up.iter_mut().enumerate() {
        let beat = (i as f32 / sr2) / spb;
        let d = drive_sm.step(drive_lane.value_at(beat).clamp(0.1, 20.0));
        let norm = d.tanh().max(1e-4);
        *v = (*v * d).tanh() / norm;
    }
    let down = downsample_2x::<16>(&up);
    samples.copy_from_slice(&down[..samples.len()]);
}

/// Deterministic 2x oversampled saturation applied to a mono buffer (exposed for quality gates).
pub fn saturate_buffer_oversampled(input: &[f32], drive: f32) -> Vec<f32> {
    let mut out = input.to_vec();
    let d = drive.clamp(0.1, 20.0);
    let norm = d.tanh().max(1e-4);
    apply_shaper_channel(&mut out, Some((d, norm)));
    out
}

fn apply_stereo_fx(
    left: &mut [f32],
    right: &mut [f32],
    fx_list: &[FxConfig],
    sample_rate: u32,
    sec_per_beat: f32,
    sidechain_refs: &HashMap<String, Vec<f32>>,
    automation: &NodeAutomation,
) {
    let sr = sample_rate.max(1) as f32;
    let spb = sec_per_beat.max(1e-6);
    let nyquist_cap = sample_rate.max(1) as f32 * 0.45;

    for (fx_idx, fx) in fx_list.iter().enumerate() {
        let has_auto = automation.has_fx_automation(fx_idx);
        match fx {
            FxConfig::Convolve {
                ir_path,
                mix,
                gain_db,
            } => {
                apply_convolution_fx(
                    left,
                    right,
                    ConvolveParams {
                        ir_path,
                        mix: *mix,
                        gain_db: *gain_db,
                        sample_rate,
                        sec_per_beat,
                        mix_lane: automation.fx_lane(fx_idx, FxAutomationParam::Mix),
                        gain_lane: automation.fx_lane(fx_idx, FxAutomationParam::GainDb),
                    },
                );
            }
            FxConfig::Eq { bands } => {
                if bands.len() > 8 {
                    eprintln!(
                        "Warning: Eq has {} bands; only the first 8 are applied",
                        bands.len()
                    );
                }
                for band in bands.iter().take(8) {
                    apply_eq_band(left, right, sample_rate, band);
                }
            }
            FxConfig::Gain { gain_db } => {
                if let Some(lane) = automation.fx_lane(fx_idx, FxAutomationParam::GainDb) {
                    let mut db_sm =
                        ParamSmoother::new(lane.value_at(0.0).clamp(-60.0, 36.0), sample_rate);
                    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                        let g_db =
                            db_sm.step(lane.value_at((i as f32 / sr) / spb).clamp(-60.0, 36.0));
                        let g = 10.0_f32.powf(g_db / 20.0);
                        *l *= g;
                        *r *= g;
                    }
                } else {
                    let linear_gain = 10.0_f32.powf(*gain_db / 20.0);
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        *l *= linear_gain;
                        *r *= linear_gain;
                    }
                }
            }
            FxConfig::Pan { pan } => {
                if let Some(lane) = automation.fx_lane(fx_idx, FxAutomationParam::Pan) {
                    let mut pan_sm =
                        ParamSmoother::new(lane.value_at(0.0).clamp(-1.0, 1.0), sample_rate);
                    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                        let p = pan_sm.step(lane.value_at((i as f32 / sr) / spb).clamp(-1.0, 1.0));
                        let (gl, gr) = channel_pan_gains(p);
                        *l *= gl;
                        *r *= gr;
                    }
                } else {
                    let (left_gain, right_gain) = channel_pan_gains(*pan);
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        *l *= left_gain;
                        *r *= right_gain;
                    }
                }
            }
            FxConfig::LowPass { cutoff_hz, q } => {
                if has_auto {
                    let c_lane = automation.fx_lane(fx_idx, FxAutomationParam::CutoffHz);
                    let q_lane = automation.fx_lane(fx_idx, FxAutomationParam::Q);
                    let base_q = q.unwrap_or(0.707_106_77);
                    apply_time_varying_biquad(
                        left,
                        right,
                        sample_rate,
                        FilterSweepMode::LowPass,
                        32,
                        |i| {
                            let beat = (i as f32 / sr) / spb;
                            let c = c_lane.map_or(*cutoff_hz, |l| l.value_at(beat));
                            let qv = q_lane.map_or(base_q, |l| l.value_at(beat));
                            (c.clamp(20.0, nyquist_cap), qv.clamp(0.1, 20.0))
                        },
                    );
                } else if let Some(q_val) = q {
                    apply_biquad_filter(
                        left,
                        right,
                        sample_rate,
                        *cutoff_hz,
                        *q_val,
                        FilterSweepMode::LowPass,
                    );
                } else {
                    let rc = 1.0 / (2.0 * PI * cutoff_hz.max(10.0));
                    let dt = 1.0 / sample_rate as f32;
                    let alpha = dt / (rc + dt);

                    let mut prev_l = 0.0_f32;
                    for l in left.iter_mut() {
                        *l = prev_l + alpha * (*l - prev_l);
                        prev_l = *l;
                    }

                    let mut prev_r = 0.0_f32;
                    for r in right.iter_mut() {
                        *r = prev_r + alpha * (*r - prev_r);
                        prev_r = *r;
                    }
                }
            }
            FxConfig::HighPass { cutoff_hz, q } => {
                if has_auto {
                    let c_lane = automation.fx_lane(fx_idx, FxAutomationParam::CutoffHz);
                    let q_lane = automation.fx_lane(fx_idx, FxAutomationParam::Q);
                    let base_q = q.unwrap_or(0.707_106_77);
                    apply_time_varying_biquad(
                        left,
                        right,
                        sample_rate,
                        FilterSweepMode::HighPass,
                        32,
                        |i| {
                            let beat = (i as f32 / sr) / spb;
                            let c = c_lane.map_or(*cutoff_hz, |l| l.value_at(beat));
                            let qv = q_lane.map_or(base_q, |l| l.value_at(beat));
                            (c.clamp(20.0, nyquist_cap), qv.clamp(0.1, 20.0))
                        },
                    );
                } else if let Some(q_val) = q {
                    apply_biquad_filter(
                        left,
                        right,
                        sample_rate,
                        *cutoff_hz,
                        *q_val,
                        FilterSweepMode::HighPass,
                    );
                } else {
                    let rc = 1.0 / (2.0 * PI * cutoff_hz.max(10.0));
                    let dt = 1.0 / sample_rate as f32;
                    let alpha = rc / (rc + dt);

                    let mut prev_out_l = 0.0_f32;
                    let mut prev_in_l = 0.0_f32;
                    for l in left.iter_mut() {
                        let cur_in = *l;
                        prev_out_l = alpha * (prev_out_l + cur_in - prev_in_l);
                        prev_in_l = cur_in;
                        *l = prev_out_l;
                    }

                    let mut prev_out_r = 0.0_f32;
                    let mut prev_in_r = 0.0_f32;
                    for r in right.iter_mut() {
                        let cur_in = *r;
                        prev_out_r = alpha * (prev_out_r + cur_in - prev_in_r);
                        prev_in_r = cur_in;
                        *r = prev_out_r;
                    }
                }
            }
            FxConfig::Saturate { drive } => {
                if let Some(lane) = automation.fx_lane(fx_idx, FxAutomationParam::Drive) {
                    apply_shaper_channel_automated(left, sample_rate, sec_per_beat, lane);
                    apply_shaper_channel_automated(right, sample_rate, sec_per_beat, lane);
                } else {
                    let d = drive.clamp(0.1, 20.0);
                    let norm = d.tanh().max(1e-4);
                    apply_shaper_channel(left, Some((d, norm)));
                    apply_shaper_channel(right, Some((d, norm)));
                }
            }
            FxConfig::SoftClip => {
                apply_shaper_channel(left, None);
                apply_shaper_channel(right, None);
            }
            FxConfig::Delay {
                delay_beats,
                feedback,
                mix,
            } => {
                if has_auto {
                    apply_stereo_delay_automated(
                        left,
                        right,
                        sample_rate,
                        sec_per_beat,
                        DelayAutomationParams {
                            delay_beats: *delay_beats,
                            feedback: *feedback,
                            mix: *mix,
                            fb_lane: automation.fx_lane(fx_idx, FxAutomationParam::Feedback),
                            mix_lane: automation.fx_lane(fx_idx, FxAutomationParam::Mix),
                        },
                    );
                } else {
                    apply_stereo_delay(
                        left,
                        right,
                        sample_rate,
                        sec_per_beat,
                        *delay_beats,
                        *feedback,
                        *mix,
                    );
                }
            }
            FxConfig::Reverb {
                room_size,
                damping,
                mix,
            } => {
                if has_auto {
                    apply_schroeder_reverb_automated(
                        left,
                        right,
                        sample_rate,
                        sec_per_beat,
                        ReverbAutomationParams {
                            room_size: *room_size,
                            damping: *damping,
                            mix: *mix,
                            room_lane: automation.fx_lane(fx_idx, FxAutomationParam::RoomSize),
                            damp_lane: automation.fx_lane(fx_idx, FxAutomationParam::Damping),
                            mix_lane: automation.fx_lane(fx_idx, FxAutomationParam::Mix),
                        },
                    );
                } else {
                    apply_schroeder_reverb(left, right, sample_rate, *room_size, *damping, *mix);
                }
            }
            FxConfig::Sidechain {
                source_track,
                amount,
                threshold_db,
                attack_sec,
                release_sec,
            } => {
                if let Some(detector) = sidechain_refs.get(source_track) {
                    apply_envelope_dynamics(
                        left,
                        right,
                        Some(detector.as_slice()),
                        sample_rate,
                        DynamicsParams {
                            threshold_db: *threshold_db,
                            slope: amount.clamp(0.0, 1.0),
                            slope_lane: automation.fx_lane(fx_idx, FxAutomationParam::Mix),
                            sec_per_beat,
                            attack_sec: *attack_sec,
                            release_sec: *release_sec,
                            makeup_db: 0.0,
                        },
                    );
                } else {
                    eprintln!(
                        "Warning: Sidechain source_track '{}' not found",
                        source_track
                    );
                }
            }
            FxConfig::Compressor {
                threshold_db,
                ratio,
                attack_sec,
                release_sec,
                makeup_db,
            } => {
                let slope = 1.0 - 1.0 / ratio.max(1.0);
                apply_envelope_dynamics(
                    left,
                    right,
                    None,
                    sample_rate,
                    DynamicsParams {
                        threshold_db: *threshold_db,
                        slope,
                        slope_lane: None,
                        sec_per_beat,
                        attack_sec: *attack_sec,
                        release_sec: *release_sec,
                        makeup_db: *makeup_db,
                    },
                );
            }
            FxConfig::StereoWidth { width } => {
                if let Some(lane) = automation.fx_lane(fx_idx, FxAutomationParam::Width) {
                    let mut w_sm =
                        ParamSmoother::new(lane.value_at(0.0).clamp(0.0, 3.0), sample_rate);
                    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                        let w = w_sm.step(lane.value_at((i as f32 / sr) / spb).clamp(0.0, 3.0));
                        let mid = (*l + *r) * 0.5;
                        let side = (*l - *r) * 0.5 * w;
                        *l = mid + side;
                        *r = mid - side;
                    }
                } else {
                    let w = width.clamp(0.0, 3.0);
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        let mid = (*l + *r) * 0.5;
                        let side = (*l - *r) * 0.5 * w;
                        *l = mid + side;
                        *r = mid - side;
                    }
                }
            }
            FxConfig::BandPass { cutoff_hz, q } => {
                if has_auto {
                    let c_lane = automation.fx_lane(fx_idx, FxAutomationParam::CutoffHz);
                    let q_lane = automation.fx_lane(fx_idx, FxAutomationParam::Q);
                    apply_time_varying_biquad(
                        left,
                        right,
                        sample_rate,
                        FilterSweepMode::BandPass,
                        32,
                        |i| {
                            let beat = (i as f32 / sr) / spb;
                            let c = c_lane.map_or(*cutoff_hz, |l| l.value_at(beat));
                            let qv = q_lane.map_or(*q, |l| l.value_at(beat));
                            (c.clamp(20.0, nyquist_cap), qv.clamp(0.1, 20.0))
                        },
                    );
                } else {
                    apply_biquad_filter(
                        left,
                        right,
                        sample_rate,
                        *cutoff_hz,
                        *q,
                        FilterSweepMode::BandPass,
                    );
                }
            }
            FxConfig::FilterSweep {
                start_hz,
                end_hz,
                start_beat,
                end_beat,
                q,
                mode,
            } => {
                apply_filter_sweep(
                    left,
                    right,
                    sample_rate,
                    sec_per_beat,
                    FilterSweepParams {
                        start_hz: *start_hz,
                        end_hz: *end_hz,
                        start_beat: *start_beat,
                        end_beat: *end_beat,
                        q: *q,
                        mode: *mode,
                    },
                );
            }
            FxConfig::Limiter {
                ceiling_dbtp,
                release_sec,
                lookahead_ms,
                gain_db,
            } => {
                apply_lookahead_limiter(
                    left,
                    right,
                    sample_rate,
                    *ceiling_dbtp,
                    *release_sec,
                    *lookahead_ms,
                    *gain_db,
                );
            }
            FxConfig::MultibandCompressor {
                low_crossover_hz,
                high_crossover_hz,
                low,
                mid,
                high,
                ceiling_dbtp,
            } => {
                apply_multiband_compressor(
                    left,
                    right,
                    sample_rate,
                    sec_per_beat,
                    MultibandParams {
                        low_crossover_hz: *low_crossover_hz,
                        high_crossover_hz: *high_crossover_hz,
                        low: *low,
                        mid: *mid,
                        high: *high,
                        ceiling_dbtp: *ceiling_dbtp,
                    },
                );
            }
        }
    }
}

struct MultibandParams {
    low_crossover_hz: f32,
    high_crossover_hz: f32,
    low: MultibandBandConfig,
    mid: MultibandBandConfig,
    high: MultibandBandConfig,
    ceiling_dbtp: Option<f32>,
}

type StereoPair = (Vec<f32>, Vec<f32>);

fn apply_lr4_split(
    left: &[f32],
    right: &[f32],
    sample_rate: u32,
    cutoff_hz: f32,
) -> (StereoPair, StereoPair) {
    let q_bw = std::f32::consts::FRAC_1_SQRT_2;
    let mut lp_l = left.to_vec();
    let mut lp_r = right.to_vec();
    let mut hp_l = left.to_vec();
    let mut hp_r = right.to_vec();
    for _ in 0..2 {
        apply_biquad_filter(
            &mut lp_l,
            &mut lp_r,
            sample_rate,
            cutoff_hz,
            q_bw,
            FilterSweepMode::LowPass,
        );
        apply_biquad_filter(
            &mut hp_l,
            &mut hp_r,
            sample_rate,
            cutoff_hz,
            q_bw,
            FilterSweepMode::HighPass,
        );
    }
    ((lp_l, lp_r), (hp_l, hp_r))
}

fn apply_allpass_2nd(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    cutoff_hz: f32,
    q: f32,
) {
    let nyquist_guard = (sample_rate as f32 * 0.45).max(100.0);
    let freq = cutoff_hz.clamp(20.0, nyquist_guard);
    let w0 = 2.0 * PI * freq / sample_rate.max(1) as f32;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q.clamp(0.1, 20.0));
    let a0 = 1.0 + alpha;
    let b0 = (1.0 - alpha) / a0;
    let b1 = (-2.0 * cos_w0) / a0;
    let b2 = 1.0;
    let a1 = b1;
    let a2 = b0;
    apply_biquad_channel(left, b0, b1, b2, a1, a2);
    apply_biquad_channel(right, b0, b1, b2, a1, a2);
}

fn apply_multiband_compressor(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    sec_per_beat: f32,
    params: MultibandParams,
) {
    let n = left.len().min(right.len());
    if n == 0 {
        return;
    }
    let nyquist = (sample_rate.max(1) as f32 * 0.45).max(200.0);
    let low_hz = if params.low_crossover_hz.is_finite() {
        params.low_crossover_hz.clamp(40.0, nyquist * 0.65)
    } else {
        180.0
    };
    let min_high = (low_hz * 1.25).min(nyquist * 0.9);
    let high_hz = if params.high_crossover_hz.is_finite() {
        params.high_crossover_hz.clamp(min_high, nyquist * 0.95)
    } else {
        2500.0_f32.max(min_high)
    };

    let ((mut low_l, mut low_r), (rem_l, rem_r)) =
        apply_lr4_split(&left[..n], &right[..n], sample_rate, low_hz);
    apply_allpass_2nd(
        &mut low_l,
        &mut low_r,
        sample_rate,
        high_hz,
        std::f32::consts::FRAC_1_SQRT_2,
    );
    let ((mut mid_l, mut mid_r), (mut high_l, mut high_r)) =
        apply_lr4_split(&rem_l, &rem_r, sample_rate, high_hz);

    for ((bl, br), cfg) in [
        ((&mut low_l, &mut low_r), params.low),
        ((&mut mid_l, &mut mid_r), params.mid),
        ((&mut high_l, &mut high_r), params.high),
    ] {
        let ratio = cfg.ratio.clamp(1.0, 20.0);
        if ratio > 1.0 || cfg.makeup_db != 0.0 {
            apply_envelope_dynamics(
                bl,
                br,
                None,
                sample_rate,
                DynamicsParams {
                    threshold_db: cfg.threshold_db.clamp(-60.0, 0.0),
                    slope: 1.0 - 1.0 / ratio,
                    slope_lane: None,
                    sec_per_beat,
                    attack_sec: cfg.attack_sec,
                    release_sec: cfg.release_sec,
                    makeup_db: cfg.makeup_db.clamp(-24.0, 24.0),
                },
            );
        }
    }

    for i in 0..n {
        left[i] = low_l[i] + mid_l[i] + high_l[i];
        right[i] = low_r[i] + mid_r[i] + high_r[i];
    }

    if let Some(ceiling) = params.ceiling_dbtp {
        apply_lookahead_limiter(left, right, sample_rate, ceiling, 0.08, 5.0, 0.0);
    }
}

fn trim_silence_tail(
    left: &mut Vec<f32>,
    right: &mut Vec<f32>,
    cfg: TailTrimConfig,
    sample_rate: u32,
    loop_samples: Option<(u32, u32)>,
) -> usize {
    let n = left.len().min(right.len());
    if n == 0 {
        return 0;
    }
    let thresh_db = if cfg.threshold_db.is_finite() {
        cfg.threshold_db.clamp(-96.0, -6.0)
    } else {
        -50.0
    };
    let threshold = 10.0_f32.powf(thresh_db / 20.0);
    let Some(last_active) = (0..n)
        .rev()
        .find(|&i| left[i].abs().max(right[i].abs()) >= threshold)
    else {
        return 0;
    };

    let keep_ms = if cfg.keep_ms.is_finite() {
        cfg.keep_ms.clamp(0.0, 2000.0)
    } else {
        10.0
    };
    let fade_ms = if cfg.fade_out_ms.is_finite() {
        cfg.fade_out_ms.clamp(0.0, 2000.0)
    } else {
        15.0
    };
    let keep_samples = (keep_ms * 0.001 * sample_rate as f32).round() as usize;
    let fade_samples = (fade_ms * 0.001 * sample_rate as f32).round() as usize;

    let loop_end = loop_samples
        .map(|(_, end)| (end as usize).min(n))
        .unwrap_or(0);
    let target_len = (last_active + 1 + keep_samples + fade_samples)
        .min(n)
        .max(loop_end);
    if target_len >= n {
        return 0;
    }

    left.truncate(target_len);
    right.truncate(target_len);

    let fade_len = fade_samples.min(target_len.saturating_sub(loop_end));
    if fade_len > 0 {
        let start = target_len - fade_len;
        for k in 0..fade_len {
            let t = (k + 1) as f32 / fade_len as f32;
            let gain = 0.5 * (1.0 + (PI * t).cos());
            left[start + k] *= gain;
            right[start + k] *= gain;
        }
    }
    fade_len
}

fn apply_tail_fade_interleaved(samples: &mut [f32], fade_frames: usize) {
    let frames = samples.len() / 2;
    let fade_len = fade_frames.min(frames);
    if fade_len == 0 {
        return;
    }
    let start_frame = frames - fade_len;
    for k in 0..fade_len {
        let t = (k + 1) as f32 / fade_len as f32;
        let gain = 0.5 * (1.0 + (PI * t).cos());
        let idx = (start_frame + k) * 2;
        samples[idx] *= gain;
        samples[idx + 1] *= gain;
    }
}

fn apply_loudness_trim(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    target_db: f32,
    measured_db: f32,
    target_bounds: (f32, f32),
    quiet_floor_db: f32,
) {
    if measured_db <= quiet_floor_db {
        return;
    }
    let clamped_target = target_db.clamp(target_bounds.0, target_bounds.1);
    let trim_db = (clamped_target - measured_db).clamp(-24.0, 24.0);
    apply_lookahead_limiter(left, right, sample_rate, -1.0, 0.1, 5.0, trim_db);
}

fn apply_master_target_lufs(
    left: &mut [f32],
    right: &mut [f32],
    target_lufs: Option<f32>,
    sample_rate: u32,
) {
    let Some(target) = target_lufs else {
        return;
    };
    if !target.is_finite() {
        eprintln!("Warning: ignoring non-finite master_target_lufs ({target})");
        return;
    }
    let current_lufs = crate::telemetry::measure_integrated_lufs_lr(left, right, sample_rate);
    apply_loudness_trim(
        left,
        right,
        sample_rate,
        target,
        current_lufs,
        (-36.0, -4.0),
        -70.0,
    );
}

fn apply_master_target_rms_db(
    left: &mut [f32],
    right: &mut [f32],
    target_rms_db: Option<f32>,
    sample_rate: u32,
) {
    let Some(target) = target_rms_db else {
        return;
    };
    if !target.is_finite() {
        eprintln!("Warning: ignoring non-finite master_target_rms_db ({target})");
        return;
    }
    let n = left.len().min(right.len());
    if n == 0 {
        return;
    }
    let sum_sq: f64 = left[..n]
        .iter()
        .chain(right[..n].iter())
        .map(|&s| (s as f64) * (s as f64))
        .sum();
    let rms = (sum_sq / (n * 2) as f64).sqrt();
    let current_rms_db = if rms > 1e-10 {
        (20.0 * rms.log10()) as f32
    } else {
        -96.0
    };
    apply_loudness_trim(
        left,
        right,
        sample_rate,
        target,
        current_rms_db,
        (-48.0, -3.0),
        -80.0,
    );
}

fn apply_lookahead_limiter(
    left: &mut [f32],
    right: &mut [f32],
    sample_rate: u32,
    ceiling_dbtp: f32,
    release_sec: f32,
    lookahead_ms: f32,
    gain_db: f32,
) {
    let n = left.len().min(right.len());
    if n == 0 {
        return;
    }
    let ceil_db = if ceiling_dbtp.is_finite() {
        ceiling_dbtp.clamp(-24.0, 0.0)
    } else {
        -1.0
    };
    let ceiling = 10.0_f32.powf(ceil_db / 20.0);
    let rel = if release_sec.is_finite() {
        release_sec.clamp(0.005, 2.0)
    } else {
        0.1
    };
    let lookahead_frames = if lookahead_ms.is_finite() {
        ((lookahead_ms.clamp(0.5, 20.0) * 0.001 * sample_rate.max(1) as f32).round() as usize)
            .max(1)
    } else {
        ((0.005 * sample_rate.max(1) as f32).round() as usize).max(1)
    };
    let drive_db = if gain_db.is_finite() {
        gain_db.clamp(-24.0, 24.0)
    } else {
        0.0
    };
    if drive_db != 0.0 {
        let drive = 10.0_f32.powf(drive_db / 20.0);
        for sample in left[..n].iter_mut().chain(right[..n].iter_mut()) {
            *sample *= drive;
        }
    }

    let tp_l = crate::telemetry::channel_true_peaks_4x(&left[..n]);
    let tp_r = crate::telemetry::channel_true_peaks_4x(&right[..n]);

    let mut req = Vec::with_capacity(n);
    for i in 0..n {
        let tp = tp_l[i].max(tp_r[i]);
        req.push(if tp > ceiling { ceiling / tp } else { 1.0 });
    }

    // Hold each peak's minimum gain across the 12-tap FIR half-width (+/-6 frames)
    // so post-gain 4x true-peak interpolation stays strictly <= ceiling.
    const FIR_PAD: usize = 6;
    let mut gain = vec![1.0_f32; n];
    for (i, g) in gain.iter_mut().enumerate() {
        let lo = i.saturating_sub(FIR_PAD);
        let hi = (i + FIR_PAD).min(n - 1);
        *g = req[lo..=hi].iter().copied().fold(1.0_f32, f32::min);
    }

    // Smooth lookahead pre-attack ramp (backward scan)
    let look_f = lookahead_frames as f32;
    for i in (0..n.saturating_sub(1)).rev() {
        if gain[i] > gain[i + 1] {
            let step = (1.0 - gain[i + 1]) / look_f;
            gain[i] = gain[i].min(gain[i + 1] + step);
        }
    }

    // Smooth exponential release (forward scan)
    let rel_coeff = (-1.0 / (rel * sample_rate.max(1) as f32)).exp();
    for i in 1..n {
        let released = 1.0 - rel_coeff * (1.0 - gain[i - 1]);
        gain[i] = gain[i].min(released);
    }

    for i in 0..n {
        let g = gain[i];
        left[i] *= g;
        right[i] *= g;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WavFormat {
    #[default]
    Pcm16,
    Pcm24,
    Float32,
}

pub fn parse_wav_format(raw: &str) -> Result<WavFormat, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "16" | "pcm16" | "i16" => Ok(WavFormat::Pcm16),
        "24" | "pcm24" | "i24" => Ok(WavFormat::Pcm24),
        "32" | "f32" | "float32" | "float" => Ok(WavFormat::Float32),
        other => Err(format!(
            "Unknown WAV format '{other}'. Expected: 16, 24, or f32."
        )),
    }
}

pub fn export_wav<P: AsRef<Path>>(
    audio: &RenderedAudio,
    path: P,
) -> Result<(), Box<dyn std::error::Error>> {
    export_wav_with_format(audio, path, WavFormat::Pcm16)
}

pub fn export_wav_with_format<P: AsRef<Path>>(
    audio: &RenderedAudio,
    path: P,
    format: WavFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let (bits_per_sample, sample_format) = match format {
        WavFormat::Pcm16 => (16, hound::SampleFormat::Int),
        WavFormat::Pcm24 => (24, hound::SampleFormat::Int),
        WavFormat::Float32 => (32, hound::SampleFormat::Float),
    };
    let spec = WavSpec {
        channels: audio.channels,
        sample_rate: audio.sample_rate,
        bits_per_sample,
        sample_format,
    };

    let p = path.as_ref();
    {
        let mut writer = WavWriter::create(p, spec)?;
        match format {
            WavFormat::Pcm16 => {
                let mut dither_rng = DeterministicNoise::new(0x9e3779b9);
                for &sample in &audio.samples {
                    let clamped = sample.clamp(-1.0, 1.0);
                    let dither = if clamped == 0.0 {
                        0.0
                    } else {
                        0.5 * (dither_rng.next_sample() - dither_rng.next_sample())
                    };
                    let quantized = (clamped * i16::MAX as f32 + dither)
                        .round()
                        .clamp(i16::MIN as f32, i16::MAX as f32)
                        as i16;
                    writer.write_sample(quantized)?;
                }
            }
            WavFormat::Pcm24 => {
                const I24_MAX: f32 = 8_388_607.0;
                const I24_MIN: f32 = -8_388_608.0;
                for &sample in &audio.samples {
                    let clamped = sample.clamp(-1.0, 1.0);
                    let quantized = (clamped * I24_MAX).round().clamp(I24_MIN, I24_MAX) as i32;
                    writer.write_sample(quantized)?;
                }
            }
            WavFormat::Float32 => {
                for &sample in &audio.samples {
                    writer.write_sample(sample)?;
                }
            }
        }
        writer.finalize()?;
    }

    if let Some((start_sample, end_sample)) = audio.loop_samples {
        inject_smpl_chunk(p, audio.sample_rate, start_sample, end_sample)?;
    }

    Ok(())
}

/// Reads normalized `f32` PCM samples from 8/16/24/32-bit integer or 32-bit float WAV files.
pub fn read_wav_samples<P: AsRef<Path>>(
    path: P,
) -> Result<(Vec<f32>, u32, u16), Box<dyn std::error::Error>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let max_val = ((1_i64 << spec.bits_per_sample.saturating_sub(1).max(1)) - 1) as f32;
            reader
                .samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 / max_val)
                .collect()
        }
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
    };
    Ok((samples, spec.sample_rate, spec.channels))
}

/// Exports rendered audio as OGG Vorbis via `ffmpeg` (`libvorbis`), embedding
/// Godot-compatible `LOOPSTART` and `LOOPLENGTH` Vorbis comment tags when loop points exist.
pub fn export_ogg<P: AsRef<Path>>(
    audio: &RenderedAudio,
    path: P,
) -> Result<(), Box<dyn std::error::Error>> {
    let seq = TEMP_OGG_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_wav =
        std::env::temp_dir().join(format!("auralis_ogg_{}_{}.wav", std::process::id(), seq));
    export_wav(audio, &tmp_wav)?;

    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(&tmp_wav)
        .arg("-c:a")
        .arg("libvorbis")
        .arg("-q:a")
        .arg("5");

    if let Some((start, end)) = audio.loop_samples {
        let length = end.saturating_sub(start);
        cmd.arg("-metadata")
            .arg(format!("LOOPSTART={}", start))
            .arg("-metadata")
            .arg(format!("LOOPLENGTH={}", length));
    }

    let out_path = path.as_ref();
    cmd.arg(out_path);

    let output = cmd.output();
    let _ = std::fs::remove_file(&tmp_wav);

    let output = output.map_err(|e| {
        format!(
            "Failed to invoke ffmpeg for OGG export ({}): {}",
            out_path.display(),
            e
        )
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffmpeg OGG export failed: {}", stderr.trim()).into());
    }

    Ok(())
}

/// Exports audio according to output file extension (`.ogg` -> Vorbis, otherwise WAV).
pub fn export_audio<P: AsRef<Path>>(
    audio: &RenderedAudio,
    path: P,
) -> Result<(), Box<dyn std::error::Error>> {
    export_audio_with_format(audio, path, WavFormat::Pcm16)
}

pub fn export_audio_with_format<P: AsRef<Path>>(
    audio: &RenderedAudio,
    path: P,
    wav_format: WavFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let p = path.as_ref();
    if p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
    {
        export_ogg(audio, p)
    } else {
        export_wav_with_format(audio, p, wav_format)
    }
}

fn inject_smpl_chunk(
    path: &Path,
    sample_rate: u32,
    start_sample: u32,
    end_sample: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;

    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Ok(());
    }

    // RIFF 'smpl' chunk (60 bytes data + 8 bytes header = 68 bytes)
    let mut chunk = Vec::with_capacity(68);
    chunk.extend_from_slice(b"smpl");
    chunk.extend_from_slice(&60u32.to_le_bytes()); // Chunk data size = 60

    chunk.extend_from_slice(&0u32.to_le_bytes()); // Manufacturer
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Product
    let sample_period = (1_000_000_000.0 / sample_rate as f64).round() as u32;
    chunk.extend_from_slice(&sample_period.to_le_bytes()); // Nanoseconds per sample
    chunk.extend_from_slice(&60u32.to_le_bytes()); // MIDI Unity Note (60 = C4)
    chunk.extend_from_slice(&0u32.to_le_bytes()); // MIDI Pitch Fraction
    chunk.extend_from_slice(&0u32.to_le_bytes()); // SMPTE Format
    chunk.extend_from_slice(&0u32.to_le_bytes()); // SMPTE Offset
    chunk.extend_from_slice(&1u32.to_le_bytes()); // Num Sample Loops = 1
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Sampler Data = 0

    // Loop 0 (24 bytes):
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Cue Point ID
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Type = 0 (Forward loop)
    chunk.extend_from_slice(&start_sample.to_le_bytes()); // Loop Start
    chunk.extend_from_slice(&end_sample.to_le_bytes()); // Loop End
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Fraction
    chunk.extend_from_slice(&0u32.to_le_bytes()); // Play Count (0 = Infinite)

    file.seek(SeekFrom::End(0))?;
    file.write_all(&chunk)?;

    // Update RIFF chunk size at offset 4..8 (total file len - 8)
    let updated_riff_size = (file_len + chunk.len() as u64 - 8) as u32;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&updated_riff_size.to_le_bytes())?;
    file.flush()?;

    Ok(())
}

pub fn read_wav_loop_points<P: AsRef<Path>>(path: P) -> Option<(u32, u32)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;

    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return None;
    }

    let mut chunk_header = [0u8; 8];
    while file.read_exact(&mut chunk_header).is_ok() {
        let chunk_id = &chunk_header[0..4];
        let chunk_size = u32::from_le_bytes([
            chunk_header[4],
            chunk_header[5],
            chunk_header[6],
            chunk_header[7],
        ]);

        if chunk_id == b"smpl" && chunk_size >= 60 {
            let mut data = vec![0u8; chunk_size as usize];
            file.read_exact(&mut data).ok()?;
            let start = u32::from_le_bytes([data[44], data[45], data[46], data[47]]);
            let end = u32::from_le_bytes([data[48], data[49], data[50], data[51]]);
            return Some((start, end));
        } else {
            let skip_bytes = if chunk_size % 2 != 0 {
                chunk_size as i64 + 1
            } else {
                chunk_size as i64
            };
            if file.seek(SeekFrom::Current(skip_bytes)).is_err() {
                break;
            }
        }
    }

    None
}
