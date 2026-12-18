# ADR-0020: Parametric EQ and Send/Return Buses

## Context and Problem Statement
Auralis tracks could only apply insert FX per track or shared `master_fx`. Mixing-heavy productions (metal guitars, drum buses, vocal reverb/delay, parallel compression) need per-track tone shaping and shared effect returns without duplicating FX on every track. Existing manifests must keep bit-identical output and no new dependencies may be added.

## Considered Options
1. Fixed 3-band EQ plus send levels embedded into existing Delay/Reverb FX.
2. Configurable ordered parametric EQ bands on `FxConfig::Eq`, add `Song.buses` return buses with post-FX/post-fader `Track.sends`, reusing existing FX chain processing.

## Decision Outcome
Chosen option 2.
- `Eq`: RBJ cookbook biquads for `low_shelf`, `peak`, and `high_shelf` bands with deterministic freq/gain/q clamping; the first 8 bands apply in order; HP/LP remain `LowPass`/`HighPass`.
- Routing: `track render -> track.fx -> dry sum + sends -> bus.fx -> return sum -> master -> master_fx`. Sends are post-FX/post-fader linear amplitude `0..=1`; buses are single-level (no bus-to-bus sends or feedback). First duplicate bus id wins; unknown send targets warn and are ignored.
- Serde defaults omit empty `buses`/`sends`; graphs without them execute the original path bit-identically.
- Spatial tail detection includes bus `Delay`/`Reverb`. Stems remain post-track-FX dry and exclude bus returns.

### Positive Consequences
- One return bus serves any number of tracks for delay, reverb, or parallel compression; EQ composes in any chain.
- Deterministic tests cover frequency response, band cap, bus sum and post-fader tap, tails, duplicate/unknown buses, dry stems, serde compatibility, and bit parity.

### Negative Consequences
- Bus-to-bus routing and pre-fader sends are unavailable until a later slice.
- Per-band biquad state increases CPU cost with up to 8 bands.

## Reversal / Kill Criteria
Remove `Eq`/`buses`/`sends` if serialization breaks legacy manifests or bus routing loses determinism. Add bus-to-bus routing or pre-fader sends only when concrete production workflows require them.
