use crate::graph::{
    compile_song, compile_song_with_stems, export_audio, read_wav_loop_points, read_wav_samples,
    stem_output_path,
};
use crate::model::TailTrimConfig;
use crate::prelint::{analyze_manifest, build_archetype_song, parse_archetype};
use crate::recipes::{get_recipe, list_recipes, parse_recipe_category, parse_song_json};
use crate::soundfont::get_or_load_soundfont;
use crate::telemetry::{StemTelemetry, analyze_audio, summarize_stem_telemetry};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::Path;

struct SkillEntry {
    name: &'static str,
    uri: &'static str,
    description: &'static str,
    body: &'static str,
}

const SKILLS: &[SkillEntry] = &[
    SkillEntry {
        name: "auralis-compose",
        uri: "auralis://skills/auralis-compose",
        description: "Prevent generic AI music via Pattern/Clip arrangement, dynamic velocity phrasing, syncopation, and register separation.",
        body: include_str!("../skills/auralis-compose/SKILL.md"),
    },
    SkillEntry {
        name: "auralis-sound-design",
        uri: "auralis://skills/auralis-sound-design",
        description: "Replace dry oscillator beeps with unison/FM/filter envelopes, SoundFont presets, Sample layering, and Sidechain/FX depth.",
        body: include_str!("../skills/auralis-sound-design/SKILL.md"),
    },
    SkillEntry {
        name: "auralis-pre-intel-and-telemetry",
        uri: "auralis://skills/auralis-pre-intel-and-telemetry",
        description: "Run Auralis dual-gate verification: static pre-render manifest lint before synthesis and closed-loop telemetry evaluation after compile.",
        body: include_str!("../skills/auralis-pre-intel-and-telemetry/SKILL.md"),
    },
    SkillEntry {
        name: "auralis-sfx-foley",
        uri: "auralis://skills/auralis-sfx-foley",
        description: "Synthesize 3-layer procedural game SFX and bar-aligned game audio loops with RIFF smpl and OGG Vorbis tags.",
        body: include_str!("../skills/auralis-sfx-foley/SKILL.md"),
    },
];

fn mcp_error(message: impl Into<String>) -> Value {
    json!({
        "isError": true,
        "content": [{ "type": "text", "text": message.into() }]
    })
}

fn mcp_text(text: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": text.into() }]
    })
}

fn eval_wav_to_json(wav_path: &str) -> Result<String, Box<dyn std::error::Error>> {
    let (samples, sample_rate, channels) = read_wav_samples(wav_path)?;
    let loop_samples = read_wav_loop_points(wav_path);
    let telemetry = analyze_audio(&samples, sample_rate, channels, loop_samples);
    Ok(serde_json::to_string_pretty(&telemetry)?)
}

fn inspect_soundfont_to_json(
    soundfont_path: &str,
    bank_filter: Option<i32>,
) -> Result<String, Box<dyn std::error::Error>> {
    let sf = get_or_load_soundfont(soundfont_path)?;
    let mut presets: Vec<(i32, i32, &str)> = sf
        .get_presets()
        .iter()
        .map(|p| (p.get_bank_number(), p.get_patch_number(), p.get_name()))
        .filter(|(b, _, _)| bank_filter.is_none_or(|target| *b == target))
        .collect();
    presets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let entries: Vec<Value> = presets
        .into_iter()
        .map(|(bank, preset, name)| json!({ "bank": bank, "preset": preset, "name": name }))
        .collect();

    Ok(serde_json::to_string_pretty(&json!({
        "soundfont_path": soundfont_path,
        "preset_count": entries.len(),
        "presets": entries
    }))?)
}

