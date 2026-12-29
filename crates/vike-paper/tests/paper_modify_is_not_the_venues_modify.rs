//! **A PAPER MOUNT CARRIES THE REAL VENUE STRING**, so the pre-trade gate's per-venue modify netting
//! must not be keyed on that string alone.
//!
//! `vike_tradehub_core::make_engine` builds `Engine::new(Account::new(1.0, venue, …), …, venue,
//! symbol)` with the REAL venue id even when the absent-credentials gate fell back to
//! [`vike_paper::ExecutionClientPaper`], and `vike_tradehub_core::build_paper_strategy_core_with` does the same with
//! its profile's `venue`. A paper mount on binance/okx/bybit therefore resolves
//! `vike_venues::ModifySemantics::InPlaceTotal` from the venue table — a value that tells the gate the
//! modify's quantity is the order's new TOTAL and that `filled_qty` of it has already executed.
//!
//! That is FALSE for this book. `ExecutionClientPaper::modify` assigns `resting.size = q`: the
//! modify's quantity becomes the order's REMAINING size, and `OrderResting` carries no execution
//! history to subtract, so the whole `q` is what the next `on_bar` will fill. Netting there would
//! let the gate assume `q − filled_qty` while the book executes `q` — an under-statement of
//! projected exposure and an under-charge of margin, in the crate whose entire purpose is that
//! "backtest == paper == live" is a checkable law.
//!
//! The correction is `ExecutionClient::modify_semantics`, which this client overrides with
//! [`vike_venues::ModifySemantics::InPlaceRemaining`]; `Engine::modify_order` asks the CLIENT
//! first and the venue table only when it declines. These tests drive that whole path with the REAL
//! paper client and the REAL engine, because the finding was precisely that reading the two halves
//! separately (an engine that nets, a client that does not) looks correct on both sides.

use vike_execution::{Account, BalanceMode, Engine, EventBus, EventBusOutbox};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, OrderAccepted, OrderPartiallyFilled, OrderSubmitted};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;
use vike_venues::ModifySemantics;

/// A venue whose declared row is `InPlaceTotal` — i.e. the one class of venue whose modify netting is
/// non-zero, and therefore the only class where a paper mount could be mis-judged.
const VENUE: Venue = Venue::Binance;
const SYMBOL: &str = "BTCUSDT";
const PX: f64 = 100.0;
const RESTING_QUANTITY: f64 = 10.0;
const EXECUTED: f64 = 4.0;
/// Chosen so the two readings land on OPPOSITE sides: netting projects `|4 + (10 − 4)| × 100 = 1000`
/// and admits, while the honest paper reading projects `|4 + 10| × 100 = 1400` and refuses.
const EXPOSURE_CAP: f64 = 1_200.0;

fn limit(order_client_id: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(PX),
        timestamp: 1,
        ..Default::default()
    }
}

fn fill(order_client_id: &str, qty: f64) -> FillEvent {
    FillEvent {
        trade_id: "t1".into(),
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: qty,
        last_price: PX,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(PX),
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// The mount `make_engine` builds when binance credentials are absent: the paper book behind the
/// `ExecutionClient` seam, and the REAL venue string on the engine and the account.
fn paper_mount_on_a_real_venue() -> Engine<ExecutionClientPaper> {
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits { max_total_exposure: Some(EXPOSURE_CAP), ..RiskLimits::new() }),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

/// Rest the order through the real submit path, then deliver one partial execution exactly as a
/// venue lane does — the bare `Event::Fill` the account folds into the position plus the
/// `OrderPartiallyFilled` wrap the FSM folds into `filled_qty`.
fn rest_and_partly_fill(e: &mut Engine<ExecutionClientPaper>) {
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&limit("c1", RESTING_QUANTITY), 0, &mut outbox);
    let mut bus = EventBus::new();
    bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        e,
    );
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        }),
        e,
    );
    bus.publish(Event::Fill(fill("c1", EXECUTED)), e);
    bus.publish(
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key("c1"),
            fill: fill("c1", EXECUTED),
            timestamp: 2,
        }),
        e,
    );
    assert_eq!(
        e.position_size(vike_model::events::PositionSide::Both),
        EXECUTED,
        "precondition: the executed part is position"
    );
    assert_eq!(
        e.registry.get(&key("c1")).expect("resting").filled_qty,
        EXECUTED,
        "precondition: and the same quantity is the order's filled_qty"
    );
}

