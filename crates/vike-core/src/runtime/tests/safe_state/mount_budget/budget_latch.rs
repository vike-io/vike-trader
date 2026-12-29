//! Per-mount fill attribution and the loss/notional budget latch: liquidate-only, the sibling untouched, the bar-boundary flatten.

use super::*;
use vike_order_sessions::OrderSessions;

/// OFF/default: with an EMPTY `mount_budgets`, no mount is watched — the sweep is never armed, a
/// direct sweep call no-ops, and NOTHING latches or cancels on even a catastrophic loss. The
/// attribution ledger STILL folds (it is additive + read-only and never gates a fold decision), so
/// trading behavior is byte-identical to a budget-free runtime.
#[test]
fn mount_budget_off_is_byte_identical() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        ..CoreConfig::default() // mount_budgets: empty (the default)
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    assert!(core.rare & RARE_MOUNT_BUDGET == 0, "no active budget must leave the sweep un-armed");

    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), "BTCUSDT", 1, 10.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    // a catastrophic crash on the board, then a DIRECT sweep call: still no latch (no budget).
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        1.0,
        2,
    );
    core.sweep_mount_budgets(3);

    assert!(!core.hot.mount_latched[0], "no budget must never latch, even on a huge loss");
    assert!(core.hot.engine.client.cancels.is_empty(), "no budget must issue no scoped cancel");
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "account state untouched");
    assert_eq!(
        core.hot.mount_attribution[0].size.to_bits(),
        10.0_f64.to_bits(),
        "attribution still folds (additive, read-only)"
    );
}

/// ATTRIBUTION: fills route to the ORIGINATING mount's ledger by order client id (not by (venue, symbol)), and
/// a realized-PnL close is booked to that mount ONLY — a sibling mount's ledger is untouched.
#[test]
fn mount_attribution_folds_fills_to_the_originating_mount() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        extra_mounts: vec![budget_mount("ETHUSDT")],
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    core.drive_strategy_tick_named("sim", "ETHUSDT", 50.0, 50.0, 1, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_a = order_client_id_of(&core, 0);
    let order_client_id_b = order_client_id_of(&core, 1);
    assert_ne!(order_client_id_a, order_client_id_b);

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), "BTCUSDT", 1, 3.0, 100.0)),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_b.as_str(), "ETHUSDT", 1, 7.0, 50.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(core.hot.mount_attribution[0].size.to_bits(), 3.0_f64.to_bits());
    assert_eq!(core.hot.mount_attribution[0].average_price.to_bits(), 100.0_f64.to_bits());
    assert_eq!(core.hot.mount_attribution[1].size.to_bits(), 7.0_f64.to_bits());
    assert_eq!(core.hot.mount_attribution[1].average_price.to_bits(), 50.0_f64.to_bits());

    // a close of A's BTC (sell 3 @ 110) attributes +30 realized to mount 0 only.
    core.set_mount_of_name(&oid("cA-close"), 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill("cA-close", "BTCUSDT", -1, 3.0, 110.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(
        core.hot.mount_attribution[0].size.to_bits(),
        0.0_f64.to_bits(),
        "A's position closed"
    );
    assert!(
        (core.hot.mount_attribution[0].realized_pnl - 30.0).abs() < 1e-9,
        "A realized {}",
        core.hot.mount_attribution[0].realized_pnl
    );
    assert_eq!(
        core.hot.mount_attribution[1].realized_pnl.to_bits(),
        0.0_f64.to_bits(),
        "B's ledger untouched by A's close"
    );
}

/// BUDGET: a mount breaching `max_loss` latches liquidate-only — its OWN resting order is canceled
/// (scoped by order client id), its post-latch orders are refused at the drain, and the ACCOUNT trading_state is NOT
/// touched — while a SIBLING mount with no budget is untouched and keeps trading.
#[test]
fn mount_budget_latches_liquidate_only_and_leaves_the_sibling() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        extra_mounts: vec![budget_mount("ETHUSDT")],
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: Some(50.0),
                max_notional: None,
                loss_action: vike_model::MountLossAction::CancelOnly,
                max_leverage: None,
            },
        ),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.hot.engine.collect_applied_fills = true;
    assert!(core.rare & RARE_MOUNT_BUDGET != 0, "an active budget arms the sweep");

    // A rests an order + takes a long 1 @ 100; B rests its own order.
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_a = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), "BTCUSDT", 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.drive_strategy_tick_named("sim", "ETHUSDT", 50.0, 50.0, 1, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_b = order_client_id_of(&core, 1);

    // BTCUSDT crashes to 40: A's long 1 @ 100 marks -60 loss > 50.
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        2,
    );
    core.sweep_mount_budgets(3);

    assert!(core.hot.mount_latched[0], "A breached max_loss -> latched");
    assert!(!core.hot.mount_latched[1], "B has no budget -> never latched");
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_a),
        "A's resting order canceled: {:?}",
        core.hot.engine.client.cancels
    );
    assert!(
        !core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_b),
        "the sibling's resting order must NOT be canceled"
    );
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "a per-mount latch must NOT flip the account-wide trading_state"
    );

    // A's post-latch orders are refused at the drain, never registered; the sibling keeps trading.
    let n = core.hot.engine.registry.len();
    core.drive_strategy_tick_named("sim", "BTCUSDT", 40.0, 40.0, 4, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    assert_eq!(core.hot.engine.registry.len(), n, "a latched mount's new submit is discarded");
    core.drive_strategy_tick_named("sim", "ETHUSDT", 50.0, 50.0, 5, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    assert_eq!(core.hot.engine.registry.len(), n + 1, "the sibling mount keeps trading");

    // the widened per-mount view (published on CoreSnapshot via arc-swap) surfaces the latch, each
    // mount's budget, and the resolver-priced attributed position — read-only.
    let views = core.mount_views();
    assert!(views[0].latched, "the published view surfaces mount 0's latch");
    assert!(!views[1].latched, "the sibling view is not latched");
    assert!(views[0].budget.is_some(), "the view carries mount 0's budget");
    assert!(views[1].budget.is_none(), "the sibling carries no budget");
    assert_eq!(
        views[0].position.to_bits(),
        1.0_f64.to_bits(),
        "the view surfaces mount 0's attributed net position"
    );
}

/// BUDGET (max_notional arm): a mount whose gross notional exceeds `max_notional` latches, even with
/// no loss — proving the notional arm is independent of the loss arm.
#[test]
fn mount_budget_latches_on_notional() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: None,
                max_notional: Some(150.0),
                loss_action: vike_model::MountLossAction::CancelOnly,
                max_leverage: None,
            },
        ),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_a = order_client_id_of(&core, 0);
    // long 2 @ 100; mark 100 -> gross notional 200 > 150 (no loss at all).
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), "BTCUSDT", 1, 2.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        2,
    );
    core.sweep_mount_budgets(3);
    assert!(core.hot.mount_latched[0], "notional 200 > 150 must latch");
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_a),
        "and cancel the mount's resting order"
    );
}

