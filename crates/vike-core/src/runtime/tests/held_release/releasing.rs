//! Which release goes to the venue, the order due releases go out in, the replay core and a strategy's verb.

use super::*;
use vike_order_sessions::OrderSessions;

/// **A venue that holds a TIME release itself takes it at accept; a price condition never goes there**
/// (decision 0267's 2.6, the owner's answer A, and the coordinator's ruling that it is decided per
/// ENGINE). On a row listing the attribute word `release` (IB's `goodAfterTime`, opened behind its
/// smoke), a time-only release goes to the venue only from an engine whose backend says it holds one (a
/// socket-shaped engine, `native_time_release`); a Client Portal-shaped one, which shares ibkr's row,
/// keeps the core's hold. A condition on the order's own venue or on another one is always the core's.
/// ibkr's row lists the word (its paper smoke, green 2026-11-09), so its time release goes to the venue
/// from a native engine and stays the core's from the other, and the fact rides the engine's snapshot so a
/// replay core decides alike.
#[test]
fn only_a_time_release_from_a_native_engine_on_a_row_with_the_word_goes_to_the_venue() {
    use crate::runtime::cold::held_release::venue_holds_release;
    use vike_venues::venue_caps::IBKR;
    let row = vike_venues::VenueCapabilities {
        order_attributes: vike_venues::OrderAttributeSet::of(&[
            vike_venues::OrderAttribute::Release,
        ]),
        ..IBKR
    };
    let own = OrderReleasePrice {
        symbol: SYM.into(),
        level: 90.0,
        side: OrderReleasePriceSide::Below,
        venue: None,
    };
    let other = OrderReleasePrice { venue: Some(vike_model::Venue::Binance), ..own };
    let time = limit("ibkr", at(5_000));
    assert!(venue_holds_release(&row, true, &time), "a socket-shaped engine: the venue's");
    assert!(!venue_holds_release(&row, false, &time), "a Client Portal-shaped engine: the core's");
    for price in [own, other] {
        let req = limit("ibkr", Some(OrderRelease { at: 5_000, price: Some(price) }));
        assert!(!venue_holds_release(&row, true, &req), "{price:?}: always the core's");
    }
    assert!(!venue_holds_release(&row, true, &limit("ibkr", None)), "no release: nothing to hold");
    assert!(venue_holds_release(&IBKR, true, &time), "ibkr's row lists `release`");

    let mut hashes = Vec::new();
    for native in [false, true] {
        let mut c = core_on(Venue::Ibkr, None);
        c.hot.engine.set_native_time_release(native);
        // the fact alone, before an order makes the two cores' states differ
        let snap = c.hot.engine.snapshot_state();
        let order_client_id = submit(&mut c, limit("ibkr", at(5_000)));
        let held = c.held_release_number(&order_client_id).is_some();
        assert_eq!(held, !native, "{native}: held off a native engine");
        let sent = c.hot.engine.client.submissions.len();
        assert_eq!(sent, usize::from(native), "{native}: sent from a native one");
        assert_eq!(snap.native_time_release, native, "the fact rides the snapshot");
        let back = vike_execution::Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(back.native_time_release(), native, "and a replay core reads it back");
        // a boot restore onto the engine the mount built keeps the mount's word, whatever was journaled
        let mut mounted = engine_on(Venue::Ibkr, SYM, RecordingClient::<OrderSessions>::default());
        mounted.set_native_time_release(!native);
        mounted.restore_runtime_state(&snap);
        assert_eq!(mounted.native_time_release(), !native, "the mount's word, not the journal's");
        hashes.push(vike_order_sessions::test_support::in_table(|| {
            vike_execution::state_hash(&[snap])
        }));
    }
    assert_eq!(hashes[0], hashes[1], "configuration, not hashed (as the tier is)");
}