/// THE FINDING, end to end. Same engine, same venue string, same partially filled order: the modify
/// must be judged on its WHOLE quantity, because that is what this book will execute.
///
/// Without the client's declaration the engine reads `modify_semantics("binance") == InPlaceTotal`,
/// nets the 4 executed lots out of the 10, projects 1000 against a 1200 cap and ADMITS — while the
/// paper book would happily rest all 10 on top of a position of 4.
#[test]
fn a_paper_mount_on_an_in_place_venue_is_still_judged_on_the_whole_modify_quantity() {
    let mut e = paper_mount_on_a_real_venue();
    rest_and_partly_fill(&mut e);

    let mut outbox = EventBusOutbox::default();
    e.modify_order(key("c1"), Some(RESTING_QUANTITY), None, 5, &mut outbox);

    let reason = outbox.0.iter().find_map(|event| match event {
        // the gate's refusal is its `error`; its words are the table's rendering of it
        Event::OrderModifyRejected(r) => Some(vike_execution::testing::said(
            r.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    });
    assert!(
        reason.as_deref().is_some_and(|r| r.contains("over-max-exposure")),
        "a paper book executes the whole modify qty, so the exposure lane must judge the whole qty \
         — got {reason:?}"
    );
}

/// The complement, and the reason the assertion above is not vacuous: the SAME engine admits the
/// modify once it is genuinely small enough under the honest reading. Without this a broken gate
/// that refuses everything would pass the test above.
#[test]
fn the_same_paper_mount_admits_a_modify_that_fits_under_the_whole_quantity_reading() {
    let mut e = paper_mount_on_a_real_venue();
    rest_and_partly_fill(&mut e);

    // |4 + 8| × 100 = 1200, exactly at the cap.
    let mut outbox = EventBusOutbox::default();
    e.modify_order(key("c1"), Some(8.0), None, 5, &mut outbox);
    assert!(
        !outbox.0.iter().any(|event| matches!(event, Event::OrderModifyRejected(_))),
        "a modify whose WHOLE qty fits under the cap is admitted"
    );
}

/// The declaration itself, and the behaviour it describes, asserted together — so the two cannot
/// drift. `modify` puts the modify's quantity back on the book as the size that will fill; that is
/// [`ModifySemantics::InPlaceRemaining`] and not either venue convention.
#[test]
fn the_paper_book_declares_the_convention_its_modify_implements() {
    use vike_execution::ExecutionClient;

    let mut c = ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0);
    assert_eq!(
        c.modify_semantics(),
        Some(ModifySemantics::InPlaceRemaining),
        "the paper book is not the venue it is mounted under"
    );
    assert_eq!(
        ModifySemantics::InPlaceRemaining.already_in_position(EXECUTED),
        0.0,
        "…and that convention nets nothing"
    );

    // …which is exactly what `modify` does: a BUY limit resting at 10 becomes an order for 2 — the
    // whole 2 still to execute, with nothing deducted.
    c.submit(&limit("c1", RESTING_QUANTITY), &table()).unwrap();
    c.modify(&limit("c1", RESTING_QUANTITY), &table(), Some(2.0), None).unwrap();
    let bar = vike_marketdata::Bar {
        timestamp: 10,
        open: PX - 5.0,
        high: PX,
        low: PX - 5.0,
        close: PX - 5.0,
        volume: 0.0,
        symbol: None,
    };
    c.on_bar(&bar);
    let filled: f64 = std::iter::from_fn(|| c.poll_events())
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.last_qty),
            _ => None,
        })
        .sum();
    assert_eq!(filled, 2.0, "the whole modify qty executes — nothing was treated as already done");
}

/// The multi-symbol book is N of the same books, so it declares the same thing. Spelled as its own
/// assertion because `ExecutionClientPaperMulti` implements the trait separately and a trait DEFAULT
/// would silently shadow the per-book override (the same trap the boxed `ExecutionClient` impl
/// documents).
#[test]
fn the_multi_symbol_paper_book_declares_the_same_convention() {
    use vike_execution::ExecutionClient;

    let mut multi = ExecutionClientPaperMulti::new();
    multi.add_book(ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0));
    assert_eq!(multi.modify_semantics(), Some(ModifySemantics::InPlaceRemaining));

    // …and through the boxed seam the cross-venue runtime actually mounts it behind.
    let boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> =
        Box::new(ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0));
    assert_eq!(
        boxed.modify_semantics(),
        Some(ModifySemantics::InPlaceRemaining),
        "the boxed impl must delegate, not fall back to the trait default"
    );
}
