//! Distill an implementer transcript into what the spine scores over.
//!
//! The runner prefixes Claude stream-json, Codex exec JSONL or DeepSeek
//! Harness (dsh) `--json` events with an arena.arm event. Plain Claude
//! subagent logs are also accepted.
//! This module parses one of those files into:
//!   * a [`crate::metrics::Transcript`] (tool calls) for the pathology pass, and
//!   * token totals, including an estimate of MCP **payload** tokens — the
//!     doc-bloat dial, measured as the size of idealyst tool *results*.

use crate::metrics::{ToolCall, Transcript};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a parsed subagent transcript yields.
#[derive(Debug, Clone)]
pub struct AgentRun {
    pub agent: Option<String>,
    pub reasoning: Option<String>,
    pub transcript: Transcript,
    /// NEW input-side tokens (uncached input + cache creation), summed across
    /// the agent's assistant turns. Cache READS are deliberately excluded: they
    /// re-count the same growing context every turn, so over an N-turn run they
    /// grow ~quadratically and swamp any realistic `token_budget` (a 215-call
    /// run summed to 42M against a 2M budget), permanently zeroing the token
    /// bonus. Thrashing is penalized by the duplicate-call pathology instead.
    /// Not a billing figure — a *consistent* effort proxy. Mid-2026 subagent
    /// jsonl token counts are known to undercount (~2×); fine for the
    /// token-bonus tiebreaker, which is relative and strictly smaller than the
    /// smallest rubric item.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Cache-read tokens, kept separately as a context-pressure signal (how
    /// much context the agent dragged through the run) — never part of
    /// [`AgentRun::total_tokens`].
    pub cache_read_tokens: u64,
    /// Estimated tokens of idealyst-MCP tool *results* pulled into context —
    /// the doc-bloat signal, distinct from total spend.
    pub mcp_payload_tokens: u64,
    pub final_text: String,
    pub transcript_path: PathBuf,
    /// Model id from the transcript's assistant events (first seen). Runs are
    /// only comparable within one model, so every report records it.
    pub model: Option<String>,
}

