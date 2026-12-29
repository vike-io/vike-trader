//! **The operator's stop-and-close** (`Command::UnmountStrategy` stating `vike_model::UnmountPosition::Close`; decision
//! 0113's verdict 5 as amended 2026-12-22, door spec §2c): the core cancels the mount's orders, sells exactly its share
//! reduce-only, offers the close again at every budget sweep and unmounts the mount once it is flat. Until then the
//! mount is stopped, a resume of it is refused, a plain unmount parks what is left, and a close that finds no room on
//! the account's book is said once and never sent into a book that shows nothing to reduce.

use super::lifecycle::{share_core, ten_thousand};
use super::*;
use crate::runtime::core_thread::RARE_SHARES_PARKED;
use vike_order_sessions::OrderSessions;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The operator's stop-and-close of mount `id`.
fn unmount_close_command(id: &str) -> Ingest {
    Ingest::Command(Command::UnmountStrategy {
        controller_id: id.to_string(),
        position: vike_model::UnmountPosition::Close,
    })
}

/// Every order sent so far: `(side, qty, reduce_only, a market order)`.
fn sent(core: &Core) -> Vec<(i32, f64, bool, bool)> {
    let market = |r: &OrderRequest| matches!(r.order_type, vike_model::OrderType::Market);
    let sent = &core.hot.engine.client.submissions;
    sent.iter().map(|r| (r.side, r.qty, r.reduce_only, market(r))).collect()
}

/// The id of the last order sent.
fn last_id(core: &Core) -> OrderClientId {
    let last = core.hot.engine.client.submissions.last().expect("an order was sent");
    vike_order_sessions::test_support::name(last.order_client_id)
}

/// The venue ends the last order sent, filled whole: the rig's `fill_at` moves the book and the share, not the
/// registry's row, which a close in flight is read from (as `core_held_stops/re_armed.rs`'s `end_last_close`).
fn end_last(core: &mut Core) {
    let key = core.hot.engine.client.submissions.last().expect("an order was sent").order_client_id;
    let order = core.engine_mut(0).registry.get_mut(&key).expect("registered");
    order.status = vike_model::OrderStatus::Filled;
    order.filled_qty = order.request.qty;
}

/// The account's book of `BTCUSDT` reads `size` (white-box, as `operator_closing.rs`'s `hold`).
fn hold(core: &mut Core, size: f64) {
    let key = (
        vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"),
        vike_model::events::PositionSide::Both,
    );
    let entry = vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() };
    core.hot.engine.account.positions.insert(key, entry);
}

/// A core whose mount `rt-a` (slot 0) is long `size` at 100 by its own fill.
fn long_core(orders: &ShareOrders, size: f64) -> Core {
    let mut core = share_core(orders, ten_thousand());
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, orders, 1, size, 100.0);
    core
}

/// [`long_core`] beside a second mount `rt-b` (slot 1) SHORT `short` on the same account, so the account's book reads
/// their net (white-box: B's row and the book are written, as `operator_closing.rs` writes a share).
fn opposite_core(orders: &ShareOrders, long: f64, short: f64) -> Core {
    let mut core = long_core(orders, long);
    core.dispatch(mount_command(spec("rt-b")));
    core.hot.mount_attribution[1].size = -short;
    core.hot.mount_attribution[1].average_price = 100.0;
    hold(&mut core, long - short);
    core
}

