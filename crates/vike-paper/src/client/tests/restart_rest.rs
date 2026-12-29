//! A restart keeps the book's resting orders (decision 0127's amendment of 2026-12-09, the owner's rule of 2026-10-20):
//! the boot hands each journaled resting order back (`ExecutionClient::rest_restored`), and the book rests it again at
//! what is left of it, with no event, so it fills exactly as the book that took it by `submit` fills it. A fired
//! stop-limit rests as its `Limit`, a partly filled market-to-limit as the `Limit` at its fill's price, a trailing order
//! trails from the journaled mark, and the multi-book routes each order to its symbol's book.

use super::support::{bar, drain};
use super::trigger_kinds::apply_all;
use super::*;
use vike_execution::ExecutionClient;
use vike_model::{OrderKind, OrderRecord, OrderRequest, OrderStatus, OrderType, Venue};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";

fn req(
    id: &str,
    order_type: OrderType,
    side: i32,
    trigger: Option<f64>,
    price: Option<f64>,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type,
        price,
        trigger_price: trigger,
        ..Default::default()
    }
}

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.001, 0.002)
}

/// `(side, size, price, maker, timestamp)` of every fill so far.
fn fills(c: &ExecutionClientPaper) -> Vec<(i32, f64, f64, bool, i64)> {
    c.fills
        .lock()
        .unwrap()
        .iter()
        .map(|f| (f.side, f.size, f.price, f.is_maker, f.timestamp))
        .collect()
}

/// `book` takes `r` by `submit` and sees `bars`: the record its FSM holds then is what the journal carries.
fn journaled(c: &mut ExecutionClientPaper, r: &OrderRequest, bars: &[Bar]) -> OrderRecord {
    let mut fsm = OrderRecord::new(r.clone());
    c.submit(r, &table()).unwrap();
    for b in bars {
        c.on_bar(b);
    }
    apply_all(&mut fsm, &drain(c));
    fsm
}

/// The restarted twin: a fresh book handed `fsm` back says it rests it and emits nothing.
fn restarted(
    mut c: ExecutionClientPaper,
    fsm: &OrderRecord,
    mark: Option<f64>,
    last_fill_n: u64,
) -> ExecutionClientPaper {
    assert!(c.rest_restored(fsm, mark, last_fill_n), "it rests again");
    assert!(
        drain(&mut c).is_empty(),
        "a restored order says nothing: its FSM is already where it was"
    );
    c
}

/// Every fixed-level kind rests again and fills on the next bar exactly as the book that never restarted fills it, and
/// its FSM takes the restored book's events from where it was.
#[test]
fn a_restored_order_rests_again_emits_nothing_and_fills_as_if_never_restarted() {
    use OrderType::{Limit, Stop, StopLimit, TakeProfit};
    let rows = [
        ("limit buy", Limit, 1, None, Some(99.0)),
        ("stop sell", Stop, -1, Some(99.0), None),
        ("stop-limit sell", StopLimit, -1, Some(99.0), Some(98.5)),
        ("market-if-touched buy", TakeProfit, 1, Some(99.0), None),
        ("limit-if-touched sell", TakeProfit, -1, Some(101.0), Some(101.5)),
    ];
    let quiet = bar(1_000, 100.0, 100.5, 99.5, 100.0);
    let wide = bar(2_000, 100.0, 102.0, 98.0, 100.0);
    for (case, order_type, side, trigger, price) in rows {
        let r = req(case, order_type, side, trigger, price);
        let mut kept = book();
        let mut fsm = journaled(&mut kept, &r, std::slice::from_ref(&quiet));
        assert_eq!(fsm.status, OrderStatus::Accepted, "{case}");
        assert!(fills(&kept).is_empty(), "{case}: nothing filled before the restart");
        let mut back = restarted(book(), &fsm, Some(100.0), 0);
        kept.on_bar(&wide);
        back.on_bar(&wide);
        assert_eq!(fills(&back), fills(&kept), "{case}");
        assert_eq!(fills(&back).len(), 1, "{case}: the wide bar fills it");
        apply_all(&mut fsm, &drain(&mut back));
        assert_eq!(fsm.status, OrderStatus::Filled, "{case}");
        assert!(back.pending.is_empty(), "{case}");
    }
}

