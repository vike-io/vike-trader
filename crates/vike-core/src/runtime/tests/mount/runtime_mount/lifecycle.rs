//! A runtime mount trades, hears its own closed bars and arms its budget; unmount cancels its resting orders and keeps
//! its share, parked under its id until a mount of the id takes it back (decision 0113's verdict 5).

use super::*;
use vike_order_sessions::OrderSessions;

/// **The core B5 property.** A core spawned with NO mount at all gains one at runtime through the
/// real command path; the new mount trades, and its fill routes to ITS OWN attribution — ledger
/// (`mount_attribution`) and callback (`on_fill`) both.
#[test]
fn runtime_mount_trades_and_attributes_fills() {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts.is_empty(), "spawned mount-less");
    assert!(!core.hot.engine.collect_applied_fills, "no mount ⇒ capture disarmed at assembly");

    core.dispatch(mount_command(spec("rt-a")));

    assert_eq!(core.hot.mounts.len(), 1, "one live slot appended");
    assert!(core.hot.mounts[0].is_some());
    assert_eq!(core.hot.mount_ids.slot_name(0), "rt_a", "controller id IS the mount id, sanitized");
    assert_eq!(
        said_mounts(&core, NoteCoreMountId::Mounted),
        ["rt_a"],
        "recent: {:?}",
        core.hot.recent
    );
    assert!(
        core.hot.engine.collect_applied_fills,
        "the mount arm arms applied-fill capture on the primary engine"
    );

    // The mounted strategy trades: one feed-status dispatch → a resting quote, its id 1.
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id = order_client_id_of(&core, 0);
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "the runtime mount's quote reached the client"
    );
    let first = vike_model::OrderStrategyId::new(1).expect("an id is above zero");
    assert_eq!(core.id_named(0, first).as_deref(), Some(order_client_id.as_str()));

    // ...and its fill folds into ITS ledger and reaches ITS on_fill.
    *step.lock().unwrap() = Step::Idle;
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), 1, 3.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(fills.lock().unwrap().clone(), vec![("RT", 3.0)], "on_fill routed to the mount");
    assert_eq!(
        core.hot.mount_attribution[0].size, 3.0,
        "the fill folded into the mount's own ledger"
    );
}

/// Hears closed bars and nothing else: the `ts` of each `on_bar`, in order.
struct BarEar(Arc<TestMutex<Vec<i64>>>);

impl Strategy<LiveBroker<'_>> for BarEar {
    fn on_bar(&mut self, _broker: &mut LiveBroker, bar: &Bar) {
        self.0.lock().unwrap().push(bar.timestamp);
    }
}

/// **A runtime mount hears the closed bars of its own series** — one nobody seeded and the boot never
/// subscribed (a live runtime mount of a Rhai script on okx ran `on_tick` and never `on_bar`; the cause was
/// the venue's kline socket, not this fold, and this is the floor that says so). The bars come through the
/// real `Ingest::BarClose` arm; a bar of another interval of the same symbol is not its audience.
#[test]
fn a_runtime_mount_hears_the_closed_bars_of_its_own_series() {
    let heard = Arc::new(TestMutex::new(Vec::new()));
    let ear = Arc::clone(&heard);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(Box::new(move |_: &MountSpec| {
            Ok((
                Box::new(BarEar(Arc::clone(&ear)))
                    as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                None,
            ))
        })),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-bars")));
    assert_eq!(core.hot.mounts.len(), 1, "mounted at runtime: {:?}", core.hot.recent);

    let close = |core: &mut CoreThread<RecordingClient<OrderSessions>>, interval: &str, ts: i64| {
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval(interval),
            bar: Bar {
                timestamp: ts,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.0,
                volume: 1.0,
                symbol: None,
            },
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
    };
    close(&mut core, "1m", 60_000);
    close(&mut core, "1m", 120_000);
    // last: a bar of the venue closing later would make a 1m bar after it LATE (decision 0307), with no step
    close(&mut core, "5m", 300_000);
    assert_eq!(heard.lock().unwrap().clone(), vec![60_000, 120_000]);
}

