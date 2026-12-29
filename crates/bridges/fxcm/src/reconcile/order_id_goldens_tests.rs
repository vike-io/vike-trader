//! **The reconcile parsers' order-id goldens** (plan D, N5″-4 phase 1): what the Orders and Trades listings name as our
//! order client id, written in full to `tests/fixtures/order_id_goldens/reconcile.txt` (`crate::golden_transcript`).
//!
//! FXCM's rows carry no id of ours (the shim sets no `CustomID` of the order's own): a row names our order client id only
//! through the venue order id the exec thread bound (`crate::execution::registry`), and every other row names none. The
//! reports stayed TEXT through N5″-4 (the coordinator, 2026-12-06); N5″-5 moved them to the key and left this golden as
//! it was: a report's key is written as its text, through the process's test table it was parsed into
//! (`vike_model::orders::client_id::with_order_table`). Pinned over a table of their own: `parse_orders_with` (one
//! symbol's rows), `parse_fills_with` (ours, a foreign trade, a remainder reported under its root, an unstamped row and an
//! id-less row skipped) and the operator's open-orders read (`open_orders_from`), before and after an order is forgotten.

use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::table;

use crate::execution::registry::OrderClientIdLookup;
use crate::execution::trade_roots::TradeRoots;
use crate::golden_transcript::Transcript;
use crate::reconcile::{parse_fills_with, parse_orders_with};

const GOLDEN: &str = include_str!("../../tests/fixtures/order_id_goldens/reconcile.txt");

/// The Orders table as `forex_connect_orders` writes it: our entries under four id readings, one the platform placed,
/// one of another pair, and a row with no order id.
const ORDERS: &str = r#"[
    {"order_id":"917000301","instrument":"EUR/USD","buysell":"B","amount":1000,"type":"LE","status":"W"},
    {"order_id":"917000302","instrument":"EUR/USD","buysell":"S","amount":2000,"type":"SE","status":"W"},
    {"order_id":"917000303","instrument":"EUR/USD","buysell":"B","amount":3000,"type":"S","status":"W"},
    {"order_id":"917000304","instrument":"EUR/USD","buysell":"S","amount":4000,"type":"L","status":"W"},
    {"order_id":"917000305","instrument":"EUR/USD","buysell":"B","amount":5000,"type":"LE","status":"W"},
    {"order_id":"917000306","instrument":"GBP/USD","buysell":"S","amount":6000,"type":"SE","status":"W"},
    {"order_id":"","instrument":"EUR/USD","buysell":"B","amount":7000,"type":"LE","status":"W"}
]"#;

/// The Trades table with its open times merged (`crate::reconcile::with_open_times`): a trade of ours, a remainder of a
/// trade of ours (its origin the root), a foreign trade, a trade of ours with no open time, and a row with no trade id.
/// Opened 2023-03-15 12:00 UTC (OLE days `45000.5`), far from any run's clock, so the fill's stamp is pinned.
const TRADES: &str = r#"[
    {"trade_id":"287000301","order_id":"917000301","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":45000.5},
    {"trade_id":"287000303","trade_id_origin":"287000302","order_id":"917000302","instrument":"EUR/USD","buysell":"S","amount":600,"open_rate":1.2,"commission":-0.04,"open_time":45000.5},
    {"trade_id":"287000304","order_id":"917000399","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":45000.5},
    {"trade_id":"287000305","order_id":"917000303","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":0.0},
    {"order_id":"917000304","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":45000.5}
]"#;

/// Our orders as the exec thread binds them: a strategy's v2 id, the engine's, a v1 id and a legacy text; an empty venue
/// id binds nothing.
fn ours() -> OrderClientIdLookup {
    let mut ours = OrderClientIdLookup::default();
    ours.bind(&"917000301".into(), &"S000109lq6ie7tdnopzCL".into());
    ours.bind(&"917000302".into(), &"E000009lq6ie7tdnopzCL".into());
    ours.bind(&"917000303".into(), &"deadbeef9".into());
    ours.bind(&"917000304".into(), &"fxt2fx0801".into());
    ours.bind(&"".into(), &"deadbeef10".into());
    ours
}

fn listings(t: &mut Transcript, ours: &OrderClientIdLookup) {
    let sessions = table();
    for symbol in ["EURUSD", "GBPUSD"] {
        for row in parse_orders_with(ORDERS, symbol, ours, &sessions).expect("orders") {
            t.json("order", with_order_table(&sessions, || serde_json::to_string(&row)));
        }
    }
    let fills = parse_fills_with(TRADES, "EURUSD", &mut TradeRoots::default(), ours, &sessions)
        .expect("fills");
    for row in fills {
        t.json("fill", with_order_table(&sessions, || serde_json::to_string(&row)));
    }
    let (orders, truncated) = super::open_orders_from(ORDERS, ours).expect("open orders");
    t.say(&format!("open orders truncated {truncated}"));
    for row in orders {
        t.json("open order", serde_json::to_string(&row));
    }
}

#[test]
fn the_reconcile_parsers_order_ids_match_their_golden() {
    let mut t = Transcript::default();
    let mut ours = ours();
    t.case(
        "every listing names our order client id by the venue order id, and no other row names one",
    );
    listings(&mut t, &ours);
    t.case("an order the exec thread forgot names none");
    ours.forget(&"917000301".into());
    ours.forget(&"917000303".into());
    listings(&mut t, &ours);
    t.assert_matches("reconcile", GOLDEN);
}
