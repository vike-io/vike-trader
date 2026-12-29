//! What a reduce-only close already OUT means for the next one, and the risk clock's per-stage panic guard.
//!
//! The gate nets in-flight reduce-only orders only against a FLAT book (`Engine::cover_position_size_of_key`),
//! so on a non-flat book every reduce-only close is admitted whole, an async client has folded none of them, and
//! two of them add up to more than the position. A venue that puts `reduce_only` on the wire trims the second;
//! one that does not clip at the net (`vike_model::Venue::clips_reduce_only` is `false`) does not, and the position flips. The risk sweeps that release a
//! close of their own (the margin call, the budget latch's flatten) therefore take what is already out from what
//! they are about to send, here, in one place. Cold: per sweep, never the fold.
//!
//! **A flatten takes the resting closes that would reverse it** ([`CoreThread::take_resting_closes`], D6): a take-profit
//! sell resting beside a long the flatten closes fills after it, and the account is short, wherever the venue does not
//! clip the order (no `reduce_only` flag, a flag the venue drops, an order the core holds and sends later). The
//! operator's `Flatten` (and `MarketExit`, whose legs are flattens), the margin call and the budget latch send their leg
//! through ONE door, [`CoreThread::send_close`], which takes first, only once the leg is admitted and its market is
//! open. Cold: per operator verb, per breach, never the fold.
//!
//! **Every close remembers what it took** ([`OrderTakeClose`], by the close's order, in `CoreCold::takes`), and the
//! drain-loop boundary settles it once the close ends and every cancel and cut it sent is answered
//! ([`CoreThread::settle_takes`], beside the orders the core works): FILLED, or ended with the position no
//! longer standing, what the core parked is ended for good, and a venue order whose cancel was refused or never sent,
//! which would now open the opposite side, is cancelled again and said; ended any other way (unfilled, rejected,
//! expired, an IOC market close that filled nothing) with the position still standing, what the core held is
//! put back, the stops first ([`CoreThread::put_back`]), into ONE sizing a take and a put-back share
//! ([`CoreThread::closes_room`]): what the position holds once every close in flight of its owner has filled (the
//! account's: every close on it; a latched mount's: its own share less its own closes), each class apart: what still
//! rests of the take's stops takes the stops' room, what rests of its take-profits the take-profits', so a stop is never
//! cut or dropped for a take-profit. ONE `PROTECTION LOST` note names what is gone: the venue orders whose cancel
//! landed, which are not placed again (their owners heard each end and decide), the held exits it dropped, a cut that
//! landed, an arm or held order put back cut (each "cut to N"), and whatever did not fit. A venue order that still
//! rests is said apart, so nobody places it twice, and cancelled again where it does not fit beside the rest of its
//! class. An entry the take cancelled (the other side's opening) is never a close: one still live is cancelled again
//! and never counted or named as protection. A part-filled close keeps it until it ends. A venue order whose cancel was
//! already out when the take ran (a `MarketExit`'s mass cancel, the latch's, its owner's) is watched as one the take
//! cancelled, never cancelled twice. A move the take KEEPS cancels its own old order, which the take WATCHES with its
//! replacement (`OrderTakeClose::watched`, in its row apart from its venue orders, so a restart restores the move as
//! it stood and keeps the watch): the settle cancels it again once its cancel is refused, a replace-first pair's once
//! the move ended with both resting. Nothing goes back on an account that is stopped, nor for a latched mount the boot
//! never found again: ONE note of its own names all of it.
//!
//! **A close still out on a live core is waited for until it ends**, however long: nothing goes back while it is out.
//! Nothing else says one acknowledged and then lost (the stuck-order watchdog answers only an order never acknowledged,
//! and not while its link is down), so past the bound ONE `closes_unconfirmed` note names it still out, nothing it took
//! back. **Every other wait is bounded**
//! ([`CoreThread::closes_wait_bound`], the stuck-order watchdog's last resort), counted from the first look once the
//! close ended: an answer the watchdog never gives (an order the venue holds at `PendingCancel`, a core with no ack
//! timeout, an account stopped while it waits), a first pass that does not land, a runtime mount that is not mounted
//! again. A RESTORED take's close may never end on the node (its end lost with both hubs), so a restored take is
//! bounded from the new core's first look, its close still out included: it then counts in flight and is named
//! unconfirmed. Past the bound the take settles on what is known, and ONE `closes_unconfirmed` note names each order
//! whose state is not known.
//!
//! **A latched mount's close is measured against its own share** (the per-owner law, decision 0249): the budget latch's
//! flatten takes only that mount's orders, and what of them may stay, and what goes back if the close fails, is sized
//! by the mount's own core-accounted share of the symbol ([`CoreThread::owner_share`]) less its own closes in flight,
//! never the account's book or another owner's closes. The operator's `Flatten`, `MarketExit` and the margin call are
//! the account's, and measure the account's.
//!
//! **A take is durable before any of it happens** (`vike_journal::JournalRecord::OrderTakeClose`, written after the judge
//! and before the first disarm, cancel or cut, so before the leg's own mint): a crash before it restores nothing taken,
//! one after it everything taken. The refold re-applies the record (each arm disarmed, each dropped held exit ended),
//! the boot restores the take beside its close (`crates/vike-journal/src/fold/tail.rs`'s `takes_after`) and the next core settles it.
//! A settled take leaves the `Snapshot` its boundary asks for (`RARE_MOUNT_SNAP_DUE`). A RESTORED take on a live
//! core waits for its account's first reconcile pass, the fresh book, before it judges or puts anything back (a cancel
//! that landed while the node was down, a close that ended in a tail the book never folded). That pass reads the take's
//! own venue orders back ([`CoreThread::takes_read`]; the reconcile policy folds nothing of it): a row that
//! names one of them (by our id, by the wire id our client names it by, or by its venue order id, as the order restore
//! joins) says whether it rests or is gone. One pass's silence proves nothing (the house rule, `RESTORE_QUIET_PASSES`):
//! an order no row names stays UNCONFIRMED, as everything does until a pass lands. A restored latch take whose mount has
//! no slot yet keeps the mount's id and finds it once the mount is mounted again.
//!
//! ⚠ Residuals, named:
//! - **The cancel/fill race.** A take-profit that fills before its cancel lands leaves the close sized to the old
//!   position; on a venue that does not clip, the close itself then reverses by that fill. An entry's remainder that
//!   fills before its cancel leaves that much open and unprotected: its held exits were dropped at the take, so none
//!   comes out at the entry's whole size.
//! - **A combo** is never taken (its legs are another symbol's book).
//! - **Another mount's close.** The budget latch's flatten takes only its latched mount's own orders (decision 0249:
//!   every other mount keeps trading), so another mount's take-profit on the same symbol and side may still reverse what
//!   the latch closed.
//! - **The calendar.** The open check is the venue's calendar and, where the host states one, the symbol's own
//!   ([`crate::CoreConfig::series_calendar`], the one a strategy's bar grid is judged under: an FX pair's week, a
//!   share CFD's weekdays, a US share's session). An index CFD, a holiday, a daily break, every symbol of a venue the
//!   host keeps no calendar for, and a share whose kept row the host does not hold (a mixed-asset venue's own
//!   calendar, `vike_venues::session_for`, is always open) are judged by what is left, which reads them open: a leg the venue then refuses ends unfilled, and the
//!   venue orders it took are said lost.
//! - **A put-back arm after a restart on a box of several accounts.** Its `OrderEmulationArmed` names no account, as
//!   every crash-tail arm's, so a restart before the next `Snapshot` routes it as such an arm is routed.
//! - **A cut-down order** is cut only where the venue modifies its kind's size in place (`vike_venues::venue_modify_mode`,
//!   not a whole-exit venue); elsewhere, and for an arm or an emulated parent (neither is modified), it is taken whole.
//!   A cut its venue refuses is taken whole once the refusal is folded ([`CoreThread::cancel_refused_cuts`]): it rests
//!   whole until then. Beside a close that filled nothing it is left whole: it protects what still stands. One that
//!   landed there is named lost with the size it rests at.
//! - **With reconciliation off** a restored book is never made fresh, so the wait above does not stand: the take is
//!   judged by the book as restored (the history core's reading), and what of it rests is named unconfirmed.
//! - **Another owner's close beside a latched mount's put-back.** A latched mount is judged by its own share and its own
//!   closes only, so beside an operator's flatten of the account still out, its stop goes back at its share, and once
//!   both fill it may open the other side. The manual-close ruling (stop the strategy first, else refused) closes
//!   it; not coded yet.
//! - **A restored pair's replacement.** After a restart a watched replace-first pair's replacement is read from the
//!   restored book ([`OrderTakeClose::judge_watched`]), and no restored move tells it apart: one the venue refused
//!   while the node was down that the book still holds live, or one the book does not hold (a tail mint on a snap-only
//!   restore, one swept as terminal), makes the take cancel the old order, the one take-profit it counted, named
//!   (`closes_cancel_refused`, or `closes_unconfirmed`). The long then rests without it; no flip.
//!
//! ⚠ **The flatten is clamped** (`flatten_quantity`): one clock sweep runs the margin call first, and the gate's
//! FLAT-book netting (above) admits the latch's flatten of the mount's WHOLE attributed size beside the margin call's
//! close, so the two could exceed the position (which venues then flip: their bridges' pages). The flatten asks for at
//! most what that SIDE's bucket of the engine's book
//! holds (hedge mode: the Long bucket for a sell, the Short one for a buy, never their net) less the live reduce-only MARKET closes on that
//! symbol and side, and the reduce-only LIMIT closes priced THROUGH the market (`closes.rs`'s `limit_crosses`: a sell at or below the bid, a buy at or
//! above the ask, against the engine's board under `CoreConfig::price_config`; a take-profit resting far away can not fill and is not counted; an order with
//! a blank symbol is the engine's own; an unpriced symbol counts no limit), the
//! latched mount's own canceled orders excluded, and is skipped (said) when nothing is left; a flat local book is left to the gate.
//! ⚠ **The latch is once for the JUDGEMENT and the cancel, not for the flatten, and it is durable.** A latched mount whose budget flattens and
//! that is not flat is offered the missing quantity AGAIN at every sweep of either pass (`risk.rs`'s `reoffer_mount_flatten`, quantity by
//! `closes.rs`'s `reoffer_quantity`: unlike `flatten_quantity` it counts the mount's OWN live reduce-only market close as cover, nothing has canceled it, so a
//! flatten still out is never stacked on), through the same `send_mount_flatten` as the first (journaled write-ahead, attributed to the mount); it is
//! skipped while the engine is Halted or its trade link is down, and said ONCE per episode (`mount_reoffer_said`). The flag rides every `Snapshot`
//! (`vike_journal::JournalSnapshotMountAttribution::latched`, an additive key with no format step, written by `publish.rs`'s `write_snap`, which is the journal
//! `Snapshot` and not the published snapshot) and `assemble_core` puts it back for a mount that still has an ACTIVE budget (a tier-refused engine's
//! mounts come back free). OPEN, in `docs/ops/known-limitations-2026-10.md`: the cancel is not re-offered, a crash between a latch that cancelled nothing and the next `Snapshot`
//! loses the flag (one that cancelled an order asks a boundary `Snapshot`, `RARE_MOUNT_SNAP_DUE`), and a mount WITH a budget is judged intrabar (a wick trips it until the operator's un-latch, `cold/mount_unlatch.rs`). The clock sweep runs under `handle`'s panic policy, because it reaches `append_margin_call_liquidate(..).expect("journal append")` and a venue
//! client: each engine's margin call, the latch and the budgets are STAGES under a `catch_unwind` of their own
//! (`clock_stage`, below: the walk and what a repeat panic does), and `timers.rs`'s `RiskClockSweep` arm keeps an outer
//! guard and re-arms the timer.

use super::modify_rest::{OrderAtVenueLeg, OrderTakeModify, order_take_modify};
use super::*;
use crate::runtime::apply::modify::OrderLocation;
use vike_venues::venue_modify_mode::ModifyMode;

/// One venue order (or cut) a take holds that is still LIVE on its engine ([`CoreThread::order_at_venue_take`]).
struct OrderAtVenueTake {
    key: OrderIdKey,
    /// What it rests beyond what `OrderTakeClose::kept` counted: a venue order's whole remainder, a cut's size above the
    /// one it asked for (0 once the cut landed).
    size: f64,
    /// A cut's asked size.
    asked: Option<f64>,
    stop: bool,
    /// An entry the take cancelled (the other side's opening): never a close, never protection.
    entry: bool,
    /// Its state is known: every command of it answered and, for a restored take, the first pass listed it.
    known: bool,
}

