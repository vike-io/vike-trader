//! The JSON-RPC face the SDK's handlers reach (`crates/vike-mcp/src/rmcp_seam.rs`): one request in,
//! one response out, and the envelope helpers — plus the split [`serve`](super::serve) makes between
//! a request answered INLINE ([`Server::handle`]) and a daemon tool DEFERRED to a worker thread
//! ([`Server::classify`], [`run_deferred`], [`Server::finish_deferred`]). `initialize`, `ping` and
//! `notifications/initialized` never reach it: they are the SDK's.
//!
//! # Why exactly six tools are deferred
//!
//! A daemon RUN (`run_backtest`, `run_sweep`, `run_walk_forward`) blocks in one unbounded reply read
//! for as long as the backtesthub computes — minutes for a large search — and so does a Build, a
//! `cargo build` on the server: `build_strategy_file`'s, `validate_strategy`'s of a `.rs` file, and
//! `migrate_strategy_file`'s, one a step. On the loop's own thread
//! that read is a wall: a `notifications/cancelled` behind it is not even READ until the run is
//! over, which is the same as never. Those six run on a worker and every other request is
//! answered inline exactly as before, so nothing that was fast moved. The worker gets an OWNED
//! [`DeferredCall`] (the id, the tool, its arguments, the daemon address — cloned out of the
//! [`Server`], which never leaves the loop's thread) and hands back a [`DeferredOutcome`]; the loop
//! does everything that touches the `Server` — the transcript, `last_backtest`, the response — so
//! stdout keeps ONE writer.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Value, json};
use vike_hub_protocol::auth::HubKeys;

use super::backtest_tools::{tool_run, tool_validate_strategy};
use super::cancel::CancelToken;
use super::prompts::{prompt_description, prompts_spec_for, render_prompt};
use super::resources::{render, resources_spec_for};
use super::strategy_files::{tool_build_strategy_file, tool_migrate_strategy_file};
use super::{Server, ToolError};

/// The tools [`serve`](super::serve) runs off the loop's thread — the daemon RUNS, the Build and the
/// strategy check that may build, and nothing else (the module doc says why). Each is cancellable by
/// `notifications/cancelled`.
pub(super) const DEFERRED_TOOLS: [&str; 6] = [
    "run_backtest",
    "run_sweep",
    "run_walk_forward",
    "build_strategy_file",
    "validate_strategy",
    "migrate_strategy_file",
];

/// The deferred tools that take `background`: the three runs, each a job of the backtesthub. The Build takes the
/// argument only to refuse it (a build is no job there), and a check has none.
pub(super) const BACKGROUND_TOOLS: [&str; 3] = ["run_backtest", "run_sweep", "run_walk_forward"];

/// Does a run tool's call ask to run in the BACKGROUND (`background: true`, exactly)? Such a call is answered INLINE
/// with a run id (`super::backtest_tools`' `start_in_the_background`: a submit, answered at once), so it is no deferred
/// run: neither [`Server::classify`] nor the `Wire` treats it as one, and a `notifications/cancelled` naming it finds
/// nothing. Any other `background` value is the foreground call's, which refuses one that is no boolean; a tool that
/// takes none reads the argument as absent.
pub(super) fn in_the_background(tool: &str, args: &Value) -> bool {
    BACKGROUND_TOOLS.contains(&tool) && args.get("background") == Some(&Value::Bool(true))
}

/// **Does a `tools/call` of `tool` with `args` run LONG**: one of [`DEFERRED_TOOLS`], and no `background: true` run
/// (answered at once with its run id). What [`serve`](super::serve) runs on a worker, and what a door that serves
/// MCP over HTTP (`vike-accesshub`, the cloud plan's row 10.1) answers as an event stream it keeps alive.
pub fn is_long_call(tool: &str, args: &Value) -> bool {
    DEFERRED_TOOLS.contains(&tool) && !in_the_background(tool, args)
}

/// The transcript detail of a call the client cancelled — it got no response, so the record is the
/// only place the call's end is written down.
pub(super) const CANCELLED_DETAIL: &str =
    "cancelled by the client (notifications/cancelled); no response was sent";

/// A JSON-RPC request id as a map key. JSON-RPC allows a number or a string, and `Value` does not
/// hash, so the key is the id's canonical JSON TEXT: `7` and `"7"` stay two different ids, as the
/// spec says they are, and a `notifications/cancelled` naming `7` finds exactly the request `7`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RequestId(String);

impl RequestId {
    pub(super) fn of(id: &Value) -> Self {
        Self(id.to_string())
    }
}

/// One deferred `tools/call`, OWNED — nothing in it borrows the [`Server`]. The backtesthub's dial and the keys
/// are the whole of the server state a worker needs. (`HubKeys`' `Debug` prints no key.)
#[derive(Debug)]
pub(super) struct DeferredCall {
    pub(super) id: Value,
    pub(super) name: String,
    pub(super) args: Value,
    backtest_dial: vike_hub_protocol::frame::HubDial,
    keys: Option<HubKeys>,
    /// A run submitted as a job and polled: the `user` ring's (`crate::scope::ToolAccess::is_user`).
    as_job: bool,
}

