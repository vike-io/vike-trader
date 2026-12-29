//! The published mount rows are REUSED between publishes while nothing in them moved, and never
//! stale — the regression gates for `crates/vike-core/src/runtime/cold/mount_rows.rs`.
//!
//! - one test per `MountView` field that moves only that field's source and asserts the NEXT publish
//!   carries it (position, realized PnL, unrealized PnL and notional, the residual row, `latched`,
//!   `stopped` and its cause, `budget`, `ready`, `params`), plus the cases the numbers cannot show (a
//!   mount swapped for another with identical numbers, a slot lost without a recompute);
//! - a seeded property test holding every published list bit-equal to a fresh `mount_views()` build
//!   over random event sequences, and requiring reuse whenever no row moved.
//!
//! White-box, in-crate like `runtime_mount_tests` (`use super::*` re-exports the runtime module);
//! the mount commands and the quoter factory are that suite's own helpers.

use super::runtime_mount_tests::{
    Step, mount_command, order_client_id_fill, quoter_factory, spec, unmount_command,
};
use super::*;
use crate::runtime::test_support::{core_with, order_client_id_of, publish_now};
use crate::testkit::mount_of;
use std::sync::Mutex as TestMutex;
use vike_execution::MountSpec;
use vike_execution::testing::{Lcg, RecordingClient};
use vike_model::StrategyParams;
use vike_model::SymbolId;
use vike_model::events::FillEvent;
use vike_order_sessions::OrderSessions;

// ---- the published mount rows are REUSED between publishes while nothing in them moved ----------
//
// `CoreThread::publish` hands the snapshot the same mount-row list again when no row's NUMBERS
// changed. The risk of that is exactly one thing: a STALE row, a field that moved without the cache
// noticing. So every `MountView` field has a test that moves only its own source and asserts the
// NEXT publish carries it, and the property test at the end holds the published list equal to a
// fresh `mount_views()` build after every step of a random event sequence. Every comparison is on
// bits (`to_bits`) for the `f64`s.

/// A mount whose live params sit in a cell the test owns, so a re-tune is visible to `params()` the
/// way `Command::UpdateParams` makes it. Quotes once per feed status so a test can mint an order client id.
struct Tunable {
    params: Arc<TestMutex<Option<StrategyParams>>>,
}

impl Strategy<LiveBroker<'_>> for Tunable {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        vike_model::OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
    }

    fn on_strategy_params(&mut self, _broker: &mut LiveBroker, params: &StrategyParams) {
        *self.params.lock().unwrap() = Some(params.clone());
    }

    fn params(&self) -> Option<StrategyParams> {
        self.params.lock().unwrap().clone()
    }
}

/// An `Xemm` params bag whose only distinguishing knob is `qty`.
fn tuned(qty: f64) -> StrategyParams {
    StrategyParams::Xemm(vike_model::XemmParams { qty, ..vike_model::XemmParams::default() })
}

/// Re-tune the ONE mount on `(sim, symbol, 1m)` the way an unaddressed `Command::UpdateParams`
/// does (`mount_id: None`; refused, and nothing retuned, when two mounts share the triple).
fn retune(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    symbol: &str,
    params: StrategyParams,
) {
    core.drive_strategy_params(&ParamsUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        mount_id: None,
        params,
    });
}

/// A core with TWO live mounts (`sim` BTCUSDT slot 0, ETHUSDT slot 1), so the published list is
/// `[mount 0, mount 1, residual]`. `readiness_gate` seeds both Pending (and a Pending mount's
/// quote is discarded, so only a gate-off core has minted an order client id for [`order_client_id_of`]). The feed has been
/// told live.
fn two_tunable_mounts(readiness_gate: bool) -> CoreThread<RecordingClient<OrderSessions>> {
    let mount = |symbol: &str| {
        mount_of(
            vike_model::Venue::Sim,
            symbol,
            "1m",
            Box::new(Tunable { params: Arc::new(TestMutex::new(None)) }),
        )
    };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        readiness_gate,
        strategy: Some(mount("BTCUSDT")),
        extra_mounts: vec![mount("ETHUSDT")],
        strategy_factory: Some(tunable_factory()),
        ..CoreConfig::default()
    });
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.hot.engine.collect_applied_fills = true;
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    core
}

