//! Restored orders at boot: a paper book's rests again (or is gone when no journal holds it), at the boot or at a late
//! account's join; a lost held exit; the note sample.

use super::*;
use crate::runtime::order_owners_tests::{NextQuote, quote};
use crate::runtime::test_support::sim_engine_with;
use vike_order_sessions::OrderSessions;

/// [`assembled`] over a client that rests what the boot hands back, as the paper book does.
fn assembled_resting(config: CoreConfig) -> Core {
    let client = RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut core = core_of(sim_engine_with(client), Vec::new(), config);
    core.hot.engine.collect_applied_fills = true;
    core
}

/// [`rest_one`], and the journal's book of the engine it rested on once its venue accepted it: what the boot restore
/// puts on the next boot's config.
fn rest_one_journaled(
    dir: &Scratch,
) -> (OrderClientId, NextQuote, Events, vike_execution::EngineSnapshot) {
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(dir, vec![spy_mount(&nb, &events)]));
    let order_client_id = quote(&mut first, &nb, 1);
    let mut snap = first.hot.engine.snapshot_state();
    drop(first);
    events.lock().unwrap().clear();
    for (_, order) in &mut snap.registry {
        order.status = OrderStatus::Accepted;
    }
    (order_client_id, nb, events, snap)
}

/// **A restored order on a PAPER book rests again** (decision 0127's amendment of 2026-12-09, the owner's rule of
/// 2026-10-20: a restart never cancels a resting order): the journal's registry hands it back to the book
/// (`boot_restore::rest_restored_orders`), the engine's registry holds it, the entry is spent, nothing is gone, and the mount
/// hears `Accepted` under its id, as a venue's adopted order is confirmed.
#[test]
fn a_paper_engine_restored_order_rests_again_and_its_mount_hears_accepted() {
    let dir = Scratch::reserved("vco-restore-paper-rests");
    let (order_client_id, nb, events, snap) = rest_one_journaled(&dir);
    let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
    config.restored_paper_orders_gone = true;
    config.restored_engines = vec![snap];
    let mut core = assembled_resting(config);
    assert_eq!(core.hot.engine.client.restored.len(), 1, "{:?}", core.hot.engine.client.restored);
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    assert!(core.hot.engine.registry.contains_key(&key), "back in the registry");
    assert!(core.cold.restored_orders.is_empty(), "spent: nothing waits for a pass");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0, "nothing is gone");

    core.dispatch_applied_fills();
    let accepted = format!("{:?}", vike_model::OrderEventKind::Accepted);
    assert_eq!(heard(&events), vec![(accepted, Some(q_id()))]);
    drop(core);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(!text.contains("\"forget\""), "the file still owns it: {text}");
}

/// **A restored order of a PAPER account that joins LATE rests again and its mount hears `Accepted`**, as at the boot
/// ([`a_paper_engine_restored_order_rests_again_and_its_mount_hears_accepted`]): the account did not start at the boot,
/// so its mount waited on the placeholder and its journaled book waited for the join (`late_join.rs`). The join hands
/// the order back to the book (`boot_restore::restore_onto`), and no pass ever judges a paper book, so the entry is spent
/// there and the mount is told once.
#[test]
fn a_late_paper_accounts_restored_order_rests_again_and_its_mount_hears_accepted() {
    let dir = Scratch::reserved("vco-restore-paper-late-join");
    let (order_client_id, nb, events, snap) = rest_one_journaled(&dir);
    let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
    config.restored_paper_orders_gone = true;
    config.restored_engines = vec![snap];
    config.not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "sim",
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let sim = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim);
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        sim,
        "BTCUSDT",
    );
    let primary = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let mut core = core_of(primary, vec![(0.0, placeholder)], config);
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert_eq!(core.hot.mount_engine, [1], "precondition: the mount waits on the placeholder");
    assert!(core.restored_has(&order_client_id), "precondition: the entry waits for its account");
    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty(), "nothing is told while the account waits");

    let mut paper = sim_engine_with(RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    });
    paper.set_tier(AccountTier::Paper);
    core.apply_account_change(AccountChange::add_engine(500.0, paper), NOW);
    assert_eq!(core.hot.mount_engine, [2], "the mount follows its account");
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    assert!(core.engine(2).registry.contains_key(&key), "back in the joined paper book");

    core.dispatch_applied_fills();
    let accepted = format!("{:?}", vike_model::OrderEventKind::Accepted);
    assert_eq!(
        (heard(&events), core.restored_has(&order_client_id)),
        (vec![(accepted, Some(q_id()))], false),
        "the mount hears Accepted once and the entry is spent"
    );
}

