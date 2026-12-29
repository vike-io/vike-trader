//! The budget latch on the RISK CLOCK, and how much its flatten closes beside the margin call and a close in flight.

use super::*;
use crate::runtime::test_support::{MOUNT_BUDGET_NOTES, said_note, said_notes};
use vike_order_sessions::OrderSessions;

// ---- the budget latch on the RISK CLOCK (adversarial review, finding 3) --------------------------
//
// «what if the candles are 4h, you will check once per 4h?» holds for a mount's loss/notional budget as
// much as for the margin call: `sweep_mount_budgets` ran from `drive_strategy`'s closed bar alone. The
// clock now runs it too, priced and skipped by the same age bound (a stale mount is judged by its bars
// only), fire-once as ever (`mount_latched`).

/// The mount-budget notes said (`core.risk.mount_budget.*`).
fn budget_latch_notes(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    said_notes(core, &MOUNT_BUDGET_NOTES.map(NoteCoreRiskId::word)).len()
}

/// ⚠ **A mount's budget is judged by the CLOCK, between bars, once.** The mark crashes to 40 (A's long 1
/// at 100 is 60 down against a `max_loss` of 50), stamped 5 s before the sweep, and NO bar ever closes:
/// the first sweep latches the mount and cancels its own order; the next sweeps add nothing (fire-once).
#[test]
fn the_clock_latches_a_mounts_budget_breach_between_bars_once() {
    let mut core = clock_budget_core(false, None);
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(29_000);
    assert!(!core.hot.mount_latched[0], "not due before the interval");
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "latched by the clock: {:?}", core.hot.recent);
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id),
        "its own resting order, canceled"
    );
    let canceled = core.hot.engine.client.cancels.len();
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "a mount latch never touches the account"
    );
    core.drive_due_timers(61_000);
    assert_eq!(budget_latch_notes(&core), 1, "fire-once: {:?}", core.hot.recent);
    assert_eq!(core.hot.engine.client.cancels.len(), canceled, "…no second cancel");
}

/// The SAME staleness rule: a mount whose only price is older than the bound is not judged by the clock
/// (its closed bars still judge it), the skip is said once, and a fresh mark brings it back.
#[test]
fn the_clock_skips_a_stale_mounts_budget_and_judges_it_again_on_a_fresh_mark() {
    let mut core = clock_budget_core(false, None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        1,
    ); // stamped at t=1
    for now in [70_000, 101_000, 132_000] {
        core.drive_due_timers(now);
    }
    assert!(!core.hot.mount_latched[0], "no latch off a stale mark");
    let skips = |c: &CoreThread<RecordingClient<OrderSessions>>| {
        let mounted = [NoteCoreRiskId::SkipStaleMounted, NoteCoreRiskId::SkipStaleMountedLatch];
        said_notes(c, &mounted.map(NoteCoreRiskId::word)).len()
    };
    assert_eq!(skips(&core), 1, "said once: {:?}", core.hot.recent);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        162_500,
    );
    core.drive_due_timers(163_000);
    assert!(core.hot.mount_latched[0], "latched on the fresh mark");
}

