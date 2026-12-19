<p align="center">
  <img src="doc/assets/auralis-logo.png" alt="Auralis logo" width="180" />
</p>

<h1 align="center">Auralis (<code>v0.3.0</code>)</h1>

<p align="center">
  Headless Audio Graph Compiler &amp; Auditory Telemetry Engine in pure Rust for autonomous AI agents.<br />
  <a href="https://www.celestrionx.com/#demos">Listen to Live Compiled Showcases →</a>
</p>

## For AI Agents
See [AGENTS.md](AGENTS.md) for crate layout, exact commands, architectural boundaries, and git workflow, [DESIGN.md](DESIGN.md) for invariants, [skills/](skills/) for anti-generic composition & sound-design skills, and [doc/adr/](doc/adr/) for Architecture Decision Records (`ADR-0001` through `ADR-0031`).

## Capabilities (`v0.3.0`)
- **Declarative Composition**: JSON/YAML `Song` manifests with reusable `Pattern` definitions, track `Clip` scheduling (`repeat`, `transpose_semitones`, `velocity_scale`), chords, portamento (`slide_to_midi`), and seamless `LoopPoints`.
- **Pre-Render Intelligence & Skills**: Static `<1 ms` manifest linting (`auralis lint` / `auralis_lint_manifest`) catching flat velocities, bare oscillators, missing `Pattern`/`Clip` reuse, and low-end masking before synthesis, paired with archetype scaffolding (`init --archetype`) and 4 embedded composition/SFX skills.
- **Five Sample & Synthesis Backends**:
  - `Synth`: 2× oversampled PolyBLEP band-limited oscillators (saw/square/PWM pulse/leaky-integrated triangle), exponential ADSR & pitch envelopes, velocity/keytrack-modulated per-note `FilterEnvelope`, unison detune with constant-power stereo spread, vibrato LFO, 2-op FM synthesis, optional `timbre` layering (`sub_osc_mix`, `noise_mix`, `transient_click`, `pwm_duty`), and percussion/noise synthesis.
  - `DrumKit`: Native multi-layer drum synthesis (`punchy_modern`, `analog_808`, `lofi_dusty`, `fm_metal` GM presets + per-MIDI `DrumVoice` overrides) combining pitch-swept tonal body, bandpassed noise burst, transient click, 6-oscillator inharmonic FM metal cymbal/hat/multi-burst clap networks (`metal`), drive, constant-power pan, and `choke_group` attenuation.
  - `SoundFont`: Cached SF2 rendering via `rustysynth` with block-based MIDI pitch bend and CC64 damper sustain.
  - `Sample`: Cached external WAV one-shot and pitched/glide playback (`InstrumentConfig::Sample { wav_path, root_midi }`) with Catmull-Rom cubic resampling and graceful missing-file fallback.
  - `Sampler`: Native multisample WAV zones (`InstrumentConfig::Sampler { zones }`) with inclusive key and velocity layers (velocity 0–1), deterministic per-group round-robin, per-zone root/tune/gain/constant-power pan, stacked matching layers, and glide/chord parity with `Sample`; missing zones warn and bypass silently.
