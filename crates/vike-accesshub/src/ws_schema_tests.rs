//! **The page's schema of `/v1/ws`** (the research-cloud plan's row 10.6): the JSON Schema of every message a page
//! sends and the door sends back, RENDERED from the types themselves, the envelope's below and the research hubs'
//! wire enums (`vike_backtesthub_client::proto` and `vike_datahub_client::proto`, their `ws-schema` feature: every type
//! they reach derives `schemars::JsonSchema`, the datahub's verbs closed to `backtester` left out). The site makes its
//! TypeScript from the committed copy, `crates/vike-accesshub/ws-schema/ws.schema.json`; nothing here runs node.
//!
//! A member of the drift-gate family (`crates/vike-ops/CLAUDE.md`'s "Committed generated artifacts (the drift-gate
//! family)"): the copy IS the render, byte for byte, so a field added to an answer (or a verb opened to `backtester`)
//! fails here until the copy is written again. Keys are sorted at every depth, so the render does not move with
//! `serde_json`'s map flavour.
//!
//! The writer, in a lane, then READ THE DIFF:
//! `cargo test -p vike-accesshub ws::schema_tests::bless_the_committed_schema -- --ignored`.

use schemars::JsonSchema;
use serde_json::{Map, Value};
use vike_backtesthub_client::job::JobWire;
use vike_backtesthub_client::proto as backtest;
use vike_datahub_client::proto as data;

/// The committed copy, from this crate's root.
const SCHEMA_FILE: &str = "ws-schema/ws.schema.json";

/// **`/v1/ws`: a page's WebSocket to the research cloud's two hubs.** The upgrade carries the page's `Origin`, which
/// must be one the door takes (else 403). The page's FIRST message is its pass, within 5 s; then each request is an
/// envelope naming the hub and carrying the hub's own request body, and every frame of its answer comes back under the
/// request's `id`: `reply` for a progress frame (another follows), `end` for the last one. A command a `backtester`
/// may not send, a request that does not decode, a hub that gave no answer or a reply that is not JSON ends its
/// request as the hubs' refusal frame does: `{"id": <id>, "end": {"Refused": {"id": <refusal id>, "text": <words>}}}`.
/// A refused pass, a pass not sent in time, or a message that is no envelope closes the connection with code 1008,
/// its reason the refusal's id.
#[derive(JsonSchema)]
#[allow(dead_code, clippy::allow_attributes)] // the schema's own types: derived, never built
struct WsProtocol {
    /// What the page sends.
    page: PageMessage,
    /// What the door sends.
    door: DoorMessage,
}

/// What the page sends: its pass first, then its requests.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code, clippy::allow_attributes)] // the schema's own types: derived, never built
enum PageMessage {
    /// The connection's FIRST message, within 5 s: the site's pass for this route (an EdDSA JWT whose `aud` is the
    /// door's public URL, living at most 120 s), taken once.
    Pass(PassMessage),
    /// A request.
    Request(Envelope),
}

/// The pass message: the pass and nothing else.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code, clippy::allow_attributes)] // the schema's own types: derived, never built
struct PassMessage {
    /// The pass.
    pass: String,
}

/// A request: the hub it is for, its id, and the hub's own request body.
#[derive(JsonSchema)]
#[serde(tag = "hub", rename_all = "lowercase", deny_unknown_fields)]
#[allow(dead_code, clippy::allow_attributes)] // the schema's own types: derived, never built
enum Envelope {
    /// A request of the backtest hub: runs, jobs, strategy files, saved runs, the quota.
    Backtesthub {
        /// The id every frame of its answer carries: the page's own, unique among its requests waiting.
        id: u64,
        /// The backtest hub's request.
        request: Box<backtest::Request>,
    },
    /// A request of the data hub: the market history and the store's catalog.
    Datahub {
        /// The id every frame of its answer carries: the page's own, unique among its requests waiting.
        id: u64,
        /// The data hub's request.
        request: Box<data::Request>,
    },
}

/// What the door sends: a frame of the answer to request `id`.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code, clippy::allow_attributes)] // the schema's own types: derived, never built
enum DoorMessage {
    /// A progress frame (`{"Progress": …}`) of the backtest hub's answer: another frame of it follows.
    BacktesthubReply {
        /// The request's id.
        id: u64,
        /// The frame.
        reply: backtest::Response,
    },
    /// The last frame of the backtest hub's answer, or the door's refusal of the request.
    BacktesthubEnd {
        /// The request's id.
        id: u64,
        /// The frame.
        end: backtest::Response,
    },
    /// The data hub's answer (one frame), or the door's refusal of the request.
    DatahubEnd {
        /// The request's id.
        id: u64,
        /// The frame.
        end: data::Response,
    },
}

/// `value` with the keys of every object sorted, at every depth.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect::<Map<_, _>>())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The render: the schema of [`WsProtocol`], pretty, its keys sorted, ending in a newline.
fn render() -> String {
    let schema = serde_json::to_value(schemars::schema_for!(WsProtocol)).expect("a schema is JSON");
    let mut text = serde_json::to_string_pretty(&sorted(schema)).expect("JSON prints");
    text.push('\n');
    text
}

/// The committed copy's path.
fn committed_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_FILE)
}

/// **The committed copy is the render, byte for byte.**
#[test]
fn the_committed_schema_is_the_render() {
    let committed = std::fs::read_to_string(committed_path()).unwrap_or_default();
    let render = render();
    assert!(
        committed == render,
        "{SCHEMA_FILE} is not the render of the /v1/ws types (an answer gained or lost a field, or a verb moved): \
         write it again with `cargo test -p vike-accesshub ws::schema_tests::bless_the_committed_schema -- --ignored` \
         and read the diff. The render is {} bytes, the copy {}.",
        render.len(),
        committed.len()
    );
}

/// **Every field of an answer is in the schema**, so a field added to one changes the render and the gate above
/// fails: `JobWire`, the answer a page polls a job with, checked against serde's own field list. And the envelope's
/// two hubs, the pass message and the three answer shapes are there.
#[test]
fn every_field_of_a_polled_answer_is_in_the_schema() {
    let schema: Value = serde_json::from_str(&render()).expect("JSON");
    let job = &schema["$defs"]["JobWire"]["properties"];
    for field in vike_utility::serde_fields::declared_fields::<JobWire>() {
        assert!(job.get(*field).is_some(), "JobWire's `{field}` is not in the schema: {job}");
    }
    let text = schema.to_string();
    for word in
        ["\"backtesthub\"", "\"datahub\"", "\"pass\"", "\"reply\"", "\"end\"", "\"Refused\""]
    {
        assert!(text.contains(word), "the schema names {word}");
    }
}

/// Writes the render over the committed copy: run by hand, in a lane (the module doc), then read the diff.
#[test]
#[ignore = "writes the committed schema: run by hand, in a lane, then read the diff"]
fn bless_the_committed_schema() {
    let path = committed_path();
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    std::fs::write(&path, render()).expect("the schema written");
}