/// **The resting-order decision + durable state.** Unmount cancels EXACTLY the mount's attributed
/// resting orders, saves its state sidecar, tombstones the slot (never reused), and the published
/// mount view drops the row. A later re-mount of the SAME id lands on a FRESH slot and loads the
/// state the unmount saved.
#[test]
fn unmount_cancels_resting_orders_and_saves_state() {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let dir = state_dir();
    let saved = serde_json::json!({"acc": 41});
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        state_dir: Some(dir.to_path_buf()),
        strategy_factory: Some(quoter_factory("RT", &step, &fills, Some(saved.clone()), &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id = order_client_id_of(&core, 0);
    assert!(core.hot.engine.client.cancels.is_empty(), "quote resting, nothing canceled yet");

    core.dispatch(unmount_command("rt-a"));

    // (1) the mount's OWN resting order was canceled through the engine…
    assert!(
        core.hot.engine.client.cancels.contains(&order_client_id.to_string()),
        "unmount must cancel the mount's attributed resting order: {:?}",
        core.hot.engine.client.cancels
    );
    // (2) …its durable state was saved…
    let sidecar =
        vike_journal::strategy_state::read_state(&dir, "rt_a").map(|s| s.to_json_value().unwrap());
    assert_eq!(sidecar.as_ref(), Some(&saved), "unmount wrote the state sidecar");
    // (3) …and the slot is a tombstone: gone from the published view, index not reused.
    assert!(core.hot.mounts[0].is_none(), "slot tombstoned");
    assert!(core.mount_views().is_empty(), "no live mount rows published");
    assert_eq!(
        said_mounts(&core, NoteCoreMountId::Unmounted),
        ["rt_a"],
        "recent: {:?}",
        core.hot.recent
    );

    // Re-mount of the SAME id: a fresh slot APPENDED (the tombstone's index is an attribution
    // key and is never reused), and the saved state loads into the new strategy.
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.hot.mounts.len(), 2, "re-mount appends; tombstone index never reused");
    assert!(core.hot.mounts[0].is_none() && core.hot.mounts[1].is_some());
    assert_eq!(core.hot.mount_ids.slot_name(1), "rt_a");
    assert_eq!(
        loaded.lock().unwrap().clone(),
        vec![saved],
        "the re-mounted strategy loaded the state the unmount saved"
    );
}

/// A runtime mount whose id is already LIVE is a refusal EVENT — the runtime twin of the
/// spawn-time duplicate panic (which `multi_mount_tests` pins separately). Nothing panics, the
/// slot vector is unchanged, and the refusal names the id.
#[test]
fn duplicate_runtime_mount_is_refused_as_event() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.hot.mounts.len(), 1);

    core.dispatch(mount_command(spec("rt-a")));

    assert_eq!(core.hot.mounts.len(), 1, "duplicate refused — no second slot");
    assert_eq!(
        said_mounts(&core, NoteCoreMountId::RefusedDuplicate),
        ["rt_a"],
        "recent: {:?}",
        core.hot.recent
    );
}

/// The three remaining refusal arms, each a NOTE and never a panic: unknown unmount id,
/// factory-less core, unknown venue — plus the factory's own `Err` surfacing verbatim.
#[test]
fn refusal_arms_note_and_never_panic() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));

    // (a) unknown unmount id
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(unmount_command("nope"));
    assert_eq!(
        said_mounts(&core, NoteCoreMountId::UnmountRefusedNoMount),
        ["nope"],
        "recent: {:?}",
        core.hot.recent
    );

    // (b) unknown venue — no engine runs it
    core.dispatch(mount_command(MountSpec { venue: vike_model::Venue::Okx, ..spec("rt-b") }));
    assert!(core.hot.mounts.is_empty(), "unknown-venue mount refused");
    assert_eq!(
        refused_ids(&core, "rt_b"),
        [reason(RefusalCoreMountId::NoVenueEngine)],
        "recent: {:?}",
        core.hot.recent
    );
    assert_eq!(param(&mount_refusals(&core, "rt_b")[0], "venue"), "okx");

    // (c) the factory's own refusal surfaces verbatim
    core.dispatch(mount_command(MountSpec { name: None, rhai: None, ..spec("rt-c") }));
    assert!(core.hot.mounts.is_empty());
    let why = mount_refusals(&core, "rt_c");
    assert_eq!(why.iter().map(|c| c.id).collect::<Vec<_>>(), [reason(RefusalCoreMountId::Factory)]);
    assert!(param(&why[0], "why").contains("names neither `name` nor `rhai`"), "{why:?}");

    // (d) a factory-less core refuses every mount
    let mut bare = core_with(CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() });
    bare.dispatch(mount_command(spec("rt-a")));
    assert!(bare.hot.mounts.is_empty());
    assert_eq!(
        refused_ids(&bare, "rt_a"),
        [reason(RefusalCoreMountId::NoFactory)],
        "recent: {:?}",
        bare.hot.recent
    );
}

