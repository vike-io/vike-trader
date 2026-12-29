//! A missing input is refused by name, a stale one holds opening orders, and a restart reads every input again.

use super::*;

/// **An input the datahub cannot serve refuses the mount BY NAME, at both doors**: at spawn the slot is
/// tombstoned beside a mount that keeps running, at run time no slot is made. The note names each input and
/// why; a core handed no opener refuses the same way.
#[test]
fn a_missing_input_is_refused_by_name_at_both_doors() {
    let (seen, orders, asked) = (Seen::default(), Arc::default(), Arc::default());
    let missing = ["binance:SOLUSDT:4h", "sim:ETHUSDT:1h"];
    let factory_seen = Arc::clone(&seen);
    let factory_orders = Arc::clone(&orders);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(reader(&missing, &seen, &orders)), "reads")),
        extra_mounts: vec![mount(Box::new(reader(&[HIGHER], &seen, &orders)), "healthy")],
        input_opener: Some(opener(&asked, stored_higher())),
        strategy_factory: Some(Box::new(move |_: &MountSpec| {
            Ok((
                Box::new(reader(&missing, &factory_seen, &factory_orders))
                    as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                None,
            ))
        })),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_none(), "the spawn door tombstones it");
    assert!(core.hot.mounts[1].is_some(), "the mount beside it keeps running");
    let why = mount_refusals(&core, "reads");
    assert_eq!(
        why.iter().map(|c| c.id).collect::<Vec<_>>(),
        [reason(RefusalCoreMountId::InputsMissing)],
        "recent: {:?}",
        core.hot.recent
    );
    let missing = param(&why[0], "missing");
    assert!(
        missing.contains("`binance:SOLUSDT:4h`: the datahub holds no series named"),
        "{missing}"
    );
    assert!(
        missing.contains("`sim:ETHUSDT:1h`: the datahub holds no bar of it up to now"),
        "{missing}"
    );

    core.dispatch(mount_command(spec("rt-reads")));
    assert_eq!(core.hot.mounts.len(), 2, "the runtime door makes no slot");
    assert_eq!(refused_ids(&core, "rt_reads"), [reason(RefusalCoreMountId::InputsMissing)]);

    let (bare_seen, bare_orders) = (Arc::clone(&seen), Arc::clone(&orders));
    let mut bare = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(reader(&[LANE], &seen, &orders)), "bare")),
        strategy_factory: Some(Box::new(move |_: &MountSpec| {
            Ok((
                Box::new(reader(&[LANE], &bare_seen, &bare_orders))
                    as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                None,
            ))
        })),
        ..CoreConfig::default()
    });
    assert!(bare.hot.mounts[0].is_none());
    let no_opener = RefusalCoreMount::NoInputOpener {
        names: vike_errors::List::of([crate::NoteCoreItem::Named {
            name: "user-mine:binance:USDT-USD:1d".into(),
        }]),
    };
    assert_eq!(
        mount_refusals(&bare, "bare"),
        [no_opener.error_code()],
        "recent: {:?}",
        bare.hot.recent
    );
    bare.dispatch(mount_command(spec("rt-bare")));
    assert_eq!(
        mount_refusals(&bare, "rt_bare"),
        [no_opener.error_code()],
        "recent: {:?}",
        bare.hot.recent
    );
}

/// **A stale input holds OPENING orders and never a reduce**: once the 4h input's newest bar closed more than
/// two of its bars before the decision, a buy is refused by name and reaches no venue while a covered sell
/// does; the stretch is said once, and once again when a fresh bar ends it.
#[test]
fn a_stale_input_holds_opening_orders_and_passes_a_reduce() {
    let Rig { mut core, orders, denied, .. } = rig(stored_higher());
    // Fresh at 08:00 (the newest 4h bar closes then): the buy reaches the venue and fills.
    orders.lock().unwrap().push((1, 2.0));
    close(&mut core, own_key(), bar(7 * H, 100.0));
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "a fresh input holds nothing");
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), 1, 2.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    // At 17:00 the newest bar closed nine hours ago, more than two 4h bars: the buy is held, the sell passes.
    orders.lock().unwrap().extend([(1, 1.0), (-1, 1.0)]);
    close(&mut core, own_key(), bar(16 * H, 101.0));
    core.dispatch_applied_fills();
    let sent = &core.hot.engine.client.submissions;
    assert_eq!(sent.len(), 2, "only the reduce reached the venue: {sent:?}");
    assert_eq!(sent[1].side, -1);
    assert_eq!(said_input(&core, NoteCoreDataId::InputStale.word(), "reads", HIGHER), 1);
    let held = denied.lock().unwrap().clone();
    assert_eq!(held, ["input-stale"], "the held buy is refused, and heard by its strategy");
    let held = listed(&core);
    assert!(held[0].starts_with("input-stale: the input `sim:BTCUSDT:4h`"), "{held:?}");

    // Still stale an hour later: held again, said no more.
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(17 * H, 102.0));
    assert_eq!(core.hot.engine.client.submissions.len(), 2);
    assert_eq!(said_notes(&core, &INPUT_STALE_NOTES).len(), 1, "said once a stretch");

    // A fresh 4h bar (opened at 12:00, closing at 16:00) ends the stretch: said once, the buy goes.
    close(&mut core, higher_key(), bar(3 * H4, 40.0));
    orders.lock().unwrap().push((1, 1.0));
    close(&mut core, own_key(), bar(18 * H, 103.0));
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        3,
        "fresh again, the buy reaches the venue"
    );
    assert_eq!(said_input(&core, NoteCoreDataId::InputFresh.word(), "reads", HIGHER), 1);
}

