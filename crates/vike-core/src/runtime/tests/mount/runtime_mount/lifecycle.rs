//! A runtime mount trades, hears its own closed bars and arms its budget; unmount cancels its resting orders.

use super::*;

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

    let close = |core: &mut CoreThread<RecordingClient>, interval: &str, ts: i64| {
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
