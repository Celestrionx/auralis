use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecipeCategory {
    DrumKit,
    SynthTimbre,
    MixChain,
    Mastering,
}

impl RecipeCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            RecipeCategory::DrumKit => "drum_kit",
            RecipeCategory::SynthTimbre => "synth_timbre",
            RecipeCategory::MixChain => "mix_chain",
            RecipeCategory::Mastering => "mastering",
        }
    }
}

pub fn parse_recipe_category(raw: &str) -> Result<RecipeCategory, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "drum_kit" | "drums" | "drum" => Ok(RecipeCategory::DrumKit),
        "synth_timbre" | "synth" => Ok(RecipeCategory::SynthTimbre),
        "mix_chain" | "mix" | "bus" => Ok(RecipeCategory::MixChain),
        "mastering" | "master" => Ok(RecipeCategory::Mastering),
        other => Err(format!(
            "Unknown recipe category '{other}'. Expected: drum_kit, synth_timbre, mix_chain, mastering."
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioRecipe {
    pub id: &'static str,
    pub name: &'static str,
    pub category: RecipeCategory,
    pub description: &'static str,
    pub snippet_json: Value,
}

pub fn list_recipes(category: Option<RecipeCategory>) -> Vec<AudioRecipe> {
    all_recipes()
        .into_iter()
        .filter(|r| category.is_none_or(|c| r.category == c))
        .collect()
}

pub fn get_recipe(id: &str) -> Option<AudioRecipe> {
    let norm = id.trim().to_ascii_lowercase();
    all_recipes().into_iter().find(|r| r.id == norm)
}

fn all_recipes() -> Vec<AudioRecipe> {
    vec![
        AudioRecipe {
            id: "drum_punchy_modern",
            name: "Punchy Modern Drum Kit",
            category: RecipeCategory::DrumKit,
            description: "Layered modern pop/EDM kit with 52Hz click kick, bright 2.9kHz snare, clap, toms, and choked hats (MIDI 36/38/39/42/46).",
            snippet_json: json!({
                "kit": "punchy_modern"
            }),
        },
        AudioRecipe {
            id: "drum_analog_808",
            name: "Analog 808 Drum Kit",
            category: RecipeCategory::DrumKit,
            description: "Long 44Hz sub-sine 808 kick, snappy 180Hz snare, 808 clap, and crisp choked metallic hats.",
            snippet_json: json!({
                "kit": "analog_808"
            }),
        },
        AudioRecipe {
            id: "drum_lofi_dusty",
            name: "Lo-Fi Dusty Drum Kit",
            category: RecipeCategory::DrumKit,
            description: "Saturated triangle-body kick and dark low-mid snare/hats for boom-bap, jazzhop, and tape aesthetics.",
            snippet_json: json!({
                "kit": "lofi_dusty"
            }),
        },
        AudioRecipe {
            id: "synth_warm_supersaw",
            name: "Warm Analog Supersaw Pad/Lead",
            category: RecipeCategory::SynthTimbre,
            description: "5-voice detuned PolyBLEP sawtooth with sub-oscillator weight, subtle noise air, and velocity-tracked resonant filter envelope.",
            snippet_json: json!({
                "waveform": "sawtooth",
                "adsr": { "attack_sec": 0.015, "decay_sec": 0.28, "sustain_level": 0.72, "release_sec": 0.35 },
                "unison": { "voices": 5, "detune_cents": 18.0, "stereo_spread": 0.85 },
                "lfo": { "rate_hz": 4.8, "depth_semitones": 0.08 },
                "filter_env": { "start_cutoff_hz": 5200.0, "end_cutoff_hz": 900.0, "decay_sec": 0.45, "q": 1.3 },
                "timbre": { "sub_osc_mix": 0.22, "noise_mix": 0.03 }
            }),
        },
        AudioRecipe {
            id: "synth_pwm_retro_bass",
            name: "PWM Retro Sub Bass",
            category: RecipeCategory::SynthTimbre,
            description: "Narrow 28% pulse-width square with -1 octave sub weight and 3ms transient click for synthwave and house basslines.",
            snippet_json: json!({
                "waveform": "square",
                "adsr": { "attack_sec": 0.004, "decay_sec": 0.16, "sustain_level": 0.65, "release_sec": 0.09 },
                "filter_env": { "start_cutoff_hz": 2600.0, "end_cutoff_hz": 360.0, "decay_sec": 0.22, "q": 1.5 },
                "timbre": { "sub_osc_mix": 0.45, "transient_click": 0.28, "pwm_duty": 0.28 }
            }),
        },
        AudioRecipe {
            id: "synth_fm_glass_bell",
            name: "FM Glass Bell / Pluck",
            category: RecipeCategory::SynthTimbre,
            description: "2-op FM chime (3.5x mod ratio) with fast click transient and stereo unison sheen.",
            snippet_json: json!({
                "waveform": "sine",
                "adsr": { "attack_sec": 0.002, "decay_sec": 0.65, "sustain_level": 0.18, "release_sec": 0.55 },
                "unison": { "voices": 3, "detune_cents": 8.0, "stereo_spread": 0.65 },
                "fm": { "mod_ratio": 3.5, "mod_index": 2.1 },
                "timbre": { "transient_click": 0.35 }
            }),
        },
        AudioRecipe {
            id: "synth_lead_layered_body",
            name: "Layered Lead — Centered Body (Layer 1/3)",
            category: RecipeCategory::SynthTimbre,
            description: "Focused triangle + subtle 1:1 FM body layer with tight 65ms release so consecutive pop/EDM lead notes stay clean without tail smear.",
            snippet_json: json!({
                "waveform": "triangle",
                "adsr": { "attack_sec": 0.006, "decay_sec": 0.18, "sustain_level": 0.78, "release_sec": 0.065 },
                "fm": { "mod_ratio": 1.0, "mod_index": 0.45 },
                "lfo": { "rate_hz": 5.2, "depth_semitones": 0.06 },
                "filter_env": { "start_cutoff_hz": 3600.0, "end_cutoff_hz": 1400.0, "decay_sec": 0.22, "q": 0.9 }
            }),
        },
        AudioRecipe {
            id: "synth_lead_layered_saw_wide",
            name: "Layered Lead — Wide Detuned Saw (Layer 2/3)",
            category: RecipeCategory::SynthTimbre,
            description: "5-voice detuned PolyBLEP sawtooth width layer; pair with HighPass ~620 Hz at -6 dB under lead_body for lush width without harsh fizz.",
            snippet_json: json!({
                "waveform": "sawtooth",
                "adsr": { "attack_sec": 0.010, "decay_sec": 0.20, "sustain_level": 0.68, "release_sec": 0.065 },
                "unison": { "voices": 5, "detune_cents": 20.0, "stereo_spread": 0.90 },
                "filter_env": { "start_cutoff_hz": 4400.0, "end_cutoff_hz": 1600.0, "decay_sec": 0.24, "q": 0.8 },
                "timbre": { "noise_mix": 0.02 }
            }),
        },
        AudioRecipe {
            id: "synth_lead_layered_pluck_top",
            name: "Layered Lead — FM Attack Pluck (Layer 3/3)",
            category: RecipeCategory::SynthTimbre,
            description: "Short 2:1 FM onset pluck layer; pair with HighPass ~700 Hz and blend low to define lead note transients through dense chords.",
            snippet_json: json!({
                "waveform": "sine",
                "adsr": { "attack_sec": 0.002, "decay_sec": 0.14, "sustain_level": 0.15, "release_sec": 0.045 },
                "fm": { "mod_ratio": 2.0, "mod_index": 1.85 },
                "timbre": { "transient_click": 0.25 }
            }),
        },
        AudioRecipe {
            id: "bus_parallel_drum_smash",
            name: "Parallel Drum Smash Bus",
            category: RecipeCategory::MixChain,
            description: "Heavy bus compression + harmonic saturation return for drum punch without crushing dry transients.",
            snippet_json: json!({
                "id": "drum_smash",
                "gain_db": -6.0,
                "fx": [
                    { "type": "highpass", "cutoff_hz": 55.0, "q": 0.707 },
                    { "type": "compressor", "threshold_db": -26.0, "ratio": 8.0, "attack_sec": 0.003, "release_sec": 0.09, "makeup_db": 4.0 },
                    { "type": "saturate", "drive": 1.65 }
                ]
            }),
        },
        AudioRecipe {
            id: "bus_vocal_hall",
            name: "Clean Plate / Hall Send Bus",
            category: RecipeCategory::MixChain,
            description: "High-passed reverb send bus with 4kHz air shelf and mud dip to keep lead instruments clear.",
            snippet_json: json!({
                "id": "hall_reverb",
                "gain_db": -3.0,
                "fx": [
                    { "type": "highpass", "cutoff_hz": 180.0, "q": 0.707 },
                    { "type": "reverb", "room_size": 0.78, "damping": 0.42, "mix": 1.0 },
                    { "type": "eq", "bands": [
                        { "type": "peak", "freq_hz": 420.0, "gain_db": -2.5, "q": 1.2 },
                        { "type": "high_shelf", "freq_hz": 4500.0, "gain_db": 1.5, "q": 0.707 }
                    ]}
                ]
            }),
        },
        AudioRecipe {
            id: "track_tight_bass_carve",
            name: "Tight Bass Carve + Kick Sidechain",
            category: RecipeCategory::MixChain,
            description: "Track FX chain carving sub mud, gluing peaks, and ducking against `kick`.",
            snippet_json: json!([
                { "type": "highpass", "cutoff_hz": 32.0, "q": 0.707 },
                { "type": "eq", "bands": [
                    { "type": "peak", "freq_hz": 240.0, "gain_db": -2.5, "q": 1.4 },
                    { "type": "peak", "freq_hz": 850.0, "gain_db": 2.0, "q": 1.1 }
                ]},
                { "type": "sidechain", "source_track": "kick", "amount": 0.65, "threshold_db": -22.0, "attack_sec": 0.004, "release_sec": 0.14 }
            ]),
        },
        AudioRecipe {
            id: "master_streaming_14",
            name: "Streaming Master (-14 LUFS / -1.0 dBTP)",
            category: RecipeCategory::Mastering,
            description: "Balanced streaming master chain with gentle glue compression, tonal polish EQ, -1.0 dBTP lookahead limiter, and -14.0 LUFS target.",
            snippet_json: json!({
                "master_target_lufs": -14.0,
                "master_fx": [
                    { "type": "eq", "bands": [
                        { "type": "low_shelf", "freq_hz": 75.0, "gain_db": 0.8, "q": 0.707 },
                        { "type": "high_shelf", "freq_hz": 9000.0, "gain_db": 1.0, "q": 0.707 }
                    ]},
                    { "type": "compressor", "threshold_db": -16.0, "ratio": 2.2, "attack_sec": 0.025, "release_sec": 0.18, "makeup_db": 1.0 },
                    { "type": "limiter", "ceiling_dbtp": -1.0, "release_sec": 0.1, "lookahead_ms": 5.0, "gain_db": 0.0 }
                ]
            }),
        },
        AudioRecipe {
            id: "master_club_9",
            name: "Loud Club / EDM Master (-9 LUFS / -1.0 dBTP)",
            category: RecipeCategory::Mastering,
            description: "Punchy club master pairing soft saturation, glue compression, and fast lookahead limiting targeting -9.0 LUFS.",
            snippet_json: json!({
                "master_target_lufs": -9.0,
                "master_fx": [
                    { "type": "compressor", "threshold_db": -14.0, "ratio": 3.0, "attack_sec": 0.015, "release_sec": 0.12, "makeup_db": 2.0 },
                    { "type": "saturate", "drive": 1.2 },
                    { "type": "limiter", "ceiling_dbtp": -1.0, "release_sec": 0.06, "lookahead_ms": 5.0, "gain_db": 1.5 }
                ]
            }),
        },
        AudioRecipe {
            id: "master_cinematic_18",
            name: "Cinematic / Game OST Master (-18 LUFS / -1.5 dBTP)",
            category: RecipeCategory::Mastering,
            description: "Dynamic orchestral/game-audio mastering preserving transient headroom at -18.0 LUFS and -1.5 dBTP.",
            snippet_json: json!({
                "master_target_lufs": -18.0,
                "master_fx": [
                    { "type": "compressor", "threshold_db": -20.0, "ratio": 1.6, "attack_sec": 0.035, "release_sec": 0.25, "makeup_db": 0.5 },
                    { "type": "limiter", "ceiling_dbtp": -1.5, "release_sec": 0.15, "lookahead_ms": 6.0, "gain_db": 0.0 }
                ]
            }),
        },
    ]
}
