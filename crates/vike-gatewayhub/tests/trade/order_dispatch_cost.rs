//! **What one order costs the gatewayhub between the lease's reader and the venue adapter**, in instructions and
//! allocations: the harness of a callgrind and DHAT A/B (`order_dispatch_cost.sh` beside this file runs it).
//!
//! In process and socketless: the session the server holds over a scripted binance lane, its lease driven frame by
//! frame as the server's reader drives it (the bounds, the command watermark, the spelling verdict, then the dispatch
//! thread's dedup, HALT gate and budget, and the scripted client's call), with a binance kept list held so a symbol's
//! facts are read off a kept row as they are in production. No frame is encoded and no socket is touched.
//!
//! One `#[ignore]`d test per verb (`submit`, `cancel`, `modify`) and size (`<verb>_500`, `<verb>_2500`), no
//! environment read. The script runs both sizes of a verb and divides the difference by the difference of the sizes,
//! so what a run does once (the process, the session, the adapter's start, the barrier) cancels. The short test
//! beside them checks that the harness still lands every command, so a rotted harness is red.
#![cfg(feature = "trade")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use vike_gatewayhub::budget::ledger::Budget;
use vike_gatewayhub::testkit::trade::{ExecutionCall, TradeLaneScript};
use vike_gatewayhub::testkit::trade_rig::{hub_config, start_args};
use vike_gatewayhub::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use vike_gatewayhub::trade::session::{AccountSessions, TradeLeaseOpenRequest};
use vike_gatewayhub_client::proto::{TradeDown, TradeUp};
use vike_model::{
    AccountTier, Contract, ContractPerp, Instrument, Margining, OrderCancelIntent, OrderRequest,
};
use vike_order_sessions::test_support::key;

const WAIT: Duration = Duration::from_secs(60);
const SYMBOL: &str = "BTCUSDT.P";

/// binance's kept list as the datahub keeps it, its perpetual row filled as the venue's listing fills one (a clone of
/// it was what each order paid before its facts were kept).
fn hold_binance_list() {
    let perp = |raw: &str, base: &str| {
        let mut row = Instrument::new(
            vike_model::Venue::Binance,
            raw,
            base,
            "USDT",
            Contract::Perp(ContractPerp {
                margining: Margining::Linear,
                settle: vike_model::Asset::USDT,
                value_currency: None,
                funding_interval_ms: Some(28_800_000),
                settling_ms: None,
            }),
        );
        row.description = format!("{base}USDT perpetual");
        row.contract_type = Some("PERPETUAL".into());
        row.underlying_sub_type = vec!["Layer-1".into()];
        row.venue_figures = BTreeMap::from([
            ("maintMarginPercent".into(), 2.5),
            ("requiredMarginPercent".into(), 5.0),
        ]);
        row
    };
    vike_catalog::hold_kept_list(
        "binance",
        vec![
            Instrument::new(
                vike_model::Venue::Binance,
                "BTCUSDT",
                "BTC",
                "USDT",
                Contract::CryptoSpot,
            ),
            perp("BTCUSDT.P", "BTC"),
            perp("ETHUSDT.P", "ETH"),
        ],
    );
}

fn open_request() -> TradeLeaseOpenRequest {
    TradeLeaseOpenRequest {
        client_id: "tradehub-1".to_string(),
        account: vike_execution::testing::account_key("binance"),
        tier: AccountTier::Demo,
        resume: None,
        takeover: false,
        key_id: Some("nk-test".to_string()),
        closer: Arc::new(|| {}),
    }
}

fn order(i: usize) -> OrderRequest {
    OrderRequest {
        order_client_id: key(&format!("c{i}")),
        venue: vike_model::Venue::Binance,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        timestamp: 1_700_000_000_000,
        ..Default::default()
    }
}

