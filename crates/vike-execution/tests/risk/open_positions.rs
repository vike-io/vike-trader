//! The three open-position limits (`RiskLimits::open_positions_max`, `open_long_max`, `open_short_max`, RISK-10), end
//! to end through `Engine::submit_order`, `Engine::submit_order_batch` and `Engine::modify_order`: what holds a slot
//! (a position row of this venue, a committed live order), what frees one (the order ending, the position going flat)
//! and what passes over a full limit (a covered reduce, an add to a symbol already open); and that a replay core files a
//! count verdict as decided on data the journal does not hold (§4.3).
//!
//! Every test drives the REAL engine, never `RiskGate::check` with a hand-built context: what can be wrong in
//! production is the PRODUCER (`Engine::open_positions_excluding`, folded into `Engine::risk_context`).

use super::risk_lane_common::*;
use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, EventBus, EventBusOutbox, PositionEntry};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::events::PositionSide;
use vike_model::events::{CancelCause, Event, OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskOpenPositions;

/// The engine this suite judges: mounted on `("sim", "BTCUSDT")`, also accepting `ETHUSDT` and `SOLUSDT`, with
/// `limits` and every other lane off.
fn slots(limits: RiskLimits) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_with(limits);
    e.set_extra_symbols(vec!["ETHUSDT".into(), "SOLUSDT".into()]);
    e
}

fn open_max(n: u16) -> RiskLimits {
    RiskLimits { open_positions_max: Some(n), ..RiskLimits::new() }
}

/// A position row the venue holds on `symbol` at `venue` (`side` names its row: `Both`, or a hedge-mode leg).
fn seed(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    venue: &str,
    symbol: &str,
    side: PositionSide,
    size: f64,
) {
    let key = vike_model::InstrumentKey::new(
        vike_model::Venue::from_word(venue).expect("a venue"),
        symbol,
    );
    e.account
        .positions
        .insert((key, side), PositionEntry { size, average_price: 100.0, ..Default::default() });
}

fn hold(e: &mut Engine<RecordingClient<OrderSessions>>, symbol: &str, size: f64) {
    seed(e, "sim", symbol, PositionSide::Both, size);
}

/// A limit order of `qty` on `side` in `symbol` at 100, under its own order-client-id.
fn order(order_client_id: &str, symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        symbol: symbol.into(),
        side,
        ..open_buy(qty, 100.0)
    }
}

fn buy(order_client_id: &str, symbol: &str) -> OrderRequest {
    order(order_client_id, symbol, 1, 1.0)
}

/// Submit `req` and drive it to ACCEPTED (the `risk_gate_on_modify.rs` idiom), so it rests and is modifiable.
fn rest(e: &mut Engine<RecordingClient<OrderSessions>>, req: &OrderRequest, now_ms: i64) {
    assert_eq!(verdict_at(e, req, now_ms), None, "precondition: the resting order is admitted");
    let mut bus = EventBus::new();
    bus.publish(
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: req.order_client_id,
            timestamp: now_ms,
        }),
        e,
    );
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: req.order_client_id,
            venue_order_id: Some("v".into()),
            timestamp: now_ms,
        }),
        e,
    );
}

fn refused(reason: Option<String>, word: &str) {
    let reason = reason.unwrap_or_else(|| panic!("refused by {word}, but admitted"));
    assert!(reason.starts_with(word), "refused by {word}: {reason}");
}