/// **A restored order of a PAPER account that joins LATE is GONE when the joined book does not hold it** (no journal held
/// it: the ownership line is its only memory), as at the boot: its mount hears `Canceled` for `PaperLostAtRestart` once,
/// the file forgets it, and it is counted gone.
#[test]
fn a_late_paper_accounts_restored_order_its_book_does_not_hold_is_gone_and_its_mount_told() {
    let dir = Scratch::reserved("vco-restore-paper-late-join-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
    config.restored_paper_orders_gone = true;
    config.not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "sim",
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let sim = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim);
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        sim,
        "BTCUSDT",
    );
    let primary = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let mut core = core_of(primary, vec![(0.0, placeholder)], config);
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert!(core.restored_has(&order_client_id), "precondition: the entry waits for its account");

    let mut paper = sim_engine_with(RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    });
    paper.set_tier(AccountTier::Paper);
    core.apply_account_change(AccountChange::add_engine(500.0, paper), NOW);
    core.dispatch_applied_fills();

    let gone = vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::PaperLostAtRestart,
        error: None,
    };
    assert_eq!(heard(&events), vec![(format!("{gone:?}"), Some(q_id()))], "told once");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1, "counted gone");
    assert!(!core.restored_has(&order_client_id), "and spent");
    drop(core);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(text.contains("\"forget\""), "the file forgets it: {text}");
}

/// `stage_awaits_account` — **`OrderStageRestore::AwaitsAccount`: a mounted mount's order whose account did not start
/// waits for the account's join**, its mount on the placeholder, nothing heard, and a pass of another account leaves
/// it: another venue's, and another account of its own venue (`sim#ALT`, running). The account joins as a venue book:
/// the entry waits for that account's first pass (`Restored`), which confirms it to the mount once and spends it.
#[test]
fn stage_awaits_account() {
    let dir = Scratch::reserved("vco-restore-stage-awaits-account");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "sim",
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let sim = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim);
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        sim,
        "BTCUSDT",
    );
    let primary = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let mut alt = engine("sim#ALT");
    alt.set_tier(AccountTier::Demo);
    let mut core = core_of(primary, vec![(0.0, placeholder), (0.0, alt)], config);
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    assert_eq!(stage(&core), Some(OrderStageRestore::AwaitsAccount));
    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty(), "nothing is told while the account waits");

    // a pass of another account, each listing nothing, leaves it: the primary's (another venue), and `sim#ALT`'s (its
    // own venue, another account): not that account's order
    let other_venue =
        ReconcileReports { venue: Venue::User, ..pass_for("sim", None, vec![], vec![]) };
    for pass in [other_venue, pass_for("sim", Some("sim#ALT"), Vec::new(), Vec::new())] {
        let why = format!("{:?}", pass.route_key);
        let notes = crate::runtime::test_support::said_restore_lines(&core).len();
        core.reconcile_reports(pass);
        core.dispatch_applied_fills();
        let left = Some(OrderStageRestore::AwaitsAccount);
        assert_eq!(stage(&core), left, "{why}: another account's pass leaves it");
        let said = crate::runtime::test_support::said_restore_lines(&core).len();
        assert_eq!(said, notes, "{why}: and no note names it");
        assert!(heard(&events).is_empty(), "{why}: nor is anything heard");
    }

    let mut venue = sim_engine_with(RecordingClient::<OrderSessions>::default());
    venue.set_tier(AccountTier::Demo);
    core.apply_account_change(AccountChange::add_engine(500.0, venue), NOW);
    assert_eq!(stage(&core), Some(OrderStageRestore::Restored), "its account runs now");
    assert!(heard(&events).is_empty(), "a venue book's order waits for its pass");

    // its account's pass, by its key: `sim` runs two accounts now, so a pass naming none is refused as ambiguous
    let listed = vec![report(&order_client_id, OrderStatus::Accepted)];
    core.reconcile_reports(pass_for("sim", Some("sim"), listed, Vec::new()));
    core.dispatch_applied_fills();
    let accepted = format!("{:?}", vike_model::OrderEventKind::Accepted);
    assert_eq!(heard(&events), vec![(accepted, Some(q_id()))], "confirmed once");
    assert_eq!(stage(&core), None, "spent");
}

