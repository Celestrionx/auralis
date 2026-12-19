use auralis::graph::{
    RenderedAudio, WavFormat, compile_song, compile_song_with_stems, compile_stems, export_audio,
    export_wav, export_wav_with_format, keytracked_filter_envelope, parse_wav_format,
    read_wav_loop_points, read_wav_samples, saturate_buffer_oversampled,
};
use auralis::mcp::handle_mcp_request;
use auralis::model::{
    Adsr, AutomationCurve, AutomationLane, AutomationPoint, AutomationTarget, Bus, Clip,
    DrumKitPreset, DrumVoice, EqBand, EqBandKind, FilterEnvelope, FilterSweepMode, FmConfig,
    FxAutomationParam, FxConfig, GlideMode, InstrumentConfig, LfoConfig, LoopPoints,
    MultibandBandConfig, NoteEvent, Pattern, PitchEnvelope, SampleZone, Send, SendTap, Song,
    SynthTimbre, TailTrimConfig, Track, UnisonConfig, Waveform,
};
use auralis::prelint::{Archetype, analyze_manifest, build_archetype_song, parse_archetype};
use auralis::recipes::{
    RecipeCategory, expand_manifest_json, get_recipe, list_recipes, parse_song_json,
};
use auralis::resolve_asset_path;
use auralis::sampler::cubic_interpolate;
use auralis::synth::{DeterministicNoise, calculate_envelope, generate_sample};
use auralis::telemetry::{analyze_audio, summarize_stem_telemetry};
use hound::{SampleFormat, WavSpec, WavWriter};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::f32::consts::PI;

#[test]
fn test_manifest_roundtrip() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 140.0,
        time_signature: (3, 4),
        sample_rate: Some(48000),
        loop_points: Some(LoopPoints {
            start_beat: 1.0,
            end_beat: Some(7.0),
        }),
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "drum_track".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Noise,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: Some(PitchEnvelope {
                    drop_semitones: 24.0,
                    decay_sec: 0.05,
                }),
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![
                FxConfig::Gain { gain_db: -3.0 },
                FxConfig::Pan { pan: -0.5 },
                FxConfig::HighPass {
                    cutoff_hz: 800.0,
                    q: None,
                },
            ],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                chord_notes: Some(vec![60, 64, 67]),
                velocity: 0.8,
                ..Default::default()
            }],
        }],
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let deserialized: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, deserialized);
}

#[test]
fn test_soundfont_manifest_roundtrip_and_fallback() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "piano_track".to_string(),
            instrument: InstrumentConfig::SoundFont {
                soundfont_path: "assets/non_existent.sf2".to_string(),
                bank: Some(0),
                preset: Some(0),
            },
            fx: vec![FxConfig::Gain { gain_db: -2.0 }],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                velocity: 0.8,
                ..Default::default()
            }],
        }],
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let deserialized: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, deserialized);

    let rendered = compile_song(&song);
    assert_eq!(rendered.channels, 2);
    assert!(!rendered.samples.is_empty());
}

#[test]
fn test_real_soundfont_synthesis() {
    let sf2_path = "assets/soundfonts/TimGM6mb.sf2";
    if !std::path::Path::new(sf2_path).exists() {
        return;
    }

    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 100.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "grand_piano".to_string(),
            instrument: InstrumentConfig::SoundFont {
                soundfont_path: sf2_path.to_string(),
                bank: Some(0),
                preset: Some(0), // Acoustic Grand Piano
            },
            fx: vec![FxConfig::Gain { gain_db: -3.0 }],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 2.0,
                midi_note: 60,
                chord_notes: Some(vec![60, 64, 67]), // C Major triad
                velocity: 0.8,
                ..Default::default()
            }],
        }],
    };

    let rendered = compile_song(&song);
    assert_eq!(rendered.channels, 2);
    assert!(!rendered.samples.is_empty());

    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert!(telemetry.peak_amplitude > 0.01);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_percussion_synthesis() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "kick".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr {
                        attack_sec: 0.002,
                        decay_sec: 0.12,
                        sustain_level: 0.0,
                        release_sec: 0.03,
                    },
                    timbre: None,
                    pitch_env: Some(PitchEnvelope {
                        drop_semitones: 36.0,
                        decay_sec: 0.04,
                    }),
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 0.5,
                    midi_note: 36,
                    velocity: 0.9,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "snare".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Noise,
                    adsr: Adsr {
                        attack_sec: 0.001,
                        decay_sec: 0.15,
                        sustain_level: 0.0,
                        release_sec: 0.02,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::HighPass {
                    cutoff_hz: 1000.0,
                    q: None,
                }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 1.0,
                    duration_beats: 0.5,
                    midi_note: 60,
                    velocity: 0.7,
                    ..Default::default()
                }],
            },
        ],
    };

    let rendered = compile_song(&song);
    assert_eq!(rendered.channels, 2);
    assert!(!rendered.samples.is_empty());

    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert!(telemetry.peak_amplitude > 0.0);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_stereo_panning_and_chords() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "left_chords".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Triangle,
                    adsr: Adsr {
                        attack_sec: 0.05,
                        decay_sec: 0.2,
                        sustain_level: 0.7,
                        release_sec: 0.2,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: -0.8 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 2.0,
                    midi_note: 60,
                    chord_notes: Some(vec![60, 64, 67, 71]), // Cmaj7
                    velocity: 0.7,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "right_lead".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: 0.8 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.5,
                    duration_beats: 1.0,
                    midi_note: 72,
                    velocity: 0.6,
                    ..Default::default()
                }],
            },
        ],
    };

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert_eq!(telemetry.channels, 2);
    assert!(telemetry.stereo_correlation.is_some());
    assert!(telemetry.stereo_correlation.unwrap() < 0.99);

    let tmp_path = std::env::temp_dir().join("auralis_stereo_test.wav");
    export_wav(&rendered, &tmp_path).expect("Export failed");
    let reader = hound::WavReader::open(&tmp_path).expect("Open failed");
    assert_eq!(reader.spec().channels, 2);
    let _ = std::fs::remove_file(tmp_path);
}

#[test]
fn test_seamless_loop_metadata_export_and_read() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: Some(LoopPoints {
            start_beat: 4.0,      // 2.0 seconds = 88200 samples
            end_beat: Some(12.0), // 6.0 seconds = 264600 samples
        }),
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "ambient_loop".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 16.0,
                midi_note: 60,
                velocity: 0.7,
                ..Default::default()
            }],
        }],
    };

    let rendered = compile_song(&song);
    assert_eq!(rendered.loop_samples, Some((88200, 264600)));

    let tmp_path = std::env::temp_dir().join("auralis_loop_test.wav");
    export_wav(&rendered, &tmp_path).expect("Export failed");

    // Verify RIFF 'smpl' chunk reader parses exact loop markers
    let read_loops = read_wav_loop_points(&tmp_path);
    assert_eq!(read_loops, Some((88200, 264600)));

    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert!(telemetry.loop_telemetry.is_some());
    let lt = telemetry.loop_telemetry.unwrap();
    assert_eq!(lt.start_sample, 88200);
    assert_eq!(lt.end_sample, 264600);
    assert!((lt.start_seconds - 2.0).abs() < 1e-4);
    assert!((lt.end_seconds - 6.0).abs() < 1e-4);
    assert!((lt.loop_duration_seconds - 4.0).abs() < 1e-4);

    let _ = std::fs::remove_file(tmp_path);
}

#[test]
fn test_portamento_glide_and_phase_continuity() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "glide_bass".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.01,
                    decay_sec: 0.1,
                    sustain_level: 0.8,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 36,
                slide_to_midi: Some(48),
                glide_beats: Some(0.5),
                velocity: 0.85,
                ..Default::default()
            }],
        }],
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let deserialized: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, deserialized);

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.peak_amplitude > 0.3);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_resonant_biquad_saturation_and_master_softclip() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: vec![FxConfig::SoftClip],
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "hot_synth".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sawtooth,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![
                FxConfig::LowPass {
                    cutoff_hz: 1200.0,
                    q: Some(3.5),
                },
                FxConfig::Saturate { drive: 3.0 },
                FxConfig::Gain { gain_db: 6.0 },
            ],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 48,
                chord_notes: Some(vec![48, 55, 60]),
                velocity: 1.0,
                ..Default::default()
            }],
        }],
    };

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.peak_amplitude > 0.7);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_tempo_delay_and_schroeder_reverb_spatial() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "ambient_bell".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Triangle,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.1,
                    sustain_level: 0.0,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![
                FxConfig::Delay {
                    delay_beats: 0.5,
                    feedback: 0.45,
                    mix: 0.35,
                },
                FxConfig::Reverb {
                    room_size: 0.75,
                    damping: 0.4,
                    mix: 0.35,
                },
            ],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 0.5,
                midi_note: 72,
                velocity: 0.8,
                ..Default::default()
            }],
        }],
    };

    let rendered = compile_song(&song);
    // Tail should exceed dry duration (0.25s + 0.05s = 0.3s) due to spatial FX tail
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.duration_seconds > 1.0);
    assert!(telemetry.stereo_correlation.unwrap() < 0.99);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_multi_window_spectral_telemetry_past_intro() {
    // Silent first second, then bright 6 kHz tone later in the track
    let sr = 44100;
    let mut samples = vec![0.0_f32; sr * 2 * 2]; // 2 seconds stereo
    for (i, slot) in samples.iter_mut().enumerate().skip(sr * 2) {
        let frame = (i - sr * 2) / 2;
        let t = frame as f32 / sr as f32;
        *slot = (2.0 * std::f32::consts::PI * 6000.0 * t).sin() * 0.5;
    }

    let telemetry = analyze_audio(&samples, sr as u32, 2, None);
    assert!(telemetry.spectral_bands.high_ratio > 0.7);
    assert!(telemetry.spectral_bands.sub_bass_ratio < 0.15);
}

#[test]
fn test_pattern_clip_bit_identical_pcm_parity() {
    let base_events = vec![
        NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 36,
            velocity: 0.9,
            ..Default::default()
        },
        NoteEvent {
            start_beats: 1.0,
            duration_beats: 0.5,
            midi_note: 43,
            slide_to_midi: Some(48),
            glide_beats: Some(0.25),
            velocity: 0.8,
            ..Default::default()
        },
    ];

    let mut flat_events = Vec::new();
    for rep in 0..4 {
        for ev in &base_events {
            let mut copy = ev.clone();
            copy.start_beats += rep as f32 * 2.0;
            flat_events.push(copy);
        }
    }

    let instrument = InstrumentConfig::Synth {
        waveform: Waveform::Sine,
        adsr: Adsr::default(),
        pitch_env: None,
        unison: None,
        lfo: None,
        fm: None,
        filter_env: None,
        timbre: None,
    };

    let flat_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 130.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "bass".to_string(),
            instrument: instrument.clone(),
            fx: vec![],
            clips: Vec::new(),
            events: flat_events,
        }],
        ..Default::default()
    };

    let mut patterns = BTreeMap::new();
    patterns.insert(
        "bass_cell".to_string(),
        Pattern {
            length_beats: 2.0,
            events: base_events,
        },
    );

    let pattern_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 130.0,
        patterns,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "bass".to_string(),
            instrument,
            fx: vec![],
            clips: vec![Clip {
                pattern: "bass_cell".to_string(),
                start_beats: 0.0,
                repeat: Some(4),
                transpose_semitones: None,
                velocity_scale: None,
            }],
            events: Vec::new(),
        }],
        ..Default::default()
    };

    let flat_audio = compile_song(&flat_song);
    let pat_audio = compile_song(&pattern_song);
    assert_eq!(flat_audio.samples, pat_audio.samples);
}

#[test]
fn test_pattern_clip_transpose_velocity_and_roundtrip() {
    let mut patterns = BTreeMap::new();
    patterns.insert(
        "triad_riff".to_string(),
        Pattern {
            length_beats: 4.0,
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 48,
                chord_notes: Some(vec![48, 52, 55]),
                slide_to_midi: Some(60),
                glide_beats: Some(0.5),
                velocity: 0.8,
                ..Default::default()
            }],
        },
    );

    let track = Track {
        output: None,
        mute: false,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        automation: Vec::new(),
        sends: Vec::new(),
        id: "lead".to_string(),
        instrument: InstrumentConfig::Synth {
            waveform: Waveform::Triangle,
            adsr: Adsr::default(),
            timbre: None,
            pitch_env: None,
            unison: None,
            lfo: None,
            fm: None,
            filter_env: None,
        },
        fx: vec![],
        clips: vec![Clip {
            pattern: "triad_riff".to_string(),
            start_beats: 2.0,
            repeat: Some(2),
            transpose_semitones: Some(12),
            velocity_scale: Some(0.5),
        }],
        events: Vec::new(),
    };

    let resolved = track.resolved_events(&patterns);
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].start_beats, 2.0);
    assert_eq!(resolved[1].start_beats, 6.0);
    assert_eq!(resolved[0].midi_note, 60);
    assert_eq!(resolved[0].chord_notes, Some(vec![60, 64, 67]));
    assert_eq!(resolved[0].slide_to_midi, Some(72));
    assert!((resolved[0].velocity - 0.4).abs() < 1e-6);

    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        patterns,
        tracks: vec![track],
        ..Default::default()
    };
    let json = serde_json::to_string(&song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&json).expect("Deserialize failed");
    assert_eq!(song, decoded);
}

#[test]
fn test_pattern_missing_graceful_fallback() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "broken_ref".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: vec![Clip {
                pattern: "does_not_exist".to_string(),
                start_beats: 0.0,
                repeat: Some(2),
                transpose_semitones: None,
                velocity_scale: None,
            }],
            events: Vec::new(),
        }],
        ..Default::default()
    };

    let rendered = compile_song(&song);
    assert!(!rendered.samples.is_empty());
}

#[test]
fn test_mcp_tools_list_inspect_soundfont_and_eval_wav() {
    let list_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list"
    }));
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"auralis_init_manifest"));
    assert!(names.contains(&"auralis_compile_audio"));
    assert!(names.contains(&"auralis_inspect_soundfont"));
    assert!(names.contains(&"auralis_eval_wav"));

    // Error handling on missing files
    let missing_sf = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "auralis_inspect_soundfont",
            "arguments": { "soundfont_path": "assets/missing.sf2" }
        }
    }));
    assert_eq!(missing_sf["result"]["isError"], json!(true));

    let missing_wav = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "auralis_eval_wav",
            "arguments": { "wav_path": "missing_audio.wav" }
        }
    }));
    assert_eq!(missing_wav["result"]["isError"], json!(true));

    // Real SoundFont preset discovery (if bundled TimGM6mb.sf2 exists)
    let sf2_path = "assets/soundfonts/TimGM6mb.sf2";
    if std::path::Path::new(sf2_path).exists() {
        let sf_resp = handle_mcp_request(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "auralis_inspect_soundfont",
                "arguments": { "soundfont_path": sf2_path, "bank": 128 }
            }
        }));
        assert!(sf_resp["result"]["isError"].is_null());
        let text = sf_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("sf json text");
        let parsed: Value = serde_json::from_str(text).expect("valid json");
        let presets = parsed["presets"].as_array().expect("presets array");
        assert!(
            presets
                .iter()
                .any(|p| p["bank"] == 128 && p["preset"] == 25)
        );
    }

    // Compile + evaluate WAV via MCP
    let tmp_wav = std::env::temp_dir().join("auralis_mcp_eval_test.wav");
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        loop_points: Some(LoopPoints {
            start_beat: 0.0,
            end_beat: Some(2.0),
        }),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "tone".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 2.0,
                midi_note: 69,
                velocity: 0.7,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let compile_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "auralis_compile_audio",
            "arguments": {
                "manifest_json": serde_json::to_string(&song).unwrap(),
                "output_wav_path": tmp_wav.to_string_lossy()
            }
        }
    }));
    assert!(compile_resp["result"]["isError"].is_null());

    let eval_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "auralis_eval_wav",
            "arguments": { "wav_path": tmp_wav.to_string_lossy() }
        }
    }));
    assert!(eval_resp["result"]["isError"].is_null());
    let eval_text = eval_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("eval json text");
    let telemetry: Value = serde_json::from_str(eval_text).expect("valid telemetry json");
    assert!(telemetry["peak_amplitude"].as_f64().unwrap() > 0.1);
    assert!(telemetry["loop_telemetry"].is_object());

    let _ = std::fs::remove_file(tmp_wav);
}

#[test]
fn test_sidechain_ducking_attenuation() {
    let pad_track = Track {
        output: None,
        mute: false,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        automation: Vec::new(),
        sends: Vec::new(),
        id: "pad".to_string(),
        instrument: InstrumentConfig::Synth {
            waveform: Waveform::Sine,
            adsr: Adsr {
                attack_sec: 0.005,
                decay_sec: 0.05,
                sustain_level: 0.9,
                release_sec: 0.05,
            },
            timbre: None,
            pitch_env: None,
            unison: None,
            lfo: None,
            fm: None,
            filter_env: None,
        },
        fx: vec![FxConfig::Sidechain {
            source_track: "kick".to_string(),
            amount: 0.9,
            threshold_db: -24.0,
            attack_sec: 0.002,
            release_sec: 0.10,
        }],
        clips: Vec::new(),
        events: vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 2.0,
            midi_note: 60,
            velocity: 0.8,
            ..Default::default()
        }],
    };

    let mut dry_pad = pad_track.clone();
    dry_pad.fx.clear();

    let kick_track = Track {
        output: None,
        mute: false,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        automation: Vec::new(),
        sends: Vec::new(),
        id: "kick".to_string(),
        instrument: InstrumentConfig::Synth {
            waveform: Waveform::Sine,
            adsr: Adsr {
                attack_sec: 0.001,
                decay_sec: 0.15,
                sustain_level: 0.0,
                release_sec: 0.02,
            },
            timbre: None,
            pitch_env: None,
            unison: None,
            lfo: None,
            fm: None,
            filter_env: None,
        },
        fx: vec![FxConfig::Gain { gain_db: -40.0 }], // silent in mix, raw trigger still active!
        clips: Vec::new(),
        events: vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 36,
            velocity: 1.0,
            ..Default::default()
        }],
    };

    let dry_audio = compile_song(&Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![dry_pad],
        ..Default::default()
    });
    let ducked_audio = compile_song(&Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![kick_track, pad_track],
        ..Default::default()
    });

    // During kick transient (first 150ms), ducked RMS must be noticeably lower than dry RMS
    let window = (44100.0 * 0.15) as usize * 2;
    let dry_rms: f32 = (dry_audio.samples[..window]
        .iter()
        .map(|s| s * s)
        .sum::<f32>()
        / window as f32)
        .sqrt();
    let ducked_rms: f32 = (ducked_audio.samples[..window]
        .iter()
        .map(|s| s * s)
        .sum::<f32>()
        / window as f32)
        .sqrt();
    assert!(ducked_rms < dry_rms * 0.6);

    // Deterministic parallel compile check
    let ducked_again = compile_song(&Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "kick".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr {
                        attack_sec: 0.001,
                        decay_sec: 0.15,
                        sustain_level: 0.0,
                        release_sec: 0.02,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Gain { gain_db: -40.0 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 0.5,
                    midi_note: 36,
                    velocity: 1.0,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "pad".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr {
                        attack_sec: 0.005,
                        decay_sec: 0.05,
                        sustain_level: 0.9,
                        release_sec: 0.05,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Sidechain {
                    source_track: "kick".to_string(),
                    amount: 0.9,
                    threshold_db: -24.0,
                    attack_sec: 0.002,
                    release_sec: 0.10,
                }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 2.0,
                    midi_note: 60,
                    velocity: 0.8,
                    ..Default::default()
                }],
            },
        ],
        ..Default::default()
    });
    assert_eq!(ducked_audio.samples, ducked_again.samples);
}

#[test]
fn test_compressor_and_stereo_width_mid_side() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "left_tone".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: -0.9 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 1.0,
                    midi_note: 60,
                    velocity: 0.9,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "right_tone".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Triangle,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: 0.9 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 1.0,
                    midi_note: 67,
                    velocity: 0.9,
                    ..Default::default()
                }],
            },
        ],
        master_fx: vec![
            FxConfig::Compressor {
                threshold_db: -18.0,
                ratio: 4.0,
                attack_sec: 0.003,
                release_sec: 0.08,
                makeup_db: 0.0,
            },
            FxConfig::StereoWidth { width: 0.0 }, // Collapse to mono
        ],
        ..Default::default()
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, decoded);

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.stereo_correlation.unwrap() > 0.999);
    assert!(telemetry.peak_amplitude < 0.75);
}

