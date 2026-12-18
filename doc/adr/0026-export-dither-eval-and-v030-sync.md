# ADR-0026: Export Dithering, Multi-Format Eval, and v0.3.0 Skills/Showcase Sync

## Context and Problem Statement
After shipping `ADR-0020` through `ADR-0025` (EQ, buses, convolution, sampler zones, automation/routing, lookahead limiter + BS.1770-4 loudness, `DrumKit`, and recipes), `export_wav` still wrote raw truncated 16-bit PCM, `auralis eval` only decoded `i16` WAVs (duplicating and lagging behind MCP's `eval_wav_to_json`), `skills/` and `DESIGN.md` lagged at `v0.2.1`, and `examples/` contained no post-ADR-0020 showcase manifest.

## Considered Options
1. Keep 16-bit truncated WAV export and update docs only.
2. Add `WavFormat` (`Pcm16` TPDF-dithered, `Pcm24`, `Float32`), shared `read_wav_samples` across CLI and MCP, sync `skills/` + `DESIGN.md` + `v0.3.0`, and ship `showcase_daw_modern.{json,wav}`.
3. Replace `hound` with a custom WAV writer/reader.

## Decision Outcome
Chosen option 2: close export, evaluation, documentation, and reference-showcase parity using `hound` with zero new crate dependencies.
- **Export & Dithering**: `WavFormat` (`Pcm16`, `Pcm24`, `Float32`) exposed via `export_wav_with_format`, `export_audio_with_format`, and CLI `--format 16|24|f32`. Default 16-bit PCM applies deterministic TPDF dither (`0.5 * (u1 - u2)` LSB on non-zero samples) while preserving `smpl` loop chunk injection across all formats.
- **Unified WAV Eval**: Shared `read_wav_samples` decodes 8/16/24/32-bit integer and 32-bit float WAVs for both `auralis eval` (CLI) and `auralis_eval_wav` (MCP).
- **v0.3.0 Sync & Showcase**: All 4 `skills/auralis-*/SKILL.md` files, `DESIGN.md`, `README.md`, and `Cargo.toml` reflect `0.3.0` (`ADR-0020..0026`), accompanied by `examples/showcase_daw_modern.{json,wav}` (100/100 Pre-Lint, `-14.0 LUFS`, `-1.79 dBTP`, 0 diagnostics).

### Positive Consequences
- Clean 16-bit fade tails, lossless 24-bit/float master export, and format-agnostic DAW benchmarking via `auralis eval`.
- MCP agents reading `auralis://skills/*` now discover `DrumKit`, `timbre`, `Eq`, `Convolve`, `buses`, `AutomationLane`, `Limiter`, `master_target_lufs`, and recipes automatically.

### Negative Consequences
- `examples/showcase_daw_modern.wav` adds binary showcase weight (~4.5 MB) to `examples/` alongside existing showcases.

## Reversal / Kill Criteria
Revisit if TPDF noise floor on 16-bit exports interferes with external loop-seam hash tests (switchable via `WavFormat::Pcm24` / `Float32` for exact roundtrip).