/// The `any_mount_*` gates re-derive on BOTH arms: a runtime mount whose id carries a configured
/// budget arms `any_mount_budget`, and its unmount disarms it again — the same formulas
/// `assemble_core` evaluates at spawn, so the fold's inert-when-empty reads stay truthful.
#[test]
fn runtime_mount_arms_and_unmount_disarms_the_budget_gate() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut budgets = std::collections::HashMap::new();
    budgets.insert(
        vike_model::MountId::new("rt_a"),
        MountBudget {
            max_loss: Some(50.0),
            max_notional: None,
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage: None,
        },
    );
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        mount_budgets: budgets,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    assert!(core.rare & RARE_MOUNT_BUDGET == 0, "no mount ⇒ gate inert");

    core.dispatch(mount_command(spec("rt-a")));
    assert!(
        core.rare & RARE_MOUNT_BUDGET != 0,
        "the budget keyed by the new mount's id arms the gate"
    );
    assert_eq!(core.cold.mount_budget[0].map(|b| b.max_loss), Some(Some(50.0)));

    core.dispatch(unmount_command("rt-a"));
    assert!(
        core.rare & RARE_MOUNT_BUDGET == 0,
        "unmount clears the slot's budget and disarms the gate"
    );
}

/// ⚠ **A mount added at RUN TIME takes the node-wide default budget** (decision 0249), so a ceiling written for
/// "every mount" cannot be slipped under by mounting later; a key naming the new mount's id still wins, and a
/// node with no default arms nothing for it (the control).
#[test]
fn a_runtime_mount_takes_the_default_budget_and_a_keyed_one_wins() {
    let default = MountBudget {
        max_loss: Some(50.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::Flatten,
        max_leverage: None,
    };
    let own = MountBudget {
        max_loss: Some(7.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: None,
    };
    let build = |keyed: std::collections::HashMap<vike_model::MountId, MountBudget>,
                 default: Option<MountBudget>| {
        let step = Arc::new(TestMutex::new(Step::Idle));
        let fills = Arc::new(TestMutex::new(Vec::new()));
        let loaded = Arc::new(TestMutex::new(Vec::new()));
        core_with(CoreConfig {
            seed_cash: 10_000.0,
            mount_budgets: keyed,
            mount_budget_default: default,
            strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
            ..CoreConfig::default()
        })
    };

    let mut core = build(std::collections::HashMap::new(), Some(default));
    assert!(core.rare & RARE_MOUNT_BUDGET == 0, "no mount ⇒ gate inert, whatever the default");
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.cold.mount_budget[0], Some(default), "the runtime mount took the default");
    assert!(core.rare & RARE_MOUNT_BUDGET != 0, "…and the sweep is armed for it");
    core.dispatch(unmount_command("rt-a"));
    assert!(
        core.rare & RARE_MOUNT_BUDGET == 0,
        "unmount clears the slot's budget and disarms the gate"
    );

    let mut keyed = std::collections::HashMap::new();
    keyed.insert(vike_model::MountId::new("rt_a"), own);
    let mut core = build(keyed, Some(default));
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.cold.mount_budget[0], Some(own), "its own key wins over the default");

    let mut core = build(std::collections::HashMap::new(), None);
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.cold.mount_budget[0], None, "no default, no key: no budget, as before");
    assert!(core.rare & RARE_MOUNT_BUDGET == 0);
}

/// A straggler fill for an UNMOUNTED mount's in-flight order must not panic, must not reach any
/// live strategy's `on_fill`, and still folds into the dead slot's ledger (the residual row's
/// accounting) — the tombstone-index contract.
#[test]
fn straggler_fill_after_unmount_folds_ledger_and_routes_nowhere() {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id = order_client_id_of(&core, 0);
    core.dispatch(unmount_command("rt-a"));

    // The venue's fill for the (cancel-raced) order arrives AFTER the unmount.
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), 1, 2.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    assert!(fills.lock().unwrap().is_empty(), "no live strategy heard the dead mount's fill");
    assert_eq!(
        core.hot.mount_attribution[0].size, 2.0,
        "the tombstoned slot's ledger still folded the fill"
    );
}

