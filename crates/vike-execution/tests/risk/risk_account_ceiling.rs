//! The ACCOUNT-aggregate exposure ceiling (`RiskLimits::max_account_exposure`), end to end through
//! `Engine::submit_order`: what `max_total_exposure`'s NAME promises and its SCOPE does
//! not deliver. The per-symbol lane stays per-symbol (`risk_lane_pricing.rs`'s
//! `max_total_exposure_is_scoped_to_one_venue_and_one_symbol`); this is a second, independent axis.
//!
//! Every test drives the REAL `submit_order`, never `RiskGate::check` with a hand-built context:
//! what can be wrong in production is the PRODUCER
//! (`Engine::resolved_account_exposure_excluding`, folded into `risk_context`), and a
//! hand-supplied `account_exposure_excl_order` would pass against an engine that never folds it.

use super::risk_lane_common::*;
use vike_execution::MarkSource;
use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, EventBusOutbox, PositionEntry};
use vike_model::OrderRequest;
use vike_model::OrderType;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::Event;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

/// The engine this suite judges: mounted on `("sim", "BTCUSDT")`, also accepting `ETHUSDT`, with
/// BOTH exposure ceilings armed and every other lane off (`RiskLimits::new()` leaves
/// `initial_margin_requirement`/`min_*`/`max_notional_per_order`/the throttle disarmed). `symbol_cap` is
/// deliberately LOOSER per symbol than `account_cap` in aggregate: the only configuration in which
/// the two lanes are distinguishable.
fn account_engine(
    symbol_cap: Option<f64>,
    account_cap: Option<f64>,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_with(RiskLimits {
        max_total_exposure: symbol_cap,
        max_account_exposure: account_cap,
        ..RiskLimits::new()
    });
    e.set_extra_symbols(vec!["ETHUSDT".into()]);
    e
}

/// Price ONE symbol on BOTH stores, so no resolver arm can move the number under test
/// (`risk_lane_coverage.rs`'s `price_at` idiom, per symbol).
fn price_symbol(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    venue: &str,
    symbol: &str,
    px: f64,
) {
    let key = vike_model::InstrumentKey::new(
        vike_model::Venue::from_word(venue).expect("a venue"),
        symbol,
    );
    e.account.set_mark_from_key(key, px, MarkSource::VenueMark, 0);
    e.price_board.set_mark(key, px, 1);
}

/// Book a position the venue would have opened. `RecordingClient` records a submit and never fills,
/// so a test that wants "the first order is now a position" has to say so.
fn seed_pos(e: &mut Engine<RecordingClient<OrderSessions>>, venue: &str, symbol: &str, size: f64) {
    e.account.positions.insert(
        (
            vike_model::InstrumentKey::new(
                vike_model::Venue::from_word(venue).expect("a venue"),
                symbol,
            ),
            vike_model::events::PositionSide::Both,
        ),
        PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
}

/// **A submitted order COMPLETING**: the registry entry goes terminal AND the position appears. The
/// account fold counts LIVE orders as well as positions
/// (`Engine::resolved_account_exposure_excluding`), so seeding the position alone would
/// count the notional TWICE (as a position and as a still-working order), a state no venue
/// produces.
fn book_fill(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    venue: &str,
    symbol: &str,
    size: f64,
) {
    let mo =
        e.registry.get_mut(&key(order_client_id)).expect("the order under test was registered");
    mo.status = vike_model::OrderStatus::Filled;
    mo.filled_qty = size.abs();
    seed_pos(e, venue, symbol, size);
}

/// An opening BUY of `qty` in `symbol` at 100, under its own order-client-id.
fn open_in(order_client_id: &str, symbol: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        symbol: symbol.into(),
        ..open_buy(qty, 100.0)
    }
}

