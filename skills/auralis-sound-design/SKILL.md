---
name: auralis-sound-design
description: Replace dry single-oscillator beeps with rich Synth unison/FM/filter envelopes, SoundFont presets, Sample layering, and Sidechain/FX depth.
---

# Auralis Sound Design & Mix Depth

## 1. Never Leave `Synth` Bare
A raw `Waveform::Sine` or `Square` with default `Adsr` and empty `fx` sounds like a test tone. Every non-percussion `Synth` track must shape timbre with at least one modulation or FX stage:
- **Wide Analog Pads / Leads**: `waveform: "sawtooth"`, `unison: { voices: 4..7, detune_cents: 12..22, stereo_spread: 0.75..0.95 }`, plus `LowPass` (`1800–4500 Hz`) or `filter_env`.
- **Organic Keys / Bells / Plucks**: `fm: { mod_ratio: 2.0..3.5, mod_index: 1.2..4.5 }` + `filter_env: { start_cutoff_hz: 4500, end_cutoff_hz: 600, decay_sec: 0.25, q: 1.4 }`.
- **Expressive Vibrato**: `lfo: { rate_hz: 4.5..6.0, depth_semitones: 0.12..0.25 }` on sustained leads/strings.
- **PWM / Sub / Click Layering**: Add `timbre: { sub_osc_mix, noise_mix, transient_click, pwm_duty }` on `Synth` for sub-octave weight, air, or narrow-pulse analog bass.
- **Native `DrumKit` Synthesis**: Prefer `{"kit": "punchy_modern" | "analog_808" | "lofi_dusty" | "fm_metal"}` with optional per-MIDI `voices` overrides (`metal` FM modal hat/cymbal/multi-burst clap networks) and `choke_group` attenuation over bare sine kicks.

## 2. Acoustic, Sampler & IR Layering
- **SoundFont 2 (`TimGM6mb.sf2`)**: Always query `auralis_inspect_soundfont` first rather than guessing `bank`/`preset` integers. Combine sustain (`sustain: true` on `NoteEvent`) with a shared reverb return bus.
- **Multisample `Sampler` & `Sample`**: Use `InstrumentConfig::Sampler { zones }` for velocity layers, key splits, and round-robin variations, or `Sample` for single hits.
- **IR `Convolve`**: Use `FxConfig::Convolve { ir_path, mix, gain_db }` for amp/cab modeling or natural room/hall impulse responses.

## 3. Mix Carving, Buses & Mastering
1. **Parametric `Eq` & Buses**: Carve conflicting mids with 8-band `Eq` (`low_shelf`, `peak`, `high_shelf`); route groups/reverbs/parallel drum crush through `Song.buses` (`post_fader` / `pre_fader` sends + `output` / `master_output` submix DAG, plus `mute`/`solo` isolation) and automate `fx_param` smoothly (`cutoff_hz`, `q`, `mix`, `feedback`, `room_size`, `damping`, `drive`, `width`, `gain_db`, `pan`).
2. **Kick-to-Bass / Pad Clarity**: Add `Sidechain { source_track: "kick", amount: 0.45..0.75, threshold_db: -24.0, attack_sec: 0.005, release_sec: 0.14 }` on bass and pads.
3. **Stereo Panorama**: Distribute mid/high tracks across `-0.6..+0.6` via channel-strip `pan`, `AutomationLane`, or `unison.stereo_spread`; keep kick and sub centered.
4. **Mastering & Loudness**: For `>= 3` tracks, configure `master_fx` with glue `Compressor` + `Limiter { ceiling_dbtp: -1.0 }` (or `MultibandCompressor` / `master_recipe: "master_multiband_tight"` for 3-band LR4 control) and optionally set `master_target_lufs` (`-14.0` streaming, `-9.0` club, `-18.0` OST).