/// Whether two snapshots share ONE mount-row list (the same allocation), not merely equal rows.
fn share_rows(a: &CoreSnapshot, b: &CoreSnapshot) -> bool {
    std::ptr::eq(a.mounts.as_ptr(), b.mounts.as_ptr())
}

/// The first field in which two rows differ, with the floats compared on BITS (`-0.0` differs from
/// `0.0`) and `budget`/`params` on their `Debug` text (which prints every float exactly).
///
/// Both rows are destructured EXHAUSTIVELY: a field added to `MountView` stops this compiling until
/// somebody decides how it is compared, so a new field cannot be skipped silently.
fn row_diff(got: &MountView, want: &MountView) -> Option<&'static str> {
    let MountView {
        kind: g_kind,
        mount_id: g_mount_id,
        venue: g_venue,
        symbol: g_symbol,
        interval: g_interval,
        ready: g_ready,
        position: g_position,
        realized_pnl: g_realized,
        unrealized_pnl: g_unrealized,
        notional: g_notional,
        budget: g_budget,
        latched: g_latched,
        stopped: g_stopped,
        params: g_params,
        currency: g_ccy,
        legs: g_legs,
    } = got;
    let MountView {
        kind: w_kind,
        mount_id: w_mount_id,
        venue: w_venue,
        symbol: w_symbol,
        interval: w_interval,
        ready: w_ready,
        position: w_position,
        realized_pnl: w_realized,
        unrealized_pnl: w_unrealized,
        notional: w_notional,
        budget: w_budget,
        latched: w_latched,
        stopped: w_stopped,
        params: w_params,
        currency: w_ccy,
        legs: w_legs,
    } = want;
    if g_kind != w_kind {
        return Some("kind");
    }
    if g_mount_id != w_mount_id {
        return Some("mount_id");
    }
    if g_venue != w_venue {
        return Some("venue");
    }
    if g_symbol != w_symbol {
        return Some("symbol");
    }
    if g_interval != w_interval {
        return Some("interval");
    }
    if g_ready != w_ready {
        return Some("ready");
    }
    for (name, g, w) in [
        ("position", g_position, w_position),
        ("realized_pnl", g_realized, w_realized),
        ("unrealized_pnl", g_unrealized, w_unrealized),
        ("notional", g_notional, w_notional),
    ] {
        if g.to_bits() != w.to_bits() {
            return Some(name);
        }
    }
    if format!("{g_budget:?}") != format!("{w_budget:?}") {
        return Some("budget");
    }
    if g_latched != w_latched {
        return Some("latched");
    }
    if g_stopped != w_stopped {
        return Some("stopped");
    }
    if format!("{g_params:?}") != format!("{w_params:?}") {
        return Some("params");
    }
    if g_ccy != w_ccy {
        return Some("currency");
    }
    // By content: the legs are fixed at mount, and a cold rebuild may hand the same legs a new `Arc`.
    if g_legs != w_legs {
        return Some("legs");
    }
    None
}

/// Every field of every row equal (see [`row_diff`]); `what` names the step in a failure.
fn assert_rows_equal(what: &str, got: &[MountView], want: &[MountView]) {
    assert_eq!(got.len(), want.len(), "{what}: row count: {got:?} vs {want:?}");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        if let Some(field) = row_diff(g, w) {
            panic!("{what}: row {i} differs in `{field}`: {g:?} vs {w:?}");
        }
    }
}

/// Whether two lists are the same rows in every field (see [`row_diff`]).
fn rows_identical(a: &[MountView], b: &[MountView]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| row_diff(x, y).is_none())
}

/// The published list is what a FRESH build produces right now.
fn assert_published_is_fresh(
    what: &str,
    core: &CoreThread<RecordingClient<OrderSessions>>,
    snap: &CoreSnapshot,
) {
    assert_rows_equal(what, &snap.mounts, &core.mount_views());
}

/// Fold a fill for `order_client_id` on mount `slot` (minting its attribution) and dispatch it.
fn fill_for_mount(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    slot: usize,
    order_client_id: &str,
    side: i32,
    qty: f64,
    px: f64,
) {
    core.set_mount_of_name(&oid(order_client_id), slot);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id, side, qty, px)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
}

