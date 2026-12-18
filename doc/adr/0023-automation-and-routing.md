# ADR-0023: Automation and Routing

## Context and Problem Statement
Auralis had static track FX, single-level send/return buses, and no way to shape levels or moves over time, mix through group/submix buses, or tap pre-fader sends. DAW-quality mixing needs deterministic automation lanes, neutral channel strips, a bus routing DAG, and pre/post-fader taps without changing legacy manifests or their bit-identical renders.

## Considered Options
1. Relative modulation offsets on a few parameters with fixed post-fader sends.
2. Absolute beat-based automation lanes plus neutral channel strips, bus output routing, bus sends, and pre/post-fader taps.
3. Arbitrary FX-parameter automation, a separate Group node type, and forward-only bus references.

## Decision Outcome
Chosen option 2: additive routing and automation with no new dependencies.
- **Automation schema**: `Track.automation`, `Bus.automation`, and `Song.master_automation` hold lanes `{ target, points }`. Targets are `{"type":"gain_db"}`, `{"type":"pan"}`, or `{"type":"send","bus":"..."}`; points are `{beat, value, curve}` with `curve` defaulting to `linear`, plus `step` and `smooth` (cubic S-curve owned by the outgoing interval). Points are sorted by beat, hold first/last values outside their span, and evaluate sample-accurately against absolute song beats. Non-finite points or lanes are warned and ignored; duplicate or unknown-target lanes are warned and ignored. Gain clamps to −60..+36 dB, pan to −1..1, and send amount to 0..1.
- **Channel strips**: Post-insert `gain_db` and constant-power `pan` on `Track`/`Bus`, and `master_gain_db`/`master_pan` after `master_fx`, with static values overridden by matching automation lanes. Fully neutral legacy strips bypass processing for bit parity.
- **Routing and sends**: `Track.output` and `Bus.output` route main outputs to a named bus or master (absent/unknown target falls back to master). `Bus.sends` and extended `Send { tap }` support `post_fader` (default; post-FX/post-strip) and `pre_fader` (post-FX/pre-strip) taps; send automation overrides the static amount. Bus edges are accepted greedily in manifest order (output then sends); edges that would create cycles warn and drop, with dropped output edges falling back to master and dropped sends ignored. Buses process in deterministic topological order with manifest-index tie-breakers; unknown targets warn and are ignored or fall back to master.
- **Compatibility and stems**: Serde defaults omit new default-valued fields, and legacy manifests render bit-identically. Stems remain per-track channel-strip outputs captured before sends, routing, bus FX, and returns. Pre-lint warns on unknown routing, send, and automation targets.

### Positive Consequences
- Tracks and buses support fades, rides, pan moves, dub-style evolving sends, groups/submixes, and pre-fader monitoring feeds with deterministic results.
- Tests cover curves, clamping, serde defaults, channel strips, stems, taps, send automation, DAG ordering, cycles, unknown targets, and repeatability.

### Negative Consequences
- Per-sample automation and channel strips add CPU cost when lanes are active.
- Stateful FX parameters, mute/solo, and master output routing remain out of scope.

## Reversal / Kill Criteria
Revisit if legacy renders lose bit parity or bus routing becomes non-deterministic. Add generic FX-parameter automation only when control-rate smoothing for stateful effects is designed without breaking existing render parity.
