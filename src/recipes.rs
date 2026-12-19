use crate::model::Song;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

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

/// Expands inline `"recipe"` / `"master_recipe"` references inside a manifest JSON string.
pub fn expand_manifest_json(raw: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid manifest JSON: {e}"))?;
    let expanded = expand_manifest_value(value)?;
    serde_json::to_string_pretty(&expanded)
        .map_err(|e| format!("Failed to serialize expanded manifest: {e}"))
}

/// Parses a `Song` manifest after deterministically expanding any inline recipe references.
///
/// Legacy manifests without `"recipe"` or `"master_recipe"` keys take the direct
/// `serde_json::from_str` path so existing renders remain untouched.
pub fn parse_song_json(raw: &str) -> Result<Song, String> {
    let value: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    if !contains_recipe_ref(&value) {
        return serde_json::from_str::<Song>(raw).map_err(|e| e.to_string());
    }
    let expanded = expand_manifest_value(value)?;
    serde_json::from_value::<Song>(expanded).map_err(|e| e.to_string())
}

/// Expands inline `"recipe"` / `"master_recipe"` references across `Song`,
/// `Track.instrument`, `Bus`, and `fx`/`master_fx` slots, merging user overrides on top.
pub fn expand_manifest_value(root: Value) -> Result<Value, String> {
    let mut obj = match root {
        Value::Object(map) => map,
        _ => return Err("Song manifest root must be a JSON object.".to_string()),
    };

    if let Some(song_recipe_val) = extract_song_master_recipe(&mut obj)? {
        let recipe_id = expect_recipe_id(&song_recipe_val, "song root")?;
        let recipe = resolve_recipe(recipe_id, "song root")?;
        if recipe.category != RecipeCategory::Mastering || !recipe.snippet_json.is_object() {
            return Err(format!(
                "Recipe '{}' ({}) cannot be expanded at song root; expected a mastering recipe.",
                recipe.id,
                recipe.category.as_str()
            ));
        }
        let Value::Object(merged) = merge_json_values(recipe.snippet_json, Value::Object(obj))
        else {
            unreachable!("merging two JSON objects always produces an object");
        };
        obj = merged;
    }

    if let Some(master_fx) = obj.get_mut("master_fx") {
        expand_fx_array(master_fx, "master_fx")?;
    }

    if let Some(buses_val) = obj.get_mut("buses") {
        let buses = buses_val
            .as_array_mut()
            .ok_or_else(|| "Manifest field 'buses' must be a JSON array.".to_string())?;
        for (idx, bus_val) in buses.iter_mut().enumerate() {
            let ctx = format!("buses[{idx}]");
            expand_bus_value(bus_val, &ctx)?;
        }
    }

    if let Some(tracks_val) = obj.get_mut("tracks") {
        let tracks = tracks_val
            .as_array_mut()
            .ok_or_else(|| "Manifest field 'tracks' must be a JSON array.".to_string())?;
        for (idx, track_val) in tracks.iter_mut().enumerate() {
            let track_obj = track_val
                .as_object_mut()
                .ok_or_else(|| format!("Manifest entry 'tracks[{idx}]' must be a JSON object."))?;
            if let Some(inst_val) = track_obj.get_mut("instrument") {
                let ctx = format!("tracks[{idx}].instrument");
                expand_instrument_value(inst_val, &ctx)?;
            }
            if let Some(fx_val) = track_obj.get_mut("fx") {
                let ctx = format!("tracks[{idx}].fx");
                expand_fx_array(fx_val, &ctx)?;
            }
        }
    }

    Ok(Value::Object(obj))
}