/// A tool's result exactly as [`Server::handle`] sees it: a panic, a failure, or the
/// `structuredContent`.
pub(super) type ToolOutcome = std::thread::Result<Result<Value, ToolError>>;

/// What a worker hands back to the loop.
pub(super) enum DeferredOutcome {
    /// The tool ran to an answer (success, failure or panic) with nobody cancelling it.
    Finished(ToolOutcome),
    /// The token was cancelled; whatever the tool returned is the cancel's echo and is dropped.
    Cancelled,
}

/// Run one deferred call on the worker's thread. The tool bodies are the inline ones; the only
/// difference is `token`, which their connection is registered with.
///
/// ⚠ `is_cancelled` is read AFTER the tool returns, and that ordering is the point: a cancel closes
/// the socket, so the tool returns a transport error that would otherwise read as a tool failure.
pub(super) fn run_deferred(call: &DeferredCall, token: &CancelToken) -> DeferredOutcome {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Value, ToolError> {
        let (addr, keys, args) = (&call.backtest_dial, call.keys.as_ref(), &call.args);
        match call.name.as_str() {
            run @ ("run_backtest" | "run_sweep" | "run_walk_forward") => {
                Ok(tool_run(run, addr, keys, args, token, call.as_job)?)
            }
            "build_strategy_file" => Ok(tool_build_strategy_file(addr, keys, args, token)?),
            "validate_strategy" => Ok(tool_validate_strategy(addr, keys, args, token)?),
            "migrate_strategy_file" => Ok(tool_migrate_strategy_file(addr, keys, args, token)?),
            other => Err(ToolError::from(format!("unknown deferred tool: {other}"))),
        }
    }));
    if token.is_cancelled() {
        DeferredOutcome::Cancelled
    } else {
        DeferredOutcome::Finished(outcome)
    }
}

impl Server {
    /// Is this message a `tools/call` [`serve`](super::serve) should run off its thread? `Some` only
    /// for a REQUEST (it has an `id`) naming one of [`DEFERRED_TOOLS`] that this session's scope
    /// admits — a withheld tool stays inline, so its refusal is answered (and recorded) exactly as
    /// before.
    pub(super) fn classify(&self, msg: &Value) -> Option<DeferredCall> {
        if msg.get("method").and_then(Value::as_str) != Some("tools/call") {
            return None;
        }
        let id = msg.get("id")?.clone();
        let name = msg.pointer("/params/name").and_then(Value::as_str)?;
        let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
        if !is_long_call(name, &args) || !self.access.admits(name) {
            return None;
        }
        Some(self.deferred_call(id, name, args))
    }

    /// One run tool's call, owned: what a worker needs of this server, cloned out of it.
    pub(super) fn deferred_call(&self, id: Value, name: &str, args: Value) -> DeferredCall {
        DeferredCall {
            id,
            name: name.to_string(),
            args,
            backtest_dial: self.backtest_dial(),
            keys: self.datahub_keys.clone(),
            as_job: self.access.is_user(),
        }
    }

    /// Answer a deferred call that FINISHED, on the loop's thread: what `call_tool` and the
    /// `tools/call` arm of [`Server::handle`] would have done with the same outcome — remember a
    /// `run_backtest` report for `vike://backtest/last`, record the transcript, build the response.
    pub(super) fn finish_deferred(&mut self, call: DeferredCall, outcome: ToolOutcome) -> Value {
        if call.name == "run_backtest"
            && let Ok(Ok(report)) = &outcome
        {
            self.last_backtest = Some(render(report));
        }
        self.trace_call(&call.name, &call.args, &outcome);
        tool_response(call.id, &call.name, outcome)
    }

    /// Record a call the client cancelled. It gets no response; the transcript still says it ended.
    pub(super) fn trace_cancelled(&self, call: &DeferredCall) {
        let outcome: ToolOutcome = Ok(Err(ToolError::from(CANCELLED_DETAIL.to_string())));
        self.trace_call(&call.name, &call.args, &outcome);
    }

