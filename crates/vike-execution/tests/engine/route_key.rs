//! `Engine::route_key` vs `Engine::venue`: the gate over the `"binance#2"` trap.
//!
//! The two fields answer two unrelated questions:
//!
//! * **which engine** (`route_key`): `vike_core`'s `CoreThread::engine_index_for_route_key` matches a
//!   fill against it to pick the book it folds into;
//! * **what does this venue support** (`venue`): it keys every per-venue capability table
//!   (`vike_venues::capabilities_for`, `vike_venues::modify_semantics`, `vike_venues::commission_schedule_for`,
//!   `vike_venues::venue_time_in_force::venue_time_in_force`, `vike_venues::venue_margin_support`).
//!
//! One field doing both cannot express two accounts of one venue. Label both engines `"binance"`
//! and routing returns the FIRST match forever: both accounts fold into one book, and under
//! `hybrid` `PositionDrift` rewrites the local position onto whichever account answered last.
//! Label the second `"binance#2"` and every capability lookup misses: `capabilities_for` answers
//! `VenueCapabilities::UNSUPPORTED` (preflight rejects every order: loud, survivable) and `modify_semantics`
//! answers `ModifySemantics::Unknown`, which silently changes whether a modify's quantity is the
//! order's new TOTAL or its new REMAINING size.
//!
//! [`the_route_key_defaults_to_the_canonical_venue`] is the inertness claim. The rest decorate the
//! route key and assert the capability plane does not notice:
//! [`a_decorated_route_key_never_reaches_a_capability_table`] is the exhaustive form over
//! `vike_model::VENUES`, and [`a_decorated_route_key_does_not_change_the_modify_arithmetic`] drives
//! the REAL gate through `Engine::modify_order` and measures the admit/deny boundary, so
//! it fails if the modify fallback is ever keyed on the route key (no type-check can see that).

use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, EventBus, EventBusFold, EventBusOutbox};
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{
    Event, FillEvent, OrderAccepted, OrderPartiallyFilled, OrderSubmitted, PositionSide,
};
use vike_model::{OrderRequest, VENUES};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_venues::{ModifySemantics, VenueCapabilities};

use crate::partial_fill_modify_accounting::engine;

/// The suffix a second account of one venue would take. Its exact spelling does not matter; that it
/// is NOT a roster id is the whole point, and [`the_decoration_is_not_a_roster_id`] pins that.
const SUFFIX: &str = "#2";

/// A venue whose modify convention is `InPlaceTotal` — the only variant that nets executed lots out
/// of the gate's projection, so it is the one whose loss to `Unknown` is measurable.
const IN_PLACE: Venue = Venue::Binance;

const SYMBOL: &str = "BTCUSDT";
const RESTING_QUANTITY: f64 = 10.0;
const EXECUTED: f64 = 4.0;
const PX: f64 = 100.0;
/// Chosen so the resting order is comfortably admitted at submit, making a refused re-quote a
/// contradiction rather than a configuration (the `partial_fill_modify_accounting.rs` idiom).
const EXPOSURE_CAP: f64 = 1_200.0;

/// The same engine as [`engine`], with the route key DECORATED — the second-account shape.
/// `Account` keeps the canonical venue, exactly as a real second account would: its position keys
/// are compared against this engine's own `venue` and against `OrderRequest::venue`, both canonical.
fn engine_with_decorated_route_key(
    venue: Venue,
    limits: RiskLimits,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine(venue.word(), limits);
    e.route_key = AccountRef::from_word(&format!("{venue}{SUFFIX}")).expect("an account key");
    e
}

fn limit(venue: &str, order_client_id: &str, qty: f64, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::from_word(venue).expect("a venue word"),
        symbol: SYMBOL.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        timestamp: 1,
        ..Default::default()
    }
}

fn fill(venue: &str, order_client_id: &str, qty: f64, px: f64) -> FillEvent {
    FillEvent {
        trade_id: "t1".into(),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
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
    }
}