/// P1 — **A stop-and-close sells the share and unmounts at flat**: long 3 with a buy resting. The stop cancels the buy,
/// sends ONE reduce-only market sell of 3 and leaves the mount in its slot, stopped and published as CLOSING; its note
/// counts the one order the cancel ends, never the entry that filled; a sweep with the close still out stacks nothing
/// on it; once the close has filled the next sweep unmounts the mount, with nothing parked.
#[test]
fn a_stop_and_close_sells_the_share_and_unmounts_at_flat() {
    let orders = share_orders();
    let mut core = long_core(&orders, 3.0);
    // the venue ended the entry it filled: an order that works no more
    end_last(&mut core);
    let resting = place(&mut core, &orders, 1, 1.0);
    core.dispatch(unmount_close_command("rt-a"));

    assert_eq!(sent(&core).last(), Some(&(-1, 3.0, true, true)), "the close of its share is sent");
    let cancels = &core.hot.engine.client.cancels;
    assert!(cancels.contains(&resting.to_string()), "its resting order is cancelled: {cancels:?}");
    assert!(core.hot.mounts[0].is_some(), "the mount stays in its slot until it is flat");
    assert!(core.mount_is_stopped(0), "stopped: no hook reaches it while it closes");
    assert_eq!(
        core.published_mount_rows()[0].stopped,
        Some(vike_execution::MountStopCause::Closing),
        "its row says it closes, never that its policy stopped it"
    );
    let closing = said_note(&core, NoteCoreMountId::UnmountClosing.word());
    assert_eq!(closing.len(), 1, "{:?}", core.hot.recent);
    assert_eq!(
        (param(&closing[0], "mount"), param(&closing[0], "canceled")),
        ("rt_a".into(), "1".into()),
        "the note counts the resting buy its cancel ends, not the filled entry"
    );
    assert_ne!(core.rare & RARE_MOUNT_BUDGET, 0, "the budget sweep is armed for the close");

    let close = last_id(&core);
    let out = sent(&core).len();
    core.sweep_risk_clock(1);
    assert_eq!(sent(&core).len(), out, "a close still out is never stacked on");
    assert!(core.hot.mounts[0].is_some(), "still closing");

    fill_at(&mut core, close.as_str(), -1, 3.0, 101.0);
    assert_eq!(core.hot.mount_attribution[0].size, 0.0, "the close's fill is the mount's");
    core.sweep_risk_clock(2);
    assert!(core.hot.mounts[0].is_none(), "flat: unmounted at the next sweep");
    assert_eq!(said_mounts(&core, NoteCoreMountId::Unmounted), ["rt_a"], "{:?}", core.hot.recent);
    assert_eq!(sent(&core).len(), out, "nothing more is sent");
    assert_eq!(core.rare & RARE_SHARES_PARKED, 0, "a closed share parks nothing");
    assert_eq!(core.rare & RARE_MOUNT_BUDGET, 0, "the sweep is disarmed again");
    assert!(said_note(&core, NoteCoreMountId::SharesParked.word()).is_empty());
}

/// P2 — **A stop-and-close on a halted engine waits and goes after the resume**: while the account is `Halted` the gate
/// refuses even a close, so nothing is sent and the mount stays closing; the first sweep after the halt lifts sends the
/// close, and the mount unmounts once it has filled.
#[test]
fn a_stop_and_close_on_a_halted_engine_waits_and_goes_after_resume() {
    let orders = share_orders();
    let mut core = long_core(&orders, 3.0);
    let out = sent(&core).len();
    core.hot.engine.trading_state = TradingState::Halted;
    core.dispatch(unmount_close_command("rt-a"));
    core.sweep_risk_clock(1);
    assert_eq!(said_mounts(&core, NoteCoreMountId::UnmountClosing), ["rt_a"], "it closes, waiting");
    assert_eq!(sent(&core).len(), out, "nothing is sent into a halted account");
    assert!(core.hot.mounts[0].is_some() && core.mount_is_stopped(0), "it waits, stopped");
    assert!(
        said_note(&core, NoteCoreMountId::UnmountCloseStalled.word()).is_empty(),
        "a wait is no stall"
    );

    core.hot.engine.trading_state = TradingState::Active;
    core.sweep_risk_clock(2);
    assert_eq!(sent(&core).last(), Some(&(-1, 3.0, true, true)), "the close goes after the resume");
    assert_eq!(sent(&core).len(), out + 1);
    let close = last_id(&core);
    fill_at(&mut core, close.as_str(), -1, 3.0, 100.0);
    core.sweep_risk_clock(3);
    assert!(core.hot.mounts[0].is_none(), "flat: unmounted");
}

