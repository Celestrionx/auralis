# ADR-0029: Stateful FX Parameter Automation, Mute/Solo Isolation, and Master Output Routing

## Context and Problem Statement
`ADR-0023` deferred three mixing capabilities to avoid delaying the channel-strip/DAG milestone: automating stateful FX parameters (`LowPass`/`HighPass`/`BandPass` cutoffs/Q, `Delay` mix/feedback, `Reverb` room/damping/mix, `Saturate` drive, `StereoWidth`, `Gain`, `Pan`, `Convolve`, `Sidechain`), per-node `mute`/`solo` auditioning, and `Song.master_output` routing into a shared project submix bus.

## Considered Options
1. Keep static FX parameters and manually re-route every unrouted track.
2. Add additive `AutomationTarget::FxParam`, `Track`/`Bus` `mute`/`solo`, and `Song.master_output` with control-rate / 1-pole smoothing while leaving un-automated FX stages untouched.
3. Allocate global parameter matrices on every FX buffer regardless of active automation.

## Decision Outcome
Chosen option 2: strictly opt-in, bit-identical when inactive, and verified by `PreLintFinding` diagnostics.
- **Stateful FX Automation**: `AutomationTarget::FxParam { fx_index, param }` (`FxAutomationParam`) modulates `LowPass`/`HighPass`/`BandPass` via 32-sample block biquad updates and `Delay`/`Reverb`/`Saturate`/`Convolve`/`Gain`/`Pan`/`StereoWidth`/`Sidechain` via 5 ms 1-pole `ParamSmoother` smoothing. Un-targeted `fx_index` entries execute static code paths directly for bit parity.
- **Mute & Solo**: `Track` and `Bus` gain `mute: bool` and `solo: bool` (`skip_serializing_if = "is_false"`). Muted tracks preserve `Sidechain` detector extraction before zeroing outputs/stems; `prelint.rs` flags `ALL_TRACKS_MUTED`.
- **Master Output Routing**: `Song.master_output` sets the default submix bus for tracks with `output: None` before final `master_fx` and loudness stages; unknown targets warn and fall back to master (`UNKNOWN_ROUTING_TARGET`).

### Positive Consequences
- Dynamic filter sweeps, dub delay throws, reverb swells, muted ghost-kick sidechains, and single-field submix routing without breaking legacy PCM hashes.

### Negative Consequences
- Automated FX indices assume positional stability in `fx` arrays (`UNKNOWN_AUTOMATION_TARGET` warns immediately on mismatch).

## Reversal / Kill Criteria
Revisit if named FX stage IDs become preferable to positional `fx_index` targeting inside `AutomationTarget::FxParam`.
