# ADR-0030: Phase-Aligned 3-Band LR4 Multiband Compressor and Limiter

## Context and Problem Statement
`ADR-0024` shipped a full-band lookahead true-peak `Limiter` and BS.1770-4 `master_target_lufs` trim, but dense mixes with heavy sub-bass or harsh highs still forced full-band pump or manual surgical EQ before limiting. Adding an opt-in 3-band mastering dynamics stage closes the `ADR-0024` multiband deferral without changing existing renders.

## Considered Options
1. Chain `Eq` + full-band `Compressor` only.
2. Add `FxConfig::MultibandCompressor` (`multiband_compressor`) using 4th-order Linkwitz-Riley (`LR4`) crossovers with 2nd-order all-pass phase compensation, independent per-band envelope dynamics, and an optional true-peak ceiling limiter.
3. Introduce external DSP crate dependencies or dynamic phase-linear FIR splits.

## Decision Outcome
Chosen option 2: pure-Rust zero-dependency `LR4` + `AP2` crossover reusing `apply_biquad_filter`, `apply_envelope_dynamics`, and `apply_lookahead_limiter`.
- **Flat Crossover Sum**: `low_crossover_hz` (`180 Hz` default) and `high_crossover_hz` (`2500 Hz` default) split the stereo signal via cascaded Butterworth 2nd-order filters (`LR4`), with an `AP2` phase match on the low band so `1:1` dry bands sum flat.
- **Per-Band & Ceiling Control**: Independent `MultibandBandConfig` (`threshold_db`, `ratio`, `attack_sec`, `release_sec`, `makeup_db`) per band, optional `ceiling_dbtp` lookahead limiting, `MISSING_MASTER_DYNAMICS` pre-lint parity, and curated `master_multiband_tight` recipe.

### Positive Consequences
- Sub-bass taming and high-frequency de-harshing without dragging mid-range vocals/leads, plus single-stage master limiting.

### Negative Consequences
- Adds two cascaded IIR stereo buffers while `MultibandCompressor` is active (zero overhead when absent).

## Reversal / Kill Criteria
Revisit if linear-phase FIR crossovers or per-band FX parameter automation (`fx_param`) are requested for surgical mastering.