/// P8 — **A close on opposite shares stalls once** (R37): A is long 5 and B short 3, so the account's book holds 2. A's
/// close is clamped to those 2; once they have filled A still holds 3, the book is flat and nothing is in flight, so
/// nothing more is sent, ONE stalled note says so, and no later sweep repeats it.
#[test]
fn a_close_on_opposite_shares_stalls_once() {
    let orders = share_orders();
    let mut core = opposite_core(&orders, 5.0, 3.0);
    core.dispatch(unmount_close_command("rt-a"));
    assert_eq!(sent(&core).last(), Some(&(-1, 2.0, true, true)), "clamped to what the book holds");
    let (close, out) = (last_id(&core), sent(&core).len());

    core.sweep_risk_clock(1);
    assert_eq!(sent(&core).len(), out, "the close in flight is not stacked on");
    let stalled = NoteCoreMountId::UnmountCloseStalled;
    assert!(said_note(&core, stalled.word()).is_empty(), "a close in flight is no stall");

    fill_at(&mut core, close.as_str(), -1, 2.0, 100.0);
    assert_eq!(core.hot.mount_attribution[0].size, 3.0, "PREMISE: A still holds 3");
    end_last(&mut core);
    core.sweep_risk_clock(2);
    core.sweep_risk_clock(3);
    assert_eq!(sent(&core).len(), out, "the rest is never sent into a book that holds nothing");
    let said = said_note(&core, stalled.word());
    assert_eq!(said.len(), 1, "said once: {:?}", core.hot.recent);
    assert_eq!((param(&said[0], "mount"), param(&said[0], "size")), ("rt_a".into(), "3".into()));
    assert!(core.hot.mounts[0].is_some(), "it stays closing");
}

/// P8b — **A close asked on a flat book sends nothing, stalls once, and sends when room appears**: A long 3 and B short
/// 3 leave the account's book flat. The stop-and-close sends nothing (a venue that does not clip a reduce-only order
/// would open a short) and says the stall once; when B has bought its 3 back the book shows A's long, and the next
/// sweep sends A's close.
#[test]
fn a_close_asked_on_a_flat_book_stalls_once_and_sends_when_room_appears() {
    let orders = share_orders();
    let mut core = opposite_core(&orders, 3.0, 3.0);
    let out = sent(&core).len();
    core.dispatch(unmount_close_command("rt-a"));
    core.sweep_risk_clock(1);
    core.sweep_risk_clock(2);
    assert_eq!(said_mounts(&core, NoteCoreMountId::UnmountCloseStalled), ["rt_a"], "said once");
    assert_eq!(sent(&core).len(), out, "nothing is sent into a flat book");
    assert!(core.hot.mounts[0].is_some() && core.mount_is_stopped(0), "it stays closing");

    // B closed its short: the account's book is A's long
    core.hot.mount_attribution[1].size = 0.0;
    hold(&mut core, 3.0);
    core.sweep_risk_clock(3);
    assert_eq!(sent(&core).last(), Some(&(-1, 3.0, true, true)), "room appeared: the close goes");
    assert_eq!(sent(&core).len(), out + 1);
    let close = last_id(&core);
    fill_at(&mut core, close.as_str(), -1, 3.0, 100.0);
    core.sweep_risk_clock(4);
    assert!(core.hot.mounts[0].is_none(), "flat: unmounted");
    assert_eq!(said_note(&core, NoteCoreMountId::UnmountCloseStalled.word()).len(), 1);
}

