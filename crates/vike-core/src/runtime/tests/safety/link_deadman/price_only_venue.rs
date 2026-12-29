//! A price-only venue's trip: watched only while it holds something, and a link already down then.

use super::*;
use vike_order_sessions::OrderSessions;

/// Book a non-flat position on `venue` in `c`'s primary engine (what a fill leaves).
fn hold_position(c: &mut CoreThread<RecordingClient<OrderSessions>>, venue: &str) {
    c.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(
                vike_model::Venue::from_word(venue).expect("a venue"),
                SYMBOL,
            ),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
}

/// (k) ⚠ **A price-only venue is watched WHILE IT HOLDS A LIVE ORDER**: its pump's disclosed death
/// outlasts the grace and the venue's book is pulled and the core halted, as on a mounted venue.
#[test]
fn a_price_only_venue_with_a_resting_order_trips_on_a_dead_pump() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "inside the grace");
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()], "the resting order is pulled");
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "CancelAllAndHalt halts the venue"
    );
}

/// (k5) ⚠ **A PRICE-ONLY venue behaves exactly like a mounted one**: the trip halts that venue's
/// engine and leaves the sibling trading, the same rows `a_trip_halts_only_the_venue_whose_link_died`
/// pins for a mounted venue; the venue is released when its pump is Live again.
#[test]
fn a_price_only_trip_halts_only_that_venue_and_releases_it_on_live() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word(), SIBLING.word()],
        &[ARMED.word()],
    ));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "the sibling trades on"
    );

    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Live, 2500);
    c.sweep_link_deadman(3000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "Live again re-arms the venue");
}

/// (k2) …and WHILE IT HOLDS AN OPEN POSITION, with no order resting: a position is marked off that
/// pump, so its death is the outage the switch exists for; there is nothing to cancel, and the HALT
/// keeps a new order from being placed on a venue with no live price.
#[test]
fn a_price_only_venue_with_an_open_position_trips_on_a_dead_pump() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    hold_position(&mut c, ARMED.word());
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(2000);
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_tripped(ARMED, SYMBOL));
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// (k2b) ⚠ **A PAST ADMISSION IS NOT A HOLDING** (the dead-man's blast radius): admitted symbols are
/// never released, so counting one kept a price-only venue armed for good with no position and no
/// order, and a hub outage past the grace halted the WHOLE node over a venue with nothing at risk. A
/// FLAT position row (the entry a closed position leaves behind) holds nothing either.
#[test]
fn an_admitted_symbol_alone_does_not_arm_a_price_only_venue() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    c.hot.engine.push_extra_symbol("ETHUSDT".into());
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(ARMED, "ETHUSDT"), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size: 0.0, average_price: 100.0, ..Default::default() },
    );
    assert!(!c.venue_holds(ARMED), "an admission and a flat row hold nothing");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    feed_stream(&mut c, &clock, ARMED.word(), "gateway-trade", FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(60_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "no position, no order, no halt");
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(!ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE) && !ldm.is_tripped(ARMED, SYMBOL));
}

/// (k2c) ⚠ **A WINDOW IS NOT OPENED WHILE THE VENUE IS IDLE, so it cannot survive into the sweep that
/// finds the venue held**: the sweep-time discard alone let a window opened at t=0 (idle) trip at the
/// first sweep after an order was placed at t=900, with the link down less than the grace of anything
/// held. The disclosure is dropped at the observe hook; a later one, with the order resting, opens the
/// window and the grace runs from THERE.
#[test]
fn a_disconnect_disclosed_while_idle_cannot_trip_the_venue_once_something_rests() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    submit(&mut c, ARMED.word(), "a1"); // before ANY sweep ran: the idle-time window used to survive this
    c.sweep_link_deadman(1_500);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "the outage that began idle is remembered, but its grace starts at THIS sweep"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);

    // The link is still down and is disclosed again while the order rests: now it is watched.
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 2_000);
    c.sweep_link_deadman(2_500);
    assert!(c.hot.engine.client.cancels.is_empty(), "inside the grace of the held window");
    c.sweep_link_deadman(3_500);
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()]);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// (k3) ⚠ **With nothing admitted and nothing resting the venue is NOT armed**: the outage trips
/// nothing and halts nothing, however long it lasts. It is REMEMBERED (the link IS down), but never
/// as a clock: an order placed afterwards does not inherit the idle time, its grace starts at the
/// sweep that finds it resting (`a_link_already_down_when_the_venue_first_holds_something_is_watched_from_then`).
#[test]
fn a_price_only_venue_holding_nothing_does_not_trip_and_its_idle_time_is_no_clock() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(2000);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Active,
        "nothing to protect, nothing halted"
    );
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(!ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE), "no window is open for an idle venue");
    assert!(ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE), "...but the link is remembered down");

    submit(&mut c, ARMED.word(), "a1");
    c.sweep_link_deadman(9000);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "the idle time is not held against the new order"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (k4) ⚠ **A MOUNTED venue beside it keeps every window it had**: the same sweep that discards the idle
