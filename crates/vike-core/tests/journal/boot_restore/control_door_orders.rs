//! Control-door orders across a restart: back in the book, a modify keeping its lifetime, an adopted order no known GTC.

use super::*;
use vike_order_sessions::OrderSessions;

/// The venue's open-order row for `req`, acknowledged as `v-<order client id>` and not filled.
fn venue_row(req: &OrderRequest) -> OrderStatusReport {
    OrderStatusReport {
        venue: req.venue,
        symbol: req.symbol,
        venue_order_id: format!(
            "v-{}",
            vike_order_sessions::test_support::name(req.order_client_id)
        )
        .into(),
        order_client_id: Some(req.order_client_id),
        side: req.side,
        order_type: OrderType::Limit,
        qty: req.qty,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// One successful reconcile pass of `venue`'s account `route_key` (`None`: its default account) that
/// lists `orders`, under the default `quarantine`, from a client that claims no trigger listing.
fn pass_listing(venue: &str, route_key: Option<&str>, orders: Vec<OrderStatusReport>) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        admitted_symbols: None,
        lists_trigger_orders: false,
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        since: 0,
        orders,
        fills: Vec::new(),
        positions: Vec::new(),
        policy: ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: route_key.map(vike_execution::testing::account_key),
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// **A CONTROL-DOOR ORDER RESTING ON TWO ENGINES IS BACK IN THE BOOK AFTER A CLEAN RESTART** (the CI box
/// v0.1.99, 2026-11-01: four limits placed through the door on okx and `bybit#DEMO` came back as held
/// `UnknownOrder` rows, and the startup line read `resting orders 0`). Run 1: two `demo` accounts, the
/// default `sim` and the labelled `sim2#DEMO`, one limit placed through the door on each and
/// acknowledged by the venue, a clean stop (nothing cancelled). The restore names both; run 2's first
/// pass per account lists each order, and the book holds it again as ours (its order client id, venue id, price,
/// size and filled size) with nothing held for it.
#[test]
fn a_control_door_order_resting_on_two_engines_is_back_in_the_book_after_a_clean_restart() {
    door_orders_come_back_as_ours(AccountTier::Demo, "DEMO");
}

/// **…and on two `live` books** (decision 0192 verdict 6, amended by the owner's "yes" of 2026-11-01
/// to "the same for live accounts"): the default `sim` and the labelled `sim2#LIVE`, both at `live`.
#[test]
fn a_control_door_order_resting_on_two_live_engines_is_back_in_the_book_after_a_clean_restart() {
    door_orders_come_back_as_ours(AccountTier::Live, "LIVE");
}

/// The scenario of the two tests above, with both engines at `tier` and the labelled one `sim2#<label>`.
fn door_orders_come_back_as_ours(tier: AccountTier, label: &str) {
    let dir = Scratch::reserved(&format!("boot-restore-door-orders-{label}"));
    let tmp = Scratch::created(&format!("boot-restore-door-orders-{label}-tmp"));
    let labelled_key = format!("user#{label}");
    let config = |journal: Option<JournalConfig>| CoreConfig {
        seed_cash: 10_000.0,
        clock: counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        restore_venue_gate: |_| true,
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let engines = || {
        let mut primary = sim_engine();
        primary.set_tier(tier);
        let mut labelled =
            engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
        labelled.route_key = vike_execution::testing::account_key(&labelled_key);
        labelled.set_tier(tier);
        (primary, vec![(10_000.0, labelled)])
    };
    let door_orders = [
        sim_limit("door-sim", 1, 1.0, 100.0),
        OrderRequest {
            venue: vike_model::Venue::User,
            symbol: "ETHUSDT".into(),
            account: Some(AccountLabel::parse(label).unwrap()),
            ..sim_limit("door-sim2", -1, 2.0, 50.0)
        },
    ];

    // ---- run 1: each order through the door, acknowledged, then a clean stop.
    let (primary, extras) = engines();
    let handle = spawn_core_multi(primary, extras, config(Some(journal_at(&dir, 1 << 20, 1_000))));
    let events = handle.event_sender();
    for req in &door_orders {
        let order_client_id = req.order_client_id;
        handle.send_command(Command::Order(OrderIntent::Submit(Box::new(req.clone()))));
        events
            .blocking_send(Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp: 1 }))
            .unwrap();
        events
            .blocking_send(Event::OrderAccepted(OrderAccepted {
                order_client_id,
                venue_order_id: Some(
                    format!("v-{}", vike_order_sessions::test_support::name(order_client_id))
                        .into(),
                ),
                timestamp: 1,
            }))
            .unwrap();
    }
    let resting = |s: &CoreSnapshot, order_client_id: &str| {
        let key = vike_order_sessions::test_support::key(order_client_id);
        s.orders.iter().any(|o| o.order_client_id == key && o.status == OrderStatus::Accepted)
    };
    wait_for(&handle, "both door orders resting", |s| {
        door_orders.iter().all(|r| {
            resting(s, vike_order_sessions::test_support::name(r.order_client_id).as_str())
        })
    });
    handle.shutdown_and_join();

    // ---- the boot restore: both are candidates.
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let mut candidates: Vec<_> =
        restore.journal_orders().iter().map(|o| restore.render(o.order_client_id)).collect();
    candidates.sort_unstable();
    assert_eq!(candidates, ["door-sim", "door-sim2"], "{:?}", restore.journal_orders());
    let line = restore.startup_note();
    assert!(
        matches!(
            line,
            Some(NoteCoreJournalRestore::StartedCounted {
                counts: NoteCoreJournalCounts::Plain { orders: 2, .. },
                ..
            })
        ),
        "{line:?}"
    );

    // ---- run 2: each account's first pass lists its order.
    let mut config2 = config(None);
    restore.apply_to(&mut config2);
    let (primary, extras) = engines();
    let handle = spawn_core_multi(primary, extras, config2);
    let cell = handle.snapshot_cell();
    handle.send_command(pass_listing("sim", None, vec![venue_row(&door_orders[0])]));
    handle.send_command(pass_listing(
        "user",
        Some(&labelled_key),
        vec![venue_row(&door_orders[1])],
    ));
    handle.shutdown_and_join();

    let snap = cell.load_full();
    for req in &door_orders {
        let order_client_id = vike_order_sessions::test_support::name(req.order_client_id);
        let o = snap.orders.iter().find(|o| o.order_client_id == req.order_client_id);
        let o =
            o.unwrap_or_else(|| panic!("{order_client_id} is back in the book: {:?}", snap.orders));
        assert_eq!(o.status, OrderStatus::Accepted, "{order_client_id}");
        assert_eq!(
            (o.venue, o.side, o.qty),
            (vike_model::Named::Known(req.venue), req.side, req.qty)
        );
        assert_eq!(
            o.price, req.price,
            "{order_client_id}: the journal's price, which no report carries"
        );
        assert_eq!(o.venue_order_id, Some(format!("v-{order_client_id}").into()));
        assert_eq!(o.filled_qty, 0.0, "{order_client_id}");
    }
    assert!(
        snap.reconcile.alerts.is_empty(),
        "nothing held for our own orders: {:?}",
        snap.reconcile.alerts
    );
}

/// The whole resting order a venue client was handed for each modify: where a venue whose modify sends the
/// order's lifetime again reads it from.
#[derive(Clone, Default)]
struct ModifySpy(Arc<std::sync::Mutex<Vec<OrderRequest>>>);

impl ExecutionClient for ModifySpy {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _: Option<f64>,
        _: Option<f64>,
    ) -> Result<(), &'static str> {
        self.0.lock().unwrap().push(order.clone());
        Ok(())
    }
}

