//! A trip cancels what OPENS and keeps what only REDUCES (decision 0343, the cancel clause of 0038 and 0180 as it
//! amends them): per engine of the dead venue, through `CoreThread::cancel_engine_opening` and
//! `vike_risk::PolicyActions::DEAD_MAN_LINK_TRIP`. Pinned here: a venue-held reduce-only stop rests on every account
//! of the venue; a core-held stop stays armed and listed; a bracket's held exits are left to their entry's end, so an
//! entry that fills behind the trip still releases them; a released exit stays; an opening OCO pair goes; `cancel_all`
//! keeps the same orders as the halting action; a later source cancels only what opens; the release and
//! `resume-venue` send nothing; and a restore keeps the arms the trip kept. The rebalance row lives with the
//! rebalance harness (`crates/vike-core/src/runtime/cold/tests/rebalance/link_deadman_trip.rs`).

use super::*;
use vike_model::OrderType;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderSubmitted,
    PositionSide, TradeId,
};
use vike_order_sessions::OrderSessions;

/// A core whose latch arms `venue` alone, with a grace of 1 s.
fn armed_on(venue: Venue, action: DeadManAction) -> CoreConfig {
    CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action,
            venues: [venue].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    }
}

/// A long of `size` on `venue`'s `SYMBOL` in engine `index`'s account, so a reduce-only sell covers it.
fn hold(c: &mut CoreThread<RecordingClient<OrderSessions>>, index: usize, venue: Venue, size: f64) {
    c.engine_mut(index).account.positions.insert(
        (vike_model::InstrumentKey::new(venue, SYMBOL), PositionSide::Both),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
}

/// Place `request` on engine `index` through the one order-write path, the engine named (two accounts of one venue
/// refuse an account-less submit).
fn place(c: &mut CoreThread<RecordingClient<OrderSessions>>, index: usize, request: OrderRequest) {
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(request)),
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(index),
    );
}

/// An opening buy LIMIT of 1 at 90 on `venue`, keyed `id`.
fn opening_limit(venue: Venue, id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(90.0),
        ..Default::default()
    }
}

/// A reduce-only sell STOP of `qty` triggered at 80 on `venue`, keyed `id`: on `sim` an order the venue holds, on
/// `ig` an arm the core holds (decision 0199).
fn reduce_only_stop(venue: Venue, id: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue,
        symbol: SYMBOL.into(),
        side: -1,
        qty,
        order_type: OrderType::Stop,
        trigger_price: Some(80.0),
        reduce_only: true,
        ..Default::default()
    }
}

/// `venue`'s link reported down at 0 and swept past its grace: the trip.
fn trip(c: &mut CoreThread<RecordingClient<OrderSessions>>, clock: &StepClock, venue: Venue) {
    feed(c, clock, venue.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2_000);
}

/// The cancels engine `index`'s client was asked for, sorted.
fn cancels_on(c: &CoreThread<RecordingClient<OrderSessions>>, index: usize) -> Vec<String> {
    let mut cancels = c.engine(index).client.cancels.clone();
    cancels.sort();
    cancels
}

/// Whether the order keyed `id` still works on the primary's registry.
fn works(c: &CoreThread<RecordingClient<OrderSessions>>, id: &str) -> bool {
    c.hot.engine.registry.status_of(&key(id)).is_some_and(|s| s.is_live())
}

/// What the venue says of `id`, through the real dispatch arm.
fn venue_says(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    events: impl IntoIterator<Item = Event>,
) {
    for event in events {
        c.dispatch(Ingest::Event(event));
    }
}

/// The venue's acknowledgement of `id` (a cancel is legal only on an accepted order).
fn accepted(id: &str) -> [Event; 2] {
    [
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key(id), timestamp: 0 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key(id),
            venue_order_id: Some(format!("v-{id}").into()),
            timestamp: 0,
        }),
    ]
}

/// The venue fills the buy `id` whole: `qty` at `px`.
fn filled(id: &str, qty: f64, px: f64) -> [Event; 2] {
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", id),
        order_client_id: key(id),
        venue: ARMED,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(px),
        position_side: PositionSide::Both,
    };
    [
        Event::Fill(fill.clone()),
        Event::OrderFilled(OrderFilled { order_client_id: key(id), fill, timestamp: 0 }),
    ]
}

/// The venue's end of `id`, cancelled.
fn canceled(id: &str) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(id),
        timestamp: 0,
        error: None,
        cause: CancelCause::User,
        filled_qty: None,
    })
}

