# ADR-0021: Generic Convolution Engine for Amp/Cab and Reverb IRs

## Context and Problem Statement
Auralis had no convolution path, so guitar tracks could use waveshaping and EQ but no speaker-cabinet impulse response, and long-IR reverbs were approximated only with Schroeder reverb. A generic deterministic engine is needed for amp/cab IRs (~20 ms) through multi-second reverb IRs without new dependencies, while preserving existing renders.

## Considered Options
1. Cab-only direct FIR convolution for mono IRs at matching sample rates with a fixed 1 s tail.
2. Generic `FxConfig::Convolve` using partitioned FFT convolution over existing `rustfft` and `hound` sample loading, supporting mono/stereo WAV, auto-resampling, and IR-length tails.

## Decision Outcome
Chosen option 2.
- Schema: `{"type":"convolve","ir_path":"...","mix":0..1,"gain_db":0}`; `gain_db` serde-defaults to 0; IR paths use the existing asset resolver and decoded cache; raw IR gain is preserved with no hidden normalization; `gain_db` clamps to -60..+36 dB.
- DSP: deterministic uniform partitioned overlap-save convolution (1024-sample partitions, 2048-point FFT); mono IR feeds both channels, stereo IR uses left/right independently; mismatched IR rates resample to song rate with deterministic Catmull-Rom cubic interpolation.
- Tails: renders extend by the sum of per-chain IR durations plus the existing 1.0 s Delay/Reverb tail (minimum 0.1 s; loop-point renders keep 0.1 s).
- Missing or empty IR warns and bypasses dry so the track still renders.
- Graphs without Convolve FX execute the original path bit-identically.

### Positive Consequences
- One FX handles guitar cab IRs, convolution reverb, and creative IRs; chains compose `Saturate` + `Eq` + `Convolve`; return buses can host shared IRs.
- Deterministic tests cover tap alignment, wet/dry mix, gain, bus routing, auto-resampling, stereo IRs, IR-length tails, missing-IR bypass, serde defaults, and bit parity.

### Negative Consequences
- Four-channel true-stereo IRs and automatic IR normalization are unsupported.
- FFT convolution costs more CPU and memory than insert biquads; memory grows with partition count.

## Reversal / Kill Criteria
Replace with direct FIR if only sub-24 ms cab IRs are used and CPU becomes a bottleneck. Revisit auto-normalization or true-stereo only when concrete user workflows require them and tests cover the behavior.