/// **The saved-state lines keep the core's log target.** The sidecar's file code is
/// `vike_journal::strategy_state` (it left this crate on 2026-12-24), and its lines still say
/// `vike_core::strategy_state`, so a log filter written before the move still catches them: a state
/// file that cannot be read (a directory stands in for one) is set aside with an ERROR naming where.
#[tracing_test::traced_test]
#[test]
fn an_unreadable_state_sidecar_says_so_under_the_cores_log_target() {
    let dir = crate::scratch::Scratch::reserved("vike-core-strategy-state-target");
    let path = vike_journal::strategy_state::state_path(&dir, "m5");
    std::fs::create_dir_all(&path).unwrap();

    assert_eq!(vike_journal::strategy_state::read_state(&dir, "m5"), None);
    let aside = format!("{}.unreadable-", path.display());
    logs_assert(|lines: &[&str]| {
        lines
            .iter()
            .any(|l| {
                l.contains("ERROR") && l.contains("vike_core::strategy_state") && l.contains(&aside)
            })
            .then_some(())
            .ok_or_else(|| format!("no ERROR line of vike_core::strategy_state names {aside}"))
    });
}

/// A core with no mount whose factory builds a [`Sharer`](super::sharer_factory) over `orders`, `extra` on its config.
pub(super) fn share_core(
    orders: &ShareOrders,
    extra: CoreConfig,
) -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig { strategy_factory: Some(sharer_factory(orders)), ..extra })
}

pub(super) fn ten_thousand() -> CoreConfig {
    CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() }
}

/// What slot `slot`'s strategy reads of its own symbol on a hook now (`step_mount_hook_any`, the rare lane a status,
/// a lifecycle or a parameter hook steps on): `(position, average_price)`.
fn share_read(core: &mut CoreThread<RecordingClient<OrderSessions>>, slot: usize) -> (f64, f64) {
    let mut read = (f64::NAN, f64::NAN);
    core.step_mount_hook_any(slot, None, 0, |_, _, b| {
        read = (
            vike_model::OrderBroker::position(&*b, SymbolId::OWN),
            vike_model::OrderBroker::average_price(&*b, SymbolId::OWN),
        );
    });
    read
}

/// B1 1 — **A stop keeps the share and a remount takes it back** (decision 0113's verdict 5, P5): long 3 at 100 with
/// 2 realized, stopped with a buy still resting. While parked the `Snapshot`'s carried rows hold the share as its own
/// row, naming the instrument it holds and marked parked (B1 (4): a journal-only restart parks it there); the remount's
/// slot takes it as its own row, no leg, and the tombstone keeps nothing; the old order's straggler after the remount
/// folds into the LIVE row.
#[test]
fn a_stop_keeps_the_share_and_a_remount_takes_it_back() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 4.0, 100.0);
    trade(&mut core, &orders, -1, 1.0, 102.0);
    let resting = place(&mut core, &orders, 1, 1.0);
    core.dispatch(unmount_command("rt-a"));

    let carried = core.carried_mount_rows();
    let rows: Vec<_> = carried.iter().filter(|r| r.mount_id.name() == "rt_a").collect();
    assert_eq!(rows.len(), 1, "one row, the own: {carried:?}");
    let parked = (rows[0].size, rows[0].average_price, rows[0].realized_pnl, rows[0].venue);
    assert_eq!(parked, (3.0, 100.0, 2.0, Some(Venue::Sim)), "the park rides on its instrument");
    assert!(rows[0].parked, "its own row, marked parked: {carried:?}");

    core.dispatch(mount_command(spec("rt-a")));
    let back = &core.hot.mount_attribution[1];
    assert_eq!((back.size, back.average_price, back.realized_pnl), (3.0, 100.0, 2.0));
    assert!(back.legs.is_empty(), "the share is the own row, no leg: {back:?}");
    assert_eq!(share_read(&mut core, 1), (3.0, 100.0), "...and its strategy reads it");
    assert_eq!(
        core.hot.mount_attribution[0],
        MountAttribution::default(),
        "the tombstone gave it all"
    );
    assert!(
        core.carried_mount_rows().iter().all(|r| r.mount_id.name() != "rt_a"),
        "a live mount's row is no carried one"
    );

    fill_at(&mut core, resting.as_str(), 1, 1.0, 100.0);
    assert_eq!(
        core.hot.mount_attribution[1].size, 4.0,
        "the old order's straggler is the live row's"
    );
}

