pub mod graph;
pub mod mcp;
pub mod model;
pub mod prelint;
pub mod recipes;
pub mod sampler;
pub mod soundfont;
pub mod synth;
pub mod telemetry;

pub use graph::{
    RenderedAudio, WavFormat, compile_song, compile_song_with_stems, compile_stems, export_audio,
    export_audio_with_format, export_ogg, export_wav, export_wav_with_format, parse_wav_format,
    read_wav_loop_points, read_wav_samples, stem_output_path,
};
pub use model::{
    Adsr, AutomationCurve, AutomationLane, AutomationPoint, AutomationTarget, Clip, DrumKitPreset,
    DrumVoice, FilterEnvelope, FilterSweepMode, FmConfig, FxAutomationParam, FxConfig, GlideMode,
    InstrumentConfig, LfoConfig, LoopPoints, MetalNetworkConfig, MultibandBandConfig, NoteEvent,
    Pattern, PitchEnvelope, SampleZone, SendTap, Song, SynthTimbre, TailTrimConfig, Track,
    UnisonConfig, Waveform,
};
pub use prelint::{
    Archetype, AuditSeverity, ManifestAudit, PreLintFinding, analyze_manifest,
    build_archetype_song, parse_archetype,
};
pub use recipes::{
    AudioRecipe, RecipeCategory, expand_manifest_json, expand_manifest_value, get_recipe,
    list_recipes, parse_recipe_category, parse_song_json,
};
pub use soundfont::resolve_asset_path;
pub use telemetry::{
    AudioTelemetry, LoopTelemetry, SectionTelemetry, SpectralEnergy, StemTelemetry, analyze_audio,
    summarize_stem_telemetry,
};