/// **A close of the whole position is no opening order although the book holds a fill's float dust** (the owner's
/// ruling of 2026-12-22): long `0.3 - 0.1` on a 0.1 lot, a sell of 0.2 is the gate's covered reduce of the position on
/// its lot, so a stale input never holds it; with no lot it is past the position, and past the lot it opens. The
/// position is the mount's share, the account's the same.
#[test]
fn a_close_of_a_dusty_position_on_its_lot_is_no_opening_order() {
    let Rig { mut core, .. } = rig(stored_higher());
    let (sim, btc) = (vike_model::Venue::Sim, vike_marketdata::Symbol::from("BTCUSDT"));
    core.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(sim, "BTCUSDT"), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry {
            size: 0.3 - 0.1,
            average_price: 100.0,
            ..Default::default()
        },
    );
    let share = &mut core.hot.mount_attribution[0];
    (share.size, share.average_price) = (0.3 - 0.1, 100.0);
    assert!(core.opens_on_mount(0, sim, btc, -1, 0.2), "PREMISE: no lot, 0.2 is past the dust");
    core.hot.engine.gate.limits.lot_size = Some(0.1);
    assert!(!core.opens_on_mount(0, sim, btc, -1, 0.2), "on its lot the position is 0.2");
    assert!(!core.opens_on_mount(0, sim, btc, -1, 0.1 + 0.2 - 0.1), "and so is the size");
    assert!(core.opens_on_mount(0, sim, btc, -1, 0.3), "past it, an open");
}

/// **A stopped mount may close its own share while the operator holds the other side** (the strategy-sees-own-share
/// spec's §1, `opens_on_mount`'s row): the mount bought 2 and filled; the operator then sold 5 by hand, so the account
/// is short 3. A sell of 2 closes the mount's share, a covered reduce of its own book that no hold refuses, and a buy
/// of 1 adds to it, an opening order whatever the operator's short.
///
/// Pre-fix the judge read the account: the sell of 2 added to its short (an opening order a stopped or stale mount
/// was refused), and the buy of 1 reduced it (a "reduce" past the mount's share that passed every hold).
#[test]
fn a_stopped_mount_may_close_its_share_while_the_operator_holds_the_other_side() {
    let Rig { mut core, orders, .. } = rig(stored_higher());
    let (sim, btc) = (vike_model::Venue::Sim, vike_marketdata::Symbol::from("BTCUSDT"));
    orders.lock().unwrap().push((1, 2.0));
    close(&mut core, own_key(), bar(7 * H, 100.0));
    let order_client_id = order_client_id_of(&core, 0);
    for fill in [
        order_client_id_fill(order_client_id.as_str(), 1, 2.0, 100.0),
        order_client_id_fill("hand-1", -1, 5.0, 101.0),
    ] {
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    }
    core.dispatch_applied_fills();
    let account = core.hot.engine.position_size_of_key(btc, vike_model::events::PositionSide::Both);
    assert_eq!((account, core.hot.mount_attribution[0].size), (-3.0, 2.0), "PREMISE");
    assert!(!core.opens_on_mount(0, sim, btc, -1, 2.0), "the close of its share opens nothing");
    assert!(core.opens_on_mount(0, sim, btc, 1, 1.0), "a buy adds to its share: it opens");
}

/// Reads the 4h input and, on each decision while `go` says so, submits one SELL combo of `A` (ratio 1) against `B`
/// (ratio −1): its legs sell `A` and buy `B`. The reason of every refusal it HEARS is in `denied` (none: a combo mints
/// no id, decision 0313).
struct Comboer {
    go: Arc<TestMutex<bool>>,
    denied: Arc<TestMutex<Vec<String>>>,
}

impl Strategy<LiveBroker<'_>> for Comboer {
    fn inputs(&self) -> Vec<String> {
        vec![HIGHER.to_string()]
    }
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        if std::mem::take(&mut *self.go.lock().unwrap()) {
            let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                symbol: symbol.into(),
                ratio,
                limit: None,
            };
            b.submit_combo(-1, 1.0, vec![leg("A", 1), leg("B", -1)], Some(0.01));
        }
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = &event.kind {
            self.denied.lock().unwrap().push(denial.to_string());
        }
    }
}

