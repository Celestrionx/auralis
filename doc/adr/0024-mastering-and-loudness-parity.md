# ADR-0024: Mastering Limiter and BS.1770-4 Loudness Parity

## Context and Problem Statement
Auralis provided `SoftClip` and `Compressor` for mix dynamics plus peak/RMS dBFS telemetry, but lacked a true-peak brickwall limiter, ITU-R BS.1770-4 integrated/short-term/momentary loudness and Loudness Range (LRA) measurement, and optional target-LUFS mastering normalization. Reaching DAW mastering parity requires deterministic true-peak limiting and standard loudness telemetry without altering legacy manifests or PCM renders.

## Considered Options
1. Peak-only gain normalization with sample-level hard clipping.
2. Pure-Rust stereo-linked 4× oversampled lookahead brickwall `Limiter`, BS.1770-4 K-weighted loudness + 4× true-peak telemetry, and optional `Song.master_target_lufs` auto-trim.
3. External `ebur128` C/crate dependency and multiband mastering maximizer.

## Decision Outcome
Chosen option 2: additive mastering DSP and BS.1770-4 telemetry in pure Rust with zero new dependencies.
- **Lookahead True-Peak Limiter**: `FxConfig::Limiter { ceiling_dbtp (-1.0), release_sec (0.1), lookahead_ms (5.0), gain_db (0.0) }` detects inter-sample peaks via a shared 12-tap 4× polyphase sinc interpolator, holds peak reduction across the FIR half-width (`±6` frames), ramps pre-attack over `lookahead_ms`, and releases exponentially over `release_sec` stereo-linked.
- **BS.1770-4 Telemetry**: `AudioTelemetry` adds `true_peak_dbtp`, `integrated_lufs` (400 ms / 100 ms blocks with `-70 LUFS` absolute and `-10 LU` relative gates), `short_term_max_lufs` (3.0 s window), `momentary_max_lufs`, and `lra_lu` (`P95 - P10` over `-20 LU` gated short-term blocks). `build_diagnostics` flags `TRUE_PEAK_CLIPPING` when `true_peak_dbtp > 0.0` without sample clipping.
- **Loudness Target & Pre-Lint**: Optional `Song.master_target_lufs` (default `None`, omitted when absent) measures post-strip integrated loudness, trims gain to target (`-36..-4 LUFS`), and applies a `-1.0 dBTP` safety limiter pass; when `None`, legacy renders remain bit-identical. `prelint.rs` accepts `Limiter` alongside `SoftClip` and `Compressor` on `master_fx`.

### Positive Consequences
- Agents can master to deterministic `-1.0 dBTP` / `-14 LUFS` targets and audit true-peak overs and loudness range directly in telemetry.
- Shared 4× polyphase true-peak detection avoids duplicating oversampling code between `telemetry.rs` and `graph.rs`.

### Negative Consequences
- 4× oversampled true-peak estimation and K-weighted gating add linear CPU overhead during telemetry and limiter passes.
- 24-bit WAV / TPDF dither and multiband limiting remain out of scope.

## Reversal / Kill Criteria
Revisit if legacy renders lose bit parity or mastering throughput degrades significantly on multi-minute tracks (resolvable via SIMD/cached oversampling without schema changes).
