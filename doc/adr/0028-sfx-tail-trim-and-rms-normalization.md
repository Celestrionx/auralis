# ADR-0028: Opt-In SFX Silence Tail Auto-Trim and RMS Normalization

## Context and Problem Statement
Game-audio one-shot SFX compiled through long FX or reverb tails (observed in `abyss-blade` WAV audits: 69–74% sub-`-40 dB` tail duration and ~6.6 dB RMS spread between short hits and fanfares) waste voice-pool polyphony and exhibit inconsistent perceived levels unless trimmed and normalized post-render. Adding opt-in tail trimming and RMS targeting closes this consumer gap without changing legacy renders.

## Considered Options
1. Force silence trimming and RMS normalization globally on all renders.
2. Add opt-in `Song.tail_trim` (`TailTrimConfig`) and `Song.master_target_rms_db` (omitted when `None`) plus CLI/MCP overrides and a `master_sfx_oneshot` recipe.
3. Rely on external post-processing scripts (`ffmpeg` / Python) outside Auralis.

## Decision Outcome
Chosen option 2: additive, opt-in post-render controls in `src/model.rs`, `src/graph.rs`, CLI, MCP, and `src/recipes.rs`.
- **`TailTrimConfig`**: Scans backwards for the last frame meeting `threshold_db` (default `-50.0 dB`), keeps `keep_ms` (`10 ms`) + `fade_out_ms` (`15 ms` raised-cosine fade to zero), clamps strictly at or past `loop_samples.1`, and truncates/fades `--stems` to preserve equal length.
- **`master_target_rms_db`**: Applied after `tail_trim` (so trimmed silence does not skew RMS) via `apply_lookahead_limiter` at `-1.0 dBTP`, preventing digital clipping on boosted quiet hits.
- **Bit-Identity**: Legacy manifests with `tail_trim: None` and `master_target_rms_db: None` execute identically to prior versions.

### Positive Consequences
- Consistent one-shot SFX loudness and tight sample durations out of the box via `master_recipe: "master_sfx_oneshot"` or `--trim-tail --target-rms-db`.

### Negative Consequences
- Two optional fields appended to `Song` (`skip_serializing_if = "Option::is_none"`).

## Reversal / Kill Criteria
Revisit if game consumers require configurable per-clip fade curves or true-peak targets other than `-1.0 dBTP` during RMS normalization.