/// **A MODIFY AFTER A RESTART KEEPS THE LIFETIME THE ORDER RESTED WITH, ON EVERY VENUE THE RESTORE IS OPEN FOR.**
/// A venue report carries no lifetime, so an adopted order used to come back `gtc` with no expiry, and OANDA's
/// replace, IBKR's re-placing, Hyperliquid's modify and Binance spot's cancel-replace send what the registry says:
/// a good-for-day order became good-till-cancelled and a post-only one could take. Run 1 rests one order per
/// lifetime the venue maps through the door and stops; run 2 (the real table's gate, the journal's restore) adopts
/// each at the first pass and modifies it. The client must be handed the lifetime it rested with.
#[test]
fn a_modify_after_a_restart_keeps_the_lifetime_the_order_rested_with() {
    use vike_model::TimeInForce::{Day, Gtd, PostOnly};
    use vike_venues::venue_modify_mode::{ModifyKind, ModifyMode, modify_mode};
    use vike_venues::venue_restore::restores_orders;
    use vike_venues::venue_time_in_force::{TimeInForceOutcome, venue_time_in_force};

    let far = 4_102_444_800_000; // 2100-01-01
    // A venue that refuses every modify of a limit (alpaca) sends no modify, so it has no lifetime to keep here.
    for venue in vike_model::VENUES.iter().copied().filter(|v| {
        let venue = vike_model::Venue::from_word(v).unwrap();
        restores_orders(venue) && modify_mode(venue, ModifyKind::Limit) != ModifyMode::Refused
    }) {
        let dir = Scratch::reserved(&format!("boot-restore-lifetime-{venue}"));
        let tmp = Scratch::created(&format!("boot-restore-lifetime-{venue}-tmp"));
        let config = |journal: Option<JournalConfig>| CoreConfig {
            seed_cash: 10_000.0,
            clock: counter_clock(),
            order_client_id_session: Some(("cafef00d".into(), 0)),
            journal_fence_waits_out_stalls: true,
            journal,
            ..CoreConfig::default()
        };
        let engine = |spy: ModifySpy| {
            let mut e = engine_on(
                vike_model::Venue::from_word(venue).expect("a venue word"),
                "BTCUSDT",
                spy,
            );
            e.set_tier(AccountTier::Demo);
            e
        };
        let orders: Vec<OrderRequest> = [(Day, None), (Gtd, Some(far)), (PostOnly, None)]
            .into_iter()
            .filter(|(tif, _)| {
                matches!(
                    venue_time_in_force(
                        vike_model::Venue::from_word(venue).expect("a venue word"),
                        *tif
                    ),
                    TimeInForceOutcome::Mapped(_)
                )
            })
            .map(|(tif, expiry)| OrderRequest {
                venue: vike_model::Venue::from_word(venue).expect("a venue word"),
                time_in_force: tif,
                gtd_expiry: expiry,
                ..sim_limit(&format!("door-{tif:?}"), 1, 1.0, 100.0)
            })
            .collect();

        let run1 = ModifySpy::default();
        let journal = Some(journal_at(&dir, 1 << 20, 1_000));
        let handle = spawn_core_multi(engine(run1), Vec::new(), config(journal));
        let events = handle.event_sender();
        for req in &orders {
            let order_client_id = req.order_client_id;
            handle.send_command(Command::Order(OrderIntent::Submit(Box::new(req.clone()))));
            events
                .blocking_send(Event::OrderSubmitted(OrderSubmitted {
                    order_client_id,
                    timestamp: 1,
                }))
                .unwrap();
            events
                .blocking_send(Event::OrderAccepted(OrderAccepted {
                    order_client_id,
                    venue_order_id: Some(
                        format!("v-{}", vike_order_sessions::test_support::name(order_client_id))
                            .into(),
                    ),
                    timestamp: 1,
                }))
                .unwrap();
        }
        wait_for(&handle, "every order resting", |s| {
            orders.iter().all(|r| {
                s.orders.iter().any(|o| {
                    o.order_client_id == r.order_client_id && o.status == OrderStatus::Accepted
                })
            })
        });
        handle.shutdown_and_join();

        let restore = restore_for_boot::<OrderSessions>(
            Some(&journal_at(&dir, 1 << 20, 1_000)),
            &tmp,
            42,
            &[],
        )
        .expect("readable");
        let mut config2 = config(None);
        restore.apply_to(&mut config2);
        let spy = ModifySpy::default();
        let handle = spawn_core_multi(engine(spy.clone()), Vec::new(), config2);
        let rows = orders.iter().map(venue_row).collect();
        handle.send_command(pass_listing(venue, None, rows));
        for req in &orders {
            handle.send_command(Command::Order(OrderIntent::Modify {
                order_client_id: req.order_client_id,
                new_qty: None,
                new_price: Some(99.0),
                new_trigger_price: None,
            }));
        }
        handle.shutdown_and_join();

        let sent = spy.0.lock().unwrap();
        assert_eq!(sent.len(), orders.len(), "{venue}: each modify reached the client: {sent:?}");
        for (req, modified) in orders.iter().zip(sent.iter()) {
            assert_eq!(modified.order_client_id, req.order_client_id, "{venue}");
            assert_eq!(modified.time_in_force, req.time_in_force, "{venue}: {modified:?}");
            assert_eq!(modified.gtd_expiry, req.gtd_expiry, "{venue}: {modified:?}");
        }
    }
}