#[test]
fn a_publish_with_nothing_changed_reuses_the_mount_rows() {
    let mut core = two_tunable_mounts(false);
    let first = publish_now(&mut core);
    let second = publish_now(&mut core);
    assert_eq!(first.mounts.len(), 3, "two mounts and the residual row");
    assert!(share_rows(&first, &second), "nothing moved, so the same row list is published again");
    assert!(Arc::ptr_eq(&first.mounts, &second.mounts), "...and it is one `Arc`, not a copy");
    assert_published_is_fresh("reused", &core, &second);
}

/// A core with no mount publishes ONE shared empty list: the N=0 publish allocates nothing for it.
#[test]
fn a_mountless_core_publishes_one_shared_empty_row_list() {
    let mut core = core_with(CoreConfig::default());
    let first = publish_now(&mut core);
    let second = publish_now(&mut core);
    assert!(first.mounts.is_empty() && second.mounts.is_empty(), "no mount, no residual row");
    assert!(Arc::ptr_eq(&first.mounts, &second.mounts), "the empty list is shared, not rebuilt");
}

#[test]
fn a_fill_moves_the_position_row_on_the_next_publish() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    let order_client_id = order_client_id_of(&core, 0);
    fill_for_mount(&mut core, 0, order_client_id.as_str(), 1, 3.0, 100.0);
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a fill must not be served the cached rows");
    assert_eq!(after.mounts[0].position, 3.0, "the fill's position reached the row");
    assert_eq!(after.mounts[1].position, 0.0, "the other mount's row is untouched");
    assert_published_is_fresh("after a fill", &core, &after);
}

#[test]
fn a_mark_move_moves_unrealized_pnl_and_notional_only() {
    let mut core = two_tunable_mounts(false);
    let order_client_id = order_client_id_of(&core, 0);
    fill_for_mount(&mut core, 0, order_client_id.as_str(), 1, 3.0, 100.0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        110.0,
        1,
    );
    let before = publish_now(&mut core);
    assert_eq!(before.mounts[0].unrealized_pnl, 30.0, "3 long, 100 -> 110");
    assert_eq!(before.mounts[0].notional, 330.0);

    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        120.0,
        2,
    );
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a mark move must not be served the cached rows");
    assert_eq!(after.mounts[0].position, 3.0, "the position did not move");
    assert_eq!(after.mounts[0].unrealized_pnl, 60.0, "3 long, 100 -> 120");
    assert_eq!(after.mounts[0].notional, 360.0);
    assert_published_is_fresh("after a mark move", &core, &after);
}

#[test]
fn a_realized_close_moves_the_realized_pnl_row() {
    let mut core = two_tunable_mounts(false);
    let order_client_id = order_client_id_of(&core, 0);
    fill_for_mount(&mut core, 0, order_client_id.as_str(), 1, 3.0, 100.0);
    let before = publish_now(&mut core);
    fill_for_mount(&mut core, 0, "close-0", -1, 3.0, 110.0);
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a realized close must not be served the cached rows");
    assert_eq!(after.mounts[0].realized_pnl, 30.0, "3 x (110 - 100), no commissions");
    assert_eq!(after.mounts[0].position, 0.0);
    assert_published_is_fresh("after a close", &core, &after);
}

/// An UNATTRIBUTED round trip (an operator ticket: its order client ids were never minted by a mount) moves the
/// RESIDUAL row alone, which the cache must notice although no mount row changed.
#[test]
fn an_unattributed_fill_moves_only_the_residual_row() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    for (order_client_id, side, px) in [("manual-1", 1, 100.0), ("manual-2", -1, 120.0)] {
        core.hot.bus.publish(
            Event::Fill(order_client_id_fill(order_client_id, side, 1.0, px)),
            &mut core.hot.engine,
        );
    }
    core.dispatch_applied_fills();
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "the residual moved, so the list is rebuilt");
    let residual = after.mounts.last().expect("residual row");
    assert_eq!(residual.kind, vike_execution::MountViewKind::Residual);
    assert_eq!(residual.realized_pnl, 20.0, "the manual ticket's +20 belongs to no mount");
    assert_eq!(after.mounts[0].realized_pnl, 0.0);
    assert_published_is_fresh("after an unattributed fill", &core, &after);
}

