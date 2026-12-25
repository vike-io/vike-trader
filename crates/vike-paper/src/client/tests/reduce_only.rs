//! A reduce-only order never opens or flips this book's position (R33, decision 0237's amendment of 2026-12-09), by the
//! core's law: at its fill it fills at most the position it reduces, nothing when none faces it
//! (`crates/vike-core/src/runtime/strategy_drive/conditionals.rs`'s `core_held_fire_quantity`), and a resting one whose
//! position goes flat or to the other side ends then (`crates/vike-core/src/runtime/core_held.rs`'s
//! `clear_stale_core_held_stops`), as a venue cancels it. The book's position is its fills', and the engine's at a restore
//! (`ExecutionClient::on_position`).
use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_marketdata::Symbol;
use vike_model::Venue;
use vike_model::events::CancelCause;
use vike_model::test_support::{key, name, table};
use vike_model::{OrderList, OrderListLeg, OrderRequest, OrderType, build_order_list};

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0)
}

/// An order of `qty` on the book's symbol; `price` a limit's price, `trigger` a trigger kind's trigger.
fn order(
    id: &str,
    order_type: OrderType,
    side: i32,
    qty: f64,
    price: Option<f64>,
    trigger: Option<f64>,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty,
        order_type,
        price,
        trigger_price: trigger,
        ..Default::default()
    }
}

/// A reduce-only SELL of `qty`.
fn exit(
    id: &str,
    order_type: OrderType,
    qty: f64,
    price: Option<f64>,
    trigger: Option<f64>,
) -> OrderRequest {
    OrderRequest { reduce_only: true, ..order(id, order_type, -1, qty, price, trigger) }
}

/// A market order of `side · qty` filled at the open of a flat bar at `px`, stamped `ts`.
fn trade(c: &mut ExecutionClientPaper, id: &str, side: i32, qty: f64, ts: i64, px: f64) {
    c.submit(&order(id, OrderType::Market, side, qty, None, None), &table()).unwrap();
    c.on_bar(&bar(ts, px, px, px, px));
}

fn fills_of(events: &[Event], id: &str) -> Vec<f64> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) if f.order_client_id == key(id) => Some(f.last_qty),
            _ => None,
        })
        .collect()
}

fn cancels(events: &[Event]) -> Vec<(String, CancelCause)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(x) => Some((name(x.order_client_id).to_string(), x.cause)),
            _ => None,
        })
        .collect()
}

/// A reduce-only order's end: its cause says it (no position to reduce, the rest past the position, the position
/// gone alike).
fn reduce_only_end(id: &str) -> (String, CancelCause) {
    (id.to_string(), CancelCause::ReduceOnly)
}

/// Every kind: placed after its long was closed by a plain sell, a reduce-only sell that fires fills NOTHING and ends
/// (`CancelCause::ReduceOnly`); the book stays flat. Before R33 each one opened a short.
#[test]
fn a_reduce_only_exit_whose_position_is_gone_fills_nothing_and_ends_in_words() {
    use OrderType::{Limit, Market, Stop, StopLimit, TakeProfit, Trailing};
    #[rustfmt::skip]
    let rows = [
        ("market", Market, None, None, None),
        ("limit", Limit, Some(101.0), None, None),
        ("stop", Stop, None, Some(99.0), None),
        ("stop-limit", StopLimit, Some(98.5), Some(99.0), None),
        ("market-if-touched", TakeProfit, None, Some(101.0), None),
        ("limit-if-touched", TakeProfit, Some(100.5), Some(101.0), None),
        ("trailing", Trailing, None, None, Some(1.0)),
    ];
    for (case, order_type, price, trigger, trail) in rows {
        let mut c = book();
        trade(&mut c, "entry", 1, 1.0, 1_000, 100.0);
        trade(&mut c, "close", -1, 1.0, 2_000, 100.0);
        assert_eq!(c.position, 0.0, "{case}: flat before the exit");
        drain(&mut c);
        let r = OrderRequest { trail, ..exit("x", order_type, 1.0, price, trigger) };
        c.submit(&r, &table()).unwrap();
        drain(&mut c);
        c.on_bar(&bar(3_000, 100.0, 102.0, 98.0, 100.0));
        let events = drain(&mut c);
        assert!(fills_of(&events, "x").is_empty(), "{case}: nothing fills, got {events:?}");
        assert_eq!(cancels(&events), vec![reduce_only_end("x")], "{case}");
        assert_eq!(c.position, 0.0, "{case}: no short opened");
        assert!(c.pending.is_empty(), "{case}: nothing rests");
    }
}