/// **A mounted slot's order of the venue's DEFAULT account is judged by that account's book when its mount moved to a
/// labelled PAPER account of the venue**: the mount quoted on the default account, so its line names no account, and
/// it is mounted at the boot on the paper `sim#ALT`. The line's book is the default account's, never the mount's new
/// one: a DEMO default book leaves it to its pass (nothing told at the boot, the pass confirms it `Accepted` once), and
/// a PAPER default book that rests it again confirms it at the boot. Neither is told gone, and the file keeps it.
#[test]
fn a_mounted_slots_default_account_order_is_judged_by_that_accounts_book_when_its_mount_moved_to_a_paper_account()
 {
    for default_tier in [AccountTier::Demo, AccountTier::Paper] {
        let why = format!("default account {default_tier:?}");
        let dir = Scratch::reserved(&format!("vco-restore-moved-mount-{default_tier:?}"));
        let (order_client_id, nb, events, snap) = rest_one_journaled(&dir);
        let mut moved = spy_mount(&nb, &events);
        moved.account =
            Some(vike_model::accounts::account_keys::AccountLabel::parse("ALT").unwrap());
        let mut config = open(config_on(&dir, vec![moved]));
        config.restored_paper_orders_gone = true;
        config.restored_engines = vec![snap];
        let rests = default_tier == AccountTier::Paper;
        let mut default = sim_engine_with(RecordingClient::<OrderSessions> {
            rests_restored: rests,
            ..RecordingClient::<OrderSessions>::default()
        });
        default.set_tier(default_tier);
        let mut alt = engine("sim#ALT");
        alt.set_tier(AccountTier::Paper);
        let mut core = core_of(default, vec![(0.0, alt)], config);
        core.hot.engine.collect_applied_fills = true;
        assert_eq!(core.hot.mount_engine, [1], "{why}: PREMISE, the mount trades `sim#ALT`");
        core.dispatch_applied_fills();

        let accepted = vec![(format!("{:?}", vike_model::OrderEventKind::Accepted), Some(q_id()))];
        if rests {
            assert_eq!(heard(&events), accepted, "{why}: its book rests it, confirmed once");
        } else {
            assert!(heard(&events).is_empty(), "{why}: nothing told at the boot");
            let listed = vec![report(&order_client_id, OrderStatus::Accepted)];
            core.reconcile_reports(pass_for("sim", Some("sim"), listed, Vec::new()));
            core.dispatch_applied_fills();
            assert_eq!(heard(&events), accepted, "{why}: its pass confirms it once");
        }
        assert!(!core.restored_has(&order_client_id), "{why}: spent");
        drop(core);
        let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
        assert!(!text.contains("\"forget\""), "{why}: the file still owns it: {text}");
    }
}