/// A market-to-limit the volume cap cut rests what is left as the `Limit` at its fill's price; restored, that remainder
/// rests again there, at its size, and fills as the kept one does. Its next fill is minted past `last_fill_n`, the
/// journaled fill's `paper-mtl-1`, which the engine's restored ledgers hold: a fresh book counting from one again would
/// mint that id a second time, and the engine would refuse the fill as already folded, silently.
#[test]
fn a_partly_filled_order_rests_its_remainder() {
    let capped = || book().with_volume_limit(0.5);
    let r = req("mtl", OrderType::MarketToLimit, 1, None, None);
    let mut kept = capped();
    kept.on_bar(&Bar { volume: 10.0, ..bar(0, 100.0, 100.0, 100.0, 100.0) });
    let cut = Bar { volume: 0.5, ..bar(60_000, 101.0, 102.0, 100.5, 101.5) };
    let fsm = journaled(&mut kept, &r, &[cut]);
    assert_eq!((fsm.status, fsm.filled_qty), (OrderStatus::PartiallyFilled, 0.25));
    let mut back = restarted(capped(), &fsm, Some(101.5), 1);
    let terms = |c: &ExecutionClientPaper| {
        let o = c.resting(key("mtl")).expect("the remainder rests");
        (o.kind, o.size, o.price)
    };
    assert_eq!(terms(&back), (OrderKind::Limit, 0.75, Some(101.0)));
    assert_eq!(terms(&back), terms(&kept));
    let next = Bar { volume: 10.0, ..bar(120_000, 101.5, 101.5, 100.0, 100.5) };
    kept.on_bar(&next);
    back.on_bar(&next);
    assert_eq!(
        fills(&back),
        fills(&kept)[1..].to_vec(),
        "the remainder fills as the kept one does"
    );
    let ids: Vec<vike_model::events::TradeId> = drain(&mut back)
        .into_iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.trade_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        [vike_model::events::TradeId::paper(key("mtl"), 2)],
        "minted past the journaled fill"
    );
}

/// A stop-limit the market fired short of its limit rests as the `Limit` at L (`judge`'s release, said once with
/// `OrderTriggered` before the restart); restored, it rests there again, not as a stop that would fire a second time.
#[test]
fn a_triggered_stop_limit_rests_as_its_limit() {
    let r = req("sl", OrderType::StopLimit, 1, Some(101.0), Some(100.0));
    let mut kept = book();
    let mut fsm = journaled(&mut kept, &r, &[bar(1_000, 103.0, 105.0, 102.0, 104.0)]);
    assert_eq!(fsm.status, OrderStatus::Triggered);
    let mut back = restarted(book(), &fsm, Some(104.0), 0);
    let terms = |c: &ExecutionClientPaper| {
        let o = c.resting(key("sl")).expect("it rests");
        (o.kind, o.price, o.limit)
    };
    assert_eq!(terms(&back), (OrderKind::Limit, Some(100.0), None));
    let next = bar(2_000, 99.0, 101.0, 98.0, 100.0);
    kept.on_bar(&next);
    back.on_bar(&next);
    assert_eq!(fills(&back), fills(&kept));
    assert_eq!(fills(&back), [(1, 1.0, 99.0, true, 2_000)]);
    apply_all(&mut fsm, &drain(&mut back));
    assert_eq!(fsm.status, OrderStatus::Filled);
}

/// A stop-limit restored BEFORE it fired is still an order of a kind: the bar that crosses its trigger short of its
/// limit says `OrderTriggered`, once, and leaves it resting as the `Limit` at L, as on the book that never restarted;
/// a later bar that reaches L fills it. The restore door raises the idle word's kind bit for it (`rest_journaled`,
/// `BUSY_KIND_RESTING`): without the bit the bar's pass is the plain one, which says no release, so the record would
/// stay `Accepted` and the next restart would restore the order untriggered.
///
/// ⚠ Mutation proof: take `rest_journaled`'s setter away and, in a build without `judge_order`'s debug asserts (a
/// release build), the bar that fires the order says nothing.
#[test]
fn a_restored_stop_limit_that_fires_short_of_its_limit_says_so_and_rests_as_its_limit() {
    let r = req("sl", OrderType::StopLimit, 1, Some(101.0), Some(100.0));
    let mut kept = book();
    let mut fsm = journaled(&mut kept, &r, &[bar(1_000, 100.0, 100.5, 99.5, 100.0)]);
    assert_eq!(fsm.status, OrderStatus::Accepted, "not fired before the restart");
    let mut back = restarted(book(), &fsm, Some(100.0), 0);
    // the open of 103 is past the trigger of 101; the low of 102 does not come down to the limit of 100
    let fires = bar(2_000, 103.0, 105.0, 102.0, 104.0);
    kept.on_bar(&fires);
    back.on_bar(&fires);
    let said = drain(&mut back);
    let [Event::OrderTriggered(t)] = said.as_slice() else {
        panic!("the release is said once: {said:?}");
    };
    assert_eq!((t.order_client_id, t.timestamp), (key("sl"), 2_000));
    assert_eq!(format!("{said:?}"), format!("{:?}", drain(&mut kept)), "as the kept book says it");
    let terms = |c: &ExecutionClientPaper| {
        let o = c.resting(key("sl")).expect("it rests");
        (o.kind, o.price, o.limit)
    };
    assert_eq!(terms(&back), (OrderKind::Limit, Some(100.0), None));
    assert!(fills(&back).is_empty(), "the limit was not reached");
    apply_all(&mut fsm, &said);
    assert_eq!(fsm.status, OrderStatus::Triggered);
    let reaches = bar(3_000, 99.0, 101.0, 98.0, 100.0);
    kept.on_bar(&reaches);
    back.on_bar(&reaches);
    assert_eq!(fills(&back), fills(&kept));
    assert_eq!(fills(&back), [(1, 1.0, 99.0, true, 3_000)]);
    apply_all(&mut fsm, &drain(&mut back));
    assert_eq!(fsm.status, OrderStatus::Filled);
}