/// **AN ORDER THE PREVIOUS RELEASE ADOPTED IS NOT A KNOWN GTC.** That release rebuilt a resting order from a venue
/// report, journaled the type's default lifetime and had no flag to say it did not know, so a maker order came back
/// reading as one that may take. A real journal of that shape: the adopted order states no lifetime and its modify is
/// refused, while the order the same journal shows the node placing keeps its own and is sent.
#[test]
fn an_order_the_previous_release_adopted_is_not_read_as_a_known_gtc() {
    use vike_model::TimeInForce::PostOnly;

    let venue = "hyperliquid";
    let typed = vike_model::Venue::Hyperliquid;
    let dir = Scratch::reserved("boot-restore-old-adopted");
    let tmp = Scratch::created("boot-restore-old-adopted-tmp");
    let placed = OrderRequest {
        venue: typed,
        time_in_force: PostOnly,
        ..sim_limit("placed", 1, 1.0, 100.0)
    };
    let adopted = OrderRequest { venue: typed, ..sim_limit("adopted", 1, 1.0, 100.0) };

    let mut previous = engine_on(
        vike_model::Venue::from_word(venue).expect("a venue word"),
        "BTCUSDT",
        RecordingClient::<OrderSessions>::default(),
    );
    previous.set_tier(AccountTier::Demo);
    previous.reregister_orders(&[venue_row(&adopted)]);
    previous.registry.get_mut(&key("adopted")).unwrap().lifetime_unknown = false;
    let mut minted = vike_model::OrderRecord::new(placed.clone());
    minted.status = OrderStatus::Accepted;
    minted.created_ms = Some(1);
    previous.registry.insert(key("placed"), minted);
    let engines = vec![previous.snapshot_state()];
    let bytes =
        vike_order_sessions::test_support::in_table(|| serde_json::to_string(&engines)).unwrap();
    assert!(!bytes.contains("lifetime_unknown"), "the shape v0.1.100 wrote: {bytes}");
    let mut journal = Journal::open(&dir, small_file()).unwrap();
    journal.share_order_sessions(vike_order_sessions::test_support::table());
    let hash = vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines));
    journal
        .append_snap(1_000, &engines, "cafef00d", 0, 0, JournalSnapshotParts::default(), hash)
        .unwrap();
    drop(journal);

    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&dir, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    let of = |order_client_id: &str| {
        let found = restore
            .journal_orders()
            .iter()
            .find(|o| restore.render(o.order_client_id) == order_client_id);
        found
            .unwrap_or_else(|| panic!("{order_client_id}: {:?}", restore.journal_orders()))
            .time_in_force
    };
    assert_eq!(of("adopted"), None, "the journal's GTC is the type's default");
    assert_eq!(of("placed"), Some(PostOnly));

    let spy = ModifySpy::default();
    let mut engine = engine_on(
        vike_model::Venue::from_word(venue).expect("a venue word"),
        "BTCUSDT",
        spy.clone(),
    );
    engine.set_tier(AccountTier::Demo);
    let mut config =
        CoreConfig { seed_cash: 10_000.0, clock: counter_clock(), ..Default::default() };
    restore.apply_to(&mut config);
    let handle = spawn_core_multi(engine, Vec::new(), config);
    handle.send_command(pass_listing(venue, None, vec![venue_row(&placed), venue_row(&adopted)]));
    for order_client_id in ["adopted", "placed"] {
        handle.send_command(Command::Order(OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(order_client_id),
            new_qty: None,
            new_price: Some(99.0),
            new_trigger_price: None,
        }));
    }
    handle.shutdown_and_join();

    let sent = spy.0.lock().unwrap();
    assert_eq!(sent.len(), 1, "the adopted order's modify is refused: {sent:?}");
    assert_eq!(sent[0].order_client_id, key("placed"));
    assert_eq!(sent[0].time_in_force, PostOnly, "{sent:?}");
}