#[test]
fn a_budget_latch_moves_the_latched_row() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    core.hot.mount_latched[1] = true;
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a latch must not be served the cached rows");
    assert!(!after.mounts[0].latched && after.mounts[1].latched);
    assert_published_is_fresh("after a latch", &core, &after);
}

/// A stop moves the stopped row, and so does its CAUSE alone (`mount_stop_cause`): the not-active policy's stop, then
/// the operator's (`ParkedMount::unmounted`), then his stop-and-close closing the mount (`unmount_closes`).
#[test]
fn a_stop_and_its_cause_move_the_stopped_row() {
    use vike_execution::MountStopCause;
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    core.hot.mount_policy[1].stopped = true;
    let policy = publish_now(&mut core);
    assert!(!share_rows(&before, &policy), "a stop must not be served the cached rows");
    assert_eq!(
        (policy.mounts[0].stopped, policy.mounts[1].stopped),
        (None, Some(MountStopCause::Policy))
    );
    assert_published_is_fresh("after a policy stop", &core, &policy);

    let id = core.hot.mount_ids.slot(1);
    core.cold.parked_mounts.get_or_default(id).unmounted = true;
    let operator = publish_now(&mut core);
    assert!(!share_rows(&policy, &operator), "the cause alone moved");
    assert_eq!(operator.mounts[1].stopped, Some(MountStopCause::Operator));
    assert_published_is_fresh("after the operator's stop", &core, &operator);

    core.cold.unmount_closes.with(&mut core.rare, |c| c.push((1, UnmountStage::Closing)));
    let closing = publish_now(&mut core);
    assert!(!share_rows(&operator, &closing), "the cause alone moved");
    assert_eq!(closing.mounts[1].stopped, Some(MountStopCause::Closing));
    assert_published_is_fresh("after the stop-and-close began", &core, &closing);
}

#[test]
fn a_budget_change_moves_the_budget_row() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    let budget = MountBudget {
        max_loss: Some(5.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: None,
    };
    core.cold.mount_budget.with(&mut core.rare, |m| m.0[0] = Some(budget));
    // the gate a mount door raises with an active budget (`recompute_mount_gates`)
    core.rare |= RARE_MOUNT_BUDGET;
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a budget change must not be served the cached rows");
    assert_eq!(after.mounts[0].budget, Some(budget));
    assert_eq!(after.mounts[1].budget, None);
    assert_published_is_fresh("after a budget", &core, &after);

    let wider = MountBudget { max_loss: Some(5.0), max_notional: Some(1.0), ..budget };
    core.cold.mount_budget.with(&mut core.rare, |m| m.0[0] = Some(wider));
    let wider_pub = publish_now(&mut core);
    assert_eq!(wider_pub.mounts[0].budget, Some(wider), "ONE arm of the budget moved");
    assert_published_is_fresh("after the second budget", &core, &wider_pub);

    // The leverage arm alone moving is a change too (`same_budget` compares it on bits).
    let capped = MountBudget { max_leverage: Some(3.0), ..wider };
    core.cold.mount_budget.with(&mut core.rare, |m| m.0[0] = Some(capped));
    let capped_pub = publish_now(&mut core);
    assert!(!share_rows(&wider_pub, &capped_pub), "a leverage cap must not be served the cache");
    assert_eq!(capped_pub.mounts[0].budget, Some(capped), "the leverage arm moved");
    assert_published_is_fresh("after the leverage cap", &core, &capped_pub);
}

#[test]
fn readiness_moves_the_ready_row() {
    let mut core = two_tunable_mounts(true);
    let before = publish_now(&mut core);
    assert!(!before.mounts[0].ready && !before.mounts[1].ready, "both Pending");
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        99.0,
        101.0,
        0,
    );
    core.maintain_mount_readiness(0);
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after), "a readiness flip must not be served the cached rows");
    assert!(after.mounts[0].ready, "slot 0's symbol priced, so it is Ready");
    assert!(!after.mounts[1].ready, "slot 1's symbol is still unpriced");
    assert_published_is_fresh("after readiness", &core, &after);
}