/// **A default account's order WAITS for that account when it did not start and its mount moved to a labelled PAPER
/// account of the venue** (the twin of
/// [`a_mounted_slots_default_account_order_is_judged_by_that_accounts_book_when_its_mount_moved_to_a_paper_account`]):
/// the line names no account, so its book is the waiting default account's, never the mount's new `sim#ALT`. The boot
/// tells nothing and the entry is `AwaitsAccount`; the default account joins as a paper book that rests it again, and
/// the join confirms it `Accepted` once. It is never told gone, and the file keeps it.
#[test]
fn a_waiting_default_accounts_order_waits_for_its_join_when_its_mount_moved_to_a_paper_account() {
    let dir = Scratch::reserved("vco-restore-moved-mount-waiting-default");
    let (order_client_id, nb, events, snap) = rest_one_journaled(&dir);
    let mut moved = spy_mount(&nb, &events);
    moved.account = Some(vike_model::accounts::account_keys::AccountLabel::parse("ALT").unwrap());
    let mut config = open(config_on(&dir, vec![moved]));
    config.restored_paper_orders_gone = true;
    config.restored_engines = vec![snap];
    config.not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "sim",
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let sim = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim);
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        sim,
        "BTCUSDT",
    );
    let primary = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    let mut alt = engine("sim#ALT");
    alt.set_tier(AccountTier::Paper);
    let mut core = core_of(primary, vec![(0.0, placeholder), (0.0, alt)], config);
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert_eq!(core.hot.mount_engine, [2], "PREMISE: the mount trades `sim#ALT`");
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    assert_eq!(stage(&core), Some(OrderStageRestore::AwaitsAccount), "its book's account waits");
    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty(), "nothing is told while its account waits");

    let mut paper = sim_engine_with(RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    });
    paper.set_tier(AccountTier::Paper);
    core.apply_account_change(AccountChange::add_engine(500.0, paper), NOW);
    assert!(core.engine(3).registry.contains_key(&key), "back in the joined default book");
    core.dispatch_applied_fills();
    let accepted = vec![(format!("{:?}", vike_model::OrderEventKind::Accepted), Some(q_id()))];
    assert_eq!(heard(&events), accepted, "the join confirms it once");
    assert!(!core.restored_has(&order_client_id), "spent");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0, "never told gone");
    drop(core);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(!text.contains("\"forget\""), "the file still owns it: {text}");
}

/// The operator's switch `CoreConfig::restore_orders_off` puts nothing of a previous session back: the book is handed
/// nothing and the registry stays empty, as before paper books kept their orders.
#[test]
fn restore_orders_off_rests_nothing_as_before() {
    let dir = Scratch::reserved("vco-restore-paper-off");
    let (order_client_id, nb, events, snap) = rest_one_journaled(&dir);
    let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
    config.restored_paper_orders_gone = true;
    config.restore_orders_off = true;
    config.restored_engines = vec![snap];
    let mut core = assembled_resting(config);
    assert!(core.hot.engine.client.restored.is_empty(), "{:?}", core.hot.engine.client.restored);
    assert!(
        !core
            .hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str()))
    );
    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty());
}

/// The boot's order half (`boot_restore::rest_restored_orders`, decision 0127's amendment of 2026-12-09): the client
/// is offered each journaled RESTING order again, with its symbol's journaled mark and the last paper fill number its
/// restored ledgers hold, and the registry takes back, whole, only what it rests. A venue's answer (the default
/// `false`) leaves the registry empty, as decision 0120 wants; a paper book's takes each one. An ended or unanswered
/// order is never offered.
#[test]
fn rest_restored_orders_registers_only_what_the_client_rests() {
    use vike_model::OrderStatus::{
        Canceled, Emulated, Filled, PartiallyFilled, Submitted, Triggered,
    };
    let dir = Scratch::reserved("vco-restore-paper-offered");
    let (_, _, _, mut snap) = rest_one_journaled(&dir);
    let order = snap.registry[0].1.clone();
    let entry = |name: &str, status| {
        // each filed under its own id, as the registry files every order
        let mut o = order.clone();
        o.request.order_client_id = vike_order_sessions::test_support::key(name);
        o.status = status;
        (OrderClientId::new(name), o)
    };
    snap.registry = vec![
        entry("rest", OrderStatus::Accepted),
        entry("done", Filled),
        entry("part", PartiallyFilled),
        entry("gone", Canceled),
        entry("trig", Triggered),
        entry("sent", Submitted),
        entry("held", Emulated),
    ];
    snap.account.marks = vec![((order.request.venue, order.request.symbol), 100.5)];
    // `part`'s journaled fills, in either ledger: its next one is minted past the highest (another order's whose name
    // starts with `part`, and a text that is no paper id, are not its), its keys the journal's table's, the registry's
    let ids = |texts: &[&'static str]| {
        vike_order_sessions::test_support::in_table(|| {
            texts.iter().map(|&t| vike_model::events::TradeId::from(t)).collect::<Vec<_>>()
        })
    };
    snap.seen_trade_ids = ids(&["paper-part-7", "paper-partx-12", "paper-rest-x1"]);
    snap.fsm_only_trade_ids = ids(&["paper-part-9"]);
    assert!(
        snap.fsm_only_trade_ids[0].paper_parts().is_some(),
        "a paper id, as the journal reads one"
    );
    let offer = |rests: bool| {
        let mut registry =
            vike_execution::execution_engine::OrderRegistry::<OrderSessions>::default();
        let mut asked = Vec::new();
        let n = crate::runtime::cold::boot_restore::rest_restored_orders(
            &mut registry,
            &*vike_order_sessions::test_support::table(),
            &snap,
            &mut |o: &vike_model::OrderRecord, mark: Option<f64>, last: u64| {
                asked.push((o.request.order_client_id, o.status, mark, last));
                rests
            },
        );
        (n, asked, registry)
    };
    let offered = [(OrderStatus::Accepted, 0), (PartiallyFilled, 9), (Triggered, 0)];
    let statuses = |asked: &[(OrderIdKey, OrderStatus, Option<f64>, u64)]| -> Vec<_> {
        asked.iter().map(|&(_, status, mark, last)| (status, mark, last)).collect()
    };
    let want: Vec<_> = offered.iter().map(|&(status, last)| (status, Some(100.5), last)).collect();

    let (n, asked, registry) = offer(false);
    assert_eq!(
        (n, statuses(&asked)),
        (0, want.clone()),
        "every resting order is offered, with its mark"
    );
    assert_eq!(registry.len(), 0, "a venue's pass adopts them, not the boot");

    let (n, asked, registry) = offer(true);
    assert_eq!((n, statuses(&asked)), (3, want));
    for (key, status, _, _) in asked {
        let mut whole = order.clone();
        whole.status = status;
        whole.request.order_client_id = key;
        assert_eq!(*registry[&key], whole, "each one back whole, under its key");
    }
}