/// BOUNDARY + JOURNAL: the latch fires at the per-CLOSED-bar boundary (via `drive_strategy`, not a
/// direct sweep call), and with a `Flatten` loss action the reduce-only MARKET flatten is journaled
/// write-ahead as a `MarginCallLiquidate` record (same shape + replay contract as a margin call) —
/// carrying, since journal v14, the OWNING mount id, which is what lets a restore book its fill into
/// that mount's ledger rather than the residual row.
#[test]
fn mount_budget_flatten_fires_at_bar_boundary_and_is_journaled() {
    let dir = budget_journal_dir();
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: Some(50.0),
                max_notional: None,
                loss_action: vike_model::MountLossAction::Flatten,
                max_leverage: None,
            },
        ),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig::at(dir.to_path_buf())),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;

    // A rests an order + takes a long 1 @ 100.
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_a = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), "BTCUSDT", 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    // crash the board mark to 40 (top of the resolve chain, robust), then let a CLOSED BAR drive
    // drive_strategy so the budget sweep runs AT THE BOUNDARY (no direct sweep call) and latches
    // (A's long 1 @ 100 marks -60 loss > 50) + flattens.
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        2,
    );
    core.dispatch(Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar: flat_bar_unit_volume(60_000, 40.0),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
    assert!(core.hot.mount_latched[0], "the latch must fire at the per-closed-bar boundary");
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_a),
        "and cancel the resting order"
    );

    // a reduce-only MARKET flatten (sell 1 to close the long) was submitted...
    let flat = core
        .hot
        .engine
        .client
        .submissions
        .iter()
        .find(|r| r.reduce_only && r.order_type == vike_model::OrderType::Market)
        .expect("a reduce-only flatten market was submitted");
    assert_eq!(flat.symbol, "BTCUSDT");
    assert!((flat.qty - 1.0).abs() < 1e-12);
    assert_eq!(flat.side, vike_model::closing_side(1.0), "sell to close a long");

    // ...and it was journaled WRITE-AHEAD as a MarginCallLiquidate record. Flush + DROP the core
    // (releasing the journal's file handle + single-writer lock) BEFORE reading, so `read_all` never
    // races the live writer's open handle (Windows exclusive-open safety).
    crate::testkit::waiting_out_stalls(|| core.cold.journal.get_mut().unwrap().flush()).unwrap();
    drop(core);
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let want_mount = vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m");
    assert!(
        records.iter().any(|r| matches!(
            r,
            vike_journal::JournalRecord::MarginCallLiquidate { request: req, mount_id, .. }
                if req.reduce_only && req.symbol == "BTCUSDT" && req.order_type == vike_model::OrderType::Market
                    // v14: the OWNING mount rides the record, so the restore-side
                    // `fold_order_client_id_mounts` credits this order to the mount that released it instead
                    // of leaving it — and its realized loss — in the residual row.
                    && mount_id.map(|m| m.name()) == Some(want_mount.as_str())
        )),
        "the flatten must be journaled write-ahead, naming mount `{want_mount}`: {records:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// D6 on the latch takes only the latched mount's own (`cold/closes.rs`'s `take_resting_closes`, its `owner`;
/// decision 0249: every other owner keeps trading): the operator's unflagged take-profit sell 1 rests beside the
/// mount's long 1 on the sim venue (whose row clips nothing). It is not the mount's, so neither the latch's own cancel
/// nor its flatten's take touches it; the flatten still goes.
#[test]
fn mount_budget_flatten_leaves_another_owners_take_profit() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: Some(50.0),
                max_notional: None,
                loss_action: vike_model::MountLossAction::Flatten,
                max_leverage: None,
            },
        ),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id_a = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), "BTCUSDT", 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.apply_intent(
        vike_model::OrderIntent::Submit(Box::new(vike_model::OrderRequest {
            order_client_id: key("tp"),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(150.0),
            ..Default::default()
        })),
        1,
    );
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        2,
    );
    core.sweep_mount_budgets(3);

    assert!(core.hot.mount_latched[0], "A breached max_loss -> latched");
    assert!(
        !core.hot.engine.client.cancels.iter().any(|c| c == "tp"),
        "the operator's take-profit is not the latched mount's: {:?}",
        core.hot.engine.client.cancels
    );
    assert!(core.cold.takes.is_empty(), "the latch's close took nothing");
    let flat = core
        .hot
        .engine
        .client
        .submissions
        .iter()
        .rposition(|r| r.reduce_only && r.order_type == vike_model::OrderType::Market)
        .expect("a reduce-only flatten market was submitted");
    assert!((core.hot.engine.client.submissions[flat].qty - 1.0).abs() < 1e-12);
}