/// Rest one order through the real emitter split, then deliver ONE partial execution as a venue
/// lane does: the bare `Event::Fill` the ACCOUNT folds, then the `OrderPartiallyFilled` WRAP the
/// FSM folds. They land on opposite sides of the gate's sum, the arithmetic the modify convention
/// decides.
fn rested_and_partly_filled(
    mut e: Engine<RecordingClient<OrderSessions>>,
    venue: &str,
) -> Engine<RecordingClient<OrderSessions>> {
    let req = limit(venue, "c1", RESTING_QUANTITY, PX);
    let before = e.client.submissions.len();
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&req, 0, &mut outbox);
    assert_eq!(
        e.client.submissions.len(),
        before + 1,
        "precondition: the order itself must be admitted, or the measurement below proves nothing"
    );
    let mut bus = EventBus::new();
    bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut e,
    );
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        }),
        &mut e,
    );
    let f = fill(venue, "c1", EXECUTED, PX);
    bus.publish(Event::Fill(f.clone()), &mut e);
    bus.publish(
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key("c1"),
            fill: f,
            timestamp: 2,
        }),
        &mut e,
    );
    assert_eq!(
        e.position_size(PositionSide::Both),
        EXECUTED,
        "precondition: the partial execution must have folded, or the boundary below is not about it"
    );
    e
}

/// The largest modify TOTAL this engine still lets reach the venue — PROBED through the real
/// `modify_order` + `RiskGate`, never asserted, so the number cannot be "corrected" to match a
/// broken implementation. `InPlaceTotal` nets `EXECUTED` out of the projection and so admits
/// exactly that much more than a convention that does not.
fn exposure_boundary(e: impl Fn() -> Engine<RecordingClient<OrderSessions>>, venue: &str) -> f64 {
    let mut last_admitted = 0.0;
    for total in 1..=30 {
        let total = f64::from(total);
        let mut engine = rested_and_partly_filled(e(), venue);
        let before = engine.client.modifies.len();
        let mut outbox = EventBusOutbox::default();
        engine.modify_order(key("c1"), Some(total), None, 5, &mut outbox);
        if engine.client.modifies.len() > before {
            last_admitted = total;
        }
    }
    last_admitted
}

fn capped() -> RiskLimits {
    RiskLimits { max_total_exposure: Some(EXPOSURE_CAP), ..RiskLimits::new() }
}

// --- The premises: each keys on something INDEPENDENT of the split, so none can go vacuous ---

/// The decoration must not accidentally BE a roster id, or every assertion below is comparing a
/// venue to itself and passing for the wrong reason.
#[test]
fn the_decoration_is_not_a_roster_id() {
    for v in VENUES {
        let decorated = format!("{v}{SUFFIX}");
        assert!(
            !VENUES.contains(&decorated.as_str()),
            "{decorated} is itself a roster venue — pick another suffix"
        );
        assert_eq!(
            Venue::from_word(&decorated),
            None,
            "the decorated key must name no venue, so no capability table can be asked with it"
        );
    }
}

/// `IN_PLACE` must be what the real table says, or the boundary test below measures a venue class
/// it does not name.
#[test]
fn the_modify_venue_is_what_the_table_says() {
    assert_eq!(vike_venues::modify_semantics(IN_PLACE), ModifySemantics::InPlaceTotal);
    assert_eq!(
        Venue::from_word(&format!("{IN_PLACE}{SUFFIX}")),
        None,
        "…and the decorated key names no venue: no table that once answered it silently wrong can be asked"
    );
}

// --- THE GATES ---

/// INERTNESS: `Engine::new` seeds `route_key` with `venue`'s default account, so a fresh engine is the
/// single-account shape. Exhaustive over the roster so a venue cannot be onboarded into a different
/// default.
#[test]
fn the_route_key_defaults_to_the_canonical_venue() {
    for v in Venue::ALL.into_iter().filter(|v| v.has_bridge()) {
        let e = engine(v.word(), RiskLimits::new());
        assert_eq!(
            e.route_key,
            AccountRef::sole_account_of(e.venue),
            "a freshly built {v} engine must be the single-account shape"
        );
        assert_eq!(e.route_key.word(), v.word());
    }
}

