//! The paper book's volume cap (`ExecutionClientPaper::with_volume_limit`, the run part's `exchange.volume_limit`): the
//! simulator's own law (`vike_fills::fill_resolution::volume_cap`). A book given none fills whole; a capped fill on a
//! bar takes its share of that bar's traded volume, and what is cut off ends (`CancelCause::VolumeCap`), rests whole (all-or-none) or
//! rests as the `Limit` at its fill's price (market-to-limit); a quote states no traded volume, so it never cuts; a
//! fill at a bar's close is capped by that bar's volume. The bit-for-bit identity with the simulator is
//! `crates/vike-simulator/tests/r7_gate.rs`'s `a_volume_cap_caps_the_same_on_paper_and_in_the_engine`.

use super::support::drain;
use super::*;
use vike_execution::ExecutionClient;
use vike_model::events::CancelCause::VolumeCap;
use vike_model::{OrderAttributes, OrderKind, OrderType, Venue};
use vike_order_sessions::test_support::{key, name, table};

const SYMBOL: &str = "BTCUSDT";
const MINUTE: i64 = 60_000;

/// A symbol-less bar of `volume` traded, stamped `ts`.
fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64, volume: f64) -> Bar {
    Bar { volume, ..super::support::bar(ts, o, h, l, c) }
}

fn req(id: &str, kind: OrderType, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: kind,
        ..Default::default()
    }
}

fn book(cap: Option<f64>) -> ExecutionClientPaper {
    let c = ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0);
    match cap {
        Some(limit) => c.with_volume_limit(limit),
        None => c,
    }
}

/// `(size, price, timestamp)` of every fill so far.
fn fills(c: &ExecutionClientPaper) -> Vec<(f64, f64, i64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.size, f.price, f.timestamp)).collect()
}

/// Every `OrderCanceled` as `(order client id, cause)`, in emit order.
fn cancels(events: &[Event]) -> Vec<(String, vike_model::events::CancelCause)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(x) => Some((name(x.order_client_id).to_string(), x.cause)),
            _ => None,
        })
        .collect()
}

/// **The volume cap adds nothing to the hot book** (F0): its terms live behind the one `terms` pointer, which took the
/// place of the impact model's inline slot, so the book is no bigger than main's 944 bytes before the cap
/// (`-Zprint-type-sizes`, 2026-12-01, a 64-bit target; 856 with it). A later field that must grow it raises this
/// number in its own PR, with its F0.
#[test]
#[cfg(target_pointer_width = "64")]
fn the_volume_cap_does_not_grow_the_hot_book() {
    let size = std::mem::size_of::<ExecutionClientPaper>();
    assert!(size <= 944, "the hot book grew to {size} bytes");
    assert_eq!(std::mem::size_of::<Option<Box<PaperTerms>>>(), 8, "one pointer");
}

/// No cap: a market buy of 1 fills whole on a bar that traded 0.5.
#[test]
fn a_book_given_no_cap_fills_whole() {
    let mut c = book(None);
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    c.submit(&req("m", OrderType::Market, 1, 1.0), &table()).unwrap();
    c.on_bar(&bar(MINUTE, 101.0, 101.0, 101.0, 101.0, 0.5));
    assert_eq!(fills(&c), [(1.0, 101.0, MINUTE)]);
}

/// Cap 0.5: a market buy of 1 on a bar that traded 0.5 fills 0.25 at its open, and the other 0.75 ends `OrderCanceled`
/// (`CancelCause::VolumeCap`); a bar that traded nothing fills none of the next one and ends it whole.
#[test]
fn a_capped_market_order_fills_its_share_of_the_bar_and_its_rest_ends_in_words() {
    let mut c = book(Some(0.5));
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    c.submit(&req("m", OrderType::Market, 1, 1.0), &table()).unwrap();
    c.on_bar(&bar(MINUTE, 101.0, 101.0, 101.0, 101.0, 0.5));
    assert_eq!(fills(&c), [(0.25, 101.0, MINUTE)]);
    assert_eq!(cancels(&drain(&mut c)), [("m".to_string(), VolumeCap)]);
    assert!(c.pending.is_empty(), "nothing rests");
    c.submit(&req("z", OrderType::Market, 1, 1.0), &table()).unwrap();
    c.on_bar(&bar(2 * MINUTE, 102.0, 102.0, 102.0, 102.0, 0.0));
    assert_eq!(fills(&c).len(), 1, "a bar that traded nothing fills nothing");
    assert_eq!(cancels(&drain(&mut c)), [("z".to_string(), VolumeCap)]);
}

