# DESIGN.md — Auralis System Architecture

## 1. System Philosophy
Auralis is a headless audio graph compiler and auditory telemetry engine designed for autonomous agents. It treats audio composition as code: a declarative manifest is compiled into an audio buffer, which is analyzed and returned with structured acoustic telemetry.

## 2. Component Topology
```text
[Declarative Manifest (JSON)]
           │
           ▼
     [model.rs] (Song, Tracks, Buses, AutomationLanes, Clips, Notes, FX)
           │
           ▼
     [prelint.rs] (Static <1ms Mix & Routing Audit + Archetypes)
           │
           ▼
     [graph.rs] (Parallel Track Render, Bus DAG, EQ/Convolve/Limiter, WAV/OGG)
           │
     ┌─────┴───────────────┬──────────────────┬──────────────────┐
     ▼                     ▼                  ▼                  ▼
[synth.rs]            [sampler.rs]       [soundfont.rs]     [telemetry.rs]
(PolyBLEP, Timbre,    (WAV/Zones/RR)     (SF2 + CC64/Bend)  (BS.1770-4 LUFS/LRA,
 DrumKit + Choke)                                            4x dBTP, FFT, Clash)
```

Also includes `recipes.rs` (curated composable JSON presets) and `mcp.rs` (stdio MCP server).

## 3. Core Invariants
1. **Deterministic Execution**: Same manifest + same parameters = identical PCM samples (including deterministic TPDF 16-bit dither) and identical telemetry metrics.
2. **Zero Audio Driver Requirement**: Compiles offline directly to RAM buffers and files (`16`-bit TPDF WAV, `24`-bit PCM WAV, `32`-bit float WAV, `OGG`); does not require soundcards, ALSA/PulseAudio/JACK, or real-time audio clocks.
3. **Closed-Loop Auditory Telemetry**: Every compilation produces quantitative BS.1770-4 loudness (`integrated_lufs`, `lra_lu`), 4× `true_peak_dbtp`, Peak/RMS, and FFT spectral telemetry enabling LLM self-correction.
4. **Separation of Model and DSP**: The manifest model (`model.rs`) has no audio DSP logic or file I/O dependencies.

## 4. Non-Goals
- **Visual GUI / Timeline**: Auralis will never implement a graphical timeline, mixer faders, or skeuomorphic knobs.
- **Real-Time Live DAW**: Not designed for low-latency live stage performance; optimized for ultra-fast offline batch compilation.
- **Proprietary Formats**: No opaque binary project formats; pure JSON/YAML.
