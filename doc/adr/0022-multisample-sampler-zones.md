# ADR-0022: Native Multisample Sampler Zones

## Context and Problem Statement
`InstrumentConfig::Sample` plays one WAV at one root pitch. Real drums, pianos, and acoustic instruments need multiple velocity layers, key ranges, round-robin variations, and per-zone tuning, gain, and pan. Auralis needed that depth while keeping legacy `Sample` manifests and every existing render bit-identical, without new dependencies or design forks.

## Considered Options
1. SFZ text import plus zones in this slice.
2. Native JSON sampler zones (`InstrumentConfig::Sampler { zones }`) with no SFZ parser; map to the same zone model later.
3. Add sample looping/sustain loops alongside zones.

## Decision Outcome
Chosen option 2: native multisample zones, no looping or SFZ.
- Schema: `Sampler { zones: Vec<SampleZone> }`; zone defaults are `root_midi=60`, `key_min=0`, `key_max=127`, `vel_min=0.0`, `vel_max=1.0`, `round_robin_group=None`, `round_robin_index=0`, `gain_db=0.0`, `pan=0.0`, `tune_cents=0.0`. Existing `Sample` is untouched.
- Selection: note velocity (0–1) and MIDI key must fall within inclusive zone ranges. Matching non-grouped zones stack; in each `round_robin_group`, matching zones are ordered by `(round_robin_index, manifest order)` and cycled by a deterministic per-group counter.
- DSP: reuse cached WAV decoding, Catmull-Rom cubic resampling, glide, chord, and release-fade behavior from `Sample`; zones apply `root_midi`, `tune_cents` (±2400), `gain_db` (−60..+36 dB), and constant-power `pan` (−1..1). Velocity still scales amplitude linearly.
- Resilience: missing or unreadable zone WAVs warn once and are excluded; other matching zones still render. Pre-lint reports a `MISSING_ASSET_FILE` warning per missing zone.
- Compatibility: a single default zone matches legacy `Sample` bit-for-bit, and graphs without `Sampler` execute unchanged.

### Positive Consequences
- One instrument supports velocity layers, key splits, round-robin drums, per-zone tuning/gain/pan, stacking, and existing FX/routing/parallel rendering.
- Deterministic tests cover serde defaults, legacy parity, layering, round-robin groups, tune/gain/pan, missing-zone fallback, and bit-reproducibility.

### Negative Consequences
- No SFZ import or sample looping yet; sustained instruments rely on long one-shots or synthesis.
- Zone count increases WAV cache memory and per-note selection cost.

## Reversal / Kill Criteria
Add looping or SFZ import only when concrete instrument workflows require them, preserving defaults and bit parity. Revisit the zone schema if a standard import model proves incompatible; never break legacy `Sample` manifests.