/// Long 1, sold 0.4 by hand: a reduce-only stop of 1 fills the 0.6 the position holds and its rest ends
/// (`CancelCause::ReduceOnly`), never a short of 0.4.
#[test]
fn a_reduce_only_exit_larger_than_the_position_fills_the_position_and_ends_the_rest() {
    let mut c = book();
    trade(&mut c, "entry", 1, 1.0, 1_000, 100.0);
    c.submit(&exit("sl", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    trade(&mut c, "hand", -1, 0.4, 2_000, 100.0);
    drain(&mut c);
    c.on_bar(&bar(3_000, 96.0, 96.0, 94.0, 95.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "sl"), vec![0.6], "{events:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::OrderPartiallyFilled(p) if p.order_client_id == key("sl"))),
        "a partial fill: {events:?}"
    );
    assert_eq!(cancels(&events), vec![reduce_only_end("sl")]);
    assert!(c.position.abs() < 1e-12, "flat, not short: {}", c.position);
}

/// Long 1, two reduce-only stops of 1 hit in ONE bar (two stops and no limit, so the bracket cap does not cut): the
/// first closes the position and the second meets a flat book, never a short of 1.
#[test]
fn two_reduce_only_stops_hit_in_one_bar_close_the_position_once() {
    let mut c = book();
    trade(&mut c, "entry", 1, 1.0, 1_000, 100.0);
    c.submit(&exit("a", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    c.submit(&exit("b", OrderType::Stop, 1.0, None, Some(94.0)), &table()).unwrap();
    drain(&mut c);
    c.on_bar(&bar(2_000, 96.0, 96.0, 90.0, 91.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "a"), vec![1.0], "{events:?}");
    assert!(fills_of(&events, "b").is_empty(), "{events:?}");
    assert_eq!(cancels(&events), vec![reduce_only_end("b")]);
    assert_eq!(c.position, 0.0);
}

/// On the quote clock too: a resting reduce-only stop a quote fires on a flat book fills nothing, and a reduce-only
/// market sell submitted flat against the standing quote is accepted and ends at once, nothing filled.
#[test]
fn on_the_quote_clock_a_reduce_only_order_meets_the_position_too() {
    let mut c = book();
    c.on_bar(&bar(1_000, 100.0, 100.0, 100.0, 100.0));
    c.submit(&exit("sl", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    drain(&mut c);
    c.on_tick_quote_key(Symbol::new("BTCUSDT"), 94.0, 94.1, 2_000);
    let events = drain(&mut c);
    assert!(fills_of(&events, "sl").is_empty(), "{events:?}");
    assert_eq!(cancels(&events), vec![reduce_only_end("sl")]);

    c.submit(&exit("mkt", OrderType::Market, 1.0, None, None), &table()).unwrap();
    let events = drain(&mut c);
    assert!(
        matches!(
            events.as_slice(),
            [Event::OrderSubmitted(_), Event::OrderAccepted(_), Event::OrderCanceled(x)]
                if x.cause == CancelCause::ReduceOnly
        ),
        "{events:?}"
    );
    assert_eq!(c.position, 0.0);
}

/// A covered reduce-only exit fills exactly as the plain one does: the same fills, the same events.
#[test]
fn a_covered_reduce_only_exit_fills_as_the_plain_one() {
    let run = |reduce_only: bool| {
        let mut c = book();
        trade(&mut c, "entry", 1, 2.0, 1_000, 100.0);
        let sl =
            OrderRequest { reduce_only, ..order("sl", OrderType::Stop, -1, 1.0, None, Some(95.0)) };
        c.submit(&sl, &table()).unwrap();
        c.on_bar(&bar(2_000, 96.0, 96.0, 94.0, 95.0));
        (drain(&mut c), c.fills.lock().unwrap().clone())
    };
    assert_eq!(run(true), run(false));
}

/// R33b, the owner's example: long 1 at 100, a reduce-only take-profit sell 1 at 110 and a reduce-only stop sell 1 at
/// 95, not linked. The stop fills, so the position is flat, and the take-profit ends THEN, as the core clears a
/// core-held stop whose position went and a venue cancels a reduce-only order. A new long at 100 is then left alone
/// at 110: before, the stale take-profit closed it.
#[test]
fn a_resting_reduce_only_exit_ends_when_its_position_goes_and_never_closes_the_next_one() {
    let mut c = book();
    trade(&mut c, "entry", 1, 1.0, 1_000, 100.0);
    c.submit(&exit("tp", OrderType::TakeProfit, 1.0, None, Some(110.0)), &table()).unwrap();
    c.submit(&exit("sl", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    drain(&mut c);
    c.on_bar(&bar(2_000, 99.0, 99.5, 94.0, 96.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "sl"), vec![1.0], "{events:?}");
    assert_eq!(
        cancels(&events),
        vec![reduce_only_end("tp")],
        "the take-profit ends with its position"
    );
    assert!(c.pending.is_empty());

    trade(&mut c, "again", 1, 1.0, 3_000, 100.0);
    c.on_bar(&bar(4_000, 100.0, 111.0, 100.0, 110.0));
    drain(&mut c);
    assert_eq!(c.position, 1.0, "the new long stays open");
    assert_eq!(c.fills.lock().unwrap().len(), 3, "entry, stop, the new entry");
}

/// R33b leaves alone what no position of the book has met yet: a bracket's exits HELD for their unfilled entry rest
/// on when an older position on that side goes; they arm on their entry's fill.
#[test]
fn a_held_exit_waiting_for_its_entry_is_not_ended_when_another_position_goes() {
    let mut c = book();
    trade(&mut c, "old", 1, 1.0, 1_000, 100.0);
    c.submit(&exit("sl1", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    let leg =
        |side: i32, order_type: OrderType, price, trigger, parent, reduce_only| OrderListLeg {
            side,
            qty: 1.0,
            order_type,
            price,
            trigger_price: trigger,
            trail: None,
            reduce_only,
            time_in_force: Default::default(),
            parent,
            contingency: None,
            linked: Vec::new(),
            order_client_id: None,
        };
    let spec = OrderList {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        legs: vec![
            leg(1, OrderType::Limit, Some(90.0), None, None, false),
            leg(-1, OrderType::Limit, Some(120.0), None, Some(0), true),
            leg(-1, OrderType::Stop, None, Some(85.0), Some(0), true),
        ],
        account: None,
    };
    let reqs = build_order_list(&spec, &[key("e2"), key("tp2"), key("sl2")], &table()).unwrap();
    for r in &reqs {
        c.submit(r, &table()).unwrap();
    }
    drain(&mut c);
    c.on_bar(&bar(2_000, 96.0, 96.0, 94.0, 95.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "sl1"), vec![1.0], "{events:?}");
    assert!(cancels(&events).is_empty(), "the held exits rest on: {events:?}");
    for id in ["e2", "tp2", "sl2"] {
        assert!(c.resting(key(id)).is_some(), "{id} rests");
    }
}

/// R33b reads a book found at dust as flat, by the one law it reads the end of the pass with
/// (`vike_fills::fill_resolution::closed_or_turned`): a long of 1e-13 (a sum's residue, here stated), a reduce-only
/// take-profit resting beside it, and an unrelated plain sell that fires and fills: nothing ends, as on a book at
/// exactly 0 and as the core leaves a stop it never saw covered.
#[test]
fn a_book_found_at_dust_closes_nothing_when_an_unrelated_order_fills() {
    let mut c = book();
    c.on_position(Symbol::new("BTCUSDT"), 1e-13);
    c.on_bar(&bar(1_000, 100.0, 100.0, 100.0, 100.0));
    c.submit(&exit("tp", OrderType::TakeProfit, 1.0, None, Some(120.0)), &table()).unwrap();
    c.submit(&order("short", OrderType::Limit, -1, 1.0, Some(105.0), None), &table()).unwrap();
    drain(&mut c);
    c.on_bar(&bar(2_000, 100.0, 106.0, 99.0, 104.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "short"), vec![1.0], "{events:?}");
    assert!(cancels(&events).is_empty(), "nothing ends: {events:?}");
    assert!(c.resting(key("tp")).is_some(), "the take-profit rests on");
}

/// After a restart the engine states the position it restored (`ExecutionClient::on_position`): a fresh book takes it
/// as its own, so a reduce-only stop closes it instead of meeting a flat book; through the multi-symbol book too.
#[test]
fn a_position_the_engine_states_is_the_books_own() {
    let btc = Symbol::new("BTCUSDT");
    let mut c = book();
    c.on_position(btc, 1.0);
    c.submit(&exit("sl", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    drain(&mut c);
    c.on_bar(&bar(1_000, 96.0, 96.0, 94.0, 95.0));
    let events = drain(&mut c);
    assert_eq!(fills_of(&events, "sl"), vec![1.0], "the restored long is closed: {events:?}");
    assert_eq!(c.position, 0.0);

    let mut other = book();
    other.on_position(Symbol::new("ETHUSDT"), 1.0);
    assert_eq!(other.position, 0.0, "another symbol's position is not this book's");

    let mut multi = crate::ExecutionClientPaperMulti::new();
    multi.add_book(book());
    multi.on_position(btc, -2.0);
    assert_eq!(
        multi.book(Symbol::new("BTCUSDT")).map(|b| b.position),
        Some(-2.0),
        "routed to its book"
    );
}

/// The engine states its lot (`ExecutionClient::on_lot`, the owner's ruling of 2026-12-22): the book holds its
/// position on it as the engine's account does, at once and at every fill after, so long 0.3 sold 0.1 is exactly 0.2
/// and a reduce-only exit fills exactly that 0.2, flat. No lot stated, or another symbol's: the raw sum stays.
#[test]
fn a_book_holds_its_position_on_the_lot_the_engine_states() {
    let btc = Symbol::new("BTCUSDT");
    let raw_sum = (0.3f64 - 0.1).to_bits();
    let mut c = book();
    trade(&mut c, "in", 1, 0.3, 1_000, 100.0);
    trade(&mut c, "part", -1, 0.1, 2_000, 100.0);
    assert_eq!(c.position.to_bits(), raw_sum, "no lot: the raw sum");
    c.on_lot(Symbol::new("ETHUSDT"), 0.1);
    assert_eq!(c.position.to_bits(), raw_sum, "another symbol's lot is not this book's");
    c.on_lot(btc, 0.1);
    assert_eq!(c.position.to_bits(), 0.2f64.to_bits(), "on the lot stated, at once");

    let mut c = book();
    c.on_lot(btc, 0.1);
    trade(&mut c, "in", 1, 0.3, 1_000, 100.0);
    trade(&mut c, "part", -1, 0.1, 2_000, 100.0);
    assert_eq!(c.position.to_bits(), 0.2f64.to_bits(), "on the lot at its fill");
    c.submit(&exit("sl", OrderType::Stop, 1.0, None, Some(95.0)), &table()).unwrap();
    drain(&mut c);
    c.on_bar(&bar(3_000, 96.0, 96.0, 94.0, 95.0));
    let filled: Vec<u64> = fills_of(&drain(&mut c), "sl").iter().map(|q| q.to_bits()).collect();
    assert_eq!(filled, vec![0.2f64.to_bits()], "the exit fills the position, no dust short of it");
    assert_eq!(c.position.to_bits(), 0.0f64.to_bits(), "flat");

    c.on_position(btc, 0.3 - 0.1);
    assert_eq!(c.position.to_bits(), 0.2f64.to_bits(), "a restored position, on the lot held");
}

/// **The engine states its lot at its assembly** (`vike_execution::Engine`'s `state_lot`, never per send), so the book
/// holds its position on it from its FIRST fill on the symbol, before the engine has folded one: 0.3 bought and 0.1 sold
/// in one pass is exactly 0.2. The multi-symbol book keeps a lot stated before its symbol's book exists and gives it to
/// the book its maker opens later.
#[test]
fn the_engine_states_its_lot_before_the_books_first_fill() {
    let limits = vike_model::RiskLimits { lot_size: Some(0.1), ..vike_model::RiskLimits::new() };
    let account = vike_execution::Account::new(
        10_000.0,
        Venue::Sim,
        None,
        vike_execution::BalanceMode::Delta,
    );
    let mut e = vike_execution::Engine::new(
        account,
        vike_risk::RiskGate::new(limits),
        book(),
        Venue::Sim,
        "BTCUSDT",
    );
    e.share_sessions(table());
    let mut outbox = vike_execution::EventBusOutbox::default();
    e.submit_order(&order("in", OrderType::Limit, 1, 0.3, Some(100.0), None), 1, &mut outbox);
    e.submit_order(&order("part", OrderType::Limit, -1, 0.1, Some(100.0), None), 1, &mut outbox);
    e.client.on_bar(&bar(1_000, 100.0, 100.0, 100.0, 100.0));
    let events = drain(&mut e.client);
    assert_eq!(
        (fills_of(&events, "in").len(), fills_of(&events, "part").len()),
        (1, 1),
        "{events:?}"
    );
    assert_eq!(e.client.position.to_bits(), 0.2f64.to_bits(), "no fill folded yet, and on the lot");

    let btc = Symbol::new("BTCUSDT");
    let mut multi = crate::ExecutionClientPaperMulti::new().with_book_maker(|_| book());
    multi.on_lot(btc, 0.1);
    assert!(multi.book(btc).is_none(), "no book made to hold it");
    multi.on_position(btc, 0.0);
    assert_eq!(multi.book(btc).map(|b| b.lot), Some(0.1), "the book made later holds it");
}

/// **A book added after its lot was stated holds it** (`ExecutionClientPaperMulti::add_book`): the multi-symbol book
/// keeps each lot the engine stated and gives a book added later its own symbol's; a symbol stated none gets none.
#[test]
fn a_book_added_after_its_lot_was_stated_holds_it() {
    let (btc, eth) = (Symbol::new("BTCUSDT"), Symbol::new("ETHUSDT"));
    let mut multi = crate::ExecutionClientPaperMulti::new();
    multi.on_lot(btc, 0.1);
    multi.add_book(book());
    multi.add_book(ExecutionClientPaper::new(Venue::Sim, "ETHUSDT", 0.0, 0.0, 0.0));
    assert_eq!(multi.book(btc).map(|b| b.lot), Some(0.1), "stated, then added");
    assert_eq!(multi.book(eth).map(|b| b.lot), Some(0.0), "no lot stated for it");
}

/// **A restored book fills on the lot from its first bar** (the boot restore states the lot of every journaled order's
/// symbol, `vike_execution::Engine`'s `restore_runtime_state`, before `vike_core`'s `rest_restored_orders` rests them):
/// three restored 0.1 buys and a restored reduce-only 0.3 stop fill in one bar, and the stop leaves exactly 0, where
/// the raw sum (`0.30000000000000004`) would leave dust. The buys are stop entries: a bar fills its stops before its
/// limits (`vike_fills::fill_resolution::resolve_intrabar_fills`' adverse-first order) and its stops in the order they
/// rest, so the buys fill first.
#[test]
fn three_restored_buys_and_a_reduce_only_stop_in_one_bar_leave_exactly_flat() {
    let btc = Symbol::new("BTCUSDT");
    // (the stop's fills, the position the bar leaves), the lot stated before any book exists or none
    let restored_bar = |lot: Option<f64>| {
        let mut multi = crate::ExecutionClientPaperMulti::new().with_book_maker(|_| book());
        if let Some(lot) = lot {
            multi.on_lot(btc, lot);
        }
        for id in ["b1", "b2", "b3"] {
            let buy = order(id, OrderType::Stop, 1, 0.1, None, Some(100.5));
            let buy = vike_model::OrderRecord::new(buy);
            assert!(multi.rest_restored(&buy, Some(100.0), 0), "{id} rests again");
        }
        let stop = exit("sl", OrderType::Stop, 0.3, None, Some(95.0));
        let stop = vike_model::OrderRecord::new(stop);
        assert!(multi.rest_restored(&stop, Some(100.0), 0), "the stop rests again");
        multi.on_bar(&bar(1_000, 100.0, 101.0, 94.0, 95.0));
        let events: Vec<Event> = std::iter::from_fn(|| multi.poll_events()).collect();
        let filled: Vec<u64> = fills_of(&events, "sl").iter().map(|q| q.to_bits()).collect();
        (filled, multi.book(btc).map(|b| b.position.to_bits()))
    };
    let three = 0.3f64.to_bits();
    assert_eq!(restored_bar(Some(0.1)), (vec![three], Some(0.0f64.to_bits())), "exactly flat");
    let dust = (0.1f64 + 0.1 + 0.1 - 0.3).to_bits();
    assert_eq!(restored_bar(None), (vec![three], Some(dust)), "no lot: the raw sum's dust");
}