/// **THE HOLE THIS AXIS CLOSES**: two symbols, each order inside the per-symbol ceiling (60 000
/// against 50 000 projected, so `over-max-exposure` can never trip), together over the account's.
/// Without it an operator trading N symbols is protected by that number N times over and never
/// once in aggregate.
///
/// ⚠ The first order's ACCEPTANCE is asserted, not assumed: otherwise this passes against an engine
/// that refuses everything (an account lane armed at zero, a producer folding the order's OWN
/// symbol twice).
#[test]
fn two_symbols_inside_their_own_cap_are_refused_at_the_account_ceiling() {
    let mut e = account_engine(Some(60_000.0), Some(90_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);

    // (1) THE FIRST ORDER IS ADMITTED. 500 @ 100 = 50 000 projected: inside the per-symbol 60 000,
    // and the account holds nothing else, so the aggregate is 50 000 against 90 000.
    assert_eq!(
        verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 500.0), 1),
        None,
        "the account ceiling must admit the first order — a lane that refuses everything proves \
         nothing about the second"
    );
    assert_eq!(
        e.client.submissions.len(),
        1,
        "…and it reached the venue: {:?}",
        e.client.submissions
    );

    // …and it FILLS (`RecordingClient` never does, so `book_fill` books both halves).
    book_fill(&mut e, "btc-1", "sim", "BTCUSDT", 500.0);

    // (2) THE SECOND ORDER, IN ANOTHER SYMBOL, IS REFUSED BY THE ACCOUNT: its own 50 000 is inside
    // the per-symbol ceiling, while the account projects 50 000 + 50 000 = 100 000 against 90 000.
    let reason = verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 500.0), 2)
        .expect("the account ceiling must refuse the pair");
    assert!(
        reason.starts_with("over-account-exposure"),
        "the ACCOUNT ceiling must refuse under its OWN reason — `over-max-exposure` here would send \
         the operator to re-size the per-symbol number that was not stopping them: {reason}"
    );
    assert_eq!(
        e.client.submissions.len(),
        1,
        "…and nothing new reached the venue: {:?}",
        e.client.submissions
    );

    // (3) THE REFUSAL NAMES THE CEILING AND THE NUMBERS: the order that trips it is ordinary and
    // the exposure is in symbols the operator is not looking at.
    assert!(
        reason.contains("max_account_exposure"),
        "the refusal must name the KEY the operator has to edit: {reason}"
    );
    assert!(
        reason.contains("90000.00") && reason.contains("100000.00"),
        "the refusal must carry the ceiling AND what the account would have projected: {reason}"
    );
}

/// **THE OFF PATH**: the SAME engine, book and order that arm (2) above refuses, with
/// `max_account_exposure` `None`: admitted. So that denial is this ceiling's alone, and a
/// deployment writing no `policy.account_positions_value_max` row keeps exactly the gate it had.
#[test]
fn an_absent_account_ceiling_admits_what_an_armed_one_refuses() {
    let mut e = account_engine(Some(60_000.0), None);
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    seed_pos(&mut e, "sim", "BTCUSDT", 500.0);

    assert_eq!(
        verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 500.0), 2),
        None,
        "with the axis absent the account book is not consulted at all"
    );
    assert_eq!(e.client.submissions.len(), 1, "…and the order went to the venue");
}

/// **A LABELLED SECOND ACCOUNT OF THE SAME VENUE IS SUMMED SEPARATELY**: the aggregate keys on the
/// ACCOUNT, not the venue STRING. `vike_tradehub_core::make_engine_for_account` builds one engine (one
/// `RiskGate`, one cap, one position book) per `(venue, account)`, addressed by
/// `Engine::route_key` (`venue#LABEL` for a labelled account); two accounts are two
/// wallets and neither backs the other.
///
/// ⚠ **What this proves, exactly:** the fold keys on the venue string *within one engine's own
/// map*, so this pair proves that two engines carry two budgets and that the ALT engine's `Some`
/// ceiling is armed while it admits. It cannot see the ACCOUNT-to-engine routing above it (a fill
/// routed to the wrong engine would leave every assertion here green):
/// `crates/vike-core/src/runtime/tests/mount_account/core_minted_orders.rs`'s
/// `each_account_spends_its_own_share_of_the_account_exposure_ceiling` drives that, on one
/// `CoreThread` with both accounts mounted.
///
/// The LOADED default account must refuse the order (or the axis might simply never fire); the
/// empty ALT account must admit it.
#[test]
fn a_labelled_second_account_of_one_venue_has_its_own_budget() {
    let mut default_account = account_engine(None, Some(90_000.0));
    price_symbol(&mut default_account, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut default_account, "sim", "ETHUSDT", 100.0);
    seed_pos(&mut default_account, "sim", "BTCUSDT", 500.0); // 50 000 of the 90 000 spent

    let mut alt = account_engine(None, Some(90_000.0));
    alt.route_key = vike_execution::testing::account_key("sim#ALT"); // what `vike_model::accounts::account_keys::route_key_of` renders
    price_symbol(&mut alt, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut alt, "sim", "ETHUSDT", 100.0);

    let order = open_in("eth-1", "ETHUSDT", 500.0); // 50 000 projected, in both engines

    // The LOADED account refuses it — 50 000 already held plus 50 000 projected is 100 000.
    let reason = verdict_at(&mut default_account, &order, 1)
        .expect("the default account is over its ceiling");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // …and the LABELLED one, armed at the same number, admits it: a different book.
    assert_eq!(
        verdict_at(&mut alt, &order, 1),
        None,
        "a second account of one venue must carry its OWN budget: one engine's position may never \
         spend another engine's ceiling"
    );
    assert_eq!(alt.client.submissions.len(), 1);
}