#[test]
fn a_live_retune_moves_the_params_row() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    assert_eq!(before.mounts[0].params, None);
    retune(&mut core, "BTCUSDT", tuned(1.0));
    let first = publish_now(&mut core);
    assert!(!share_rows(&before, &first), "a re-tune must not be served the cached rows");
    assert_eq!(first.mounts[0].params, Some(tuned(1.0)));
    assert_eq!(first.mounts[1].params, None, "the other mount was not addressed");
    retune(&mut core, "BTCUSDT", tuned(2.0));
    let second = publish_now(&mut core);
    assert_eq!(second.mounts[0].params, Some(tuned(2.0)), "a second re-tune, same variant");
    assert_published_is_fresh("after a re-tune", &core, &second);
}

/// A mount and an unmount change the LIST (rows appear, vanish, move against the residual), which
/// no row's numbers can show: `recompute_mount_gates` bumps the counter the cache keys on.
#[test]
fn a_runtime_mount_and_unmount_change_the_published_list() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    let empty = publish_now(&mut core);
    assert!(empty.mounts.is_empty(), "no mount, no residual row");

    core.dispatch(mount_command(spec("rt-a")));
    let one = publish_now(&mut core);
    assert_eq!(one.mounts.len(), 2, "the mount and the residual");
    assert_published_is_fresh("after a mount", &core, &one);

    core.dispatch(mount_command(MountSpec { symbol: "ETHUSDT".into(), ..spec("rt-b") }));
    let two = publish_now(&mut core);
    assert_eq!(two.mounts.len(), 3);
    assert_eq!(two.mounts[1].symbol, "ETHUSDT", "the new mount sits before the residual");
    assert_published_is_fresh("after a second mount", &core, &two);

    core.dispatch(unmount_command("rt-a"));
    let after_unmount = publish_now(&mut core);
    assert_eq!(after_unmount.mounts.len(), 2, "the tombstoned mount's row is gone");
    assert_eq!(after_unmount.mounts[0].symbol, "ETHUSDT");
    assert_published_is_fresh("after an unmount", &core, &after_unmount);

    core.dispatch(unmount_command("rt-b"));
    let none = publish_now(&mut core);
    assert!(none.mounts.is_empty(), "the last mount went, and the residual row with it");
}

/// A slot a strategy-hook panic leaves `None` takes NO recompute with it, so the cache cannot rely
/// on the counter: the live-slot count alone must give the list up.
#[test]
fn a_slot_lost_without_a_recompute_drops_its_row() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    core.hot.mounts[1] = None;
    let after = publish_now(&mut core);
    assert!(!share_rows(&before, &after));
    assert_eq!(after.mounts.len(), 2, "one mount and the residual");
    assert_published_is_fresh("after a lost slot", &core, &after);
}

/// A mount factory that builds a [`Tunable`] for every spec, so a test can mount at runtime.
fn tunable_factory() -> StrategyFactory {
    Box::new(|_spec: &MountSpec| {
        Ok((Box::new(Tunable { params: Arc::new(TestMutex::new(None)) }), None))
    })
}