pub fn handle_mcp_request(request: &Value) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");

    match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "serverInfo": {
                    "name": "auralis",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "capabilities": {
                    "tools": {},
                    "prompts": {},
                    "resources": {}
                }
            }
        }),
        "prompts/list" => {
            let prompts: Vec<Value> = SKILLS
                .iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "description": s.description,
                        "arguments": []
                    })
                })
                .collect();
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "prompts": prompts }
            })
        }
        "prompts/get" => {
            let name = request
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("");
            if let Some(skill) = SKILLS.iter().find(|s| s.name == name) {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "description": skill.description,
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": skill.body
                            }
                        }]
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": format!("Unknown prompt/skill: {}", name)
                    }
                })
            }
        }
        "resources/list" => {
            let resources: Vec<Value> = SKILLS
                .iter()
                .map(|s| {
                    json!({
                        "uri": s.uri,
                        "name": s.name,
                        "description": s.description,
                        "mimeType": "text/markdown"
                    })
                })
                .collect();
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "resources": resources }
            })
        }
        "resources/read" => {
            let uri = request
                .get("params")
                .and_then(|p| p.get("uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("");
            if let Some(skill) = SKILLS.iter().find(|s| s.uri == uri) {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "contents": [{
                            "uri": skill.uri,
                            "mimeType": "text/markdown",
                            "text": skill.body
                        }]
                    }
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32602,
                        "message": format!("Unknown resource URI: {}", uri)
                    }
                })
            }
        }
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [
                    {
                        "name": "auralis_init_manifest",
                        "description": "Scaffold a non-generic declarative song manifest from a rich archetype (synthwave, ambient, drill, orchestral, sfx_impact). Read auralis://skills/auralis-compose before editing.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "archetype": {
                                    "type": "string",
                                    "enum": ["synthwave", "ambient", "drill", "orchestral", "sfx_impact"],
                                    "default": "synthwave"
                                },
                                "tempo": { "type": "number" }
                            }
                        }
                    },
                    {
                        "name": "auralis_lint_manifest",
                        "description": "Run fast (<1ms) pre-render intelligence checks on a song manifest (supports inline recipe/master_recipe expansion) BEFORE synthesizing PCM audio.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "manifest_json": { "type": "string" }
                            },
                            "required": ["manifest_json"]
                        }
                    },
                    {
                        "name": "auralis_compile_audio",
                        "description": "Compile a declarative song manifest (with automatic inline recipe/master_recipe expansion) into a WAV/OGG file and return pre-render lint audit plus post-render auditory telemetry",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "manifest_json": { "type": "string" },
                                "output_wav_path": { "type": "string" },
                                "stems": { "type": "boolean" },
                                "trim_tail": { "type": "boolean" },
                                "target_rms_db": { "type": "number" }
                            },
                            "required": ["manifest_json", "output_wav_path"]
                        }
                    },
                    {
                        "name": "auralis_inspect_soundfont",
                        "description": "List available SoundFont 2 (SF2) banks, presets, and instrument names",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "soundfont_path": { "type": "string" },
                                "bank": { "type": "integer" }
                            },
                            "required": ["soundfont_path"]
                        }
                    },
                    {
                        "name": "auralis_eval_wav",
                        "description": "Evaluate an existing WAV file and return quantitative auditory telemetry",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "wav_path": { "type": "string" }
                            },
                            "required": ["wav_path"]
                        }
                    },
                    {
                        "name": "auralis_list_recipes",
                        "description": "List curated drum_kit, synth_timbre, mix_chain, and mastering recipes",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "category": {
                                    "type": "string",
                                    "enum": ["drum_kit", "synth_timbre", "mix_chain", "mastering"]
                                }
                            }
                        }
                    },
                    {
                        "name": "auralis_get_recipe",
                        "description": "Fetch full composable JSON snippet for a specific recipe id",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" }
                            },
                            "required": ["id"]
                        }
                    }
                ]
            }
        }),
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(Value::Null);
            let tool_name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));

            let tool_result = match tool_name {
                "auralis_init_manifest" => {
                    let archetype_arg = arguments.get("archetype").and_then(|a| a.as_str());
                    let tempo_override = arguments
                        .get("tempo")
                        .and_then(|t| t.as_f64())
                        .map(|t| t as f32);
                    match parse_archetype(archetype_arg) {
                        Ok(archetype) => {
                            let song = build_archetype_song(archetype, tempo_override);
                            mcp_text(serde_json::to_string_pretty(&song).unwrap_or_default())
                        }
                        Err(e) => mcp_error(e),
                    }
                }
                "auralis_lint_manifest" => {
                    let manifest_str = arguments
                        .get("manifest_json")
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    match parse_song_json(manifest_str) {
                        Ok(song) => {
                            let audit = analyze_manifest(&song);
                            mcp_text(serde_json::to_string_pretty(&audit).unwrap_or_default())
                        }
                        Err(e) => mcp_error(format!("Manifest parse error: {}", e)),
                    }
                }
                "auralis_compile_audio" => {
                    let manifest_str = arguments
                        .get("manifest_json")
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    let wav_path = arguments
                        .get("output_wav_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("output.wav");
                    let export_stems = arguments
                        .get("stems")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                    let trim_tail = arguments
                        .get("trim_tail")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                    let target_rms_db = arguments
                        .get("target_rms_db")
                        .and_then(|v| v.as_f64())
                        .map(|v| v as f32);

                    match parse_song_json(manifest_str) {
                        Ok(mut song) => {
                            if trim_tail {
                                song.tail_trim.get_or_insert_with(TailTrimConfig::default);
                            }
                            if let Some(rms_db) = target_rms_db {
                                song.master_target_rms_db = Some(rms_db);
                            }
                            let pre_audit = analyze_manifest(&song);
                            let (rendered, stem_buffers) = if export_stems {
                                compile_song_with_stems(&song)
                            } else {
                                (compile_song(&song), Vec::new())
                            };
                            let telemetry = analyze_audio(
                                &rendered.samples,
                                rendered.sample_rate,
                                rendered.channels,
                                rendered.loop_samples,
                            );
                            match export_audio(&rendered, wav_path) {
                                Ok(_) => {
                                    let mut stem_audits: Vec<StemTelemetry> = Vec::new();
                                    let mut stem_export_err: Option<String> = None;
                                    if export_stems {
                                        let out_ref = Path::new(wav_path);
                                        for (track_id, stem_audio) in &stem_buffers {
                                            let stem_path = stem_output_path(out_ref, track_id);
                                            if let Err(e) = export_audio(stem_audio, &stem_path) {
                                                stem_export_err = Some(format!(
                                                    "Stem '{}' export error: {}",
                                                    track_id, e
                                                ));
                                                break;
                                            }
                                            stem_audits.push(summarize_stem_telemetry(
                                                track_id,
                                                &stem_path.display().to_string(),
                                                &stem_audio.samples,
                                                stem_audio.sample_rate,
                                                stem_audio.channels,
                                                stem_audio.loop_samples,
                                            ));
                                        }
                                    }
                                    if let Some(err) = stem_export_err {
                                        mcp_error(err)
                                    } else if stem_audits.is_empty() {
                                        mcp_text(format!(
                                            "Audio successfully written to {}.\nPre-Lint:\n{}\nTelemetry:\n{}",
                                            wav_path,
                                            serde_json::to_string_pretty(&pre_audit)
                                                .unwrap_or_default(),
                                            serde_json::to_string_pretty(&telemetry)
                                                .unwrap_or_default()
                                        ))
                                    } else {
                                        let clipping_stems: Vec<&str> = stem_audits
                                            .iter()
                                            .filter(|s| s.is_clipping)
                                            .map(|s| s.track_id.as_str())
                                            .collect();
                                        let clip_note = if clipping_stems.is_empty() {
                                            String::new()
                                        } else {
                                            format!(
                                                "\nWARNING: Clipping detected on stem(s): {}",
                                                clipping_stems.join(", ")
                                            )
                                        };
                                        mcp_text(format!(
                                            "Audio successfully written to {}.{}\nPre-Lint:\n{}\nTelemetry:\n{}\nStem Telemetry:\n{}",
                                            wav_path,
                                            clip_note,
                                            serde_json::to_string_pretty(&pre_audit)
                                                .unwrap_or_default(),
                                            serde_json::to_string_pretty(&telemetry)
                                                .unwrap_or_default(),
                                            serde_json::to_string_pretty(&stem_audits)
                                                .unwrap_or_default()
                                        ))
                                    }
                                }
                                Err(e) => mcp_error(format!("Audio export error: {}", e)),
                            }
                        }
                        Err(e) => mcp_error(format!("Manifest parse error: {}", e)),
                    }
                }
                "auralis_inspect_soundfont" => {
                    let sf_path = arguments
                        .get("soundfont_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    let bank_filter = arguments
                        .get("bank")
                        .and_then(|b| b.as_i64())
                        .map(|b| b as i32);
                    if sf_path.is_empty() {
                        mcp_error("Missing required argument: soundfont_path")
                    } else {
                        match inspect_soundfont_to_json(sf_path, bank_filter) {
                            Ok(json_out) => mcp_text(json_out),
                            Err(e) => mcp_error(format!("SoundFont inspection error: {}", e)),
                        }
                    }
                }
                "auralis_eval_wav" => {
                    let wav_path = arguments
                        .get("wav_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    if wav_path.is_empty() {
                        mcp_error("Missing required argument: wav_path")
                    } else {
                        match eval_wav_to_json(wav_path) {
                            Ok(json_out) => mcp_text(json_out),
                            Err(e) => mcp_error(format!("WAV evaluation error: {}", e)),
                        }
                    }
                }
                "auralis_list_recipes" => {
                    let cat_opt = arguments.get("category").and_then(|c| c.as_str());
                    match cat_opt {
                        Some(raw) => match parse_recipe_category(raw) {
                            Ok(cat) => {
                                let summaries: Vec<Value> = list_recipes(Some(cat))
                                    .into_iter()
                                    .map(|r| {
                                        json!({
                                            "id": r.id,
                                            "name": r.name,
                                            "category": r.category,
                                            "description": r.description,
                                        })
                                    })
                                    .collect();
                                mcp_text(
                                    serde_json::to_string_pretty(&summaries).unwrap_or_default(),
                                )
                            }
                            Err(e) => mcp_error(e),
                        },
                        None => {
                            let summaries: Vec<Value> = list_recipes(None)
                                .into_iter()
                                .map(|r| {
                                    json!({
                                        "id": r.id,
                                        "name": r.name,
                                        "category": r.category,
                                        "description": r.description,
                                    })
                                })
                                .collect();
                            mcp_text(serde_json::to_string_pretty(&summaries).unwrap_or_default())
                        }
                    }
                }
                "auralis_get_recipe" => {
                    let recipe_id = arguments.get("id").and_then(|s| s.as_str()).unwrap_or("");
                    if recipe_id.is_empty() {
                        mcp_error("Missing required argument: id")
                    } else if let Some(recipe) = get_recipe(recipe_id) {
                        mcp_text(serde_json::to_string_pretty(&recipe).unwrap_or_default())
                    } else {
                        mcp_error(format!("Unknown recipe: {}", recipe_id))
                    }
                }
                _ => mcp_error(format!("Unknown tool: {}", tool_name)),
            };

            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": tool_result
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": "Method not found"
            }
        }),
    }
}

pub fn run_stdio_mcp_server() -> Result<(), Box<dyn std::error::Error>> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }

        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let response = handle_mcp_request(&request);
        let response_str = serde_json::to_string(&response)?;
        writeln!(stdout, "{}", response_str)?;
        stdout.flush()?;
    }

    Ok(())
}
