//! Cerebras `LlmClient` impl over blocking `ureq` (Studio SP3 Part B, Task 2). OpenAI-compatible
//! chat-completions wire shape (`choices[0].message.tool_calls`, `arguments` as a JSON string). See
//! the LLM wire reference doc (§B).

use std::time::Duration;

use serde_json::{Value, json};

use crate::client::{Connection, LlmClient, LlmError, ToolCall, ToolSpec, Turn, send_json};

const ENDPOINT: &str = "https://api.cerebras.ai/v1/chat/completions";
// 16, from 8 on 2026-12-10: `crate::anthropic`'s `MAX_TURNS` says why.
const MAX_TURNS: usize = 16;

/// Pure parse of a `/v1/chat/completions` response body into a provider-neutral `Turn`. `arguments`
/// on each tool call is a JSON **string**, not already-parsed JSON (unlike Anthropic's `input`).
pub fn parse_cerebras(body: &Value) -> Result<Turn, LlmError> {
    let choice = body
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| LlmError::Parse("missing choices[0]".into()))?;
    let stop = choice.get("finish_reason").and_then(|s| s.as_str()).unwrap_or("").to_string();
    let msg = choice.get("message").ok_or_else(|| LlmError::Parse("missing message".into()))?;
    let text = msg.get("content").and_then(|c| c.as_str()).map(String::from);
    let mut tool_calls = Vec::new();
    if let Some(calls) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for c in calls {
            let f = c
                .get("function")
                .ok_or_else(|| LlmError::Parse("tool_call missing function".into()))?;
            let args_str = f.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
            let input =
                serde_json::from_str(args_str).map_err(|e| LlmError::Parse(e.to_string()))?;
            tool_calls.push(ToolCall {
                id: c.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(),
                name: f.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                input,
            });
        }
    }
    Ok(Turn { text, tool_calls, stop })
}

pub struct CerebrasClient {
    conn: Connection,
}

impl std::fmt::Debug for CerebrasClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.conn.fmt_redacted("CerebrasClient", f)
    }
}

impl CerebrasClient {
    /// A client for `model` with a `timeout` bound on each request, or `None` without a key.
    /// Neither has a default here: they are the caller's `preferences.ai_cerebras_model` and
    /// `preferences.ai_timeout_secs` rows (see [`crate::anthropic::AnthropicClient::new`]).
    pub fn new(api_key: Option<String>, model: String, timeout: Duration) -> Option<Self> {
        Connection::new(api_key, model, timeout).map(|conn| Self { conn })
    }

    fn tools_json(tools: &[ToolSpec]) -> Vec<Value> {
        tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.input_schema,
                    }
                })
            })
            .collect()
    }

    fn post(&self, body: &Value) -> Result<Value, LlmError> {
        let auth = format!("Bearer {}", self.conn.api_key);
        let headers = [("Authorization", auth.as_str()), ("content-type", "application/json")];
        send_json(&self.conn.agent, ENDPOINT, &headers, body)
    }
}

impl LlmClient for CerebrasClient {
    fn run(
        &self,
        system: &str,
        user: &str,
        tools: &[ToolSpec],
        dispatch: &mut dyn FnMut(ToolCall) -> String,
    ) -> Result<String, LlmError> {
        let tools_json = Self::tools_json(tools);
        let mut messages: Vec<Value> =
            vec![json!({"role":"system","content":system}), json!({"role":"user","content":user})];
        for _ in 0..MAX_TURNS {
            let body = json!({
                "model": self.conn.model,
                "max_tokens": self.conn.max_tokens,
                "messages": messages,
                "tools": tools_json,
                "tool_choice": "auto",
            });
            let response = self.post(&body)?;
            let turn = parse_cerebras(&response)?;
            if turn.stop != "tool_calls" || turn.tool_calls.is_empty() {
                return Ok(turn.text.unwrap_or_default());
            }
            // Echo the assistant message (with its tool_calls) verbatim, then one `tool` message
            // per call (unlike Anthropic's single batched user turn of tool_result blocks).
            let assistant_message = response["choices"][0]["message"].clone();
            messages.push(assistant_message);
            for call in turn.tool_calls {
                let id = call.id.clone();
                let out = dispatch(call);
                messages.push(json!({"role":"tool","tool_call_id": id, "content": out}));
            }
        }
        Err(LlmError::Http("max turns exceeded".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_cerebras_decodes_string_arguments() {
        let body = json!({"choices":[{"finish_reason":"tool_calls","message":{
            "tool_calls":[{"id":"call_1","type":"function","function":{"name":"submit_strategy","arguments":"{\"code\":\"fn on_bar(){}\"}"}}]
        }}]});
        let turn = parse_cerebras(&body).unwrap();
        assert_eq!(turn.stop, "tool_calls");
        assert_eq!(turn.tool_calls[0].name, "submit_strategy");
        assert_eq!(turn.tool_calls[0].input["code"], json!("fn on_bar(){}"));
    }

    #[test]
    fn debug_redacts_the_key() {
        let c = CerebrasClient::new(
            Some("csk-secret-456".into()),
            "test-model".into(),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(!format!("{c:?}").contains("csk-secret-456"));
        assert_eq!(
            format!("{c:?}"),
            r#"CerebrasClient { model: "test-model", api_key: "<redacted>" }"#
        );
        assert!(CerebrasClient::new(None, "m".into(), Duration::from_secs(30)).is_none());
    }

    /// The model id is the caller's, carried as given.
    #[test]
    fn the_client_asks_for_the_model_it_was_given() {
        let c =
            CerebrasClient::new(Some("k".into()), "llama-3.1-8b".into(), Duration::from_secs(30))
                .unwrap();
        assert_eq!(c.conn.model, "llama-3.1-8b");
        assert!(format!("{c:?}").contains("llama-3.1-8b"));
        assert!(
            CerebrasClient::new(None, "llama-3.1-8b".into(), Duration::from_secs(30)).is_none(),
            "no key, no client — whatever the model"
        );
    }
}