/// REALIZED PnL alone: a position opened AND closed on one mount between two publishes (one drained
/// burst of fills). Afterwards position, unrealized PnL and notional are back at `0`, and the
/// residual row is unchanged (the account and the mount moved by the same amount), so the mount's
/// `realized_pnl` is the ONLY number that moved. A reuse check that skipped it would serve the old
/// `0.0`.
#[test]
fn a_position_opened_and_closed_between_publishes_moves_only_realized_pnl() {
    let mut core = two_tunable_mounts(false);
    let before = publish_now(&mut core);
    core.set_mount_of_name(&oid("open-0"), 0);
    core.set_mount_of_name(&oid("close-0"), 0);
    core.hot
        .bus
        .publish(Event::Fill(order_client_id_fill("open-0", 1, 1.0, 100.0)), &mut core.hot.engine);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill("close-0", -1, 1.0, 110.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    let after = publish_now(&mut core);

    let (b, a) = (&before.mounts[0], &after.mounts[0]);
    // the premise: nothing else moved
    assert_eq!(a.position.to_bits(), b.position.to_bits(), "flat again");
    assert_eq!(a.unrealized_pnl.to_bits(), b.unrealized_pnl.to_bits());
    assert_eq!(a.notional.to_bits(), b.notional.to_bits());
    let (b_res, a_res) = (before.mounts.last().unwrap(), after.mounts.last().unwrap());
    assert_eq!(a_res.realized_pnl.to_bits(), b_res.realized_pnl.to_bits(), "residual unchanged");
    assert_eq!(after.mounts[1].realized_pnl.to_bits(), before.mounts[1].realized_pnl.to_bits());
    // the claim
    assert_eq!(a.realized_pnl, 10.0, "1 x (110 - 100), no commissions");
    assert!(!share_rows(&before, &after), "a realized gain must not be served the cached rows");
    assert_published_is_fresh("after open + close", &core, &after);
}

/// The LIST changes while every number stays put: mount A is unmounted and a flat mount B on another
/// symbol is mounted between two publishes. The live count is the same and every number is
/// identical (all zero, ready, no params), so only the epoch `recompute_mount_gates` bumps can tell
/// the cache that the row now describes a different mount.
#[test]
fn swapping_a_mount_for_one_with_identical_numbers_changes_the_published_row() {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(tunable_factory()),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    let before = publish_now(&mut core);
    assert_eq!(before.mounts.len(), 2, "the mount and the residual");
    assert_eq!(before.mounts[0].symbol, "BTCUSDT");

    core.dispatch(unmount_command("rt-a"));
    core.dispatch(mount_command(MountSpec { symbol: "ETHUSDT".into(), ..spec("rt-b") }));
    let after = publish_now(&mut core);

    // the premise: same live count, every NUMBER of the row identical
    assert_eq!(after.mounts.len(), before.mounts.len());
    let (b, a) = (&before.mounts[0], &after.mounts[0]);
    assert_eq!(
        [a.position, a.realized_pnl, a.unrealized_pnl, a.notional].map(f64::to_bits),
        [b.position, b.realized_pnl, b.unrealized_pnl, b.notional].map(f64::to_bits),
    );
    assert!(a.ready == b.ready && a.latched == b.latched && a.budget == b.budget);
    assert!(a.params == b.params);
    // the claim
    assert_eq!(a.symbol, "ETHUSDT", "the published row is the NEW mount");
    assert!(!share_rows(&before, &after), "a swapped mount must not be served the cached rows");
    assert_published_is_fresh("after a swap", &core, &after);
}

/// A random order side off `rng`: buy or sell, evenly.
fn side(rng: &mut Lcg) -> i32 {
    if rng.below(2) == 0 { 1 } else { -1 }
}

/// The symbols the property test's mounts and marks draw from.
const SYMBOLS: [&str; 3] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"];

/// What the property test has done so far: ids to keep fills and mounts unique, and which mounts a
/// later unmount can name.
struct World {
    minted: u64,
    mounted: u64,
    live: Vec<String>,
}

/// ONE random event on the core: a fill on any slot (a dead slot's too), a mark move, a latch, a
/// budget, a re-tune, an unattributed fill, a readiness flip, a runtime mount (a stopped id's again where its share is
/// parked) or an unmount.
fn random_event(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    rng: &mut Lcg,
    world: &mut World,
    step: i64,
) {
    let symbol = SYMBOLS[rng.below(3) as usize];
    match rng.below(12) {
        0..=2 => {
            let slot = rng.below(core.hot.mounts.len() as u64) as usize;
            world.minted += 1;
            let (side, px) = (side(rng), 90.0 + rng.below(40) as f64);
            fill_for_mount(core, slot, &format!("p{}", world.minted), side, 1.0, px);
        }
        3 | 4 => {
            let px = 90.0 + rng.below(40) as f64;
            core.hot.engine.price_board.set_mark(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, symbol),
                px,
                step,
            );
        }
        5 => {
            let slot = rng.below(core.hot.mounts.len() as u64) as usize;
            core.hot.mount_latched[slot] = !core.hot.mount_latched[slot];
        }
        6 => {
            let slot = rng.below(core.hot.mounts.len() as u64) as usize;
            let budget = match rng.below(3) {
                0 => None,
                1 => Some(MountBudget {
                    max_loss: Some(rng.below(9) as f64),
                    max_notional: None,
                    loss_action: vike_model::MountLossAction::CancelOnly,
                    max_leverage: None,
                }),
                // The fields draw in the order written: the notional first, then the mode.
                _ => Some(MountBudget {
                    max_notional: Some(rng.below(9) as f64),
                    loss_action: if rng.below(2) == 0 {
                        vike_model::MountLossAction::Flatten
                    } else {
                        vike_model::MountLossAction::CancelOnly
                    },
                    max_loss: None,
                    max_leverage: None,
                }),
            };
            core.cold.mount_budget.with(&mut core.rare, |m| m.0[slot] = budget);
            // the gate a mount door raises with an active budget (`recompute_mount_gates`)
            if budget.as_ref().is_some_and(vike_risk::budget::is_active) {
                core.rare |= RARE_MOUNT_BUDGET;
            }
        }
        7 => {
            let qty = 1.0 + rng.below(4) as f64;
            retune(core, symbol, tuned(qty));
        }
        8 => {
            world.minted += 1;
            let side = side(rng);
            let fill = FillEvent {
                commission: rng.below(3) as f64,
                ..order_client_id_fill(&format!("m{}", world.minted), side, 1.0, 100.0)
            };
            core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
            core.dispatch_applied_fills();
        }
        9 => {
            core.hot.engine.price_board.set_quote(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, symbol),
                99.0,
                101.0,
                step,
            );
            core.maintain_mount_readiness(step);
        }
        10 => {
            // a stopped strategy's share parked on the symbol is taken back by a mount of its id; another id would be
            // refused there (decision 0113's verdict 5)
            let parked = (0..core.hot.mounts.len()).find(|&j| {
                let id = core.hot.mount_ids.slot(j);
                core.hot.mounts[j].is_none()
                    && core.cold.mount_vs[j].symbol.as_str() == symbol
                    && core.hot.mount_attribution[j].size.abs() > 1e-12
                    && core.hot.mount_ids.live_slot(id, &core.hot.mounts).is_none()
            });
            let id = match parked {
                Some(j) => core.hot.mount_ids.slot_name(j).to_string(),
                None => {
                    world.mounted += 1;
                    format!("rt-{}", world.mounted)
                }
            };
            core.dispatch(mount_command(MountSpec { symbol: symbol.into(), ..spec(&id) }));
            world.live.push(id);
        }
        _ => {
            if !world.live.is_empty() {
                let id = world.live.swap_remove(rng.below(world.live.len() as u64) as usize);
                core.dispatch(unmount_command(&id));
            }
        }
    }
}