#[test]
fn test_section_telemetry_crest_factor_and_diagnostics() {
    let sr = 44100;
    let total_frames = sr * 2; // 2.0 seconds -> 4 sections of 0.5s each
    let mut samples = vec![0.0_f32; total_frames * 2];

    // Section 0..1 (first 1.0s): quiet 80 Hz sub-bass (-28 dBFS)
    // Section 2..3 (last 1.0s): loud 80 Hz sub-bass (-3 dBFS) -> triggers SUB_BASS_DOMINANT, DULL_HIGH_END, HIGH_SECTION_VARIANCE
    for frame in 0..total_frames {
        let t = frame as f32 / sr as f32;
        let amp = if frame < sr { 0.04 } else { 0.70 };
        let val = (2.0 * std::f32::consts::PI * 80.0 * t).sin() * amp;
        samples[frame * 2] = val;
        samples[frame * 2 + 1] = val;
    }

    let telemetry = analyze_audio(&samples, sr as u32, 2, None);
    assert_eq!(telemetry.sections.len(), 4);
    assert!(telemetry.crest_factor_db > 2.0);
    assert!(telemetry.side_to_mid_ratio.unwrap() < 0.001);
    assert!(
        telemetry
            .diagnostics
            .contains(&"SUB_BASS_DOMINANT".to_string())
    );
    assert!(telemetry.diagnostics.contains(&"DULL_HIGH_END".to_string()));
    assert!(
        telemetry
            .diagnostics
            .contains(&"HIGH_SECTION_VARIANCE".to_string())
    );
    assert!(telemetry.sections[3].rms_dbfs > telemetry.sections[0].rms_dbfs + 18.0);

    // Warm dark acoustic-like balance (0.01 <= high_ratio < 0.05) should not false-positive DULL_HIGH_END
    let mut warm_samples = vec![0.0_f32; sr * 2];
    for frame in 0..sr {
        let t = frame as f32 / sr as f32;
        let val = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.5
            + (2.0 * std::f32::consts::PI * 5200.0 * t).sin() * 0.02;
        warm_samples[frame * 2] = val;
        warm_samples[frame * 2 + 1] = val;
    }
    let warm_telemetry = analyze_audio(&warm_samples, sr as u32, 2, None);
    assert!(warm_telemetry.spectral_bands.high_ratio >= 0.01);
    assert!(warm_telemetry.spectral_bands.high_ratio < 0.05);
    assert!(
        !warm_telemetry
            .diagnostics
            .contains(&"DULL_HIGH_END".to_string())
    );
}

#[test]
fn test_compile_stems_parity_and_loop_markers() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        loop_points: Some(LoopPoints {
            start_beat: 0.0,
            end_beat: Some(2.0),
        }),
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "bass".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: -0.3 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 2.0,
                    midi_note: 36,
                    velocity: 0.7,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "lead".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Triangle,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Pan { pan: 0.3 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.5,
                    duration_beats: 1.5,
                    midi_note: 67,
                    velocity: 0.6,
                    ..Default::default()
                }],
            },
        ],
        ..Default::default()
    };

    let (full_mix, stems) = compile_song_with_stems(&song);
    let stems_only = compile_stems(&song);
    assert_eq!(stems.len(), 2);
    assert_eq!(stems_only.len(), 2);
    assert_eq!(stems[0].0, "bass");
    assert_eq!(stems[1].0, "lead");
    assert_eq!(stems[0].1.samples.len(), full_mix.samples.len());
    assert_eq!(stems[1].1.samples.len(), full_mix.samples.len());
    assert_eq!(stems[0].1.loop_samples, full_mix.loop_samples);

    // Without master_fx, summing stems equals full_mix sample-for-sample
    for i in 0..full_mix.samples.len() {
        let summed = stems[0].1.samples[i] + stems[1].1.samples[i];
        assert!((summed - full_mix.samples[i]).abs() < 1e-6);
    }
}

#[test]
fn test_export_ogg_with_loop_tags_if_ffmpeg_available() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        return;
    }

    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        loop_points: Some(LoopPoints {
            start_beat: 1.0,
            end_beat: Some(3.0),
        }),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "ogg_tone".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 4.0,
                midi_note: 60,
                velocity: 0.7,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let rendered = compile_song(&song);
    let tmp_ogg = std::env::temp_dir().join("auralis_loop_export_test.ogg");
    export_audio(&rendered, &tmp_ogg).expect("OGG export failed");

    let bytes = std::fs::read(&tmp_ogg).expect("Read OGG failed");
    assert!(bytes.starts_with(b"OggS"));
    let text_lossy = String::from_utf8_lossy(&bytes);
    assert!(text_lossy.contains("LOOPSTART=22050"));
    assert!(text_lossy.contains("LOOPLENGTH=44100"));

    let _ = std::fs::remove_file(tmp_ogg);
}

#[test]
fn test_synth_unison_lfo_and_fm_synthesis() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "supersaw_lfo".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sawtooth,
                    adsr: Adsr::default(),
                    timbre: None,
                    pitch_env: None,
                    unison: Some(UnisonConfig {
                        voices: 5,
                        detune_cents: 24.0,
                        ..Default::default()
                    }),
                    lfo: Some(LfoConfig {
                        rate_hz: 5.5,
                        depth_semitones: 0.25,
                    }),
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::Gain { gain_db: -3.0 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 1.5,
                    midi_note: 60,
                    velocity: 0.8,
                    ..Default::default()
                }],
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "fm_bell".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr {
                        attack_sec: 0.005,
                        decay_sec: 0.3,
                        sustain_level: 0.2,
                        release_sec: 0.1,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: Some(FmConfig {
                        mod_ratio: 2.0,
                        mod_index: 2.5,
                    }),
                    filter_env: None,
                },
                fx: vec![FxConfig::Gain { gain_db: -4.0 }],
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 1.5,
                    midi_note: 72,
                    velocity: 0.75,
                    ..Default::default()
                }],
            },
        ],
        ..Default::default()
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, decoded);

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.peak_amplitude > 0.2);
    assert!(telemetry.spectral_bands.high_ratio > 0.05);
    assert!(telemetry.stereo_correlation.unwrap() < 0.85);
    assert!(telemetry.side_to_mid_ratio.unwrap() > 0.25);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_soundfont_pitch_bend_and_cc64_sustain() {
    let sf2_path = "assets/soundfonts/TimGM6mb.sf2";
    if !std::path::Path::new(sf2_path).exists() {
        return;
    }

    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "expressive_strings".to_string(),
            instrument: InstrumentConfig::SoundFont {
                soundfont_path: sf2_path.to_string(),
                bank: Some(0),
                preset: Some(48),
            },
            fx: vec![FxConfig::Gain { gain_db: -2.0 }],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                slide_to_midi: Some(67),
                glide_beats: Some(0.5),
                sustain: Some(true),
                velocity: 0.8,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let serialized = serde_json::to_string(&song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(song, decoded);

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert!(telemetry.peak_amplitude > 0.01);
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_bandpass_and_filter_sweep() {
    // 2.0s white noise swept from 150 Hz to 7000 Hz via BandPass FilterSweep
    let sweep_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "noise_sweep".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Noise,
                adsr: Adsr {
                    attack_sec: 0.01,
                    decay_sec: 0.1,
                    sustain_level: 0.9,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![
                FxConfig::BandPass {
                    cutoff_hz: 1500.0,
                    q: 0.8,
                },
                FxConfig::FilterSweep {
                    start_hz: 150.0,
                    end_hz: 7000.0,
                    start_beat: 0.0,
                    end_beat: 4.0,
                    q: 1.5,
                    mode: FilterSweepMode::LowPass,
                },
            ],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 4.0,
                midi_note: 60,
                velocity: 0.8,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let serialized = serde_json::to_string(&sweep_song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(sweep_song, decoded);

    let rendered = compile_song(&sweep_song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert_eq!(telemetry.sections.len(), 4);
    assert!(
        telemetry.sections[3].spectral_bands.high_ratio
            > telemetry.sections[0].spectral_bands.high_ratio
    );
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_per_note_filter_envelope_pluck() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "acid_pluck".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sawtooth,
                adsr: Adsr {
                    attack_sec: 0.002,
                    decay_sec: 0.2,
                    sustain_level: 0.8,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: Some(FilterEnvelope {
                    start_cutoff_hz: 6000.0,
                    end_cutoff_hz: 180.0,
                    decay_sec: 0.35,
                    q: 2.5,
                }),
            },
            fx: vec![FxConfig::Gain { gain_db: -6.0 }],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 2.0,
                midi_note: 48,
                chord_notes: Some(vec![48, 55, 60]),
                velocity: 0.65,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        None,
    );
    assert_eq!(telemetry.sections.len(), 4);
    assert!(
        telemetry.sections[0].spectral_bands.high_ratio
            > telemetry.sections[3].spectral_bands.high_ratio
    );
    assert!(!telemetry.is_clipping);
}

#[test]
fn test_wav_sample_instrument_roundtrip_fallback_and_pitch_shift() {
    // 1. JSON roundtrip & graceful missing-file fallback
    let missing_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "missing_sample".to_string(),
            instrument: InstrumentConfig::Sample {
                wav_path: "assets/does_not_exist.wav".to_string(),
                root_midi: 60,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                velocity: 0.8,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let serialized = serde_json::to_string(&missing_song).expect("Serialize failed");
    let decoded: Song = serde_json::from_str(&serialized).expect("Deserialize failed");
    assert_eq!(missing_song, decoded);
    let fallback_audio = compile_song(&missing_song);
    assert!(!fallback_audio.samples.is_empty());

    // 2. Real WAV one-shot + pitched octave shift (100 Hz root @ MIDI 60 -> 200 Hz @ MIDI 72 -> +12st, plus high 3 kHz -> 6 kHz)
    let tmp_wav = std::env::temp_dir().join("auralis_sample_source_3khz.wav");
    let source_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "src".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.05,
                    sustain_level: 1.0,
                    release_sec: 0.02,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 2.0,
                midi_note: 102, // ~2960 Hz (mid band <= 4 kHz)
                velocity: 0.7,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };
    let source_audio = compile_song(&source_song);
    export_wav(&source_audio, &tmp_wav).expect("Export source WAV failed");

    // Trigger at MIDI 72 (+12 semitones over root_midi=60) -> shifts ~2960 Hz up to ~5920 Hz (high band > 4 kHz!)
    let pitched_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "pitched_sample".to_string(),
            instrument: InstrumentConfig::Sample {
                wav_path: tmp_wav.to_string_lossy().to_string(),
                root_midi: 60,
            },
            fx: vec![],
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 72,
                velocity: 0.85,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let pitched_audio = compile_song(&pitched_song);
    let telemetry = analyze_audio(
        &pitched_audio.samples,
        pitched_audio.sample_rate,
        pitched_audio.channels,
        None,
    );
    assert!(telemetry.peak_amplitude > 0.2);
    assert!(telemetry.spectral_bands.high_ratio > 0.6);
    assert!(!telemetry.is_clipping);

    let _ = std::fs::remove_file(tmp_wav);
}

#[test]
fn test_prelint_catches_generic_slop_and_passes_archetypes() {
    // 1. Sloppy manifest with flat velocity, bare oscillators, missing patterns, center stack,
    //    uncarved low end, missing master dynamics, and invalid loop range
    let bare_synth = InstrumentConfig::Synth {
        waveform: Waveform::Sine,
        adsr: Adsr::default(),
        pitch_env: None,
        unison: None,
        lfo: None,
        fm: None,
        filter_env: None,
        timbre: None,
    };
    let flat_events: Vec<NoteEvent> = (0..12)
        .map(|i| NoteEvent {
            start_beats: i as f32 * 0.5,
            duration_beats: 0.4,
            midi_note: 40,
            velocity: 0.8,
            ..Default::default()
        })
        .collect();
    let sloppy_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        loop_points: Some(LoopPoints {
            start_beat: 8.0,
            end_beat: Some(4.0),
        }),
        tracks: vec![
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "bass_a".to_string(),
                instrument: bare_synth.clone(),
                fx: vec![],
                clips: vec![],
                events: flat_events.clone(),
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "bass_b".to_string(),
                instrument: bare_synth.clone(),
                fx: vec![],
                clips: vec![],
                events: flat_events.clone(),
            },
            Track {
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                id: "lead".to_string(),
                instrument: bare_synth,
                fx: vec![],
                clips: vec![],
                events: flat_events,
            },
        ],
        ..Default::default()
    };

    let audit = analyze_manifest(&sloppy_song);
    let codes: Vec<&str> = audit.findings.iter().map(|f| f.code.as_str()).collect();
    assert!(!audit.passed);
    assert!(audit.quality_score < 50);
    assert!(codes.contains(&"FLAT_VELOCITY"));
    assert!(codes.contains(&"BARE_SYNTH_TIMBRE"));
    assert!(codes.contains(&"MISSING_PATTERN_REUSE"));
    assert!(codes.contains(&"CENTER_STACKED_MIX"));
    assert!(codes.contains(&"UNCARVED_LOW_END"));
    assert!(codes.contains(&"MISSING_MASTER_DYNAMICS"));
    assert!(codes.contains(&"INVALID_LOOP_RANGE"));

    // 2. All 5 archetypes pass pre-render intelligence cleanly
    let sf2_present = resolve_asset_path("assets/soundfonts/TimGM6mb.sf2").exists();
    for archetype in [
        Archetype::Synthwave,
        Archetype::Ambient,
        Archetype::Drill,
        Archetype::Orchestral,
        Archetype::SfxImpact,
    ] {
        let song = build_archetype_song(archetype, None);
        let arch_audit = analyze_manifest(&song);
        let non_asset_findings: Vec<_> = arch_audit
            .findings
            .iter()
            .filter(|f| sf2_present || f.code != "MISSING_ASSET_FILE")
            .collect();
        assert!(
            non_asset_findings.is_empty(),
            "Archetype {} failed prelint: {:?}",
            archetype.as_str(),
            non_asset_findings
        );
        if sf2_present || archetype != Archetype::Orchestral {
            assert!(arch_audit.passed);
            assert!(arch_audit.quality_score >= 90);
        }
    }

    assert!(parse_archetype(Some("unknown")).is_err());
}

#[test]
fn test_mcp_skills_prompts_resources_and_prelint_tool() {
    let init_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize"
    }));
    assert!(init_resp["result"]["capabilities"]["prompts"].is_object());
    assert!(init_resp["result"]["capabilities"]["resources"].is_object());

    let prompts_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "prompts/list"
    }));
    let prompt_names: Vec<&str> = prompts_resp["result"]["prompts"]
        .as_array()
        .expect("prompts array")
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(prompt_names.contains(&"auralis-compose"));
    assert!(prompt_names.contains(&"auralis-sound-design"));
    assert!(prompt_names.contains(&"auralis-pre-intel-and-telemetry"));
    assert!(prompt_names.contains(&"auralis-sfx-foley"));

    let prompt_get = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "prompts/get",
        "params": { "name": "auralis-compose" }
    }));
    let prompt_text = prompt_get["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("prompt text");
    assert!(prompt_text.contains("Anti-Slop"));

    let resources_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "resources/read",
        "params": { "uri": "auralis://skills/auralis-pre-intel-and-telemetry" }
    }));
    let res_text = resources_resp["result"]["contents"][0]["text"]
        .as_str()
        .expect("resource text");
    assert!(res_text.contains("auralis_lint_manifest"));

    let init_manifest = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "tools/call",
        "params": {
            "name": "auralis_init_manifest",
            "arguments": { "archetype": "drill" }
        }
    }));
    let manifest_json = init_manifest["result"]["content"][0]["text"]
        .as_str()
        .expect("manifest text");

    let lint_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 15,
        "method": "tools/call",
        "params": {
            "name": "auralis_lint_manifest",
            "arguments": { "manifest_json": manifest_json }
        }
    }));
    assert!(lint_resp["result"]["isError"].is_null());
    let lint_text = lint_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("lint json");
    let lint_val: Value = serde_json::from_str(lint_text).expect("valid lint json");
    assert_eq!(lint_val["passed"], json!(true));
    assert!(lint_val["quality_score"].as_u64().unwrap() >= 90);
}

#[test]
fn test_showcase_power_metal_dual_gate_metrics() {
    let json_str = std::fs::read_to_string("examples/showcase_power_metal.json")
        .expect("Failed to read examples/showcase_power_metal.json");
    let song: Song = serde_json::from_str(&json_str).expect("Valid showcase_power_metal.json");

    // Gate 1: Pre-render intelligence (allow MISSING_ASSET_FILE only when gitignored SF2 is absent)
    let sf2_present = resolve_asset_path("assets/soundfonts/TimGM6mb.sf2").exists();
    let audit = analyze_manifest(&song);
    let non_asset_findings: Vec<_> = audit
        .findings
        .iter()
        .filter(|f| sf2_present || f.code != "MISSING_ASSET_FILE")
        .collect();
    assert!(
        non_asset_findings.is_empty(),
        "Power metal prelint failed: {:?}",
        non_asset_findings
    );

    // Gate 2: Compiled acoustic & stereo telemetry (requires bundled TimGM6mb.sf2)
    if !sf2_present {
        return;
    }
    assert!(audit.passed);
    assert_eq!(audit.quality_score, 100);
    let rendered = compile_song(&song);
    let telemetry = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert!(!telemetry.is_clipping);
    assert!(telemetry.peak_dbfs < -0.5);
    // Global quality-floor upgrade (exponential envelopes + band-limited oscillators) shifts
    // aggregate RMS ~0.02 dB versus the legacy linear-envelope render.
    assert!(telemetry.rms_dbfs > -16.8);
    assert!(telemetry.side_to_mid_ratio.unwrap_or(0.0) > 0.25);
    assert!(telemetry.stereo_correlation.unwrap_or(0.0) > 0.3);
    assert!(telemetry.spectral_bands.mid_ratio > 0.50);
    assert!(telemetry.spectral_bands.high_ratio > 0.10);
    assert!(
        telemetry.diagnostics.is_empty(),
        "Unexpected diagnostics: {:?}",
        telemetry.diagnostics
    );
}

#[test]
fn test_portable_asset_resolution_and_missing_asset_lint() {
    // 1. Existing bundled SF2 resolves cleanly
    let bundled = "assets/soundfonts/TimGM6mb.sf2";
    if std::path::Path::new(bundled).exists() {
        assert!(resolve_asset_path(bundled).exists());
    }

    // 2. AURALIS_ASSETS_DIR fallback resolves non-CWD relative asset paths
    let tmp_root = std::env::temp_dir().join("auralis_assets_env_test");
    let tmp_sub = tmp_root.join("samples");
    std::fs::create_dir_all(&tmp_sub).expect("create temp assets dir");
    let dummy_wav = tmp_sub.join("kick_env.wav");
    std::fs::write(&dummy_wav, b"RIFF").expect("write dummy wav");

    // SAFETY: single-threaded env test in smoke suite; cleaned up immediately after check
    unsafe {
        std::env::set_var("AURALIS_ASSETS_DIR", &tmp_root);
    }
    let resolved = resolve_asset_path("assets/samples/kick_env.wav");
    unsafe {
        std::env::remove_var("AURALIS_ASSETS_DIR");
    }
    assert_eq!(resolved, dummy_wav);
    let _ = std::fs::remove_dir_all(&tmp_root);

    // 3. Pre-lint flags missing SoundFont/Sample assets before rendering
    let missing_asset_song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "missing_wav_track".to_string(),
            instrument: InstrumentConfig::Sample {
                wav_path: "assets/samples/non_existent_999.wav".to_string(),
                root_midi: 60,
            },
            fx: vec![],
            clips: vec![],
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                velocity: 0.85,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };
    let audit = analyze_manifest(&missing_asset_song);
    let codes: Vec<&str> = audit.findings.iter().map(|f| f.code.as_str()).collect();
    assert!(codes.contains(&"MISSING_ASSET_FILE"));
}

fn alias_energy_ratio(signal: &[f32], sample_rate: f32, fundamental_hz: f32) -> f32 {
    let n = signal.len();
    let mut buffer: Vec<Complex<f32>> = signal
        .iter()
        .enumerate()
        .map(|(i, &s)| {
            let w = 0.5 * (1.0 - (2.0 * PI * i as f32 / n as f32).cos());
            Complex::new(s * w, 0.0)
        })
        .collect();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n);
    fft.process(&mut buffer);

    let bin_hz = sample_rate / n as f32;
    let tolerance = 6.0 * bin_hz;
    let mut alias_energy = 0.0_f64;
    let mut total_energy = 0.0_f64;
    for (k, c) in buffer.iter().enumerate().take(n / 2) {
        let f = k as f32 * bin_hz;
        let e = (c.re * c.re + c.im * c.im) as f64;
        total_energy += e;
        let nearest = (f / fundamental_hz).round() * fundamental_hz;
        if f > 20.0 && (f - nearest).abs() > tolerance {
            alias_energy += e;
        }
    }
    if total_energy > 0.0 {
        (alias_energy / total_energy) as f32
    } else {
        0.0
    }
}