/// The words of a modify's refusal, `None` when nothing refused it.
fn modify(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    qty: f64,
) -> Option<String> {
    let mut outbox = EventBusOutbox::default();
    e.modify_order(key(order_client_id), Some(qty), None, 5, &mut outbox);
    outbox.0.iter().find_map(|event| match event {
        Event::OrderModifyRejected(r) => Some(vike_execution::testing::said(
            r.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    })
}

/// **Rows 2, 3 and 19**: a limit entry and a stop entry resting at the venue hold their slots the whole time they
/// rest, and a cancel gives the slot back the moment the order ends.
#[test]
fn a_resting_entry_holds_its_slot_until_it_ends() {
    let mut e = slots(open_max(2));
    rest(&mut e, &buy("btc-1", "BTCUSDT"), 1);
    let stop = OrderRequest {
        order_type: vike_model::OrderType::Stop,
        price: None,
        trigger_price: Some(110.0),
        ..buy("eth-1", "ETHUSDT")
    };
    rest(&mut e, &stop, 2);
    refused(verdict_at(&mut e, &buy("sol-1", "SOLUSDT"), 3), "over-open-positions");
    assert_eq!(e.client.submissions.len(), 2, "the third entry never reached the venue");

    EventBus::new().publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key("btc-1"),
            timestamp: 4,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
        &mut e,
    );
    assert_eq!(
        verdict_at(&mut e, &buy("sol-2", "SOLUSDT"), 5),
        None,
        "the canceled entry gave its slot back"
    );
}

/// **§3.2**: an admitted entry is registered before the next order is judged, so two entries sent in one step on
/// two new symbols cannot both take the last slot.
#[test]
fn two_entries_in_one_step_cannot_both_take_the_last_slot() {
    let mut e = slots(open_max(2));
    hold(&mut e, "BTCUSDT", 1.0);
    assert_eq!(verdict_at(&mut e, &buy("eth-1", "ETHUSDT"), 1), None, "the last slot is free");
    refused(verdict_at(&mut e, &buy("sol-1", "SOLUSDT"), 1), "over-open-positions");
}

/// **Row 7**: an order list is judged member by member in list order, each admitted member registered before the
/// next is judged: the first entries take the slots, the rest are refused, each under its own id.
#[test]
fn an_order_list_is_judged_one_by_one_against_the_limit() {
    let mut e = slots(open_max(2));
    let list = [buy("btc-1", "BTCUSDT"), buy("eth-1", "ETHUSDT"), buy("sol-1", "SOLUSDT")];
    let mut outbox = EventBusOutbox::default();
    e.submit_order_batch(&list, 1, &mut outbox);
    let denied: Vec<_> = outbox
        .0
        .iter()
        .filter_map(|event| match event {
            Event::OrderDenied(d) => Some((
                d.order_client_id,
                vike_execution::testing::said(
                    d.error.map(vike_errors::NestedError::written).as_ref(),
                    "",
                ),
            )),
            _ => None,
        })
        .collect();
    let [(id, reason)] = denied.as_slice() else { panic!("one member refused: {denied:?}") };
    assert_eq!(*id, key("sol-1"), "the last member is the one refused");
    assert!(reason.starts_with("over-open-positions"), "{reason}");
    assert_eq!(e.client.submissions.len(), 2, "the first two reached the venue");
}

/// **G2**: a pending exit frees nothing. The slot is free only once the position is flat and no committed order is
/// left on the symbol.
#[test]
fn a_pending_close_frees_no_slot() {
    let mut e = slots(open_max(1));
    hold(&mut e, "BTCUSDT", 5.0);
    assert_eq!(
        verdict_at(&mut e, &flatten_leg("exit-1", 5.0), 1),
        None,
        "the exit is a covered reduce"
    );
    refused(verdict_at(&mut e, &buy("eth-1", "ETHUSDT"), 2), "over-open-positions");

    // The exit fills: the order ends and the row is flat.
    let mo = e.registry.get_mut(&key("exit-1")).expect("the exit was registered");
    mo.status = vike_model::OrderStatus::Filled;
    mo.filled_qty = 5.0;
    hold(&mut e, "BTCUSDT", 0.0);
    assert_eq!(
        verdict_at(&mut e, &buy("eth-2", "ETHUSDT"), 3),
        None,
        "the flat symbol gave its slot back"
    );
}

/// **Row 8, at the limit**: a modify of a resting entry is judged with its own symbol outside the counts, so it
/// passes while the account is AT the limit.
#[test]
fn a_modify_of_a_resting_entry_at_the_limit_passes() {
    let mut e = slots(open_max(2));
    hold(&mut e, "ETHUSDT", 1.0);
    rest(&mut e, &buy("btc-1", "BTCUSDT"), 1);
    refused(verdict_at(&mut e, &buy("sol-1", "SOLUSDT"), 2), "over-open-positions");

    assert_eq!(modify(&mut e, "btc-1", 2.0), None, "the account is at the limit, not over it");
    assert_eq!(
        e.client.modifies.len(),
        1,
        "…and the modify reached the venue: {:?}",
        e.client.modifies
    );
}

/// **Row 8, over the limit**: positions found at the venue put the account over the limit; a modify of a resting
/// entry is then refused, and the order is unchanged and still rests.
#[test]
fn a_modify_over_the_limit_is_refused_and_the_order_still_rests() {
    let mut e = slots(open_max(2));
    rest(&mut e, &buy("btc-1", "BTCUSDT"), 1);
    hold(&mut e, "ETHUSDT", 1.0);
    hold(&mut e, "SOLUSDT", 1.0);

    let reason = modify(&mut e, "btc-1", 2.0).expect("two other symbols open and a limit of two");
    // `contains`: the modify path wraps the gate's verdict (`risk: {reason}`).
    assert!(reason.contains("over-open-positions"), "{reason}");
    assert!(e.client.modifies.is_empty(), "the refused modify never reached the venue");
    let mo = &e.registry[&key("btc-1")];
    assert!(mo.status.is_live(), "the order still rests: {:?}", mo.status);
    assert_eq!(mo.request.qty, 1.0, "…unchanged");
}

/// **Row 8, a reversal**: a resting sell the size of the long it meets is a covered reduce and passes a full short
/// limit; growing it past the long makes a reversal, judged as an entry on the short side.
#[test]
fn a_modify_into_a_reversal_is_judged_as_an_entry() {
    let exit_resting = |open_short_max: Option<u16>| {
        let mut e = slots(RiskLimits { open_short_max, ..RiskLimits::new() });
        hold(&mut e, "ETHUSDT", -5.0); // the one short slot
        hold(&mut e, "BTCUSDT", 5.0);
        rest(&mut e, &order("btc-exit", "BTCUSDT", -1, 5.0), 1);
        e
    };
    let mut e = exit_resting(Some(1));
    let reason =
        modify(&mut e, "btc-exit", 10.0).expect("a sell of 10 against a long of 5 opens short");
    assert!(reason.contains("over-open-short"), "{reason}");
    assert_eq!(modify(&mut exit_resting(None), "btc-exit", 10.0), None, "control: no short limit");
}

/// **Row 10, the gather**: a combo leg's counts hold the combo's OTHER counted legs (each on its own side) and never
/// the leg's own symbol, so one combo cannot take more slots than the limit leaves.
#[test]
fn a_combo_leg_counts_the_combos_other_legs() {
    let e = slots(open_max(2));
    let leg = |symbol: &str, ratio: i32| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit: None,
    };
    let combo = OrderRequest {
        order_client_id: key("combo-1"),
        symbol: vike_marketdata::Symbol::EMPTY,
        combo_legs: vec![leg("BTCUSDT", 1), leg("ETHUSDT", 1), leg("SOLUSDT", -1)],
        ..open_buy(1.0, 100.0)
    };
    assert_eq!(
        e.open_positions_excluding("BTCUSDT".into(), &key("combo-1"), Some(&combo)),
        RiskOpenPositions { all: 2, long: 1, short: 1 },
        "the BTC leg sees the ETH buy and the SOL sell"
    );
    assert_eq!(
        e.open_positions_excluding("BTCUSDT".into(), &key("combo-1"), None),
        RiskOpenPositions::default(),
        "…and nothing without the combo"
    );
}