impl AgentRun {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// Parse a subagent transcript file (`agent-<id>.jsonl`) from disk.
pub fn load_session_jsonl(path: &Path) -> anyhow::Result<AgentRun> {
    let bytes = std::fs::read(path)
        .map_err(|e| anyhow::anyhow!("reading subagent transcript {}: {e}", path.display()))?;
    let mut run = parse_session_jsonl(&bytes);
    run.transcript_path = path.to_path_buf();
    Ok(run)
}

/// Parse a runner JSONL log (Claude Code, Codex exec or dsh) into a transcript + token totals.
/// Defensive throughout: the schema is broad and we only pull the fields we
/// understand, so unrelated event types (`queue-operation`, `attachment`,
/// `file-history-snapshot`, …) are simply ignored.
///
/// Schema (per line, one JSON object): an `assistant` event carries
/// `message.content[]` blocks (a `tool_use` block has `name`/`id`/`input`) and a
/// `message.usage` (`input_tokens`/`cache_*`/`output_tokens`); a `user` event
/// carries `tool_result` blocks (`tool_use_id` + `content`, string or array).
/// Unlike `claude -p`'s `stream-json` there is no terminal `result` event with
/// cumulative usage, so token totals are summed over the assistant turns.
pub fn parse_session_jsonl(bytes: &[u8]) -> AgentRun {
    let text = String::from_utf8_lossy(bytes);
    let mut calls: Vec<ToolCall> = Vec::new();
    let mut tool_names: HashMap<String, String> = HashMap::new(); // tool_use_id -> name
    let mut call_index: HashMap<String, usize> = HashMap::new(); // tool_use_id -> calls[i]
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut mcp_payload_chars = 0usize;
    let mut final_text = String::new();
    let mut agent = None;
    let mut reasoning = None;
    let mut model: Option<String> = None;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match ev.get("type").and_then(|t| t.as_str()) {
            // The host prefixes native CLI events with the requested arm.
            // Claude reports its resolved model. Codex exec may only emit
            // usage, and dsh's stream never names a model, so both keep the
            // requested one (a dsh arm names its models.toml entry, which is
            // also the rate card's key).
            Some("arena.arm") => {
                reasoning = ev["reasoning"].as_str().map(String::from);
                agent = ev["agent"].as_str().map(String::from);
                if matches!(agent.as_deref(), Some("codex" | "dsh")) {
                    model = ev["model"].as_str().map(String::from);
                }
            }
            // dsh: one `tool_call` per request and a `tool_result` with the
            // same `callId`. Its built-in tools are lower-case; they map to
            // the Claude names the doc-bypass count matches on.
            Some("tool_call") => {
                let name = ev["tool"].as_str().unwrap_or_default();
                let tool = match name {
                    "bash" => "Bash",
                    "read" => "Read",
                    "write" => "Write",
                    "edit" => "Edit",
                    "grep" => "Grep",
                    "glob" => "Glob",
                    other => other,
                };
                if let Some(id) = ev["callId"].as_str() {
                    tool_names.insert(id.to_string(), tool.to_string());
                    call_index.insert(id.to_string(), calls.len());
                }
                calls.push(ToolCall { tool: tool.to_string(), args: ev["input"].clone(), error: false });
            }
            Some("tool_result") => {
                let id = ev["callId"].as_str().unwrap_or_default();
                if ev["status"] == "error" {
                    if let Some(&i) = call_index.get(id) {
                        calls[i].error = true;
                    }
                }
                if tool_names.get(id).is_some_and(|n| n.starts_with("mcp__idealyst")) {
                    mcp_payload_chars += tool_result_len(ev.get("result"));
                }
            }
            // dsh reports each model call's usage at its step's end. Input
            // excludes cache reads; cache writes count as new input, as
            // Claude's cache creation does.
            Some("status") if ev["phase"] == "step_end" => {
                let usage = &ev["usage"];
                let get = |k: &str| usage[k].as_u64().unwrap_or_default();
                input_tokens += get("inputTokens") + get("cacheWriteTokens");
                cache_read_tokens += get("cacheReadTokens");
                output_tokens += get("outputTokens");
            }
            Some("final") => {
                if let Some(text) = ev["text"].as_str() {
                    final_text = text.to_string();
                }
            }
            Some("turn.completed") => {
                let usage = &ev["usage"];
                let cached = usage["cached_input_tokens"].as_u64().unwrap_or_default();
                cache_read_tokens += cached;
                input_tokens += usage["input_tokens"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_sub(cached);
                output_tokens += usage["output_tokens"].as_u64().unwrap_or_default();
            }
            Some("item.completed") => {
                let item = &ev["item"];
                match item["type"].as_str() {
                    Some("mcp_tool_call") => {
                        let server = item["server"].as_str().unwrap_or_default();
                        let tool = item["tool"].as_str().unwrap_or_default();
                        if server == "idealyst" {
                            mcp_payload_chars += tool_result_len(item["result"].get("content"));
                        }
                        calls.push(ToolCall {
                            tool: format!("mcp__{server}__{tool}"),
                            args: item["arguments"].clone(),
                            error: item["status"] == "failed"
                                || !item["error"].is_null()
                                || item["result"]["isError"] == true,
                        });
                    }
                    Some("command_execution") => calls.push(ToolCall {
                        tool: "Bash".into(),
                        args: serde_json::json!({"command": item["command"]}),
                        error: item["status"] == "failed",
                    }),
                    Some("file_change") => calls.push(ToolCall {
                        tool: "Edit".into(),
                        args: item["changes"].clone(),
                        error: item["status"] == "failed",
                    }),
                    Some("agent_message") => {
                        final_text = item["text"].as_str().unwrap_or_default().into()
                    }
                    _ => {}
                }
            }
            Some("assistant") => {
                agent.get_or_insert_with(|| "claude".into());
                let msg = ev.get("message");
                if model.is_none() {
                    model = msg
                        .and_then(|m| m.get("model"))
                        .and_then(|m| m.as_str())
                        .map(String::from);
                }
                accumulate_usage(
                    msg.and_then(|m| m.get("usage")),
                    &mut input_tokens,
                    &mut output_tokens,
                    &mut cache_read_tokens,
                );
                if let Some(content) = msg
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for block in content {
                        match block.get("type").and_then(|t| t.as_str()) {
                            Some("tool_use") => {
                                let name = block
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                if let Some(id) = block.get("id").and_then(|i| i.as_str()) {
                                    tool_names.insert(id.to_string(), name.clone());
                                    call_index.insert(id.to_string(), calls.len());
                                }
                                calls.push(ToolCall {
                                    tool: name,
                                    args: block.get("input").cloned().unwrap_or(Value::Null),
                                    error: false,
                                });
                            }
                            Some("text") => {
                                // The agent's last prose is its final message —
                                // keep the most recent so callers can surface it.
                                if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                                    if !t.trim().is_empty() {
                                        final_text = t.to_string();
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some("user") => {
                // Tool results come back as user-role messages; size the
                // idealyst ones to estimate doc-payload tokens.
                if let Some(content) = ev
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for block in content {
                        if block.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                            continue;
                        }
                        // Error results mark the originating call — the
                        // misuse/doc signal metrics::analyze aggregates.
                        if block.get("is_error").and_then(|e| e.as_bool()) == Some(true) {
                            if let Some(i) = block
                                .get("tool_use_id")
                                .and_then(|i| i.as_str())
                                .and_then(|id| call_index.get(id))
                            {
                                calls[*i].error = true;
                            }
                        }
                        let from_idealyst = block
                            .get("tool_use_id")
                            .and_then(|i| i.as_str())
                            .and_then(|id| tool_names.get(id))
                            .map(|n| n.starts_with("mcp__idealyst"))
                            .unwrap_or(false);
                        if from_idealyst {
                            mcp_payload_chars += tool_result_len(block.get("content"));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    AgentRun {
        agent,
        reasoning,
        transcript: Transcript { calls },
        input_tokens,
        output_tokens,
        cache_read_tokens,
        // ~4 chars/token is the standard rough conversion.
        mcp_payload_tokens: (mcp_payload_chars / 4) as u64,
        final_text,
        transcript_path: PathBuf::new(),
        model,
    }
}

/// Add one assistant turn's `usage` to the running totals. Input counts only
/// NEW tokens (uncached input + cache creation); cache reads accumulate into
/// their own counter — see the `AgentRun::input_tokens` docs for why folding
/// them into the total broke the token bonus. There is no cumulative `result`
/// event in the subagent log, so summation is the only way to total it.
fn accumulate_usage(
    usage: Option<&Value>,
    input: &mut u64,
    output: &mut u64,
    cache_read: &mut u64,
) {
    let Some(u) = usage else { return };
    let get = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    *input += get("input_tokens") + get("cache_creation_input_tokens");
    *cache_read += get("cache_read_input_tokens");
    *output += get("output_tokens");
}

/// Length (in chars) of a tool_result's content, which may be a string or an
/// array of `{type:text,text}` blocks.
fn tool_result_len(content: Option<&Value>) -> usize {
    match content {
        Some(Value::String(s)) => s.len(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .map(|s| s.len())
            .sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_counts_completed_calls_once_and_excludes_cache_reads() {
        let run = parse_session_jsonl(br#"
{"type":"arena.arm","agent":"codex","model":"gpt-test","reasoning":"medium"}
{"type":"item.started","item":{"type":"mcp_tool_call"}}
{"type":"item.completed","item":{"type":"mcp_tool_call","server":"idealyst","tool":"list","arguments":{},"result":{"content":[{"text":"abcdefgh"}]}}}
{"type":"item.completed","item":{"type":"mcp_tool_call","server":"design","tool":"design_get","status":"failed"}}
{"type":"item.completed","item":{"type":"command_execution","command":"cargo check"}}
{"type":"turn.completed","usage":{"input_tokens":40,"cached_input_tokens":30,"output_tokens":6}}
"#);
        assert_eq!(run.agent.as_deref(), Some("codex"));
        assert_eq!(run.model.as_deref(), Some("gpt-test"));
        assert_eq!(run.reasoning.as_deref(), Some("medium"));
        assert_eq!(run.total_tokens(), 16);
        assert_eq!(run.cache_read_tokens, 30);
        assert_eq!(run.mcp_payload_tokens, 2);
        let calls = run.transcript.calls;
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].tool, "mcp__idealyst__list");
        assert!(calls[1].error);
        assert_eq!(calls[2].args["command"], "cargo check");
    }

    #[test]
    fn dsh_transcript_is_scored_like_claude_and_codex() {
        // Before dsh support the spine ignored every dsh event, so a scenario
        // run scored zero calls, zero tokens and no model.
        let run = parse_session_jsonl(br#"
{"type":"arena.arm","agent":"dsh","model":"TimQwen","mcp":"plain","reasoning":"low"}
{"type":"session","sessionId":"s","cwd":"/runs/p"}
{"type":"tool_call","callId":"c1","tool":"mcp__idealyst__describe","input":{"kind":"primitive","name":"button"}}
{"type":"tool_result","callId":"c1","status":"completed","result":"abcdefgh"}
{"type":"status","phase":"step_end","turn":1,"step":1,"usage":{"inputTokens":40,"outputTokens":6,"cacheReadTokens":300}}
{"type":"tool_call","callId":"c2","tool":"mcp__idealyst__list","input":{"kind":"state"}}
{"type":"tool_result","callId":"c2","status":"error","result":"Error: unknown variant"}
{"type":"tool_call","callId":"c3","tool":"read","input":{"file_path":"/workspaces/idealyst-native/crates/x.rs"}}
{"type":"tool_result","callId":"c3","status":"completed","result":"framework source, not MCP payload"}
{"type":"status","phase":"step_end","turn":1,"step":2,"usage":{"inputTokens":10,"outputTokens":4,"cacheReadTokens":340,"cacheWriteTokens":5}}
{"type":"final","sessionId":"s","reason":{"kind":"completed"},"text":"Done."}
"#);
        assert_eq!(run.agent.as_deref(), Some("dsh"));
        assert_eq!(run.model.as_deref(), Some("TimQwen"));
        assert_eq!(run.reasoning.as_deref(), Some("low"));
        assert_eq!((run.input_tokens, run.output_tokens, run.cache_read_tokens), (55, 10, 640));
        // (8 + 22 idealyst result chars) / 4; the framework read doesn't count.
        assert_eq!(run.mcp_payload_tokens, 7);
        assert_eq!(run.final_text, "Done.");
        let calls = &run.transcript.calls;
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].tool, "mcp__idealyst__describe");
        assert!(!calls[0].error && calls[1].error);
        assert_eq!(calls[2].tool, "Read");
        let project = std::path::Path::new("/runs/p");
        assert_eq!(crate::metrics::doc_bypass_reads(&run.transcript, project), 1);
        let p = crate::metrics::analyze(&run.transcript);
        assert_eq!((p.mcp_calls, p.mcp_errors), (2, 1));
    }

    #[test]
    fn parses_tool_calls_summed_tokens_and_mcp_payload() {
        // A trimmed subagent log: two assistant turns (one idealyst MCP call,
        // one Bash call) with per-turn usage, the idealyst result returned as a
        // user tool_result, and a final text block.
        let stream = r#"
{"type":"assistant","message":{"model":"claude-opus-4-8","content":[{"type":"tool_use","id":"t1","name":"mcp__idealyst__list","input":{"kind":"component"}}],"usage":{"input_tokens":10,"cache_creation_input_tokens":100,"cache_read_input_tokens":0,"output_tokens":3}}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"AAAAAAAA"}]}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"idealyst build --web"}}],"usage":{"input_tokens":5,"cache_read_input_tokens":200,"output_tokens":42}}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"a long bash result that is NOT idealyst docs"}]}}
{"type":"assistant","message":{"content":[{"type":"text","text":"done"}],"usage":{"input_tokens":1,"output_tokens":0}}}
"#;
        let run = parse_session_jsonl(stream.as_bytes());
        assert_eq!(run.transcript.calls.len(), 2);
        assert_eq!(run.transcript.calls[0].tool, "mcp__idealyst__list");
        // input = (10+100) + 5 + 1 = 116 — cache reads (0+200+0) live apart
        assert_eq!(run.input_tokens, 116);
        assert_eq!(run.cache_read_tokens, 200);
        // output = 3 + 42 + 0 = 45
        assert_eq!(run.output_tokens, 45);
        assert_eq!(run.total_tokens(), 161);
        // 8 chars of idealyst result / 4 = 2 payload tokens; the Bash result
        // (a plain string, non-idealyst) must NOT count.
        assert_eq!(run.mcp_payload_tokens, 2);
        assert_eq!(run.final_text, "done");
        assert_eq!(run.model.as_deref(), Some("claude-opus-4-8"));
    }