/// **A FOREIGN-VENUE ROW IN THIS ACCOUNT'S MAP CONTRIBUTES NOTHING**: it reached the map through a
/// reconcile fold (the shape `max_total_exposure_is_scoped_to_one_venue_and_one_symbol`'s third arm
/// describes), not this account's fills, and summing it would refuse orders against collateral
/// that venue never sees. A million units at another venue; the order is admitted as on a clean
/// book.
#[test]
fn the_account_sum_excludes_a_foreign_venue_row() {
    let mut e = account_engine(None, Some(90_000.0));
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    // another roster venue (its rows are not what this exercises): the word a foreign row names
    price_symbol(&mut e, "binance", "BTCUSDT", 100.0);
    seed_pos(&mut e, "binance", "BTCUSDT", 1_000_000.0);

    assert_eq!(
        verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 500.0), 1),
        None,
        "SCOPE: the account is one venue's one wallet. If this now denies, the fold stopped \
         filtering on the engine's own venue and is aggregating a book this account cannot draw on"
    );
    assert_eq!(e.client.submissions.len(), 1);
}

/// **A COVERED REDUCE BYPASSES THE ACCOUNT CEILING**, the whole difference from the per-symbol lane
/// (which has no such bypass and CAN refuse a partial reduce). An account ABOVE its ceiling is
/// ordinary after an operator LOWERS the number or a mark moves, and is dominated by symbols the
/// exiting order does not touch, so without this bypass a panic exit's first flatten leg would be
/// refused by the ceiling it obeys (`docs/ops/kill-switches.md`: a ceiling must never trap you in a
/// position).
#[test]
fn the_account_ceiling_never_refuses_a_covered_reduce() {
    let mut e = account_engine(None, Some(10_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    // 100 000 of ETH held elsewhere in the account, against a 10 000 ceiling — massively over.
    seed_pos(&mut e, "sim", "ETHUSDT", 1_000.0);
    seed_pos(&mut e, "sim", "BTCUSDT", 5.0);

    // An OPENING order is refused, which is what makes the next arm mean something.
    let reason = verdict_at(&mut e, &open_in("btc-open", "BTCUSDT", 1.0), 1)
        .expect("an account this far over its ceiling must refuse an opening order");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // …and the BTC flatten (the leg `vike_core`'s panic button mints) is admitted, though the
    // account stays far over the ceiling.
    assert_eq!(
        verdict_at(&mut e, &flatten_leg("exit-1", 5.0), 2),
        None,
        "an account over its ceiling must still be closable — a ceiling that refuses the orders \
         which bring it back under is a trap, not a ceiling"
    );
    assert_eq!(
        e.client.submissions.len(),
        1,
        "the exit reached the venue: {:?}",
        e.client.submissions
    );
}

/// **THE SUM IS GROSS, NEVER NET**: a hedge-mode LONG/SHORT pair sums to its two legs' notionals,
/// not zero, or the ceiling would never fire on the position shape carrying the most notional. Net
/// 0, gross 100 000, ceiling 60 000: netting admits, gross refuses.
#[test]
fn the_account_sum_is_gross_and_does_not_net_a_hedged_pair() {
    let mut e = account_engine(None, Some(60_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    e.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
            vike_model::events::PositionSide::Long,
        ),
        PositionEntry { size: 500.0, average_price: 100.0, ..Default::default() },
    );
    e.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
            vike_model::events::PositionSide::Short,
        ),
        PositionEntry { size: -500.0, average_price: 100.0, ..Default::default() },
    );

    let reason = verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 1.0), 1)
        .expect("100 000 of gross hedged exposure is over a 60 000 ceiling");
    assert!(
        reason.starts_with("over-account-exposure"),
        "a netting fold would read this book as flat and admit: {reason}"
    );
}

