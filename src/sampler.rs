use crate::model::{NoteEvent, SampleZone};
use crate::soundfont::resolve_asset_path;
use hound::{SampleFormat, WavReader};
use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{PI, SQRT_2};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub struct LoadedSample {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

static SAMPLE_CACHE: Mutex<Option<HashMap<PathBuf, Arc<LoadedSample>>>> = Mutex::new(None);

pub fn get_or_load_sample<P: AsRef<Path>>(
    path: P,
) -> Result<Arc<LoadedSample>, Box<dyn std::error::Error>> {
    let path_buf = resolve_asset_path(path);
    let mut guard = SAMPLE_CACHE.lock().map_err(|e| e.to_string())?;
    let cache = guard.get_or_insert_with(HashMap::new);

    if let Some(sample) = cache.get(&path_buf) {
        return Ok(Arc::clone(sample));
    }

    let mut reader = WavReader::open(&path_buf)?;
    let spec = reader.spec();
    let ch = spec.channels.max(1) as usize;

    let interleaved: Vec<f32> = match spec.sample_format {
        SampleFormat::Int => {
            let max_val = ((1_i64 << spec.bits_per_sample.saturating_sub(1).max(1)) - 1) as f32;
            reader
                .samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 / max_val)
                .collect()
        }
        SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
    };

    let frames = interleaved.len() / ch;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);

    for frame in 0..frames {
        let base = frame * ch;
        let l = interleaved[base];
        let r = if ch >= 2 { interleaved[base + 1] } else { l };
        left.push(l);
        right.push(r);
    }

    let loaded = Arc::new(LoadedSample {
        sample_rate: spec.sample_rate,
        left,
        right,
    });
    cache.insert(path_buf, Arc::clone(&loaded));
    Ok(loaded)
}

/// Catmull-Rom cubic interpolation between `p1` (t=0) and `p2` (t=1).
pub fn cubic_interpolate(p0: f32, p1: f32, p2: f32, p3: f32, frac: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * frac + b) * frac + c) * frac + p1
}

pub fn render_sample_track(
    events: &[NoteEvent],
    wav_path: &str,
    root_midi: u8,
    sample_rate: u32,
    sec_per_beat: f32,
    total_samples: usize,
) -> Result<(Vec<f32>, Vec<f32>), Box<dyn std::error::Error>> {
    let sample = get_or_load_sample(wav_path)?;
    let mut out_left = vec![0.0_f32; total_samples];
    let mut out_right = vec![0.0_f32; total_samples];

    if sample.left.is_empty() {
        return Ok((out_left, out_right));
    }

    let sr_ratio = sample.sample_rate as f64 / sample_rate.max(1) as f64;
    let fade_target = (0.01 * sample_rate as f32).round().max(1.0) as usize;

    for ev in events {
        let start_sample = (ev.start_beats * sec_per_beat * sample_rate as f32) as usize;
        let dur_samples = (ev.duration_beats * sec_per_beat * sample_rate as f32).round() as usize;
        if dur_samples == 0 || start_sample >= total_samples {
            continue;
        }

        let fade_samples = fade_target.min((dur_samples / 4).max(1));
        let glide_samples = (ev.glide_beats.unwrap_or(ev.duration_beats).max(0.0001)
            * sec_per_beat
            * sample_rate as f32)
            .max(1.0);
        let notes = ev.notes();
        let vel_per_voice = ev.velocity / (notes.len().max(1) as f32).sqrt();
        let max_offset = dur_samples.min(total_samples - start_sample);

        for &midi in &notes {
            let mut src_pos = 0.0_f64;
            for offset in 0..max_offset {
                let idx0 = src_pos.floor() as usize;
                if idx0 >= sample.left.len() {
                    break;
                }
                let frac = (src_pos - idx0 as f64) as f32;
                let len = sample.left.len();
                let im1 = idx0.saturating_sub(1);
                let ip1 = (idx0 + 1).min(len - 1);
                let ip2 = (idx0 + 2).min(len - 1);

                let l_val = cubic_interpolate(
                    sample.left[im1],
                    sample.left[idx0],
                    sample.left[ip1],
                    sample.left[ip2],
                    frac,
                );
                let r_val = cubic_interpolate(
                    sample.right[im1],
                    sample.right[idx0],
                    sample.right[ip1],
                    sample.right[ip2],
                    frac,
                );
                let env = if offset >= dur_samples.saturating_sub(fade_samples) {
                    (dur_samples - offset) as f32 / fade_samples as f32
                } else {
                    1.0
                };

                let dst = start_sample + offset;
                out_left[dst] += l_val * env * vel_per_voice;
                out_right[dst] += r_val * env * vel_per_voice;

                let cur_midi = if let Some(target_midi) = ev.slide_to_midi {
                    let g_frac = (offset as f32 / glide_samples).clamp(0.0, 1.0);
                    midi as f32 + (target_midi as f32 - midi as f32) * g_frac
                } else {
                    midi as f32
                };
                let pitch_ratio = 2.0_f64.powf(((cur_midi - root_midi as f32) / 12.0) as f64);
                src_pos += sr_ratio * pitch_ratio;
            }
        }
    }

    Ok((out_left, out_right))
}