/// PROPERTY: whatever happens, the published list equals a fresh build, and a publish after which
/// nothing a row shows has moved (and no mount came or went) publishes the SAME list again. Between
/// two publishes the test applies 0 to 3 random events (so a single-event bias cannot hide a case
/// where two changes cancel or compound), over an alphabet that includes events on both slots,
/// readiness flips and runtime mounts and unmounts. A seeded generator, not `proptest`: the steps
/// need the core's own state, and a failing seed replays from the step number in the message.
#[test]
fn the_published_mount_rows_always_equal_a_fresh_build() {
    for seed in [1_u64, 2, 3, 0x9E37_79B9_7F4A_7C15] {
        let mut rng = Lcg(seed);
        // the readiness gate ON, so a readiness flip is something that can happen
        let mut core = two_tunable_mounts(true);
        let mut world = World {
            minted: 0,
            mounted: 0,
            live: vec![
                vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m"),
                vike_model::mount_id_with(None, "sim", "ETHUSDT", "1m"),
            ],
        };
        let mut previous = publish_now(&mut core);
        let mut previous_epoch = core.cold.mount_epoch;
        let (mut reused, mut rebuilt) = (0, 0);
        for step in 0..400_i64 {
            let what = format!("seed {seed:#x} step {step}");
            let events = rng.below(4);
            for _ in 0..events {
                random_event(&mut core, &mut rng, &mut world, step);
            }
            let now = publish_now(&mut core);
            assert_published_is_fresh(&what, &core, &now);
            let unchanged = core.cold.mount_epoch == previous_epoch
                && rows_identical(&previous.mounts, &now.mounts);
            if events == 0 {
                assert!(unchanged, "{what}: no event, so no row can have moved");
            }
            if unchanged {
                assert!(
                    share_rows(&previous, &now),
                    "{what}: nothing moved, so the list is reused"
                );
                reused += 1;
            } else {
                rebuilt += 1;
            }
            previous = now;
            previous_epoch = core.cold.mount_epoch;
        }
        // the generator must exercise both outcomes, or the test proves little
        assert!(reused > 20 && rebuilt > 20, "seed {seed:#x}: reused {reused}, rebuilt {rebuilt}");
    }
}