/// price-only venue's window trips the mounted one, which holds nothing at all (a mounted venue is armed
/// whether or not anything rests on it, as before).
#[test]
fn a_mounted_venue_beside_a_price_only_one_is_not_touched() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAll,
        &[ARMED.word(), SIBLING.word()],
        &[ARMED.word()],
    ));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    feed_stream(&mut c, &clock, SIBLING.word(), "ticks", FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(2000);
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(ldm.is_tripped(SIBLING, SYMBOL), "the mounted venue trips with nothing resting");
    assert!(!ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE), "the idle price-only window is gone");
    assert!(!ldm.is_tripped(ARMED, SYMBOL));
}

// ───────────────────── a link that is ALREADY down when a price-only venue first holds something ──────

/// (k6) ⚠ **THE HEADLINE.** A price-only venue's link dies while the venue holds NOTHING. Nothing
/// re-discloses a link that is already down, so the first order placed into the outage used to be
/// unwatched for as long as it lasted. The outage is remembered now: the sweep that finds the venue
/// holding something opens a window THERE (the grace runs from the moment there is something to
/// protect, never from the idle disclosure), and a link still down past it trips like any other.
#[test]
fn a_link_already_down_when_the_venue_first_holds_something_is_watched_from_then() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0); // idle: nothing rests
    c.sweep_link_deadman(500);
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_dormant(ARMED, SYMBOL, VENUE_SOURCE));

    submit(&mut c, ARMED.word(), "a1"); // the first order, into an outage nobody re-discloses
    c.sweep_link_deadman(1_500); // the sweep that finds the venue held opens the window HERE
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE) && !ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE)
    );
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "no grace has passed since there was anything held"
    );

    c.sweep_link_deadman(2_400); // 900 into the window
    assert!(c.hot.engine.client.cancels.is_empty(), "still inside the grace");
    c.sweep_link_deadman(2_600); // 1100 into it
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()], "the order is pulled");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "...and the venue halted");
}

/// (k7) A `Live` while the venue is still idle ends the remembered outage: nothing is carried into the
/// order placed afterwards.
#[test]
fn a_live_while_idle_forgets_the_remembered_outage() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Live, 400);
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        !ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE) && !ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE)
    );

    submit(&mut c, ARMED.word(), "a1");
    c.sweep_link_deadman(1_000_000);
    assert!(
        c.hot.engine.client.cancels.is_empty()
            && c.hot.engine.trading_state == TradingState::Active
    );
}

/// (k8) A window that is OPEN when its venue goes idle is parked, not dropped: the link is still down,
/// and the next order into it is watched from the sweep that finds it resting.
#[test]
fn a_window_open_when_the_venue_goes_idle_is_remembered_not_dropped() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0); // held: a window opens
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_down(ARMED, SYMBOL, VENUE_SOURCE));
    c.hot.engine.registry.clear(); // the order is gone and nothing else is held: the venue is idle

    c.sweep_link_deadman(500);
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        !ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE) && ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE)
    );

    submit(&mut c, ARMED.word(), "a2");
    c.sweep_link_deadman(700); // held again: a fresh window from here
    c.sweep_link_deadman(1_600);
    assert!(c.hot.engine.client.cancels.is_empty(), "900 into the fresh window");
    c.sweep_link_deadman(1_800);
    assert_eq!(c.hot.engine.client.cancels, vec!["a2".to_string()]);
}

/// (k9) ⚠ **A MOUNTED venue is untouched by all of it**: it is never idle, so a `Disconnected` opens a
/// window at once (the disclosure's own instant is the clock), remembers nothing, and trips with
/// nothing resting, as it always did.
#[test]
fn a_mounted_venue_opens_its_window_at_the_disclosure_and_remembers_nothing() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE) && !ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE)
    );
    c.sweep_link_deadman(2_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "trips with nothing resting");
}