/// B1 1b — **A late fill of a stopped run after its remount books into the remount** (B1 (8)): long 3, a sell of 1
/// rests, the stop's cancel gets no answer, and the id is mounted again; the old sell's fill then closes 1 of the
/// remount's share (B1 1 pins the same for a buy).
#[test]
fn a_late_fill_of_a_stopped_run_after_its_remount_books_into_the_remount() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    let resting = place(&mut core, &orders, -1, 1.0);
    core.dispatch(unmount_command("rt-a"));
    let cancels = &core.hot.engine.client.cancels;
    assert!(
        cancels.iter().any(|c| c.as_str() == resting.as_str()),
        "PREMISE: the stop's cancel is out: {cancels:?}"
    );
    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.hot.mount_attribution[1].size, 3.0, "PREMISE: the remount took the share");
    fill_at(&mut core, resting.as_str(), -1, 1.0, 101.0);
    assert_eq!(core.hot.mount_attribution[1].size, 2.0, "the old sell's fill is the remount's");
}

/// B1 2 — **A hand sell clamps a parked share** (P4): the park never exceeds what the operator's share holds, so the
/// operator's sell of 2 out of a parked 3 leaves 1, and the remount takes that 1.
#[test]
fn a_hand_sell_clamps_a_parked_share_and_the_remount_takes_the_rest() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    core.dispatch(unmount_command("rt-a"));

    ticket(&mut core, "hand-1", -1, 2.0, 101.0);
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "the park is bounded by the share");
    assert_eq!(core.hot.mount_attribution[0].average_price, 100.0, "a bound books nothing");

    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.hot.mount_attribution[1].size, 1.0, "the remount takes the rest");
}

/// B1 3 — **A hand round trip leaves the park clamped**: the bound is a running minimum, so selling the parked 3 by
/// hand and buying 3 back leaves the park at 0 (the buy is the operator's), and the stopped id has nothing left.
#[test]
fn a_hand_round_trip_on_a_parked_share_leaves_it_clamped() {
    let parked_bit = crate::runtime::core_thread::RARE_SHARES_PARKED;
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    core.dispatch(unmount_command("rt-a"));
    assert_ne!(core.rare & parked_bit, 0, "a share is parked");

    ticket(&mut core, "hand-1", -1, 3.0, 101.0);
    assert_eq!(core.hot.mount_attribution[0].size, 0.0);
    assert_eq!(core.rare & parked_bit, 0, "nothing is parked once the share is closed");
    ticket(&mut core, "hand-2", 1, 3.0, 99.0);
    assert_eq!(core.hot.mount_attribution[0].size, 0.0, "the operator's buy is his");

    core.dispatch(mount_command(spec("rt-a")));
    assert_eq!(core.hot.mount_attribution[1].size, 0.0);
    // the account holds the operator's 3 bought back; the strategy reads its own share, none of them
    assert_eq!(share_read(&mut core, 1), (0.0, 0.0), "the remount's strategy reads its share");
}

/// B1 4 — **A hook panic's emptied slot is parked too** (P6, path b): its share and its open lots go to the runtime
/// remount of its id.
#[test]
fn a_hook_panics_slot_is_parked_and_a_runtime_remount_takes_it_back() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 2.0, 100.0);
    trade(&mut core, &orders, 1, 1.0, 103.0);
    orders.lock().unwrap().push((0, 0.0));
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live)
    }));
    let Err(payload) = unwound else { panic!("the hook panicked") };
    // the run loop's own landing pad (`run_loop.rs`'s `fold_panicked`)
    core.fold_panicked(payload);
    assert!(core.hot.mounts[0].is_none(), "the panic emptied the slot");
    assert_ne!(
        core.rare & crate::runtime::core_thread::RARE_SHARES_PARKED,
        0,
        "its share is parked"
    );

    core.dispatch(mount_command(spec("rt-a")));
    let back = &core.hot.mount_attribution[1];
    assert_eq!((back.size, back.average_price), (3.0, 101.0));
    let snaps = core.closed_trades_for_snap();
    let lots: Vec<(i32, f64, f64)> = snaps
        .iter()
        .find(|s| s.mount_id.name() == "rt_a")
        .map(|s| s.lots.iter().map(|l| (l.side, l.qty, l.price)).collect())
        .unwrap_or_default();
    assert_eq!(lots, [(1, 2.0, 100.0), (1, 1.0, 103.0)], "its lots come back with it");
}