/// **What one flatten's close took** ([`CoreThread::take_resting_closes`]), kept in `CoreCold::takes` by the
/// close's order until it ends ([`CoreThread::settle_takes`]); its journal row is
/// `vike_journal::JournalOrderTakeClose` ([`CoreThread::close_take_row`]). Cold, one per close that took or watches
/// something.
#[derive(Debug)]
pub(crate) struct OrderTakeClose {
    engine_index: usize,
    venue: vike_model::Venue,
    symbol: vike_marketdata::Symbol,
    side: i32,
    /// The latched mount whose close this is (`send_mount_flatten`), `None` for the account's own (an operator's
    /// flatten, a margin call): a mount's closes are measured against its own core-accounted share
    /// ([`CoreThread::owner_share`]), at the take and at the settle, never the account's whole book.
    owner: Option<usize>,
    /// The close's order, once it is minted; `None`: it never was, so it ended before it began.
    order: Option<OrderIdKey>,
    /// What that side of the book holds once the close fills whole: a history core frees a finished close
    /// (`OrderRegistry::free_finished`), so what it filled is read off the book then.
    after: f64,
    /// What the closes the take left resting fill: a put-back sizes into what is open beside them.
    kept: f64,
    /// The stops' part of `kept` (the stops' room of [`CoreThread::put_back`]; the take-profits' is the rest), journaled
    /// with it, so a restored take sizes as the live one did.
    kept_stops: f64,
    /// The venue orders it cancelled (a refused cut joins them), and the ones whose cancel was already out when it ran
    /// (a `MarketExit`'s, the latch's, an owner's), watched without a second cancel: one whose cancel landed is gone, so
    /// named lost if the close fails; one whose cancel was refused or never sent still rests, so it is named as resting,
    /// and cancelled again once it would close more than is still open ([`CoreThread::order_at_venue_take`]).
    venue_orders: Vec<OrderIdKey>,
    /// The old order of each move it KEPT and watches, with its replacement ([`kept_moves_old`]): the move is cancelling
    /// that order, and the settle cancels it again if its cancel is refused. Journaled in a place of its own, never
    /// among the row's venue orders ([`OrderTakeClose::row_venue_orders`]: a take's row names there the old order only of
    /// a move it withdrew, which a restart restores withdrawn, `CoreThread::restore_modifies`), so a restart keeps it:
    /// - `(old, old)`: its replacement is still to place (`order_take_modify`'s `cancel_first_to_place` and
    ///   `waiting_for_its_mount`); `old` is among `venue_orders` too, in this process and once restored, read as every
    ///   venue order the take holds;
    /// - `(old, new)`: a replace-first pair counted at `old`'s left (`new_first_pair`, `new` unanswered beside a
    ///   standing `old`): the settle waits while the move is in flight, and once it judges, `old` joins `venue_orders`
    ///   whole unless `new` ended unfilled, which leaves `old` the order the take counted
    ///   ([`OrderTakeClose::judge_watched`]).
    watched: Vec<(OrderIdKey, OrderIdKey)>,
    /// The venue orders it cut, each with the size it asked for: one the venue refuses is taken whole
    /// ([`CoreThread::cancel_refused_cuts`]), one that lands rests cut, and is named if the close does not fill whole.
    cuts: Vec<(OrderIdKey, f64)>,
    /// The orders held for their release and the emulated parents it parked, in place: neither is released nor
    /// worked while the close is out ([`CoreThread::close_parked`]), each is ended by a journaled cancel once the
    /// close fills, and worked again if it does not.
    parked: Vec<OrderCoreId>,
    /// The plain arms it disarmed, with the terms and the row that put each back.
    arms: Vec<(
        vike_model::InstrumentKey,
        OrderIdKey,
        crate::emulator::OrderEmulationArm,
        OrderEmulationArmRoute,
    )>,
    /// The held exits it dropped: each entry's whose remainder it cancelled, which a remainder filling during the
    /// cancel would have released at the entry's whole size. Never put back.
    ended: Vec<OrderIdKey>,
    /// Its step in time ([`OrderStageTake`]), read by the ONE `match` of [`CoreThread::settle_takes`]. Not journaled: a
    /// restart brings it back `Restored`.
    stage: OrderStageTake,
    /// The latched mount whose close this is, when the boot found no slot of it: a runtime mount is mounted again only
    /// after the boot (`resurrect_runtime_mounts`), so it is found by its id at the settle. Not journaled (the row's
    /// `owner` is).
    owner_pending: Option<vike_model::MountId>,
    /// What the first reconcile pass of a restored take's account said of each of its venue orders a row of it names
    /// ([`CoreThread::takes_read`]): `true` listed live, `false` listed ended. `None` until a pass landed, and for ever
    /// on a take begun in this process. Not journaled.
    read: Option<Vec<(OrderIdKey, bool)>>,
}

impl OrderTakeClose {
    /// Its venue orders as its row journals them: less the old orders of [`Self::watched`]. Plain and out of line, so
    /// the take's generic code compiles as before (`crates/vike-execution/CLAUDE.md`'s "Code on the fill path is hot"),
    /// as every function of `watched` here is.
    ///
    /// How often: once per take's journal row: its record, and each `Snapshot` while its close is out.
    #[cold]
    #[inline(never)]
    fn row_venue_orders(&self) -> Vec<OrderIdKey> {
        let watched = |k: &OrderIdKey| self.watched.iter().any(|w| w.0 == *k);
        self.venue_orders.iter().copied().filter(|k| !watched(k)).collect()
    }

    /// [`Self::watched`] as its row journals it.
    ///
    /// How often: once per take's journal row: its record, and each `Snapshot` while its close is out.
    #[cold]
    #[inline(never)]
    fn row_watched(&self) -> Vec<(OrderIdKey, OrderIdKey)> {
        self.watched.clone()
    }

    /// Whether the move of a watched replace-first pair is still in flight (`in_flight`, by its old order): the settle
    /// waits for its end, which says whether both orders rest.
    ///
    /// How often: once per take whose close ended, at each settle look while it waits ([`CoreThread::settle_takes`]);
    /// never per bar, quote, order or fill.
    #[cold]
    #[inline(never)]
    fn watched_move_in_flight(&self, in_flight: &dyn Fn(OrderIdKey) -> bool) -> bool {
        self.watched.iter().any(|&(old, new)| old != new && in_flight(old))
    }

    /// The take is judged: each watched replace-first pair's old order still live on `registry` joins `venue_orders`,
    /// read whole as every venue order the take holds (what rests of it beyond the count is at most that, and cancelling
    /// it is its move's own aim), unless its replacement ended unfilled: the old order is then the one the take
    /// counted. A replacement not held, or ended having filled, leaves it in (the take's law is no flip).
    ///
    /// How often: once per take at its settle ([`CoreThread::settle_takes`]); never per bar, quote, order or fill.
    #[cold]
    #[inline(never)]
    fn judge_watched(&mut self, registry: &vike_execution::execution_engine::OrderRegistryOrders) {
        let figures =
            |key: OrderIdKey| registry.get_index_of(&key).and_then(|at| registry.figures_at(at));
        for &(old, new) in &self.watched {
            let live = figures(old).is_some_and(|mo| mo.status.is_live());
            let unfilled_end =
                figures(new).is_some_and(|mo| mo.status.is_terminal() && mo.filled_qty <= 1e-12);
            if old != new && live && !unfilled_end && !self.venue_orders.contains(&old) {
                self.venue_orders.push(old);
            }
        }
    }

    /// The orders a restored take's first reconcile pass reads back ([`CoreThread::takes_read`]): its venue orders, its
    /// cuts and the old order of each watched replace-first pair.
    ///
    /// How often: once per restored take at each reconcile pass of its account while it is out
    /// ([`CoreThread::takes_read`]).
    #[cold]
    #[inline(never)]
    fn read_keys(&self) -> Vec<OrderIdKey> {
        let mut keys: Vec<OrderIdKey> = self.venue_orders.clone();
        keys.extend(self.cuts.iter().map(|c| c.0));
        for &(old, _) in &self.watched {
            if !keys.contains(&old) {
                keys.push(old);
            }
        }
        keys
    }

    /// Its step, for a test to read.
    ///
    /// How often: test code only: once per read a white-box test makes.
    #[cfg(test)]
    pub(crate) fn stage(&self) -> OrderStageTake {
        self.stage
    }
}

/// **A take's step in time** ([`OrderTakeClose::stage`]), stored, read by ONE `match` in [`CoreThread::settle_takes`].
/// A take begun in this process goes `Placed` -> `Settling`; one a restart brought back goes `Restored` -> `Settling`,
/// never `Placed` (only a tradehub node restores a take, and only a history core frees a finished close). A settled take
/// leaves `CoreCold::takes`: there is no step for it. Every time is the settle's own clock, and every wait but
/// `Placed`'s is at most [`CoreThread::closes_wait_bound`] from its `since`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OrderStageTake {
    /// Begun in this process, its close still LIVE: waited for until it ends, however long. `since`: the first look
    /// while it is out; `noted`: the ONE `closes_unconfirmed` note naming it still out past the bound was said.
    Placed { since: Option<i64>, noted: bool },
    /// Brought back by a restart ([`CoreThread::restore_takes`]): its book is the journal's until its account's first
    /// reconcile pass reads the venue's back, so it waits for that pass, and what of it rests is UNCONFIRMED until one
    /// landed. Bounded from `since`, the new core's first look, its close still out included (its end may never reach
    /// the node). It ends at that pass (read, its book fresh) or at the bound.
    Restored { since: Option<i64> },
    /// Judged: its close ended (or a restored one's pass is read). It waits while a cancel or cut it sent is not
    /// answered, while its latched mount is not mounted again, while the move of a replace-first pair it watches is in
    /// flight and, restored, while its close is still out, at most the bound from `since`: a placed take's first look
    /// once its close ended, a restored one's first look.
    Settling { since: i64 },
}

/// One thing a close that failed may put back ([`CoreThread::put_back`]).
enum Back {
    /// An order held for its release, or an emulated parent, by number.
    Parked(OrderCoreId),
    /// A plain arm, by its place in `OrderTakeClose::arms`.
    Arm(usize),
}

/// One resting order a close may take ([`CoreThread::take_resting_closes`]'s walk).
enum Rest {
    /// Where it rests: a venue order (`Live`), an order held for its release (`HeldRelease`), an emulated parent
    /// (`EmulatedWorking`) or a plain arm of the close's own book (`EmulatedArm`). The walk builds no other place.
    Location(OrderLocation),
    /// A modify in flight, its replacement still to place (no order anywhere): the key of the order it moves.
    Move(OrderIdKey),
}

/// [`OrderTakeClose::watched`]: each key of `watched` that is the old order of a move the take KEPT (not in `withdraw`)
/// whose replacement is still to place (`OrderTakeModify::future`), as `(old, old)`, then each kept replace-first pair
/// counted at its old order's left (`OrderTakeModify::at_old`, its replacement placed), as `(old, new)`. Plain and out
/// of line, as [`OrderTakeClose::row_venue_orders`].
///
/// How often: once per flatten close that takes something ([`CoreThread::take_resting_closes`]).
#[cold]
#[inline(never)]
fn kept_moves_old(
    moving: &[Moving],
    withdraw: &[OrderIdKey],
    watched: &[OrderIdKey],
) -> Vec<(OrderIdKey, OrderIdKey)> {
    let kept = |m: &&Moving| m.parent.is_none() && !withdraw.contains(&m.old);
    let to_place =
        |key: &OrderIdKey| moving.iter().filter(kept).any(|m| m.old == *key && m.take.future);
    let pairs = moving.iter().filter(kept).filter(|m| m.take.at_old);
    let pairs = pairs.filter_map(|m| m.new.map(|new| (m.old, new)));
    watched.iter().copied().filter(to_place).map(|k| (k, k)).chain(pairs).collect()
}

/// A restored take's venue orders ([`CoreThread::restore_takes`]): its row's `venue_orders`, and the old order of each
/// move it watches whose replacement is still to place (`(old, old)` of [`OrderTakeClose::watched`]), read among them as
/// the take that watched it first read it. Plain and out of line, as [`OrderTakeClose::row_venue_orders`].
///
/// How often: once per take row the boot restores ([`CoreThread::restore_takes`]).
#[cold]
#[inline(never)]
fn restored_venue_orders(
    mut venue_orders: Vec<OrderIdKey>,
    watched: &[(OrderIdKey, OrderIdKey)],
) -> Vec<OrderIdKey> {
    for &(old, new) in watched {
        if old == new && !venue_orders.contains(&old) {
            venue_orders.push(old);
        }
    }
    venue_orders
}

/// A modify in flight the take considers ([`CoreThread::take_resting_closes`]): the order it moves, its replacement once
/// placed, the emulated parent of a child's, what the table counts of it ([`order_take_modify`]), what its old order has
/// left (read for `OrderTakeModify::at_old`), whether its old order's end is unproven, no registry holds it and this process
/// has not sent its cancel again (it goes through its account's client, `cancel_unheld`), and whether it is waiting and
/// its resume already sent that cancel (the take sends none).
struct Moving {
    old: OrderIdKey,
    new: Option<OrderIdKey>,
    parent: Option<OrderCoreId>,
    take: OrderTakeModify,
    old_left: f64,
    unheld: bool,
    resent: bool,
}

/// Whether an order of `kind` is a STOP (it protects against the move away): walked before the take-profits, so a
/// partial close keeps it first.
///
/// How often: once per order a take walks, per order a refused cut counts, per order a take reads at the venue and per
/// item a failed close puts back; never per bar, quote or fill.
fn is_stop(kind: &vike_model::OrderType) -> bool {
    use vike_model::OrderType::{Stop, StopLimit, Trailing, TrailingLimit};
    matches!(kind, Stop | StopLimit | Trailing | TrailingLimit)
}

/// The terms the arm `armed` rests on in `instrument`'s book, as the journal writes an arm (`publish.rs`'s `Snapshot`
/// rows): its explicit id beside them.
///
/// How often: once per arm a take's journal row writes and per arm a failed close re-arms.
fn arm_terms(
    instrument: &vike_model::InstrumentKey,
    armed: &crate::emulator::OrderEmulationArm,
    row: &OrderEmulationArmRoute,
) -> vike_journal::OrderEmulationRecord {
    let mut terms = vike_journal::OrderEmulationRecord::of_arm(
        instrument.venue,
        instrument.symbol,
        &armed.order,
        armed.trigger_by,
        row.reduce_only,
    );
    terms.order_client_id = row.named;
    terms
}