/// A trailing order trails from the journaled MARK: the extreme the book had ratcheted to is not journaled. With no mark
/// there is no price to trail from, so it does not rest (the boot reports it gone); one with an activation the mark has
/// not reached rests unarmed, as at its submit.
#[test]
fn a_trailing_order_restored_trails_from_the_journaled_mark() {
    let trailing =
        OrderRequest { trail: Some(5.0), ..req("tr", OrderType::Trailing, -1, None, None) };
    let mut kept = book();
    kept.on_bar(&bar(1_000, 100.0, 100.0, 100.0, 100.0));
    let fsm = journaled(&mut kept, &trailing, &[bar(2_000, 100.0, 110.0, 100.0, 108.0)]);
    assert_eq!(
        kept.resting(key("tr")).map(|o| o.extreme),
        Some(Some(110.0)),
        "ratcheted before the restart"
    );
    let back = restarted(book(), &fsm, Some(108.0), 0);
    assert_eq!(
        back.resting(key("tr")).map(|o| o.extreme),
        Some(Some(108.0)),
        "trails from the mark"
    );

    let mut no_price = book();
    assert!(!no_price.rest_restored(&fsm, None, 0), "no price to trail from: not rested");
    assert!(no_price.pending.is_empty() && drain(&mut no_price).is_empty());

    let armed_at_120 = OrderRecord::new(OrderRequest { trigger_price: Some(120.0), ..trailing });
    let back = restarted(book(), &armed_at_120, Some(108.0), 0);
    assert_eq!(
        back.resting(key("tr")).map(|o| o.extreme),
        Some(None),
        "not armed: 108 is short of 120"
    );
}

/// A restored reduce-only order sends its book's passes the watched way, as its `submit` did: the reduce-only law and
/// R33b's sweep are read nowhere else (`lone_pass_max` 0 and `reduce_only_rests`, which picks `judge_reduce_only`).
#[test]
fn a_restored_reduce_only_order_is_one_the_sweep_looks_for() {
    let stop = |id: &str, reduce_only: bool| {
        OrderRecord::new(OrderRequest {
            reduce_only,
            ..req(id, OrderType::Stop, -1, Some(99.0), None)
        })
    };
    let ro = restarted(book(), &stop("ro", true), Some(100.0), 0);
    assert_eq!((ro.lone_pass_max, ro.reduce_only_rests), (0, true));
    let plain = restarted(book(), &stop("plain", false), Some(100.0), 0);
    assert_eq!((plain.lone_pass_max, plain.reduce_only_rests), (1, false));
}

/// The multi-book hands a restored order to its symbol's book, as it routes a submit.
#[test]
fn the_multi_book_routes_a_restored_order_to_its_symbols_book() {
    let mut multi = crate::ExecutionClientPaperMulti::new();
    multi.add_book(book());
    multi.add_book(ExecutionClientPaper::new(Venue::Sim, "ETHUSDT", 0.0, 0.0, 0.0));
    let eth = OrderRecord::new(OrderRequest {
        symbol: "ETHUSDT".into(),
        ..req("eth", OrderType::Limit, 1, None, Some(50.0))
    });
    assert!(multi.rest_restored(&eth, None, 0));
    let rests = |symbol: &str| {
        multi.book(Symbol::new(symbol)).and_then(|b| b.resting(key("eth"))).is_some()
    };
    assert!(rests("ETHUSDT") && !rests(SYMBOL));
    let nowhere = OrderRecord::new(OrderRequest {
        symbol: "SOLUSDT".into(),
        ..req("sol", OrderType::Limit, 1, None, Some(5.0))
    });
    assert!(!multi.rest_restored(&nowhere, None, 0), "no book for its symbol: not rested");
}