/// Two mounts long on one symbol of the sim venue (whose row clips nothing), A 3 and B 7 (the account long 10), a PLAIN
/// sell stop of `stop` armed for A, and A's budget breached: A is latched and its flatten of 3 sent. The latch's own
/// cancel leaves the plain arm (it ends only core-held rows), so its flatten's take judges it.
fn two_mounts_one_latched(stop: f64) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        extra_mounts: vec![Mount { interval: "5m".into(), ..budget_mount("BTCUSDT") }],
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: Some(50.0),
                max_notional: None,
                loss_action: vike_model::MountLossAction::Flatten,
                max_leverage: None,
            },
        ),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    let share = |size| vike_execution::MountAttribution {
        size,
        average_price: 100.0,
        ..Default::default()
    };
    core.hot.mount_attribution[0] = share(3.0);
    core.hot.mount_attribution[1] = share(7.0);
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.apply_intent(
        vike_model::OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: stop,
            price: Some(30.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        1,
    );
    let arms = &core.cold.emulated.order_emulation_arms;
    let arm = arms.values().flat_map(|b| b.iter().map(|(k, _)| k)).next();
    let arm = arm.expect("PREMISE: the stop is armed");
    // armed for A: the latch's take is A's own
    core.cold.emulated.route_mut(arm).expect("its row").mount = Some(0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        2,
    );
    core.sweep_mount_budgets(3);
    assert!(core.hot.mount_latched[0] && !core.hot.mount_latched[1], "A latched, B trading");
    core
}