#[test]
fn test_bandlimited_oscillator_alias_suppression() {
    let sr = 44100.0_f32;
    let midi_note = 95u8;
    let f0 = 440.0_f32 * 2.0_f32.powf((midi_note as f32 - 69.0) / 12.0);
    let n = 32768usize;
    let offset = 4410usize;
    let dt = f0 / sr;

    let make_song = |waveform: Waveform| Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 60.0,
        sample_rate: Some(44100),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "alias_probe".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform,
                adsr: Adsr {
                    attack_sec: 0.001,
                    decay_sec: 0.0,
                    sustain_level: 1.0,
                    release_sec: 0.005,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: vec![],
            clips: vec![],
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note,
                velocity: 1.0,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    for waveform in [Waveform::Sawtooth, Waveform::Square] {
        let rendered = compile_song(&make_song(waveform));
        let left: Vec<f32> = rendered.samples.iter().step_by(2).copied().collect();
        let steady = &left[offset..offset + n];

        let mut naive_noise = DeterministicNoise::new(12345);
        let mut naive = Vec::with_capacity(n);
        for i in 0..n {
            let phase_cycles = ((offset + i) as f32 * dt).rem_euclid(1.0);
            naive.push(generate_sample(
                waveform,
                phase_cycles * 2.0 * PI,
                &mut naive_noise,
            ));
        }
        let naive_ratio = alias_energy_ratio(&naive, sr, f0);
        let rendered_ratio = alias_energy_ratio(steady, sr, f0);
        let reduction_db = 10.0 * (naive_ratio / rendered_ratio.max(1e-12)).log10();
        println!(
            "{waveform:?} alias reduction {reduction_db:.1} dB (naive {naive_ratio:.3e}, rendered {rendered_ratio:.3e})"
        );
        assert!(
            reduction_db >= 20.0,
            "{waveform:?} alias suppression {reduction_db:.1} dB below 20 dB target"
        );
    }
}

#[test]
fn test_exponential_envelope_shape_and_click_free_release() {
    let adsr = Adsr {
        attack_sec: 0.01,
        decay_sec: 0.2,
        sustain_level: 0.5,
        release_sec: 0.2,
    };
    let duration = 1.0;

    let mid_attack = calculate_envelope(0.005, duration, &adsr);
    assert!(
        mid_attack > 0.8,
        "expected fast exponential attack, got {mid_attack}"
    );

    let mid_decay = calculate_envelope(0.01 + 0.1, duration, &adsr);
    assert!(
        mid_decay > 0.5 && mid_decay < 0.65,
        "expected exponential decay toward sustain, got {mid_decay}"
    );

    assert!((calculate_envelope(0.8, duration, &adsr) - 0.5).abs() < 1e-6);

    let mid_release = calculate_envelope(1.0 + 0.1, duration, &adsr);
    assert!(
        mid_release > 0.0 && mid_release < 0.125,
        "expected exponential release tail, got {mid_release}"
    );
    assert!(calculate_envelope(1.2, duration, &adsr).abs() < 1e-6);
    assert_eq!(calculate_envelope(1.25, duration, &adsr), 0.0);
}

#[test]
fn test_cubic_resample_error_reduction_vs_linear() {
    let omega = 0.35_f32;
    let f = |x: f32| (omega * x).sin();
    let (p0, p1, p2, p3) = (f(0.0), f(1.0), f(2.0), f(3.0));
    let exact = f(1.5);
    let linear = 0.5 * (p1 + p2);
    let cubic = cubic_interpolate(p0, p1, p2, p3, 0.5);
    let lin_err = (linear - exact).abs();
    let cub_err = (cubic - exact).abs();
    println!("cubic err {cub_err:.3e} vs linear err {lin_err:.3e}");
    assert!(
        cub_err < lin_err * 0.15,
        "cubic error {cub_err:.6} not sufficiently below linear error {lin_err:.6}"
    );
    // Kernel reproduces endpoints exactly
    assert!((cubic_interpolate(p0, p1, p2, p3, 0.0) - p1).abs() < 1e-6);
    assert!((cubic_interpolate(p0, p1, p2, p3, 1.0) - p2).abs() < 1e-6);
}

#[test]
fn test_oversampled_saturation_alias_suppression() {
    let sr = 44100.0_f32;
    let f0 = 5000.0_f32;
    let n = 16384usize;
    let drive = 8.0_f32;
    let norm = drive.tanh();
    let input: Vec<f32> = (0..n)
        .map(|i| 0.35 * (2.0 * PI * f0 * i as f32 / sr).sin())
        .collect();
    let naive: Vec<f32> = input.iter().map(|x| (x * drive).tanh() / norm).collect();
    let oversampled = saturate_buffer_oversampled(&input, drive);

    let naive_alias = alias_energy_ratio(&naive, sr, f0);
    let over_alias = alias_energy_ratio(&oversampled, sr, f0);
    let reduction_db = 10.0 * (naive_alias / over_alias.max(1e-12)).log10();
    println!(
        "saturation alias reduction {reduction_db:.1} dB (naive {naive_alias:.3e}, oversampled {over_alias:.3e})"
    );
    assert!(
        reduction_db >= 12.0,
        "oversampled saturation alias suppression {reduction_db:.1} dB below 12 dB target"
    );

    let peak = oversampled.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
    assert!(peak > 0.5 && peak < 1.5, "unexpected saturated peak {peak}");
}

#[test]
fn test_velocity_and_keytrack_filter_modulation() {
    let fe = FilterEnvelope {
        start_cutoff_hz: 1000.0,
        end_cutoff_hz: 500.0,
        decay_sec: 0.1,
        q: 1.0,
    };
    let base = keytracked_filter_envelope(&fe, 0.8, 60, 30000.0);
    assert!((base.start_cutoff_hz - 1000.0).abs() < 1e-3);
    let upper = keytracked_filter_envelope(&fe, 0.8, 72, 30000.0);
    let expected_key_scale = 2.0_f32.powf(0.5);
    assert!(
        (upper.start_cutoff_hz - 1000.0 * expected_key_scale).abs() < 1e-2,
        "expected keytrack scale {expected_key_scale}, got {}",
        upper.start_cutoff_hz / 1000.0
    );
    let loud = keytracked_filter_envelope(&fe, 1.0, 60, 30000.0);
    assert!(
        loud.start_cutoff_hz > base.start_cutoff_hz * 1.2,
        "expected velocity to open filter, got {}",
        loud.start_cutoff_hz
    );

    let make_song = |velocity: f32, midi_note: u8| Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        sample_rate: Some(44100),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "mod_pluck".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sawtooth,
                adsr: Adsr {
                    attack_sec: 0.002,
                    decay_sec: 0.0,
                    sustain_level: 1.0,
                    release_sec: 0.02,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: Some(FilterEnvelope {
                    start_cutoff_hz: 6000.0,
                    end_cutoff_hz: 1200.0,
                    decay_sec: 0.8,
                    q: 0.9,
                }),
            },
            fx: vec![],
            clips: vec![],
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 4.0,
                midi_note,
                velocity,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let bright = compile_song(&make_song(1.0, 48));
    let dark = compile_song(&make_song(0.25, 48));
    let bright_t = analyze_audio(&bright.samples, bright.sample_rate, bright.channels, None);
    let dark_t = analyze_audio(&dark.samples, dark.sample_rate, dark.channels, None);
    assert!(
        bright_t.spectral_bands.high_ratio > dark_t.spectral_bands.high_ratio * 1.25,
        "velocity should open filter: bright={} dark={}",
        bright_t.spectral_bands.high_ratio,
        dark_t.spectral_bands.high_ratio
    );

    let high = compile_song(&make_song(0.8, 84));
    let low = compile_song(&make_song(0.8, 36));
    let high_t = analyze_audio(&high.samples, high.sample_rate, high.channels, None);
    let low_t = analyze_audio(&low.samples, low.sample_rate, low.channels, None);
    assert!(
        high_t.spectral_bands.high_ratio > low_t.spectral_bands.high_ratio * 1.25,
        "keytrack should brighten high notes: high={} low={}",
        high_t.spectral_bands.high_ratio,
        low_t.spectral_bands.high_ratio
    );
}

#[test]
fn test_quality_floor_determinism_bit_parity() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 132.0,
        sample_rate: Some(44100),
        master_fx: vec![FxConfig::SoftClip],
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "determinism_synth".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Triangle,
                adsr: Adsr {
                    attack_sec: 0.004,
                    decay_sec: 0.15,
                    sustain_level: 0.6,
                    release_sec: 0.12,
                },
                timbre: None,
                pitch_env: None,
                unison: Some(UnisonConfig {
                    voices: 5,
                    detune_cents: 18.0,
                    stereo_spread: 0.8,
                }),
                lfo: Some(LfoConfig {
                    rate_hz: 5.5,
                    depth_semitones: 0.15,
                }),
                fm: Some(FmConfig {
                    mod_ratio: 2.0,
                    mod_index: 1.4,
                }),
                filter_env: Some(FilterEnvelope {
                    start_cutoff_hz: 5200.0,
                    end_cutoff_hz: 700.0,
                    decay_sec: 0.4,
                    q: 1.8,
                }),
            },
            fx: vec![
                FxConfig::Saturate { drive: 2.5 },
                FxConfig::Gain { gain_db: -3.0 },
            ],
            clips: vec![],
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.5,
                midi_note: 57,
                chord_notes: Some(vec![57, 64, 69]),
                velocity: 0.9,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let first = compile_song(&song);
    let second = compile_song(&song);
    assert!(!first.samples.is_empty());
    assert_eq!(first.samples.len(), second.samples.len());
    assert_eq!(first.samples, second.samples);
    assert!(first.samples.iter().all(|s| s.is_finite()));
}

fn make_tone_song(
    midi_note: u8,
    duration_beats: f32,
    track_fx: Vec<FxConfig>,
    sends: Vec<Send>,
    buses: Vec<Bus>,
    master_fx: Vec<FxConfig>,
) -> Song {
    Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx,
        buses,
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "tone".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.002,
                    decay_sec: 0.02,
                    sustain_level: 1.0,
                    release_sec: 0.02,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: track_fx,
            sends,
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats,
                midi_note,
                velocity: 0.8,
                ..Default::default()
            }],
        }],
    }
}

fn stereo_rms_in_seconds(samples: &[f32], sample_rate: u32, start_sec: f32, end_sec: f32) -> f32 {
    let start = ((start_sec * sample_rate as f32) as usize * 2).min(samples.len());
    let end = ((end_sec * sample_rate as f32) as usize * 2).min(samples.len());
    assert!(end > start, "empty RMS window");
    let window = &samples[start..end];
    (window.iter().map(|s| s * s).sum::<f32>() / window.len() as f32).sqrt()
}

fn eq_band(kind: EqBandKind, freq_hz: f32, gain_db: f32, q: f32) -> EqBand {
    EqBand {
        kind,
        freq_hz,
        gain_db,
        q,
    }
}

#[test]
fn test_eq_frequency_response_and_band_cap() {
    let dry_440 = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let base_440 = stereo_rms_in_seconds(&dry_440.samples, 44100, 0.05, 0.4);

    let make_eq_song = |note: u8, bands: Vec<EqBand>| {
        compile_song(&make_tone_song(
            note,
            1.0,
            vec![FxConfig::Eq { bands }],
            vec![],
            vec![],
            vec![],
        ))
    };

    let peak_boost = make_eq_song(69, vec![eq_band(EqBandKind::Peak, 440.0, 6.0, 1.2)]);
    let boost_ratio = stereo_rms_in_seconds(&peak_boost.samples, 44100, 0.05, 0.4) / base_440;
    assert!(
        (1.75..=2.25).contains(&boost_ratio),
        "peak +6 dB should double centered tone RMS, got ratio {boost_ratio}"
    );

    let peak_cut = make_eq_song(69, vec![eq_band(EqBandKind::Peak, 440.0, -6.0, 1.2)]);
    let cut_ratio = stereo_rms_in_seconds(&peak_cut.samples, 44100, 0.05, 0.4) / base_440;
    assert!(
        (0.4..=0.6).contains(&cut_ratio),
        "peak -6 dB should halve centered tone RMS, got ratio {cut_ratio}"
    );

    let dry_110 = compile_song(&make_tone_song(45, 1.0, vec![], vec![], vec![], vec![]));
    let base_110 = stereo_rms_in_seconds(&dry_110.samples, 44100, 0.05, 0.4);
    let low_shelf = make_eq_song(45, vec![eq_band(EqBandKind::LowShelf, 440.0, 6.0, 0.707)]);
    let low_ratio = stereo_rms_in_seconds(&low_shelf.samples, 44100, 0.05, 0.4) / base_110;
    assert!(
        (1.65..=2.3).contains(&low_ratio),
        "low shelf +6 dB should lift low tone, got ratio {low_ratio}"
    );

    let high_shelf = make_eq_song(69, vec![eq_band(EqBandKind::HighShelf, 110.0, 6.0, 0.707)]);
    let high_ratio = stereo_rms_in_seconds(&high_shelf.samples, 44100, 0.05, 0.4) / base_440;
    assert!(
        (1.65..=2.3).contains(&high_ratio),
        "high shelf +6 dB should lift high tone, got ratio {high_ratio}"
    );

    let eight: Vec<EqBand> = (0..8)
        .map(|_| eq_band(EqBandKind::Peak, 440.0, 1.5, 1.0))
        .collect();
    let mut nine = eight.clone();
    nine.push(eq_band(EqBandKind::Peak, 440.0, 24.0, 1.0));
    let capped = make_eq_song(69, eight);
    let over_cap = make_eq_song(69, nine);
    assert_eq!(
        capped.samples, over_cap.samples,
        "bands beyond the first 8 must be ignored"
    );
}

#[test]
fn test_eq_stability_and_serde_defaults() {
    let kinds = [
        EqBandKind::LowShelf,
        EqBandKind::Peak,
        EqBandKind::HighShelf,
    ];
    let bands: Vec<EqBand> = (0..8)
        .map(|i| {
            eq_band(
                kinds[i % 3],
                40.0 * 1.8_f32.powi(i as i32),
                if i % 2 == 0 { 18.0 } else { -18.0 },
                12.0,
            )
        })
        .collect();
    let song = make_tone_song(
        60,
        0.5,
        vec![FxConfig::Eq { bands }],
        vec![],
        vec![],
        vec![],
    );
    let rendered = compile_song(&song);
    assert!(rendered.samples.iter().all(|s| s.is_finite()));

    let band: EqBand =
        serde_json::from_str(r#"{"type":"low_shelf","freq_hz":120.0,"gain_db":-3.0}"#)
            .expect("band q should default");
    assert_eq!(band.kind, EqBandKind::LowShelf);
    assert!((band.q - 0.707_106_77).abs() < 1e-4);

    let json = serde_json::to_string(&song).unwrap();
    let parsed: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["tracks"][0]["fx"][0]["type"], "eq");
    assert_eq!(
        parsed["tracks"][0]["fx"][0]["bands"][0]["type"],
        "low_shelf"
    );
    let roundtrip: Song = serde_json::from_str(&json).unwrap();
    assert_eq!(song, roundtrip);
}

#[test]
fn test_send_return_sum_post_fader_and_zero_amount() {
    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let half_send = compile_song(&make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "aux".to_string(),
            amount: 0.5,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "aux".to_string(),
            fx: vec![],
        }],
        vec![],
    ));
    assert_eq!(dry.samples.len(), half_send.samples.len());
    for (d, s) in dry.samples.iter().zip(half_send.samples.iter()) {
        assert!(
            (s - d * 1.5).abs() < 1e-5,
            "dry + 0.5 send should be 1.5x dry: got {s} vs {d}"
        );
    }

    let zero_send = compile_song(&make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "aux".to_string(),
            amount: 0.0,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "aux".to_string(),
            fx: vec![],
        }],
        vec![],
    ));
    assert_eq!(dry.samples, zero_send.samples);

    let post_fader_dry = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Gain { gain_db: -6.0 }],
        vec![],
        vec![],
        vec![],
    ));
    let post_fader_send = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Gain { gain_db: -6.0 }],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "aux".to_string(),
            amount: 1.0,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "aux".to_string(),
            fx: vec![],
        }],
        vec![],
    ));
    assert_eq!(post_fader_dry.samples.len(), post_fader_send.samples.len());
    for (d, s) in post_fader_dry
        .samples
        .iter()
        .zip(post_fader_send.samples.iter())
    {
        assert!(
            (s - d * 2.0).abs() < 1e-5,
            "post-fader send should duplicate post-FX track output: got {s} vs {d}"
        );
    }
}

#[test]
fn test_bus_parallel_compression_and_spatial_tail() {
    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let dry_rms = stereo_rms_in_seconds(&dry.samples, 44100, 0.05, 0.4);
    let comp_song = make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "comp".to_string(),
            amount: 0.7,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "comp".to_string(),
            fx: vec![FxConfig::Compressor {
                threshold_db: -24.0,
                ratio: 8.0,
                attack_sec: 0.002,
                release_sec: 0.05,
                makeup_db: 6.0,
            }],
        }],
        vec![],
    );
    let comp = compile_song(&comp_song);
    let comp_rms = stereo_rms_in_seconds(&comp.samples, 44100, 0.05, 0.4);
    assert!(
        comp_rms > dry_rms * 1.05,
        "parallel compression should add density: dry={dry_rms} wet={comp_rms}"
    );
    assert_ne!(comp.samples, dry.samples);
    assert_eq!(comp.samples, compile_song(&comp_song).samples);

    let base_len = dry.samples.len();
    for bus_fx in [
        FxConfig::Reverb {
            room_size: 0.6,
            damping: 0.4,
            mix: 0.3,
        },
        FxConfig::Delay {
            delay_beats: 0.5,
            feedback: 0.3,
            mix: 0.3,
        },
    ] {
        let song = make_tone_song(
            69,
            1.0,
            vec![],
            vec![Send {
                tap: SendTap::PostFader,
                bus: "tail".to_string(),
                amount: 0.5,
            }],
            vec![Bus {
                sends: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                id: "tail".to_string(),
                fx: vec![bus_fx],
            }],
            vec![],
        );
        let rendered = compile_song(&song);
        assert!(
            rendered.samples.len() > base_len + 70_000,
            "spatial bus fx must extend tail: base={base_len} got={}",
            rendered.samples.len()
        );
        assert!(rendered.samples.iter().all(|s| s.is_finite()));
    }
}

#[test]
fn test_bus_edge_cases_duplicate_unknown_and_dry_stems() {
    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let ghost = compile_song(&make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "missing".to_string(),
            amount: 1.0,
        }],
        vec![],
        vec![],
    ));
    assert_eq!(dry.samples, ghost.samples);

    let dup_song = make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "dup".to_string(),
            amount: 1.0,
        }],
        vec![
            Bus {
                sends: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                id: "dup".to_string(),
                fx: vec![FxConfig::Gain { gain_db: 0.0 }],
            },
            Bus {
                sends: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                id: "dup".to_string(),
                fx: vec![FxConfig::Gain { gain_db: 18.0 }],
            },
        ],
        vec![],
    );
    let dup = compile_song(&dup_song);
    for (d, s) in dry.samples.iter().zip(dup.samples.iter()) {
        assert!(
            (s - d * 2.0).abs() < 1e-5,
            "first duplicate bus should win: got {s} vs {d}"
        );
    }

    let stems_song = make_tone_song(
        69,
        1.0,
        vec![FxConfig::Gain { gain_db: -6.0 }],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "aux".to_string(),
            amount: 1.0,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "aux".to_string(),
            fx: vec![],
        }],
        vec![],
    );
    let (mix, stems) = compile_song_with_stems(&stems_song);
    assert_eq!(stems.len(), 1);
    let dry_stem_song = make_tone_song(
        69,
        1.0,
        stems_song.tracks[0].fx.clone(),
        vec![],
        vec![],
        vec![],
    );
    let dry_stem = compile_song(&dry_stem_song);
    assert_eq!(stems[0].1.samples, dry_stem.samples);
    for (d, s) in dry_stem.samples.iter().zip(mix.samples.iter()) {
        assert!(
            (s - d * 2.0).abs() < 1e-5,
            "full mix should include send return while stems stay dry: got {s} vs {d}"
        );
    }
}