/// **RESTING ORDERS COUNT**, or the ceiling is bypassable by an arbitrary multiple: under a
/// positions-only fold each order sees the same empty account, so quotes resting across symbols
/// blow through the ceiling until they fill (the exposure twin of
/// `Engine::live_order_margin` on the buying-power lane). 40 000 + 40 000 fit under
/// 90 000, the third 40 000 does not; both admits are asserted.
#[test]
fn live_un_filled_orders_count_against_the_account_ceiling() {
    let mut e = account_engine(None, Some(90_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);

    assert_eq!(verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 400.0), 1), None, "first admits");
    assert_eq!(verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 400.0), 2), None, "second admits");
    assert_eq!(e.client.submissions.len(), 2, "both are working at the venue");

    let reason = verdict_at(&mut e, &open_in("eth-2", "ETHUSDT", 400.0), 3)
        .expect("80 000 of resting orders plus 40 000 more is over a 90 000 ceiling");
    assert!(
        reason.starts_with("over-account-exposure"),
        "orders in flight must be spoken for — a positions-only fold admits this one and every \
         order after it: {reason}"
    );
    assert_eq!(e.client.submissions.len(), 2, "…and the third never reached the venue");
}

/// **A RESTING COVERED REDUCE COMMITS NOTHING** (the margin twin's skip, same
/// `vike_model::is_covered_reduce` predicate): charging a working exit would refuse the next order
/// because the account is getting SMALLER. 500 BTC (50 000) held with a resting flatten of all of
/// it, ceiling 90 000: counting the exit makes 100 000 and refuses; skipping it admits 30 000 more.
#[test]
fn a_resting_covered_reduce_adds_no_account_exposure() {
    let mut e = account_engine(None, Some(90_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    seed_pos(&mut e, "sim", "BTCUSDT", 500.0);

    assert_eq!(
        verdict_at(&mut e, &flatten_leg("exit-1", 500.0), 1),
        None,
        "the exit itself is a covered reduce and bypasses the lane"
    );
    assert_eq!(
        verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 300.0), 2),
        None,
        "a WORKING exit must not be charged as exposure: 50 000 held + 30 000 new is inside \
         90 000, and only a fold that counted the flatten would refuse this"
    );
    assert_eq!(e.client.submissions.len(), 2);
}

/// **A working exit a fill's float dust past the position still commits nothing** (decision 0346, site #47): long
/// 1.0 BTC at 100 000 with an exit of all of it working, 0.7 of it filled, holds 0.3 while the exit's remainder is
/// `1.0 - 0.7`, `0.30000000000000004`. On the 0.1 lot the gate holds BTC to, the remainder is read as the gate reads a
/// reduce (`vike_model::reduce_on_lot`): covered, so 30 000 held and 40 000 new fit a 90 000 ceiling. With no lot the
/// raw reading stands, and the remainder's 30 000 is charged as well.
#[test]
fn a_working_exit_a_float_dust_past_the_position_adds_no_account_exposure() {
    let verdict = |lot: Option<f64>| {
        let mut e = engine_with(RiskLimits {
            max_account_exposure: Some(90_000.0),
            lot_size: lot,
            ..RiskLimits::new()
        });
        e.set_extra_symbols(vec!["ETHUSDT".into()]);
        price_symbol(&mut e, "sim", "BTCUSDT", 100_000.0);
        price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
        seed_pos(&mut e, "sim", "BTCUSDT", 1.0);
        let exit = flatten_leg("exit-1", 1.0);
        assert_eq!(verdict_at(&mut e, &exit, 1), None, "the exit is a covered reduce");
        let mo = e.registry.get_mut(&key("exit-1")).expect("the exit was registered");
        mo.status = vike_model::OrderStatus::PartiallyFilled;
        mo.filled_qty = 0.7;
        seed_pos(&mut e, "sim", "BTCUSDT", 0.3);
        verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 400.0), 2)
    };
    assert_eq!(verdict(Some(0.1)), None, "the dust remainder of a covering exit is no exposure");
    let raw = verdict(None).expect("with no lot the remainder is charged: 100 000 over 90 000");
    assert!(raw.starts_with("over-account-exposure"), "{raw}");
}

