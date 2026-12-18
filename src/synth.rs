use crate::model::{Adsr, FmConfig, Waveform};
use std::f32::consts::PI;

const EXP_ENV_K: f32 = 5.0;
const TRIANGLE_LEAK: f32 = 1e-7;

pub struct DeterministicNoise {
    state: u32,
}

impl DeterministicNoise {
    pub fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x5a17b349 } else { seed },
        }
    }

    pub fn next_sample(&mut self) -> f32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        ((x as f32) / (u32::MAX as f32)) * 2.0 - 1.0
    }
}

fn poly_blep(t: f32, dt: f32) -> f32 {
    let t = t.rem_euclid(1.0);
    let dt = dt.abs().clamp(1e-6, 0.49);
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

fn bandlimited_square(phase_cycles: f32, dt: f32) -> f32 {
    let t = phase_cycles.rem_euclid(1.0);
    let naive = if t < 0.5 { 1.0 } else { -1.0 };
    naive + poly_blep(t, dt) - poly_blep((t + 0.5).rem_euclid(1.0), dt)
}

pub fn naive_triangle(phase_cycles: f32) -> f32 {
    let t = phase_cycles.rem_euclid(1.0);
    4.0 * (t - 0.5).abs() - 1.0
}

pub fn generate_sample(waveform: Waveform, phase: f32, noise: &mut DeterministicNoise) -> f32 {
    let normalized = phase.rem_euclid(2.0 * PI);
    match waveform {
        Waveform::Sine => normalized.sin(),
        Waveform::Square => {
            if normalized < PI {
                1.0
            } else {
                -1.0
            }
        }
        Waveform::Sawtooth => 1.0 - (normalized / PI),
        Waveform::Triangle => {
            let normalized_0_to_1 = normalized / (2.0 * PI);
            4.0 * (normalized_0_to_1 - 0.5).abs() - 1.0
        }
        Waveform::Noise => noise.next_sample(),
    }
}

pub fn generate_modulated_sample(
    waveform: Waveform,
    carrier_phase: f32,
    mod_phase: f32,
    fm: Option<&FmConfig>,
    noise: &mut DeterministicNoise,
) -> f32 {
    let effective_phase = match fm {
        Some(cfg) => carrier_phase + cfg.mod_index * mod_phase.sin(),
        None => carrier_phase,
    };
    generate_sample(waveform, effective_phase, noise)
}

/// Band-limited (PolyBLEP) oscillator working in normalized phase cycles `[0, 1)`.
/// `tri_state` carries the leaky integration state for band-limited triangle waves.
pub fn generate_bandlimited_sample(
    waveform: Waveform,
    phase_cycles: f32,
    dt_cycles: f32,
    tri_state: &mut f32,
    noise: &mut DeterministicNoise,
) -> f32 {
    let t = phase_cycles.rem_euclid(1.0);
    let dt = dt_cycles.abs().clamp(1e-6, 0.49);
    match waveform {
        Waveform::Sine => (2.0 * PI * t).sin(),
        Waveform::Square => bandlimited_square(t, dt),
        Waveform::Sawtooth => 1.0 - 2.0 * t + poly_blep(t, dt),
        Waveform::Triangle => {
            let sq = bandlimited_square(t, dt);
            *tri_state = (*tri_state - 4.0 * dt_cycles * sq) * (1.0 - TRIANGLE_LEAK);
            tri_state.clamp(-1.25, 1.25)
        }
        Waveform::Noise => noise.next_sample(),
    }
}

fn exp_decay_curve(frac: f32) -> f32 {
    let frac = frac.clamp(0.0, 1.0);
    let e0 = (-EXP_ENV_K).exp();
    ((-EXP_ENV_K * frac).exp() - e0) / (1.0 - e0)
}

pub fn calculate_envelope(time_sec: f32, duration_sec: f32, adsr: &Adsr) -> f32 {
    let total_duration = duration_sec + adsr.release_sec;
    if time_sec < 0.0 || time_sec > total_duration {
        return 0.0;
    }

    if time_sec <= adsr.attack_sec {
        if adsr.attack_sec <= 0.0001 {
            1.0
        } else {
            1.0 - exp_decay_curve(time_sec / adsr.attack_sec)
        }
    } else if time_sec <= adsr.attack_sec + adsr.decay_sec {
        let decay_t = time_sec - adsr.attack_sec;
        if adsr.decay_sec <= 0.0001 {
            adsr.sustain_level
        } else {
            adsr.sustain_level
                + (1.0 - adsr.sustain_level) * exp_decay_curve(decay_t / adsr.decay_sec)
        }
    } else if time_sec <= duration_sec {
        adsr.sustain_level
    } else {
        let release_t = time_sec - duration_sec;
        if adsr.release_sec <= 0.0001 {
            0.0
        } else {
            adsr.sustain_level * exp_decay_curve(release_t / adsr.release_sec)
        }
    }
}