    /// Dispatch one JSON-RPC message, returning the response (`None` for a notification — no `id`).
    pub(super) fn handle(&mut self, msg: &Value) -> Option<Value> {
        let method = msg.get("method").and_then(Value::as_str)?;
        let id = msg.get("id").cloned();
        match method {
            // ⚠ The advertised roster is the SAME derivation the router refuses on — see
            // [`ToolAccess`]. Answering this from `tools_spec()` directly is exactly the drift the
            // type exists to make impossible.
            "tools/list" => Some(rpc_result(id?, json!({ "tools": self.access.advertised() }))),
            "resources/list" => {
                Some(rpc_result(id?, json!({ "resources": resources_spec_for(&self.access) })))
            }
            "resources/read" => {
                let uri = msg.pointer("/params/uri").and_then(Value::as_str).unwrap_or_default();
                // The same guard `tools/call` carries below, and for the same code: a resource is
                // a second WAY IN to the tool's implementation (`vike://node/snapshot` IS
                // `tool_node_snapshot`), so a panic that `tools/call` turns into an `isError`
                // result must not become a dead stdio session when the same code is reached by
                // URI. A resource has no tool-result envelope, so here it is a JSON-RPC error.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.read_resource(uri)
                }));
                match outcome {
                    // MCP wants an ARRAY of contents even for a single-document resource, and the
                    // `uri` echoed back — a client may have several reads in flight.
                    Ok(Ok(text)) => Some(rpc_result(
                        id?,
                        json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }] }),
                    )),
                    // -32002 is MCP's "resource not found", and an unreachable node lands here too:
                    // a read that could not be served is an ERROR, never an empty document. An empty
                    // document is what an agent would summarise as "the node has no positions".
                    Ok(Err(e)) => Some(rpc_error(id?, -32002, &e)),
                    Err(_) => {
                        Some(rpc_error(id?, -32603, &format!("resource handler panicked: {uri}")))
                    }
                }
            }
            "prompts/list" => {
                Some(rpc_result(id?, json!({ "prompts": prompts_spec_for(&self.access) })))
            }
            "prompts/get" => {
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or_default();
                // Guarded like `resources/read` above. `render_prompt` is pure today, but the guard
                // is a property of the SESSION, not of the handler: every arm that runs code on the
                // agent's behalf carries it, so the next arm added cannot forget. A skill takes no
                // arguments, so any sent are ignored.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    render_prompt(name, &self.access)
                }));
                match outcome {
                    Ok(Ok(text)) => Some(rpc_result(
                        id?,
                        // A prompt is a USER turn the client pastes in — `role: "user"`, not
                        // "system": these are instructions the human is asking for, and a client
                        // that shows them to the human is doing the right thing.
                        json!({
                            "description": prompt_description(name),
                            "messages": [
                                { "role": "user", "content": { "type": "text", "text": text } }
                            ]
                        }),
                    )),
                    // -32602 (invalid params) rather than a rendered apology: an unknown prompt
                    // name is the CLIENT asking for something that does not exist, and answering
                    // it with prose would hand an agent an instruction sheet it invented the name of.
                    Ok(Err(e)) => Some(rpc_error(id?, -32602, &e)),
                    Err(_) => {
                        Some(rpc_error(id?, -32603, &format!("prompt handler panicked: {name}")))
                    }
                }
            }
            "tools/call" => {
                let id = id?;
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or_default();
                let empty = json!({});
                let arguments = msg.pointer("/params/arguments").unwrap_or(&empty);
                // A panicking tool handler must not take down the stdio session (the vike-mcp
                // `rpc.rs` catch_unwind idiom): surface it as an `isError` tool result, same as
                // `Err(String)`, not a JSON-RPC protocol error and never a dead loop.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.call_tool(name, arguments)
                }));
                // ⚠ THE TRANSCRIPT, classified from the SAME value the response is built from and
                // BEFORE that value is consumed — so the record cannot describe an outcome
                // different from the one the client was told. A no-op under `--no-trace` or with no
                // project, and never a `println!` at any point: this stdout is the protocol.
                self.trace_call(name, arguments, &outcome);
                Some(tool_response(id, name, outcome))
            }
            _ => id.map(|id| rpc_error(id, -32601, &format!("method not found: {method}"))),
        }
    }
}

/// The `tools/call` response for one outcome — ONE spelling for the inline arm and the deferred
/// path, so a daemon tool answers in exactly the shape it did before it moved off the loop's thread.
fn tool_response(id: Value, name: &str, outcome: ToolOutcome) -> Value {
    match outcome {
        Ok(Ok(structured)) => {
            #[cfg(test)]
            super::mcp_tests::assert_it_fits_its_output_schema(name, &structured);
            rpc_result(id, tool_ok(structured))
        }
        Ok(Err(e)) => rpc_result(id, tool_err(&e.message)),
        Err(_) => rpc_result(id, tool_err(&format!("tool panicked: {name}"))),
    }
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub(super) fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A tool's success: its answer as text, and as `structuredContent` beside it. An answer that is a JSON STRING is
/// its text already (`run_backtest` with `whole: true`: the server's report put in unparsed, decision 0078's amendment
/// of 2026-12-28), so it goes out as that text alone, never a second copy.
pub(super) fn tool_ok(structured: Value) -> Value {
    if let Value::String(text) = structured {
        return json!({ "content": [ { "type": "text", "text": text } ], "isError": false });
    }
    let text = render(&structured);
    json!({ "content": [ { "type": "text", "text": text } ], "structuredContent": structured, "isError": false })
}

fn tool_err(message: &str) -> Value {
    json!({ "content": [ { "type": "text", "text": message } ], "isError": true })
}
