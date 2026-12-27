//! The OFFLINE tools — `profile_template`, and `decode_order_id`'s decode.
//!
//! `profile_template` takes no `&Server`: it reads the compiled-in profile schema and opens no socket, which
//! is exactly what `annotations.openWorldHint == false` declares in `tools_spec` and what the `offline` profile
//! ring is derived from. Split out of `src/lib.rs` (code-layout phase 2, task 9); `Server::call_tool` routes to
//! them by name. The strategy-authoring tools (`validate_strategy`, `discover_params`, `list_templates`,
//! `list_indicators`) are not here since 2026-11-25: they ask the backtesthub
//! (`crates/vike-mcp/src/backtest_tools.rs`), so the `offline` ring does not serve them.
//!
//! `decode_order_id` is pure too and answers with no server, but `Server::call_tool` hands it what the
//! node gave ([`DecodeNode`]: the frame, and the mount rows for an id naming a strategy), so its spec
//! says `openWorldHint: true`. It declares `Row::offline_too`: the `offline` ring serves it reading no
//! node, advertised there with `openWorldHint: false`.

use std::sync::Arc;

use serde_json::{Value, json};

use vike_client::refusals::RefusalClientProfileTemplate;
use vike_tradehub_client::wire::{CoreSnapshotWire, MountViewWire};

use super::tool_args::{DecodeOrderIdArgs, ProfileTemplateArgs, parse_args};

/// The published backtest-profile schema, the release's `profile.json`, compiled in. It is rendered from the profile's
/// types (`crates/vike-backtest/src/run/profile_surface_tests.rs`'s `bless_the_committed_fixture`), so this server
/// answers what this build's backtesthub parses and writes none of it by hand.
pub(super) const PROFILE_SCHEMA: &str =
    include_str!("../../vike-backtest/tests/fixtures/profile.json");

/// `profile_template`: what a backtest profile may say, projected from [`PROFILE_SCHEMA`]. With no `table`, every
/// table with its key names (a few KB); with one, each of its keys in full, the size `list_indicators` keeps by the
/// same split. An unknown table is refused naming every table.
pub(super) fn tool_profile_template(args: &Value) -> Result<Value, String> {
    // `table` reads as absent when it is no text, so the parse refuses nothing.
    let args: ProfileTemplateArgs = parse_args(args, |_, _| String::new())?;
    let schema: Value = serde_json::from_str(PROFILE_SCHEMA)
        // not-a-refusal: the schema is the repo's own compiled-in file; an unreadable one is a build bug
        .map_err(|e| format!("this build's profile schema is not JSON: {e}"))?;
    let tables = schema["tables"].as_array().map(Vec::as_slice).unwrap_or_default();
    let keys = schema["keys"].as_array().map(Vec::as_slice).unwrap_or_default();
    let Some(name) = args.table else {
        let rows: Vec<Value> = tables
            .iter()
            .map(|table| {
                let names: Vec<&Value> = keys_of(keys, table["table"].as_str().unwrap_or_default())
                    .map(|key| &key["key"])
                    .collect();
                json!({
                    "table": table["table"],
                    "required": table["required"],
                    "array_of_tables": table["array_of_tables"],
                    "keys": names,
                })
            })
            .collect();
        return Ok(json!({
            "tables": rows,
            "note": "every table of a backtest profile TOML, \"\" the top level. Call again with `table` for each of its keys in full: type, required, default, the words it takes and what it means."
        }));
    };
    let Some(table) = tables.iter().find(|table| table["table"] == name.as_str()) else {
        let names: Vec<String> = tables
            .iter()
            .map(|table| format!("{:?}", table["table"].as_str().unwrap_or_default()))
            .collect();
        return Err(RefusalClientProfileTemplate::UnknownTable {
            table: name,
            tables: names.join(", "),
        }
        .rendered());
    };
    let rosters = schema["rosters"].as_array().map(Vec::as_slice).unwrap_or_default();
    let rows: Vec<Value> = keys_of(keys, &name)
        .map(|key| {
            let mut row =
                json!({ "key": key["key"], "type": key["type"], "required": key["required"] });
            if key["shape"] != "scalar" {
                row["shape"] = key["shape"].clone();
            }
            if key["default"]["kind"] == "named" {
                row["default"] = key["default"]["value"].clone();
            }
            if let Some(roster) = rosters.iter().find(|roster| roster["id"] == key["roster_id"]) {
                row["values"] = roster["members"].clone();
            }
            if key["short"].is_string() {
                row["about"] = key["short"].clone();
            }
            row
        })
        .collect();
    Ok(json!({
        "table": name,
        "required": table["required"],
        "array_of_tables": table["array_of_tables"],
        "keys": rows,
    }))
}

/// The keys of one profile table, in the schema's order.
fn keys_of<'a>(keys: &'a [Value], table: &'a str) -> impl Iterator<Item = &'a Value> {
    keys.iter().filter(move |key| key["table"] == table)
}

/// `decode_order_id`'s one argument. Only a missing id is a tool error: an id this platform did not
/// mint is an answer (`form: "other"`).
pub(super) fn decode_order_id_arg(args: &Value) -> Result<String, String> {
    let missing = "decode_order_id requires an `order_client_id` string argument";
    let args: DecodeOrderIdArgs = parse_args(args, |_, _| missing.to_string())?;
    args.order_client_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| missing.to_string())
}

/// What a decode had from the node; the answer's `node` field names the variant.
pub(super) enum DecodeNode {
    /// `offline`: the `offline` ring reads no node.
    Offline,
    /// `none`: no `--node`.
    NoNode,
    /// `read`: the node's frame, and its mount rows when the id names a strategy (none otherwise).
    Read(Arc<CoreSnapshotWire>, Vec<MountViewWire>),
    /// `unreachable`: a read it needed failed (`node_error`) and the names it gives are null; the
    /// frame's names stay when only the mount rows failed.
    Unreachable(Option<Arc<CoreSnapshotWire>>, String),
}

/// What an order client id says (decision 0270's MCP decode surface, the twin of `vike-trader trade order
/// decode`): `vike_client::verbs::decode_order_client_id`'s answer, the codes and the words with the names `node`
/// gave (the account's label, the strategy behind a mount's code, the group's legs resting now), plus
/// `node`, so a null name is never read as one the node does not know when no node was asked.
pub(super) fn tool_decode_order_id(id: &str, node: DecodeNode) -> Value {
    let (frame, mounts, said, why) = match node {
        DecodeNode::Offline => (None, Vec::new(), "offline", None),
        DecodeNode::NoNode => (None, Vec::new(), "none", None),
        DecodeNode::Read(frame, mounts) => (Some(frame), mounts, "read", None),
        DecodeNode::Unreachable(frame, why) => (frame, Vec::new(), "unreachable", Some(why)),
    };
    let mut answer = vike_client::verbs::decode_order_client_id(id, frame.as_deref(), &mounts);
    answer["node"] = json!(said);
    if let Some(why) = why {
        answer["node_error"] = json!(why);
    }
    answer
}