#[test]
fn test_bus_eq_determinism_and_manifest_compatibility() {
    let legacy: Song = serde_json::from_str(
        r#"{"tempo":120.0,"time_signature":[4,4],"master_fx":[],"tracks":[{"id":"t","instrument":{"waveform":"sine"},"fx":[]}]}"#,
    )
    .expect("legacy manifest should deserialize");
    assert!(legacy.buses.is_empty());
    assert!(legacy.tracks[0].sends.is_empty());
    let legacy_json = serde_json::to_string(&legacy).unwrap();
    assert!(!legacy_json.contains("\"buses\""));
    assert!(!legacy_json.contains("\"sends\""));

    let song = make_tone_song(
        57,
        1.0,
        vec![
            FxConfig::Eq {
                bands: vec![
                    eq_band(EqBandKind::LowShelf, 120.0, 2.5, 0.707),
                    eq_band(EqBandKind::Peak, 800.0, -3.0, 1.5),
                    eq_band(EqBandKind::HighShelf, 6000.0, 2.0, 0.707),
                ],
            },
            FxConfig::Saturate { drive: 1.4 },
        ],
        vec![
            Send {
                tap: SendTap::PostFader,
                bus: "verb".to_string(),
                amount: 0.35,
            },
            Send {
                tap: SendTap::PostFader,
                bus: "drum_comp".to_string(),
                amount: 0.4,
            },
        ],
        vec![
            Bus {
                sends: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                id: "verb".to_string(),
                fx: vec![FxConfig::Reverb {
                    room_size: 0.65,
                    damping: 0.4,
                    mix: 0.4,
                }],
            },
            Bus {
                sends: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                id: "drum_comp".to_string(),
                fx: vec![FxConfig::Compressor {
                    threshold_db: -22.0,
                    ratio: 4.0,
                    attack_sec: 0.003,
                    release_sec: 0.08,
                    makeup_db: 3.0,
                }],
            },
        ],
        vec![FxConfig::SoftClip],
    );
    let json = serde_json::to_string(&song).unwrap();
    let parsed: Song = serde_json::from_str(&json).unwrap();
    assert_eq!(song, parsed);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["buses"][0]["id"], "verb");
    assert_eq!(value["tracks"][0]["sends"][0]["bus"], "verb");
    assert_eq!(value["tracks"][0]["fx"][0]["type"], "eq");
    assert_eq!(value["tracks"][0]["fx"][0]["bands"][1]["type"], "peak");

    let first = compile_song(&song);
    let second = compile_song(&song);
    assert!(!first.samples.is_empty());
    assert_eq!(first.samples, second.samples);
    assert!(first.samples.iter().all(|s| s.is_finite()));
}

fn write_test_ir_wav(path: &std::path::Path, sample_rate: u32, channels: u16, samples: &[f32]) {
    let spec = WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec).expect("create IR wav");
    for &s in samples {
        writer
            .write_sample((s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
            .expect("write IR sample");
    }
    writer.finalize().expect("finalize IR wav");
}

fn temp_ir_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("auralis_ir_{}_{}.wav", std::process::id(), tag))
}

#[test]
fn test_convolution_impulse_mix_gain_and_bus() {
    let ir_path = temp_ir_path("taps");
    write_test_ir_wav(&ir_path, 44100, 1, &[0.5, 0.25]);
    let ir_str = ir_path.to_string_lossy().to_string();
    let c0 = 16_384.0_f32 / 32_767.0;
    let c1 = 8_192.0_f32 / 32_767.0;

    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let wet = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: ir_str.clone(),
            mix: 1.0,
            gain_db: 0.0,
        }],
        vec![],
        vec![],
        vec![],
    ));
    assert_eq!(dry.samples.len(), wet.samples.len());
    for i in 0..dry.samples.len() {
        let cur = dry.samples[i];
        let prev = if i >= 2 { dry.samples[i - 2] } else { 0.0 };
        let expected = c0 * cur + c1 * prev;
        assert!(
            (wet.samples[i] - expected).abs() < 5e-4,
            "convolution tap mismatch at {i}: got {} expected {expected}",
            wet.samples[i]
        );
    }

    let half = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: ir_str.clone(),
            mix: 0.5,
            gain_db: 0.0,
        }],
        vec![],
        vec![],
        vec![],
    ));
    for i in 0..dry.samples.len() {
        let cur = dry.samples[i];
        let prev = if i >= 2 { dry.samples[i - 2] } else { 0.0 };
        let wet_sig = c0 * cur + c1 * prev;
        let expected = cur * 0.5 + wet_sig * 0.5;
        assert!(
            (half.samples[i] - expected).abs() < 5e-4,
            "half-mix convolution mismatch at {i}: got {} expected {expected}",
            half.samples[i]
        );
    }

    let boosted = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: ir_str.clone(),
            mix: 1.0,
            gain_db: 6.0206,
        }],
        vec![],
        vec![],
        vec![],
    ));
    for i in 0..dry.samples.len() {
        let cur = dry.samples[i];
        let prev = if i >= 2 { dry.samples[i - 2] } else { 0.0 };
        let expected = 2.0 * (c0 * cur + c1 * prev);
        assert!(
            (boosted.samples[i] - expected).abs() < 2e-3,
            "gain_db convolution mismatch at {i}: got {} expected {expected}",
            boosted.samples[i]
        );
    }

    let bus = compile_song(&make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "cab".to_string(),
            amount: 1.0,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "cab".to_string(),
            fx: vec![FxConfig::Convolve {
                ir_path: ir_str,
                mix: 1.0,
                gain_db: 0.0,
            }],
        }],
        vec![],
    ));
    for i in 0..dry.samples.len() {
        let cur = dry.samples[i];
        let prev = if i >= 2 { dry.samples[i - 2] } else { 0.0 };
        let expected = cur + c0 * cur + c1 * prev;
        assert!(
            (bus.samples[i] - expected).abs() < 5e-4,
            "bus convolution mismatch at {i}: got {} expected {expected}",
            bus.samples[i]
        );
    }
    let _ = std::fs::remove_file(&ir_path);
}

#[test]
fn test_convolution_tail_resample_and_stereo_ir() {
    let sr = 22_050_u32;
    let ir_len = (sr as f32 * 0.25) as usize;
    let mut samples = Vec::with_capacity(ir_len);
    for i in 0..ir_len {
        let t = i as f32 / sr as f32;
        samples.push(0.6 * (-t / 0.12).exp() * (2.0 * PI * 220.0 * t).sin());
    }
    let long_path = temp_ir_path("long");
    write_test_ir_wav(&long_path, sr, 1, &samples);

    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let wet = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: long_path.to_string_lossy().to_string(),
            mix: 1.0,
            gain_db: 0.0,
        }],
        vec![],
        vec![],
        vec![],
    ));
    assert!(
        wet.samples.len() > dry.samples.len() + 10_000,
        "IR tail should extend render: dry={} wet={}",
        dry.samples.len(),
        wet.samples.len()
    );
    assert!(wet.samples.iter().all(|s| s.is_finite()));
    assert!(
        wet.samples[..dry.samples.len()]
            .iter()
            .any(|s| s.abs() > 1e-3)
    );
    let tail = &wet.samples[dry.samples.len()..];
    let tail_rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
    assert!(
        tail_rms > 1e-4,
        "expected nonzero resampled IR tail energy, got {tail_rms}"
    );

    let stereo_path = temp_ir_path("stereo");
    write_test_ir_wav(&stereo_path, 44100, 2, &[0.5, 0.25]);
    let stereo = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: stereo_path.to_string_lossy().to_string(),
            mix: 1.0,
            gain_db: 0.0,
        }],
        vec![],
        vec![],
        vec![],
    ));
    let mut left_energy = 0.0_f64;
    let mut right_energy = 0.0_f64;
    for i in (0..stereo.samples.len()).step_by(2) {
        left_energy += (stereo.samples[i] as f64).powi(2);
        right_energy += (stereo.samples[i + 1] as f64).powi(2);
    }
    let ratio = (left_energy / right_energy).sqrt();
    assert!(
        (ratio - 2.0).abs() < 0.02,
        "stereo IR channels should scale independently, ratio={ratio}"
    );
    let _ = std::fs::remove_file(&long_path);
    let _ = std::fs::remove_file(&stereo_path);
}

#[test]
fn test_convolution_missing_ir_bypass_serde_and_determinism() {
    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let missing = compile_song(&make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: "assets/ir/does_not_exist.wav".to_string(),
            mix: 1.0,
            gain_db: 0.0,
        }],
        vec![],
        vec![],
        vec![],
    ));
    assert_eq!(dry.samples, missing.samples);

    let fx: FxConfig =
        serde_json::from_value(json!({"type":"convolve","ir_path":"cab.wav","mix":0.75}))
            .expect("convolve FX should deserialize with default gain_db");
    assert_eq!(
        fx,
        FxConfig::Convolve {
            ir_path: "cab.wav".to_string(),
            mix: 0.75,
            gain_db: 0.0,
        }
    );
    let serialized = serde_json::to_value(&fx).unwrap();
    assert_eq!(serialized["type"], "convolve");
    assert_eq!(serialized["gain_db"], 0.0);
    assert_eq!(serialized["mix"], 0.75);

    let ir_path = temp_ir_path("determinism");
    write_test_ir_wav(&ir_path, 44100, 1, &[0.4, -0.2, 0.1, 0.05]);
    let ir_str = ir_path.to_string_lossy().to_string();
    let song = make_tone_song(
        69,
        1.0,
        vec![FxConfig::Convolve {
            ir_path: ir_str.clone(),
            mix: 0.8,
            gain_db: -3.0,
        }],
        vec![Send {
            tap: SendTap::PostFader,
            bus: "room".to_string(),
            amount: 0.4,
        }],
        vec![Bus {
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "room".to_string(),
            fx: vec![FxConfig::Convolve {
                ir_path: ir_str,
                mix: 1.0,
                gain_db: -6.0,
            }],
        }],
        vec![FxConfig::SoftClip],
    );
    let first = compile_song(&song);
    let second = compile_song(&song);
    assert_eq!(first.samples, second.samples);
    assert!(first.samples.iter().all(|s| s.is_finite()));
    let _ = std::fs::remove_file(&ir_path);
}

fn pcm16(value: f32) -> f32 {
    ((value * 32767.0).round() as i16) as f32 / 32767.0
}

fn constant_wav(path: &std::path::Path, sample_rate: u32, value: f32, frames: usize) {
    write_test_ir_wav(path, sample_rate, 1, &vec![value; frames]);
}

fn sampler_song(zones: Vec<SampleZone>, events: Vec<NoteEvent>) -> Song {
    Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        buses: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "sampler_track".to_string(),
            instrument: InstrumentConfig::Sampler { zones },
            fx: Vec::new(),
            sends: Vec::new(),
            clips: Vec::new(),
            events,
        }],
    }
}

fn stereo_at_sec(samples: &[f32], sec: f32) -> (f32, f32) {
    let idx = (sec * 44100.0).round() as usize * 2;
    (samples[idx], samples[idx + 1])
}

#[test]
fn test_sampler_single_zone_matches_sample_and_serde_defaults() {
    let instrument: InstrumentConfig =
        serde_json::from_str(r#"{"zones":[{"wav_path":"zone.wav"}]}"#)
            .expect("sampler JSON should deserialize");
    assert_eq!(
        instrument,
        InstrumentConfig::Sampler {
            zones: vec![SampleZone {
                wav_path: "zone.wav".to_string(),
                ..Default::default()
            }],
        }
    );
    match &instrument {
        InstrumentConfig::Sampler { zones } => {
            let z = &zones[0];
            assert_eq!(z.root_midi, 60);
            assert_eq!(z.key_min, 0);
            assert_eq!(z.key_max, 127);
            assert_eq!(z.vel_min, 0.0);
            assert_eq!(z.vel_max, 1.0);
            assert_eq!(z.round_robin_group, None);
            assert_eq!(z.round_robin_index, 0);
            assert_eq!(z.gain_db, 0.0);
            assert_eq!(z.pan, 0.0);
            assert_eq!(z.tune_cents, 0.0);
        }
        _ => panic!("expected sampler variant"),
    }

    let legacy: InstrumentConfig =
        serde_json::from_str(r#"{"wav_path":"legacy.wav","root_midi":60}"#)
            .expect("legacy sample JSON must still deserialize");
    assert!(matches!(legacy, InstrumentConfig::Sample { .. }));

    // 22.05 kHz source exercises per-zone auto-resampling parity with legacy Sample.
    let wav_path = temp_ir_path("sampler_parity");
    let frames: Vec<f32> = (0..6000)
        .map(|i| {
            let t = i as f32 / 22050.0;
            0.4 * (2.0 * PI * 330.0 * t).sin() + 0.1
        })
        .collect();
    write_test_ir_wav(&wav_path, 22050, 1, &frames);
    let wav_str = wav_path.to_string_lossy().to_string();

    let events = vec![
        NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 60,
            chord_notes: Some(vec![60, 64, 67]),
            velocity: 0.7,
            slide_to_midi: Some(62),
            glide_beats: Some(0.25),
            sustain: None,
            ..Default::default()
        },
        NoteEvent {
            start_beats: 0.75,
            duration_beats: 0.5,
            midi_note: 72,
            velocity: 0.85,
            ..Default::default()
        },
    ];
    let sampled = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        buses: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            id: "legacy".to_string(),
            instrument: InstrumentConfig::Sample {
                wav_path: wav_str.clone(),
                root_midi: 60,
            },
            fx: Vec::new(),
            sends: Vec::new(),
            clips: Vec::new(),
            events: events.clone(),
        }],
    };
    let sampler = sampler_song(
        vec![SampleZone {
            wav_path: wav_str.clone(),
            ..Default::default()
        }],
        events,
    );

    assert_eq!(
        compile_song(&sampled).samples,
        compile_song(&sampler).samples
    );

    let json = serde_json::to_string(&sampler).unwrap();
    let roundtrip: Song = serde_json::from_str(&json).unwrap();
    assert_eq!(roundtrip, sampler);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        value["tracks"][0]["instrument"]["zones"][0]["wav_path"],
        wav_str
    );
    let _ = std::fs::remove_file(&wav_path);
}

#[test]
fn test_sampler_key_zones_velocity_layers_and_stacking() {
    let low_path = temp_ir_path("sampler_low");
    let high_path = temp_ir_path("sampler_high");
    let soft_path = temp_ir_path("sampler_soft");
    let hard_path = temp_ir_path("sampler_hard");
    let stack_a_path = temp_ir_path("sampler_stack_a");
    let stack_b_path = temp_ir_path("sampler_stack_b");
    constant_wav(&low_path, 44100, 0.1, 8820);
    constant_wav(&high_path, 44100, 0.2, 8820);
    constant_wav(&soft_path, 44100, 0.3, 8820);
    constant_wav(&hard_path, 44100, 0.6, 8820);
    constant_wav(&stack_a_path, 44100, 0.05, 8820);
    constant_wav(&stack_b_path, 44100, 0.07, 8820);

    let key_song = sampler_song(
        vec![
            SampleZone {
                wav_path: low_path.to_string_lossy().to_string(),
                root_midi: 36,
                key_min: 36,
                key_max: 48,
                ..Default::default()
            },
            SampleZone {
                wav_path: high_path.to_string_lossy().to_string(),
                root_midi: 60,
                key_min: 49,
                key_max: 72,
                ..Default::default()
            },
        ],
        vec![
            NoteEvent {
                start_beats: 0.0,
                duration_beats: 0.5,
                midi_note: 40,
                velocity: 0.8,
                ..Default::default()
            },
            NoteEvent {
                start_beats: 1.0,
                duration_beats: 0.5,
                midi_note: 60,
                velocity: 0.8,
                ..Default::default()
            },
        ],
    );
    let key_audio = compile_song(&key_song);
    let (l0, r0) = stereo_at_sec(&key_audio.samples, 0.1);
    let (l1, r1) = stereo_at_sec(&key_audio.samples, 0.6);
    let low_expected = pcm16(0.1) * 0.8;
    let high_expected = pcm16(0.2) * 0.8;
    assert!((l0 - low_expected).abs() < 1e-5 && (r0 - low_expected).abs() < 1e-5);
    assert!((l1 - high_expected).abs() < 1e-5 && (r1 - high_expected).abs() < 1e-5);

    let vel_song = sampler_song(
        vec![
            SampleZone {
                wav_path: soft_path.to_string_lossy().to_string(),
                vel_min: 0.0,
                vel_max: 0.5,
                ..Default::default()
            },
            SampleZone {
                wav_path: hard_path.to_string_lossy().to_string(),
                vel_min: 0.5,
                vel_max: 1.0,
                ..Default::default()
            },
        ],
        vec![
            NoteEvent {
                start_beats: 0.0,
                duration_beats: 0.5,
                midi_note: 60,
                velocity: 0.25,
                ..Default::default()
            },
            NoteEvent {
                start_beats: 1.0,
                duration_beats: 0.5,
                midi_note: 60,
                velocity: 0.75,
                ..Default::default()
            },
        ],
    );
    let vel_audio = compile_song(&vel_song);
    let (soft_l, _) = stereo_at_sec(&vel_audio.samples, 0.1);
    let (hard_l, _) = stereo_at_sec(&vel_audio.samples, 0.6);
    assert!((soft_l - pcm16(0.3) * 0.25).abs() < 1e-5);
    assert!((hard_l - pcm16(0.6) * 0.75).abs() < 1e-5);

    let stack_song = sampler_song(
        vec![
            SampleZone {
                wav_path: stack_a_path.to_string_lossy().to_string(),
                ..Default::default()
            },
            SampleZone {
                wav_path: stack_b_path.to_string_lossy().to_string(),
                ..Default::default()
            },
        ],
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 60,
            velocity: 0.8,
            ..Default::default()
        }],
    );
    let stack_audio = compile_song(&stack_song);
    let (stack_l, stack_r) = stereo_at_sec(&stack_audio.samples, 0.1);
    let stack_expected = (pcm16(0.05) + pcm16(0.07)) * 0.8;
    assert!((stack_l - stack_expected).abs() < 1e-5 && (stack_r - stack_expected).abs() < 1e-5);

    let unmatched_song = sampler_song(
        vec![SampleZone {
            wav_path: stack_a_path.to_string_lossy().to_string(),
            key_min: 60,
            key_max: 60,
            ..Default::default()
        }],
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 40,
            velocity: 0.8,
            ..Default::default()
        }],
    );
    let unmatched = compile_song(&unmatched_song);
    assert!(unmatched.samples.iter().all(|s| *s == 0.0));

    for path in [
        low_path,
        high_path,
        soft_path,
        hard_path,
        stack_a_path,
        stack_b_path,
    ] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn test_sampler_round_robin_groups_and_determinism() {
    let values_a = [0.1_f32, 0.2, 0.3];
    let values_b = [0.01_f32, 0.02];
    let mut paths = Vec::new();
    for (idx, value) in values_a.iter().enumerate() {
        let path = temp_ir_path(&format!("sampler_rr_a{idx}"));
        constant_wav(&path, 44100, *value, 4410);
        paths.push(path);
    }
    for (idx, value) in values_b.iter().enumerate() {
        let path = temp_ir_path(&format!("sampler_rr_b{idx}"));
        constant_wav(&path, 44100, *value, 4410);
        paths.push(path);
    }

    let zones = vec![
        // Group A listed out of round_robin_index order: selection sorts by index.
        SampleZone {
            wav_path: paths[1].to_string_lossy().to_string(),
            round_robin_group: Some("hh".to_string()),
            round_robin_index: 1,
            ..Default::default()
        },
        SampleZone {
            wav_path: paths[0].to_string_lossy().to_string(),
            round_robin_group: Some("hh".to_string()),
            round_robin_index: 0,
            ..Default::default()
        },
        SampleZone {
            wav_path: paths[2].to_string_lossy().to_string(),
            round_robin_group: Some("hh".to_string()),
            round_robin_index: 2,
            ..Default::default()
        },
        SampleZone {
            wav_path: paths[3].to_string_lossy().to_string(),
            round_robin_group: Some("snare".to_string()),
            round_robin_index: 0,
            ..Default::default()
        },
        SampleZone {
            wav_path: paths[4].to_string_lossy().to_string(),
            round_robin_group: Some("snare".to_string()),
            round_robin_index: 1,
            ..Default::default()
        },
    ];
    let events: Vec<NoteEvent> = (0..4)
        .map(|i| NoteEvent {
            start_beats: i as f32 * 0.25,
            duration_beats: 0.2,
            midi_note: 60,
            velocity: 0.5,
            ..Default::default()
        })
        .collect();
    let song = sampler_song(zones, events);
    let audio = compile_song(&song);
    let second = compile_song(&song);
    assert_eq!(audio.samples, second.samples);

    let expected_pairs = [
        (pcm16(values_a[0]) + pcm16(values_b[0])) * 0.5,
        (pcm16(values_a[1]) + pcm16(values_b[1])) * 0.5,
        (pcm16(values_a[2]) + pcm16(values_b[0])) * 0.5,
        (pcm16(values_a[0]) + pcm16(values_b[1])) * 0.5,
    ];
    for (i, expected) in expected_pairs.iter().enumerate() {
        let start_sec = i as f32 * 0.25 * 0.5;
        let (l, r) = stereo_at_sec(&audio.samples, start_sec + 0.04);
        assert!(
            (l - expected).abs() < 1e-5 && (r - expected).abs() < 1e-5,
            "round-robin note {i}: got ({l}, {r}) expected {expected}"
        );
    }

    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn test_sampler_tune_pan_gain_and_clamps() {
    let tone_path = temp_ir_path("sampler_tone");
    let frames: Vec<f32> = (0..13230)
        .map(|i| {
            let t = i as f32 / 44100.0;
            0.4 * (2.0 * PI * 330.0 * t).sin() + 0.1
        })
        .collect();
    write_test_ir_wav(&tone_path, 44100, 1, &frames);
    let tone = tone_path.to_string_lossy().to_string();

    let events = vec![
        NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.7,
            midi_note: 60,
            velocity: 0.7,
            ..Default::default()
        },
        NoteEvent {
            start_beats: 0.8,
            duration_beats: 0.7,
            midi_note: 72,
            velocity: 0.6,
            ..Default::default()
        },
    ];
    let root_shifted = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: tone.clone(),
            root_midi: 48,
            ..Default::default()
        }],
        events.clone(),
    ));
    let tune_shifted = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: tone.clone(),
            root_midi: 60,
            tune_cents: 1200.0,
            ..Default::default()
        }],
        events,
    ));
    assert_eq!(root_shifted.samples, tune_shifted.samples);

    let gain_path = temp_ir_path("sampler_gain");
    constant_wav(&gain_path, 44100, 0.25, 8820);
    let gain_wav = gain_path.to_string_lossy().to_string();
    let gain_event = vec![NoteEvent {
        start_beats: 0.0,
        duration_beats: 0.5,
        midi_note: 60,
        velocity: 0.5,
        ..Default::default()
    }];
    let unity = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: gain_wav.clone(),
            ..Default::default()
        }],
        gain_event.clone(),
    ));
    let boosted = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: gain_wav.clone(),
            gain_db: 6.0206,
            ..Default::default()
        }],
        gain_event.clone(),
    ));
    let (unity_l, _) = stereo_at_sec(&unity.samples, 0.1);
    let (boosted_l, _) = stereo_at_sec(&boosted.samples, 0.1);
    assert!((unity_l - pcm16(0.25) * 0.5).abs() < 1e-5);
    assert!((boosted_l / unity_l - 10.0_f32.powf(6.0206 / 20.0)).abs() < 1e-5);

    let pan_left = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: gain_wav.clone(),
            pan: -1.0,
            ..Default::default()
        }],
        gain_event.clone(),
    ));
    let (pan_l, pan_r) = stereo_at_sec(&pan_left.samples, 0.1);
    assert!((pan_l - unity_l * std::f32::consts::SQRT_2).abs() < 1e-5);
    assert!(pan_r.abs() < 1e-6);

    let pan_right = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: gain_wav,
            pan: 1.0,
            ..Default::default()
        }],
        gain_event,
    ));
    let (right_l, right_r) = stereo_at_sec(&pan_right.samples, 0.1);
    assert!(right_l.abs() < 1e-6);
    assert!((right_r - unity_l * std::f32::consts::SQRT_2).abs() < 1e-5);

    let clamped = compile_song(&sampler_song(
        vec![SampleZone {
            wav_path: tone,
            pan: 9.0,
            gain_db: 120.0,
            tune_cents: 99_999.0,
            ..Default::default()
        }],
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 60,
            velocity: 0.8,
            ..Default::default()
        }],
    ));
    assert!(clamped.samples.iter().all(|s| s.is_finite()));
    let _ = std::fs::remove_file(&tone_path);
    let _ = std::fs::remove_file(&gain_path);
}