/// The flatten is released by the clock exactly as by a bar: a reduce-only MARKET close of the mount's
/// attributed position, journaled WRITE-AHEAD as a `MarginCallLiquidate` naming the owning mount (so a
/// replay re-applies it and the restore books its fill into the mount's ledger).
#[test]
fn the_clocks_budget_flatten_is_journaled_with_its_mount() {
    let dir = budget_journal_dir();
    let mut core = clock_budget_core(true, Some(JournalConfig::at(dir.to_path_buf())));
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0]);
    let flat = core
        .hot
        .engine
        .client
        .submissions
        .iter()
        .find(|r| r.reduce_only && r.order_type == vike_model::OrderType::Market)
        .expect("a reduce-only flatten market was submitted by the clock");
    assert!((flat.qty - 1.0).abs() < 1e-12 && flat.side == vike_model::closing_side(1.0));
    crate::testkit::waiting_out_stalls(|| core.cold.journal.get_mut().unwrap().flush()).unwrap();
    drop(core);
    let want_mount = vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m");
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    assert!(
        records.iter().any(|r| matches!(
            r,
            vike_journal::JournalRecord::MarginCallLiquidate { request: req, mount_id, .. }
                if req.reduce_only && mount_id.map(|m| m.name()) == Some(want_mount.as_str())
        )),
        "the clock's flatten must be journaled write-ahead, naming mount `{want_mount}`: {records:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- a flatten beside the margin call must not close more than the position (second review, 1) ----
//
// One clock sweep runs the margin call, then the mount budgets. The margin call releases a reduce-only
// close of the engine's excess; the budget latch then flattens the mount's WHOLE attributed size. The gate
// nets in-flight reduce-only orders only against a FLAT book (`cover_position_size`), so on a non-flat
// book both are admitted, an async client has folded neither, and the two add up to more than the
// position. A venue that puts `reduce_only` on the wire trims the second; oanda, ig, fxcm, ibkr, ctrader
// and alpaca do not, and the position flips. `latch_mount` therefore flattens at most what the book still
// holds after the live reduce-only orders on that side (other than the latched mount's own, which it has
// just canceled). `RecordingClient` is the async client with no trim, which is the venue that cannot
// save the sum: it records every order and folds none.

/// ⚠ A long 10 at 100 on a seed of 100, the market at 94: the margin call breaches (equity 40 against a
/// maintenance of 47) and closes its excess, a part of the position; the mount's loss (60) is past its
/// budget (50) on the SAME tick, and the flatten that follows is clamped to what is left, so the two close
/// the position exactly and never more.
#[test]
fn a_margin_breach_and_a_budget_breach_on_one_tick_never_close_more_than_the_position() {
    let margin = Some(vike_model::MarginCallConfig::default());
    let mut core = clock_budget_core_sized(100.0, 10.0, margin, true, None);
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        94.0,
        25_000,
    );
    core.drive_due_timers(30_100);

    assert!(core.hot.mount_latched[0], "the mount is latched: {:?}", core.hot.recent);
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id),
        "…its orders canceled"
    );
    let (n, total) = reduce_only_sent(&core);
    assert_eq!(n, 2, "the margin call's close and the (clamped) flatten: {:?}", core.hot.recent);
    assert!(total <= 10.0 + 1e-9, "the closes must never exceed the 10 held, sent {total}");
    assert!((total - 10.0).abs() < 1e-9, "…and they close it, sent {total}");
}

/// The margin call alone already covers the whole position (the market at 90: equity 0 against a
/// maintenance of 45, every unit goes): the flatten has nothing left to close and is SKIPPED, said, while
/// the mount stays latched and its orders canceled.
#[test]
fn a_flatten_the_margin_call_already_covers_is_skipped_but_the_mount_stays_latched() {
    let margin = Some(vike_model::MarginCallConfig::default());
    let mut core = clock_budget_core_sized(100.0, 10.0, margin, true, None);
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        90.0,
        25_000,
    );
    core.drive_due_timers(30_100);

    assert!(core.hot.mount_latched[0], "latched: {:?}", core.hot.recent);
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id),
        "…its orders canceled"
    );
    let (n, total) = reduce_only_sent(&core);
    assert_eq!(n, 1, "only the margin call's close: {:?}", core.hot.recent);
    assert!((total - 10.0).abs() < 1e-9, "…which closes the 10 held, sent {total}");
    assert!(
        !said_note(&core, NoteCoreRiskId::MountFlattenSkipped.word()).is_empty(),
        "the skipped flatten is said: {:?}",
        core.hot.recent
    );
}

/// ⚠ A STOPPED account's mount is not latched, by either pass (second review, 3): the margin call skips a
/// retired engine, but the budget sweep did not, so it spent the mount's fire-once latch on a flatten the
/// core refuses (the account is not running), leaving the position for ever unjudged once the account
/// starts again. The closed-bar pass is covered by the same rule; no test pinned the old behaviour.
#[test]
fn a_stopped_accounts_mount_is_not_latched_by_either_pass() {
    let mut core = clock_budget_core(true, None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(0));
    core.sweep_mount_budgets(3); // the closed-bar pass
    core.drive_due_timers(30_100); // the clock
    assert!(
        !core.hot.mount_latched[0],
        "the latch is not spent on a stopped account: {:?}",
        core.hot.recent
    );
    assert_eq!(reduce_only_sent(&core).0, 0, "no flatten sent to a detaching client");
    assert!(core.hot.engine.client.cancels.is_empty(), "…and no cancel");
}

