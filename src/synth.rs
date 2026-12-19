use crate::model::{Adsr, DrumKitPreset, DrumVoice, FmConfig, MetalNetworkConfig, Waveform};
use std::collections::BTreeMap;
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

pub fn bandlimited_pulse(phase_cycles: f32, dt: f32, duty: f32) -> f32 {
    let t = phase_cycles.rem_euclid(1.0);
    let d = duty.clamp(0.05, 0.95);
    let naive = if t < d { 1.0 } else { -1.0 };
    let dc_offset = 2.0 * d - 1.0;
    naive + poly_blep(t, dt) - poly_blep((t - d).rem_euclid(1.0), dt) - dc_offset
}

fn bandlimited_square(phase_cycles: f32, dt: f32) -> f32 {
    bandlimited_pulse(phase_cycles, dt, 0.5)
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

/// Short deterministic attack transient combining a pitched impulse and noise burst.
pub fn transient_click_sample(time_sec: f32, noise: &mut DeterministicNoise) -> f32 {
    if time_sec < 0.0 || time_sec > 0.008 {
        return 0.0;
    }
    let env = (-time_sec / 0.0011).exp();
    let tone = (2.0 * PI * 2200.0 * time_sec).sin();
    env * (0.65 * tone + 0.35 * noise.next_sample())
}

pub fn drum_kit_default_voices(preset: DrumKitPreset) -> BTreeMap<u8, DrumVoice> {
    let mut map = BTreeMap::new();
    match preset {
        DrumKitPreset::PunchyModern => {
            // 36: Kick
            map.insert(
                36,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 52.0,
                    pitch_drop_semitones: 28.0,
                    pitch_decay_sec: 0.035,
                    body_decay_sec: 0.28,
                    noise_mix: 0.06,
                    noise_cutoff_hz: 1800.0,
                    noise_q: 0.8,
                    noise_decay_sec: 0.025,
                    click_amount: 0.45,
                    drive: 1.45,
                    gain_db: 1.0,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            // 37: Rim / Side Stick
            map.insert(
                37,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 420.0,
                    pitch_drop_semitones: 7.0,
                    pitch_decay_sec: 0.012,
                    body_decay_sec: 0.045,
                    noise_mix: 0.25,
                    noise_cutoff_hz: 3200.0,
                    noise_q: 2.2,
                    noise_decay_sec: 0.03,
                    click_amount: 0.55,
                    drive: 1.2,
                    gain_db: -2.0,
                    pan: -0.1,
                    choke_group: None,
                    metal: None,
                },
            );
            // 38: Snare
            map.insert(
                38,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 188.0,
                    pitch_drop_semitones: 12.0,
                    pitch_decay_sec: 0.03,
                    body_decay_sec: 0.14,
                    noise_mix: 0.8,
                    noise_cutoff_hz: 2900.0,
                    noise_q: 0.9,
                    noise_decay_sec: 0.17,
                    click_amount: 0.35,
                    drive: 1.35,
                    gain_db: 0.0,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            // 39: Clap
            map.insert(
                39,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 220.0,
                    pitch_drop_semitones: 4.0,
                    pitch_decay_sec: 0.015,
                    body_decay_sec: 0.04,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 1750.0,
                    noise_q: 1.4,
                    noise_decay_sec: 0.18,
                    click_amount: 0.5,
                    drive: 1.4,
                    gain_db: -1.0,
                    pan: -0.08,
                    choke_group: None,
                    metal: None,
                },
            );
            // 42: Closed Hi-Hat (choke group 1)
            map.insert(
                42,
                DrumVoice {
                    body_waveform: Waveform::Square,
                    body_freq_hz: 320.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.025,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 7500.0,
                    noise_q: 1.2,
                    noise_decay_sec: 0.045,
                    click_amount: 0.25,
                    drive: 1.1,
                    gain_db: -3.5,
                    pan: 0.18,
                    choke_group: Some(1),
                    metal: None,
                },
            );
            // 46: Open Hi-Hat (choke group 1)
            map.insert(
                46,
                DrumVoice {
                    body_waveform: Waveform::Square,
                    body_freq_hz: 320.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.04,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 6800.0,
                    noise_q: 1.1,
                    noise_decay_sec: 0.34,
                    click_amount: 0.25,
                    drive: 1.1,
                    gain_db: -3.0,
                    pan: 0.22,
                    choke_group: Some(1),
                    metal: None,
                },
            );
            // 41/45/48: Low/Mid/High Toms
            for (midi, freq, pan) in [(41, 88.0, -0.25), (45, 118.0, 0.0), (48, 152.0, 0.25)] {
                map.insert(
                    midi,
                    DrumVoice {
                        body_waveform: Waveform::Sine,
                        body_freq_hz: freq,
                        pitch_drop_semitones: 11.0,
                        pitch_decay_sec: 0.06,
                        body_decay_sec: 0.24,
                        noise_mix: 0.12,
                        noise_cutoff_hz: 1600.0,
                        noise_q: 1.0,
                        noise_decay_sec: 0.06,
                        click_amount: 0.25,
                        drive: 1.2,
                        gain_db: -1.0,
                        pan,
                        choke_group: None,
                        metal: None,
                    },
                );
            }
        }
        DrumKitPreset::Analog808 => {
            map.insert(
                36,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 44.0,
                    pitch_drop_semitones: 22.0,
                    pitch_decay_sec: 0.055,
                    body_decay_sec: 0.52,
                    noise_mix: 0.03,
                    noise_cutoff_hz: 1200.0,
                    noise_q: 0.7,
                    noise_decay_sec: 0.02,
                    click_amount: 0.25,
                    drive: 1.25,
                    gain_db: 1.0,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                38,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 180.0,
                    pitch_drop_semitones: 8.0,
                    pitch_decay_sec: 0.025,
                    body_decay_sec: 0.12,
                    noise_mix: 0.7,
                    noise_cutoff_hz: 2400.0,
                    noise_q: 0.85,
                    noise_decay_sec: 0.15,
                    click_amount: 0.25,
                    drive: 1.2,
                    gain_db: -0.5,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                39,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 210.0,
                    pitch_drop_semitones: 3.0,
                    pitch_decay_sec: 0.012,
                    body_decay_sec: 0.035,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 1450.0,
                    noise_q: 1.3,
                    noise_decay_sec: 0.21,
                    click_amount: 0.45,
                    drive: 1.3,
                    gain_db: -1.5,
                    pan: -0.06,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                42,
                DrumVoice {
                    body_waveform: Waveform::Square,
                    body_freq_hz: 410.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.02,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 8200.0,
                    noise_q: 1.5,
                    noise_decay_sec: 0.04,
                    click_amount: 0.2,
                    drive: 1.05,
                    gain_db: -4.0,
                    pan: 0.16,
                    choke_group: Some(1),
                    metal: None,
                },
            );
            map.insert(
                46,
                DrumVoice {
                    body_waveform: Waveform::Square,
                    body_freq_hz: 410.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.04,
                    noise_mix: 1.0,
                    noise_cutoff_hz: 7600.0,
                    noise_q: 1.3,
                    noise_decay_sec: 0.38,
                    click_amount: 0.2,
                    drive: 1.05,
                    gain_db: -3.5,
                    pan: 0.2,
                    choke_group: Some(1),
                    metal: None,
                },
            );
        }
        DrumKitPreset::LofiDusty => {
            map.insert(
                36,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 58.0,
                    pitch_drop_semitones: 18.0,
                    pitch_decay_sec: 0.032,
                    body_decay_sec: 0.22,
                    noise_mix: 0.1,
                    noise_cutoff_hz: 950.0,
                    noise_q: 0.8,
                    noise_decay_sec: 0.04,
                    click_amount: 0.18,
                    drive: 1.75,
                    gain_db: 0.5,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                38,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 165.0,
                    pitch_drop_semitones: 9.0,
                    pitch_decay_sec: 0.028,
                    body_decay_sec: 0.13,
                    noise_mix: 0.65,
                    noise_cutoff_hz: 1650.0,
                    noise_q: 0.9,
                    noise_decay_sec: 0.18,
                    click_amount: 0.18,
                    drive: 1.55,
                    gain_db: -0.5,
                    pan: 0.0,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                39,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 195.0,
                    pitch_drop_semitones: 3.0,
                    pitch_decay_sec: 0.015,
                    body_decay_sec: 0.04,
                    noise_mix: 0.95,
                    noise_cutoff_hz: 1350.0,
                    noise_q: 1.2,
                    noise_decay_sec: 0.16,
                    click_amount: 0.25,
                    drive: 1.5,
                    gain_db: -1.5,
                    pan: -0.1,
                    choke_group: None,
                    metal: None,
                },
            );
            map.insert(
                42,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 280.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.025,
                    noise_mix: 0.95,
                    noise_cutoff_hz: 4400.0,
                    noise_q: 1.1,
                    noise_decay_sec: 0.055,
                    click_amount: 0.12,
                    drive: 1.3,
                    gain_db: -4.5,
                    pan: 0.15,
                    choke_group: Some(1),
                    metal: None,
                },
            );
            map.insert(
                46,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 280.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.035,
                    noise_mix: 0.95,
                    noise_cutoff_hz: 4100.0,
                    noise_q: 1.1,
                    noise_decay_sec: 0.28,
                    click_amount: 0.12,
                    drive: 1.3,
                    gain_db: -4.0,
                    pan: 0.2,
                    choke_group: Some(1),
                    metal: None,
                },
            );
        }
        DrumKitPreset::FmMetal => {
            map = drum_kit_default_voices(DrumKitPreset::PunchyModern);
            if let Some(clap) = map.get_mut(&39) {
                clap.noise_mix = 0.72;
                clap.metal = Some(MetalNetworkConfig {
                    mix: 0.55,
                    base_freq_hz: 620.0,
                    decay_sec: 0.16,
                    mod_index: 1.8,
                    inharmonicity: 1.15,
                    burst_count: 4,
                });
            }
            if let Some(chh) = map.get_mut(&42) {
                chh.noise_mix = 0.35;
                chh.metal = Some(MetalNetworkConfig {
                    mix: 0.85,
                    base_freq_hz: 360.0,
                    decay_sec: 0.048,
                    mod_index: 2.6,
                    inharmonicity: 1.0,
                    burst_count: 1,
                });
            }
            if let Some(ohh) = map.get_mut(&46) {
                ohh.noise_mix = 0.35;
                ohh.metal = Some(MetalNetworkConfig {
                    mix: 0.88,
                    base_freq_hz: 345.0,
                    decay_sec: 0.28,
                    mod_index: 2.7,
                    inharmonicity: 1.05,
                    burst_count: 1,
                });
            }
            map.insert(
                49,
                DrumVoice {
                    body_waveform: Waveform::Triangle,
                    body_freq_hz: 240.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.04,
                    noise_mix: 0.45,
                    noise_cutoff_hz: 5200.0,
                    noise_q: 0.75,
                    noise_decay_sec: 0.75,
                    click_amount: 0.22,
                    drive: 1.15,
                    gain_db: -3.5,
                    pan: -0.25,
                    choke_group: None,
                    metal: Some(MetalNetworkConfig {
                        mix: 0.92,
                        base_freq_hz: 310.0,
                        decay_sec: 0.85,
                        mod_index: 3.2,
                        inharmonicity: 1.25,
                        burst_count: 1,
                    }),
                },
            );
            map.insert(
                51,
                DrumVoice {
                    body_waveform: Waveform::Sine,
                    body_freq_hz: 410.0,
                    pitch_drop_semitones: 0.0,
                    pitch_decay_sec: 0.01,
                    body_decay_sec: 0.09,
                    noise_mix: 0.25,
                    noise_cutoff_hz: 5800.0,
                    noise_q: 1.0,
                    noise_decay_sec: 0.45,
                    click_amount: 0.35,
                    drive: 1.1,
                    gain_db: -4.0,
                    pan: 0.28,
                    choke_group: None,
                    metal: Some(MetalNetworkConfig {
                        mix: 0.82,
                        base_freq_hz: 440.0,
                        decay_sec: 0.55,
                        mod_index: 2.1,
                        inharmonicity: 0.85,
                        burst_count: 1,
                    }),
                },
            );
        }
    }
    map
}