/// **An inverse order on bars that count the settle coin is capped in the coin** (deribit's candles count it, the
/// impact charge's rule, `coin_counted`; the simulator's `coin_volume_of`): cap 0.5 on a bar that traded 2 coin, a
/// market buy of 1,000 dollars at 100 is compared in the coin it is worth there (`settle_coin_quantity`) and fills the
/// share of it the cap allows, more than the 1 a compare of the dollars with the coin would fill.
#[test]
fn an_inverse_order_on_coin_counted_bars_is_capped_in_the_coin() {
    let symbol = "BTCUSD.P";
    let unit = paper_contract_value(Venue::Deribit, Symbol::new(symbol)).expect("its face");
    let mut c =
        ExecutionClientPaper::new(Venue::Deribit, symbol, 0.0, 0.0, 0.0).with_volume_limit(0.5);
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    let buy = OrderRequest {
        venue: Venue::Deribit,
        symbol: symbol.into(),
        ..req("m", OrderType::Market, 1, 1_000.0)
    };
    c.submit(&buy, &table()).unwrap();
    c.on_bar(&bar(MINUTE, 100.0, 100.0, 100.0, 100.0, 2.0));
    let coin = vike_fills::market_impact::settle_coin_quantity(unit, 1_000.0, 100.0);
    let want = vike_fills::fill_resolution::volume_cap(1_000.0, 0.5, Some(2.0), Some(coin))
        .expect("the cap cuts it");
    assert_eq!(fills(&c), [(want, 100.0, MINUTE)]);
    assert!(want > 1.0, "{want}: more than the dollars compared with the coin fill");
}

/// An all-or-none limit the cap would cut fills nothing and rests whole; a bar that trades enough fills it whole.
#[test]
fn an_all_or_none_limit_the_cap_would_cut_rests_whole() {
    let mut c = book(Some(0.5));
    let aon = OrderAttributes { all_or_none: true, ..Default::default() };
    let limit = OrderRequest {
        price: Some(99.0),
        attributes: Some(aon),
        ..req("a", OrderType::Limit, 1, 1.0)
    };
    c.submit(&limit, &table()).unwrap();
    c.on_bar(&bar(MINUTE, 100.0, 100.0, 98.0, 99.0, 1.0));
    assert!(fills(&c).is_empty(), "held whole");
    assert_eq!(c.pending.len(), 1, "it rests");
    assert_eq!(c.pending[0].size, 1.0);
    c.on_bar(&bar(2 * MINUTE, 100.0, 100.0, 98.0, 99.0, 4.0));
    assert_eq!(fills(&c), [(1.0, 99.0, 2 * MINUTE)], "whole once the bar trades enough");
}

/// A market-to-limit the cap cut fills its share and rests the rest as the `Limit` at that fill's price.
#[test]
fn a_capped_market_to_limit_rests_its_rest_as_the_limit_at_its_fill() {
    let mut c = book(Some(0.5));
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    c.submit(&req("t", OrderType::MarketToLimit, 1, 1.0), &table()).unwrap();
    c.on_bar(&bar(MINUTE, 101.0, 102.0, 100.5, 101.5, 0.5));
    assert_eq!(fills(&c), [(0.25, 101.0, MINUTE)]);
    assert!(cancels(&drain(&mut c)).is_empty(), "nothing ends");
    assert_eq!(c.pending.len(), 1);
    let rest = &c.pending[0];
    assert_eq!((rest.kind, rest.size, rest.price), (OrderKind::Limit, 0.75, Some(101.0)));
}

/// A capped market-to-limit's rest keeps the order's deadline: a `Gtd` one cut by the cap rests its rest as the `Limit`
/// and that rest expires at the deadline, as the whole order would, and as it does after a restart (`rest_journaled`
/// keeps the deadline again). Before, the piece's fill dropped it and the rest outlived it.
#[test]
fn a_capped_market_to_limits_rest_keeps_its_deadline() {
    let mut c = book(Some(0.5));
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
    let gtd = vike_model::TimeInForce::Gtd;
    let order = req("t", OrderType::MarketToLimit, 1, 1.0);
    let order = OrderRequest { time_in_force: gtd, gtd_expiry: Some(3 * MINUTE), ..order };
    c.submit(&order, &table()).unwrap();
    c.on_bar(&bar(MINUTE, 101.0, 102.0, 100.5, 101.5, 0.5));
    assert_eq!(fills(&c), [(0.25, 101.0, MINUTE)]);
    assert_eq!(c.pending.len(), 1, "the rest rests as the Limit at 101");
    drain(&mut c);
    // the deadline's bar never trades down to 101: the rest expires on it
    c.on_bar(&bar(3 * MINUTE, 103.0, 104.0, 102.0, 103.0, 10.0));
    let events = drain(&mut c);
    let expired = |e: &Event| matches!(e, Event::OrderExpired(x) if x.order_client_id == key("t"));
    assert!(events.iter().any(expired), "the rest expires at its deadline: {events:?}");
    assert!(c.pending.is_empty() && c.expiry.is_empty(), "nothing is left");
}