// ---- what counts as a close "in flight" (third review, 3) ----------------------------------------------
//
// `flatten_quantity` summed EVERY live reduce-only order on the exact symbol, so a take-profit resting far from the
// market (which cannot fill now) made the budget latch skip its flatten and leave the position open; it missed
// an order that names no symbol (the engine's own, by the convention of `cold/exit.rs`); and on a hedge-mode
// book it netted the Long and Short buckets against each other. It now counts the MARKET closes of the symbol
// (or of the engine's own, when blank) on the side, and takes each side's headroom from the bucket that side
// closes.

/// Register a live reduce-only order straight into engine 0's registry, as `submit_order` leaves it (live, nothing
/// filled), with the symbol, kind, side and quantity a test picks.
pub(super) fn rest_close(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    symbol: &str,
    order_type: vike_model::OrderType,
    side: i32,
    qty: f64,
) {
    let price = (order_type == vike_model::OrderType::Limit).then_some(500.0);
    core.hot.engine.registry.insert(
        key(order_client_id),
        vike_model::OrderRecord::new(vike_model::OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Sim,
            symbol: symbol.into(),
            side,
            qty,
            order_type,
            price,
            reduce_only: true,
            ..Default::default()
        }),
    );
}

/// ⚠ **A TAKE-PROFIT RESTING FAR FROM THE MARKET IS NOT A CLOSE IN FLIGHT.** The mount's long 1 at 100 is down to 40
/// (a loss of 60 against a budget of 50) and the engine has a reduce-only LIMIT sell of 1 at 500 resting: it will not
/// fill, so the flatten still goes out. It used to be skipped ("the book can still take 0") and the mount left open.
#[test]
fn a_far_resting_take_profit_does_not_make_the_latch_skip_its_flatten() {
    let mut core = clock_budget_core(true, None);
    rest_close(&mut core, "tp", "BTCUSDT", vike_model::OrderType::Limit, -1, 1.0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "latched: {:?}", core.hot.recent);
    let (n, total) = reduce_only_sent(&core);
    assert_eq!((n, total), (1, 1.0), "the flatten, whole: {:?}", core.hot.recent);
}

/// An order that names NO symbol is the engine's own (`cold/exit.rs`, the adapters read it so): a market close of
/// 4 sent that way is 4 of the 10 the book holds.
#[test]
fn a_blank_symbol_close_in_flight_is_counted_against_the_engines_own_symbol() {
    let mut core = clock_budget_core_sized(100.0, 10.0, None, true, None);
    rest_close(&mut core, "blank", "", vike_model::OrderType::Market, -1, 4.0);
    let q = core.flatten_quantity(0, (Venue::Sim, None), "BTCUSDT", -1, 10.0);
    assert!((q - 6.0).abs() < 1e-9, "10 held, 4 on its way out: {q}");
}

/// ⚠ **HEDGE MODE nets per SIDE.** Long 10 and short 6 in their own buckets: a sell closes the long (room 10), a buy
/// closes the short (room 6), each less the market closes already out on THAT side. The old `Long + Short` read
/// the book as net long 4, so the long flatten was clamped to 4 and the short one (a buy against a "long" book)
/// was skipped.
#[test]
fn hedge_mode_headroom_is_taken_per_side_not_from_the_net() {
    use vike_model::events::PositionSide;
    let mut core = clock_budget_core_sized(100.0, 10.0, None, true, None);
    core.hot.engine.account.positions.clear();
    for (side, size) in [(PositionSide::Long, 10.0), (PositionSide::Short, -6.0)] {
        core.hot.engine.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), side),
            vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
        );
    }
    let close_long = core.flatten_quantity(0, (Venue::Sim, None), "BTCUSDT", -1, 10.0);
    let close_short = core.flatten_quantity(0, (Venue::Sim, None), "BTCUSDT", 1, 6.0);
    assert!((close_long - 10.0).abs() < 1e-9, "the whole long, not the net: {close_long}");
    assert!((close_short - 6.0).abs() < 1e-9, "the whole short, not skipped: {close_short}");

    rest_close(&mut core, "sell", "BTCUSDT", vike_model::OrderType::Market, -1, 3.0);
    let close_long = core.flatten_quantity(0, (Venue::Sim, None), "BTCUSDT", -1, 10.0);
    let close_short = core.flatten_quantity(0, (Venue::Sim, None), "BTCUSDT", 1, 6.0);
    assert!(
        (close_long - 7.0).abs() < 1e-9,
        "a sell out of 3 shrinks the long's room: {close_long}"
    );
    assert!((close_short - 6.0).abs() < 1e-9, "…and not the short's: {close_short}");
}
