//! `vike-trader trade order stops` - the operator's armed CORE-HELD reduce-only stops, read off the node's
//! OBSERVE snapshot: the reduce-only trigger rows of the ONE emulated-order list
//! (`CoreSnapshotWire::core_held_stops_listed`, decisions 0199's amendment and 0275), the same rows `order ls`
//! prints in its EMULATED block, so a stop is never listed from two lists. `CoreSnapshotWire::core_held_stops`
//! stays on the wire for MCP and older desktops; no CLI view reads it.
//!
//! A reduce-only `--type stop` on a venue whose capability row has no reduce-only stop (polymarket, ig) is
//! not an order at the venue: THE NODE holds it and fires a capped market at the trigger. So the venue's
//! orders never show it. A restored stop that waits for its account's first reconcile pass says `HELD`; one
//! re-armed after a refused or part-filled close says how many times. `trade order cancel <ID>` disarms a
//! row by the id printed here, or by its CLIENT ID (the operator's own order client id it was armed under, decision
//! 0207's amendment of 2026-11-26).
//!
//! A read: it needs the observe key only, and sends nothing.

use std::process::ExitCode;

use vike_tradehub_client::wire::{CORE_HELD_STOP_MEANING, OrderEmulationStopViewWire};

use crate::cmd::args;
use vike_client::hubkeys::HubKeyring;

const COMMAND: &str = "trade order stops";

/// The program name a refusal of this verb's own rules prints under.
const BIN: &str = "vike-trader trade order stops";

/// `--help`'s prose for the verb.
pub(super) const PROSE: &str = "\
A reduce-only `trade order submit ... --type stop --reduce-only` on a venue whose capability row has no \
reduce-only stop (polymarket, ig) is not an order at the venue: THE NODE holds it and sends a market for \
at most the open position at the trigger. The venue's orders never show it; this does, and so does the \
EMULATED block of `trade order ls`, from the same list.

STATE: `armed` is watching the price. `HELD until its account's first reconcile pass` is a stop restored \
from the journal after a restart: it fires only after that pass (or after a lapse, when no pass comes). \
`re-armed Nx` is a stop armed again after the close it sent was refused or filled only in part.

`trade order cancel <ID>` disarms a stop by the ID printed here, or by its CLIENT ID: the order client id it \
was armed under, which no other order may take while the node runs. It protects only while the node runs, \
and not through an outage, a restart gap or a lost price feed.

--node is the node's OBSERVE address (a read).";

/// `stops`'s command line: the observe address and the output shape.
#[derive(clap::Args, Debug)]
pub(in crate::cmd::trade) struct StopsCommand {
    #[arg(
        long,
        value_name = "HOST:PORT",
        overrides_with = "node",
        help = "the node's observe address [default: config.node_addr]"
    )]
    node: Option<String>,
    #[arg(long, overrides_with = "json", help = "print the rows as one JSON array")]
    json: bool,
}

pub(super) fn run_stops(c: StopsCommand, keys: &HubKeyring) -> ExitCode {
    let node = match super::super::node_or_refusal(c.node, keys.node_addr()) {
        Ok(node) => node,
        Err(why) => return args::refuse(BIN, why),
    };
    let snap = match crate::cmd::trade::observe_read(COMMAND, &node, keys) {
        Ok(snap) => snap,
        Err(exit) => return exit,
    };
    let stops = snap.core_held_stops_listed();
    if c.json {
        println!("{}", stops_json(&stops));
    } else {
        println!("{}", stops_table(&stops));
    }
    ExitCode::SUCCESS
}