- **Mix Automation & Routing**: Absolute beat-based `AutomationLane`s (linear/step/smooth curves) for `gain_db`, `pan`, per-bus send amounts, and control-rate smoothed `fx_param` lanes (`cutoff_hz`, `q`, `mix`, `feedback`, `room_size`, `damping`, `drive`, `width`, `gain_db`, `pan`) on tracks, buses, and master; `Track`/`Bus` `mute` & `solo` isolation (with muted sidechain key preservation); `Song.master_output` default submix bus routing; neutral post-FX channel strips with constant-power pan; bus routing DAG with cycle dropping and pre/post-fader send taps.
- **Deterministic Parallel DSP & FX**: Multi-threaded track rendering (`std::thread::scope`), parametric `Eq` (low-shelf/peak/high-shelf bands, up to 8), send/return `buses` for shared reverb/delay/parallel compression, generic IR `Convolve` engine (mono/stereo WAV, auto-resample, FFT partitioned cab/reverb impulse responses), resonant `LowPass` / `HighPass` / `BandPass` biquad filters, beat-synced `FilterSweep`, 2× oversampled `Saturate`/`SoftClip` waveshaping, `Compressor`, 3-band LR4 `MultibandCompressor` with optional true-peak ceiling, stereo-linked 4× lookahead true-peak `Limiter`, optional `tail_trim` silence trimming, optional `master_target_lufs` / `master_target_rms_db` loudness normalization, track-keyed `Sidechain` ducking, `StereoWidth`, tempo-synced ping-pong `Delay`, Schroeder stereo `Reverb`, and `master_fx`.
- **Game & DAW Export**: 16-bit TPDF-dithered PCM, 24-bit PCM, and 32-bit float WAV (`--format 16|24|f32`) with RIFF `smpl` loop chunks, OGG Vorbis with `LOOPSTART`/`LOOPLENGTH` tags (via `ffmpeg`), and equal-length `--stems` export.
- **Closed-Loop Auditory Telemetry**: ITU-R BS.1770-4 `integrated_lufs` / `short_term_max_lufs` / `momentary_max_lufs` / `lra_lu`, 4× oversampled `true_peak_dbtp`, Peak/RMS dBFS, crest factor, stereo correlation, side-to-mid ratio, 32-window Hann FFT spectral energy ratios, time-sliced `sections`, and automated mix `diagnostics`.
- **MCP Server & Inline Recipes**: Built-in stdio server exposing `auralis_init_manifest`, `auralis_lint_manifest`, `auralis_compile_audio`, `auralis_inspect_soundfont`, `auralis_eval_wav`, `auralis_list_recipes`, and `auralis_get_recipe`, plus `prompts` and `resources` serving all 4 `skills/`, `auralis recipes` CLI, and deterministic inline `"recipe"` / `"master_recipe"` macro expansion across CLI & MCP.

## Install

### One-Line Binary + Bundled SoundFont (Linux / macOS)
```bash
curl -fsSL https://raw.githubusercontent.com/Celestrionx/auralis/main/scripts/install.sh | bash
```

### From Source (Cargo)
```bash
cargo install --git https://github.com/Celestrionx/auralis
```
> When running outside the repo root, `auralis` resolves `assets/...` automatically via `AURALIS_SOUNDFONT`, `AURALIS_ASSETS_DIR`, `<exe_dir>/assets`, or `~/.local/share/auralis/assets`.

## MCP Client Setup (Claude / Cursor / Antigravity / OpenCode)
Add to your MCP config (`~/.config/.../mcp.json` or project `.mcp.json`):
```json
{
  "mcpServers": {
    "auralis": {
      "command": "auralis",
      "args": ["serve"]
    }
  }
}
```
Exposes tools (`auralis_init_manifest`, `auralis_lint_manifest`, `auralis_compile_audio`, `auralis_inspect_soundfont`, `auralis_eval_wav`, `auralis_list_recipes`, `auralis_get_recipe`), `prompts`, and `resources` (`auralis://skills/*`).

## Quick Start
```bash
auralis init demo.json --archetype synthwave
auralis lint demo.json --strict
auralis compile demo.json -o output.wav --format 24 --stems
auralis recipes --category mastering
auralis compile examples/showcase_power_metal.json -o power_metal.ogg
auralis eval output.wav
auralis serve
```

## Examples
Explore [examples/](examples/) for multi-genre BGM showcases (`showcase_daw_modern.json`, `showcase_synthwave.json`, `showcase_power_metal.json`, `showcase_lofi_jazzhop.json`, `showcase_edm_future_bass.json`, `showcase_cinematic_ambient.json`, `trap_anthem.json`, `uk_drill_dark.json`) and procedural SFX (`sfx_door_close.json`, `sfx_lightning_thunder.json`, `sfx_laser_shoot.json`).