fn contains_recipe_ref(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj.contains_key("master_recipe") || obj.contains_key("recipe") {
        return true;
    }
    if array_has_recipe_ref(obj.get("master_fx")) {
        return true;
    }
    if let Some(buses) = obj.get("buses").and_then(|v| v.as_array()) {
        for bus in buses {
            if let Some(b_obj) = bus.as_object()
                && (b_obj.contains_key("recipe") || array_has_recipe_ref(b_obj.get("fx")))
            {
                return true;
            }
        }
    }
    if let Some(tracks) = obj.get("tracks").and_then(|v| v.as_array()) {
        for track in tracks {
            if let Some(t_obj) = track.as_object() {
                if t_obj
                    .get("instrument")
                    .and_then(|v| v.as_object())
                    .is_some_and(|i| i.contains_key("recipe"))
                {
                    return true;
                }
                if array_has_recipe_ref(t_obj.get("fx")) {
                    return true;
                }
            }
        }
    }
    false
}

fn array_has_recipe_ref(val: Option<&Value>) -> bool {
    val.and_then(|v| v.as_array()).is_some_and(|items| {
        items
            .iter()
            .any(|item| item.as_object().is_some_and(|o| o.contains_key("recipe")))
    })
}

fn extract_song_master_recipe(obj: &mut Map<String, Value>) -> Result<Option<Value>, String> {
    match (obj.remove("master_recipe"), obj.remove("recipe")) {
        (Some(_), Some(_)) => Err(
            "Manifest root cannot specify both 'master_recipe' and 'recipe'; use 'master_recipe'."
                .to_string(),
        ),
        (Some(v), None) | (None, Some(v)) => Ok(Some(v)),
        (None, None) => Ok(None),
    }
}

fn expect_recipe_id<'a>(val: &'a Value, context: &str) -> Result<&'a str, String> {
    let raw = val
        .as_str()
        .ok_or_else(|| format!("Recipe reference at '{context}' must be a string recipe id."))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Recipe reference at '{context}' cannot be an empty string."
        ));
    }
    Ok(trimmed)
}

fn resolve_recipe(id: &str, context: &str) -> Result<AudioRecipe, String> {
    get_recipe(id).ok_or_else(|| format!("Unknown recipe '{id}' referenced at '{context}'."))
}

fn expand_instrument_value(inst_val: &mut Value, context: &str) -> Result<(), String> {
    let Some(obj) = inst_val.as_object_mut() else {
        return Ok(());
    };
    let Some(recipe_val) = obj.remove("recipe") else {
        return Ok(());
    };
    let recipe_id = expect_recipe_id(&recipe_val, context)?;
    let recipe = resolve_recipe(recipe_id, context)?;
    if !matches!(
        recipe.category,
        RecipeCategory::DrumKit | RecipeCategory::SynthTimbre
    ) || !recipe.snippet_json.is_object()
    {
        return Err(format!(
            "Recipe '{}' ({}) cannot be expanded at '{context}'; expected a drum_kit or synth_timbre recipe.",
            recipe.id,
            recipe.category.as_str()
        ));
    }
    let user_val = std::mem::replace(inst_val, Value::Null);
    *inst_val = merge_json_values(recipe.snippet_json, user_val);
    Ok(())
}

fn expand_bus_value(bus_val: &mut Value, context: &str) -> Result<(), String> {
    let Some(obj) = bus_val.as_object_mut() else {
        return Err(format!("Manifest entry '{context}' must be a JSON object."));
    };
    if let Some(recipe_val) = obj.remove("recipe") {
        let recipe_id = expect_recipe_id(&recipe_val, context)?;
        let recipe = resolve_recipe(recipe_id, context)?;
        if recipe.category != RecipeCategory::MixChain || !recipe.snippet_json.is_object() {
            return Err(format!(
                "Recipe '{}' ({}) cannot be expanded at '{context}'; expected a mix_chain bus object recipe.",
                recipe.id,
                recipe.category.as_str()
            ));
        }
        let user_val = std::mem::replace(bus_val, Value::Null);
        *bus_val = merge_json_values(recipe.snippet_json, user_val);
    }
    if let Some(fx_val) = bus_val.as_object_mut().and_then(|o| o.get_mut("fx")) {
        let fx_ctx = format!("{context}.fx");
        expand_fx_array(fx_val, &fx_ctx)?;
    }
    Ok(())
}

