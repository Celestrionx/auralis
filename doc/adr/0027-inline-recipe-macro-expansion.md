# ADR-0027: Inline `"recipe"` Macro Expansion in Song Manifests

## Context and Problem Statement
`ADR-0025` exposed 15 curated JSON recipes across `drum_kit`, `synth_timbre`, `mix_chain`, and `mastering`, but required authors and AI agents to fetch and copy-paste verbose recipe JSON blobs into every manifest. Reversing the `ADR-0025` deferral reduces manifest boilerplate without sacrificing deterministic, bit-identical renders.

## Considered Options
1. Keep copy-paste JSON snippets only.
2. Expand inline `"recipe"` / `"master_recipe"` references deterministically on raw JSON prior to `Song` deserialization, with deep-merge field overrides.
3. Add custom serde `Deserialize` logic inside `model.rs` (`InstrumentConfig`, `Bus`, `FxConfig`, `Song`).

## Decision Outcome
Chosen option 2: implement pure pre-deserialization JSON macro expansion (`expand_manifest_value`, `expand_manifest_json`, `parse_song_json` in `src/recipes.rs`) while keeping `model.rs` free of recipe catalog coupling.
- **Four Slots**: `Song.master_recipe` (or root `recipe`, `Mastering`), `Track.instrument.recipe` (`DrumKit` / `SynthTimbre`), `Bus.recipe` (`MixChain` object), and `fx[]`/`master_fx[]` `{"recipe": id}` splicing (`MixChain` array).
- **Overrides & Fast Path**: Object recipes deep-merge explicit user fields on top; legacy manifests without recipe keys bypass expansion directly via `serde_json::from_str::<Song>`, preserving 100% bit-identical PCM.

### Positive Consequences
- Compact, legible manifests across CLI (`lint`, `compile`) and MCP (`auralis_lint_manifest`, `auralis_compile_audio`).

### Negative Consequences
- Unknown recipe IDs or category/slot mismatches fail at manifest load rather than passing through unchecked.

## Reversal / Kill Criteria
Revisit or extend with parameter arguments if recipe presets later require positional template variables beyond JSON object overrides.
