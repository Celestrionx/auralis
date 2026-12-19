# ADR-0031: Multi-Modal FM Metal Networks for DrumKit Cymbals and Claps

## Context and Problem Statement
`ADR-0025` synthesized drum kits using tonal sweeps and bandpassed noise bursts, leaving metallic hi-hats, crash/ride cymbals, and snapped hand-claps dependent on filtered noise alone rather than inharmonic FM modal resonances. Adding an opt-in multi-modal FM metal network closes the final deferred synthesis item from `ADR-0025` without altering legacy kits.

## Considered Options
1. Keep noise/resonator cymbals globally.
2. Add optional `MetalNetworkConfig` on `DrumVoice.metal` (`skip_serializing_if = "Option::is_none"`), plus `DrumKitPreset::FmMetal` (`fm_metal`) and `drum_fm_metal` recipe.
3. Replace existing `PunchyModern` / `Analog808` / `LofiDusty` voices directly.

## Decision Outcome
Chosen option 2: pure-Rust zero-allocation 6-oscillator inharmonic FM modal pairs (`0->1`, `2->3`, `4->5` at ratios `1.0, 1.483, 1.932, 2.546, 3.071, 4.184`) filtered through a high-pass resonator inside `render_drum_kit_track`, paired with optional multi-burst clap envelopes (`burst_count > 1`).
- **Opt-In Parity**: All legacy `DrumKitPreset` voices keep `metal: None`, rendering bit-identically to `v0.3.0`.
- **`fm_metal` Preset & Recipe**: Adds modal FM closed/open hats (`42`/`46` choked), crash (`49`), ride (`51`), and 4-burst clap (`39`), selectable directly or via `"recipe": "drum_fm_metal"`.

### Positive Consequences
- Authentic inharmonic bronze shimmer on hats/cymbals and staggered hand-clap transients while staying 100% deterministic.

### Negative Consequences
- Adds 6 stack-allocated phase accumulators per active FM metal voice when enabled.

## Reversal / Kill Criteria
Revisit if physical-modeling waveguide resonators or additional modal ratios per voice are needed beyond the 3-pair FM bank.