/// The sizes of the arms the core's book holds.
fn arm_sizes(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<f64> {
    core.cold
        .emulated
        .order_emulation_arms
        .values()
        .flat_map(|b| b.iter().map(|(_, a)| a.order.size))
        .collect()
}

/// **The per-owner law on the latch's take** (I1): A's stop of 3 is measured against A's own share of 3, which its
/// flatten closes whole, so it is taken. Against the account's long 10 it was kept (B's 7 absorbed it), and once A's
/// flatten filled it would have fired a sell of 3 booked to A: A short 3, B's long 7 a long 4.
#[test]
fn a_latched_mounts_flatten_takes_its_own_stop_against_its_own_share() {
    let core = two_mounts_one_latched(3.0);
    assert!(arm_sizes(&core).is_empty(), "A's stop is taken: {:?}", core.hot.recent);
    assert_eq!(core.cold.takes.len(), 1, "kept with A's close");
    assert_eq!(
        core.hot.mount_attribution[1].size.to_bits(),
        7.0_f64.to_bits(),
        "B's share untouched"
    );
}

/// **A failed latch flatten puts back at most the mount's own share** (I1, the put-back): A's stop of 5 is taken, the
/// venue refuses A's flatten, and the stop goes back cut to A's 3, never to what the account's long 10 would hold.
#[test]
fn a_latched_mounts_failed_flatten_puts_its_stop_back_at_most_its_own_share() {
    let mut core = two_mounts_one_latched(5.0);
    assert!(arm_sizes(&core).is_empty(), "PREMISE: A's stop is taken");
    let leg = live_flatten(&core);
    venue_rejects(&mut core, &leg);
    core.settle_takes(4);
    assert_eq!(arm_sizes(&core), [3.0], "back at A's own share");
}

/// A's failed latch take (above, its stop of 5 taken, the flatten refused) restored after a restart in which A, a
/// runtime mount, has no slot yet: the boot's slots are a stand-in's and B's. The slots A has once it is mounted again.
fn restored_before_its_mount(core: &mut CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    let leg = live_flatten(core);
    venue_rejects(core, &leg);
    let rows = core.takes_for_snap();
    assert!(rows.len() == 1 && rows[0].owner.is_some(), "PREMISE: A's take: {rows:?}");
    core.cold.takes.clear();
    let slots: Vec<String> = core.hot.mount_ids.names().into_iter().map(String::from).collect();
    let boot = [String::from("not-mounted-yet"), slots[1].clone()];
    core.hot.mount_ids = crate::runtime::core_thread::MountIds::of_slots(&boot);
    core.restore_takes(rows);
    slots
}

/// **A restored latch take of a runtime mount waits for its mount** (M4): A is mounted again only after the boot, so
/// meanwhile its take is never measured against the account's long 10; once A has its slot, the stop goes back at A's
/// own share of 3.
#[test]
fn a_restored_latch_take_waits_for_its_runtime_mount_and_puts_back_at_its_own_share() {
    let mut core = two_mounts_one_latched(5.0);
    let slots = restored_before_its_mount(&mut core);
    core.settle_takes(4);
    assert!(
        arm_sizes(&core).is_empty(),
        "nothing put back by the account's book: {:?}",
        core.hot.recent
    );
    assert_eq!(core.cold.takes.len(), 1, "it waits for A");
    core.hot.mount_ids = crate::runtime::core_thread::MountIds::of_slots(&slots);
    core.settle_takes(5);
    assert_eq!(arm_sizes(&core), [3.0], "back at A's own share");
}

/// **One whose mount never comes back puts nothing back at the bound** (M3, M4): A's share is not known, so its stop is
/// never sized by the account's book. ONE note of its own names it, with no figure of what is open.
#[test]
fn a_restored_latch_take_whose_mount_never_comes_back_puts_nothing_back_at_the_bound() {
    use crate::runtime::test_support::said_note;
    let mut core = two_mounts_one_latched(5.0);
    restored_before_its_mount(&mut core);
    core.settle_takes(4);
    // the stuck-order watchdog's last resort at the shipped defaults
    core.settle_takes(4 + 60_000);
    assert!(arm_sizes(&core).is_empty(), "{:?}", core.hot.recent);
    let gone = said_note(&core, "core.order.flatten.closes_owner_gone");
    assert_eq!(gone.len(), 1, "the stop: {:?}", core.hot.recent);
    let lost = said_note(&core, "core.order.flatten.protection_lost");
    assert!(lost.is_empty(), "no figure of the account's book: {:?}", core.hot.recent);
    assert!(core.cold.takes.is_empty());
}

/// **A latched mount's failed flatten puts back its own share beside another owner's close** (the per-owner law,
/// `closes_room`): A's stop of 5 is taken and the venue refuses A's flatten while the operator's flatten of the account's
/// long 10 is out. Another owner's close is never counted for A, so A's stop goes back at A's own share of 3, named cut.
/// That the operator's close may then leave it on a flat book is the owner's manual-close ruling's case (not coded yet).
#[test]
fn a_latched_mounts_failed_flatten_puts_back_its_own_share_beside_another_owners_close() {
    use crate::runtime::test_support::{param, said_note};
    let mut core = two_mounts_one_latched(5.0);
    let leg = live_flatten(&core);
    venue_rejects(&mut core, &leg);
    let operator = vike_model::OrderIntent::Flatten {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    };
    core.apply_intent(operator, 4);
    let out = core.closes_in_flight(0, "BTCUSDT", -1, None);
    assert!((out - 10.0).abs() < 1e-9, "PREMISE: the account's close of 10 is out: {out}");
    core.settle_takes(5);
    assert_eq!(arm_sizes(&core), [3.0], "back at A's own share: {:?}", core.hot.recent);
    let lost = said_note(&core, "core.order.flatten.protection_lost");
    assert!(
        lost.len() == 1
            && param(&lost[0], "open") == "3"
            && param(&lost[0], "orders").ends_with("(cut to 3)"),
        "A's stop, cut to A's share: {:?}",
        core.hot.recent
    );
}