/// **Releases that fell due together go out in release-time order, and an expiry that passed wins**: the
/// restart shape (`CoreConfig::held_releases`, the journal's held orders, whose times passed while the node
/// was down). Held `late` before `early`, released `early` first; the `gtd` order whose expiry also passed
/// is refused as EXPIRED, never sent.
#[test]
fn due_releases_go_out_in_release_time_order_and_a_passed_expiry_wins() {
    let held =
        |order_client_id: &str, t: i64, expiry: Option<i64>| vike_journal::OrderHeldRelease {
            route_key: vike_execution::testing::account_key("deribit"),
            request: OrderRequest {
                order_client_id: key(order_client_id),
                time_in_force: if expiry.is_some() { TimeInForce::Gtd } else { TimeInForce::Gtc },
                gtd_expiry: expiry,
                ..limit("deribit", at(t))
            },
        };
    let config = CoreConfig {
        held_releases: vec![
            held("late", 3_000, None),
            held("early", 2_000, None),
            held("gone", 1_000, Some(1_500)),
        ],
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    assert_eq!(c.cold.held_releases.len(), 3, "held again at assembly");
    let restored =
        crate::runtime::test_support::said_note(&c, NoteCoreHeldReleaseId::Restored.word());
    assert_eq!(restored.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(restored[0].params().first(), Some(&vike_errors::ParamValue::Uint(3)), "3 order(s)");

    c.drive_due_timers(10_000); // the first boundary after the boot: all three are due
    let sent: Vec<String> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect();
    assert_eq!(sent, vec!["early", "late"], "release-time order, the expired one not sent");
    let gone =
        c.hot.engine.registry.get(&key("gone")).expect("the expired order is registered terminal");
    assert_eq!(gone.status, OrderStatus::Rejected);
    let expired = crate::runtime::test_support::word_id(
        crate::runtime::refusals::RefusalCoreOrderId::ExpiredBeforeRelease.word(),
    );
    let rejected = rejections(&mut c);
    assert_eq!(
        rejected
            .iter()
            .filter(|r| r.id == expired
                && r.params().first() == Some(&vike_errors::ParamValue::Int(1500)))
            .count(),
        1,
        "EXPIRED_BEFORE_RELEASE: gtd_expiry=1500: {rejected:?}"
    );
    assert!(c.cold.held_releases.is_empty());
}

/// **The replay core runs no release timer** (`CoreConfig::release_timer` false): it holds the order, arms
/// nothing, and so reads no extra clock stamp; its releases are the journaled `OrderOn` records.
#[test]
fn the_replay_core_holds_without_a_timer() {
    let config = CoreConfig { release_timer: false, ..CoreConfig::default() };
    let mut c = core_of(
        engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    let order_client_id = submit(&mut c, limit("deribit", at(5_000)));
    assert!(c.held_release_number(&order_client_id).is_some());
    assert!(c.cold.timers.is_empty(), "no timer on the replay core");
    // The journaled release, as the replay core re-applies it: the request with its release taken off.
    let mut released = c.held_release_named(&order_client_id).expect("held").request.clone();
    released.release = None;
    c.apply_routed_order(vike_execution::RoutedOrder {
        route_key: vike_execution::RoutedOrderRoute::Account(
            vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Deribit),
        ),
        intent: OrderIntent::Submit(Box::new(released)),
    });
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    assert!(c.cold.held_releases.is_empty());
}

/// A trigger price stated on a modify of a resting order of a NON-trigger kind is refused in words (it has
/// no trigger), and the order keeps its terms: the routed `Modify` arm reads `new_trigger_price` now.
#[test]
fn a_trigger_move_on_a_resting_limit_is_refused_in_words() {
    let mut c = core_on(Venue::Deribit, None);
    let order_client_id = submit(&mut c, limit("deribit", None));
    // resting at the venue: only a modifiable order takes a modify at all
    for event in [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 1,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some("v-1".into()),
            timestamp: 1,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(order_client_id.as_str()),
            new_qty: None,
            new_price: None,
            new_trigger_price: Some(99.0),
        },
        NOW,
    );
    assert_eq!(
        c.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status,
        OrderStatus::Accepted,
        "resting"
    );
    let refused = c
        .hot
        .engine
        .rejection(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .map(vike_errors::KeptError::code);
    assert!(
        vike_execution::testing::said(refused.as_ref(), "").contains("has no trigger to move"),
        "the engine's refusal words (`TRIGGER_MODIFY_NO_TRIGGER_REASON`): {refused:?} {:?}",
        c.hot.recent
    );
    assert!(c.hot.engine.client.modifies.is_empty(), "nothing sent");
}

/// Calls `submit_limit_at` once on its first feed-status call and records what it hears.
struct HoldsOne {
    release: OrderRelease,
    heard: Arc<Mutex<Vec<OrderEvent>>>,
}

impl Strategy<LiveBroker<'_>> for HoldsOne {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_limit_at(
            vike_model::SymbolId::OWN,
            1,
            1.0,
            100.0,
            TimeInForce::Gtc,
            None,
            self.release,
        );
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(*event);
    }
}