/// A quote states no traded volume: a market order meeting the standing quote fills whole under the cap.
#[test]
fn a_quote_states_no_traded_volume_so_the_cap_never_cuts_on_one() {
    let mut c = book(Some(0.5));
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 0.5));
    c.on_tick_quote_key(Symbol::new(SYMBOL), 100.9, 101.0, MINUTE + 10);
    c.submit(
        &OrderRequest { timestamp: MINUTE + 20, ..req("q", OrderType::Market, 1, 1.0) },
        &table(),
    )
    .unwrap();
    assert_eq!(fills(&c), [(1.0, 101.0, MINUTE + 20)]);
    assert!(cancels(&drain(&mut c)).is_empty());
}

/// A `fill = "close"` strategy's bar order fills at that bar's close, capped by that bar's traded volume, as the
/// simulator's close point carries it.
#[test]
fn a_fill_at_a_close_is_capped_by_that_bars_volume() {
    let mut c = book(Some(0.5));
    c.on_bar(&bar(0, 100.0, 101.0, 99.0, 100.0, 0.5));
    c.hold_for_close(true);
    c.submit(&req("c", OrderType::Market, 1, 1.0), &table()).unwrap();
    c.hold_for_close(false);
    c.fill_at_close(&[key("c")], MINUTE);
    assert_eq!(fills(&c), [(0.25, 100.0, MINUTE)]);
    assert_eq!(cancels(&drain(&mut c)), [("c".to_string(), VolumeCap)]);
}

/// **A book that carries opt-in `terms` answers a PLAIN order by its plain door as WRITTEN here, and as its full
/// door answers it** (`ExecutionClient::submit_born_plain` against `submit_born`; the capped book's meet,
/// `submit_with_terms`, is behind the terms test both copies of the submit keep). Cap 0.5: a market buy of 1 on a bar
/// that traded 0.5 fills 0.25 at its open and its other 0.75 ends `CancelCause::VolumeCap`; the same order meeting a
/// standing quote fills whole at the ask, stamped as the order.
#[test]
fn the_plain_door_of_a_capped_book_answers_what_is_written_here() {
    let run = |quoted: bool, plain: bool| {
        let mut c = book(Some(0.5));
        c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0, 10.0));
        if quoted {
            c.on_tick_quote_key(Symbol::new(SYMBOL), 100.9, 101.0, MINUTE + 10);
        }
        let number = vike_execution::OrderSlab::default().insert(());
        let timestamp = if quoted { MINUTE + 20 } else { 0 };
        let mut written = OrderRequest { timestamp, ..req("m", OrderType::Market, 1, 1.0) };
        let held =
            vike_model::OrderRequestPlain::write(&mut written, None).expect("a plain market");
        let born = if plain {
            c.submit_born_plain(held.lent(), &table(), number, Symbol::new(SYMBOL))
        } else {
            c.submit_born(&held, &table(), number, Symbol::new(SYMBOL))
        };
        if !quoted {
            c.on_bar(&bar(MINUTE, 101.0, 101.0, 101.0, 101.0, 0.5));
        }
        let events = drain(&mut c);
        (fills(&c), cancels(&events), c.pending.is_empty(), format!("{born:?} {events:?}"))
    };
    let on_a_bar = run(false, true);
    assert_eq!(on_a_bar.0, [(0.25, 101.0, MINUTE)], "its share of the bar");
    assert_eq!(on_a_bar.1, [("m".to_string(), VolumeCap)], "the rest ends in words");
    assert!(on_a_bar.2, "nothing rests");
    assert_eq!(on_a_bar, run(false, false), "the full door: every answer");
    let at_a_quote = run(true, true);
    assert_eq!(at_a_quote.0, [(1.0, 101.0, MINUTE + 20)], "whole, at the ask");
    assert!(at_a_quote.1.is_empty() && at_a_quote.2, "nothing cut, nothing resting");
    assert_eq!(at_a_quote, run(true, false), "the full door: every answer");
}