/// **A combo counts as OPENING whatever its legs do**, the one rule the door and the simulator hold too
/// (`vike_model::OrderIntentKind::opens_whatever_its_legs`, the owner's A9 of 2026-11-29): under a stale input the
/// hold refuses a combo whose every leg reduces the engine's positions (long `A`, short `B`), said on the core's record.
/// The drain judged its legs one by one and let it past the hold.
#[test]
fn a_stale_input_holds_a_combo_whatever_its_legs_do() {
    let (go, denied, asked) = (Arc::new(TestMutex::new(false)), Arc::default(), Arc::default());
    let strategy = Comboer { go: Arc::clone(&go), denied: Arc::clone(&denied) };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(strategy), "combos")),
        input_opener: Some(opener(&asked, stored_higher())),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    for (symbol, size) in [("A", 1.0), ("B", -1.0)] {
        core.hot.engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, symbol),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
        );
    }
    // At 17:00 the newest 4h bar closed nine hours ago: the input is stale.
    *go.lock().unwrap() = true;
    close(&mut core, own_key(), bar(16 * H, 101.0));
    core.dispatch_applied_fills();
    // a combo is an inherent verb, which mints no id: its refusal is the core's record and the ring's, heard by no
    // order event (decision 0313: only an order a placing verb made is heard, as on the simulator)
    let held = listed(&core);
    assert!(
        held.iter().any(|reason| reason.starts_with("input-stale")),
        "the combo of reducing legs is held as opening: {held:?}; ring {:?}",
        core.hot.recent
    );
    assert!(denied.lock().unwrap().is_empty(), "no order event names it");
    assert!(core.hot.engine.client.submissions.is_empty(), "nothing reached the venue");
}

/// **The verb a kind names is the intent's own** (`OrderIntent::kind`, the key of the tables a reader holding no intent
/// reads: `OrderIntentKind::status_judged`, `OrderIntentKind::opens_whatever_its_legs`): every verb walked, each kind
/// once, in the order of the core's walk of every verb.
#[test]
fn every_verb_has_its_own_kind() {
    use vike_model::OrderIntentKind as K;
    let kinds = [
        K::Submit,
        K::SubmitBatch,
        K::Cancel,
        K::CancelBatch,
        K::Modify,
        K::Confirm,
        K::MassCancel,
        K::Flatten,
        K::MarketExit,
        K::Bracket,
        K::ArmConditional,
        K::DisarmConditional,
        K::Combo,
        K::OrderList,
        K::Exercise,
        K::Rebalance,
    ];
    assert_eq!(kinds.len(), crate::runtime::test_support::ORDER_VERBS);
    let tif = vike_model::TimeInForce::Gtc;
    let walk = vec![
        OrderIntent::Submit(Box::default()),
        OrderIntent::SubmitBatch(Vec::new()),
        OrderIntent::Cancel(vike_order_sessions::test_support::key("x")),
        OrderIntent::CancelBatch(Vec::new()),
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key("x"),
            new_qty: None,
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(vike_order_sessions::test_support::key("x")),
        OrderIntent::MassCancel { venue: None, symbol: None, account: None },
        OrderIntent::Flatten { venue: vike_model::Venue::Sim, symbol: "X".into(), account: None },
        OrderIntent::MarketExit { venue: None, account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "X".into(),
            side: 1,
            qty: 1.0,
            entry_price: None,
            stop_loss: 1.0,
            take_profit: 2.0,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: "X".into(),
            side: 1,
            qty: 1.0,
            price: Some(1.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: vike_order_sessions::test_support::key("a") },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: vike_model::Venue::Sim,
            side: 1,
            qty: 1.0,
            legs: Vec::new(),
            net_limit: None,
            time_in_force: tif,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: vike_model::Venue::Sim,
            symbol: "X".into(),
            legs: Vec::new(),
            account: None,
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: vike_model::Venue::Sim,
            symbol: "X".into(),
            qty: 1.0,
            account: None,
        })),
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: "basket".into(),
            legs: Vec::new(),
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ];
    crate::runtime::test_support::assert_every_order_verb_once(&walk);
    for intent in &walk {
        let at = crate::runtime::test_support::order_verb_ordinal(intent);
        assert_eq!(intent.kind(), kinds[at], "{intent:?}");
    }
}

/// **A restart reads every input again**, from the store as it stands then: nothing of an input is kept
/// across a restart, and building the core again cancels no order.
#[test]
fn a_restart_reads_every_input_again() {
    let first = rig(stored_higher());
    assert_eq!(first.asked.lock().unwrap().len(), 2);
    drop(first);

    // The store grew while the node was down: the restarted mount reads the 4h bar opened at 8h.
    let mut grown = stored_higher();
    grown.push(bar(2 * H4, 30.0));
    let Rig { mut core, seen, asked, .. } = rig(grown);
    assert_eq!(*asked.lock().unwrap(), vec![HIGHER.to_string(), LANE.to_string()], "read again");
    close(&mut core, own_key(), bar(11 * H, 100.0));
    assert_eq!(seen.lock().unwrap()[0], (11 * H, Some(30.0), None));
    assert!(core.hot.engine.client.cancels.is_empty(), "a restart cancels no order");
}