/// An operator's bracket of 1 on the armed venue: `[entry, stop-loss, take-profit]`, the exits held until the entry
/// fills.
fn bracket(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> [String; 3] {
    let ids = c.apply_intent(
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: ARMED,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        })),
        0,
    );
    let [entry, sl, tp] = ids.as_slice() else { panic!("a bracket mints three ids: {ids:?}") };
    [entry.to_string(), sl.to_string(), tp.to_string()]
}

/// The order client ids the primary's client was sent, in send order.
fn sent(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    let submissions = &c.hot.engine.client.submissions;
    submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect()
}

/// ⚠ **The law, on every account of the venue**: each engine of the dead exchange has its opening limit cancelled
/// and its reduce-only stop left resting at the venue (decision 0343). A trip that pulled the stop too left the
/// position bare, and nothing put the stop back after the release.
#[test]
fn a_trip_cancels_the_opening_limit_and_keeps_the_reduce_only_stop_on_every_account_of_the_venue() {
    let clock: StepClock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = Arc::clone(&clock);
    let mut config = link_config(1000, DeadManAction::CancelAllAndHalt);
    config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    let mut labelled = engine_for(ARMED);
    labelled.route_key = vike_execution::testing::account_key(&format!("{ARMED}#ALT"));
    let mut c = core_of(engine_for(ARMED), vec![(1.0, labelled)], config);
    for (index, label) in [(0, "default"), (1, "alt")] {
        hold(&mut c, index, ARMED, 1.0);
        place(&mut c, index, opening_limit(ARMED, &format!("limit-{label}")));
        place(&mut c, index, reduce_only_stop(ARMED, &format!("stop-{label}"), 1.0));
        assert_eq!(c.engine(index).client.submissions.len(), 2, "PREMISE: {label} holds both");
    }

    trip(&mut c, &clock, ARMED);

    assert_eq!(cancels_on(&c, 0), ["limit-default"], "the default account keeps its stop");
    assert_eq!(cancels_on(&c, 1), ["limit-alt"], "...and so does the labelled account");
    assert_eq!(
        (c.engine(0).trading_state, c.engine(1).trading_state),
        (TradingState::Halted, TradingState::Halted),
        "the halt is unchanged"
    );
}

/// ⚠ **An opening id two accounts hold is left and said; the trip cancels the rest of the engine's opening orders**
/// (decision 0207's point 5): a `CancelBatch` naming such an id is refused WHOLE, so a batch carrying it cancelled
/// none of the engine's opening orders, where the venue `MassCancel` before decision 0343 cancelled them all.
#[test]
fn a_trip_cancels_the_rest_when_two_accounts_hold_one_opening_id() {
    let clock: StepClock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = Arc::clone(&clock);
    let mut config = link_config(1000, DeadManAction::CancelAll);
    config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    let mut labelled = engine_for(ARMED);
    labelled.route_key = vike_execution::testing::account_key(&format!("{ARMED}#ALT"));
    let mut c = core_of(engine_for(ARMED), vec![(1.0, labelled)], config);
    place(&mut c, 0, opening_limit(ARMED, "shared"));
    place(&mut c, 1, opening_limit(ARMED, "shared"));
    place(&mut c, 0, opening_limit(ARMED, "solo"));
    assert_eq!(
        (c.engine(0).client.submissions.len(), c.engine(1).client.submissions.len()),
        (2, 1),
        "PREMISE: both accounts hold `shared`, the default one `solo` too"
    );

    trip(&mut c, &clock, ARMED);

    assert_eq!(cancels_on(&c, 0), ["solo"], "the other opening order is cancelled");
    assert!(cancels_on(&c, 1).is_empty(), "the shared id is cancelled on neither account");
    let said = said_note(&c, vike_model::RefusalOrderClientIdId::OnSeveralAccounts.word());
    assert!(
        said.iter().any(|n| param(n, "verb") == "dead-man cancel" && param(n, "order") == "shared"),
        "the trip says it could not cancel `shared`: {:?}",
        c.hot.recent
    );
}