/// **A restored order on a PAPER book that no journaled registry holds is gone at boot** under
/// `CoreConfig::restored_paper_orders_gone` (an ownership line with no journal, a snap-only restore of an order its tail
/// minted): its book is handed nothing to rest, and no pass will ever judge it. The mount hears `Canceled` with the
/// paper reason and its id, the entry is spent and counted, and the file forgets it.
#[test]
fn a_paper_engine_restored_order_is_gone_at_boot() {
    let dir = Scratch::reserved("vco-restore-paper-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
    config.restored_paper_orders_gone = true;
    let mut core = assembled_resting(config);
    assert_eq!(
        core.hot.engine.tier,
        vike_model::AccountTier::Paper,
        "precondition: a paper engine"
    );
    assert!(core.cold.restored_orders.is_empty(), "nothing waits for a pass");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    let paper = [NoteCoreRestoreId::PaperBookKept.word(), NoteCoreRestoreId::PaperBookGone.word()];
    assert!(!said_notes(&core, &paper).is_empty(), "recent {:?}", core.cold.recent_notes);

    core.dispatch_applied_fills();
    let canceled = vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::PaperLostAtRestart,
        error: None,
    };
    assert_eq!(heard(&events), vec![(format!("{canceled:?}"), Some(q_id()))]);
    drop(core);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(
        text.contains("\"forget\"") && text.contains(order_client_id.as_str()),
        "the file forgets it: {text}"
    );
}

/// Places ONE limit buy of 1 at 100 with no label on its first feed status (`OrderBroker::place` with `""`) and
/// records every order event it hears.
struct UnlabelledSpy {
    placed: bool,
    events: Events,
}

impl Strategy<LiveBroker<'_>> for UnlabelledSpy {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        if !std::mem::replace(&mut self.placed, true) {
            let rest = vike_model::OrderPlacement::Limit { price: 100.0 };
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, rest, false);
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.events.lock().unwrap().push((format!("{:?}", event.kind), event.order_strategy_id));
    }
}

/// [`spy_mount`]'s mount (`maker-b` on `sim`/`BTCUSDT`) running [`UnlabelledSpy`].
fn unlabelled_spy(events: &Events) -> Mount {
    Mount {
        strategy: Box::new(UnlabelledSpy { placed: false, events: Arc::clone(events) }).into(),
        ..spy_mount(&cell(), events)
    }
}