/// **The strategy verb.** `LiveBrokerState::submit_limit_at` buffers a release the drain carries into the
/// request (held, owned by the mount); a release not after the drain's `now` is refused (`Denied`, recorded). The
/// verb is inherent and mints no id, so the mount hears no order event of either (decision 0313).
#[test]
fn a_strategy_holds_through_its_verb_and_a_past_release_is_denied() {
    for (release_at, held) in [(FAR, true), (0, false)] {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mount = Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: Some("hr".to_string()),
            underlying_symbol: None,
            venue: vike_model::Venue::Deribit,
            symbol: SYM.into(),
            interval: "1m".into(),
            strategy: Box::new(HoldsOne {
                release: OrderRelease { at: release_at, price: None },
                heard: Arc::clone(&heard),
            })
            .into(),
        };
        let mut c = core_of(
            engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            CoreConfig { strategy: Some(mount), ..CoreConfig::default() },
        );
        c.hot.engine.collect_applied_fills = true;
        c.drive_strategy_feed_status(
            vike_model::Venue::Deribit,
            SYM.into(),
            FeedStatus::Disconnected,
        );
        c.dispatch_applied_fills();
        assert!(c.hot.engine.client.submissions.is_empty(), "{release_at}");
        assert_eq!(c.cold.held_releases.len(), usize::from(held), "{release_at}");
        if held {
            let order_client_id =
                c.cold.held_releases.values().next().unwrap().request.order_client_id;
            assert_eq!(
                c.mount_of_name(&vike_order_sessions::test_support::name(order_client_id)),
                Some(0),
                "the mount's order"
            );
            // A cancel ends it, never a silent drop: registered, ended `Canceled`.
            c.apply_intent(OrderIntent::Cancel(order_client_id), NOW);
            c.dispatch_applied_fills();
            assert!(c.cold.held_releases.is_empty(), "the hold ended");
            let status = c.hot.engine.registry.get(&order_client_id).map(|o| o.status);
            assert_eq!(status, Some(OrderStatus::Canceled), "ended Canceled");
        } else {
            let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
            assert!(
                matches!(listed, [d] if vike_execution::testing::said(d.event.error.map(vike_errors::NestedError::written).as_ref(), "")
                    .contains("not in the future")),
                "{listed:?}"
            );
        }
        let heard = heard.lock().unwrap();
        assert!(
            heard.is_empty(),
            "{release_at}: an order with no id is heard by no order event: {heard:?}"
        );
    }
}

/// **A held order is judged against the open-position limit when it is sent** (RISK-10, spec rows 4 and 12):
/// accepted and held while a slot was free, or handed back by a restart's held table, it is judged at its release
/// against the account as it is then. Another symbol holds the only slot by then, so it is refused
/// `over-open-positions`, never sent, and its hold ends with the refusal listed: never dropped silently.
#[test]
fn a_held_order_is_judged_against_the_open_position_limit_when_it_is_sent() {
    for restored in [false, true] {
        let held = vike_journal::OrderHeldRelease {
            route_key: vike_execution::testing::account_key("deribit"),
            request: OrderRequest { order_client_id: key("held-1"), ..limit("deribit", at(5_000)) },
        };
        let held_releases = if restored { vec![held] } else { Vec::new() };
        let config = CoreConfig { held_releases, ..CoreConfig::default() };
        let mut c = core_of(
            engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            config,
        );
        c.hot.engine.set_extra_symbols(vec!["Y".into()]);
        c.hot.engine.gate.limits.open_positions_max = Some(1);
        if !restored {
            let order_client_id = submit(&mut c, limit("deribit", at(5_000)));
            assert!(c.held_release_number(&order_client_id).is_some(), "held while a slot is free");
        }
        c.hot.engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(Venue::Deribit, "Y"),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
        );
        c.drive_due_timers(10_000);
        assert!(c.hot.engine.client.submissions.is_empty(), "{restored}: {:?}", c.hot.recent);
        assert!(c.cold.held_releases.is_empty(), "{restored}: the hold ends");
        let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
        let denial = listed.last().and_then(|d| d.event.denial);
        assert_eq!(
            denial,
            Some(vike_model::RefusalOrderDenial::OverOpenPositions),
            "{restored}: {listed:?}"
        );
    }
}