/// **A core-held stop stays armed and listed** (ig holds no reduce-only stop, decision 0199): the trip cancels the
/// venue's opening ENTRY stop and disarms the opening arm, and the operator's core-held stop keeps its arm, its row and
/// its place in `trade order stops`.
#[test]
fn a_trip_keeps_a_core_held_stop_armed_and_listed() {
    let (mut c, clock) =
        core_with_venues(armed_on(Venue::Ig, DeadManAction::CancelAllAndHalt), Venue::Ig, SIBLING);
    hold(&mut c, 0, Venue::Ig, 2.0);
    place(
        &mut c,
        0,
        OrderRequest {
            order_type: OrderType::Stop,
            price: None,
            trigger_price: Some(105.0),
            ..opening_limit(Venue::Ig, "entry-stop")
        },
    );
    c.apply_intent(OrderIntent::Submit(Box::new(reduce_only_stop(Venue::Ig, "held", 2.0))), 0);
    c.apply_intent(
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: Venue::Ig,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            price: Some(120.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    assert_eq!(sent(&c), ["entry-stop"], "PREMISE: the entry stop is the venue's");
    assert_eq!(c.core_held_stop_views().len(), 1, "PREMISE: the core holds the stop");
    assert_eq!(c.cold.emulated.cond_engine.len(), 2, "PREMISE: two arms, one opening");

    trip(&mut c, &clock, Venue::Ig);

    assert_eq!(cancels_on(&c, 0), ["entry-stop"], "the venue's opening order is cancelled");
    let arms: Vec<bool> = c.cold.emulated.cond_engine.values().map(|a| a.reduce_only).collect();
    assert_eq!(arms, [true], "the opening arm is disarmed, the core-held stop stays armed");
    assert_eq!(c.core_held_stop_views().len(), 1, "...and listed");
}

/// **A bracket's held exits are left to their entry's end** (decision 0264's law): the trip cancels the entry and
/// keeps the exits held; the entry's cancel then drops them, as any unfilled entry's end does.
#[test]
fn a_trip_cancels_a_bracket_entry_and_its_held_exits_drop_with_it() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    let [entry, sl, tp] = bracket(&mut c);
    venue_says(&mut c, accepted(&entry));

    trip(&mut c, &clock, ARMED);

    assert_eq!(cancels_on(&c, 0), [entry.as_str()], "the entry opens: cancelled");
    assert!(c.held_named(&sl) && c.held_named(&tp), "the exits stay held for the entry's end");
    venue_says(&mut c, [canceled(&entry)]);
    assert!(!c.held_named(&sl) && !c.held_named(&tp), "the entry ended unfilled: its exits drop");
    assert!(c.cold.held_orders.is_empty() && c.cold.contingency.is_empty());
}

/// ⚠ **An entry that fills behind the trip still releases its exits**: its cancel had not landed (or the trade link
/// was down), so the position is real, and the exits it held are released at that fill as covered reduces, which the
/// venue's halt admits. A trip that dropped the held exits left this position with no stop at all.
#[test]
fn a_bracket_entry_that_fills_after_the_trip_releases_its_exits() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    let [entry, sl, tp] = bracket(&mut c);
    venue_says(&mut c, accepted(&entry));
    trip(&mut c, &clock, ARMED);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "PREMISE: the venue is halted");

    venue_says(&mut c, filled(&entry, 1.0, 100.0));

    let reduce_only: Vec<(String, bool)> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| {
            (vike_order_sessions::test_support::name(r.order_client_id).to_string(), r.reduce_only)
        })
        .collect();
    assert_eq!(
        reduce_only,
        [(entry, false), (sl, true), (tp, true)],
        "both exits released as reduce-only orders"
    );
}

/// **A released bracket exit stays at the venue** and nothing says the position lost its stop: the trip sends no
/// cancel for either exit (both reduce only), so no `POSITION WITHOUT STOP` follows.
#[test]
fn a_trip_keeps_a_released_bracket_exit_and_says_no_position_without_stop() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    let [entry, sl, tp] = bracket(&mut c);
    venue_says(&mut c, accepted(&entry));
    venue_says(&mut c, filled(&entry, 1.0, 100.0));
    assert_eq!(sent(&c), [entry, sl.clone(), tp.clone()], "PREMISE: the exits are released");

    trip(&mut c, &clock, ARMED);

    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "no exit is cancelled: {:?}",
        c.hot.engine.client.cancels
    );
    assert!(works(&c, &sl) && works(&c, &tp), "both exits still work");
    let stop_died = crate::runtime::NoteCoreReconId::StopCoverBracketStopDied.word();
    assert!(said_note(&c, stop_died).is_empty(), "{:?}", c.hot.recent);
}

/// **An opening OCO pair is cancelled whole**: neither leg states `reduce_only`, so both open.
#[test]
fn a_trip_cancels_an_opening_oco_pair() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    let leg = |order_type, price, trigger_price, other| vike_model::OrderListLeg {
        side: 1,
        qty: 1.0,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: None,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        order_client_id: None,
    };
    let ids = c.apply_intent(
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: ARMED,
            symbol: SYMBOL.into(),
            legs: vec![
                leg(OrderType::Limit, Some(90.0), None, 1),
                leg(OrderType::Stop, None, Some(110.0), 0),
            ],
            account: None,
        })),
        0,
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "PREMISE: both legs rest: {ids:?}");

    trip(&mut c, &clock, ARMED);

    let mut legs: Vec<String> = ids.iter().map(ToString::to_string).collect();
    legs.sort();
    assert_eq!(cancels_on(&c, 0), legs, "both legs open: both cancelled");
}