/// The human table: one header, a row per stop, then what a core-held stop is.
fn stops_table(rows: &[OrderEmulationStopViewWire]) -> String {
    let width = |header: &str, cell: fn(&OrderEmulationStopViewWire) -> &str| {
        rows.iter().map(|r| cell(r).len()).chain(std::iter::once(header.len())).max().unwrap_or(0)
    };
    // Each stop's ids said once, through the reader's table the frame's keys were read into.
    let ids: Vec<(String, String)> =
        rows.iter().map(|r| (crate::cmd::trade::said(r.arm_id), client_id_of(r))).collect();
    let w_id =
        ids.iter().map(|(id, _)| id.len()).chain(std::iter::once("ID".len())).max().unwrap_or(0);
    let w_named = ids
        .iter()
        .map(|(_, named)| named.len())
        .chain(std::iter::once("CLIENT ID".len()))
        .max()
        .unwrap_or(0);
    let accounts: Vec<String> = rows.iter().map(|r| r.account.word()).collect();
    let w_account =
        accounts.iter().map(String::len).chain(std::iter::once("ACCOUNT".len())).max().unwrap_or(0);
    let w_symbol = width("SYMBOL", |r| r.symbol.as_str());
    let mut out = format!(
        "{:<w_id$} {:<w_named$} {:<w_account$} {:<4} {:>10} {:<w_symbol$} {:>12} STATE",
        "ID", "CLIENT ID", "ACCOUNT", "SIDE", "QTY", "SYMBOL", "TRIGGER"
    );
    if rows.is_empty() {
        out.push_str(
            "\n  (none armed; a node that predates the `emulated-orders` capability lists none \
             either, and the venue's orders never show these: they are not orders at the venue)",
        );
        return out;
    }
    for ((r, account), (id, named)) in rows.iter().zip(&accounts).zip(&ids) {
        out.push_str(&format!(
            "\n{:<w_id$} {:<w_named$} {:<w_account$} {:<4} {:>10} {:<w_symbol$} {:>12} {}",
            id,
            named,
            account,
            vike_model::side_word(r.side),
            // `format_number`, like every engine number of the human tables: a quantity capped to the position
            // is `n * step`, one ULP off its decimal. `--json` keeps the exact value.
            vike_utility::number_text::format_number(r.qty),
            r.symbol,
            vike_utility::number_text::format_number(r.trigger_price),
            state_of(r),
        ));
    }
    out.push_str(&format!(
        "\n  each is {CORE_HELD_STOP_MEANING}; `trade order cancel <ID>` disarms one, and so does its CLIENT ID \
         (the order client id it was armed under, which no other order may take)"
    ));
    out
}

/// The CLIENT ID column: the operator's own id the stop was armed under, `-` when it has none.
fn client_id_of(r: &OrderEmulationStopViewWire) -> String {
    r.order_client_id.map_or_else(|| "-".to_string(), crate::cmd::trade::said)
}

/// The STATE column: armed, held for the first reconcile pass, and/or re-armed after a failed close.
fn state_of(r: &OrderEmulationStopViewWire) -> String {
    let mut state = if r.held {
        "HELD until its account's first reconcile pass".to_string()
    } else {
        "armed".to_string()
    };
    if r.rearms > 0 {
        state.push_str(&format!(", re-armed {}x after a refused or part-filled close", r.rearms));
    }
    state
}