/// A take's note item: the order `order`, cut to `size`. Plain functions, this and the one below: a note's words
/// built once in this crate, outside the core's generic code.
// shortcut: the take notes' `orders` is one text of every name; a typed list would cap it at
// `vike_errors::MAX_LIST_ITEMS` names, a change of the line (the owner's word)
/// How often: once per cut a failed close's `PROTECTION LOST` note names ([`CoreThread::put_back`]).
#[cold]
#[inline(never)]
fn cut_to(order: &OrderClientId, size: f64) -> String {
    format!("{order} (cut to {size})")
}

/// A take's note item: its close `order`, still out past the bound.
///
/// How often: once per live close still out past the bound, said once ([`CoreThread::settle_takes`]).
#[cold]
#[inline(never)]
fn close_still_out(order: &OrderClientId) -> String {
    format!("{order} (the close, still out: nothing it took is back)")
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The quantity still to fill of engine `engine_index`'s live reduce-only orders on `symbol` and `side` that fill NOW:
    /// its MARKET orders and its LIMIT orders priced through the market ([`Self::limit_crosses`]), except the
    /// orders attributed to mount `except_mount` (the budget latch has just canceled its own).
    ///
    /// ⚠ Only an order that fills now counts. A take-profit or a stop resting far from the market is not cover,
    /// and counting it left a position open behind it. A reduce-only LIMIT sell at or below the bid (a buy at or
    /// above the ask) IS cover: it crosses the book on arrival, exactly like a market close, and left uncounted it
    /// let a second close go out beside it on a venue that sends no reduce-only flag. The market it is judged
    /// against is the engine's board under `config.price_config`, and an unpriced symbol counts no limit.
    /// An order that names no symbol is the engine's own (`cold/exit.rs`, the adapters read it so).
    ///
    /// How often: once per margin-call intent ([`Self::net_intents`]), per latched mount's flatten or re-offer sized,
    /// and per take sized or put back; never per bar, quote, order or fill.
    pub(crate) fn closes_in_flight(
        &self,
        engine_index: usize,
        symbol: &str,
        side: i32,
        except_mount: Option<usize>,
    ) -> f64 {
        self.closes_out(engine_index, symbol, side, except_mount, false)
    }

    /// [`Self::closes_in_flight`] for a conditional FIRE (`submit_fired`: a core-held arm's cap, and what a plain arm
    /// still has to close, the rest of it opening) and a core-held re-arm (`core_held.rs`): it
    /// also counts every live reduce-only LIMIT a conditional fire released ([`CoreCold::fired_limit_closes`]),
    /// whether or not it crosses the market. Such a limit is the close of a stop that already fired (a
    /// stop-limit's gapped limit rests above a falling market), so a second fire beside it is capped to what is
    /// left, or dropped in words, and two of them never both go out and flip the position on a venue that sends
    /// no reduce-only flag. Not for the risk sweeps: a resting limit that may never fill must not stop a margin
    /// call. ⚠ Core memory: after a restart a limit released before it counts only when it crosses.
    ///
    /// How often: once per conditional fire that closes (a fired arm's cap) and per core-held re-arm; never per bar,
    /// quote or fill.
    pub(crate) fn core_held_closes_in_flight(
        &self,
        engine_index: usize,
        symbol: &str,
        side: i32,
    ) -> f64 {
        self.closes_out(engine_index, symbol, side, None, true)
    }

    /// The one walk of the two above; `fired_limits` adds the limits a fire released.
    ///
    /// How often: once per call of [`Self::closes_in_flight`] or [`Self::core_held_closes_in_flight`].
    fn closes_out(
        &self,
        engine_index: usize,
        symbol: &str,
        side: i32,
        except_mount: Option<usize>,
        fired_limits: bool,
    ) -> f64 {
        let engine = self.engine(engine_index);
        engine
            .registry
            .live_numbered()
            .filter(|(number, order_client_id, mo)| {
                let r = &mo.request;
                mo.status.is_live()
                    && r.reduce_only
                    && r.side == side
                    && (r.symbol == symbol || (r.symbol.is_empty() && engine.symbol == symbol))
                    && except_mount.is_none_or(|m| {
                        // by its number; an unnumbered order (a restored one) by its key
                        let mount = match number {
                            Some(n) => self.hot.orders.mount(*n),
                            None => self.mount_of_key_on(Some(engine_index), *order_client_id),
                        };
                        mount != Some(m)
                    })
                    && match r.order_type {
                        vike_model::OrderType::Market => true,
                        vike_model::OrderType::Limit => {
                            (fired_limits
                                && !self.cold.fired_limit_closes.is_empty()
                                && number.is_some_and(|n| self.cold.fired_limit_closes.contains(n)))
                                || self.limit_crosses(engine_index, r, symbol)
                        }
                        _ => false,
                    }
            })
            .map(|(_, _, mo)| mo.request.qty - mo.filled_qty)
            .filter(|r| r.is_finite() && *r > 0.0)
            .sum()
    }

    /// Whether the reduce-only LIMIT `r` of engine `engine_index` is priced THROUGH the market of `symbol` (the engine's
    /// own symbol when the order names none): a sell at or below the bid it would hit, a buy at or above the ask.
    /// The sell closes a long (so the bid, as the valuation law reads a long) and the buy a short (the ask).
    /// `false` when the order carries no usable price or the board has no price for the symbol: an order we
    /// cannot place against the market is not counted.
    ///
    /// How often: once per live reduce-only LIMIT order [`Self::closes_out`] meets on the symbol and side.
    fn limit_crosses(&self, engine_index: usize, r: &OrderRequest, symbol: &str) -> bool {
        let Some(limit) = r.price.filter(|p| p.is_finite() && *p > 0.0) else { return false };
        let engine = self.engine(engine_index);
        let held = if r.side < 0 { 1.0 } else { -1.0 }; // the sign of the position the close reduces
        let Some(market) = engine.resolved_position_price(
            engine.instrument(if r.symbol.is_empty() { symbol.into() } else { r.symbol }),
            held,
            &self.hot.config.price_config,
        ) else {
            return false;
        };
        if r.side < 0 { limit <= market } else { limit >= market }
    }

    /// What a reduce-only order on `side` can still take off engine `engine_index`'s book of `symbol`, or `None` on a
    /// FLAT local book (the gate nets the venue's own evidence there, so the caller asks for what it wanted).
    /// A sell closes a long and a buy a short, each from ITS bucket: the one-way `Both` bucket when it holds
    /// anything, else the hedge `Long` and `Short` buckets apart (`Long + Short` would read a long 10 beside a
    /// short 6 as a net long 4, clamping the long's close and skipping the short's).
    ///
    /// How often: once per latched mount's flatten or re-offer sized, per flatten close that takes something, per take
    /// settled and per [`Self::closes_room`]; never per bar, quote, order or fill.
    fn close_room(&self, engine_index: usize, symbol: &str, side: i32) -> Option<f64> {
        use vike_model::events::PositionSide::{Both, Long, Short};
        let engine = self.engine(engine_index);
        let symbol = vike_marketdata::Symbol::new(symbol);
        let both = engine.position_size_of_key(symbol, Both);
        let (long, short) = if both == 0.0 {
            (engine.position_size_of_key(symbol, Long), engine.position_size_of_key(symbol, Short))
        } else {
            (0.0, 0.0)
        };
        if both == 0.0 && long == 0.0 && short == 0.0 {
            return None;
        }
        // signed sizes: a long is positive and a short negative in every bucket
        let held = if side < 0 {
            both.max(0.0) + long.max(0.0)
        } else {
            (-both).max(0.0) + (-short).max(0.0)
        };
        Some(held)
    }

    /// How much of `want` a reduce-only close of mount `i`'s `symbol` on `side` may still ask for: at most what
    /// that side of its ENGINE's book holds ([`Self::close_room`]), less the market closes already out on that
    /// symbol and side ([`Self::closes_in_flight`]: the margin call's close of this very sweep, a bar's, a
    /// strategy's own exit), except the mount's own, which the latch has just canceled. `want` unchanged on a
    /// flat local book, and 0 when the book is on the side the mount closes TOWARD (nothing to reduce). The
    /// simple alternative, skipping the flatten while the engine's margin call is quiet, would miss every close
    /// that is not the margin call's. The engine is the one the row lives on ([`Self::mount_row_engine`]).
    ///
    /// How often: once per leg of a latched mount's flatten (the budget latch's sweep); never per bar.
    pub(crate) fn flatten_quantity(
        &self,
        i: usize,
        (venue, account): (
            vike_model::Venue,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        symbol: &str,
        side: i32,
        want: f64,
    ) -> f64 {
        let engine_index = self.mount_row_engine(i, venue, account);
        let Some(room) = self.close_room(engine_index, symbol, side) else { return want };
        want.min(room - self.closes_in_flight(engine_index, symbol, side, Some(i))).max(0.0)
    }

    /// How much of a LATCHED mount's flatten may be asked for AGAIN ([`Self::reoffer_mount_flatten`]): the
    /// attributed size `want` at most what that side of the ENGINE's book holds ([`Self::close_room`]; `want`
    /// on a flat local book, which the gate nets against the venue's own evidence), less EVERY live reduce-only
    /// MARKET close on that symbol and side. Unlike [`Self::flatten_quantity`], which runs right after the latch
    /// canceled the mount's own orders, nothing has canceled them here: the mount's earlier flatten, when it
    /// is still out, is cover and is not stacked on.
    ///
    /// How often: once per latched mount's re-offer ([`Self::reoffer_mount_flatten`]: a risk-clock sweep, an operator's
    /// un-latch).
    pub(crate) fn reoffer_quantity(
        &self,
        i: usize,
        (venue, account): (
            vike_model::Venue,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        symbol: &str,
        side: i32,
        want: f64,
    ) -> f64 {
        let engine_index = self.mount_row_engine(i, venue, account);
        let cap = self.close_room(engine_index, symbol, side).map_or(want, |room| want.min(room));
        (cap - self.closes_in_flight(engine_index, symbol, side, None)).max(0.0)
    }

    /// How much of a CLOSING mount's share may be asked for (the operator's stop-and-close,
    /// `mount_runtime.rs`'s `unmount_close_step`), and what is already out: the share `want` at most what that side of
    /// the ENGINE's book holds ([`Self::close_room`]), less the closes in flight there ([`Self::closes_in_flight`],
    /// `except_mount` its own: the mount's orders its begin has just cancelled). Returns `(quantity, in flight)`.
    ///
    /// ⚠ Unlike [`Self::flatten_quantity`] and [`Self::reoffer_quantity`], a FLAT local book is NO room, at the first
    /// send and at every later one: an operator's close is never sent into a book that shows nothing to reduce (a
    /// venue that does not clip a reduce-only order would open the opposite position), so the rest waits until the
    /// book shows it (R37).
    ///
    /// How often: once per open row of a closing mount, per offer of its close, and per open row a paper four-bar close
    /// sizes (`moment.rs`'s `close_bars_missing`); never per bar.
    pub(crate) fn unmount_close_quantity(
        &self,
        i: usize,
        (venue, account): (
            vike_model::Venue,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        symbol: &str,
        side: i32,
        want: f64,
        except_mount: Option<usize>,
    ) -> (f64, f64) {
        let engine_index = self.mount_row_engine(i, venue, account);
        let in_flight = self.closes_in_flight(engine_index, symbol, side, except_mount);
        let room = self.close_room(engine_index, symbol, side).unwrap_or(0.0);
        ((want.min(room) - in_flight).max(0.0), in_flight)
    }

    /// Whether the cancel of the live order `key` on engine `engine_index` is already out: the venue holds it at
    /// `PendingCancel`, or our cancel left and is unanswered (a local cancel moves no status). Never sent twice: a
    /// flatten's take watches such an order, and a withdrawn modify sends its replacement no second cancel.
    ///
    /// How often: once per live order a take walks, and per order a modify's withdrawal, resume or row read judges;
    /// never per bar, quote or fill.
    pub(crate) fn cancel_out(&self, engine_index: usize, key: OrderIdKey) -> bool {
        let engine = self.engine(engine_index);
        engine.registry.status_of(&key) == Some(vike_model::OrderStatus::PendingCancel)
            || engine.unanswered_commands().any(|(k, command, _)| {
                k == key && command == vike_execution::UnansweredCommand::Cancel
            })
    }

    /// **The ONE door a flatten's close goes through** (this module's doc): `lower_flatten` (an operator's `Flatten`
    /// and every `MarketExit` leg), the margin call (`sweep_margin_call_engine`) and the budget latch
    /// (`send_mount_flatten`, `owner` its latched mount). What rests that would reverse the close `req` is taken
    /// first ([`Self::take_resting_closes`]), then `req` is sent on `route`, and what was taken is kept by the close's
    /// number until it ends ([`Self::settle_takes`]). Returns what `apply_intent_numbered` does.
    ///
    /// How often: once per flatten close: an operator's `Flatten` or `MarketExit` leg, a margin-call close, a budget
    /// latch's flatten; never per bar, quote or fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn send_close(
        &mut self,
        engine_index: usize,
        req: OrderRequest,
        (route, owner): (EngineRoute, Option<usize>),
        cancel_intent: OrderCancelIntent,
        now: i64,
    ) -> (Vec<OrderClientId>, Vec<OrderCoreId>) {
        let take = self.take_resting_closes(engine_index, &req, route, owner, now);
        let sent = self.apply_intent_numbered(
            OrderIntent::Submit(Box::new(req)),
            now,
            cancel_intent,
            route,
        );
        if let Some(mut take) = take {
            // the take judged the leg admitted, and `lower_submit` mints before any later refusal: the boot binds the
            // take to that mint (`crates/vike-journal/src/fold/tail.rs`'s `takes_after`)
            debug_assert!(!sent.1.is_empty(), "a take's leg is minted");
            take.order = sent.1.first().map(|&n| self.key_of_leg(n));
            self.cold.takes.push(take);
            // settled at the boundary beside the orders the core works (`run_loop.rs`'s `drive_worked_orders`)
            self.rare |= RARE_WORKS_ORDERS;
        }
        sent
    }

    /// **Take what rests on engine `engine_index` that would open the opposite side once the close `leg` (a reduce-only
    /// market, about to be submitted on `route`) has filled**, or say what still rests when it cannot (D6, this
    /// module's doc). [`Self::send_close`]'s first step; `owner`: the latched mount whose close this is, which takes
    /// only that mount's own (decision 0249: every other mount keeps trading) and measures them against its own share
    /// ([`Self::owner_share`]), `None` everyone's against the account's book.
    ///
    /// **What may be taken**, by number and key, on the leg's symbol and side (the closing side):
    /// - a live registry order that is not a market order (that one is in flight, not resting), not a combo and not an
    ///   emulated parent's child, and that its venue would not clip: `!(reduce_only && clips_reduce_only)`, the
    ///   venue's fact (`vike_model::Venue::clips_reduce_only`). One already ending (`PendingCancel`, or a cancel out) is WATCHED, not cancelled twice: a
    ///   refusal of its cancel leaves it resting, and the settle sees to it as to one the take cancelled;
    /// - an order held for its release, and an emulated parent, by the same rule: PARKED in place, not ended;
    /// - a PLAIN conditional arm firing onto this engine: on a flat book its fire is an opening
    ///   (`submit_fired`), whatever the venue. A core-held (reduce-only) arm is capped and dropped on a flat book;
    /// - a MODIFY in flight on this engine, or waiting for its mount or account (`CoreCold::pending_modifies`), whose
    ///   replacement passes the same tests: what it counts, each order once, and
    ///   what taking it does is the ONE table's (`crates/vike-core/src/runtime/cold/modify_rest.rs`, [`order_take_modify`]);
    ///   a replacement still to place is sized at its planned size. A modify the take withdraws goes by the one
    ///   withdrawal law ([`Self::withdraw_modifies_where`]), its old order watched or, already gone, remembered as one
    ///   the take cancelled, so a failed close names it lost (one no registry holds, its end unproven, gets its cancel
    ///   once through its account's client, as its resume would have sent it: the withdrawn modify never sends it, and
    ///   one its resume already sent goes no second time); one it keeps answers for its own orders, and what its row is
    ///   ending stays watched. An emulated parent's child's goes with its parent, as in the walk: withdrawn when the
    ///   parent is taken, and named by it.
    ///
    /// What the book can still take after the leg and the closes in flight stays, the STOPS first (a stop-loss is
    /// kept before any take-profit), so a partial close (a margin call's, one mount's share) keeps the closes the rest
    /// of the position absorbs; one that does not fit whole is cut down to what is left where its venue modifies it in
    /// place, by the one modify path, else taken (a replacement counted above its own size is never cut: taken whole).
    /// A flatten's is 0: everything that reverses is taken.
    ///
    /// **An entry part-filled past what stays** (a bracket's, a plain OTO parent's, on the other side), whose held
    /// exits on the close's side would come out at its full size once its remainder fills and reverse what the close
    /// left, has its remainder cancelled and those exits dropped at once (`OrderTakeClose::ended`): a remainder that fills
    /// before its cancel lands then releases none.
    ///
    /// **Never strip protection and then fail to close**: nothing is taken unless the leg passes the stopped account,
    /// the capability preflight and a dry run of its engine's gate (the throttle slot handed back), and its market is
    /// open at `now` ([`Self::market_open`]). Otherwise nothing is taken and a warning names what still rests. A leg
    /// that still ends unfilled gets back what the core held ([`Self::settle_takes`]).
    ///
    /// **Durable first** (this module's doc): the take's record goes down before any of it, so it is the disarm of each
    /// arm and the end of each dropped exit (neither journals again); a venue cancel or cut is answered by the venue's
    /// journaled event, and a parked order never left its store. A replay core takes nothing: the record is how the live
    /// take reaches it.
    ///
    /// How often: once per flatten close ([`Self::send_close`]'s first step).
    #[cold]
    #[inline(never)]
    pub(crate) fn take_resting_closes(
        &mut self,
        engine_index: usize,
        leg: &OrderRequest,
        route: EngineRoute,
        owner: Option<usize>,
        now: i64,
    ) -> Option<OrderTakeClose> {
        if self.hot.config.replay_core {
            return None;
        }
        let (side, symbol) = (leg.side, leg.symbol);
        let engine = self.engine(engine_index);
        let venue = engine.venue;
        // the venue's fact as it stands (oanda's `false` too: the twin-law spec owns that row)
        let enforced = venue.clips_reduce_only();
        // a whole-exit venue's `Native` moves a price, never a size (`vike_venues::venue_modify_mode`'s module doc)
        let resizes = !vike_venues::venue_caps::WHOLE_EXIT_VENUES.iter().any(|w| w.venue == venue);
        let own_symbol = engine.symbol;
        let on_symbol =
            |r: &OrderRequest| r.symbol == symbol || (r.symbol.is_empty() && own_symbol == symbol);
        let reverses =
            |r: &OrderRequest| r.side == side && on_symbol(r) && !(r.reduce_only && enforced);
        let owned = |mount: Option<usize>| owner.is_none_or(|i| mount == Some(i));
        // an order of the latch's owner: by its number; an unnumbered one (a restored order) by its key
        let owns = |core: &Self, id: Option<OrderCoreId>, key: OrderIdKey| {
            owner.is_none()
                || owned(match id {
                    Some(n) => core.hot.orders.mount(n),
                    None => core.mount_of_key_on(Some(engine_index), key),
                })
        };
        // a modify in flight whose replacement would reverse the position (on this engine, the owner's)
        let moves = |core: &Self, e: usize, old: OrderIdKey, body: &OrderRequest| {
            e == engine_index
                && reverses(body)
                && owns(core, core.hot.orders.id_on_key(engine_index, old), old)
        };
        // what may still rest once the leg and the owner's closes in flight have filled (the one sizing); a flatten's is 0
        let [room, _] = self.closes_room(engine_index, (venue, symbol), side, owner, [0.0; 2]);
        let mut remains = (room - leg.qty).max(0.0);
        let mut after = (self.close_room(engine_index, symbol.as_str(), side).unwrap_or(0.0)
            - leg.qty)
            .max(0.0);
        if let Some(i) = owner {
            after = after
                .min((self.owner_share(i, engine_index, (venue, symbol), side) - leg.qty).max(0.0));
        }
        // what rests on the close's side: each with what it still fills and whether it is a stop
        let mut found: Vec<(Rest, f64, bool)> = Vec::new();
        let (mut entries, mut watched) = (Vec::new(), Vec::new());
        for (number, key, mo) in engine.registry.live_numbered() {
            let r = &mo.request;
            if !mo.status.is_live()
                || r.order_type == vike_model::OrderType::Market
                || !r.combo_legs.is_empty()
                || !on_symbol(r)
            {
                continue;
            }
            // an emulated parent's child goes with its parent, below
            let id = number.or_else(|| self.hot.orders.id_on_key(engine_index, key));
            if id.is_some_and(|id| self.cold.emulated.child_of.get(id).is_some()) {
                continue;
            }
            if !owns(self, id, key) {
                continue;
            }
            if self.cancel_out(engine_index, key) {
                // its cancel is already out (a `MarketExit`'s, the latch's, its owner's): watched, never cancelled twice
                if reverses(r) {
                    watched.push(key);
                }
                continue;
            }
            if reverses(r) {
                let rest = Rest::Location(OrderLocation::Live { engine: engine_index, order: key });
                found.push((rest, r.qty - mo.filled_qty, is_stop(&r.order_type)));
            } else if let Some(n) = id.filter(|&n| {
                r.side == -side && mo.filled_qty > remains + 1e-12 && self.holds_exits_on(n, side)
            }) {
                entries.push((key, n));
            }
        }
        let on_engine =
            |route_key| self.engine_index_for_route_key(route_key) == Some(engine_index);
        for (n, held) in self.cold.held_releases.iter() {
            let r = &held.request;
            if on_engine(held.route_key) && reverses(r) && owned(self.hot.orders.mount(n)) {
                let rest = Rest::Location(OrderLocation::HeldRelease(n));
                found.push((rest, r.qty, is_stop(&r.order_type)));
            }
        }
        for (n, parent) in self.cold.emulated.working.iter() {
            let r = &parent.request;
            if on_engine(parent.route_key) && reverses(r) && owned(self.hot.orders.mount(n)) {
                let rest = Rest::Location(OrderLocation::EmulatedWorking(n));
                found.push((rest, r.qty - parent.filled, is_stop(&r.order_type)));
            }
        }
        for (instrument, book) in &self.cold.emulated.order_emulation_arms {
            if instrument.venue != venue || instrument.symbol != symbol {
                continue;
            }
            for (arm, armed) in book.iter() {
                let o = &armed.order;
                let row = self.cold.emulated.cond_engine.get(arm);
                if !row.is_some_and(|a| a.reduce_only)
                    && o.side == side
                    && o.size > 0.0
                    && self.armed_engine(arm, venue) == Some(engine_index)
                    && owned(row.and_then(|a| a.mount))
                {
                    use vike_model::OrderKind::{Stop, StopLimit, Trailing, TrailingLimit};
                    let stop = matches!(o.kind, Stop | StopLimit | Trailing | TrailingLimit);
                    found.push((Rest::Location(OrderLocation::EmulatedArm(arm)), o.size, stop));
                }
            }
        }
        // the moves in flight, read without withdrawing (the law's test answers `false`): what each counts, and what
        // taking it does, is the one table's (`order_take_modify`); an emulated child's goes with its parent, as in the
        // walk
        let mut moving: Vec<Moving> = Vec::new();
        if self.modifies_open() {
            self.withdraw_modifies_where(|core, e, old, body| {
                if moves(core, e, old, body)
                    && !moving.iter().any(|m| m.old == old)
                    && let Some(state) = core.order_at_venue_modify(e, old)
                {
                    let parent = core.hot.orders.id_on_key(e, old);
                    let parent = parent.and_then(|id| core.cold.emulated.child_of.get(id).copied());
                    let take = order_take_modify(state);
                    if parent.is_none() && take.future {
                        found.push((Rest::Move(old), body.qty, is_stop(&body.order_type)));
                    }
                    let old_left = (core.engine(e).registry.get(&old))
                        .filter(|_| take.at_old)
                        .map_or(0.0, |mo| mo.request.qty - mo.filled_qty);
                    let resent = state.waiting && state.cancel_sent;
                    let unheld = state.waiting && state.old == OrderAtVenueLeg::Unknown && !resent;
                    let new = state.new_key;
                    moving.push(Moving { old, new, parent, take, old_left, unheld, resent });
                }
                false
            });
        }
        // a move's order its row does not count leaves the walk's count: the move cancels it, or it is ending; a
        // replacement counted at its old order's left is raised to it
        let mut uncounted: Vec<(OrderIdKey, OrderIdKey)> = Vec::new();
        if !moving.is_empty() {
            found.retain_mut(|f| {
                let Rest::Location(OrderLocation::Live { order: key, .. }) = f.0 else {
                    return true;
                };
                let mine = |m: &&Moving| m.parent.is_none() && (m.old == key || m.new == Some(key));
                let Some(m) = moving.iter().find(mine) else { return true };
                let counted = if m.old == key { m.take.old } else { m.take.new };
                if m.new == Some(key) && m.take.at_old {
                    f.1 = f.1.max(m.old_left);
                }
                if !counted {
                    uncounted.push((m.old, key));
                }
                counted
            });
        }
        // the stops first (a stable sort: the walk order within each)
        found.sort_by_key(|f| !f.2);
        let (budget, mut kept_stops) = (remains, 0.0);
        let (mut taken, mut cut) = (Vec::new(), Vec::new());
        for (rest, left, stop) in found {
            if left <= remains + 1e-12 {
                remains -= left;
                kept_stops += if stop { left } else { 0.0 };
                continue;
            }
            // a venue order its venue resizes in place is cut to what fits, its fill read here: nothing between the walk
            // and this loop changes the registry. One counted above its own remainder (a replacement at its old order's
            // left, `OrderTakeModify::at_old`) is never cut: a cut would raise it; it is taken whole
            let fits = match rest {
                Rest::Location(OrderLocation::Live { engine, order }) if remains > 1e-12 => {
                    let book = self.engine(engine);
                    (book.registry.get(&order))
                        .filter(|mo| {
                            left <= mo.request.qty - mo.filled_qty + 1e-12
                                && resizes
                                && book.modify_mode_of(&mo.request) == Some(ModifyMode::Native)
                        })
                        .map(|mo| (order, mo.filled_qty))
                }
                _ => None,
            };
            match fits {
                Some((key, filled)) => {
                    kept_stops += if stop { remains } else { 0.0 };
                    cut.push((key, filled + remains));
                    remains = 0.0;
                }
                None => taken.push(rest),
            }
        }
        // the moves the take withdraws: one whose replacement it took (counted standing, or still to place), whose old
        // order it took where the row says that withdraws, and an emulated child's beside its parent taken
        let withdraw: Vec<OrderIdKey> = moving
            .iter()
            .filter(|m| {
                taken.iter().any(|rest| match (rest, m.parent) {
                    (
                        &Rest::Location(
                            OrderLocation::HeldRelease(n) | OrderLocation::EmulatedWorking(n),
                        ),
                        Some(p),
                    ) => n == p,
                    (&Rest::Move(key), None) => key == m.old,
                    (&Rest::Location(OrderLocation::Live { order: key, .. }), None) => {
                        m.new == Some(key) || (m.take.old_withdraws && key == m.old)
                    }
                    _ => false,
                })
            })
            .map(|m| m.old)
            .collect();
        // a move the take keeps answers for its own orders: watched only where its row is ending them
        // (`OrderTakeModify::watch`), its uncounted order too; what a withdrawn one would have cancelled, the take
        // cancels, once
        let watches = |old: OrderIdKey| moving.iter().any(|m| m.old == old && m.take.watch);
        watched.retain(|&k| {
            moving.iter().all(|m| {
                withdraw.contains(&m.old) || m.take.watch || (m.old != k && m.new != Some(k))
            })
        });
        let (uncounted, kept): (Vec<_>, Vec<_>) =
            uncounted.into_iter().partition(|&(old, _)| withdraw.contains(&old));
        watched.extend(kept.into_iter().filter(|&(old, _)| watches(old)).map(|(_, key)| key));
        let kept_watched = kept_moves_old(&moving, &withdraw, &watched);
        if taken.is_empty()
            && cut.is_empty()
            && entries.is_empty()
            && watched.is_empty()
            && kept_watched.is_empty()
        {
            return None;
        }
        // a move whose old order no registry holds, whose end is unproven and whose cancel this process has not sent
        // again: that cancel, which the withdrawn move will never send, goes once through its account's client, as its
        // resume would have sent it (`cold/modify.rs`'s `cancel_unheld`)
        let unheld: Vec<OrderIdKey> = (taken.iter())
            .filter_map(|rest| match *rest {
                Rest::Move(old) => Some(old),
                _ => None,
            })
            .filter(|&old| moving.iter().any(|m| m.old == old && m.unheld))
            .collect();
        // each by its key once: a move's is its old order's, which may rest beside it
        let mut keys: Vec<OrderIdKey> = Vec::new();
        for key in taken
            .iter()
            .filter_map(|rest| match *rest {
                Rest::Location(
                    OrderLocation::Live { order: key, .. } | OrderLocation::EmulatedArm(key),
                )
                | Rest::Move(key) => Some(key),
                Rest::Location(
                    OrderLocation::HeldRelease(n) | OrderLocation::EmulatedWorking(n),
                ) => Some(self.key_of_leg(n)),
                // the walk builds no other place
                Rest::Location(_) => None,
            })
            .chain(cut.iter().map(|&(key, _)| key))
            .chain(entries.iter().map(|&(key, _)| key))
        {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        let (count, orders) = (keys.len(), self.names_of_keys(&keys));
        let admitted = self.leg_admitted(engine_index, leg, route, now);
        if !(admitted && self.market_open(venue, symbol, now)) {
            // a watched order alone says nothing: its own cancel answers for it
            if count > 0 {
                let note = if admitted {
                    NoteCoreOrder::ClosesLeftMarketClosed { venue, symbol, count, orders }
                } else {
                    NoteCoreOrder::ClosesLeftRefused { venue, symbol, count, orders }
                };
                tracing::warn!(target: "vike_core::core", left = count, "{note}");
                self.say_note(&note);
            }
            return None;
        }
        let mut take = OrderTakeClose {
            engine_index,
            venue,
            symbol,
            side,
            owner,
            order: None,
            after,
            kept: budget - remains,
            kept_stops,
            venue_orders: Vec::new(),
            watched: Vec::new(),
            cuts: cut,
            parked: Vec::new(),
            arms: Vec::new(),
            ended: Vec::new(),
            stage: OrderStageTake::Placed { since: None, noted: false },
            owner_pending: None,
            read: None,
        };
        let mut cancels: Vec<OrderIdKey> = entries.iter().map(|&(key, _)| key).collect();
        let mut moved = Vec::new();
        for rest in taken {
            match rest {
                Rest::Location(OrderLocation::Live { order, .. }) => cancels.push(order),
                Rest::Move(old) => moved.push(old),
                Rest::Location(
                    OrderLocation::HeldRelease(n) | OrderLocation::EmulatedWorking(n),
                ) => {
                    take.parked.push(n);
                }
                Rest::Location(OrderLocation::EmulatedArm(arm)) => {
                    // the walk takes only the arms of the close's own book
                    let instrument = vike_model::InstrumentKey { venue, symbol };
                    let armed =
                        self.cold.emulated.order_emulation_arms.get(&instrument).and_then(|b| {
                            b.iter().find(|(k, _)| *k == arm).map(|(_, a)| a.clone())
                        });
                    // an arm with no row fires onto the engine `armed_engine` found: put back with that row
                    let row = self.cold.emulated.cond_engine.get(arm).copied().unwrap_or(
                        OrderEmulationArmRoute {
                            engine: engine_index,
                            mount: None,
                            reduce_only: false,
                            covered: false,
                            rearms: 0,
                            id: None,
                            named: None,
                        },
                    );
                    if let Some(armed) = armed {
                        take.arms.push((instrument, arm, armed, row));
                    }
                }
                // the walk builds no other place (a held exit, one not adopted yet or held as a row, ended, unknown)
                Rest::Location(_) => {}
            }
        }
        // a waiting move's old order its resume already cancelled (a pass adopted it since): no second cancel; it stays
        // among the venue orders as a moved one, so the settle cancels it again if it still rests
        let resent = |old: OrderIdKey| moving.iter().any(|m| m.old == old && m.resent);
        cancels.extend(uncounted.into_iter().filter(|&(old, _)| !resent(old)).map(|(_, key)| key));
        // each cancelled entry's held exits on the close's side go now, not at the cancel's answer
        let mut dropped = Vec::new();
        for &(_, n) in &entries {
            for c in self.cold.contingency.children_of(n) {
                if self.cold.contingency.is_held(c)
                    && self.cold.held_orders.get(c).is_some_and(|h| h.side == side)
                {
                    take.ended.push(self.key_of_leg(c));
                    dropped.push(c);
                }
            }
        }
        take.venue_orders.clone_from(&cancels);
        // a kept move's old order rides the row apart, never among its venue orders: a row naming it there would
        // restore the move withdrawn
        take.watched = kept_watched;
        take.venue_orders.extend(watched);
        // a move's old order is one the take cancelled: watched while its cancel is out, else remembered here
        for old in moved {
            if !take.venue_orders.contains(&old) {
                take.venue_orders.push(old);
            }
        }
        // DURABLE FIRST: the record before any of it, so a crash restores all of it or none (this module's doc)
        if !self.journal_takes(now, &take) {
            return None;
        }
        if !withdraw.is_empty() {
            // the moves the sizing took: no replacement of theirs goes after the leg (the one withdrawal law)
            self.withdraw_modifies_where(|core, e, old, body| {
                withdraw.contains(&old) && moves(core, e, old, body)
            });
        }
        for &old in &unheld {
            self.cancel_unheld(engine_index, old, symbol);
        }
        // its record is each arm's disarm (`replay_tail`, `fold_conditionals`): nothing more is journaled
        for (instrument, arm, _, _) in &take.arms {
            if let Some(book) = self.cold.emulated.book_mut(*instrument) {
                book.disarm(*arm);
            }
            self.cold.emulated.with(&mut self.rare, |e| e.forget_arm(*arm));
        }
        if !take.arms.is_empty() {
            self.refresh_tick_conditionals();
        }
        for c in dropped {
            self.cancel_held(c, vike_model::events::CancelCause::User);
        }
        // a parked emulated parent's live child (on this engine, as its parent) leaves the venue now: it would fill
        // once the position is flat; the law hears its end and places again if the parent goes back
        for &n in &take.parked {
            if let Some(child) = self.cold.emulated.working.get(n).and_then(|p| p.child) {
                let engine = self.engine_mut(engine_index);
                engine.cancel_order_with_intent(
                    child,
                    OrderCancelIntent::RiskOff,
                    vike_model::events::CancelCause::User,
                );
            }
        }
        self.cancel_taken(engine_index, &cancels);
        for &(key, qty) in &take.cuts {
            // native on this venue: the venue's own `OrderModified`, journaled, is its record
            let modify = OrderIntent::Modify {
                order_client_id: key,
                new_qty: Some(qty),
                new_price: None,
                new_trigger_price: None,
            };
            self.apply_intent_routed(modify, now, OrderCancelIntent::RiskOff, route);
        }
        if count > 0 {
            let note = NoteCoreOrder::ClosesTaken { venue, symbol, count, orders };
            tracing::info!(target: "vike_core::core", taken = count, "{note}");
            self.say_note(&note);
        }
        self.hot.dirty = true;
        Some(take)
    }

    /// **What each close that took or watches something comes to once it ends** (this module's doc): the drain-loop
    /// boundary's look (`run_loop.rs`'s `drive_worked_orders`, once per drained batch while one is out, never per
    /// message; a replay core holds none). A close still live keeps what it took, a part-filled one too, however long
    /// on a live core: one still
    /// out past the bound is named ONCE in `closes_unconfirmed`, nothing it took back. Once it ended, a take still WAITS
    /// while an order it cancelled or cut is not answered (the answer says whether each order still rests), while a
    /// restored take's account owes its first reconcile pass on a live core (its book is the journal's until the pass),
    /// while the move of a replace-first pair it watches is in flight (`OrderTakeClose::watched`: its end says whether
    /// both orders rest, so a failed close's stops go back only after it, the replacement's answer and, past a refused
    /// cancel of the old order, `vike_execution::modify::CANCEL_WAIT_MS`: the S3 spec's 4c, step 2), and while a
    /// restored latch take's mount is not mounted again, each no longer than [`Self::closes_wait_bound`] from
    /// the first look once the close ended; a restored take's close, whose end may never reach the node, no longer than
    /// the bound from the new core's first look (it then counts in flight, so nothing goes back beside it). It then
    /// settles on what is known and names the rest UNCONFIRMED. A cut the venue refused is taken whole while the close
    /// is out or once it filled something ([`Self::cancel_refused_cuts`]); beside a close that filled nothing it is left
    /// whole as it rests.
    /// One that FILLED, or ended with that side of its book holding nothing, ends what it parked for good, each
    /// through a JOURNALED cancel a replay re-applies (an arm and a dropped exit are gone by the take's record; a venue
    /// order was answered by the venue), and cancels again what still rests ([`Self::end_taken`]). One that ended any
    /// other way with the position still standing puts back what the core held ([`Self::put_back`]). A latched mount's
    /// take measures what stands by that mount's own share ([`Self::owner_share`]). Each settled take leaves the
    /// `Snapshot` this boundary then writes (`RARE_MOUNT_SNAP_DUE`).
    ///
    /// How often: once per drained batch while a flatten's close took or watches something (`drive_worked_orders`);
    /// never per message.
    #[cold]
    #[inline(never)]
    pub(crate) fn settle_takes(&mut self, now: i64) {
        let mut settled = false;
        let bound = self.closes_wait_bound();
        for mut take in std::mem::take(&mut self.cold.takes) {
            let i = take.engine_index;
            // a runtime mount is mounted again after the boot: its slot is found by its id once it is
            if let Some(id) = take.owner_pending
                && let Some(slot) = self.hot.mount_ids.position(id)
            {
                (take.owner, take.owner_pending) = (Some(slot), None);
            }
            // (ended, filled, filled whole) of the close by its own order: its number, else (a restored one) its key
            let figures = take.order.map(|leg| {
                let registry = &self.engine(i).registry;
                let at = self.hot.orders.id_on_key(i, leg).and_then(|n| registry.position_of(n));
                at.or_else(|| registry.get_index_of(&leg))
                    .and_then(|at| registry.figures_at(at))
                    .map(|mo| {
                        let whole = mo.filled_qty >= mo.request.qty * (1.0 - 1e-9);
                        (mo.status.is_terminal(), mo.filled_qty, whole)
                    })
            });
            // brought back by a restart: `Restored`, or `Settling` with its first pass read (only a restored take is read)
            let restored =
                take.read.is_some() || matches!(take.stage, OrderStageTake::Restored { .. });
            // a live core's restored book is the journal's (a cancel that landed while it was down, a close that ended
            // in a tail the book never folded): stale until its account's first reconcile pass, so nothing is judged or
            // put back by it before then
            let stale = restored
                && !self.engine(i).registry.frees_finished()
                && self.rare & RARE_FIRST_PASS_OWED != 0
                && self.first_pass_owed(i);
            let failed = match figures {
                None => true,
                Some(Some((ended, filled, _))) => ended && filled <= 1e-12,
                Some(None) => false,
            };
            if !stale && !failed && !take.cuts.is_empty() {
                // a refused cut beside a close that fills is taken whole; beside one that filled nothing it protects
                // what still stands as it rests
                self.cancel_refused_cuts(&mut take);
            }
            let live = matches!(figures, Some(Some((false, _, _))));
            let frees = self.engine(i).registry.frees_finished();
            // the take's step, its ONE match: a close still out is waited for until it ends, however long; only a
            // restored one's end may never reach the node, so every other step is bounded from its `since`
            let since = match &mut take.stage {
                OrderStageTake::Placed { since, noted } if live => {
                    // nothing else says an acknowledged close whose end is lost (the stuck-order watchdog answers only
                    // an order never acknowledged, and not while its link is down): past the bound it is said ONCE (a
                    // history core's close ends by its own clock)
                    let first = *since.get_or_insert(now);
                    if !frees && !*noted && now - first >= bound {
                        *noted = true;
                        let (venue, symbol) = (take.venue, take.symbol);
                        let leg = take.order.map(|leg| self.name_of_key(leg));
                        let more = leg.as_ref().map(close_still_out);
                        self.say_named(&[], more.into_iter().collect(), |count, orders| {
                            NoteCoreOrder::ClosesUnconfirmed {
                                venue,
                                symbol,
                                count,
                                orders,
                                again: 0,
                            }
                        });
                    }
                    self.cold.takes.push(take);
                    continue;
                }
                // its close ended: the first look once it did
                OrderStageTake::Placed { .. } => now,
                OrderStageTake::Restored { since } => *since.get_or_insert(now),
                OrderStageTake::Settling { since } => *since,
            };
            // judged once its close ended; a restored one once its first pass is read on a fresh book
            if !matches!(take.stage, OrderStageTake::Restored { .. })
                || (take.read.is_some() && !stale)
            {
                take.stage = OrderStageTake::Settling { since };
            }
            let due = now - since >= bound;
            let waits = stale
                || take.owner_pending.is_some()
                || self.answers_due(&take)
                || take.watched_move_in_flight(&|old| self.modify_in_flight(old));
            if (live || waits) && !due {
                self.cold.takes.push(take);
                continue;
            }
            take.judge_watched(&self.engine(i).registry);
            let mut open = self.close_room(i, take.symbol.as_str(), take.side);
            if let (Some(room), Some(mount)) = (open.as_mut(), take.owner) {
                *room = room.min(self.owner_share(mount, i, (take.venue, take.symbol), take.side));
            }
            let open = open.filter(|o| *o > 1e-12);
            let filled = match figures {
                Some(Some((_, _, whole))) => whole,
                // shortcut: a history core frees a finished close and its facts at the tail of the dispatch that saw it
                // end (`prune_due_terminal_order_client_ids`), before this boundary, so the book says what it filled (a
                // live core reads it so only once its first pass made the book fresh, `stale` above); wrong when another
                // order moved that side meanwhile; upgrade by keeping a taken close's fill past it.
                Some(None) => open.is_none_or(|open| open <= take.after + 1e-9),
                None => false,
            };
            settled = true;
            // a restored close still out at the bound: its end is not known
            let leg = take.order.filter(|_| live);
            match open {
                Some(open) if !filled => self.put_back(take, (open, failed), leg, now),
                _ => self.end_taken(take, leg),
            }
        }
        // a restart before that `Snapshot` settles the take again and finds what it did in place
        if settled && self.cold.journal.is_some() {
            self.rare |= RARE_MOUNT_SNAP_DUE;
        }
    }

    /// The cuts of `take` the venue REFUSED (the order still live above the size it asked for, no command of it
    /// unanswered) leave the order whole, which reverses as an uncut one does, so each is taken whole now: cancelled,
    /// and kept with the take's other cancelled venue orders (`OrderTakeClose::venue_orders`), its asked part no longer
    /// counted as kept (`OrderTakeClose::kept`). A cut whose order ended leaves the take; one that landed stays, named if the
    /// close does not fill whole ([`Self::put_back`]).
    ///
    /// How often: once per take holding a cut whose close did not fail, at each settle look.
    fn cancel_refused_cuts(&mut self, take: &mut OrderTakeClose) {
        let engine = self.engine(take.engine_index);
        let (mut refused, mut part, mut stops) = (Vec::new(), 0.0, 0.0);
        take.cuts.retain(|&(key, qty)| {
            let at = engine.registry.get_index_of(&key);
            let Some(mo) = at.and_then(|at| engine.registry.figures_at(at)) else { return false };
            if !mo.status.is_live() {
                return false;
            }
            if mo.request.qty <= qty + 1e-9
                || engine.unanswered_commands().any(|(k, _, _)| k == key)
            {
                return true;
            }
            let asked = (qty - mo.filled_qty).max(0.0);
            part += asked;
            stops += if is_stop(&mo.request.order_type) { asked } else { 0.0 };
            refused.push(key);
            false
        });
        if !refused.is_empty() {
            self.cancel_taken(take.engine_index, &refused);
            take.venue_orders.extend(refused);
            take.kept = (take.kept - part).max(0.0);
            take.kept_stops = (take.kept_stops - stops).max(0.0);
            self.hot.dirty = true;
        }
    }

    /// **How long a take waits once its close ended** (a restored one: from the new core's first look; the `since` of
    /// [`OrderStageTake`]'s `Restored` and `Settling`): the stuck-order watchdog's last resort
    /// (`vike_model::submit_ack_last_resort`), at the shipped default timeout where none is set. By then the watchdog has
    /// answered every cancel it answers; one it never answers (an order the venue holds at `PendingCancel`, a core with
    /// no ack timeout, an account stopped while the take waits, a restored close whose end never reached the node) is
    /// waited for no longer. A live core's close still out is waited for past it, and named once it is passed
    /// ([`OrderStageTake`]'s `Placed`).
    ///
    /// How often: once per settle look ([`Self::settle_takes`]).
    fn closes_wait_bound(&self) -> i64 {
        let timeout =
            self.hot.config.submit_ack_timeout.unwrap_or(vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT);
        vike_model::submit_ack_last_resort(timeout, self.hot.config.submit_ack_confirm_grace)
            .as_millis() as i64
    }

    /// Cancel the venue orders `keys` on engine `engine_index` as a take does: RISK-OFF, declared, each a rebalance's
    /// child told first.
    ///
    /// How often: once per take that cancels: the take itself, a refused cut taken whole, an end and a put-back that
    /// cancel again.
    fn cancel_taken(&mut self, engine_index: usize, keys: &[OrderIdKey]) {
        if keys.is_empty() {
            return;
        }
        if self.rare & RARE_WORKS_ORDERS != 0 && !self.cold.rebalances.is_empty() {
            for &key in keys {
                self.note_rebalance_child_cancel(key);
            }
        }
        self.engine_mut(engine_index).cancel_order_batch_with_intent(
            keys,
            OrderCancelIntent::RiskOff,
            vike_model::events::CancelCause::User,
        );
    }

    /// Whether an order `take` cancelled or cut is still to be answered: a command of it unanswered, or the venue holding
    /// it at `PendingCancel` (its end not said yet). The answer says whether it rests.
    ///
    /// How often: once per take whose close ended, at each settle look while it waits.
    fn answers_due(&self, take: &OrderTakeClose) -> bool {
        let i = take.engine_index;
        let ours =
            |key| take.venue_orders.contains(&key) || take.cuts.iter().any(|&(k, _)| k == key);
        self.engine(i).unanswered_commands().any(|(key, _, _)| ours(key))
            || take.venue_orders.iter().any(|&key| {
                self.venue_order(i, key)
                    .is_some_and(|mo| mo.status == vike_model::OrderStatus::PendingCancel)
            })
    }

    /// What `key`, a venue order a take holds, is on engine `i`, by its number, else (a restored one) its key.
    ///
    /// How often: once per venue order a take holds, each time its answers are asked, its live orders read
    /// ([`Self::order_at_venue_take`]) or a failed close puts back.
    fn venue_order(
        &self,
        i: usize,
        key: OrderIdKey,
    ) -> Option<vike_execution::execution_engine::OrderFigures<'_>> {
        let registry = &self.engine(i).registry;
        let at = self.hot.orders.id_on_key(i, key).and_then(|n| registry.position_of(n));
        at.or_else(|| registry.get_index_of(&key)).and_then(|at| registry.figures_at(at))
    }

    /// **What may still rest on `side` of engine `i`'s `symbol` once every close in flight of its owner has filled**,
    /// each class apart: `[the stops', the take-profits']`, each less what of that class already rests (`resting`). The
    /// ONE sizing of what a take keeps ([`Self::take_resting_closes`], nothing resting) and of what a failed close puts
    /// back ([`Self::put_back`]), for every take alike. The account's: what that side of the book holds
    /// ([`Self::close_room`], 0 on a flat book) less EVERY close in flight on it ([`Self::closes_in_flight`]). A latched
    /// mount `owner`'s: its own share ([`Self::owner_share`], at most the book) less its OWN closes in flight, never
    /// another owner's (the per-owner law). A crossing reduce-only limit the take kept or holds counts both in flight and
    /// as resting: conservative only.
    ///
    /// How often: once per flatten close that takes something and once per failed close's put-back.
    fn closes_room(
        &self,
        i: usize,
        (venue, symbol): (vike_model::Venue, vike_marketdata::Symbol),
        side: i32,
        owner: Option<usize>,
        resting: [f64; 2],
    ) -> [f64; 2] {
        let in_flight = self.closes_in_flight(i, symbol.as_str(), side, None);
        let book = self.close_room(i, symbol.as_str(), side).unwrap_or(0.0);
        let room = match owner {
            // shortcut: another owner's close in flight (an operator's flatten of the account) is not counted for a latched
            // mount, so once both fill what it puts back may open the other side; closed by the owner's manual-close ruling
            // (stop the strategy first, else refused) once that is coded (v11)
            Some(m) => {
                let own = in_flight - self.closes_in_flight(i, symbol.as_str(), side, Some(m));
                self.owner_share(m, i, (venue, symbol), side).min(book) - own
            }
            None => book - in_flight,
        };
        resting.map(|r| (room - r).max(0.0))
    }

    /// **The orders `take` holds at the venue that are still LIVE on its engine** (its venue orders, then its cuts), the
    /// stops first, each with what it rests beyond what the take kept, whether it is an ENTRY (the other side's opening,
    /// never a close), and whether its state is KNOWN: every command of it answered (its cancel refused, or never sent,
    /// `ExecutionEngine::note_not_sent`; its cut landed or refused) and, for a restored take, listed live by the first
    /// pass ([`Self::takes_read`]). One a row of that pass lists ended is GONE, whatever the restored book says.
    /// The rest is UNCONFIRMED: a command of it unanswered, the venue holding it at `PendingCancel`, a restored take's
    /// order no row of the pass names, or no pass yet.
    ///
    /// How often: once per settled take that ends or puts back ([`Self::end_taken`], [`Self::put_back`]).
    fn order_at_venue_take(&self, take: &OrderTakeClose) -> Vec<OrderAtVenueTake> {
        let i = take.engine_index;
        let engine = self.engine(i);
        let mut left = Vec::new();
        // brought back by a restart: `Restored`, or `Settling` with its first pass read (only a restored take is read)
        let restored = take.read.is_some() || matches!(take.stage, OrderStageTake::Restored { .. });
        let cuts = take.cuts.iter().map(|&(key, asked)| (key, Some(asked)));
        for (key, asked) in take.venue_orders.iter().map(|&key| (key, None)).chain(cuts) {
            let Some(mo) = self.venue_order(i, key).filter(|mo| mo.status.is_live()) else {
                continue;
            };
            let read = take.read.as_ref().and_then(|r| r.iter().find(|o| o.0 == key)).map(|o| o.1);
            if read == Some(false) {
                continue;
            }
            let due = mo.status == vike_model::OrderStatus::PendingCancel
                || engine.unanswered_commands().any(|(k, _, _)| k == key);
            let size = match asked {
                Some(asked) => (mo.request.qty - asked).max(0.0),
                None => mo.request.qty - mo.filled_qty,
            };
            let entry = mo.request.side != take.side;
            let stop = !entry && is_stop(&mo.request.order_type);
            let known = !due && (!restored || read == Some(true));
            left.push(OrderAtVenueTake { key, size, asked, stop, entry, known });
        }
        // the stops first (a stable sort: venue orders, then cuts, within each)
        left.sort_by_key(|l| !l.stop);
        left
    }

    /// Say the UNCONFIRMED orders `orders` of a take on `venue` `symbol` ([`Self::order_at_venue_take`], and its close if it is
    /// still out), `again` of them cancelled again, when there are any.
    ///
    /// How often: once per settled take with an unconfirmed order (an end, a put-back, a restored take's close).
    fn say_unconfirmed(
        &mut self,
        (venue, symbol): (vike_model::Venue, vike_marketdata::Symbol),
        keys: &[OrderIdKey],
        again: usize,
    ) {
        if keys.is_empty() {
            return;
        }
        let (count, orders) = (keys.len(), self.names_of_keys(keys));
        let note = NoteCoreOrder::ClosesUnconfirmed { venue, symbol, count, orders, again };
        tracing::warn!(target: "vike_core::core", unconfirmed = count, "{note}");
        self.say_note(&note);
    }

    /// Say one of `take`'s notes naming `keys` (and `more`, already named), when there is anything to name.
    ///
    /// How often: once per note a settled take, or a take that cannot take, says.
    fn say_named(
        &mut self,
        keys: &[OrderIdKey],
        more: Vec<String>,
        note: impl FnOnce(usize, String) -> NoteCoreOrder,
    ) {
        let count = keys.len() + more.len();
        if count == 0 {
            return;
        }
        let names = std::iter::once(self.names_of_keys(keys)).filter(|n| !n.is_empty());
        let note = note(count, names.chain(more).collect::<Vec<_>>().join(", "));
        tracing::warn!(target: "vike_core::core", named = count, "{note}");
        self.say_note(&note);
    }

    /// **The first reconcile pass of a restored take's account reads the take's own venue orders back**
    /// (`reconcile.rs`'s `reconcile_reports`) through the order restore's own join
    /// (`crates/vike-core/src/runtime/cold/restore.rs`'s `join_pass_rows`): a row names one of them by our order client id, by
    /// the wire id its client names it by (`ExecutionClient::wire_id_for`, hyperliquid's hash), or, a row naming no id of
    /// ours (IG's, fxcm's once both daemons restarted), by the venue order id it was acknowledged under, on its symbol, an
    /// id two of its orders claim naming neither; of the rows naming one, a live row outranks a terminal duplicate. Not
    /// its venue gate, deliberately: `CoreConfig::restore_venue_gate` (off where the venue's row is) keeps a venue from ADOPTING a
    /// previous session's orders, and this only reads the take's own. A row listing it live says it RESTS, one listing
    /// it ended that it is GONE; one no row names stays UNCONFIRMED: one pass's silence proves nothing (the house rule,
    /// `vike_execution::recon::RESTORE_QUIET_PASSES`). The take's own orders only: the reconcile policy folds nothing of
    /// it. Pass cadence, while a restored take is out.
    ///
    /// How often: once per restored take at each reconcile pass of its account while it is out (pass cadence).
    pub(crate) fn takes_read(&mut self, index: usize, orders: &[vike_model::OrderStatusReport]) {
        use vike_execution::recon::{RestoreScope, RestoredOrderRef};
        let engine = self.engine(index);
        let reads: Vec<(usize, Vec<(OrderIdKey, bool)>)> = self
            .cold
            .takes
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.engine_index == index
                    && matches!(t.stage, OrderStageTake::Restored { .. })
                    && t.read.is_none()
            })
            .map(|(at, take)| {
                let keys = take.read_keys();
                // the take's orders as the order restore's refs: the pass is their own engine's, so no venue or
                // account narrows them
                let refs: Vec<RestoredOrderRef> = keys
                    .iter()
                    .map(|&key| RestoredOrderRef {
                        order_client_id: self.name_of_key(key),
                        venue: None,
                        symbol: Some(take.symbol.to_string()),
                        account: None,
                        order_type: None,
                        venue_order_id: engine
                            .registry
                            .get(&key)
                            .and_then(|r| r.venue_order_id.clone()),
                        quiet_passes: 0,
                        reduce_only: false,
                    })
                    .collect();
                // the order restore's own join (every ref is the pass's to judge)
                let mut rows = orders.to_vec();
                let scope = RestoreScope::default();
                let by_key = self.join_pass_rows(
                    index,
                    &scope,
                    |_| true,
                    (&refs, &keys),
                    &mut rows,
                    &mut [],
                );
                let read =
                    keys.iter().filter_map(|k| by_key.get(k).map(|(_, s)| (*k, !s.is_terminal())));
                (at, read.collect())
            })
            .collect();
        for (at, read) in reads {
            self.cold.takes[at].read = Some(read);
        }
    }

    /// **What of `side`'s position on `symbol` mount `i` holds on engine `engine_index`**: its own core-accounted share
    /// (`MountAttribution`, the row whose key and account that engine holds, [`Self::mount_open_rows`]), 0 when it holds
    /// none there or holds the other side. The per-owner law's measure of a latched mount's closes (this module's doc).
    ///
    /// How often: once per latched mount's take sized, settled or put back.
    pub(crate) fn owner_share(
        &self,
        i: usize,
        engine_index: usize,
        (venue, symbol): (vike_model::Venue, vike_marketdata::Symbol),
        side: i32,
    ) -> f64 {
        let at = vike_model::InstrumentKey { venue, symbol };
        let share = self
            .mount_open_rows(i)
            .into_iter()
            .find(|(key, account, _)| {
                *key == at && self.mount_row_engine(i, venue, account.as_ref()) == engine_index
            })
            .map_or(0.0, |(_, _, size)| size);
        // a sell closes a long and a buy a short
        if side < 0 { share.max(0.0) } else { (-share).max(0.0) }
    }

    /// **What of `key`'s position on engine `engine_index` is the OPERATOR's** (the stop-keep law's measure): the
    /// operator's part of the closing law's shares there (`cold/closing_only.rs`'s [`Self::closing_shares`]: the
    /// account's signed position less every LIVE mount's row and every WAITING mount's). A parked share is never more
    /// than this ([`Self::share_clamp`]).
    ///
    /// How often: once per park bound (`share_clamp`).
    pub(crate) fn operator_share(
        &self,
        engine_index: usize,
        key: vike_model::InstrumentKey,
    ) -> f64 {
        self.closing_shares(engine_index, key).operator
    }

    /// The close of `take` filled, or nothing it closed still stands: what it parked ends for good, each still held
    /// through a journaled cancel (`held_release.rs`'s refused release is the precedent), its owner told. A venue order
    /// it holds that is still live ([`Self::order_at_venue_take`]) would now open the opposite side: it is cancelled again, and
    /// named, so its owner can cancel it at the venue if it stays; one known to rest in ONE `closes_cancel_refused` note,
    /// an unconfirmed one in ONE `closes_unconfirmed` note, with a cut not answered (not cancelled: it may rest at what
    /// stays) and `leg`, the close itself when it is still out at the bound. That note counts what was cancelled again.
    /// An entry still live (never a close) is cancelled again and named in neither.
    ///
    /// How often: once per take whose close filled, or whose side stands flat, at its settle.
    fn end_taken(&mut self, take: OrderTakeClose, leg: Option<OrderIdKey>) {
        let left = self.order_at_venue_take(&take);
        for &n in &take.parked {
            if self.cold.held_releases.contains_key(n) || self.cold.emulated.working.contains_key(n)
            {
                let key = self.key_of_leg(n);
                let _ = self.handle(Ingest::Command(Command::Order(OrderIntent::Cancel(key))));
            }
        }
        let again: Vec<&OrderAtVenueTake> = left.iter().filter(|l| l.asked.is_none()).collect();
        let keys: Vec<OrderIdKey> = again.iter().map(|l| l.key).collect();
        self.cancel_taken(take.engine_index, &keys);
        self.hot.dirty |= !keys.is_empty();
        let (venue, symbol) = (take.venue, take.symbol);
        let again: Vec<&OrderAtVenueTake> = again.into_iter().filter(|l| !l.entry).collect();
        let refused: Vec<OrderIdKey> = again.iter().filter(|l| l.known).map(|l| l.key).collect();
        self.say_named(&refused, Vec::new(), |count, orders| NoteCoreOrder::ClosesCancelRefused {
            venue,
            symbol,
            count,
            orders,
        });
        let unknown = left.iter().filter(|l| !l.known && !l.entry).map(|l| l.key).chain(leg);
        let unknown: Vec<OrderIdKey> = unknown.collect();
        let cancelled = again.iter().filter(|l| !l.known).count();
        self.say_unconfirmed((venue, symbol), &unknown, cancelled);
    }

    /// The close of `take` ended unfilled (`failed`: it filled nothing), or part-filled, with `open` of its side still
    /// standing (a latched mount's, of its own share), or a restored one is still out at the bound: what the core held
    /// goes back, the STOPS first, into what may still rest ([`Self::closes_room`]: once every close in flight of its
    /// owner has filled), each class apart, less what of that class still rests of the take: the closes it kept
    /// (`OrderTakeClose::kept`, `OrderTakeClose::kept_stops`), then its venue orders still live ([`Self::order_at_venue_take`], one after
    /// another). So a stop is never cut or dropped for a take-profit, and what goes back beside what rests of its class
    /// never closes more than the position. A venue order that fits still protects and is not lost: ONE note names it as
    /// resting, so nobody places it twice (`closes_still_resting`); one that does not would open the opposite side, so it
    /// is cancelled again (`closes_cancel_refused`). A cut that landed rests at what the take asked; one the venue refused
    /// beside a close that filled nothing stays whole, as it rested before the take, and is counted whole. An
    /// unconfirmed one counts as resting, is cancelled again when it does not fit, and is named in ONE
    /// `closes_unconfirmed` note, with `leg`, the close itself when it is still out at the bound. An entry still live is
    /// cancelled again, never counted or named. An arm is re-armed under its own id, cut down to what fits, journaled as
    /// an arm is (so a restart and a replay's books find it); an order held for its release is cut down by a journaled
    /// modify; an emulated parent (never modified) goes back only whole. Whatever does not fit ends (a journaled cancel)
    /// or is not re-armed, and it, the venue orders whose cancel landed (not placed again; never a moved one whose modify
    /// chain holds a live member, which still rests), the held exits it dropped, a cut that landed and an arm or held
    /// order put back cut (each named with the size it rests at) are said in ONE `PROTECTION LOST` note. A parked order
    /// is released or worked again at its next pass. Settled again after a restart, it skips an arm already back and an
    /// order already ended. NOTHING goes back and nothing it took stays on
    /// an account that is stopped (its stop cancelled its orders) or for a latched mount the boot never found again (its
    /// share is not known): ONE note of its own names all of it.
    ///
    /// How often: once per take whose close ended unfilled or part-filled with its side still standing, at its settle.
    fn put_back(
        &mut self,
        take: OrderTakeClose,
        (open, failed): (f64, bool),
        leg: Option<OrderIdKey>,
        now: i64,
    ) {
        use vike_model::OrderKind::{Stop, StopLimit, Trailing, TrailingLimit};
        let i = take.engine_index;
        let stopped = self.is_retired(i);
        let forced = stopped || take.owner_pending.is_some();
        // what the take kept, by class
        let kept = [take.kept_stops, (take.kept - take.kept_stops).max(0.0)];
        let mut room = if forced {
            [0.0; 2]
        } else {
            self.closes_room(i, (take.venue, take.symbol), take.side, take.owner, kept)
        };
        let left = self.order_at_venue_take(&take);
        let live: Vec<OrderIdKey> = left.iter().map(|l| l.key).collect();
        // what still rests stays while it fits its class, one after another: else it would open the opposite side
        let (mut stays, mut again) = (Vec::new(), Vec::new());
        for l in left {
            let class = &mut room[usize::from(!l.stop)];
            if !forced && !l.entry && (l.size <= *class + 1e-9 || (failed && l.asked.is_some())) {
                *class = (*class - l.size).max(0.0);
                stays.push(l);
            } else {
                again.push(l);
            }
        }
        if !stopped {
            let keys: Vec<OrderIdKey> = again.iter().map(|l| l.key).collect();
            self.cancel_taken(i, &keys);
        }
        let again: Vec<OrderAtVenueTake> = again.into_iter().filter(|l| !l.entry).collect();
        // a cut that landed protects less than the order it cut did, and so does one put back cut below
        let mut landed: Vec<String> = stays
            .iter()
            .filter(|l| l.known && l.size <= 1e-9)
            .filter_map(|l| l.asked.map(|asked| cut_to(&self.name_of_key(l.key), asked)))
            .collect();
        let mut items: Vec<(Back, f64, bool)> = Vec::new();
        for &n in &take.parked {
            if let Some(h) = self.cold.held_releases.get(n) {
                items.push((Back::Parked(n), h.request.qty, is_stop(&h.request.order_type)));
            } else if let Some(p) = self.cold.emulated.working.get(n) {
                let stop = is_stop(&p.request.order_type);
                items.push((Back::Parked(n), p.request.qty - p.filled, stop));
            }
        }
        for (at, (_, _, armed, _)) in take.arms.iter().enumerate() {
            let stop = matches!(armed.order.kind, Stop | StopLimit | Trailing | TrailingLimit);
            items.push((Back::Arm(at), armed.order.size, stop));
        }
        items.sort_by_key(|item| !item.2);
        let mut arms: Vec<_> = take.arms.into_iter().map(Some).collect();
        // shortcut: an entry the take cancelled is told apart by its side, so one a history core already freed is named
        // with the closes whose cancel landed; upgrade by keeping the take's entries apart in its row
        let side = take.side;
        // a moved old order its modify replaced is not lost: its chain's live member still rests
        let gone = |key: &OrderIdKey| {
            !live.contains(key)
                && self.venue_order(i, *key).is_none_or(|mo| mo.request.side == side)
                && self.modify_head(i, *key).is_none()
        };
        let mut lost: Vec<OrderIdKey> = take.venue_orders.into_iter().filter(gone).collect();
        lost.extend(take.ended);
        for (item, size, stop) in items {
            let class = &mut room[usize::from(!stop)];
            let fit = size.min(*class);
            match item {
                Back::Parked(n) => {
                    let key = self.key_of_leg(n);
                    let held = self.cold.held_releases.contains_key(n);
                    // an emulated parent goes back only whole; an order held for its release is cut down
                    if size <= *class + 1e-9 || (held && fit > 1e-12) {
                        *class -= fit;
                        if fit < size - 1e-9 {
                            let modify = OrderIntent::Modify {
                                order_client_id: key,
                                new_qty: Some(fit),
                                new_price: None,
                                new_trigger_price: None,
                            };
                            let _ = self.handle(Ingest::Command(Command::Order(modify)));
                            landed.push(cut_to(&self.name_of_key(key), fit));
                        }
                    } else {
                        let _ =
                            self.handle(Ingest::Command(Command::Order(OrderIntent::Cancel(key))));
                        lost.push(key);
                    }
                }
                Back::Arm(at) => {
                    let Some((instrument, arm, mut armed, row)) = arms[at].take() else { continue };
                    if fit <= 1e-12 {
                        lost.push(arm);
                        continue;
                    }
                    *class -= fit;
                    if fit < size - 1e-9 {
                        landed.push(cut_to(&self.name_of_key(arm), fit));
                    }
                    if self
                        .cold
                        .emulated
                        .order_emulation_arms
                        .get(&instrument)
                        .is_some_and(|b| b.contains(arm))
                    {
                        continue;
                    }
                    armed.order.size = fit;
                    let terms = arm_terms(&instrument, &armed, &row);
                    self.journal_conditional_armed(now, arm, &terms);
                    self.cold.emulated.with(&mut self.rare, |e| {
                        if e.order_emulation_arms.entry(instrument).or_default().add(arm, armed) {
                            e.cond_engine.insert(arm, row);
                        }
                    });
                }
            }
        }
        let (venue, symbol) = (take.venue, take.symbol);
        let keys = |of: &[OrderAtVenueTake], known: bool| -> Vec<OrderIdKey> {
            of.iter().filter(|l| l.known == known).map(|l| l.key).collect()
        };
        if forced {
            lost.extend(again.iter().map(|l| l.key));
            self.say_named(&lost, Vec::new(), |count, orders| {
                if stopped {
                    NoteCoreOrder::ClosesAccountStopped { venue, symbol, count, orders }
                } else {
                    NoteCoreOrder::ClosesOwnerGone { venue, symbol, count, orders }
                }
            });
            self.say_unconfirmed((venue, symbol), leg.as_slice(), 0);
            self.hot.dirty = true;
            return;
        }
        self.say_named(&lost, landed, |count, orders| NoteCoreOrder::ProtectionLost {
            venue,
            symbol,
            count,
            orders,
            open,
        });
        let fits: Vec<OrderIdKey> =
            stays.iter().filter(|l| l.known && l.asked.is_none()).map(|l| l.key).collect();
        self.say_named(&fits, Vec::new(), |count, orders| NoteCoreOrder::ClosesStillResting {
            venue,
            symbol,
            count,
            orders,
        });
        self.say_named(&keys(&again, true), Vec::new(), |count, orders| {
            NoteCoreOrder::ClosesCancelRefused { venue, symbol, count, orders }
        });
        let cancelled = keys(&again, false);
        let mut unknown = keys(&stays, false);
        unknown.extend(cancelled.iter().copied().chain(leg));
        self.say_unconfirmed((venue, symbol), &unknown, cancelled.len());
        self.hot.dirty = true;
    }

    /// **The journal row of `take`** (`vike_journal::JournalOrderTakeClose`): its record, and each `Snapshot` while its close
    /// is out ([`Self::takes_for_snap`]).
    ///
    /// How often: once per take journaled, and per take at each `Snapshot` while its close is out.
    fn close_take_row(&self, take: &OrderTakeClose) -> vike_journal::JournalOrderTakeClose {
        let route_key = self.account_key(take.engine_index);
        vike_journal::JournalOrderTakeClose {
            venue: take.venue,
            symbol: take.symbol,
            side: take.side,
            route_key,
            order: take.order,
            after: take.after,
            kept: take.kept,
            venue_orders: take.row_venue_orders(),
            cuts: take.cuts.clone(),
            parked: take.parked.iter().map(|&n| self.key_of_leg(n)).collect(),
            arms: take
                .arms
                .iter()
                .map(|(instrument, arm, armed, row)| {
                    vike_journal::JournalSnapshotOrderEmulationArm {
                        arm_id: *arm,
                        terms: arm_terms(instrument, armed, row),
                        route_key: Some(route_key),
                        mount_id: row.mount.and_then(|m| self.hot.mount_ids.get(m)),
                    }
                })
                .collect(),
            ended: take.ended.clone(),
            owner: take.owner.and_then(|m| self.hot.mount_ids.get(m)).or(take.owner_pending),
            kept_stops: take.kept_stops,
            watched: take.row_watched(),
        }
    }

    /// Journal `take`, write-ahead of every effect of it (this module's doc): `false` when the journal refuses it, and
    /// then nothing is taken. `true` without a journal.
    ///
    /// How often: once per take that takes something, before any of it.
    fn journal_takes(&mut self, now: i64, take: &OrderTakeClose) -> bool {
        if self.cold.journal.is_none() {
            return true;
        }
        let row = self.close_take_row(take);
        let Some(j) = self.cold.journal.get_mut() else { return true };
        if let Err(error) = j.append_takes(now, &row) {
            tracing::error!(target: "vike_core::core", error = %error, "a flatten's take is not journaled: nothing is taken");
            return false;
        }
        self.cold.journaled_since_snap += 1;
        true
    }

    /// What each close still out took, for a `Snapshot` (empty, so no key, while none is out).
    ///
    /// How often: once per `Snapshot` written (`publish.rs`); empty while no close is out.
    pub(crate) fn takes_for_snap(&self) -> Vec<vike_journal::JournalOrderTakeClose> {
        self.cold.takes.iter().map(|take| self.close_take_row(take)).collect()
    }

    /// **The boot's restore of what the flattens still out had taken** (`CoreConfig::takes`, the journal's rows):
    /// each kept until its close ends, settled at the first boundary like any other. Called once the restored orders
    /// held for their release and the emulated parents are numbered, so each parked one is found by its key; an arm
    /// comes back with its terms and the row a restore gives every arm (no strategy id: it fires unfiled). A row whose
    /// account runs no engine is said and dropped; one whose owner has no slot yet (a runtime mount, mounted again only
    /// after the boot) keeps its id and waits for it at the settle, never measured against the account's book.
    ///
    /// How often: once per boot (`assemble_core`), over the journal's take rows.
    #[cold]
    #[inline(never)]
    pub(crate) fn restore_takes(&mut self, rows: Vec<vike_journal::JournalOrderTakeClose>) {
        for row in rows {
            let Some(engine_index) = self.engine_index_for_route_key(row.route_key) else {
                tracing::warn!(
                    target: "vike_core::core",
                    arms = row.arms.len(),
                    parked = row.parked.len(),
                    "restore: a flatten's take names an account no engine runs; what it took is not put back"
                );
                continue;
            };
            let parked = row
                .parked
                .iter()
                .filter_map(|&key| {
                    let mut held = self.cold.held_releases.iter();
                    let mut working = self.cold.emulated.working.iter();
                    held.find(|(_, h)| h.request.order_client_id == key).map(|(n, _)| n).or_else(
                        || working.find(|(_, p)| p.request.order_client_id == key).map(|(n, _)| n),
                    )
                })
                .collect();
            let arms = row
                .arms
                .iter()
                .filter_map(|a| {
                    let armed = crate::emulator::OrderEmulationArm::from_record(&a.terms)?;
                    let instrument =
                        vike_model::InstrumentKey { venue: a.terms.venue, symbol: a.terms.symbol };
                    let route = OrderEmulationArmRoute {
                        engine: engine_index,
                        mount: a.mount_id.and_then(|m| self.hot.mount_ids.position(m)),
                        reduce_only: false,
                        covered: false,
                        rearms: 0,
                        id: None,
                        named: a.terms.order_client_id,
                    };
                    Some((instrument, a.arm_id, armed, route))
                })
                .collect();
            self.cold.takes.push(OrderTakeClose {
                engine_index,
                venue: row.venue,
                symbol: row.symbol,
                side: row.side,
                owner: row.owner.and_then(|m| self.hot.mount_ids.position(m)),
                order: row.order,
                after: row.after,
                kept: row.kept,
                kept_stops: row.kept_stops,
                venue_orders: restored_venue_orders(row.venue_orders, &row.watched),
                watched: row.watched,
                cuts: row.cuts,
                parked,
                arms,
                ended: row.ended,
                stage: OrderStageTake::Restored { since: None },
                owner_pending: row.owner.filter(|&m| self.hot.mount_ids.position(m).is_none()),
                read: None,
            });
        }
        if !self.cold.takes.is_empty() {
            self.rare |= RARE_WORKS_ORDERS;
        }
    }

    /// Whether `order` (an order held for its release, an emulated parent) is parked by a close still out
    /// (`OrderTakeClose::parked`): neither released nor worked until that close ends. Asked only while one is out.
    ///
    /// How often: once per held order's release pass and per emulated parent's work pass while a close is out; never
    /// while none is.
    pub(crate) fn close_parked(&self, order: OrderCoreId) -> bool {
        self.cold.takes.iter().any(|t| t.parked.contains(&order))
    }

    /// Whether order `n` is a contingency parent still holding an exit on `side` (a bracket's stop or take-profit, a
    /// plain OTO child). One read of [`RARE_CONTINGENCY`] while no contingency is worked.
    ///
    /// How often: once per part-filled entry on the other side a take walks.
    fn holds_exits_on(&self, n: OrderCoreId, side: i32) -> bool {
        self.rare & RARE_CONTINGENCY != 0
            && self.cold.contingency.children_of(n).into_iter().any(|c| {
                self.cold.contingency.is_held(c)
                    && self.cold.held_orders.get(c).is_some_and(|h| h.side == side)
            })
    }

    /// Whether the market of `symbol` on `venue` is open at `now`: the venue's calendar
    /// (`vike_venues::session::session_for`) and, where the host states one, the symbol's own
    /// (`CoreConfig::series_calendar`, the calendar a strategy's bar grid is judged under), each read by `is_open_civil`.
    /// Hours unknown read open (this module's doc names what that leaves).
    ///
    /// How often: once per flatten close that takes something (with [`Self::leg_admitted`]).
    fn market_open(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        now: i64,
    ) -> bool {
        use vike_marketdata::interval::{BarInterval, TimeUnit};
        // the host answers by the series' market: any interval asks the same
        let key = SeriesKey {
            instrument: vike_model::InstrumentKey { venue, symbol },
            interval: BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        };
        let own = self.hot.config.series_calendar.as_mut().and_then(|ask| ask(key));
        vike_venues::session::session_for(venue).is_open_civil(now)
            && own.is_none_or(|c| c.is_open_civil(now))
    }

    /// The orders keyed `keys` by their ids, for a note alone (the display edge).
    ///
    /// How often: once per take note (the display edge).
    fn names_of_keys(&self, keys: &[OrderIdKey]) -> String {
        keys.iter().map(|&key| self.name_of_key(key).to_string()).collect::<Vec<_>>().join(", ")
    }

    /// Whether the close `leg` would be admitted on engine `engine_index` as `lower_submit` judges it: the account is
    /// not stopped, the engine's capability row takes it, and its gate admits it. The gate is asked on a dry run that
    /// leaves nothing behind: the order-rate window it would take a slot of is put back, and so is a replay core's
    /// list of market-dependent decisions.
    ///
    /// How often: once per flatten close that takes something (a dry run of its engine's gate).
    fn leg_admitted(
        &mut self,
        engine_index: usize,
        leg: &OrderRequest,
        route: EngineRoute,
        now: i64,
    ) -> bool {
        if self.is_retired(engine_index) {
            return false;
        }
        let tier = self.engine(engine_index).stated_tier();
        if self.capabilities_venue(Some(engine_index), leg.venue).preflight(leg, tier).is_err() {
            return false;
        }
        let key = self.mount_order_names(route).map(|(_, symbol)| symbol);
        let hint_slot = self.risk_hint_slot(route);
        let engine = self.engine_mut(engine_index);
        let window = engine.gate.throttle_times();
        let noted = engine.market_dependent.len();
        let admitted = engine.gate_verdict(leg, key, hint_slot, now).ok;
        engine.gate.set_throttle_times(window);
        engine.market_dependent.truncate(noted);
        admitted
    }

    /// The margin call's intents less the closes already in flight: each intent asks for the REMAINING need
    /// (`qty` less the market closes out on that symbol and side), and an intent with nothing left is dropped.
    /// Need-based, not additive: the closes of a second sweep over a breach that has not folded back are the
    /// first's, so they cover it and a third is not stacked on them.
    ///
    /// How often: once per engine's margin-call pass that breaches (`sweep_margin_call_engine`).
    pub(crate) fn net_intents(
        &self,
        engine_index: usize,
        intents: Vec<vike_risk::margin_call::LiquidationIntent>,
    ) -> Vec<vike_risk::margin_call::LiquidationIntent> {
        intents
            .into_iter()
            .filter_map(|mut it| {
                it.qty -= self.closes_in_flight(engine_index, &it.symbol, it.side, None);
                (it.qty > 1e-12).then_some(it)
            })
            .collect()
    }

    /// Run ONE stage of the risk clock (`stage` of engine `engine_index`) under its own `catch_unwind`. The sweep walks
    /// the engines from the highest index down and one guard around the whole walk ended it at the first
    /// panic for ever: a client that panics on engine k (or a journal append that fails there) kept engine 0,
    /// the primary, from ever being margin-called. A caught panic enters the safe state exactly as the outer
    /// guard does, and the walk goes on.
    ///
    /// The first panic of a `(stage, engine)` logs once; every panic enters the safe state and drains the bus.
    /// `enter_safe_state` keeps the FIRST fault and pulls every working order ONCE per core life: a stage that
    /// panics AGAIN at the next sweep (or another stage after it) only re-asserts `Halted`, without a second
    /// cancel-all, which would pull the closes the engines below it have sent in the meantime and have them
    /// re-sent, and cancelled, at every 30 s sweep for as long as the stage stays broken.
    ///
    /// How often: once per stage of each risk-clock sweep (the margin call's once per engine); never per bar, quote,
    /// order or fill.
    pub(crate) fn clock_stage(
        &mut self,
        stage: super::risk::RiskClockStage,
        engine_index: Option<usize>,
        run: impl FnOnce(&mut Self),
    ) {
        let Err(payload) = catch_unwind(AssertUnwindSafe(|| run(self))) else { return };
        let why = payload_text(&*payload).to_owned();
        if self.cold.risk_clock_faulted.insert((stage, engine_index)) {
            tracing::error!(
                target: "vike_core::risk_clock",
                stage = stage.word(),
                engine = ?engine_index,
                reason = %why,
                "a risk-clock stage panicked; the sweep goes on with the next engine"
            );
        }
        self.enter_safe_state(why);
        self.drain_poisoned();
    }
}