#[test]
fn test_sampler_missing_zone_warns_bypasses_and_prelint_flags() {
    let valid_path = temp_ir_path("sampler_valid");
    constant_wav(&valid_path, 44100, 0.2, 8820);
    let missing = "assets/samples/auralis_missing_zone_999.wav".to_string();
    let song = sampler_song(
        vec![
            SampleZone {
                wav_path: missing.clone(),
                ..Default::default()
            },
            SampleZone {
                wav_path: valid_path.to_string_lossy().to_string(),
                ..Default::default()
            },
        ],
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 60,
            velocity: 0.8,
            ..Default::default()
        }],
    );
    let first = compile_song(&song);
    let second = compile_song(&song);
    assert_eq!(first.samples, second.samples);
    let (l, r) = stereo_at_sec(&first.samples, 0.1);
    let expected = pcm16(0.2) * 0.8;
    assert!((l - expected).abs() < 1e-5 && (r - expected).abs() < 1e-5);

    let audit = analyze_manifest(&song);
    let missing_findings: Vec<_> = audit
        .findings
        .iter()
        .filter(|f| f.code == "MISSING_ASSET_FILE")
        .collect();
    assert_eq!(missing_findings.len(), 1);
    assert!(missing_findings[0].message.contains("zone 0"));
    assert!(
        missing_findings[0]
            .message
            .contains("auralis_missing_zone_999.wav")
    );

    let all_missing = sampler_song(
        vec![SampleZone {
            wav_path: missing,
            ..Default::default()
        }],
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.5,
            midi_note: 60,
            velocity: 0.8,
            ..Default::default()
        }],
    );
    let silent = compile_song(&all_missing);
    assert!(!silent.samples.is_empty());
    assert!(silent.samples.iter().all(|s| *s == 0.0));
    let _ = std::fs::remove_file(&valid_path);
}

fn neutral_bus(id: &str) -> Bus {
    Bus {
        id: id.to_string(),
        fx: Vec::new(),
        sends: Vec::new(),
        output: None,
        mute: false,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        automation: Vec::new(),
    }
}

fn auto_point(beat: f32, value: f32, curve: AutomationCurve) -> AutomationPoint {
    AutomationPoint { beat, value, curve }
}

fn assert_samples_scaled(actual: &[f32], base: &[f32], factor: f32) {
    assert_eq!(actual.len(), base.len());
    for (i, (a, b)) in actual.iter().zip(base.iter()).enumerate() {
        let expected = b * factor;
        assert!(
            (a - expected).abs() < 1e-5,
            "sample {i}: expected {expected}, got {a} (base {b}, factor {factor})"
        );
    }
}

#[test]
fn test_automation_curves_clamping_and_serde_defaults() {
    let frame = 8192usize;
    let sec = frame as f32 / 44100.0;
    let beat = sec / 0.5;
    let second_frame = 40000usize;
    let second_beat = (second_frame as f32 / 44100.0) / 0.5;

    let dry_song = make_tone_song(69, 2.0, vec![], vec![], vec![], vec![]);
    let dry = compile_song(&dry_song).samples;
    let dry_l = dry[frame * 2];
    assert!(dry_l.abs() > 1e-3, "test frame should not land on a zero");

    let render_gain_lane = |points: Vec<AutomationPoint>| -> Vec<f32> {
        let mut song = make_tone_song(69, 2.0, vec![], vec![], vec![], vec![]);
        song.tracks[0].automation = vec![AutomationLane {
            target: AutomationTarget::GainDb,
            points,
        }];
        compile_song(&song).samples
    };

    // Unsorted points must sort deterministically; linear interpolation per beat.
    let linear = render_gain_lane(vec![
        auto_point(2.0, 6.0, AutomationCurve::Linear),
        auto_point(0.0, -6.0, AutomationCurve::Linear),
        auto_point(0.5, -3.0, AutomationCurve::Linear),
        auto_point(1.0, 0.0, AutomationCurve::Linear),
    ]);
    let expected_db = -6.0 + 3.0 * (beat / 0.5);
    let expected_ratio = 10.0_f32.powf(expected_db / 20.0);
    let got_ratio = linear[frame * 2] / dry_l;
    assert!(
        (got_ratio - expected_ratio).abs() < 2e-3,
        "linear automation ratio expected {expected_ratio}, got {got_ratio}"
    );
    let expected_late_db = 6.0 * (second_beat - 1.0);
    let expected_late = 10.0_f32.powf(expected_late_db / 20.0);
    let got_late = linear[second_frame * 2] / dry[second_frame * 2];
    assert!(
        (got_late - expected_late).abs() < 2e-3,
        "linear later automation expected {expected_late}, got {got_late}"
    );

    // Step curve holds the left point until the next point beat.
    let step = render_gain_lane(vec![
        auto_point(0.0, -6.0, AutomationCurve::Step),
        auto_point(0.5, 0.0, AutomationCurve::Step),
        auto_point(1.0, 3.0, AutomationCurve::Step),
    ]);
    let step_ratio = step[frame * 2] / dry_l;
    let expected_step = 10.0_f32.powf(-6.0 / 20.0);
    assert!(
        (step_ratio - expected_step).abs() < 2e-3,
        "step automation expected {expected_step}, got {step_ratio}"
    );
    let expected_step_late = 10.0_f32.powf(3.0 / 20.0);
    let got_step_late = step[second_frame * 2] / dry[second_frame * 2];
    assert!(
        (got_step_late - expected_step_late).abs() < 2e-3,
        "step automation hold expected {expected_step_late}, got {got_step_late}"
    );

    // Smooth cubic S-curve between points, then hold the last point.
    let smooth = render_gain_lane(vec![
        auto_point(0.0, 0.0, AutomationCurve::Smooth),
        auto_point(1.0, 6.0, AutomationCurve::Smooth),
    ]);
    let t = beat.clamp(0.0, 1.0);
    let smooth_db = 6.0 * t * t * (3.0 - 2.0 * t);
    let expected_smooth = 10.0_f32.powf(smooth_db / 20.0);
    let got_smooth = smooth[frame * 2] / dry_l;
    assert!(
        (got_smooth - expected_smooth).abs() < 2e-3,
        "smooth automation expected {expected_smooth}, got {got_smooth}"
    );
    let expected_hold = 10.0_f32.powf(6.0 / 20.0);
    let got_hold = smooth[second_frame * 2] / dry[second_frame * 2];
    assert!(
        (got_hold - expected_hold).abs() < 2e-3,
        "smooth automation hold expected {expected_hold}, got {got_hold}"
    );

    // Malformed non-finite points are ignored; an empty valid lane is a no-op.
    let invalid = render_gain_lane(vec![
        auto_point(f32::NAN, 1.0, AutomationCurve::Linear),
        auto_point(0.0, f32::INFINITY, AutomationCurve::Linear),
    ]);
    assert_eq!(invalid, dry);

    // Clamping: static/automated gain, pan, and send all clamp identically.
    let clamped_auto = |value: f32| -> Vec<f32> {
        render_gain_lane(vec![auto_point(0.0, value, AutomationCurve::Linear)])
    };
    assert_eq!(clamped_auto(100.0), clamped_auto(36.0));

    let mut gain_hi = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    gain_hi.tracks[0].gain_db = 100.0;
    let mut gain_cap = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    gain_cap.tracks[0].gain_db = 36.0;
    assert_eq!(
        compile_song(&gain_hi).samples,
        compile_song(&gain_cap).samples
    );

    let mut pan_hi = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    pan_hi.tracks[0].pan = 5.0;
    let mut pan_cap = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    pan_cap.tracks[0].pan = 1.0;
    let pan_samples = compile_song(&pan_hi).samples;
    assert_eq!(pan_samples, compile_song(&pan_cap).samples);
    for frame in pan_samples.as_chunks::<2>().0 {
        assert!(frame[0].abs() < 1e-6, "hard-right pan must mute left");
    }
    assert!(
        pan_samples
            .as_chunks::<2>()
            .0
            .iter()
            .any(|frame| frame[1].abs() > 0.0)
    );

    let mut send_hi = make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            bus: "aux".to_string(),
            amount: 5.0,
            tap: SendTap::PostFader,
        }],
        vec![neutral_bus("aux")],
        vec![],
    );
    let mut send_cap = send_hi.clone();
    send_hi.tracks[0].sends[0].amount = 5.0;
    send_cap.tracks[0].sends[0].amount = 1.0;
    assert_eq!(
        compile_song(&send_hi).samples,
        compile_song(&send_cap).samples
    );

    let mut pan_auto_hi = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    pan_auto_hi.tracks[0].automation = vec![AutomationLane {
        target: AutomationTarget::Pan,
        points: vec![auto_point(0.0, 5.0, AutomationCurve::Linear)],
    }];
    let mut pan_auto_cap = pan_auto_hi.clone();
    pan_auto_cap.tracks[0].automation[0].points[0].value = 1.0;
    assert_eq!(
        compile_song(&pan_auto_hi).samples,
        compile_song(&pan_auto_cap).samples
    );

    // Serde defaults, optional fields, and legacy manifest roundtrip.
    let send: Send = serde_json::from_str(r#"{"bus":"aux","amount":0.25}"#).unwrap();
    assert_eq!(send.tap, SendTap::PostFader);
    let lane: AutomationLane = serde_json::from_str(
        r#"{"target":{"type":"send","bus":"aux"},"points":[{"beat":0.0,"value":0.5}]}"#,
    )
    .unwrap();
    assert_eq!(lane.points[0].curve, AutomationCurve::Linear);
    let parsed: Song = serde_json::from_str(
        r#"{
            "tempo":120.0,
            "time_signature":[4,4],
            "master_gain_db":-3.0,
            "master_pan":0.25,
            "master_automation":[
                {"target":{"type":"pan"},"points":[{"beat":0.0,"value":0.5,"curve":"smooth"}]}
            ],
            "buses":[
                {
                    "id":"aux",
                    "output":"sub",
                    "gain_db":-2.0,
                    "pan":0.1,
                    "sends":[{"bus":"sub","amount":0.2}],
                    "automation":[
                        {"target":{"type":"gain_db"},"points":[{"beat":1.0,"value":-6.0,"curve":"step"}]}
                    ]
                },
                {
                    "id":"sub",
                    "sends":[{"bus":"aux","amount":0.1,"tap":"pre_fader"}]
                }
            ],
            "tracks":[
                {
                    "id":"t",
                    "instrument":{"waveform":"sine"},
                    "output":"aux",
                    "gain_db":-1.5,
                    "pan":0.2,
                    "automation":[
                        {"target":{"type":"send","bus":"aux"},"points":[{"beat":0.0,"value":0.7}]}
                    ]
                }
            ]
        }"#,
    )
    .unwrap();
    assert_eq!(parsed.master_gain_db, -3.0);
    assert_eq!(parsed.master_pan, 0.25);
    assert_eq!(parsed.master_automation[0].target, AutomationTarget::Pan);
    assert_eq!(
        parsed.master_automation[0].points[0].curve,
        AutomationCurve::Smooth
    );
    assert_eq!(parsed.buses[0].output.as_deref(), Some("sub"));
    assert_eq!(parsed.buses[0].gain_db, -2.0);
    assert_eq!(parsed.buses[0].pan, 0.1);
    assert_eq!(parsed.buses[0].sends[0].tap, SendTap::PostFader);
    assert_eq!(
        parsed.buses[0].automation[0].points[0].curve,
        AutomationCurve::Step
    );
    assert_eq!(parsed.buses[1].sends[0].tap, SendTap::PreFader);
    assert_eq!(parsed.tracks[0].output.as_deref(), Some("aux"));
    assert_eq!(parsed.tracks[0].gain_db, -1.5);
    assert_eq!(parsed.tracks[0].pan, 0.2);
    assert_eq!(
        parsed.tracks[0].automation[0].target,
        AutomationTarget::Send {
            bus: "aux".to_string()
        }
    );
    assert_eq!(
        parsed.tracks[0].automation[0].points[0].curve,
        AutomationCurve::Linear
    );
    let reparsed: Song = serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
    assert_eq!(parsed, reparsed);

    let legacy: Song = serde_json::from_str(
        r#"{"tempo":120.0,"time_signature":[4,4],"tracks":[{"id":"t","instrument":{"waveform":"sine"}}]}"#,
    )
    .unwrap();
    let legacy_value = serde_json::to_value(&legacy).unwrap();
    assert!(legacy_value.get("master_gain_db").is_none());
    assert!(legacy_value.get("master_pan").is_none());
    assert!(legacy_value.get("master_automation").is_none());
    let legacy_track = &legacy_value["tracks"][0];
    assert!(legacy_track.get("output").is_none());
    assert!(legacy_track.get("gain_db").is_none());
    assert!(legacy_track.get("pan").is_none());
    assert!(legacy_track.get("automation").is_none());
}

#[test]
fn test_channel_strip_gain_pan_master_and_stems() {
    let dry_song = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    let dry = compile_song(&dry_song).samples;
    let g = 10.0_f32.powf(-6.0 / 20.0);
    let sqrt2 = std::f32::consts::SQRT_2;

    let mut track_gain_song = dry_song.clone();
    track_gain_song.tracks[0].gain_db = -6.0;
    let track_gain = compile_song(&track_gain_song).samples;
    assert_samples_scaled(&track_gain, &dry, g);

    let (mix, stems) = compile_song_with_stems(&track_gain_song);
    assert_eq!(mix.samples, track_gain);
    assert_eq!(stems.len(), 1);
    assert_eq!(stems[0].1.samples, track_gain);

    let mut track_pan_song = dry_song.clone();
    track_pan_song.tracks[0].pan = 1.0;
    let track_pan = compile_song(&track_pan_song).samples;
    for (i, frame) in track_pan.as_chunks::<2>().0.iter().enumerate() {
        let (l, r) = (frame[0], frame[1]);
        assert!(
            l.abs() < 1e-6,
            "track pan +1 left must be silent at frame {i}"
        );
        let expected_r = dry[i * 2 + 1] * sqrt2;
        assert!((r - expected_r).abs() < 1e-5);
    }

    let mut master_gain_song = dry_song.clone();
    master_gain_song.master_gain_db = -6.0;
    assert_samples_scaled(&compile_song(&master_gain_song).samples, &dry, g);

    let mut master_pan_song = dry_song.clone();
    master_pan_song.master_pan = 1.0;
    let master_pan = compile_song(&master_pan_song).samples;
    for (i, frame) in master_pan.as_chunks::<2>().0.iter().enumerate() {
        let (l, r) = (frame[0], frame[1]);
        assert!(
            l.abs() < 1e-6,
            "master pan +1 left must be silent at frame {i}"
        );
        let expected_r = dry[i * 2 + 1] * sqrt2;
        assert!((r - expected_r).abs() < 1e-5);
    }

    let mut bus_song = dry_song.clone();
    bus_song.tracks[0].output = Some("group".to_string());
    let mut group = neutral_bus("group");
    group.gain_db = -6.0;
    group.pan = 1.0;
    bus_song.buses = vec![group];
    let (bus_mix, bus_stems) = compile_song_with_stems(&bus_song);
    assert_eq!(bus_stems[0].1.samples, dry);
    let bus_factor = g * sqrt2;
    for (i, frame) in bus_mix.samples.as_chunks::<2>().0.iter().enumerate() {
        let (l, r) = (frame[0], frame[1]);
        assert!(
            l.abs() < 1e-6,
            "bus pan +1 left must be silent at frame {i}"
        );
        let expected_r = dry[i * 2 + 1] * bus_factor;
        assert!((r - expected_r).abs() < 1e-5);
    }
}

#[test]
fn test_send_taps_and_send_amount_automation() {
    let dry = compile_song(&make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]));
    let g = 10.0_f32.powf(-6.0 / 20.0);

    let mut song = make_tone_song(
        69,
        1.0,
        vec![FxConfig::Gain { gain_db: -6.0 }],
        vec![
            Send {
                bus: "pre".to_string(),
                amount: 1.0,
                tap: SendTap::PreFader,
            },
            Send {
                bus: "post".to_string(),
                amount: 1.0,
                tap: SendTap::PostFader,
            },
        ],
        vec![neutral_bus("pre"), neutral_bus("post")],
        vec![],
    );
    song.tracks[0].gain_db = -6.0;
    let rendered = compile_song(&song);
    // pre taps post-FX/pre-strip (g), post taps post-strip (g*g), main is g*g.
    assert_samples_scaled(&rendered.samples, &dry.samples, g + 2.0 * g * g);

    let static_send = make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            bus: "aux".to_string(),
            amount: 1.0,
            tap: SendTap::PostFader,
        }],
        vec![neutral_bus("aux")],
        vec![],
    );
    let mut automated_send = make_tone_song(
        69,
        1.0,
        vec![],
        vec![Send {
            bus: "aux".to_string(),
            amount: 0.0,
            tap: SendTap::PostFader,
        }],
        vec![neutral_bus("aux")],
        vec![],
    );
    automated_send.tracks[0].automation = vec![AutomationLane {
        target: AutomationTarget::Send {
            bus: "aux".to_string(),
        },
        points: vec![auto_point(0.0, 1.0, AutomationCurve::Linear)],
    }];
    assert_eq!(
        compile_song(&static_send).samples,
        compile_song(&automated_send).samples,
        "automated send amount must override static amount"
    );

    // Unknown send target is ignored and leaves the dry signal intact.
    let mut bad_send = static_send.clone();
    bad_send.tracks[0].sends = vec![Send {
        bus: "missing".to_string(),
        amount: 1.0,
        tap: SendTap::PostFader,
    }];
    bad_send.buses.clear();
    assert_eq!(compile_song(&bad_send).samples, dry.samples);
}

