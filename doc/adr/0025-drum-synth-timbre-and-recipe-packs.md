# ADR-0025: Drum/Synth Timbre Layering and Recipe Packs

## Context and Problem Statement
Auralis relied on single-oscillator `Synth` definitions for both melodic leads and percussive elements, requiring external WAV samples or manual parameter tuning for punchy drums, sub-weight, PWM leads, and mastering/bus chains. Supporting both beginner-to-pro authoring speed and DAW-grade synthesis requires multi-layer drum synthesis, additive synth timbre layering, and composable recipe presets without changing legacy manifests or PCM renders.

## Considered Options
1. Bundle binary drum WAV samples into the repository.
2. Add additive `Synth.timbre` layers, a native pure-Rust `InstrumentConfig::DrumKit` engine with presets/overrides/choke groups, and a curated `recipes` catalog exposed via CLI and MCP.
3. Expand inline `"recipe"` macros dynamically inside `Song` JSON at compile time.

## Decision Outcome
Chosen option 2: deterministic procedural timbre engines paired with composable CLI/MCP recipes and zero bundled binaries or macro indirection.
- **Additive `Synth.timbre`**: Optional `SynthTimbre { sub_osc_mix, noise_mix, transient_click, pwm_duty }` (default `None`, omitted when absent) adds `-1` octave sine sub weight, breath/air noise, 3ms transient click, and band-limited PolyBLEP pulse-width modulation (`bandlimited_pulse`) while leaving `timbre: None` PCM bit-identical.
- **Native `DrumKit` Engine**: `InstrumentConfig::DrumKit { kit: DrumKitPreset, voices: BTreeMap<u8, DrumVoice> }` (`punchy_modern`, `analog_808`, `lofi_dusty` GM-mapped defaults + per-MIDI overrides) synthesizes each hit via a pitch-swept tonal body, bandpassed noise burst, transient click, soft drive saturation, constant-power pan, and `choke_group` 4ms tail cutoffs (so closed hi-hat `42` chokes open hi-hat `46`).
- **Recipe Packs (`src/recipes.rs`)**: 12 curated, schema-validated JSON recipes across `drum_kit`, `synth_timbre`, `mix_chain`, and `mastering` (`master_streaming_14`, `master_club_9`, `master_cinematic_18`), exposed via `auralis recipes` CLI and `auralis_list_recipes` / `auralis_get_recipe` MCP tools.

### Positive Consequences
- Beginners get instant, lint-clean drum kits, synth patches, parallel drum buses, and mastering chains via CLI/MCP; pros can override any MIDI drum voice or synth timbre layer deterministically.
- Existing 5 `build_archetype_song` scaffolds and legacy PCM renders stay bit-identical.

### Negative Consequences
- Inline manifest `"recipe"` references remain out of scope; manifests store explicit JSON for full determinism.
- Synthesized cymbals and claps remain noise/resonator models rather than multi-modal FM metal networks.

## Reversal / Kill Criteria
Revisit if `#[serde(untagged)]` deserialization conflicts emerge on `InstrumentConfig` (prevented by required `kit` key) or if inline recipe expansion is later needed for compact manifest authoring.