/// For EVERY roster venue, an engine whose route key is decorated still resolves its real
/// capability row (the tables key on `venue`). The negative half is load-bearing: the two fields
/// are NOT interchangeable, so moving a capability lookup onto the routing key reddens this.
#[test]
fn a_decorated_route_key_never_reaches_a_capability_table() {
    for v in Venue::ALL.into_iter().filter(|v| v.has_bridge()) {
        let e = engine_with_decorated_route_key(v, RiskLimits::new());
        assert_ne!(
            e.route_key,
            AccountRef::sole_account_of(e.venue),
            "precondition: this engine is the two-account shape"
        );

        assert_eq!(
            vike_venues::capabilities_for(e.venue),
            vike_venues::capabilities_for(v),
            "{v}: the canonical field must still resolve {v}'s real row"
        );
        assert_ne!(
            vike_venues::capabilities_for(e.venue),
            VenueCapabilities::UNSUPPORTED,
            "{v}: a roster venue's row is never UNSUPPORTED — preflight would reject every order"
        );
        assert_eq!(
            vike_venues::modify_semantics(e.venue),
            vike_venues::modify_semantics(v),
            "{v}: the modify convention must still be {v}'s"
        );
        assert_eq!(
            vike_venues::commission_schedule_for(e.venue.word()),
            vike_venues::commission_schedule_for(v.word()),
            "{v}: the commission schedule must still be {v}'s"
        );

        // …and the route key is NOT a capability key. Both tables must MISS on it, which is what
        // makes decorating `venue` instead of `route_key` the bug this split exists to prevent.
        assert_eq!(
            Venue::from_word(&e.route_key.word()),
            None,
            "{v}: no table can be asked with it"
        );
    }
}

/// THE SITE THAT LOOKS LIKE ROUTING AND IS NOT: `on_event`'s `Event::AccountState` arm drops a
/// frame whose `venue` is not this engine's, a filter applied AFTER `vike_core`'s `route_event`
/// chose the engine. It must read `venue`: `AccountState::venue` is minted by a venue adapter and
/// is always a canonical roster id, so comparing it against a route key would silently drop every
/// account frame of a decorated engine, authoritative balance included. Pinned from the decorated
/// shape, the only one where the two fields differ.
#[test]
fn a_decorated_route_key_still_folds_its_venues_account_state() {
    let mut e = engine_with_decorated_route_key(IN_PLACE, RiskLimits::new());
    assert_ne!(
        e.route_key,
        AccountRef::sole_account_of(e.venue),
        "precondition: this engine is the two-account shape"
    );
    let before = e.account.balance;

    let mut bus = EventBus::new();
    bus.publish(
        Event::AccountState(vike_model::events::AccountState {
            venue: IN_PLACE,
            balances: vec![(vike_model::Asset::USDT, 4_242.0)],
            timestamp: 1,
            route_key: None,
        }),
        &mut e,
    );

    assert_ne!(e.account.balance, before, "the account frame must have folded, not been dropped");
    assert_eq!(
        e.account.balance, 4_242.0,
        "an AccountState labelled with the CANONICAL venue belongs to this engine, whatever its \
         route key — comparing it against route_key would drop it and strand the balance"
    );
}