#[test]
fn test_bus_groups_dag_order_cycles_and_unknown_fallback() {
    let dry_song = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    let dry = compile_song(&dry_song);
    let g = 10.0_f32.powf(-6.0 / 20.0);

    // Track routed through a neutral group bus stays bit-identical.
    let mut group_song = dry_song.clone();
    group_song.tracks[0].output = Some("group".to_string());
    group_song.buses = vec![neutral_bus("group")];
    assert_samples_scaled(&compile_song(&group_song).samples, &dry.samples, 1.0);

    // Bus dependency order overrides manifest order (A->B with B listed first).
    let mut dag_song = dry_song.clone();
    dag_song.tracks[0].output = Some("A".to_string());
    let mut bus_a = neutral_bus("A");
    bus_a.output = Some("B".to_string());
    bus_a.fx = vec![FxConfig::Gain { gain_db: -6.0 }];
    let mut bus_b = neutral_bus("B");
    bus_b.fx = vec![FxConfig::Gain { gain_db: -6.0 }];

    dag_song.buses = vec![bus_b.clone(), bus_a.clone()];
    let rendered_ba = compile_song(&dag_song);
    dag_song.buses = vec![bus_a.clone(), bus_b.clone()];
    let rendered_ab = compile_song(&dag_song);
    assert_eq!(rendered_ba.samples, rendered_ab.samples);
    assert_samples_scaled(&rendered_ba.samples, &dry.samples, g * g);
    assert_eq!(rendered_ba.samples, compile_song(&dag_song).samples);

    // A cycle edge is dropped deterministically in manifest order, yielding the
    // same single-pass chain as a non-cyclic A->B routing.
    let mut chain_song = dry_song.clone();
    chain_song.tracks[0].output = Some("A".to_string());
    let mut a_to_b = neutral_bus("A");
    a_to_b.output = Some("B".to_string());
    let mut b_to_none = neutral_bus("B");
    chain_song.buses = vec![a_to_b.clone(), b_to_none.clone()];
    let chain = compile_song(&chain_song);
    b_to_none.output = Some("A".to_string());
    let mut cyclic_song = chain_song.clone();
    cyclic_song.buses = vec![a_to_b, b_to_none];
    let cyclic_first = compile_song(&cyclic_song);
    let cyclic_second = compile_song(&cyclic_song);
    assert_eq!(cyclic_first.samples, chain.samples);
    assert_eq!(cyclic_first.samples, cyclic_second.samples);
    assert!(cyclic_first.samples.iter().all(|s| s.is_finite()));

    // Unknown main output targets warn and route to master.
    let mut unknown_track_output = dry_song.clone();
    unknown_track_output.tracks[0].output = Some("missing".to_string());
    assert_samples_scaled(
        &compile_song(&unknown_track_output).samples,
        &dry.samples,
        1.0,
    );
    let mut unknown_bus_output = dry_song.clone();
    unknown_bus_output.tracks[0].output = Some("A".to_string());
    let mut bus_unknown = neutral_bus("A");
    bus_unknown.output = Some("missing".to_string());
    unknown_bus_output.buses = vec![bus_unknown];
    assert_samples_scaled(
        &compile_song(&unknown_bus_output).samples,
        &dry.samples,
        1.0,
    );
}

#[test]
fn test_prelint_unknown_routing_and_automation_targets() {
    let mut song = make_tone_song(
        69,
        0.5,
        vec![],
        vec![Send {
            bus: "missing_send".to_string(),
            amount: 0.5,
            tap: SendTap::PostFader,
        }],
        vec![],
        vec![],
    );
    song.tracks[0].output = Some("missing_out".to_string());
    song.tracks[0].automation = vec![AutomationLane {
        target: AutomationTarget::Send {
            bus: "missing_auto".to_string(),
        },
        points: vec![auto_point(0.0, 0.5, AutomationCurve::Linear)],
    }];
    let mut bus = neutral_bus("aux");
    bus.output = Some("missing_bus_out".to_string());
    bus.sends = vec![Send {
        bus: "missing_bus_send".to_string(),
        amount: 0.5,
        tap: SendTap::PreFader,
    }];
    bus.automation = vec![AutomationLane {
        target: AutomationTarget::Send {
            bus: "missing_bus_auto".to_string(),
        },
        points: vec![auto_point(0.0, 0.5, AutomationCurve::Linear)],
    }];
    song.buses = vec![bus];
    song.master_automation = vec![AutomationLane {
        target: AutomationTarget::Send {
            bus: "missing_master".to_string(),
        },
        points: vec![auto_point(0.0, 0.5, AutomationCurve::Linear)],
    }];

    let audit = analyze_manifest(&song);
    let count = |code: &str| audit.findings.iter().filter(|f| f.code == code).count();
    assert_eq!(count("UNKNOWN_ROUTING_TARGET"), 2);
    assert_eq!(count("UNKNOWN_SEND_BUS"), 2);
    assert_eq!(count("UNKNOWN_AUTOMATION_TARGET"), 3);
}

#[test]
fn test_bs1770_lufs_true_peak_and_lra_telemetry() {
    let sr = 44100u32;
    let frames = sr as usize * 4;
    // 997 Hz mono sine at -23.0 dBFS RMS (amp = sqrt(2) * 10^(-23/20))
    let amp = std::f32::consts::SQRT_2 * 10.0_f32.powf(-23.0 / 20.0);
    let mono_sine: Vec<f32> = (0..frames)
        .map(|i| amp * (2.0 * PI * 997.0 * i as f32 / sr as f32).sin())
        .collect();
    let t_mono = analyze_audio(&mono_sine, sr, 1, None);
    assert!(
        (t_mono.integrated_lufs - (-23.0)).abs() < 0.25,
        "Expected ~-23.0 LUFS for mono 997 Hz -23 dBFS RMS sine, got {}",
        t_mono.integrated_lufs
    );
    assert!(
        (t_mono.short_term_max_lufs - (-23.0)).abs() < 0.25,
        "Expected ~-23.0 short-term LUFS, got {}",
        t_mono.short_term_max_lufs
    );
    assert!(
        t_mono.lra_lu < 0.5,
        "Steady sine LRA should be <0.5 LU, got {}",
        t_mono.lra_lu
    );

    // Dynamic stereo signal: 3.5s quiet (-28 dBFS) + 3.5s loud (-10 dBFS) -> large LRA
    let half = sr as usize * 7 / 2;
    let mut dynamic_stereo = Vec::with_capacity(half * 4);
    for i in 0..half {
        let s = 0.04 * (2.0 * PI * 440.0 * i as f32 / sr as f32).sin();
        dynamic_stereo.push(s);
        dynamic_stereo.push(s);
    }
    for i in 0..half {
        let s = 0.35 * (2.0 * PI * 440.0 * i as f32 / sr as f32).sin();
        dynamic_stereo.push(s);
        dynamic_stereo.push(s);
    }
    let t_dyn = analyze_audio(&dynamic_stereo, sr, 2, None);
    assert!(
        t_dyn.lra_lu > 5.0,
        "Dynamic mix should have LRA > 5.0 LU, got {}",
        t_dyn.lra_lu
    );

    // Inter-sample peak > 0 dBTP while sample peak stays < 0.999
    let sr_tp = 48000u32;
    let freq_tp = sr_tp as f32 / 4.0;
    let phase = PI / 4.0;
    let mut intersample = Vec::with_capacity(sr_tp as usize);
    for i in 0..sr_tp as usize {
        // Peak sample = 0.92 * sin(pi/4 + n*pi/2) = +/- 0.6505, true peak = 0.92 -> wait: scale 1.25 * 0.707 = 0.884 sample peak, 1.25 true peak!
        let s = 1.20 * (2.0 * PI * freq_tp * i as f32 / sr_tp as f32 + phase).sin();
        intersample.push(s);
        intersample.push(s);
    }
    let t_isp = analyze_audio(&intersample, sr_tp, 2, None);
    assert!(!t_isp.is_clipping, "Sample peak should be < 0.999");
    assert!(
        t_isp.true_peak_dbtp > 0.5,
        "Expected inter-sample true peak > 0.5 dBTP, got {}",
        t_isp.true_peak_dbtp
    );
    assert!(
        t_isp
            .diagnostics
            .contains(&"TRUE_PEAK_CLIPPING".to_string()),
        "Expected TRUE_PEAK_CLIPPING diagnostic, got {:?}",
        t_isp.diagnostics
    );
}

#[test]
fn test_limiter_ceiling_and_master_target_lufs() {
    // 1. Limiter enforces true-peak ceiling under heavy drive and stays deterministic
    let hot_song = make_tone_song(
        69,
        2.0,
        vec![FxConfig::Gain { gain_db: 12.0 }],
        vec![],
        vec![],
        vec![FxConfig::Limiter {
            ceiling_dbtp: -1.5,
            release_sec: 0.08,
            lookahead_ms: 5.0,
            gain_db: 6.0,
        }],
    );
    let rendered_a = compile_song(&hot_song);
    let rendered_b = compile_song(&hot_song);
    assert_eq!(rendered_a.samples, rendered_b.samples);
    let tel_hot = analyze_audio(
        &rendered_a.samples,
        rendered_a.sample_rate,
        rendered_a.channels,
        None,
    );
    assert!(
        tel_hot.true_peak_dbtp <= -1.48,
        "Limiter violated -1.5 dBTP ceiling: {} dBTP",
        tel_hot.true_peak_dbtp
    );
    assert!(!tel_hot.is_clipping);
    assert!(
        !tel_hot
            .diagnostics
            .contains(&"TRUE_PEAK_CLIPPING".to_string())
    );

    // 2. master_target_lufs trims to target LUFS while protecting -1.0 dBTP true peak
    let mut target_song = make_tone_song(60, 2.0, vec![], vec![], vec![], vec![]);
    target_song.tracks[0].events[0].velocity = 0.25;
    target_song.master_target_lufs = Some(-14.0);
    let target_rendered = compile_song(&target_song);
    let tel_target = analyze_audio(
        &target_rendered.samples,
        target_rendered.sample_rate,
        target_rendered.channels,
        None,
    );
    assert!(
        (tel_target.integrated_lufs - (-14.0)).abs() < 0.6,
        "Expected ~-14.0 LUFS, got {}",
        tel_target.integrated_lufs
    );
    assert!(
        tel_target.true_peak_dbtp <= -0.98,
        "Target LUFS safety limiter exceeded -1.0 dBTP: {}",
        tel_target.true_peak_dbtp
    );

    // 3. Serde defaults & legacy JSON parity
    let parsed_lim: FxConfig =
        serde_json::from_str(r#"{"type":"limiter"}"#).expect("parse default limiter");
    assert_eq!(
        parsed_lim,
        FxConfig::Limiter {
            ceiling_dbtp: -1.0,
            release_sec: 0.1,
            lookahead_ms: 5.0,
            gain_db: 0.0,
        }
    );
    let mut clean_song = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    clean_song.master_target_lufs = None;
    let json_val = serde_json::to_value(&clean_song).expect("serialize song");
    assert!(json_val.get("master_target_lufs").is_none());

    // 4. PreLint recognizes Limiter as valid master_fx dynamics
    let mut multi = make_tone_song(
        60,
        1.0,
        vec![],
        vec![],
        vec![],
        vec![FxConfig::Limiter {
            ceiling_dbtp: -1.0,
            release_sec: 0.1,
            lookahead_ms: 5.0,
            gain_db: 0.0,
        }],
    );
    let t2 = multi.tracks[0].clone();
    let mut t3 = multi.tracks[0].clone();
    t3.id = "t3".to_string();
    let mut t2b = t2;
    t2b.id = "t2".to_string();
    multi.tracks.push(t2b);
    multi.tracks.push(t3);
    let audit = analyze_manifest(&multi);
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.code == "MISSING_MASTER_DYNAMICS"),
        "Limiter should satisfy MISSING_MASTER_DYNAMICS"
    );
}

#[test]
fn test_synth_timbre_pwm_sub_osc_noise_and_click() {
    let base_song = make_tone_song(69, 1.0, vec![], vec![], vec![], vec![]);
    let base_json = serde_json::to_value(&base_song).expect("serialize base song");
    assert!(base_json["tracks"][0]["instrument"].get("timbre").is_none());

    let mut sub_song = base_song.clone();
    if let InstrumentConfig::Synth { timbre, .. } = &mut sub_song.tracks[0].instrument {
        *timbre = Some(SynthTimbre {
            sub_osc_mix: 0.8,
            noise_mix: 0.0,
            transient_click: 0.0,
            pwm_duty: None,
        });
    }
    let mut bright_noise_song = base_song.clone();
    if let InstrumentConfig::Synth { timbre, .. } = &mut bright_noise_song.tracks[0].instrument {
        *timbre = Some(SynthTimbre {
            sub_osc_mix: 0.0,
            noise_mix: 0.45,
            transient_click: 0.8,
            pwm_duty: None,
        });
    }
    let mut pwm_song = base_song.clone();
    pwm_song.tracks[0].instrument = InstrumentConfig::Synth {
        waveform: Waveform::Square,
        adsr: Adsr::default(),
        pitch_env: None,
        unison: None,
        lfo: None,
        fm: None,
        filter_env: None,
        timbre: Some(SynthTimbre {
            sub_osc_mix: 0.0,
            noise_mix: 0.0,
            transient_click: 0.0,
            pwm_duty: Some(0.22),
        }),
    };

    let base_audio = compile_song(&base_song);
    let sub_audio = compile_song(&sub_song);
    let noise_audio = compile_song(&bright_noise_song);
    let pwm_audio = compile_song(&pwm_song);
    assert_eq!(pwm_audio.samples, compile_song(&pwm_song).samples);

    let t_base = analyze_audio(&base_audio.samples, base_audio.sample_rate, 2, None);
    let t_sub = analyze_audio(&sub_audio.samples, sub_audio.sample_rate, 2, None);
    let t_noise = analyze_audio(&noise_audio.samples, noise_audio.sample_rate, 2, None);
    assert!(t_sub.spectral_bands.sub_bass_ratio > t_base.spectral_bands.sub_bass_ratio);
    assert!(t_noise.spectral_bands.high_ratio > t_base.spectral_bands.high_ratio);
    assert!(
        stereo_rms_in_seconds(&noise_audio.samples, 44100, 0.0, 0.008)
            > stereo_rms_in_seconds(&base_audio.samples, 44100, 0.0, 0.008)
    );
    assert_ne!(pwm_audio.samples, base_audio.samples);
}

#[test]
fn test_drum_kit_presets_choke_groups_and_prelint() {
    let parsed: InstrumentConfig =
        serde_json::from_str(r#"{"kit":"analog_808"}"#).expect("parse drum kit");
    assert!(matches!(
        parsed,
        InstrumentConfig::DrumKit {
            kit: DrumKitPreset::Analog808,
            ..
        }
    ));

    let make_drum_song = |kit: DrumKitPreset, events: Vec<NoteEvent>, voices| Song {
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        master_fx: vec![FxConfig::SoftClip],
        tracks: vec![Track {
            id: "drums".to_string(),
            instrument: InstrumentConfig::DrumKit { kit, voices },
            fx: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            clips: Vec::new(),
            events,
        }],
        ..Song::default()
    };

    // Unchoked open hat at beat 0.0 vs choked by closed hat at beat 0.5 (0.25s)
    let open_only = make_drum_song(
        DrumKitPreset::PunchyModern,
        vec![NoteEvent {
            start_beats: 0.0,
            duration_beats: 0.25,
            midi_note: 46,
            velocity: 0.9,
            ..Default::default()
        }],
        BTreeMap::new(),
    );
    let choked = make_drum_song(
        DrumKitPreset::PunchyModern,
        vec![
            NoteEvent {
                start_beats: 0.0,
                duration_beats: 0.25,
                midi_note: 46,
                velocity: 0.9,
                ..Default::default()
            },
            NoteEvent {
                start_beats: 0.5,
                duration_beats: 0.125,
                midi_note: 42,
                velocity: 0.9,
                ..Default::default()
            },
        ],
        BTreeMap::new(),
    );
    let unchoked_audio = compile_song(&open_only);
    let choked_audio = compile_song(&choked);
    assert_eq!(choked_audio.samples, compile_song(&choked).samples);
    let tail_unchoked = stereo_rms_in_seconds(&unchoked_audio.samples, 44100, 0.36, 0.58);
    let tail_choked = stereo_rms_in_seconds(&choked_audio.samples, 44100, 0.36, 0.58);
    assert!(
        tail_choked < tail_unchoked * 0.25,
        "Closed hat should choke open hat tail: choked={tail_choked}, unchoked={tail_unchoked}"
    );

    // Custom voice override + 808/LoFi presets render cleanly and pass prelint without BARE_SYNTH_TIMBRE
    let mut custom_voices = BTreeMap::new();
    custom_voices.insert(
        36,
        DrumVoice {
            body_freq_hz: 48.0,
            pitch_drop_semitones: 24.0,
            body_decay_sec: 0.35,
            click_amount: 0.4,
            ..DrumVoice::default()
        },
    );
    let lofi_song = make_drum_song(
        DrumKitPreset::LofiDusty,
        vec![
            NoteEvent {
                start_beats: 0.0,
                duration_beats: 0.25,
                midi_note: 36,
                velocity: 0.95,
                ..Default::default()
            },
            NoteEvent {
                start_beats: 1.0,
                duration_beats: 0.25,
                midi_note: 38,
                velocity: 0.72,
                ..Default::default()
            },
        ],
        custom_voices,
    );
    let lofi_audio = compile_song(&lofi_song);
    assert!(lofi_audio.samples.iter().any(|&s| s.abs() > 0.05));
    let audit = analyze_manifest(&lofi_song);
    assert!(!audit.findings.iter().any(|f| f.code == "BARE_SYNTH_TIMBRE"));
    assert!(!audit.findings.iter().any(|f| f.code == "UNCARVED_LOW_END"));
}

#[test]
fn test_recipes_catalog_and_mcp_tools() {
    let all = list_recipes(None);
    assert!(all.len() >= 12);
    for recipe in &all {
        match recipe.category {
            RecipeCategory::DrumKit | RecipeCategory::SynthTimbre => {
                let parsed: InstrumentConfig = serde_json::from_value(recipe.snippet_json.clone())
                    .unwrap_or_else(|e| panic!("Invalid instrument recipe {}: {e}", recipe.id));
                if recipe.category == RecipeCategory::DrumKit {
                    assert!(matches!(parsed, InstrumentConfig::DrumKit { .. }));
                } else {
                    assert!(matches!(parsed, InstrumentConfig::Synth { .. }));
                }
            }
            RecipeCategory::MixChain => {
                if recipe.id.starts_with("bus_") {
                    let _: Bus = serde_json::from_value(recipe.snippet_json.clone())
                        .unwrap_or_else(|e| panic!("Invalid bus recipe {}: {e}", recipe.id));
                } else {
                    let _: Vec<FxConfig> = serde_json::from_value(recipe.snippet_json.clone())
                        .unwrap_or_else(|e| panic!("Invalid fx recipe {}: {e}", recipe.id));
                }
            }
            RecipeCategory::Mastering => {
                let master_fx: Vec<FxConfig> =
                    serde_json::from_value(recipe.snippet_json["master_fx"].clone())
                        .unwrap_or_else(|e| panic!("Invalid master_fx {}: {e}", recipe.id));
                assert!(!master_fx.is_empty());
                assert!(
                    recipe.snippet_json["master_target_lufs"].as_f64().is_some()
                        || recipe.snippet_json["master_target_rms_db"]
                            .as_f64()
                            .is_some()
                );
            }
        }
    }
    assert!(get_recipe("master_streaming_14").is_some());

    let list_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list"
    }));
    let names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"auralis_list_recipes"));
    assert!(names.contains(&"auralis_get_recipe"));

    let get_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "auralis_get_recipe",
            "arguments": { "id": "synth_pwm_retro_bass" }
        }
    }));
    let body_text = get_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("mcp text");
    assert!(body_text.contains("synth_pwm_retro_bass"));
    assert!(body_text.contains("pwm_duty"));
}