/// Read the lease's frames until one `wanted` is read.
fn await_frame(lease: &Arc<TradeLeaseHold>, wanted: impl Fn(&TradeDown) -> bool) {
    loop {
        match lease.next(WAIT) {
            TradeLeaseHoldNext::Frame(frame) if wanted(&frame) => return,
            TradeLeaseHoldNext::Frame(_) => {}
            other => panic!("expected a frame, got {other:?}"),
        }
    }
}

/// Send `n` commands of `verb` through one lease and return how many of them the adapter was handed, once the dispatch
/// thread has handled every one.
fn run(verb: &str, n: usize, with_list: bool) -> usize {
    if with_list {
        hold_binance_list();
    }
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = AccountSessions::new(Arc::new(lane.clone()), hub_config(), Arc::new(Budget::new()));
    let lease = hub.open(open_request()).unwrap_or_else(|e| panic!("the open: {e:?}")).lease;
    let mut start = start_args();
    start.symbol = SYMBOL.to_string();
    start.reconcile_enabled = false;
    assert_eq!(lease.handle(TradeUp::AdapterStart(start)), TradeLeaseHoldFlow::Continue);
    await_frame(&lease, |f| matches!(f, TradeDown::AdapterReply { .. }));
    for i in 0..n {
        let command_sequence = u64::try_from(i + 1).expect("a small count");
        let frame = match verb {
            "submit" => TradeUp::Submit { command_sequence, order: order(i) },
            "cancel" => TradeUp::Cancel {
                command_sequence,
                order_client_id: key(&format!("c{i}")),
                intent: OrderCancelIntent::Unspecified,
            },
            "modify" => TradeUp::Modify {
                command_sequence,
                order: order(i),
                new_qty: None,
                new_price: Some(101.0),
                new_trigger_price: None,
            },
            other => panic!("ORDER_COST_VERB `{other}`: submit, cancel or modify"),
        };
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
        // The command's ack, as the writer would take it: the control queue is bounded.
        while let TradeLeaseHoldNext::Frame(_) = lease.next(Duration::ZERO) {}
    }
    // The dispatch thread runs its queue in order: the answer to a query sent after the last command says it handled
    // every one.
    let barrier = TradeUp::WireIds { rid: 9, order_client_ids: Vec::new() };
    assert_eq!(lease.handle(barrier), TradeLeaseHoldFlow::Continue);
    await_frame(&lease, |f| matches!(f, TradeDown::WireIdsReply { rid: 9, .. }));
    let calls = lane.adapter("binance", None).expect("the adapter started").calls();
    hub.end_attached_leases();
    hub.shutdown();
    calls
        .iter()
        .filter(|call| match verb {
            "submit" => matches!(call, ExecutionCall::Submit(_)),
            "cancel" => matches!(call, ExecutionCall::Cancel { .. }),
            _ => matches!(call, ExecutionCall::Modify { .. }),
        })
        .count()
}

/// The harness lands every command of every verb (with no list held: a held list is process-wide, and this one runs
/// beside the binary's other tests).
#[test]
fn the_cost_harness_lands_every_command() {
    for verb in ["submit", "cancel", "modify"] {
        assert_eq!(run(verb, 8, false), 8, "{verb}");
    }
}

/// The smaller size of a measurement ([`SIZE_LARGE`] the larger); the script reads both off the test names.
const SIZE_SMALL: usize = 500;
/// The larger size of a measurement.
const SIZE_LARGE: usize = 2_500;

/// One measurement, alone in its process (`--exact`), under valgrind.
fn measure(verb: &str, n: usize) {
    assert_eq!(run(verb, n, true), n, "{verb}");
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn submit_500() {
    measure("submit", SIZE_SMALL);
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn submit_2500() {
    measure("submit", SIZE_LARGE);
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn cancel_500() {
    measure("cancel", SIZE_SMALL);
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn cancel_2500() {
    measure("cancel", SIZE_LARGE);
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn modify_500() {
    measure("modify", SIZE_SMALL);
}

#[test]
#[ignore = "a measurement: order_dispatch_cost.sh runs it under callgrind and DHAT"]
fn modify_2500() {
    measure("modify", SIZE_LARGE);
}