/// **A MODIFY IS NOT CHARGED TWICE**: the order being judged is excluded from the resting-order
/// half by order-client-id (the `judging` skip), so a re-price is judged on the account its submit
/// was, not with the order both in the sum AND projected. 500 @ 100 rests (50 000) against 80 000;
/// the modify to 550 projects 55 000, inside, and would be 105 000 if the original were counted too.
#[test]
fn modifying_a_resting_order_is_judged_without_counting_that_order_twice() {
    let mut e = account_engine(None, Some(80_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    let req = open_in("btc-1", "BTCUSDT", 500.0);
    // Drive it to ACCEPTED (the `risk_gate_on_modify.rs` idiom): a SUBMITTED order is not
    // `is_modifiable()`, so the modify below would be a no-op green against anything.
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&req, 1, &mut outbox);
    assert_eq!(e.client.submissions.len(), 1, "precondition: the rest itself is admitted");
    let mut bus = vike_execution::EventBus::new();
    bus.publish(
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: key("btc-1"),
            timestamp: 1,
        }),
        &mut e,
    );
    bus.publish(
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: key("btc-1"),
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        }),
        &mut e,
    );

    let mut outbox = EventBusOutbox::default();
    e.modify_order(key("btc-1"), Some(550.0), None, 2, &mut outbox);
    let rejected = outbox.0.iter().find_map(|event| match event {
        Event::OrderModifyRejected(r) => Some(vike_execution::testing::said(
            r.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    });
    assert_eq!(
        rejected, None,
        "a modify must be judged against the account WITHOUT its own resting order in the sum"
    );
    assert_eq!(e.client.modifies.len(), 1, "…and it reached the venue: {:?}", e.client.modifies);

    // …and the lane is armed on this path (so the arm above is not vacuous): a modify to a size the
    // ACCOUNT cannot take is refused, by this ceiling.
    let mut outbox = EventBusOutbox::default();
    e.modify_order(key("btc-1"), Some(900.0), None, 3, &mut outbox);
    let rejected = outbox
        .0
        .iter()
        .find_map(|event| match event {
            Event::OrderModifyRejected(r) => Some(vike_execution::testing::said(
                r.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )),
            _ => None,
        })
        .expect("90 000 projected is over the 80 000 ceiling");
    // ⚠ `contains`, not `starts_with`: the MODIFY path wraps the gate's verdict
    // (`Engine::modify_order` publishes `format!("risk: {reason}")`).
    assert!(rejected.contains("over-account-exposure"), "{rejected}");
    assert_eq!(e.client.modifies.len(), 1, "…and nothing new reached the venue");
}

/// **A BOOK THE ENGINE CANNOT PRICE IS NOT A SMALL BOOK (fail-closed).** After a restart a LIVE
/// account holds its admitted-symbol positions with NO mark (marks are not restored and nothing
/// re-seeds one until the first quote). The unpriced position used to count as 0.0, so a 9 000 order
/// on the mounted symbol passed a 10 000 ceiling over a held 9 000: the denial now names the cause,
/// and it lifts on the first quote, on the number the ceiling really judges.
#[test]
fn a_position_with_no_mark_denies_an_opening_order_until_it_is_priced() {
    let mut e = account_engine(None, Some(10_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    // ETHUSDT held (90 units, 9 000 at 100) with no mark anywhere: the post-restart state.
    seed_pos(&mut e, "sim", "ETHUSDT", 90.0);

    let reason = verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 90.0), 1)
        .expect("a book that cannot be valued cannot be judged against the ceiling");
    assert!(reason.starts_with("account-exposure-unpriced"), "{reason}");
    assert!(
        e.client.submissions.is_empty(),
        "nothing reached the venue: {:?}",
        e.client.submissions
    );

    // The first ETH quote arrives, low: the 90 units are 900, plus the 9 000 order, inside 10 000.
    price_symbol(&mut e, "sim", "ETHUSDT", 10.0);
    assert_eq!(verdict_at(&mut e, &open_in("btc-2", "BTCUSDT", 90.0), 2), None);

    // …and with ETH at 100 the held 9 000 plus the resting btc-2 9 000 is the REAL breach.
    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    let reason = verdict_at(&mut e, &open_in("btc-3", "BTCUSDT", 90.0), 3)
        .expect("27 000 projected is over 10 000");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");
}

/// The fail-closed denial never traps a position: a covered reduce passes while the book is unpriced.
#[test]
fn an_unpriced_book_still_lets_a_covered_reduce_through() {
    let mut e = account_engine(None, Some(10_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    seed_pos(&mut e, "sim", "ETHUSDT", 90.0); // no ETH mark
    seed_pos(&mut e, "sim", "BTCUSDT", 5.0);

    let reason = verdict_at(&mut e, &open_in("btc-open", "BTCUSDT", 1.0), 1)
        .expect("an opening order is held back");
    assert!(reason.starts_with("account-exposure-unpriced"), "{reason}");
    assert_eq!(
        verdict_at(&mut e, &flatten_leg("exit-1", 5.0), 2),
        None,
        "closing is never held back by an unpriced book"
    );
}

/// The in-flight half is fail-closed too: a live order that has NO price of its own and whose symbol has no
/// market price (a MARKET order) cannot be counted, so the next opening order is held back until it can.
/// (A resting limit or stop has a price of its own: `a_resting_limit_or_stop_in_a_closed_market_counts_at_its_own_price`.)
#[test]
fn a_live_order_with_no_price_denies_an_opening_order_until_it_is_priced() {
    let mut e = account_engine(None, Some(1_000_000.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
    // A resting ETH MARKET order (e.g. restored) while ETH has no mark: admitted, nothing prices it.
    let market = OrderRequest {
        order_type: OrderType::Market,
        price: None,
        ..open_in("eth-rest", "ETHUSDT", 1.0)
    };
    assert_eq!(verdict_at(&mut e, &market, 1), None);

    let reason = verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 1.0), 2)
        .expect("a resting order that cannot be priced cannot be counted");
    assert!(reason.starts_with("account-exposure-unpriced"), "{reason}");

    price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
    assert_eq!(verdict_at(&mut e, &open_in("btc-2", "BTCUSDT", 1.0), 3), None);
}

/// **A CLOSED MARKET HOLDS MORE THAN ONE RESTING ORDER** (measured on oanda and cTrader practice while FX was
/// closed: a limit rested, the next limit or stop was denied `account-exposure-unpriced`). ETH has no price
/// anywhere (nothing quoted since boot), so a resting limit or stop is counted at its OWN limit or trigger: three
/// of 400 fit a 1 200 ceiling and the fourth is refused by the CEILING (`over-account-exposure`), not by the
/// unpriced guard. A resting MARKET order still has nothing to be counted at (the test above).
#[test]
fn a_resting_limit_or_stop_in_a_closed_market_counts_at_its_own_price() {
    let mut e = account_engine(None, Some(1_200.0));
    price_symbol(&mut e, "sim", "BTCUSDT", 100.0); // ETH is the closed market: no mark on either store

    let limit = |order_client_id: &str| open_in(order_client_id, "ETHUSDT", 4.0); // 4 @ 100 = 400
    let stop = OrderRequest {
        order_client_id: key("eth-stop"),
        order_type: OrderType::Stop,
        price: None,
        trigger_price: Some(100.0),
        ..open_in("x", "ETHUSDT", 4.0)
    };
    assert_eq!(verdict_at(&mut e, &limit("eth-1"), 1), None, "the first rests, as it always did");
    assert_eq!(
        verdict_at(&mut e, &limit("eth-2"), 2),
        None,
        "the second used to be denied `account-exposure-unpriced`: the first counts 400 at its limit"
    );
    assert_eq!(verdict_at(&mut e, &stop, 3), None, "a stop counts at its trigger: 400 + 400 + 400");
    let reason = verdict_at(&mut e, &limit("eth-3"), 4).expect("1 600 projected is over 1 200");
    assert!(
        reason.starts_with("over-account-exposure"),
        "the ceiling speaks, not the guard: {reason}"
    );
    assert_eq!(e.client.submissions.len(), 3, "{:?}", e.client.submissions);

    // A position with no mark is still unbounded: the new fallback is for ORDERS that state a price.
    seed_pos(&mut e, "sim", "ETHUSDT", 1.0);
    let reason = verdict_at(&mut e, &open_in("btc-1", "BTCUSDT", 1.0), 5)
        .expect("an unmarked position cannot be counted");
    assert!(reason.starts_with("account-exposure-unpriced"), "{reason}");
}

/// **The market's price wins when there is one**: a resting limit at 100 on a symbol quoted at 50 counts 50 per
/// unit (the figure the position will be worth), exactly as before. 4 @ 100 rests; a second order of 14 @ 100
/// projects 14 x 50 = 700, the first counts 4 x 50 = 200: 900 inside 1 000. At its own limit the first would
/// count 400 and the same order would be refused (1 100).
#[test]
fn a_resting_order_on_a_quoted_symbol_still_counts_at_the_market() {
    let mut e = account_engine(None, Some(1_000.0));
    price_symbol(&mut e, "sim", "ETHUSDT", 50.0);
    assert_eq!(verdict_at(&mut e, &open_in("eth-1", "ETHUSDT", 4.0), 1), None);
    assert_eq!(
        verdict_at(&mut e, &open_in("eth-2", "ETHUSDT", 14.0), 2),
        None,
        "900 at the market, not 1 100 at the limit"
    );
}

/// **A REDUCE-ONLY ORDER CLOSING A POSITION THE VENUE HOLDS IS NOT AN OPENING ORDER**, though this
/// book has not folded that position (reconcile HOLDS it under `quarantine`, or an operator has not
/// confirmed it). Before `Engine::venue_reported_positions` the gate judged it against a
/// flat book (`is_covered_reduce` needs a position to cover), so an account over its ceiling could
/// not even close what the venue says it holds: the over-account-exposure refusal the CI box showed on
/// 2026-10-17.
///
/// The evidence is exactly as narrow as the predicate: DIRECTION, COVERAGE and the caller's
/// `reduce_only` flag all still have to hold, or the order is the opening order it always was.
#[test]
fn a_reduce_only_order_closing_a_position_the_venue_holds_is_not_an_opening_order() {
    // binance: an adapter that puts `reduce_only` on the wire (the venue is the backstop).
    let mut e = evidence_engine(Venue::Binance, false);
    let flatten_leg = |order_client_id: &str, pos: f64| leg_on("binance", order_client_id, pos);

    // (0) NO EVIDENCE: a reduce-only sell on a flat book is an opening order, refused.
    let reason = verdict_at(&mut e, &flatten_leg("exit-0", 5.0), 1)
        .expect("without venue evidence a flat-book reduce-only order is an opening order");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // The venue says it holds +5 BTC.
    e.venue_reported_positions.insert("BTCUSDT".into(), 5.0);

    // (1) COVERED: admitted, and it reached the venue.
    assert_eq!(
        verdict_at(&mut e, &flatten_leg("exit-1", 5.0), 2),
        None,
        "a reduce-only close of the venue's +5 must not be refused as new exposure"
    );
    assert_eq!(e.client.submissions.len(), 1, "{:?}", e.client.submissions);

    // (2) OVERSHOOT: 6 against a venue +5 is not covered.
    let over = OrderRequest { order_client_id: key("exit-2"), qty: 6.0, ..flatten_leg("x", 5.0) };
    let reason = verdict_at(&mut e, &over, 3).expect("6 against +5 flips the position");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // (3) WRONG DIRECTION: a reduce-only BUY adds to a long.
    let add = OrderRequest { order_client_id: key("exit-3"), side: 1, ..flatten_leg("x", 5.0) };
    let reason = verdict_at(&mut e, &add, 4).expect("a same-direction add is not a reduce");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // (4) NOT FLAGGED: the evidence is for a reduce-only order only.
    let plain = OrderRequest {
        order_client_id: key("exit-4"),
        reduce_only: false,
        ..flatten_leg("x", 5.0)
    };
    let reason = verdict_at(&mut e, &plain, 5).expect("an unflagged sell on a flat book opens");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");

    // (5) THE BOOK WINS: once this engine holds BTC itself, the evidence is not consulted.
    seed_pos(&mut e, "binance", "BTCUSDT", 2.0);
    let reason = verdict_at(&mut e, &flatten_leg("exit-5", 5.0), 6)
        .expect("the book's own +2 covers only 2, whatever the venue said");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");
}

/// An engine for `venue` over its 10 000 account ceiling (100 000 of ETH held, BTC FLAT in this
/// book), with the venue's reconcile evidence of +5 BTC when `evidence`.
fn evidence_engine(venue: Venue, evidence: bool) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = vike_execution::testing::EngineBuilder {
        venue,
        limits: RiskLimits { max_account_exposure: Some(10_000.0), ..RiskLimits::new() },
        extra_symbols: vec!["ETHUSDT".to_string()],
        ..Default::default()
    }
    .build();
    price_symbol(&mut e, venue.word(), "BTCUSDT", 100.0);
    price_symbol(&mut e, venue.word(), "ETHUSDT", 100.0);
    seed_pos(&mut e, venue.word(), "ETHUSDT", 1_000.0);
    if evidence {
        e.venue_reported_positions.insert("BTCUSDT".into(), 5.0);
    }
    e
}

fn leg_on(venue: &str, order_client_id: &str, pos: f64) -> OrderRequest {
    OrderRequest {
        venue: Venue::from_word(venue).expect("a venue"),
        ..flatten_leg(order_client_id, pos)
    }
}

/// **THE EVIDENCE IS SPENT ONCE**: two resting reduce-only SELL 5 orders are not both "covered"
/// by the same venue +5. The first is admitted; the second finds the +5 already spoken for and is
/// the opening order it would be at the venue.
#[test]
fn two_reduce_only_sells_are_not_both_covered_by_the_same_venue_position() {
    let mut e = evidence_engine(Venue::Binance, true);
    assert_eq!(verdict_at(&mut e, &leg_on("binance", "exit-a", 5.0), 1), None);
    let reason = verdict_at(&mut e, &leg_on("binance", "exit-b", 5.0), 2)
        .expect("the second SELL 5 has nothing left to reduce");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");
}

/// A partial split nets exactly: 3 then 2 both fit +5, a third unit does not.
#[test]
fn reduce_only_orders_that_together_fit_the_venue_position_are_all_covered() {
    let mut e = evidence_engine(Venue::Binance, true);
    assert_eq!(verdict_at(&mut e, &leg_on("binance", "exit-a", 3.0), 1), None);
    assert_eq!(verdict_at(&mut e, &leg_on("binance", "exit-b", 2.0), 2), None);
    let reason =
        verdict_at(&mut e, &leg_on("binance", "exit-c", 1.0), 3).expect("+5 is fully spoken for");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");
}

/// **NO WIRE FLAG, NO BACKSTOP**: alpaca and ibkr never put `reduce_only` on the wire, so a
/// reduce-only sell there would EXECUTE against a flat book and leave the account short; an
/// unknown venue is the same (fail closed). The evidence is borrowed only where
/// `vike_model::Venue::clips_reduce_only` says the adapter carries the flag.
#[test]
fn the_venue_evidence_is_borrowed_only_where_the_adapter_carries_reduce_only() {
    for (venue, borrowed) in [
        (Venue::Binance, true),
        (Venue::Bybit, true),
        (Venue::Okx, true),
        (Venue::Deribit, true),
        (Venue::Hyperliquid, true),
        (Venue::Aster, true),
        (Venue::Alpaca, false),
        (Venue::Ibkr, false),
        (Venue::Oanda, false),
        (Venue::Sim, false),
    ] {
        let mut e = evidence_engine(venue, true);
        let verdict = verdict_at(&mut e, &leg_on(venue.word(), "exit-1", 5.0), 1);
        assert_eq!(verdict.is_none(), borrowed, "{venue}: {verdict:?}");
    }
}

/// **A LANE TWIN'S PARTNER SPENDS THE SAME CEILING** (`Engine::sibling_exposure`): the Binance
/// spot engine and its perpetual twin are one account row with one stated `max_exposure`, armed on each
/// engine. The core hands each the other's exposure, and `risk_context` adds it where the armed ceiling
/// counts, so an order that fits the engine's own book is still refused when the pair is over.
///
/// The control is the SAME engine, book and order with `sibling_exposure` at its default `0.0`: admitted,
/// so the denial is the partner's figure alone. A figure the pair stays under changes nothing, and an
/// engine with the ceiling OFF ignores the figure (the term is inside the armed branch).
#[test]
fn a_partners_exposure_spends_the_same_account_ceiling() {
    let order = open_in("eth-1", "ETHUSDT", 500.0); // 50 000 projected
    let engine = |cap: Option<f64>, sibling: f64| {
        let mut e = account_engine(None, cap);
        price_symbol(&mut e, "sim", "BTCUSDT", 100.0);
        price_symbol(&mut e, "sim", "ETHUSDT", 100.0);
        e.sibling_exposure = sibling;
        e
    };

    // Alone (the partner holds nothing): 50 000 against 90 000.
    assert_eq!(verdict_at(&mut engine(Some(90_000.0), 0.0), &order, 1), None);
    // The partner holds 50 000: 50 000 + 50 000 against 90 000 is over, under the account's own reason.
    let reason = verdict_at(&mut engine(Some(90_000.0), 50_000.0), &order, 1)
        .expect("the pair is over the one ceiling");
    assert!(reason.starts_with("over-account-exposure"), "{reason}");
    assert!(reason.contains("100000.00"), "the projection counts the partner's book: {reason}");
    // The partner holds 30 000: 80 000 against 90 000, inside.
    assert_eq!(verdict_at(&mut engine(Some(90_000.0), 30_000.0), &order, 1), None);
    // The ceiling OFF: the figure is not read.
    assert_eq!(verdict_at(&mut engine(None, 1.0e12), &order, 1), None);
}