#[test]
fn test_wav_format_dither_24bit_float32_and_eval_parity() {
    assert_eq!(parse_wav_format("16").unwrap(), WavFormat::Pcm16);
    assert_eq!(parse_wav_format("24").unwrap(), WavFormat::Pcm24);
    assert_eq!(parse_wav_format("f32").unwrap(), WavFormat::Float32);
    assert!(parse_wav_format("mp3").is_err());

    let sr = 44100u32;
    let frames = 2048usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = 0.0002 * (2.0 * PI * 440.0 * i as f32 / sr as f32).sin();
        samples.push(s);
        samples.push(-s);
    }
    let audio = RenderedAudio {
        sample_rate: sr,
        channels: 2,
        samples: samples.clone(),
        loop_samples: Some((128, 1024)),
    };

    let base_dir = std::env::temp_dir();
    let p16 = base_dir.join("auralis_fmt_16.wav");
    let p24 = base_dir.join("auralis_fmt_24.wav");
    let p32 = base_dir.join("auralis_fmt_f32.wav");

    export_wav_with_format(&audio, &p16, WavFormat::Pcm16).expect("export 16");
    export_wav_with_format(&audio, &p24, WavFormat::Pcm24).expect("export 24");
    export_wav_with_format(&audio, &p32, WavFormat::Float32).expect("export f32");

    let (s16, sr16, ch16) = read_wav_samples(&p16).expect("read 16");
    let (s24, sr24, ch24) = read_wav_samples(&p24).expect("read 24");
    let (s32, sr32, ch32) = read_wav_samples(&p32).expect("read f32");

    assert_eq!((sr16, ch16), (sr, 2));
    assert_eq!((sr24, ch24), (sr, 2));
    assert_eq!((sr32, ch32), (sr, 2));
    assert_eq!(s32, samples);

    let max_err_24 = s24
        .iter()
        .zip(samples.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(max_err_24 < 1e-6, "24-bit max error too high: {max_err_24}");

    // Deterministic TPDF 16-bit dither keeps small -74 dBFS signal bounded within ~2 LSB
    let max_err_16 = s16
        .iter()
        .zip(samples.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_err_16 < 1.5e-4,
        "16-bit TPDF error too high: {max_err_16}"
    );

    assert_eq!(read_wav_loop_points(&p16), Some((128, 1024)));
    assert_eq!(read_wav_loop_points(&p24), Some((128, 1024)));
    assert_eq!(read_wav_loop_points(&p32), Some((128, 1024)));

    // Unified MCP eval handles 24-bit and float32 WAVs cleanly
    let eval_24 = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": {
            "name": "auralis_eval_wav",
            "arguments": { "wav_path": p24.to_string_lossy() }
        }
    }));
    assert!(!eval_24["result"]["isError"].as_bool().unwrap_or(false));

    let _ = std::fs::remove_file(p16);
    let _ = std::fs::remove_file(p24);
    let _ = std::fs::remove_file(p32);
}

#[test]
fn test_showcase_daw_modern_dual_gate() {
    let raw = std::fs::read_to_string("examples/showcase_daw_modern.json")
        .expect("read showcase_daw_modern.json");
    let song: Song = serde_json::from_str(&raw).expect("parse showcase_daw_modern.json");
    let audit = analyze_manifest(&song);
    assert!(audit.passed, "findings: {:?}", audit.findings);
    assert_eq!(audit.quality_score, 100);

    let rendered = compile_song(&song);
    let tel = analyze_audio(
        &rendered.samples,
        rendered.sample_rate,
        rendered.channels,
        rendered.loop_samples,
    );
    assert!((tel.integrated_lufs - (-14.0)).abs() < 0.5);
    assert!(tel.true_peak_dbtp <= -1.0);
    assert!(
        tel.diagnostics.is_empty(),
        "diagnostics: {:?}",
        tel.diagnostics
    );
}

fn dominant_freq_hz(samples_mono: &[f32], sample_rate: f32) -> f32 {
    let n = samples_mono.len().next_power_of_two().min(4096);
    if n < 256 || samples_mono.len() < n {
        return 0.0;
    }
    let slice = &samples_mono[..n];
    let mut buffer: Vec<Complex<f32>> = slice
        .iter()
        .enumerate()
        .map(|(i, &s)| {
            let w = 0.5 * (1.0 - (2.0 * PI * i as f32 / n as f32).cos());
            Complex::new(s * w, 0.0)
        })
        .collect();
    let mut planner = FftPlanner::<f32>::new();
    planner.plan_fft_forward(n).process(&mut buffer);
    let bin_hz = sample_rate / n as f32;
    let mut best_bin = 1usize;
    let mut best_mag = 0.0_f32;
    for (k, c) in buffer.iter().enumerate().take(n / 2).skip(1) {
        let mag = c.re * c.re + c.im * c.im;
        if mag > best_mag {
            best_mag = mag;
            best_bin = k;
        }
    }
    best_bin as f32 * bin_hz
}

#[test]
fn test_stem_telemetry_catches_masked_clipping() {
    let song = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: Some(-18.0),
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 120.0,
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: vec![FxConfig::Limiter {
            ceiling_dbtp: -1.0,
            release_sec: 0.05,
            lookahead_ms: 3.0,
            gain_db: 0.0,
        }],
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 6.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "hot_lead".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.05,
                    sustain_level: 1.0,
                    release_sec: 0.02,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: Vec::new(),
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 2.0,
                midi_note: 69,
                velocity: 1.0,
                ..Default::default()
            }],
        }],
    };

    let (master, stems) = compile_song_with_stems(&song);
    let master_tel = analyze_audio(&master.samples, master.sample_rate, master.channels, None);
    assert!(
        !master_tel.is_clipping,
        "master should not clip under target_lufs=-18.0 + limiter"
    );
    assert_eq!(stems.len(), 1);
    let (track_id, stem_audio) = &stems[0];
    let stem_tel = summarize_stem_telemetry(
        track_id,
        "hot_lead.wav",
        &stem_audio.samples,
        stem_audio.sample_rate,
        stem_audio.channels,
        stem_audio.loop_samples,
    );
    assert!(
        stem_tel.is_clipping,
        "raw stem +6 dB sine must report clipping"
    );
    assert!(stem_tel.true_peak_dbtp > 0.0);

    // MCP stems=true path also writes stem and reports WARNING + Stem Telemetry
    let out_dir = std::env::temp_dir().join("auralis_mcp_stem_test");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_wav = out_dir.join("mix.wav");
    let stem_wav = out_dir.join("mix_hot_lead.wav");
    let resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "tools/call",
        "params": {
            "name": "auralis_compile_audio",
            "arguments": {
                "manifest_json": serde_json::to_string(&song).expect("serialize song"),
                "output_wav_path": out_wav.to_string_lossy(),
                "stems": true
            }
        }
    }));
    let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        text.contains("WARNING: Clipping detected on stem(s): hot_lead"),
        "expected stem clipping warning in MCP output: {text}"
    );
    assert!(text.contains("Stem Telemetry:"));
    assert!(stem_wav.exists());
    let _ = std::fs::remove_file(&out_wav);
    let _ = std::fs::remove_file(&stem_wav);
    let _ = std::fs::remove_dir(&out_dir);
}

#[test]
fn test_tail_glide_mode_vs_onset_glide() {
    let song_tail = Song {
        master_gain_db: 0.0,
        master_pan: 0.0,
        master_automation: Vec::new(),
        master_target_lufs: None,
        master_target_rms_db: None,
        tail_trim: None,
        master_output: None,
        buses: Vec::new(),
        tempo: 60.0, // 1 beat = 1.0 sec
        time_signature: (4, 4),
        sample_rate: Some(44100),
        loop_points: None,
        master_fx: Vec::new(),
        patterns: BTreeMap::new(),
        tracks: vec![Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "tail_lead".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.0,
                    sustain_level: 1.0,
                    release_sec: 0.02,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: Vec::new(),
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60, // C4 ~261.6 Hz
                velocity: 0.85,
                slide_to_midi: Some(72), // C5 ~523.25 Hz
                glide_beats: Some(0.25), // glide only in last 0.25s
                glide_mode: GlideMode::Tail,
                ..Default::default()
            }],
        }],
    };
    let rendered = compile_song(&song_tail);
    let left: Vec<f32> = rendered.samples.iter().step_by(2).copied().collect();
    // Window at t=0.20s..0.35s must still hold near C4 (~261.6 Hz)
    let early_f = dominant_freq_hz(&left[8820..15000], 44100.0);
    // Window near end t=0.88s..0.99s must have slid up toward C5 (>450 Hz)
    let tail_f = dominant_freq_hz(&left[38800..43800], 44100.0);
    assert!(
        (early_f - 261.63).abs() < 25.0,
        "expected Tail glide to hold C4 early, got {early_f} Hz"
    );
    assert!(
        tail_f > 420.0,
        "expected Tail glide to bend toward C5 at tail, got {tail_f} Hz"
    );
}

#[test]
fn test_keytracked_filter_envelope_soft_knee_upper_register() {
    let lead_fe = FilterEnvelope {
        start_cutoff_hz: 6200.0,
        end_cutoff_hz: 2200.0,
        decay_sec: 0.22,
        q: 1.0,
    };
    // High register A5 (midi 81) at high velocity (0.95) previously blew past 14.5 kHz
    let scaled = keytracked_filter_envelope(&lead_fe, 0.95, 81, 18_000.0);
    assert!(
        scaled.start_cutoff_hz < 14_000.0 && scaled.start_cutoff_hz > 9_500.0,
        "expected soft-knee cap between 9.5k and 14k Hz, got {}",
        scaled.start_cutoff_hz
    );
}

#[test]
fn test_layered_lead_recipes_and_synth_sf_lint() {
    for id in [
        "synth_lead_layered_body",
        "synth_lead_layered_saw_wide",
        "synth_lead_layered_pluck_top",
    ] {
        let recipe = get_recipe(id).unwrap_or_else(|| panic!("missing recipe {id}"));
        assert_eq!(recipe.category, RecipeCategory::SynthTimbre);
        assert!(recipe.snippet_json.get("waveform").is_some());
    }

    // Mixing unattenuated Synth with SoundFont triggers SYNTH_SOUNDFONT_GAIN_MISMATCH
    let sf2 = resolve_asset_path("assets/soundfonts/TimGM6mb.sf2");
    if sf2.exists() {
        let mut song = build_archetype_song(Archetype::Orchestral, None);
        song.tracks.push(Track {
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            id: "hot_synth".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sawtooth,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: Some(UnisonConfig {
                    voices: 3,
                    detune_cents: 12.0,
                    stereo_spread: 0.5,
                }),
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: Vec::new(),
            clips: Vec::new(),
            events: vec![
                NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 1.0,
                    midi_note: 72,
                    velocity: 0.85,
                    ..Default::default()
                },
                NoteEvent {
                    start_beats: 1.0,
                    duration_beats: 1.0,
                    midi_note: 74,
                    velocity: 0.72,
                    ..Default::default()
                },
            ],
        });
        let audit = analyze_manifest(&song);
        assert!(
            audit
                .findings
                .iter()
                .any(|f| f.code == "SYNTH_SOUNDFONT_GAIN_MISMATCH"),
            "expected SYNTH_SOUNDFONT_GAIN_MISMATCH warning, got {:?}",
            audit.findings
        );
    }
}

#[test]
fn test_inline_recipe_macro_expansion_bit_identical() {
    let recipe_manifest = json!({
        "master_recipe": "master_streaming_14",
        "master_target_lufs": -13.0,
        "tempo": 124.0,
        "time_signature": [4, 4],
        "buses": [
            {
                "recipe": "bus_parallel_drum_smash",
                "gain_db": -4.5
            },
            {
                "recipe": "bus_vocal_hall"
            }
        ],
        "tracks": [
            {
                "id": "kick",
                "instrument": {
                    "recipe": "drum_punchy_modern"
                },
                "sends": [
                    { "bus": "drum_smash", "amount": 0.35 }
                ],
                "events": [
                    { "start_beats": 0.0, "duration_beats": 0.5, "midi_note": 36, "velocity": 0.92 },
                    { "start_beats": 1.0, "duration_beats": 0.5, "midi_note": 42, "velocity": 0.62 }
                ]
            },
            {
                "id": "bass_lead",
                "instrument": {
                    "recipe": "synth_warm_supersaw",
                    "unison": { "voices": 3 }
                },
                "fx": [
                    { "recipe": "track_tight_bass_carve" },
                    { "type": "gain", "gain_db": -1.5 }
                ],
                "sends": [
                    { "bus": "hall_reverb", "amount": 0.2 }
                ],
                "events": [
                    { "start_beats": 0.0, "duration_beats": 1.0, "midi_note": 48, "velocity": 0.85 },
                    { "start_beats": 1.0, "duration_beats": 1.0, "midi_note": 55, "velocity": 0.72 }
                ]
            }
        ]
    });

    let explicit_manifest = json!({
        "master_target_lufs": -13.0,
        "master_fx": get_recipe("master_streaming_14").unwrap().snippet_json["master_fx"].clone(),
        "tempo": 124.0,
        "time_signature": [4, 4],
        "buses": [
            {
                "id": "drum_smash",
                "gain_db": -4.5,
                "fx": get_recipe("bus_parallel_drum_smash").unwrap().snippet_json["fx"].clone()
            },
            get_recipe("bus_vocal_hall").unwrap().snippet_json
        ],
        "tracks": [
            {
                "id": "kick",
                "instrument": { "kit": "punchy_modern" },
                "sends": [
                    { "bus": "drum_smash", "amount": 0.35 }
                ],
                "events": [
                    { "start_beats": 0.0, "duration_beats": 0.5, "midi_note": 36, "velocity": 0.92 },
                    { "start_beats": 1.0, "duration_beats": 0.5, "midi_note": 42, "velocity": 0.62 }
                ]
            },
            {
                "id": "bass_lead",
                "instrument": {
                    "waveform": "sawtooth",
                    "adsr": { "attack_sec": 0.015, "decay_sec": 0.28, "sustain_level": 0.72, "release_sec": 0.35 },
                    "unison": { "voices": 3, "detune_cents": 18.0, "stereo_spread": 0.85 },
                    "lfo": { "rate_hz": 4.8, "depth_semitones": 0.08 },
                    "filter_env": { "start_cutoff_hz": 5200.0, "end_cutoff_hz": 900.0, "decay_sec": 0.45, "q": 1.3 },
                    "timbre": { "sub_osc_mix": 0.22, "noise_mix": 0.03 }
                },
                "fx": [
                    { "type": "highpass", "cutoff_hz": 32.0, "q": 0.707 },
                    { "type": "eq", "bands": [
                        { "type": "peak", "freq_hz": 240.0, "gain_db": -2.5, "q": 1.4 },
                        { "type": "peak", "freq_hz": 850.0, "gain_db": 2.0, "q": 1.1 }
                    ]},
                    { "type": "sidechain", "source_track": "kick", "amount": 0.65, "threshold_db": -22.0, "attack_sec": 0.004, "release_sec": 0.14 },
                    { "type": "gain", "gain_db": -1.5 }
                ],
                "sends": [
                    { "bus": "hall_reverb", "amount": 0.2 }
                ],
                "events": [
                    { "start_beats": 0.0, "duration_beats": 1.0, "midi_note": 48, "velocity": 0.85 },
                    { "start_beats": 1.0, "duration_beats": 1.0, "midi_note": 55, "velocity": 0.72 }
                ]
            }
        ]
    });

    let song_from_recipe = parse_song_json(&recipe_manifest.to_string()).expect("recipe manifest");
    let song_explicit = parse_song_json(&explicit_manifest.to_string()).expect("explicit manifest");
    assert_eq!(song_from_recipe, song_explicit);

    let pcm_recipe = compile_song(&song_from_recipe);
    let pcm_explicit = compile_song(&song_explicit);
    assert_eq!(pcm_recipe.samples, pcm_explicit.samples);

    let legacy_raw = std::fs::read_to_string("examples/showcase_daw_modern.json")
        .expect("read showcase_daw_modern.json");
    let legacy_direct: Song = serde_json::from_str(&legacy_raw).unwrap();
    let legacy_parsed = parse_song_json(&legacy_raw).unwrap();
    assert_eq!(legacy_direct, legacy_parsed);
}

#[test]
fn test_inline_recipe_mcp_and_validation_errors() {
    let manifest_str = json!({
        "master_recipe": "master_cinematic_18",
        "tempo": 110.0,
        "time_signature": [4, 4],
        "tracks": [
            {
                "id": "bell",
                "instrument": { "recipe": "synth_fm_glass_bell" },
                "events": [
                    { "start_beats": 0.0, "duration_beats": 0.75, "midi_note": 72, "velocity": 0.85 },
                    { "start_beats": 1.0, "duration_beats": 0.75, "midi_note": 76, "velocity": 0.65 }
                ]
            }
        ]
    })
    .to_string();

    let lint_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "tools/call",
        "params": {
            "name": "auralis_lint_manifest",
            "arguments": { "manifest_json": manifest_str }
        }
    }));
    assert_ne!(lint_resp["result"]["isError"], json!(true), "{lint_resp}");
    let lint_text = lint_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    let lint_val: Value = serde_json::from_str(lint_text).unwrap();
    assert!(lint_val["quality_score"].as_u64().unwrap_or(0) > 0);

    let out_wav = std::env::temp_dir().join("auralis_inline_recipe_mcp_test.wav");
    let _ = std::fs::remove_file(&out_wav);
    let compile_resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 102,
        "method": "tools/call",
        "params": {
            "name": "auralis_compile_audio",
            "arguments": {
                "manifest_json": manifest_str,
                "output_wav_path": out_wav.to_string_lossy()
            }
        }
    }));
    assert_ne!(
        compile_resp["result"]["isError"],
        json!(true),
        "{compile_resp}"
    );
    assert!(out_wav.exists());
    let _ = std::fs::remove_file(&out_wav);

    let bad_unknown = json!({
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{ "id": "t", "instrument": { "recipe": "missing_id" }, "events": [] }]
    })
    .to_string();
    assert!(
        expand_manifest_json(&bad_unknown)
            .unwrap_err()
            .contains("Unknown recipe")
    );

    let bad_slot = json!({
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{
            "id": "t",
            "instrument": { "recipe": "drum_punchy_modern" },
            "fx": [{ "recipe": "bus_vocal_hall" }],
            "events": []
        }]
    })
    .to_string();
    assert!(
        parse_song_json(&bad_slot)
            .unwrap_err()
            .contains("cannot be spliced")
    );

    let bad_extra_fx_key = json!({
        "tempo": 120.0,
        "time_signature": [4, 4],
        "master_fx": [{ "recipe": "track_tight_bass_carve", "extra": 1 }],
        "tracks": []
    })
    .to_string();
    assert!(
        parse_song_json(&bad_extra_fx_key)
            .unwrap_err()
            .contains("only supports")
    );
}

#[test]
fn test_tail_trim_stem_parity_and_loop_guard() {
    let mut base_sfx = build_archetype_song(Archetype::SfxImpact, None);
    let untrimmed_a = compile_song(&base_sfx);
    let untrimmed_b = compile_song(&base_sfx);
    assert_eq!(untrimmed_a.samples, untrimmed_b.samples);

    let raw_json = serde_json::to_value(&base_sfx).unwrap();
    assert!(raw_json.get("tail_trim").is_none());
    assert!(raw_json.get("master_target_rms_db").is_none());

    base_sfx.master_fx.push(FxConfig::Reverb {
        room_size: 0.45,
        damping: 0.6,
        mix: 0.25,
    });
    let with_reverb_untrimmed = compile_song(&base_sfx);

    let mut trimmed_song = base_sfx.clone();
    trimmed_song.tail_trim = Some(TailTrimConfig::default());
    let (trimmed, stems) = compile_song_with_stems(&trimmed_song);

    assert!(
        trimmed.samples.len() < with_reverb_untrimmed.samples.len(),
        "expected trimmed SFX ({}) < untrimmed ({})",
        trimmed.samples.len(),
        with_reverb_untrimmed.samples.len()
    );
    let last_l = trimmed.samples[trimmed.samples.len() - 2].abs();
    let last_r = trimmed.samples[trimmed.samples.len() - 1].abs();
    assert!(
        last_l < 1e-4 && last_r < 1e-4,
        "expected smooth zeroed tail, got L={last_l}, R={last_r}"
    );
    assert!(!stems.is_empty());
    for (id, stem) in &stems {
        assert_eq!(
            stem.samples.len(),
            trimmed.samples.len(),
            "stem '{id}' length must stay equal to trimmed master"
        );
    }

    let mut looped_song = trimmed_song;
    looped_song.loop_points = Some(LoopPoints {
        start_beat: 0.0,
        end_beat: Some(2.0),
    });
    let looped = compile_song(&looped_song);
    let (_, loop_end) = looped.loop_samples.expect("loop_samples present");
    assert!(
        looped.samples.len() >= (loop_end as usize) * 2,
        "tail trim must never truncate before loop_end ({loop_end} frames)"
    );
}

