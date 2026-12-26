//! Anthropic Messages API client (Studio SP3 Part B) over blocking `ureq`. Native tool-use loop
//! with ephemeral prompt-caching on the system prompt + tool defs. See the LLM wire reference doc.

use std::time::Duration;

use serde_json::{Value, json};

use crate::client::{Connection, LlmClient, LlmError, ToolCall, ToolSpec, Turn, send_json};

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";
// 16, from 8 on 2026-12-10: a chat over the `vike-mcp` tools spends two turns on each preview-gated save and one
// on each check and run, where the deleted loop spent one per candidate.
const MAX_TURNS: usize = 16;

/// Pure parse of a `/v1/messages` response body into a `Turn`.
pub fn parse_anthropic(body: &Value) -> Result<Turn, LlmError> {
    let stop = body.get("stop_reason").and_then(|s| s.as_str()).unwrap_or("").to_string();
    let content = body
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or_else(|| LlmError::Parse("missing content array".into()))?;
    let mut text: Option<String> = None;
    let mut tool_calls = Vec::new();
    for block in content {
        match block.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                    text = Some(t.to_string());
                }
            }
            Some("tool_use") => tool_calls.push(ToolCall {
                id: block.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(),
                name: block.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                input: block.get("input").cloned().unwrap_or(json!({})),
            }),
            _ => {}
        }
    }
    Ok(Turn { text, tool_calls, stop })
}

pub struct AnthropicClient {
    conn: Connection,
}

impl std::fmt::Debug for AnthropicClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.conn.fmt_redacted("AnthropicClient", f)
    }
}

impl AnthropicClient {
    /// A client for `model` with a `timeout` bound on each request, or `None` without a key.
    ///
    /// Neither `model` nor `timeout` has a default here: they are the caller's
    /// `preferences.ai_anthropic_model` and `preferences.ai_timeout_secs` rows, and a library that
    /// kept its own copy of those defaults would be a second place for them to disagree. The
    /// model id is sent as given; whether the provider knows it is the provider's answer (an HTTP
    /// 4xx from [`LlmClient::run`]).
    pub fn new(api_key: Option<String>, model: String, timeout: Duration) -> Option<Self> {
        Connection::new(api_key, model, timeout).map(|conn| Self { conn })
    }

    fn tools_json(tools: &[ToolSpec]) -> Vec<Value> {
        let n = tools.len();
        tools
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut v = json!({"name": t.name, "description": t.description, "input_schema": t.input_schema});
                if i + 1 == n {
                    v["cache_control"] = json!({"type": "ephemeral"});
                }
                v
            })
            .collect()
    }

    fn post(&self, body: &Value) -> Result<Value, LlmError> {
        let headers = [
            ("x-api-key", self.conn.api_key.as_str()),
            ("anthropic-version", ANTHROPIC_VERSION),
            ("content-type", "application/json"),
        ];
        send_json(&self.conn.agent, ENDPOINT, &headers, body)
    }
}

impl LlmClient for AnthropicClient {
    fn run(
        &self,
        system: &str,
        user: &str,
        tools: &[ToolSpec],
        dispatch: &mut dyn FnMut(ToolCall) -> String,
    ) -> Result<String, LlmError> {
        let tools_json = Self::tools_json(tools);
        let mut messages: Vec<Value> = vec![json!({"role":"user","content":user})];
        for _ in 0..MAX_TURNS {
            let body = json!({
                "model": self.conn.model,
                "max_tokens": self.conn.max_tokens,
                "system": [{"type":"text","text":system,"cache_control":{"type":"ephemeral"}}],
                "tools": tools_json,
                "tool_choice": {"type":"auto"},
                "messages": messages,
            });
            let response = self.post(&body)?;
            let turn = parse_anthropic(&response)?;
            if turn.stop != "tool_use" || turn.tool_calls.is_empty() {
                return Ok(turn.text.unwrap_or_default());
            }
            // Echo the assistant turn verbatim, then one batched user turn of tool_results.
            messages.push(json!({"role":"assistant","content": response["content"]}));
            let results: Vec<Value> = turn
                .tool_calls
                .into_iter()
                .map(|call| {
                    let id = call.id.clone();
                    let out = dispatch(call);
                    json!({"type":"tool_result","tool_use_id": id, "content": out})
                })
                .collect();
            messages.push(json!({"role":"user","content": results}));
        }
        Err(LlmError::Http("max turns exceeded".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_anthropic_extracts_tool_use() {
        let body = json!({
            "stop_reason": "tool_use",
            "content": [
                {"type":"text","text":"I'll submit."},
                {"type":"tool_use","id":"toolu_1","name":"submit_strategy","input":{"code":"fn on_bar(){}","explanation":"noop"}}
            ]
        });
        let turn = parse_anthropic(&body).unwrap();
        assert_eq!(turn.stop, "tool_use");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "submit_strategy");
        assert_eq!(turn.tool_calls[0].input["code"], json!("fn on_bar(){}"));
        assert_eq!(turn.text.as_deref(), Some("I'll submit."));
    }

    #[test]
    fn parse_anthropic_end_turn_text_only() {
        let body =
            json!({"stop_reason":"end_turn","content":[{"type":"text","text":"final answer"}]});
        let turn = parse_anthropic(&body).unwrap();
        assert!(turn.tool_calls.is_empty());
        assert_eq!(turn.text.as_deref(), Some("final answer"));
    }

    #[test]
    fn debug_redacts_the_key() {
        let c = AnthropicClient::new(
            Some("sk-secret-123".into()),
            "test-model".into(),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(!format!("{c:?}").contains("sk-secret-123"));
        assert_eq!(
            format!("{c:?}"),
            r#"AnthropicClient { model: "test-model", api_key: "<redacted>" }"#
        );
        assert!(AnthropicClient::new(None, "m".into(), Duration::from_secs(30)).is_none());
    }

    /// The model id is the caller's, carried as given — and it is what the request body names.
    #[test]
    fn the_client_asks_for_the_model_it_was_given() {
        let c = AnthropicClient::new(
            Some("k".into()),
            "claude-sonnet-4-5".into(),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(c.conn.model, "claude-sonnet-4-5");
        assert!(format!("{c:?}").contains("claude-sonnet-4-5"));
        assert!(
            AnthropicClient::new(None, "claude-sonnet-4-5".into(), Duration::from_secs(30))
                .is_none(),
            "no key, no client — whatever the model"
        );
    }
}