/// **`cancel_all` keeps the same orders as `cancel_all_and_halt`**: only the halt differs.
#[test]
fn a_cancel_all_trip_keeps_the_same_orders() {
    for (action, state) in [
        (DeadManAction::CancelAll, TradingState::Active),
        (DeadManAction::CancelAllAndHalt, TradingState::Halted),
    ] {
        let (mut c, clock) = core_with(link_config(1000, action));
        hold(&mut c, 0, ARMED, 1.0);
        place(&mut c, 0, opening_limit(ARMED, "limit"));
        place(&mut c, 0, reduce_only_stop(ARMED, "stop", 1.0));

        trip(&mut c, &clock, ARMED);

        assert_eq!(cancels_on(&c, 0), ["limit"], "{action:?}: the stop stays");
        assert!(works(&c, "stop"), "{action:?}");
        assert_eq!(c.hot.engine.trading_state, state, "{action:?}");
    }
}

/// **A later source cancels only what opens** (the sweep's "acting again"): an order placed since the first trip is
/// cancelled by the second, and the stop is never asked for.
#[test]
fn a_later_source_trip_cancels_only_what_opens() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    hold(&mut c, 0, ARMED, 1.0);
    place(&mut c, 0, opening_limit(ARMED, "limit-1"));
    place(&mut c, 0, reduce_only_stop(ARMED, "stop", 1.0));
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2_000);
    assert_eq!((cancels_of(&c, "limit-1"), cancels_of(&c, "stop")), (1, 0), "the first trip");

    place(&mut c, 0, opening_limit(ARMED, "limit-2"));
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        2_100,
    );
    c.sweep_link_deadman(3_500);

    assert_eq!(cancels_of(&c, "limit-2"), 1, "the order placed since the first trip is cancelled");
    assert_eq!(cancels_of(&c, "stop"), 0, "the stop is never asked for");
}

/// **The release and `resume-venue` send nothing**, and there is nothing to send: the stop never left.
#[test]
fn a_release_and_a_resume_venue_send_nothing() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    hold(&mut c, 0, ARMED, 1.0);
    place(&mut c, 0, opening_limit(ARMED, "limit"));
    place(&mut c, 0, reduce_only_stop(ARMED, "stop", 1.0));
    trip(&mut c, &clock, ARMED);
    let before = (c.hot.engine.client.submissions.len(), c.hot.engine.client.cancels.len());

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2_100);
    c.sweep_link_deadman(2_200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "released");
    resume(&mut c, &clock, ARMED.word(), true, 2_300);

    let after = (c.hot.engine.client.submissions.len(), c.hot.engine.client.cancels.len());
    assert_eq!(after, before, "nothing is placed again and nothing more is cancelled");
    assert_eq!(cancels_of(&c, "stop"), 0, "the stop never left");
    assert!(works(&c, "stop"));
}

/// **A restore after a trip keeps the arms the trip kept, and not the ones it disarmed**: each disarm is journaled
/// write-ahead (`disarm_conditional`), so a crash before the next `Snapshot` refolds the opening arm away and brings
/// the core-held stop back.
#[test]
fn a_restore_after_a_trip_keeps_the_kept_arms_and_not_the_cancelled() {
    let dir = crate::scratch::Scratch::reserved("link-deadman-keeps-arms");
    let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
    let config = CoreConfig {
        journal: Some(journal.clone()),
        journal_fence_waits_out_stalls: true,
        ..armed_on(Venue::Ig, DeadManAction::CancelAll)
    };
    let (mut c, clock) = core_with_venues(config, Venue::Ig, SIBLING);
    c.write_snap(1);
    hold(&mut c, 0, Venue::Ig, 2.0);
    c.apply_intent(OrderIntent::Submit(Box::new(reduce_only_stop(Venue::Ig, "held", 2.0))), 0);
    c.apply_intent(
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: Venue::Ig,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            price: Some(120.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    assert_eq!(c.cold.emulated.cond_engine.len(), 2, "PREMISE: two arms");

    trip(&mut c, &clock, Venue::Ig);
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    drop(c); // a crash: no exit `Snapshot`

    let tmp = crate::scratch::Scratch::created("link-deadman-keeps-arms-tmp");
    let restore = crate::replay::restore_for_boot::<OrderSessions>(Some(&journal), &tmp, 7, &[])
        .expect("a readable journal");
    let kept: Vec<bool> = restore.conditionals().iter().map(|a| a.terms.reduce_only).collect();
    assert_eq!(kept, [true], "the core-held stop comes back, the disarmed opening arm does not");
}
