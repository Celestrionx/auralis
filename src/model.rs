use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutomationCurve {
    #[default]
    Linear,
    Step,
    Smooth,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendTap {
    #[default]
    PostFader,
    PreFader,
}

fn is_post_fader_send(tap: &SendTap) -> bool {
    matches!(tap, SendTap::PostFader)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FxAutomationParam {
    CutoffHz,
    Q,
    Mix,
    Feedback,
    RoomSize,
    Damping,
    Drive,
    Width,
    GainDb,
    Pan,
}

impl FxAutomationParam {
    pub fn as_str(&self) -> &'static str {
        match self {
            FxAutomationParam::CutoffHz => "cutoff_hz",
            FxAutomationParam::Q => "q",
            FxAutomationParam::Mix => "mix",
            FxAutomationParam::Feedback => "feedback",
            FxAutomationParam::RoomSize => "room_size",
            FxAutomationParam::Damping => "damping",
            FxAutomationParam::Drive => "drive",
            FxAutomationParam::Width => "width",
            FxAutomationParam::GainDb => "gain_db",
            FxAutomationParam::Pan => "pan",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AutomationTarget {
    GainDb,
    Pan,
    Send {
        bus: String,
    },
    FxParam {
        fx_index: usize,
        param: FxAutomationParam,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct AutomationPoint {
    pub beat: f32,
    pub value: f32,
    #[serde(default)]
    pub curve: AutomationCurve,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AutomationLane {
    pub target: AutomationTarget,
    #[serde(default)]
    pub points: Vec<AutomationPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Song {
    pub tempo: f32,
    pub time_signature: (u8, u8),
    #[serde(default)]
    pub sample_rate: Option<u32>,
    #[serde(default)]
    pub loop_points: Option<LoopPoints>,
    #[serde(default)]
    pub master_fx: Vec<FxConfig>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub master_gain_db: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub master_pan: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub master_automation: Vec<AutomationLane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_target_lufs: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_target_rms_db: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_trim: Option<TailTrimConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_output: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buses: Vec<Bus>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub patterns: BTreeMap<String, Pattern>,
    pub tracks: Vec<Track>,
}

impl Default for Song {
    fn default() -> Self {
        Self {
            tempo: 120.0,
            time_signature: (4, 4),
            sample_rate: Some(44100),
            loop_points: None,
            master_fx: Vec::new(),
            master_gain_db: 0.0,
            master_pan: 0.0,
            master_automation: Vec::new(),
            master_target_lufs: None,
            master_target_rms_db: None,
            tail_trim: None,
            master_output: None,
            buses: Vec::new(),
            patterns: BTreeMap::new(),
            tracks: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct LoopPoints {
    pub start_beat: f32,
    #[serde(default)]
    pub end_beat: Option<f32>,
}

fn default_tail_trim_threshold_db() -> f32 {
    -50.0
}

fn default_tail_trim_fade_out_ms() -> f32 {
    15.0
}

fn default_tail_trim_keep_ms() -> f32 {
    10.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct TailTrimConfig {
    #[serde(default = "default_tail_trim_threshold_db")]
    pub threshold_db: f32,
    #[serde(default = "default_tail_trim_fade_out_ms")]
    pub fade_out_ms: f32,
    #[serde(default = "default_tail_trim_keep_ms")]
    pub keep_ms: f32,
}

impl Default for TailTrimConfig {
    fn default() -> Self {
        Self {
            threshold_db: default_tail_trim_threshold_db(),
            fade_out_ms: default_tail_trim_fade_out_ms(),
            keep_ms: default_tail_trim_keep_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pattern {
    pub length_beats: f32,
    pub events: Vec<NoteEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Clip {
    pub pattern: String,
    pub start_beats: f32,
    #[serde(default)]
    pub repeat: Option<u32>,
    #[serde(default)]
    pub transpose_semitones: Option<i8>,
    #[serde(default)]
    pub velocity_scale: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: String,
    pub instrument: InstrumentConfig,
    #[serde(default)]
    pub fx: Vec<FxConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pan: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<AutomationLane>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<Send>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<NoteEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bus {
    pub id: String,
    #[serde(default)]
    pub fx: Vec<FxConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<Send>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pan: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<AutomationLane>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Send {
    pub bus: String,
    pub amount: f32,
    #[serde(default, skip_serializing_if = "is_post_fader_send")]
    pub tap: SendTap,
}

fn shift_midi(note: u8, delta: i8) -> u8 {
    (note as i16 + delta as i16).clamp(0, 127) as u8
}

impl Track {
    /// Expands all referenced `clips` from `patterns` and merges them with direct `events`
    /// in deterministic chronological order.
    pub fn resolved_events(&self, patterns: &BTreeMap<String, Pattern>) -> Vec<NoteEvent> {
        let mut out = self.events.clone();

        for clip in &self.clips {
            let Some(pattern) = patterns.get(&clip.pattern) else {
                eprintln!(
                    "Warning: Track '{}' references missing pattern '{}'",
                    self.id, clip.pattern
                );
                continue;
            };

            let repeats = clip.repeat.unwrap_or(1);
            let transpose = clip.transpose_semitones.unwrap_or(0);
            let vel_scale = clip.velocity_scale.unwrap_or(1.0);
            let step_beats = pattern.length_beats.max(0.0);

            for rep in 0..repeats {
                let offset = clip.start_beats + (rep as f32) * step_beats;
                for ev in &pattern.events {
                    let mut resolved = ev.clone();
                    resolved.start_beats += offset;
                    resolved.velocity = (resolved.velocity * vel_scale).clamp(0.0, 1.0);
                    if transpose != 0 {
                        resolved.midi_note = shift_midi(resolved.midi_note, transpose);
                        if let Some(ref mut chord) = resolved.chord_notes {
                            for n in chord.iter_mut() {
                                *n = shift_midi(*n, transpose);
                            }
                        }
                        if let Some(slide) = resolved.slide_to_midi {
                            resolved.slide_to_midi = Some(shift_midi(slide, transpose));
                        }
                    }
                    out.push(resolved);
                }
            }
        }

        out.sort_by(|a, b| a.start_beats.total_cmp(&b.start_beats));
        out
    }
}

fn default_sample_root_midi() -> u8 {
    60
}

fn default_zone_key_min() -> u8 {
    0
}

fn default_zone_key_max() -> u8 {
    127
}

fn default_zone_vel_min() -> f32 {
    0.0
}

fn default_zone_vel_max() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SampleZone {
    pub wav_path: String,
    #[serde(default = "default_sample_root_midi")]
    pub root_midi: u8,
    #[serde(default = "default_zone_key_min")]
    pub key_min: u8,
    #[serde(default = "default_zone_key_max")]
    pub key_max: u8,
    #[serde(default = "default_zone_vel_min")]
    pub vel_min: f32,
    #[serde(default = "default_zone_vel_max")]
    pub vel_max: f32,
    #[serde(default)]
    pub round_robin_group: Option<String>,
    #[serde(default)]
    pub round_robin_index: u32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub tune_cents: f32,
}

impl Default for SampleZone {
    fn default() -> Self {
        Self {
            wav_path: String::new(),
            root_midi: default_sample_root_midi(),
            key_min: default_zone_key_min(),
            key_max: default_zone_key_max(),
            vel_min: default_zone_vel_min(),
            vel_max: default_zone_vel_max(),
            round_robin_group: None,
            round_robin_index: 0,
            gain_db: 0.0,
            pan: 0.0,
            tune_cents: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum InstrumentConfig {
    SoundFont {
        soundfont_path: String,
        #[serde(default)]
        bank: Option<u32>,
        #[serde(default)]
        preset: Option<u32>,
    },
    Sample {
        wav_path: String,
        #[serde(default = "default_sample_root_midi")]
        root_midi: u8,
    },
    Sampler {
        zones: Vec<SampleZone>,
    },
    DrumKit {
        kit: DrumKitPreset,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        voices: BTreeMap<u8, DrumVoice>,
    },
    Synth {
        waveform: Waveform,
        #[serde(default)]
        adsr: Adsr,
        #[serde(default)]
        pitch_env: Option<PitchEnvelope>,
        #[serde(default)]
        unison: Option<UnisonConfig>,
        #[serde(default)]
        lfo: Option<LfoConfig>,
        #[serde(default)]
        fm: Option<FmConfig>,
        #[serde(default)]
        filter_env: Option<FilterEnvelope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timbre: Option<SynthTimbre>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct SynthTimbre {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sub_osc_mix: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub noise_mix: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub transient_click: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pwm_duty: Option<f32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DrumKitPreset {
    #[default]
    PunchyModern,
    #[serde(rename = "analog_808")]
    Analog808,
    LofiDusty,
    FmMetal,
}

fn default_metal_mix() -> f32 {
    0.75
}

fn default_metal_base_freq_hz() -> f32 {
    340.0
}

fn default_metal_decay_sec() -> f32 {
    0.18
}

fn default_metal_mod_index() -> f32 {
    2.4
}

fn default_metal_inharmonicity() -> f32 {
    1.0
}

fn default_metal_burst_count() -> u8 {
    1
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct MetalNetworkConfig {
    #[serde(default = "default_metal_mix")]
    pub mix: f32,
    #[serde(default = "default_metal_base_freq_hz")]
    pub base_freq_hz: f32,
    #[serde(default = "default_metal_decay_sec")]
    pub decay_sec: f32,
    #[serde(default = "default_metal_mod_index")]
    pub mod_index: f32,
    #[serde(default = "default_metal_inharmonicity")]
    pub inharmonicity: f32,
    #[serde(default = "default_metal_burst_count")]
    pub burst_count: u8,
}

impl Default for MetalNetworkConfig {
    fn default() -> Self {
        Self {
            mix: default_metal_mix(),
            base_freq_hz: default_metal_base_freq_hz(),
            decay_sec: default_metal_decay_sec(),
            mod_index: default_metal_mod_index(),
            inharmonicity: default_metal_inharmonicity(),
            burst_count: default_metal_burst_count(),
        }
    }
}

fn default_drum_body_waveform() -> Waveform {
    Waveform::Sine
}

fn default_drum_body_freq_hz() -> f32 {
    55.0
}

fn default_drum_pitch_decay_sec() -> f32 {
    0.04
}

fn default_drum_body_decay_sec() -> f32 {
    0.25
}

fn default_drum_noise_cutoff_hz() -> f32 {
    2400.0
}

fn default_drum_noise_q() -> f32 {
    1.0
}

fn default_drum_noise_decay_sec() -> f32 {
    0.12
}

fn default_drum_drive() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DrumVoice {
    #[serde(default = "default_drum_body_waveform")]
    pub body_waveform: Waveform,
    #[serde(default = "default_drum_body_freq_hz")]
    pub body_freq_hz: f32,
    #[serde(default)]
    pub pitch_drop_semitones: f32,
    #[serde(default = "default_drum_pitch_decay_sec")]
    pub pitch_decay_sec: f32,
    #[serde(default = "default_drum_body_decay_sec")]
    pub body_decay_sec: f32,
    #[serde(default)]
    pub noise_mix: f32,
    #[serde(default = "default_drum_noise_cutoff_hz")]
    pub noise_cutoff_hz: f32,
    #[serde(default = "default_drum_noise_q")]
    pub noise_q: f32,
    #[serde(default = "default_drum_noise_decay_sec")]
    pub noise_decay_sec: f32,
    #[serde(default)]
    pub click_amount: f32,
    #[serde(default = "default_drum_drive")]
    pub drive: f32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choke_group: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metal: Option<MetalNetworkConfig>,
}

impl Default for DrumVoice {
    fn default() -> Self {
        Self {
            body_waveform: default_drum_body_waveform(),
            body_freq_hz: default_drum_body_freq_hz(),
            pitch_drop_semitones: 0.0,
            pitch_decay_sec: default_drum_pitch_decay_sec(),
            body_decay_sec: default_drum_body_decay_sec(),
            noise_mix: 0.0,
            noise_cutoff_hz: default_drum_noise_cutoff_hz(),
            noise_q: default_drum_noise_q(),
            noise_decay_sec: default_drum_noise_decay_sec(),
            click_amount: 0.0,
            drive: default_drum_drive(),
            gain_db: 0.0,
            pan: 0.0,
            choke_group: None,
            metal: None,
        }
    }
}

fn default_filter_q() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FilterEnvelope {
    pub start_cutoff_hz: f32,
    pub end_cutoff_hz: f32,
    pub decay_sec: f32,
    #[serde(default = "default_filter_q")]
    pub q: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum FilterSweepMode {
    #[default]
    LowPass,
    HighPass,
    BandPass,
}

fn default_unison_stereo_spread() -> f32 {
    0.85
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct UnisonConfig {
    pub voices: u8,
    pub detune_cents: f32,
    #[serde(default = "default_unison_stereo_spread")]
    pub stereo_spread: f32,
}

impl Default for UnisonConfig {
    fn default() -> Self {
        Self {
            voices: 1,
            detune_cents: 0.0,
            stereo_spread: default_unison_stereo_spread(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LfoConfig {
    pub rate_hz: f32,
    pub depth_semitones: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FmConfig {
    pub mod_ratio: f32,
    pub mod_index: f32,
}

impl InstrumentConfig {
    pub fn is_soundfont(&self) -> bool {
        matches!(self, InstrumentConfig::SoundFont { .. })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct PitchEnvelope {
    pub drop_semitones: f32,
    pub decay_sec: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Waveform {
    Sine,
    Square,
    Sawtooth,
    Triangle,
    Noise,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Adsr {
    pub attack_sec: f32,
    pub decay_sec: f32,
    pub sustain_level: f32,
    pub release_sec: f32,
}

impl Default for Adsr {
    fn default() -> Self {
        Self {
            attack_sec: 0.01,
            decay_sec: 0.1,
            sustain_level: 0.7,
            release_sec: 0.1,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlideMode {
    #[default]
    Onset,
    Tail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteEvent {
    pub start_beats: f32,
    pub duration_beats: f32,
    #[serde(default)]
    pub midi_note: u8,
    #[serde(default)]
    pub chord_notes: Option<Vec<u8>>,
    #[serde(default = "default_velocity")]
    pub velocity: f32,
    #[serde(default)]
    pub slide_to_midi: Option<u8>,
    #[serde(default)]
    pub glide_beats: Option<f32>,
    #[serde(default)]
    pub glide_mode: GlideMode,
    #[serde(default)]
    pub sustain: Option<bool>,
}

impl Default for NoteEvent {
    fn default() -> Self {
        Self {
            start_beats: 0.0,
            duration_beats: 1.0,
            midi_note: 60,
            chord_notes: None,
            velocity: default_velocity(),
            slide_to_midi: None,
            glide_beats: None,
            glide_mode: GlideMode::default(),
            sustain: None,
        }
    }
}

fn default_velocity() -> f32 {
    0.8
}

impl NoteEvent {
    pub fn notes(&self) -> Vec<u8> {
        if let Some(ref list) = self.chord_notes {
            list.clone()
        } else {
            vec![self.midi_note]
        }
    }

    pub fn frequency_hz_for_note(midi: u8) -> f32 {
        440.0 * 2.0_f32.powf((midi as f32 - 69.0) / 12.0)
    }

    pub fn frequency_hz(&self) -> f32 {
        Self::frequency_hz_for_note(self.midi_note)
    }
}

fn default_sidechain_threshold_db() -> f32 {
    -24.0
}

fn default_sidechain_attack_sec() -> f32 {
    0.005
}

fn default_sidechain_release_sec() -> f32 {
    0.15
}

fn default_eq_band_q() -> f32 {
    0.707_106_77
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EqBandKind {
    LowShelf,
    Peak,
    HighShelf,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct EqBand {
    #[serde(rename = "type")]
    pub kind: EqBandKind,
    pub freq_hz: f32,
    pub gain_db: f32,
    #[serde(default = "default_eq_band_q")]
    pub q: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FxConfig {
    Eq {
        #[serde(default)]
        bands: Vec<EqBand>,
    },
    Gain {
        gain_db: f32,
    },
    LowPass {
        cutoff_hz: f32,
        #[serde(default)]
        q: Option<f32>,
    },
    HighPass {
        cutoff_hz: f32,
        #[serde(default)]
        q: Option<f32>,
    },
    Pan {
        pan: f32,
    },
    Saturate {
        drive: f32,
    },
    SoftClip,
    Convolve {
        ir_path: String,
        mix: f32,
        #[serde(default)]
        gain_db: f32,
    },
    Delay {
        delay_beats: f32,
        feedback: f32,
        mix: f32,
    },
    Reverb {
        room_size: f32,
        damping: f32,
        mix: f32,
    },
    Sidechain {
        source_track: String,
        amount: f32,
        #[serde(default = "default_sidechain_threshold_db")]
        threshold_db: f32,
        #[serde(default = "default_sidechain_attack_sec")]
        attack_sec: f32,
        #[serde(default = "default_sidechain_release_sec")]
        release_sec: f32,
    },
    Compressor {
        threshold_db: f32,
        ratio: f32,
        attack_sec: f32,
        release_sec: f32,
        #[serde(default)]
        makeup_db: f32,
    },
    StereoWidth {
        width: f32,
    },
    BandPass {
        cutoff_hz: f32,
        #[serde(default = "default_filter_q")]
        q: f32,
    },
    FilterSweep {
        start_hz: f32,
        end_hz: f32,
        start_beat: f32,
        end_beat: f32,
        #[serde(default = "default_filter_q")]
        q: f32,
        #[serde(default)]
        mode: FilterSweepMode,
    },
    Limiter {
        #[serde(default = "default_limiter_ceiling_dbtp")]
        ceiling_dbtp: f32,
        #[serde(default = "default_limiter_release_sec")]
        release_sec: f32,
        #[serde(default = "default_limiter_lookahead_ms")]
        lookahead_ms: f32,
        #[serde(default)]
        gain_db: f32,
    },
    #[serde(rename = "multiband_compressor")]
    MultibandCompressor {
        #[serde(default = "default_mb_low_hz")]
        low_crossover_hz: f32,
        #[serde(default = "default_mb_high_hz")]
        high_crossover_hz: f32,
        #[serde(default)]
        low: MultibandBandConfig,
        #[serde(default)]
        mid: MultibandBandConfig,
        #[serde(default)]
        high: MultibandBandConfig,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ceiling_dbtp: Option<f32>,
    },
}

fn default_mb_low_hz() -> f32 {
    180.0
}

fn default_mb_high_hz() -> f32 {
    2500.0
}

fn default_mb_threshold_db() -> f32 {
    -18.0
}

fn default_mb_ratio() -> f32 {
    2.5
}

fn default_mb_attack_sec() -> f32 {
    0.015
}

fn default_mb_release_sec() -> f32 {
    0.14
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct MultibandBandConfig {
    #[serde(default = "default_mb_threshold_db")]
    pub threshold_db: f32,
    #[serde(default = "default_mb_ratio")]
    pub ratio: f32,
    #[serde(default = "default_mb_attack_sec")]
    pub attack_sec: f32,
    #[serde(default = "default_mb_release_sec")]
    pub release_sec: f32,
    #[serde(default)]
    pub makeup_db: f32,
}

impl Default for MultibandBandConfig {
    fn default() -> Self {
        Self {
            threshold_db: default_mb_threshold_db(),
            ratio: default_mb_ratio(),
            attack_sec: default_mb_attack_sec(),
            release_sec: default_mb_release_sec(),
            makeup_db: 0.0,
        }
    }
}

impl FxConfig {
    /// Returns true if `param` can be automated smoothly on this FX stage.
    pub fn supports_automation_param(&self, param: FxAutomationParam) -> bool {
        match self {
            FxConfig::Gain { .. } => param == FxAutomationParam::GainDb,
            FxConfig::Pan { .. } => param == FxAutomationParam::Pan,
            FxConfig::LowPass { .. } | FxConfig::HighPass { .. } | FxConfig::BandPass { .. } => {
                matches!(param, FxAutomationParam::CutoffHz | FxAutomationParam::Q)
            }
            FxConfig::Saturate { .. } => param == FxAutomationParam::Drive,
            FxConfig::Convolve { .. } => {
                matches!(param, FxAutomationParam::Mix | FxAutomationParam::GainDb)
            }
            FxConfig::Delay { .. } => {
                matches!(param, FxAutomationParam::Mix | FxAutomationParam::Feedback)
            }
            FxConfig::Reverb { .. } => matches!(
                param,
                FxAutomationParam::Mix | FxAutomationParam::RoomSize | FxAutomationParam::Damping
            ),
            FxConfig::Sidechain { .. } => param == FxAutomationParam::Mix,
            FxConfig::StereoWidth { .. } => param == FxAutomationParam::Width,
            FxConfig::Eq { .. }
            | FxConfig::SoftClip
            | FxConfig::Compressor { .. }
            | FxConfig::FilterSweep { .. }
            | FxConfig::Limiter { .. }
            | FxConfig::MultibandCompressor { .. } => false,
        }
    }
}

fn default_limiter_ceiling_dbtp() -> f32 {
    -1.0
}

fn default_limiter_release_sec() -> f32 {
    0.1
}

fn default_limiter_lookahead_ms() -> f32 {
    5.0
}