/// The flat JSON form: an array of self-describing rows.
fn stops_json(rows: &[OrderEmulationStopViewWire]) -> String {
    let rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut row = serde_json::json!({
                "id": crate::cmd::trade::said(r.arm_id),
                "venue": r.venue,
                "symbol": r.symbol,
                "account": r.account,
                "side": vike_model::side_word(r.side).to_lowercase(),
                "qty": r.qty,
                "trigger_price": r.trigger_price,
                "held": r.held,
                "rearms": r.rearms,
            });
            // the operator's own id, only when the stop was armed under one (as on the wire)
            if let Some(id) = r.order_client_id {
                row["order_client_id"] = crate::cmd::trade::said(id).into();
            }
            row
        })
        .collect();
    serde_json::Value::Array(rows).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(held: bool, rearms: u8) -> OrderEmulationStopViewWire {
        OrderEmulationStopViewWire {
            // a key of the reader's table (the test table, built with `test-support`), as a decoded frame's
            arm_id: vike_order_sessions::test_support::key("s0a1"),
            venue: "polymarket".into(),
            symbol: "TOKEN".into(),
            account: "polymarket#ALT".into(),
            side: -1,
            qty: 5.0,
            trigger_price: 0.4,
            held,
            rearms,
            order_client_id: None,
        }
    }

    /// An empty list keeps its header and says what silence can mean (an older node lists none either),
    /// so it is never read as a proof that nothing is armed.
    #[test]
    fn an_empty_listing_keeps_its_header_and_does_not_claim_a_proof() {
        let table = stops_table(&[]);
        assert!(table.starts_with("ID "), "{table}");
        assert!(table.contains("none armed") && table.contains("predates"), "{table}");
        assert_eq!(stops_json(&[]), "[]");
    }

    #[test]
    fn a_row_names_the_id_account_side_trigger_and_state_and_the_table_says_what_a_core_held_stop_is()
     {
        let table = stops_table(&[stop(true, 2)]);
        for part in [
            "s0a1",
            "polymarket#ALT",
            "SELL",
            "TOKEN",
            "0.4",
            "HELD until its account's first reconcile pass",
            "re-armed 2x",
            "NODE's memory",
            "trade order cancel <ID>",
        ] {
            assert!(table.contains(part), "{part:?} missing from\n{table}");
        }
        assert!(stops_table(&[stop(false, 0)]).contains("armed"));
        assert!(!stops_table(&[stop(false, 0)]).contains("re-armed"));
    }

    /// A quantity capped to the position and a trigger are `n * step` products: the human table spells
    /// them as a person would (as the order tables do), while `--json` keeps the engine's exact value.
    #[test]
    fn the_table_does_not_print_the_float_tail_of_a_quantity_or_a_trigger() {
        let mut noisy = stop(false, 0);
        noisy.qty = 7.0_f64 * 0.01 * 0.01;
        noisy.trigger_price = 8_092_593.0_f64 * 0.01;
        assert_ne!(noisy.qty.to_string(), "0.0007", "the fixture is off by an ULP");
        assert_eq!(noisy.trigger_price.to_string(), "80925.93000000001");
        let table = stops_table(std::slice::from_ref(&noisy));
        let row = table.lines().nth(1).expect("one stop row");
        for cell in ["0.0007", "80925.93"] {
            assert!(row.split_whitespace().any(|c| c == cell), "{cell} in:\n{table}");
        }
        assert!(!table.contains("0000000"), "{table}");
        let json: Vec<serde_json::Value> =
            serde_json::from_str(&stops_json(std::slice::from_ref(&noisy)))
                .expect("one JSON array");
        assert_eq!(json[0]["qty"].as_f64(), Some(noisy.qty), "--json is the engine's value");
    }

    /// A stop armed under the operator's own id shows it beside the arm id, in the table and in `--json`: the door
    /// refuses a new order under it ("held by this node"), and this is where the operator sees whose it is.
    #[test]
    fn a_stop_armed_under_an_operator_id_shows_it_beside_the_arm_id() {
        let named = OrderEmulationStopViewWire {
            order_client_id: Some(vike_order_sessions::test_support::key("opstop1")),
            ..stop(false, 0)
        };
        let table = stops_table(std::slice::from_ref(&named));
        let header = table.lines().next().expect("a header");
        let row = table.lines().nth(1).expect("one stop row");
        assert!(header.starts_with("ID ") && header.contains("CLIENT ID"), "{table}");
        assert_eq!(
            row.split_whitespace().take(2).collect::<Vec<_>>(),
            ["s0a1", "opstop1"],
            "{table}"
        );
        assert_eq!(
            stops_table(&[stop(false, 0)]).lines().nth(1).and_then(|r| r.split_whitespace().nth(1)),
            Some("-"),
            "a stop armed with no id of its own"
        );
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(&stops_json(&[named])).expect("one JSON array");
        assert_eq!(rows[0]["order_client_id"], "opstop1");
    }

    #[test]
    fn the_json_row_is_flat_and_carries_both_flags() {
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(&stops_json(&[stop(true, 1)])).expect("one JSON array");
        assert_eq!(
            rows[0],
            serde_json::json!({
                "id": "s0a1", "venue": "polymarket", "symbol": "TOKEN", "account": "polymarket#ALT",
                "side": "sell", "qty": 5.0, "trigger_price": 0.4, "held": true, "rearms": 1
            })
        );
    }
}