fn select_sampler_zones(
    zones: &[SampleZone],
    loaded: &[Option<Arc<LoadedSample>>],
    midi: u8,
    velocity: f32,
    rr_counters: &mut BTreeMap<String, usize>,
) -> Vec<usize> {
    let velocity_for_range = velocity.clamp(0.0, 1.0);
    let mut selected = Vec::new();
    let mut round_robin_groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();

    for (idx, zone) in zones.iter().enumerate() {
        if loaded[idx]
            .as_ref()
            .is_none_or(|sample| sample.left.is_empty())
        {
            continue;
        }
        if midi < zone.key_min || midi > zone.key_max {
            continue;
        }
        if velocity_for_range < zone.vel_min || velocity_for_range > zone.vel_max {
            continue;
        }
        match zone.round_robin_group.as_deref() {
            Some(group) => round_robin_groups.entry(group).or_default().push(idx),
            None => selected.push(idx),
        }
    }

    for (group, mut indices) in round_robin_groups {
        indices.sort_by_key(|&idx| (zones[idx].round_robin_index, idx));
        let counter = rr_counters.entry(group.to_string()).or_insert(0);
        let chosen = indices[*counter % indices.len()];
        *counter = counter.wrapping_add(1);
        selected.push(chosen);
    }

    selected.sort_unstable();
    selected
}

pub fn render_sampler_track(
    events: &[NoteEvent],
    zones: &[SampleZone],
    sample_rate: u32,
    sec_per_beat: f32,
    total_samples: usize,
) -> (Vec<f32>, Vec<f32>) {
    let mut out_left = vec![0.0_f32; total_samples];
    let mut out_right = vec![0.0_f32; total_samples];
    if zones.is_empty() || total_samples == 0 {
        return (out_left, out_right);
    }

    let loaded: Vec<Option<Arc<LoadedSample>>> = zones
        .iter()
        .map(|zone| match get_or_load_sample(&zone.wav_path) {
            Ok(sample) => Some(sample),
            Err(err) => {
                eprintln!(
                    "Warning: Failed to load sampler zone '{}': {}",
                    zone.wav_path, err
                );
                None
            }
        })
        .collect();

    let zone_gains: Vec<f32> = zones
        .iter()
        .map(|zone| 10.0_f32.powf(zone.gain_db.clamp(-60.0, 36.0) / 20.0))
        .collect();
    let zone_pans: Vec<(f32, f32)> = zones
        .iter()
        .map(|zone| {
            let pan = zone.pan.clamp(-1.0, 1.0);
            if pan == 0.0 {
                (1.0, 1.0)
            } else {
                let theta = (pan + 1.0) * (PI / 4.0);
                (theta.cos() * SQRT_2, theta.sin() * SQRT_2)
            }
        })
        .collect();
    let fade_target = (0.01 * sample_rate as f32).round().max(1.0) as usize;
    let mut rr_counters: BTreeMap<String, usize> = BTreeMap::new();

    for ev in events {
        let start_sample = (ev.start_beats * sec_per_beat * sample_rate as f32) as usize;
        let dur_samples = (ev.duration_beats * sec_per_beat * sample_rate as f32).round() as usize;
        if dur_samples == 0 || start_sample >= total_samples {
            continue;
        }

        let fade_samples = fade_target.min((dur_samples / 4).max(1));
        let glide_samples = (ev.glide_beats.unwrap_or(ev.duration_beats).max(0.0001)
            * sec_per_beat
            * sample_rate as f32)
            .max(1.0);
        let notes = ev.notes();
        let vel_per_voice = ev.velocity / (notes.len().max(1) as f32).sqrt();
        let max_offset = dur_samples.min(total_samples - start_sample);

        for &midi in &notes {
            let selected =
                select_sampler_zones(zones, &loaded, midi, ev.velocity, &mut rr_counters);
            for &zone_idx in &selected {
                let zone = &zones[zone_idx];
                let Some(sample) = loaded[zone_idx].as_ref() else {
                    continue;
                };
                let sr_ratio = sample.sample_rate as f64 / sample_rate.max(1) as f64;
                let tune_semitones = zone.tune_cents.clamp(-2400.0, 2400.0) / 100.0;
                let zone_amp = vel_per_voice * zone_gains[zone_idx];
                let (pan_l, pan_r) = zone_pans[zone_idx];
                let mut src_pos = 0.0_f64;

                for offset in 0..max_offset {
                    let idx0 = src_pos.floor() as usize;
                    if idx0 >= sample.left.len() {
                        break;
                    }
                    let frac = (src_pos - idx0 as f64) as f32;
                    let len = sample.left.len();
                    let im1 = idx0.saturating_sub(1);
                    let ip1 = (idx0 + 1).min(len - 1);
                    let ip2 = (idx0 + 2).min(len - 1);

                    let l_val = cubic_interpolate(
                        sample.left[im1],
                        sample.left[idx0],
                        sample.left[ip1],
                        sample.left[ip2],
                        frac,
                    );
                    let r_val = cubic_interpolate(
                        sample.right[im1],
                        sample.right[idx0],
                        sample.right[ip1],
                        sample.right[ip2],
                        frac,
                    );
                    let env = if offset >= dur_samples.saturating_sub(fade_samples) {
                        (dur_samples - offset) as f32 / fade_samples as f32
                    } else {
                        1.0
                    };

                    let dst = start_sample + offset;
                    out_left[dst] += l_val * env * zone_amp * pan_l;
                    out_right[dst] += r_val * env * zone_amp * pan_r;

                    let cur_midi = if let Some(target_midi) = ev.slide_to_midi {
                        let g_frac = (offset as f32 / glide_samples).clamp(0.0, 1.0);
                        midi as f32 + (target_midi as f32 - midi as f32) * g_frac
                    } else {
                        midi as f32
                    };
                    let semitone_delta = cur_midi - zone.root_midi as f32 + tune_semitones;
                    let pitch_ratio = 2.0_f64.powf((semitone_delta / 12.0) as f64);
                    src_pos += sr_ratio * pitch_ratio;
                }
            }
        }
    }

    (out_left, out_right)
}