fn expand_fx_array(fx_val: &mut Value, context: &str) -> Result<(), String> {
    let items = fx_val
        .as_array()
        .ok_or_else(|| format!("Manifest field '{context}' must be a JSON array."))?;
    let mut expanded = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let item_ctx = format!("{context}[{idx}]");
        if let Some(obj) = item.as_object()
            && let Some(recipe_val) = obj.get("recipe")
        {
            if obj.len() > 1 {
                return Err(format!(
                    "FX recipe splice at '{item_ctx}' only supports {{\"recipe\": \"<id>\"}} without extra keys."
                ));
            }
            let recipe_id = expect_recipe_id(recipe_val, &item_ctx)?;
            let recipe = resolve_recipe(recipe_id, &item_ctx)?;
            let Some(fx_chain) = recipe.snippet_json.as_array() else {
                return Err(format!(
                    "Recipe '{}' ({}) cannot be spliced into '{item_ctx}'; expected an array mix_chain FX recipe.",
                    recipe.id,
                    recipe.category.as_str()
                ));
            };
            expanded.extend(fx_chain.iter().cloned());
            continue;
        }
        expanded.push(item.clone());
    }
    *fx_val = Value::Array(expanded);
    Ok(())
}

fn merge_json_values(base: Value, override_val: Value) -> Value {
    match (base, override_val) {
        (Value::Object(mut base_map), Value::Object(override_map)) => {
            for (k, v) in override_map {
                match base_map.get_mut(&k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        let old = std::mem::replace(existing, Value::Null);
                        *existing = merge_json_values(old, v);
                    }
                    _ => {
                        base_map.insert(k, v);
                    }
                }
            }
            Value::Object(base_map)
        }
        (_, override_other) => override_other,
    }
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
            id: "drum_fm_metal",
            name: "FM Metal Cymbal & Multi-Burst Clap Kit",
            category: RecipeCategory::DrumKit,
            description: "Punchy kick/snare paired with 6-oscillator inharmonic FM hi-hats/crash/ride (MIDI 42/46/49/51) and 4-burst hand-clap (MIDI 39).",
            snippet_json: json!({
                "kit": "fm_metal"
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
        AudioRecipe {
            id: "master_sfx_oneshot",
            name: "One-Shot Game SFX Polish (-20 dBFS RMS / -50 dB Tail Trim)",
            category: RecipeCategory::Mastering,
            description: "Trims silent tails below -50 dB with a 15ms cosine fade and normalizes one-shot SFX to -20 dBFS RMS with -1.0 dBTP limiting.",
            snippet_json: json!({
                "tail_trim": { "threshold_db": -50.0, "fade_out_ms": 15.0, "keep_ms": 10.0 },
                "master_target_rms_db": -20.0,
                "master_fx": [
                    { "type": "limiter", "ceiling_dbtp": -1.0, "release_sec": 0.08, "lookahead_ms": 4.0, "gain_db": 0.0 }
                ]
            }),
        },
        AudioRecipe {
            id: "master_multiband_tight",
            name: "3-Band Mastering Compressor + Limiter (-11 LUFS / -1.0 dBTP)",
            category: RecipeCategory::Mastering,
            description: "Phase-aligned LR4 3-band mastering dynamics tightening sub weight (180Hz) and high sheen (2.5kHz) ahead of a -1.0 dBTP limiter.",
            snippet_json: json!({
                "master_target_lufs": -11.0,
                "master_fx": [
                    {
                        "type": "multiband_compressor",
                        "low_crossover_hz": 180.0,
                        "high_crossover_hz": 2500.0,
                        "low": { "threshold_db": -16.0, "ratio": 3.0, "attack_sec": 0.02, "release_sec": 0.16, "makeup_db": 0.5 },
                        "mid": { "threshold_db": -18.0, "ratio": 2.2, "attack_sec": 0.015, "release_sec": 0.14, "makeup_db": 0.5 },
                        "high": { "threshold_db": -20.0, "ratio": 2.8, "attack_sec": 0.008, "release_sec": 0.10, "makeup_db": 0.5 },
                        "ceiling_dbtp": -1.0
                    }
                ]
            }),
        },
    ]
}
