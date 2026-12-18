# ADR-0019: Global Quality-Floor DSP Upgrade

## Context and Problem Statement
Auralis agent renders suffered aliasing on bright oscillators, linear ADSR clicks and unnatural envelope shapes, static filter timbre across velocity and register, linear sample interpolation artifacts, and aliasing from waveshaping saturation. The task packet scoped changes to synth/model/graph/sampler/tests/ADR/README with no new schema fields or dependencies, while applying the improvement to every existing render (no legacy flag).

## Considered Options
1. Add opt-in per-instrument schema flags and new fields for velocity/keytrack modulation.
2. Apply a global DSP quality floor unconditionally with no new schema fields, reusing existing `Adsr`, `Synth`, and `FilterEnvelope` data.

## Decision Outcome
Chosen option: **Option 2 (Global Quality Floor)**.
- **Band-limited oscillators (`src/synth.rs`, `src/graph.rs`)**: PolyBLEP saw/square and leaky-integrated band-limited triangle rendered at 2× sample rate, then decimated with a steep 16-pair Blackman-windowed halfband FIR. FM phase derivative feeds BLEP correction. Measured alias suppression: saw 31.2 dB, square 37.7 dB vs naive.
- **Expressive envelopes (`src/synth.rs`)**: Exponential attack/decay/release segments (`k=5`) with exact zero endpoint at release end.
- **Dynamic filter response (`src/graph.rs`)**: Built-in velocity→cutoff (1.5 octaves, baseline 0.8) and keytracking (0.5 octave/octave, reference MIDI 60) applied to existing `FilterEnvelope` cutoffs, Nyquist-clamped at 0.45× sample rate.
- **Sample playback (`src/sampler.rs`)**: Catmull-Rom cubic interpolation replacing linear interpolation.
- **Saturation (`src/graph.rs`)**: 2× oversampled waveshaping for `Saturate` and `SoftClip` with 8-pair midpoint interpolation and 16-pair halfband decimation; measured 31.9 dB alias reduction vs naive 8× drive.

Deviation: Velocity/keytrack modulation is built into rendering rather than exposed as optional schema fields because out-of-scope `src/prelint.rs` contains struct literals for `Adsr`/`Synth` that would fail to compile if fields were added.

### Positive Consequences
- Every existing synth/sample/shaping render gains cleaner highs, more natural envelopes, and reactive filtering with zero manifest migration.
- Deterministic tests cover alias floors, envelope shape, cubic interpolation error, velocity/keytrack spectral shifts, and bit parity.

### Negative Consequences
- Existing manifests cannot opt out of the new character; aggregate showcase RMS shifted ~0.02 dB.
- Synth rendering cost rises from 2× rates and longer FIR kernels.

## Reversal / Kill Criteria
Revert to 1× BLEP or shorter FIRs if render time on agent workflows grows >2× without perceptual gains; promote velocity/keytrack to schema fields only when `src/prelint.rs` is in scope.