/// …and the SECOND filter on that arm, which IS about routing: a balance snapshot stamped with
/// another account's route key (`vike_tradehub_core::account_event_sender` stamps it) is refused, though it
/// carries this engine's canonical venue. The backstop for the case `vike_core`'s router cannot
/// serve: a key naming no mounted engine falls through to the venue lookup and lands on the DEFAULT
/// account, whose authoritative balance a labelled account's money would otherwise overwrite.
#[test]
fn an_account_state_addressed_to_another_account_is_refused() {
    let mut e = engine_with_decorated_route_key(IN_PLACE, RiskLimits::new());
    let before = e.account.balance;

    let mut bus = EventBus::new();
    let fold = bus.publish(
        Event::AccountState(vike_model::events::AccountState {
            venue: IN_PLACE,
            balances: vec![(vike_model::Asset::USDT, 9_999.0)],
            timestamp: 1,
            // a THIRD account of the same exchange — canonical venue, someone else's key
            route_key: Some(
                AccountRef::from_word(&format!("{IN_PLACE}#OTHER")).expect("an account key"),
            ),
        }),
        &mut e,
    );

    assert_eq!(
        fold,
        EventBusFold::Dropped,
        "a stamped frame for another account must not fold here"
    );
    assert_eq!(e.account.balance, before, "…and must leave this account's balance untouched");
}

/// The other half: a frame stamped with THIS engine's own key folds, so the filter above cannot
/// pass by dropping every stamped frame (which would strand a labelled account's balance forever).
#[test]
fn an_account_state_addressed_to_this_account_folds() {
    let mut e = engine_with_decorated_route_key(IN_PLACE, RiskLimits::new());
    let own_key = e.route_key;

    let mut bus = EventBus::new();
    let fold = bus.publish(
        Event::AccountState(vike_model::events::AccountState {
            venue: IN_PLACE,
            balances: vec![(vike_model::Asset::USDT, 4_242.0)],
            timestamp: 1,
            route_key: Some(own_key),
        }),
        &mut e,
    );

    assert_eq!(fold, EventBusFold::Applied);
    assert_eq!(e.account.balance, 4_242.0);
}

/// THE MONEY SITE, END TO END: `Engine::modify_order` falls back to
/// `vike_venues::modify_semantics(&self.venue)` when the client declines, deciding whether executed
/// lots are netted out of the gate's projection. Measured as a DIFFERENCE through the real gate:
///
/// * a decorated engine must admit EXACTLY what an undecorated one admits — the split changed
///   nothing; and
/// * that must be `EXECUTED` MORE than an engine whose venue genuinely resolves `Unknown`, which is
///   what proves the measurement can tell the two conventions apart at all.
///
/// Flip that fallback to `self.route_key` and the first assertion fails by exactly `EXECUTED`.
#[test]
fn a_decorated_route_key_does_not_change_the_modify_arithmetic() {
    let plain = exposure_boundary(|| engine(IN_PLACE.word(), capped()), IN_PLACE.word());
    let decorated =
        exposure_boundary(|| engine_with_decorated_route_key(IN_PLACE, capped()), IN_PLACE.word());

    // The control: `sim` has no bridge, so it resolves `Unknown`, and it is NOT derived from the
    // fields under test, so this stays a real measurement even if the split is mutated.
    let unknown = exposure_boundary(|| engine(Venue::Sim.word(), capped()), Venue::Sim.word());
    assert_eq!(
        vike_venues::modify_semantics(Venue::Sim),
        ModifySemantics::Unknown,
        "precondition: the control venue must resolve Unknown"
    );

    assert!(unknown > 0.0, "the control must admit SOME modify, or nothing is measured");
    assert_eq!(
        plain - unknown,
        EXECUTED,
        "precondition: the probe must be able to SEE the convention — an InPlaceTotal venue admits \
         exactly the executed qty more than an Unknown one (plain {plain}, unknown {unknown})"
    );
    assert_eq!(
        decorated,
        plain,
        "a decorated route key must not move the modify boundary: the convention is keyed on the \
         CANONICAL venue. decorated {decorated} vs plain {plain} — a gap of {} says the fallback \
         is reading route_key",
        plain - decorated
    );
}

/// `new` builds a simulated book, so its tier is PAPER. Only the mount sets the tier (the Trade
/// window design, §4.3).
#[test]
fn a_new_engine_says_paper() {
    let mut e = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Binance, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    assert_eq!(e.tier, vike_model::AccountTier::Paper);
}