/// **Row 11**: a venue-resting order brought back by a restart is live in the registry and holds its slot.
#[test]
fn a_restored_resting_order_holds_its_slot() {
    vike_order_sessions::test_support::in_table(|| {
        let mut e = slots(open_max(1));
        rest(&mut e, &buy("btc-1", "BTCUSDT"), 1);
        let mut back = Engine::from_snapshot(
            &e.snapshot_state(),
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(back.gate.limits.open_positions_max, Some(1), "the limit survives the restart");
        refused(verdict_at(&mut back, &buy("eth-1", "ETHUSDT"), 2), "over-open-positions");
    })
}

/// **Row 13**: positions adopted from the venue hold slots even when they put the account over the limit; then only
/// a covered reduce passes, an add to an open symbol included in the refusals.
#[test]
fn an_adopted_position_holds_a_slot_and_only_reductions_pass_over_the_limit() {
    let mut e = slots(open_max(1));
    hold(&mut e, "BTCUSDT", 5.0);
    hold(&mut e, "ETHUSDT", 5.0);
    refused(verdict_at(&mut e, &buy("sol-1", "SOLUSDT"), 1), "over-open-positions");
    refused(verdict_at(&mut e, &buy("btc-1", "BTCUSDT"), 2), "over-open-positions");
    assert_eq!(verdict_at(&mut e, &flatten_leg("exit-1", 5.0), 3), None, "a covered reduce passes");
}

/// **§2.2**: a position row of another venue is another account's and holds no slot here.
#[test]
fn a_foreign_venue_row_holds_no_slot() {
    let mut e = slots(open_max(1));
    seed(&mut e, "binance", "ETHUSDT", PositionSide::Both, 5.0);
    assert_eq!(
        verdict_at(&mut e, &buy("btc-1", "BTCUSDT"), 1),
        None,
        "a binance row is not this account's"
    );

    let mut control = slots(open_max(1));
    hold(&mut control, "ETHUSDT", 5.0);
    refused(verdict_at(&mut control, &buy("btc-1", "BTCUSDT"), 1), "over-open-positions");
}

/// **§2.2**: a symbol held both ways (a hedge-mode account) is ONE slot, one long slot and one short slot: with two
/// slots and one long slot, a buy elsewhere is refused by the long limit, not the account's.
#[test]
fn a_symbol_held_both_ways_is_one_slot() {
    let limits =
        RiskLimits { open_positions_max: Some(2), open_long_max: Some(1), ..RiskLimits::new() };
    let mut e = slots(limits);
    seed(&mut e, "sim", "ETHUSDT", PositionSide::Long, 5.0);
    seed(&mut e, "sim", "ETHUSDT", PositionSide::Short, -5.0);
    assert_eq!(
        e.open_positions_excluding("BTCUSDT".into(), &key("x"), None),
        RiskOpenPositions { all: 1, long: 1, short: 1 }
    );
    refused(verdict_at(&mut e, &buy("btc-1", "BTCUSDT"), 1), "over-open-long");
    assert_eq!(
        verdict_at(&mut e, &order("btc-2", "BTCUSDT", -1, 1.0), 2),
        None,
        "a sell needs the second slot and no long one"
    );
}

/// **§4.3**: a verdict of the open-position lane read data the journal does not hold (a lane twin's partner counts
/// are never journaled), so a REPLAY core's engine (`Engine::record_market_dependent`) files the order it judged as
/// decided on market data, refused or admitted, and the replay takes the recorded outcome instead of regenerating it.
/// With no limit stated the lane never runs and the same order is not filed.
#[test]
fn a_count_verdict_is_filed_as_decided_on_data_the_journal_does_not_hold() {
    for (limits, refusal, filed) in [
        (open_max(1), Some("over-open-positions"), true),
        (open_max(5), None, true),
        (RiskLimits::new(), None, false),
    ] {
        let mut e = slots(limits.clone());
        e.record_market_dependent = true;
        hold(&mut e, "BTCUSDT", 1.0);
        let said = verdict_at(&mut e, &buy("eth-1", "ETHUSDT"), 1);
        match refusal {
            Some(word) => refused(said, word),
            None => assert_eq!(said, None, "{limits:?}"),
        }
        assert_eq!(e.market_dependent.contains(&key("eth-1")), filed, "{limits:?}");
    }
}