    #[test]
    fn regression_cache_reads_dont_swamp_the_token_total() {
        // The bug: cache_read_input_tokens were folded into input_tokens, so a
        // long run (which re-reads its whole growing context every turn)
        // totalled ~quadratically — the first live run summed 42M "tokens"
        // against a 2M budget and the token bonus was permanently zero. A run
        // whose only large figure is cache reads must total small.
        let stream = r#"
{"type":"assistant","message":{"content":[{"type":"text","text":"a"}],"usage":{"input_tokens":10,"cache_read_input_tokens":1000000,"output_tokens":5}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"b"}],"usage":{"input_tokens":10,"cache_read_input_tokens":2000000,"output_tokens":5}}}
"#;
        let run = parse_session_jsonl(stream.as_bytes());
        assert_eq!(run.total_tokens(), 30, "cache reads must not count");
        assert_eq!(run.cache_read_tokens, 3_000_000, "but are still tracked");
    }

    #[test]
    fn non_idealyst_tool_results_dont_count_as_payload() {
        let stream = r#"
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}],"usage":{"input_tokens":5,"output_tokens":1}}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"this is a long bash result that is not docs"}]}]}}
"#;
        let run = parse_session_jsonl(stream.as_bytes());
        assert_eq!(run.mcp_payload_tokens, 0);
    }

    #[test]
    fn ignores_unrelated_event_types() {
        // Real subagent logs interleave queue-operation/attachment/etc lines.
        let stream = r#"
{"type":"queue-operation","foo":1}
{"type":"file-history-snapshot","bar":2}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/x"}}],"usage":{"input_tokens":2,"output_tokens":1}}}
{"type":"ai-title","title":"whatever"}
"#;
        let run = parse_session_jsonl(stream.as_bytes());
        assert_eq!(run.transcript.calls.len(), 1);
        assert_eq!(run.transcript.calls[0].tool, "Read");
        assert_eq!(run.total_tokens(), 3);
    }
}