/// **An order its mount placed with NO label is still its order across a restart** (decision 0313: a label is words for
/// people, the id is what the strategy holds): its `own` line carries its id and no label, the restore files it under
/// that id, and on a PAPER book it is gone at boot with the `Canceled` heard under it, as its labelled twin
/// ([`a_paper_engine_restored_order_is_gone_at_boot`]) is.
#[test]
fn an_order_placed_with_no_label_is_restored_under_its_id_and_heard() {
    let dir = Scratch::reserved("vco-restore-untagged-gone");
    let events = Events::default();
    let mut first = assembled(config_on(&dir, vec![unlabelled_spy(&events)]));
    first.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let placed =
        first.hot.engine.client.submissions.last().expect("the mount placed").order_client_id;
    drop(first);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(
        text.lines().any(|l| l.contains(vike_order_sessions::test_support::name(placed).as_str())
            && l.contains(r#""oid":1"#)
            && !l.contains(r#""tag""#)),
        "the line carries its id and no label: {text}"
    );
    events.lock().unwrap().clear();

    let mut config = config_on(&dir, vec![unlabelled_spy(&events)]);
    config.restored_paper_orders_gone = true;
    let mut core = assembled(config);
    assert_eq!(
        core.cold.restore_counters.restored_orders_gone, 1,
        "the restored order is gone at boot"
    );
    core.dispatch_applied_fills();
    let canceled = vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::PaperLostAtRestart,
        error: None,
    };
    assert_eq!(heard(&events), vec![(format!("{canceled:?}"), Some(q_id()))], "heard under its id");
}

/// **A held exit a broken journal lost is a terminal reject its mount hears**: nothing holds
/// or releases it any more, so it may not vanish in silence. The owner comes from the ownership
/// file; the entry is spent, so no pass can tell the mount a second time.
#[test]
fn a_lost_held_exit_tells_its_mount_with_a_terminal_reject() {
    let dir = Scratch::reserved("vco-restore-lost-held-exit");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.lost_held_exits = vec![vike_journal::fold::tail::RestoreLostHeldExit {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
    }];
    let mut core = assembled(config);
    assert!(!core.restored_has(&order_client_id), "spent at boot");

    core.dispatch_applied_fills();
    let rejected = vike_model::OrderEventKind::Rejected {
        error: vike_errors::NestedError::new(
            crate::runtime::refusals::RefusalCoreOrder::HeldExitLost.error_code(),
        ),
        cause: None,
    };
    assert_eq!(heard(&events), vec![(format!("{rejected:?}"), Some(q_id()))]);
    run(&mut core, Vec::new(), Vec::new());
    assert_eq!(heard(&events).len(), 1, "a later pass tells it nothing more");
}

/// The note sample both restore notes print (the boot notes and the reconcile pass's RESTORE
/// note): the first eight order client ids joined by `, `, then ` (N more)`; nothing at all for an empty list.
#[test]
fn a_restore_note_lists_eight_order_client_ids_then_counts_the_rest() {
    let order_client_ids = |n: usize| (0..n).map(|i| format!("c{i}")).collect::<Vec<String>>();
    let sample = |n: usize| super::cold::boot_restore::sample(&order_client_ids(n));
    let listed = |n: usize| NoteCoreRestoreSample::Listed {
        names: vike_errors::List::texts(order_client_ids(n)),
    };
    assert_eq!(sample(0), listed(0));
    assert_eq!(sample(2), listed(2));
    assert_eq!(sample(8), listed(8));
    let more = NoteCoreRestoreSample::ListedMore {
        names: vike_errors::List::texts(order_client_ids(8)),
        more: 2,
    };
    assert_eq!(sample(10), more);
    // and each renders back to the words the line wrote
    assert_eq!(sample(0).to_string(), "");
    assert_eq!(sample(2).to_string(), "c0, c1");
    assert_eq!(sample(8).to_string(), "c0, c1, c2, c3, c4, c5, c6, c7");
    assert_eq!(sample(10).to_string(), "c0, c1, c2, c3, c4, c5, c6, c7 (2 more)");
}