#[test]
fn test_master_target_rms_db_and_sfx_recipe_via_mcp() {
    let quiet_manifest = json!({
        "master_recipe": "master_sfx_oneshot",
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{
            "id": "arrow",
            "gain_db": -12.0,
            "instrument": { "recipe": "synth_fm_glass_bell" },
            "events": [
                { "start_beats": 0.0, "duration_beats": 0.25, "midi_note": 76, "velocity": 0.72 }
            ]
        }]
    });
    let loud_manifest = json!({
        "master_recipe": "master_sfx_oneshot",
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{
            "id": "hit",
            "gain_db": 4.0,
            "instrument": { "recipe": "drum_punchy_modern" },
            "events": [
                { "start_beats": 0.0, "duration_beats": 0.25, "midi_note": 38, "velocity": 0.95 }
            ]
        }]
    });

    let arrow_song = parse_song_json(&quiet_manifest.to_string()).unwrap();
    let hit_song = parse_song_json(&loud_manifest.to_string()).unwrap();
    let arrow_audio = compile_song(&arrow_song);
    let hit_audio = compile_song(&hit_song);

    let arrow_tel = analyze_audio(&arrow_audio.samples, arrow_audio.sample_rate, 2, None);
    let hit_tel = analyze_audio(&hit_audio.samples, hit_audio.sample_rate, 2, None);

    assert!(
        (arrow_tel.rms_dbfs - (-20.0)).abs() <= 1.5,
        "expected arrow RMS near -20 dBFS, got {}",
        arrow_tel.rms_dbfs
    );
    assert!(
        (hit_tel.rms_dbfs - (-20.0)).abs() <= 1.5,
        "expected hit RMS near -20 dBFS, got {}",
        hit_tel.rms_dbfs
    );
    assert!(
        arrow_tel.true_peak_dbtp <= -0.9 && hit_tel.true_peak_dbtp <= -0.9,
        "expected <= -0.9 dBTP protection, got arrow={}, hit={}",
        arrow_tel.true_peak_dbtp,
        hit_tel.true_peak_dbtp
    );

    let raw_sfx = json!({
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{
            "id": "plink",
            "instrument": { "recipe": "synth_fm_glass_bell" },
            "events": [
                { "start_beats": 0.0, "duration_beats": 0.25, "midi_note": 72, "velocity": 0.80 }
            ]
        }]
    })
    .to_string();
    let out_wav = std::env::temp_dir().join("auralis_sfx_trim_rms_mcp_test.wav");
    let _ = std::fs::remove_file(&out_wav);
    let resp = handle_mcp_request(&json!({
        "jsonrpc": "2.0",
        "id": 103,
        "method": "tools/call",
        "params": {
            "name": "auralis_compile_audio",
            "arguments": {
                "manifest_json": raw_sfx,
                "output_wav_path": out_wav.to_string_lossy(),
                "trim_tail": true,
                "target_rms_db": -18.0
            }
        }
    }));
    assert_ne!(resp["result"]["isError"], json!(true), "{resp}");
    let out_text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
    let tel_json = out_text
        .split_once("\nTelemetry:\n")
        .expect("telemetry section")
        .1;
    let out_val: Value = serde_json::from_str(tel_json).unwrap();
    let mcp_rms = out_val["rms_dbfs"].as_f64().unwrap() as f32;
    assert!(
        (mcp_rms - (-18.0)).abs() <= 1.5,
        "expected MCP target_rms_db near -18 dBFS, got {mcp_rms}"
    );
    let _ = std::fs::remove_file(&out_wav);
}

#[test]
fn test_fx_param_automation_stateful_effects_and_bit_parity() {
    let base_saw_song = |fx: Vec<FxConfig>, automation: Vec<AutomationLane>| Song {
        tempo: 120.0,
        time_signature: (4, 4),
        tracks: vec![Track {
            id: "lead".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sawtooth,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.05,
                    sustain_level: 0.9,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx,
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation,
            sends: Vec::new(),
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 4.0,
                midi_note: 48,
                velocity: 0.9,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    // 1. LowPass cutoff_hz automation brightens beat 2..4 vs static 250 Hz
    let static_lp = compile_song(&base_saw_song(
        vec![FxConfig::LowPass {
            cutoff_hz: 250.0,
            q: Some(1.2),
        }],
        Vec::new(),
    ));
    let swept_lp = compile_song(&base_saw_song(
        vec![FxConfig::LowPass {
            cutoff_hz: 250.0,
            q: Some(1.2),
        }],
        vec![AutomationLane {
            target: AutomationTarget::FxParam {
                fx_index: 0,
                param: FxAutomationParam::CutoffHz,
            },
            points: vec![
                AutomationPoint {
                    beat: 0.0,
                    value: 250.0,
                    curve: AutomationCurve::Linear,
                },
                AutomationPoint {
                    beat: 3.0,
                    value: 4800.0,
                    curve: AutomationCurve::Linear,
                },
            ],
        }],
    ));
    let half_lp = swept_lp.samples.len() / 2;
    let static_late = analyze_audio(&static_lp.samples[half_lp..], 44100, 2, None);
    let swept_late = analyze_audio(&swept_lp.samples[half_lp..], 44100, 2, None);
    assert!(
        swept_late.spectral_bands.high_ratio > static_late.spectral_bands.high_ratio * 3.0,
        "expected automated LowPass cutoff opening to lift high_ratio ({} vs {})",
        swept_late.spectral_bands.high_ratio,
        static_late.spectral_bands.high_ratio
    );

    // 2. Stateful Delay mix + Feedback, Reverb room/damping/mix, Saturate drive, StereoWidth
    let complex_mod = compile_song(&base_saw_song(
        vec![
            FxConfig::Delay {
                delay_beats: 0.5,
                feedback: 0.2,
                mix: 0.0,
            },
            FxConfig::Reverb {
                room_size: 0.3,
                damping: 0.7,
                mix: 0.0,
            },
            FxConfig::Saturate { drive: 1.0 },
            FxConfig::StereoWidth { width: 1.0 },
        ],
        vec![
            AutomationLane {
                target: AutomationTarget::FxParam {
                    fx_index: 0,
                    param: FxAutomationParam::Mix,
                },
                points: vec![
                    AutomationPoint {
                        beat: 0.0,
                        value: 0.0,
                        curve: AutomationCurve::Step,
                    },
                    AutomationPoint {
                        beat: 2.0,
                        value: 0.65,
                        curve: AutomationCurve::Smooth,
                    },
                ],
            },
            AutomationLane {
                target: AutomationTarget::FxParam {
                    fx_index: 1,
                    param: FxAutomationParam::RoomSize,
                },
                points: vec![
                    AutomationPoint {
                        beat: 0.0,
                        value: 0.3,
                        curve: AutomationCurve::Linear,
                    },
                    AutomationPoint {
                        beat: 3.0,
                        value: 0.85,
                        curve: AutomationCurve::Linear,
                    },
                ],
            },
            AutomationLane {
                target: AutomationTarget::FxParam {
                    fx_index: 2,
                    param: FxAutomationParam::Drive,
                },
                points: vec![
                    AutomationPoint {
                        beat: 0.0,
                        value: 1.0,
                        curve: AutomationCurve::Linear,
                    },
                    AutomationPoint {
                        beat: 3.0,
                        value: 4.5,
                        curve: AutomationCurve::Linear,
                    },
                ],
            },
            AutomationLane {
                target: AutomationTarget::FxParam {
                    fx_index: 3,
                    param: FxAutomationParam::Width,
                },
                points: vec![
                    AutomationPoint {
                        beat: 0.0,
                        value: 0.5,
                        curve: AutomationCurve::Linear,
                    },
                    AutomationPoint {
                        beat: 3.0,
                        value: 1.6,
                        curve: AutomationCurve::Linear,
                    },
                ],
            },
        ],
    ));
    assert!(complex_mod.samples.iter().all(|s| s.is_finite()));
    let mod_peak = complex_mod
        .samples
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max);
    assert!(mod_peak > 0.05);

    // 3. Serde default omission on Song/Track/Bus
    let val = serde_json::to_value(base_saw_song(Vec::new(), Vec::new())).unwrap();
    assert!(val.get("master_output").is_none());
    assert!(val["tracks"][0].get("mute").is_none());
    assert!(val["tracks"][0].get("solo").is_none());
}

#[test]
fn test_track_and_bus_mute_solo_semantics() {
    let make_track = |id: &str, freq_note: u8, mute: bool, solo: bool, sc_src: Option<&str>| {
        let mut fx = Vec::new();
        if let Some(src) = sc_src {
            fx.push(FxConfig::Sidechain {
                source_track: src.to_string(),
                amount: 0.9,
                threshold_db: -30.0,
                attack_sec: 0.002,
                release_sec: 0.08,
            });
        }
        Track {
            id: id.to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr {
                    attack_sec: 0.005,
                    decay_sec: 0.05,
                    sustain_level: 1.0,
                    release_sec: 0.05,
                },
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx,
            output: None,
            mute,
            solo,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: freq_note,
                velocity: 0.9,
                ..Default::default()
            }],
        }
    };

    // Solo isolates pad cleanly
    let solo_song = Song {
        tempo: 120.0,
        tracks: vec![
            make_track("kick", 36, false, false, None),
            make_track("pad", 69, false, true, None),
        ],
        ..Default::default()
    };
    let only_pad_song = Song {
        tempo: 120.0,
        tracks: vec![make_track("pad", 69, false, false, None)],
        ..Default::default()
    };
    assert_eq!(
        compile_song(&solo_song).samples,
        compile_song(&only_pad_song).samples
    );

    // Muted ghost kick still pumps ducked bass without leaking kick audio
    let dry_bass = compile_song(&Song {
        tempo: 120.0,
        tracks: vec![make_track("bass", 45, false, false, None)],
        ..Default::default()
    });
    let ghost_sidechain_bass = compile_song(&Song {
        tempo: 120.0,
        tracks: vec![
            make_track("kick", 36, true, false, None),
            make_track("bass", 45, false, false, Some("kick")),
        ],
        ..Default::default()
    });
    let dry_energy: f32 = dry_bass.samples.iter().map(|s| s * s).sum();
    let ducked_energy: f32 = ghost_sidechain_bass.samples.iter().map(|s| s * s).sum();
    assert!(
        ducked_energy < dry_energy * 0.8,
        "expected muted ghost kick to duck bass ({ducked_energy} vs {dry_energy})"
    );

    // Bus mute silences bus wet return
    let bus_muted_song = Song {
        tempo: 120.0,
        buses: vec![Bus {
            id: "submix".to_string(),
            fx: Vec::new(),
            sends: Vec::new(),
            output: None,
            mute: true,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
        }],
        master_output: Some("submix".to_string()),
        tracks: vec![make_track("kick", 36, false, false, None)],
        ..Default::default()
    };
    let peak_bus_muted = compile_song(&bus_muted_song)
        .samples
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max);
    assert_eq!(peak_bus_muted, 0.0);

    // Pre-lint warns ALL_TRACKS_MUTED when every track is muted
    let all_muted_audit = analyze_manifest(&Song {
        tempo: 120.0,
        tracks: vec![make_track("kick", 36, true, false, None)],
        ..Default::default()
    });
    assert!(
        all_muted_audit
            .findings
            .iter()
            .any(|f| f.code == "ALL_TRACKS_MUTED")
    );
}

#[test]
fn test_master_output_routing_and_fx_automation_prelint() {
    let song_via_master_out = Song {
        tempo: 120.0,
        master_output: Some("mix_bus".to_string()),
        buses: vec![Bus {
            id: "mix_bus".to_string(),
            fx: vec![FxConfig::Gain { gain_db: -6.0 }],
            sends: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
        }],
        tracks: vec![Track {
            id: "t1".to_string(),
            instrument: InstrumentConfig::Synth {
                waveform: Waveform::Sine,
                adsr: Adsr::default(),
                timbre: None,
                pitch_env: None,
                unison: None,
                lfo: None,
                fm: None,
                filter_env: None,
            },
            fx: Vec::new(),
            output: None,
            mute: false,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            automation: Vec::new(),
            sends: Vec::new(),
            clips: Vec::new(),
            events: vec![NoteEvent {
                start_beats: 0.0,
                duration_beats: 1.0,
                midi_note: 60,
                velocity: 0.9,
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let mut explicit_track_route = song_via_master_out.clone();
    explicit_track_route.master_output = None;
    explicit_track_route.tracks[0].output = Some("mix_bus".to_string());

    assert_eq!(
        compile_song(&song_via_master_out).samples,
        compile_song(&explicit_track_route).samples
    );

    // Unknown master_output + invalid FxParam both caught by prelint and ignored safely on compile
    let mut broken = song_via_master_out;
    broken.master_output = Some("missing_bus".to_string());
    broken.tracks[0].automation.push(AutomationLane {
        target: AutomationTarget::FxParam {
            fx_index: 3,
            param: FxAutomationParam::CutoffHz,
        },
        points: vec![AutomationPoint {
            beat: 0.0,
            value: 500.0,
            curve: AutomationCurve::Linear,
        }],
    });
    let audit = analyze_manifest(&broken);
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.code == "UNKNOWN_ROUTING_TARGET")
    );
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.code == "UNKNOWN_AUTOMATION_TARGET")
    );
    assert!(!compile_song(&broken).samples.is_empty());
}

#[test]
fn test_multiband_crossover_unity_sum_and_band_isolation() {
    let unity_band = MultibandBandConfig {
        threshold_db: 0.0,
        ratio: 1.0,
        attack_sec: 0.01,
        release_sec: 0.1,
        makeup_db: 0.0,
    };
    let make_noise_and_sine_song = |master_fx: Vec<FxConfig>| Song {
        tempo: 120.0,
        master_fx,
        tracks: vec![
            Track {
                id: "sub".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Sine,
                    adsr: Adsr {
                        attack_sec: 0.005,
                        decay_sec: 0.05,
                        sustain_level: 1.0,
                        release_sec: 0.05,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: Vec::new(),
                output: None,
                mute: false,
                solo: false,
                gain_db: 0.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 2.0,
                    midi_note: 36, // ~65 Hz
                    velocity: 0.85,
                    ..Default::default()
                }],
            },
            Track {
                id: "high".to_string(),
                instrument: InstrumentConfig::Synth {
                    waveform: Waveform::Noise,
                    adsr: Adsr {
                        attack_sec: 0.005,
                        decay_sec: 0.05,
                        sustain_level: 1.0,
                        release_sec: 0.05,
                    },
                    timbre: None,
                    pitch_env: None,
                    unison: None,
                    lfo: None,
                    fm: None,
                    filter_env: None,
                },
                fx: vec![FxConfig::HighPass {
                    cutoff_hz: 4000.0,
                    q: Some(0.9),
                }],
                output: None,
                mute: false,
                solo: false,
                gain_db: -3.0,
                pan: 0.0,
                automation: Vec::new(),
                sends: Vec::new(),
                clips: Vec::new(),
                events: vec![NoteEvent {
                    start_beats: 0.0,
                    duration_beats: 2.0,
                    midi_note: 72,
                    velocity: 0.80,
                    ..Default::default()
                }],
            },
        ],
        ..Default::default()
    };

    let dry = compile_song(&make_noise_and_sine_song(Vec::new()));
    let unity = compile_song(&make_noise_and_sine_song(vec![
        FxConfig::MultibandCompressor {
            low_crossover_hz: 200.0,
            high_crossover_hz: 2500.0,
            low: unity_band,
            mid: unity_band,
            high: unity_band,
            ceiling_dbtp: None,
        },
    ]));
    let dry_tel = analyze_audio(&dry.samples, dry.sample_rate, 2, None);
    let unity_tel = analyze_audio(&unity.samples, unity.sample_rate, 2, None);
    assert!(
        (unity_tel.rms_dbfs - dry_tel.rms_dbfs).abs() < 0.25,
        "expected unity LR4 crossover sum RMS near dry ({} vs {})",
        unity_tel.rms_dbfs,
        dry_tel.rms_dbfs
    );

    // Squash only the low band while keeping mid/high untouched
    let low_compressed = compile_song(&make_noise_and_sine_song(vec![
        FxConfig::MultibandCompressor {
            low_crossover_hz: 200.0,
            high_crossover_hz: 2500.0,
            low: MultibandBandConfig {
                threshold_db: -36.0,
                ratio: 10.0,
                attack_sec: 0.002,
                release_sec: 0.08,
                makeup_db: 0.0,
            },
            mid: unity_band,
            high: unity_band,
            ceiling_dbtp: None,
        },
    ]));
    let lc_tel = analyze_audio(&low_compressed.samples, low_compressed.sample_rate, 2, None);
    assert!(
        lc_tel.spectral_bands.sub_bass_ratio < unity_tel.spectral_bands.sub_bass_ratio * 0.7,
        "expected low-only multiband compression to reduce sub_bass_ratio ({} vs {})",
        lc_tel.spectral_bands.sub_bass_ratio,
        unity_tel.spectral_bands.sub_bass_ratio
    );
}

#[test]
fn test_multiband_compressor_ceiling_prelint_and_recipe() {
    let manifest = json!({
        "master_recipe": "master_multiband_tight",
        "tempo": 128.0,
        "time_signature": [4, 4],
        "tracks": [
            {
                "id": "kick",
                "instrument": { "recipe": "drum_punchy_modern" },
                "events": [
                    { "start_beats": 0.0, "duration_beats": 0.5, "midi_note": 36, "velocity": 0.95 },
                    { "start_beats": 1.0, "duration_beats": 0.5, "midi_note": 38, "velocity": 0.82 }
                ]
            },
            {
                "id": "bass",
                "instrument": { "recipe": "synth_pwm_retro_bass" },
                "fx": [{ "recipe": "track_tight_bass_carve" }],
                "events": [
                    { "start_beats": 0.0, "duration_beats": 1.0, "midi_note": 40, "velocity": 0.90 },
                    { "start_beats": 1.0, "duration_beats": 1.0, "midi_note": 43, "velocity": 0.76 }
                ]
            },
            {
                "id": "lead",
                "instrument": { "recipe": "synth_warm_supersaw" },
                "gain_db": -3.0,
                "events": [
                    { "start_beats": 0.0, "duration_beats": 1.0, "midi_note": 67, "velocity": 0.88 },
                    { "start_beats": 1.0, "duration_beats": 1.0, "midi_note": 71, "velocity": 0.72 }
                ]
            }
        ]
    });

    let song = parse_song_json(&manifest.to_string()).unwrap();
    let audit = analyze_manifest(&song);
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.code == "MISSING_MASTER_DYNAMICS"),
        "MultibandCompressor must satisfy MISSING_MASTER_DYNAMICS: {:?}",
        audit.findings
    );

    let audio = compile_song(&song);
    let tel = analyze_audio(&audio.samples, audio.sample_rate, 2, None);
    assert!(
        tel.true_peak_dbtp <= -0.9,
        "expected multiband ceiling <= -0.9 dBTP, got {}",
        tel.true_peak_dbtp
    );
}

#[test]
fn test_fm_metal_percussion_cymbals_claps_choke_and_bit_parity() {
    let kit_manifest = json!({
        "tempo": 120.0,
        "time_signature": [4, 4],
        "tracks": [{
            "id": "drums",
            "instrument": { "recipe": "drum_fm_metal" },
            "events": [
                { "start_beats": 0.0, "duration_beats": 0.5, "midi_note": 49, "velocity": 0.90 },
                { "start_beats": 1.0, "duration_beats": 0.25, "midi_note": 39, "velocity": 0.88 },
                { "start_beats": 2.0, "duration_beats": 0.5, "midi_note": 46, "velocity": 0.85 },
                { "start_beats": 2.25, "duration_beats": 0.25, "midi_note": 42, "velocity": 0.85 },
                { "start_beats": 3.0, "duration_beats": 0.5, "midi_note": 51, "velocity": 0.78 }
            ]
        }]
    });
    let song_a = parse_song_json(&kit_manifest.to_string()).unwrap();
    let song_b = parse_song_json(&kit_manifest.to_string()).unwrap();
    let audio_a = compile_song(&song_a);
    let audio_b = compile_song(&song_b);
    assert_eq!(audio_a.samples, audio_b.samples);

    // Crash cymbal burst (0.0..0.5s) carries strong metallic high-band content
    let crash_slice = &audio_a.samples[..44100];
    let crash_tel = analyze_audio(crash_slice, 44100, 2, None);
    assert!(
        crash_tel.spectral_bands.high_ratio > 0.20,
        "expected FM metal crash high_ratio > 0.20, got {}",
        crash_tel.spectral_bands.high_ratio
    );

    // Choke test: open hat + closed hat should decay quickly well below 0.5s after closed strike
    let post_choke_start = ((2.25 * 0.5 + 0.12) * 44100.0) as usize * 2;
    let post_choke_end = post_choke_start + 4410;
    let tail_peak = audio_a.samples[post_choke_start..post_choke_end]
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max);
    assert!(
        tail_peak < 0.08,
        "expected choked FM hi-hat tail < 0.08, got {tail_peak}"
    );

    // Serde parity: legacy PunchyModern omits metal field completely
    let legacy_voice = serde_json::to_value(DrumVoice::default()).unwrap();
    assert!(legacy_voice.get("metal").is_none());
}
