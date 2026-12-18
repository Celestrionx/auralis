use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioTelemetry {
    pub channels: u16,
    pub sample_count: usize,
    pub duration_seconds: f32,
    pub peak_amplitude: f32,
    pub peak_dbfs: f32,
    pub rms_amplitude: f32,
    pub rms_dbfs: f32,
    #[serde(default)]
    pub crest_factor_db: f32,
    #[serde(default)]
    pub true_peak_dbtp: f32,
    #[serde(default)]
    pub integrated_lufs: f32,
    #[serde(default)]
    pub short_term_max_lufs: f32,
    #[serde(default)]
    pub momentary_max_lufs: f32,
    #[serde(default)]
    pub lra_lu: f32,
    pub is_clipping: bool,
    #[serde(default)]
    pub stereo_correlation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_to_mid_ratio: Option<f32>,
    pub spectral_bands: SpectralEnergy,
    #[serde(default)]
    pub loop_telemetry: Option<LoopTelemetry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SectionTelemetry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SectionTelemetry {
    pub index: usize,
    pub start_seconds: f32,
    pub end_seconds: f32,
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    pub crest_factor_db: f32,
    pub is_clipping: bool,
    pub spectral_bands: SpectralEnergy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LoopTelemetry {
    pub start_sample: u32,
    pub end_sample: u32,
    pub start_seconds: f32,
    pub end_seconds: f32,
    pub loop_duration_seconds: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpectralEnergy {
    pub sub_bass_ratio: f32,
    pub mid_ratio: f32,
    pub high_ratio: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StemTelemetry {
    pub track_id: String,
    pub path: String,
    pub integrated_lufs: f32,
    pub peak_dbfs: f32,
    pub true_peak_dbtp: f32,
    pub is_clipping: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

/// Evaluates an exported per-track stem buffer using full BS.1770-4 / 4x true-peak telemetry.
pub fn summarize_stem_telemetry(
    track_id: &str,
    path: &str,
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
    loop_samples: Option<(u32, u32)>,
) -> StemTelemetry {
    let t = analyze_audio(samples, sample_rate, channels, loop_samples);
    StemTelemetry {
        track_id: track_id.to_string(),
        path: path.to_string(),
        integrated_lufs: t.integrated_lufs,
        peak_dbfs: t.peak_dbfs,
        true_peak_dbtp: t.true_peak_dbtp,
        is_clipping: t.is_clipping,
        diagnostics: t.diagnostics,
    }
}

fn amplitude_to_dbfs(amp: f32) -> f32 {
    if amp > 1e-5 {
        20.0 * amp.log10()
    } else {
        -96.0
    }
}

fn compute_level_metrics(samples: &[f32]) -> (f32, f32, f32, f32, f32) {
    if samples.is_empty() {
        return (0.0, -96.0, 0.0, -96.0, 0.0);
    }

    let mut peak = 0.0_f32;
    let mut sum_sq = 0.0_f32;
    for &s in samples {
        let abs = s.abs();
        if abs > peak {
            peak = abs;
        }
        sum_sq += s * s;
    }

    let rms = (sum_sq / samples.len() as f32).sqrt();
    let peak_dbfs = amplitude_to_dbfs(peak);
    let rms_dbfs = amplitude_to_dbfs(rms);
    let crest_factor_db = (peak_dbfs - rms_dbfs).max(0.0);
    (peak, peak_dbfs, rms, rms_dbfs, crest_factor_db)
}

fn compute_stereo_metrics(samples: &[f32], ch: usize) -> (Option<f32>, Option<f32>) {
    if ch != 2 || samples.len() < 4 {
        return (None, None);
    }

    let mut sum_lr = 0.0_f32;
    let mut sum_l2 = 0.0_f32;
    let mut sum_r2 = 0.0_f32;
    let mut sum_mid2 = 0.0_f32;
    let mut sum_side2 = 0.0_f32;

    let (pairs, _) = samples.as_chunks::<2>();
    for chunk in pairs {
        let l = chunk[0];
        let r = chunk[1];
        sum_lr += l * r;
        sum_l2 += l * l;
        sum_r2 += r * r;
        let mid = (l + r) * 0.5;
        let side = (l - r) * 0.5;
        sum_mid2 += mid * mid;
        sum_side2 += side * side;
    }

    let denom = (sum_l2 * sum_r2).sqrt();
    let correlation = if denom > 1e-6 {
        (sum_lr / denom).clamp(-1.0, 1.0)
    } else {
        1.0
    };

    let side_to_mid = if sum_mid2 > 1e-10 {
        (sum_side2 / sum_mid2).sqrt()
    } else {
        0.0
    };

    (Some(correlation), Some(side_to_mid))
}

fn analyze_sections(
    samples: &[f32],
    mono_samples: &[f32],
    sample_rate: u32,
    ch: usize,
    frames: usize,
) -> Vec<SectionTelemetry> {
    let sr = sample_rate.max(1) as f32;
    let duration = frames as f32 / sr;
    let count = if duration >= 8.0 {
        8
    } else if duration >= 1.0 {
        4
    } else {
        0
    };
    if count == 0 {
        return Vec::new();
    }

    (0..count)
        .map(|idx| {
            let f0 = (idx * frames) / count;
            let f1 = ((idx + 1) * frames) / count;
            let seg = &samples[(f0 * ch)..(f1 * ch).min(samples.len())];
            let mono_seg = &mono_samples[f0..f1.min(mono_samples.len())];
            let (peak, peak_dbfs, _rms, rms_dbfs, crest_factor_db) = compute_level_metrics(seg);
            SectionTelemetry {
                index: idx,
                start_seconds: f0 as f32 / sr,
                end_seconds: f1 as f32 / sr,
                peak_dbfs,
                rms_dbfs,
                crest_factor_db,
                is_clipping: peak >= 0.999,
                spectral_bands: calculate_spectral_bands(mono_seg, sample_rate),
            }
        })
        .collect()
}

fn build_diagnostics(
    is_clipping: bool,
    true_peak_dbtp: f32,
    rms_dbfs: f32,
    crest_factor_db: f32,
    stereo_correlation: Option<f32>,
    spectral_bands: &SpectralEnergy,
    sections: &[SectionTelemetry],
) -> Vec<String> {
    let mut flags = Vec::new();
    if is_clipping {
        flags.push("CLIPPING_DETECTED".to_string());
    } else if true_peak_dbtp > 0.0 {
        flags.push("TRUE_PEAK_CLIPPING".to_string());
    }
    if rms_dbfs > -40.0 && spectral_bands.sub_bass_ratio > 0.65 {
        flags.push("SUB_BASS_DOMINANT".to_string());
    }
    if rms_dbfs > -40.0 && spectral_bands.high_ratio < 0.01 {
        flags.push("DULL_HIGH_END".to_string());
    }
    if rms_dbfs > -18.0 && crest_factor_db < 4.0 {
        flags.push("LOW_DYNAMIC_RANGE".to_string());
    }
    if stereo_correlation.is_some_and(|c| c < 0.0) {
        flags.push("PHASE_CANCELLATION_RISK".to_string());
    }
    let active_rms: Vec<f32> = sections
        .iter()
        .map(|s| s.rms_dbfs)
        .filter(|&r| r > -50.0)
        .collect();
    if active_rms.len() >= 2 {
        let min_r = active_rms.iter().copied().fold(f32::INFINITY, f32::min);
        let max_r = active_rms.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        if max_r - min_r > 16.0 {
            flags.push("HIGH_SECTION_VARIANCE".to_string());
        }
    }
    flags
}

pub fn analyze_audio(
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
    loop_samples: Option<(u32, u32)>,
) -> AudioTelemetry {
    let ch = channels.max(1) as usize;
    if samples.is_empty() {
        return AudioTelemetry {
            channels,
            sample_count: 0,
            duration_seconds: 0.0,
            peak_amplitude: 0.0,
            peak_dbfs: -96.0,
            rms_amplitude: 0.0,
            rms_dbfs: -96.0,
            crest_factor_db: 0.0,
            true_peak_dbtp: -96.0,
            integrated_lufs: -96.0,
            short_term_max_lufs: -96.0,
            momentary_max_lufs: -96.0,
            lra_lu: 0.0,
            is_clipping: false,
            stereo_correlation: None,
            side_to_mid_ratio: None,
            spectral_bands: SpectralEnergy {
                sub_bass_ratio: 0.0,
                mid_ratio: 0.0,
                high_ratio: 0.0,
            },
            loop_telemetry: None,
            sections: Vec::new(),
            diagnostics: Vec::new(),
        };
    }

    let (peak, peak_dbfs, rms, rms_dbfs, crest_factor_db) = compute_level_metrics(samples);
    let (stereo_correlation, side_to_mid_ratio) = compute_stereo_metrics(samples, ch);

    let (left, right, mono_samples): (Vec<f32>, Vec<f32>, Vec<f32>) = if ch == 2 {
        let (pairs, _) = samples.as_chunks::<2>();
        let mut l = Vec::with_capacity(pairs.len());
        let mut r = Vec::with_capacity(pairs.len());
        let mut m = Vec::with_capacity(pairs.len());
        for c in pairs {
            l.push(c[0]);
            r.push(c[1]);
            m.push((c[0] + c[1]) * 0.5);
        }
        (l, r, m)
    } else {
        (samples.to_vec(), Vec::new(), samples.to_vec())
    };

    let true_peak_amp = if ch == 2 {
        let tp_l = channel_true_peaks_4x(&left);
        let tp_r = channel_true_peaks_4x(&right);
        tp_l.into_iter()
            .zip(tp_r)
            .fold(0.0_f32, |acc, (a, b)| acc.max(a.max(b)))
    } else {
        channel_true_peaks_4x(&left)
            .into_iter()
            .fold(0.0_f32, f32::max)
    };
    let true_peak_dbtp = amplitude_to_dbfs(true_peak_amp);
    let loudness = measure_loudness_bs1770(
        &left,
        if ch == 2 { Some(&right) } else { None },
        sample_rate,
    );

    let spectral_bands = calculate_spectral_bands(&mono_samples, sample_rate);
    let frames = samples.len() / ch;
    let sections = analyze_sections(samples, &mono_samples, sample_rate, ch, frames);
    let is_clipping = peak >= 0.999;
    let diagnostics = build_diagnostics(
        is_clipping,
        true_peak_dbtp,
        rms_dbfs,
        crest_factor_db,
        stereo_correlation,
        &spectral_bands,
        &sections,
    );

    let loop_telemetry = loop_samples.map(|(start, end)| LoopTelemetry {
        start_sample: start,
        end_sample: end,
        start_seconds: start as f32 / sample_rate as f32,
        end_seconds: end as f32 / sample_rate as f32,
        loop_duration_seconds: (end.saturating_sub(start)) as f32 / sample_rate as f32,
    });

    AudioTelemetry {
        channels,
        sample_count: frames,
        duration_seconds: frames as f32 / sample_rate as f32,
        peak_amplitude: peak,
        peak_dbfs,
        rms_amplitude: rms,
        rms_dbfs,
        crest_factor_db,
        true_peak_dbtp,
        integrated_lufs: loudness.integrated_lufs,
        short_term_max_lufs: loudness.short_term_max_lufs,
        momentary_max_lufs: loudness.momentary_max_lufs,
        lra_lu: loudness.lra_lu,
        is_clipping,
        stereo_correlation,
        side_to_mid_ratio,
        spectral_bands,
        loop_telemetry,
        sections,
        diagnostics,
    }
}

fn calculate_spectral_bands(samples: &[f32], sample_rate: u32) -> SpectralEnergy {
    if samples.len() < 128 {
        return SpectralEnergy {
            sub_bass_ratio: 0.33,
            mid_ratio: 0.33,
            high_ratio: 0.34,
        };
    }

    let fft_size = 2048.min(samples.len().next_power_of_two());
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(fft_size);
    let bin_hz = sample_rate as f32 / fft_size as f32;

    let max_windows = 32usize;
    let window_starts: Vec<usize> = if samples.len() <= fft_size {
        vec![0]
    } else {
        let span = samples.len() - fft_size;
        let count = max_windows.min((samples.len() / fft_size).max(1));
        if count <= 1 {
            vec![0]
        } else {
            (0..count).map(|i| (i * span) / (count - 1)).collect()
        }
    };

    let mut sub_bass_energy = 0.0_f32;
    let mut mid_energy = 0.0_f32;
    let mut high_energy = 0.0_f32;
    let mut buffer = vec![Complex { re: 0.0, im: 0.0 }; fft_size];

    for start in window_starts {
        for (i, slot) in buffer.iter_mut().enumerate() {
            // Hann window reduces spectral leakage across arbitrary cut points
            let hann =
                0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / fft_size as f32).cos());
            let s = samples.get(start + i).copied().unwrap_or(0.0);
            *slot = Complex {
                re: s * hann,
                im: 0.0,
            };
        }

        fft.process(&mut buffer);

        for (i, c) in buffer.iter().take(fft_size / 2).enumerate() {
            let freq = i as f32 * bin_hz;
            let magnitude = (c.re * c.re + c.im * c.im).sqrt();

            if freq <= 250.0 {
                sub_bass_energy += magnitude;
            } else if freq <= 4000.0 {
                mid_energy += magnitude;
            } else {
                high_energy += magnitude;
            }
        }
    }

    let total = sub_bass_energy + mid_energy + high_energy;
    if total <= 1e-6 {
        SpectralEnergy {
            sub_bass_ratio: 0.33,
            mid_ratio: 0.33,
            high_ratio: 0.34,
        }
    } else {
        SpectralEnergy {
            sub_bass_ratio: sub_bass_energy / total,
            mid_ratio: mid_energy / total,
            high_ratio: high_energy / total,
        }
    }
}

/// Computes per-frame 4x oversampled true-peak amplitude for a single channel
/// using a 12-tap windowed-sinc polyphase FIR interpolator.
pub(crate) fn channel_true_peaks_4x(samples: &[f32]) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    const HALF: isize = 5;
    let taps = polyphase_4x_taps();
    let n = samples.len();
    let mut out = Vec::with_capacity(n);

    for i in 0..n {
        let mut frame_peak = samples[i].abs();
        for phase_taps in &taps[1..] {
            let mut acc = 0.0_f32;
            let base = i as isize - HALF;
            for (k, &coeff) in phase_taps.iter().enumerate() {
                let idx = base + k as isize;
                if idx >= 0 && (idx as usize) < n {
                    acc += samples[idx as usize] * coeff;
                }
            }
            frame_peak = frame_peak.max(acc.abs());
        }
        out.push(frame_peak);
    }
    out
}

fn polyphase_4x_taps() -> [[f32; 12]; 4] {
    let mut table = [[0.0_f32; 12]; 4];
    table[0][5] = 1.0;

    let half_span = 6.0_f64;
    for (phase, row) in table.iter_mut().enumerate().skip(1) {
        let frac = phase as f64 * 0.25;
        let mut sum = 0.0_f64;
        let mut weights = [0.0_f64; 12];
        for (k, slot) in weights.iter_mut().enumerate() {
            let offset = (k as f64 - 5.0) - frac;
            let x = std::f64::consts::PI * offset;
            let sinc = if offset.abs() < 1e-9 {
                1.0
            } else {
                x.sin() / x
            };
            // Blackman-Harris-style cosine window across [-6, +6]
            let w_pos = (offset + half_span) / (2.0 * half_span);
            let win = if (0.0..=1.0).contains(&w_pos) {
                let p = 2.0 * std::f64::consts::PI * w_pos;
                0.42 - 0.5 * p.cos() + 0.08 * (2.0 * p).cos()
            } else {
                0.0
            };
            *slot = sinc * win;
            sum += *slot;
        }
        let inv = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
        for (dst, &w) in row.iter_mut().zip(weights.iter()) {
            *dst = (w * inv) as f32;
        }
    }
    table
}

#[derive(Debug, Clone, Copy)]
struct LoudnessSummary {
    integrated_lufs: f32,
    short_term_max_lufs: f32,
    momentary_max_lufs: f32,
    lra_lu: f32,
}

#[derive(Debug, Clone, Copy)]
struct Biquad64 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad64 {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

fn k_weight_stages(sample_rate: u32) -> (Biquad64, Biquad64) {
    let fs = sample_rate.max(8000) as f64;
    // ITU-R BS.1770-4 Stage 1 high-shelf pre-filter
    let f0_1 = 1681.974450955533_f64;
    let g_1 = 3.999843853973347_f64;
    let q_1 = 0.7071752369554196_f64;
    let k1 = (std::f64::consts::PI * f0_1 / fs).tan();
    let vh = 10.0_f64.powf(g_1 / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0_1 = 1.0 + k1 / q_1 + k1 * k1;
    let stage1 = Biquad64::new(
        (vh + vb * k1 / q_1 + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - vh) / a0_1,
        (vh - vb * k1 / q_1 + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - 1.0) / a0_1,
        (1.0 - k1 / q_1 + k1 * k1) / a0_1,
    );

    // ITU-R BS.1770-4 Stage 2 RLB high-pass filter
    let f0_2 = 38.13547087602444_f64;
    let q_2 = 0.5003270373238773_f64;
    let k2 = (std::f64::consts::PI * f0_2 / fs).tan();
    let a0_2 = 1.0 + k2 / q_2 + k2 * k2;
    let stage2 = Biquad64::new(
        1.0,
        -2.0,
        1.0,
        2.0 * (k2 * k2 - 1.0) / a0_2,
        (1.0 - k2 / q_2 + k2 * k2) / a0_2,
    );
    (stage1, stage2)
}

#[inline]
fn energy_to_lufs(mean_sq: f64) -> f32 {
    if mean_sq <= 1e-10 {
        -96.0
    } else {
        (-0.691 + 10.0 * mean_sq.log10()).max(-96.0) as f32
    }
}

fn block_lufs_energies(prefix_sq: &[f64], win_frames: usize, hop_frames: usize) -> Vec<(f64, f32)> {
    let n = prefix_sq.len().saturating_sub(1);
    if n < win_frames || win_frames == 0 {
        return Vec::new();
    }
    let mut blocks = Vec::with_capacity((n - win_frames) / hop_frames + 1);
    let mut start = 0usize;
    while start + win_frames <= n {
        let mean_sq = (prefix_sq[start + win_frames] - prefix_sq[start]) / win_frames as f64;
        blocks.push((mean_sq, energy_to_lufs(mean_sq)));
        start += hop_frames;
    }
    blocks
}

fn measure_loudness_bs1770(
    left: &[f32],
    right: Option<&[f32]>,
    sample_rate: u32,
) -> LoudnessSummary {
    let n = left.len();
    if n == 0 {
        return LoudnessSummary {
            integrated_lufs: -96.0,
            short_term_max_lufs: -96.0,
            momentary_max_lufs: -96.0,
            lra_lu: 0.0,
        };
    }

    let (mut l1, mut l2) = k_weight_stages(sample_rate);
    let (mut r1, mut r2) = k_weight_stages(sample_rate);
    let mut prefix_sq = Vec::with_capacity(n + 1);
    prefix_sq.push(0.0_f64);

    match right {
        Some(r_buf) => {
            for (&ls, &rs) in left.iter().zip(r_buf.iter()) {
                let lk = l2.process(l1.process(ls as f64));
                let rk = r2.process(r1.process(rs as f64));
                let acc = prefix_sq.last().copied().unwrap_or(0.0) + lk * lk + rk * rk;
                prefix_sq.push(acc);
            }
        }
        None => {
            for &ls in left {
                let lk = l2.process(l1.process(ls as f64));
                let acc = prefix_sq.last().copied().unwrap_or(0.0) + lk * lk;
                prefix_sq.push(acc);
            }
        }
    }

    let sr = sample_rate.max(8000) as f64;
    let hop = ((sr * 0.1).round() as usize).max(1);
    let mom_win = ((sr * 0.4).round() as usize).max(1);
    let st_win = ((sr * 3.0).round() as usize).max(1);

    let whole_mean_sq = prefix_sq[n] / n as f64;
    let whole_lufs = energy_to_lufs(whole_mean_sq);

    let mom_blocks = block_lufs_energies(&prefix_sq, mom_win, hop);
    let momentary_max_lufs = if mom_blocks.is_empty() {
        whole_lufs
    } else {
        mom_blocks.iter().map(|&(_, l)| l).fold(-96.0_f32, f32::max)
    };

    let integrated_lufs = if mom_blocks.is_empty() {
        if whole_lufs > -70.0 {
            whole_lufs
        } else {
            -96.0
        }
    } else {
        let abs_gated: Vec<(f64, f32)> = mom_blocks
            .iter()
            .copied()
            .filter(|&(_, l)| l > -70.0)
            .collect();
        if abs_gated.is_empty() {
            -96.0
        } else {
            let abs_mean = abs_gated.iter().map(|&(e, _)| e).sum::<f64>() / abs_gated.len() as f64;
            let rel_thresh = energy_to_lufs(abs_mean) - 10.0;
            let rel_gated: Vec<f64> = abs_gated
                .iter()
                .filter(|&&(_, l)| l > rel_thresh)
                .map(|&(e, _)| e)
                .collect();
            if rel_gated.is_empty() {
                energy_to_lufs(abs_mean)
            } else {
                energy_to_lufs(rel_gated.iter().sum::<f64>() / rel_gated.len() as f64)
            }
        }
    };

    let st_blocks = block_lufs_energies(&prefix_sq, st_win, hop);
    let (short_term_max_lufs, lra_lu) = if st_blocks.is_empty() {
        (
            if whole_lufs > -70.0 {
                whole_lufs
            } else {
                -96.0
            },
            0.0,
        )
    } else {
        let st_max = st_blocks.iter().map(|&(_, l)| l).fold(-96.0_f32, f32::max);
        let abs_st: Vec<(f64, f32)> = st_blocks
            .iter()
            .copied()
            .filter(|&(_, l)| l > -70.0)
            .collect();
        let lra = if abs_st.len() < 2 {
            0.0
        } else {
            let abs_mean = abs_st.iter().map(|&(e, _)| e).sum::<f64>() / abs_st.len() as f64;
            let rel_thresh = energy_to_lufs(abs_mean) - 20.0;
            let mut gated_lufs: Vec<f32> = abs_st
                .into_iter()
                .filter(|&(_, l)| l > rel_thresh)
                .map(|(_, l)| l)
                .collect();
            if gated_lufs.len() < 2 {
                0.0
            } else {
                gated_lufs.sort_by(|a, b| a.total_cmp(b));
                let idx10 = ((gated_lufs.len() - 1) as f32 * 0.10).round() as usize;
                let idx95 = ((gated_lufs.len() - 1) as f32 * 0.95).round() as usize;
                (gated_lufs[idx95] - gated_lufs[idx10]).max(0.0)
            }
        };
        (st_max, lra)
    };

    LoudnessSummary {
        integrated_lufs,
        short_term_max_lufs,
        momentary_max_lufs,
        lra_lu,
    }
}

pub(crate) fn measure_integrated_lufs_lr(left: &[f32], right: &[f32], sample_rate: u32) -> f32 {
    measure_loudness_bs1770(left, Some(right), sample_rate).integrated_lufs
}