/// P9 — **A resume of a closing mount is refused**: the mount is stopped by its close, not by its policy, so the
/// operator's resume says so by name and the mount stays stopped and closing.
#[test]
fn resume_of_a_closing_mount_is_refused() {
    let orders = share_orders();
    let mut core = long_core(&orders, 3.0);
    core.dispatch(unmount_close_command("rt-a"));
    let mount_id = vike_model::MountId::new("rt_a");
    core.dispatch(Ingest::Command(Command::ResumeMount { mount_id }));
    assert_eq!(
        said_mounts(&core, NoteCoreMountId::ResumeRefusedClosing),
        ["rt_a"],
        "{:?}",
        core.hot.recent
    );
    assert!(core.hot.mounts[0].is_some() && core.mount_is_stopped(0), "still stopped, closing");

    // …and a second stop-and-close is a note, nothing more
    let out = sent(&core).len();
    core.dispatch(unmount_close_command("rt-a"));
    assert_eq!(said_mounts(&core, NoteCoreMountId::UnmountRefusedClosing), ["rt_a"]);
    assert_eq!(sent(&core).len(), out, "no second close");
}

/// **A plain stop of a closing mount parks it and cancels its close**: the operator changes his mind while the close is
/// out. The stop-and-keep cancels the close with the mount's other orders, unmounts the mount at once and parks what it
/// still holds; no sweep offers a close after it.
#[test]
fn a_keep_stop_of_a_closing_mount_parks_it_and_cancels_its_close() {
    let orders = share_orders();
    let mut core = long_core(&orders, 3.0);
    core.dispatch(unmount_close_command("rt-a"));
    assert_eq!(sent(&core).last(), Some(&(-1, 3.0, true, true)), "PREMISE: the close is out");
    let (close, out) = (last_id(&core), sent(&core).len());

    core.dispatch(unmount_command("rt-a"));
    assert!(core.hot.mounts[0].is_none(), "the plain stop unmounts it at once");
    let cancels = &core.hot.engine.client.cancels;
    assert!(cancels.contains(&close.to_string()), "its close is cancelled: {cancels:?}");
    assert_eq!(core.hot.mount_attribution[0].size, 3.0, "what it holds is kept");
    assert_ne!(core.rare & RARE_SHARES_PARKED, 0, "parked under its id");
    assert_eq!(said_mounts(&core, NoteCoreMountId::SharesParked), ["rt_a"]);

    core.sweep_risk_clock(1);
    assert_eq!(sent(&core).len(), out, "no close is offered after the keep");
    assert_eq!(core.rare & RARE_MOUNT_BUDGET, 0, "the sweep is disarmed");
}

/// P10 — **The panic button while a mount closes folds it flat, and it unmounts**: the mount's own close waits (its
/// account is halted), the operator's `MarketExit` flattens the account all the same, its leg's fill moves the closing
/// share flat (a forced close is the share's, `closed_trades.rs`), and the next sweep finds the mount flat and unmounts
/// it without a close of its own.
#[test]
fn the_panic_button_while_a_mount_closes_folds_it_flat_and_it_unmounts() {
    let orders = share_orders();
    let mut core = long_core(&orders, 3.0);
    core.hot.engine.trading_state = TradingState::Halted;
    core.dispatch(unmount_close_command("rt-a"));
    assert_eq!(said_mounts(&core, NoteCoreMountId::UnmountClosing), ["rt_a"], "it closes, waiting");
    let out = sent(&core).len();

    let exit = OrderIntent::MarketExit { venue: Some(Venue::Sim), account: None };
    let _ = core.handle(Ingest::Command(Command::Order(exit)));
    assert_eq!(sent(&core).len(), out + 1, "the panic button's leg leaves: {:?}", core.hot.recent);
    let leg = last_id(&core);
    fill_at(&mut core, leg.as_str(), -1, 3.0, 99.0);
    assert_eq!(core.hot.mount_attribution[0].size, 0.0, "its fill folds the closing share flat");

    core.sweep_risk_clock(1);
    assert!(core.hot.mounts[0].is_none(), "flat: unmounted at the next sweep");
    assert_eq!(sent(&core).len(), out + 1, "and no close of its own was sent");
}