/// B1 5 — **A parked latch survives a remount and a restart** (A4): a latched mount with loss base 7, stopped, comes
/// back latched at 7; stopped again and restarted with its id parked in the ownership file (a runtime mount the profile
/// does not name), the boot keeps the latch and the base for its return.
#[test]
fn a_parked_latch_survives_a_remount_and_a_restart() {
    let dir = state_dir();
    let budgets = || {
        let budget = vike_model::MountBudget {
            max_loss: Some(50.0),
            max_notional: None,
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage: None,
        };
        std::collections::HashMap::from([(vike_model::MountId::new("rt_a"), budget)])
    };
    let config = || CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| 1_700_000_000_000_i64),
        order_owners: Some(Box::new(
            vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&dir),
        )),
        mount_budgets: budgets(),
        ..CoreConfig::default()
    };
    let orders = share_orders();
    let mut core = share_core(&orders, config());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    // white-box: the latch spent, and the base an operator's un-latch left
    core.hot.mount_latched[0] = true;
    core.cold.mount_loss_base[0] = 7.0;
    core.dispatch(unmount_command("rt-a"));
    let carried = core.carried_mount_rows();
    let own = carried.iter().find(|r| r.mount_id.name() == "rt_a" && r.parked);
    let own = own.expect("the park's own row");
    assert!(own.latched && own.loss_base == 7.0 && own.size == 3.0, "{own:?}");

    core.dispatch(mount_command(spec("rt-a")));
    assert!(core.hot.mount_latched[1], "the remount is latched");
    assert_eq!(core.cold.mount_loss_base[1], 7.0);
    core.dispatch(unmount_command("rt-a"));
    let carried = core.carried_mount_rows();
    drop(core);

    let mut second = share_core(
        &orders,
        CoreConfig {
            mount_attribution: carried,
            profile_mount_ids: Some(Default::default()),
            ..config()
        },
    );
    let kept = second.cold.parked_mounts.get(vike_model::MountId::new("rt_a")).copied();
    let kept = kept.unwrap_or_default();
    assert!(kept.latched, "the boot keeps a parked id's latch");
    assert_eq!(kept.loss_base, 7.0, "and its base");
    second.dispatch(mount_command(spec("rt-a")));
    assert!(second.hot.mount_latched[0]);
    assert_eq!(second.cold.mount_loss_base[0], 7.0);
}

/// B1 6 — **A stop says its parked rows**: `SharesParked` follows `Unmounted` when a row is non-zero; a flat stop says
/// none.
#[test]
fn a_stop_says_its_parked_rows() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    core.dispatch(unmount_command("rt-a"));
    let words = [NoteCoreMountId::Unmounted.word(), NoteCoreMountId::SharesParked.word()];
    let said = said_notes(&core, &words);
    let ids: Vec<vike_errors::ErrorId> = said.iter().map(|c| c.id).collect();
    assert_eq!(ids, [word_id(words[0]), word_id(words[1])], "{:?}", core.hot.recent);
    assert_eq!(param(&said[1], "mount"), "rt_a");
    assert_eq!(param(&said[1], "rows"), "1");

    core.dispatch(mount_command(spec("rt-b")));
    core.dispatch(unmount_command("rt-b"));
    assert_eq!(said_note(&core, words[1]).len(), 1, "a flat stop parks nothing");
}

/// B1 7 — **Another strategy on a parked share is refused by name** (Q3): A is parked on `sim`/`BTCUSDT`; a mount of B
/// there is refused with the parked-share reason naming A, and gets no slot.
#[test]
fn a_different_strategy_on_a_parked_share_is_refused_by_name() {
    let orders = share_orders();
    let mut core = share_core(&orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    core.dispatch(unmount_command("rt-a"));

    core.dispatch(mount_command(spec("rt-b")));
    assert_eq!(refused_ids(&core, "rt_b"), [reason(RefusalCoreMountId::ShareParked)]);
    assert_eq!(param(&mount_refusals(&core, "rt_b")[0], "parked"), "rt_a");
    assert_eq!(core.hot.mounts.len(), 1, "no slot for B");
}
