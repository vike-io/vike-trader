//! The exec loop: drains `ExecutionClientActorCommand` (submit/cancel/modify/shutdown), maps to transport calls,
//! and pumps transport inbound through the `EventMapper` onto the `EventSender` lane. Reused by the
//! socket backend (Task 9) and the `IbkrTransportFake` double. `OrderSubmitted` is emitted
//! synchronously at submit (the vike venue-adapter contract); the venue-side
//! Accepted/Filled/Rejected/Canceled events fold in from the transport inbound.
//!
//! ## Learning the venue (a fresh socket connection)
//!
//! `IbkrInbound::Connected` makes the loop LEARN the venue: it asks for the open orders, then (when the
//! venue says that snapshot ended) for the day's executions, then (when those ended) announces the
//! link as UP (`ExecLink{up: true}`). The learned state is what lets this connection cancel and follow
//! an order a previous connection of this client placed. A request that fails or does not end leaves the
//! connection NOT learned and the link NOT announced up: the host decides what that means (the gateway
//! daemon holds the session). A failed learning is asked for again (`LEARN_RETRY_BACKOFF`: three attempts in all)
//! before it is given up. The executions replay is held back until the HOST has handed the client over (`Taught`:
//! its first `adopt_restored`), so the fills it brings carry the symbols the host taught. The loop never waits for
//! any of it; a submit waits a bounded time for the open orders (`LEARN_WAIT`).
//!
//! ## A close that waited
//!
//! IB's order has no reduce-only word, so a flagged market sent after the position went opens the other way. It has no age
//! (`vike_bridge_core::exec_actor`'s `closes_at_once`: refused, the position stays open), so a close past the age limit,
//! and any close behind one for a while (`ExecutionClientActorLateCloses`), reads the position first and is cut or refused
//! ([`size_late_close`]). That read is the one place this loop waits on the venue for an answer of its own. A close it
//! cannot size yet is kept and asked about again with the loop running ([`ParkedCloses`]), and refused only when that runs out.
//!
//! ## By KEY (plan D's N5″-4)
//!
//! The loop reads and renders order ids in ONE session table, its host's ([`Taught`] hands it over): a command's key is
//! taken as it came when it was read in that table, else carried over by its text once ([`key_into`]). Every event
//! names its order by that key (plan D's N5″-5), and the order's `orderRef` is that key's text, the same bytes
//! (`order::map_order_request`).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use vike_bridge_core::exec_actor::{
    ExecutionClientActorCommand, ExecutionClientActorLateCloses, MAX_SUBMIT_WAIT, Sending,
    cancel_batch_undeclared, closes_at_once, late_close_size, sending, submit_batch_undeclared,
    too_old_to_modify, too_old_to_send,
};
use vike_bridge_core::grid_cell::GridBookLent;
use vike_bridge_core::rest::{cancel_refused, modify_answer_time, modify_refused};
use vike_errors::ErrorEnum;
use vike_execution::{EventSender, OrderKeyIndex, RestoredOrder, TradeLinkUpdate};
use vike_model::events::{Event, OrderModified, OrderRejected, OrderSubmitted};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderClientId, OrderRequest, OrderType, RefusalOrderId};
use vike_order_sessions::OrderSessions;

use crate::execution::event_mapper::{
    CANCEL_COMMISSION_WAIT_MS, EventMapper, LearnStep, Learning, MAX_PENDING_RECOVERY_ATTEMPTS,
    PENDING_COMMISSION_GRACE_MS,
};
use crate::execution::modify::{MODIFY_CONFIRM_WAIT_MS, PendingModify};
use crate::execution::order::map_order_request;
use crate::execution::registry::OrderVenueIdAllocator;
use crate::instrument::contract::typed_contract_of_user_name;
use crate::refusals::RefusalIbkrOrder;
use crate::transport::{
    IbkrInbound, IbkrTransport, ModifyOutcome, SnapshotRequest, is_undecoded_tagged,
};

pub(crate) mod event_mapper;
pub(crate) mod modify;

// No `///` here: the module's own `//!` block is its doc (an outer doc beside it makes rustdoc resolve that block's
// links from this scope).
pub(crate) mod delayed_order;
pub mod order;
pub(crate) mod registry;

mod commands;
mod inbound;
mod late_close;
pub(crate) mod taught;
mod upkeep;

use commands::{
    Deferred, Modified, absorb_taught, learning_pending, modify, retry_deferred, send_cancel,
};
use inbound::history_key;
use late_close::{
    CloseSize, ClosesOut, ParkedCloses, never_sized, refuse_close, retry_parked, size_late_close,
    write_order,
};
use taught::{Taught, key_into};
use upkeep::{deliver, settle_learning, submit_refusal, sweep_tick};

/// How often the exec loop asks the mapper whether any buffered execution has outlived its
/// commissionReport (`event_mapper`'s module doc trap 5). One `HashMap` walk over a map that is
/// empty in steady state, on a loop that already wakes every 20ms — the cadence only needs to be
/// fine enough that the effective grace window is `PENDING_COMMISSION_GRACE_MS` to within one tick.
const PENDING_SWEEP_INTERVAL: Duration = Duration::from_secs(1);

/// How long a submit waits for the venue handshake (`NextValidId` + `AccountsReady`) before being
/// refused. The readiness gate exists because `OrderVenueIdAllocator::next_order_id` floors at 101 whether or
/// not IB has ever told us its next valid id, so a submit that beats the handshake picks a number
/// the server may already have used — but the seeds are pushed onto the inbound channel by
/// `connect` BEFORE it returns, so in practice the wait is microseconds and this bound only ever
/// engages on a genuinely half-open transport.
///
/// It is a bounded WAIT rather than an instant refusal precisely because the loop drains one
/// inbound per iteration: an instant gate would reject the first order of a session on a race with
/// the loop's own startup. It is bounded rather than unbounded because
/// `crates/bridges/vike-ibkr/tests/ibkr_smokes/ibkr_smoke.rs`'s item 4 asks a human to confirm this handshake
/// cannot hang or deadlock the start — a `while !ready {}` is exactly the hang it asks about.
const READINESS_WAIT: Duration = Duration::from_secs(5);

/// The most a fresh connection's LEARNING of the venue (the open orders, then the day's executions) may
/// take before the exec loop gives it up as failed. The transport bounds each request itself and says so
/// (`IbkrInbound::SnapshotEnd { complete: false }`); this is the backstop for a transport that never says
/// anything, so a silent request cannot leave the bridge "learning" for ever.
const LEARN_DEADLINE: Duration = Duration::from_secs(30);

/// The most a SUBMIT, or a cancel/modify of an order client id the connection does not know yet, waits for the learning
/// to finish (review 18, R5). A submit placed before the connection knows the orders it left would rest on
/// an id the venue may already use (an id sequence that restarted below a resting order's id would MODIFY
/// it), and a cancel right after a restart must not be refused for a window it can simply wait out. Bounded
/// and small: past it a submit is refused terminally while the venue's open orders are still unknown (`EventMapper::orders_unknown`) and a
/// cancel of an unknown order client id is answered with the advisory and retried once when the learning ends, never held for ever.
const LEARN_WAIT: Duration = Duration::from_secs(3);

/// How long the loop holds the learning's executions replay for the HOST to hand the client over (its first
/// `adopt_restored`, even an empty one), so the fills the replay brings of orders the host knew carry the
/// symbols it teaches. A fail-safe only: the gatewayhub teaches at once, right after the start returns, and a
/// host that never does gets its replay (untaught, with an `error!`) after this long. Counted from the moment
/// the replay is due, so a slow start (the contract pre-fetch dials the gateway before the client is handed over)
/// is inside it.
const TEACH_WAIT: Duration = Duration::from_secs(20);

/// The waits before each RETRY of a learning that failed (a request errored, did not end, or returned rows that
/// could not be attributed): three attempts in all, then the connection gives up and stays closed to orders
/// (its host holds the session). Bounded: nothing here retries for ever.
const LEARN_RETRY_BACKOFF: &[Duration] = &[Duration::from_secs(2), Duration::from_secs(5)];

/// The reason on the terminal rejection of a submit placed while the connection does not know the venue's open
/// orders (learning still running after `LEARN_WAIT`, or failed in its first phase): [`RefusalIbkrOrder::Unlearned`]'s
/// words. ONE line (a `\` line continuation once turned into literal newlines and runs of spaces in the reason;
/// `execution/execution_tests/link_and_handover.rs`'s `the_unlearned_refusal_is_one_plain_line` pins it).
#[cfg(test)]
const UNLEARNED_REASON: &str = crate::refusals::RefusalIbkrOrderId::Unlearned.template();

/// How often a close that could not be sized yet is asked about again ([`ParkedCloses`]). Each round holds the exec thread
/// for at most one failed read, so the loop runs between two of them; the socket backend does not ask again while a read
/// is still out, so a gateway that stopped answering costs this loop its first bound and no more.
const CLOSE_RETRY: Duration = Duration::from_secs(2);

/// **How long after an execution reaches this loop a position row may still not show it.** A read holds one number and does
/// not say what it has seen of a close that executed moments ago, and taking it at its word either way is wrong: counted as
/// not shown, a real close is refused or cut; counted as shown, a row that lags flips the position. So inside this time an
/// execution counts as NOT in the row, the direction that cannot flip, and a close whose size depends on that waits for it
/// ([`size_late_close`]). A commission plays no part: its report can come 15 s later or never, and says nothing of the row.
///
/// shortcut: chosen, not measured (no gateway run before 2026-11-09), and a row lagging longer can still flip a second close;
/// raise it, or compare with the row read before the first close, if the attended run measures a longer lag.
const ROW_SETTLE: Duration = Duration::from_secs(5);

/// **How long an order IB has not answered at all waits before the loop reads the venue's open orders for it** (once per
/// order; `EventMapper::silent_submit_due`). IB answers a `placeOrder` in milliseconds, but on paper 2026-11-10 a
/// limit-on-close and a market-on-close placed inside the regular session drew NO frame for their order id until their
/// cancel, while `reqAllOpenOrders` listed each `PendingSubmit` from 5 s on (`tests/ibkr_smokes/ibkr_loc_rth_probe.rs`).
/// Unanswered, the core's watchdog rejects such an order at about 60 s (`vike_model::submit_ack_last_resort` at the
/// defaults) and IB still keeps it for the close; listed working, the rebind accepts it (`EventMapper::on_venue_order`).
/// Well inside the watchdog's first rung (`vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT`, 30 s), held below.
const SILENT_SUBMIT_ASK: Duration = Duration::from_secs(5);
const _: () = assert!(
    SILENT_SUBMIT_ASK.as_secs() < vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT.as_secs(),
    "an unanswered order must be looked for before the watchdog's first rung"
);

/// The waits of one run of the loop; a test shortens them.
#[derive(Clone, Copy)]
struct LoopTimes {
    /// The backstop for a learning nothing ends.
    learn_deadline: Duration,
    /// How long a command waits for the learning.
    learn_wait: Duration,
    /// How long the executions replay waits for the host to hand the client over.
    teach_wait: Duration,
    /// The waits before each retry of a failed learning.
    retry: &'static [Duration],
    /// How often a close that could not be sized yet is asked about again.
    close_retry: Duration,
    /// How long such a close is kept before it is refused.
    close_retry_for: Duration,
    /// How long an execution may be missing from the position row.
    row_settle: Duration,
}

impl LoopTimes {
    const PRODUCTION: LoopTimes = LoopTimes {
        learn_deadline: LEARN_DEADLINE,
        learn_wait: LEARN_WAIT,
        teach_wait: TEACH_WAIT,
        retry: LEARN_RETRY_BACKOFF,
        close_retry: CLOSE_RETRY,
        // What an order may wait: the core's reject comes at 60 s (`vike_model::submit_ack_last_resort` at the
        // defaults), so a close that first read just past this age is
        // answered inside that. An older one has already met the core's reject, and sent late it folds as `closes_at_once` says.
        close_retry_for: MAX_SUBMIT_WAIT,
        row_settle: ROW_SETTLE,
    };
}

/// Run the exec loop until Shutdown (or the command channel closes). `transport` is already
/// connected. Emits venue events on `events`. Blocking, single-threaded — designed to own the
/// `ExecutionClientActor` command thread. Every order signs on its symbol's grid in `grids`, the gatewayhub's lent cells
/// (`AdapterRequest::grids`); with none it is refused, nothing sent.
pub(crate) fn run_execution(
    rx: &Receiver<ExecutionClientActorCommand>,
    events: EventSender,
    transport: Box<dyn IbkrTransport>,
    taught: Taught,
    grids: GridBookLent,
) {
    run_loop_with(rx, events, transport, taught, LoopTimes::PRODUCTION, grids);
}

/// A book over a lender that steps nothing: the grids of a test that is not about the grid.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn unstepped() -> GridBookLent {
    let lender = vike_bridge_core::grid_cell::lender_of(vike_model::SymbolProperties::default());
    GridBookLent::new(Some(lender))
}

/// [`run_execution`] with the learning backstop and the commands' wait for it as parameters (a test shortens them),
/// no retry of a failed learning and the production wait for the host's handover.
#[cfg(test)]
fn run_loop(
    rx: Receiver<ExecutionClientActorCommand>,
    events: EventSender,
    transport: Box<dyn IbkrTransport>,
    taught: Taught,
    learn_deadline: Duration,
    learn_wait: Duration,
) {
    let times = LoopTimes { learn_deadline, learn_wait, retry: &[], ..LoopTimes::PRODUCTION };
    run_loop_with(&rx, events, transport, taught, times, unstepped());
}

fn run_loop_with(
    rx: &Receiver<ExecutionClientActorCommand>,
    events: EventSender,
    mut transport: Box<dyn IbkrTransport>,
    taught: Taught,
    times: LoopTimes,
    mut grids: GridBookLent,
) {
    let LoopTimes { learn_deadline, learn_wait, .. } = times;
    let mut mapper = EventMapper::new(OrderVenueIdAllocator::new(Arc::clone(taught.sessions())));
    // Since when the executions replay has been waiting for the host to hand the client over.
    let mut owed_since: Option<Instant> = None;
    // The retries of a failed learning used so far, and when the next one is due.
    let mut retries_used: usize = 0;
    let mut retry_at: Option<Instant> = None;
    let mut gave_up_said = false;
    // Monotonic millisecond origin for the stranded-fill sweep. `EventMapper::sweep_pending` uses
    // only DIFFERENCES of the stamp it is given, so an `Instant` origin is the right source —
    // a wall clock could jump backwards mid-session and freeze the ladder.
    let started = Instant::now();
    let mut last_sweep = started;
    // Since when the connection has been LEARNING the venue (open orders, then executions), for the
    // backstop below.
    let mut learning_since: Option<Instant> = None;
    // Cancels and modifies of an order client id the connection did not know while it was still learning the venue: retried
    // ONCE when the learning ends.
    let mut deferred: Vec<Deferred> = Vec::new();
    let mut late = ExecutionClientActorLateCloses::default();
    let mut closes_out = ClosesOut::default();
    let mut parked = ParkedCloses::default();
    loop {
        // 0) What the host taught about restored orders (the actor's `adopt_restored` hook). Whether the
        //    host has handed the client over is read BEFORE the pairs are taken: a handover seen here has its
        //    pairs parked already.
        let handed_over = taught.handed_over();
        absorb_taught(&taught, &mut mapper, transport.as_mut(), &events);
        //    The learning's executions replay waits for that handover: the fills it brings are booked under
        //    the symbols taught here, and a replay folded before them is dropped by the engine for good.
        mapper.hold_executions(!handed_over);
        if mapper.take_owed_executions() {
            transport.request_executions();
        }
        let awaiting_teach = mapper.executions_owed();
        taught.set_awaiting(awaiting_teach);
        if awaiting_teach {
            let since = *owed_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= times.teach_wait {
                tracing::error!(
                    "ibkr: the host did not hand this client over (no `adopt_restored`) within {}s of the \
                     open orders being known: the executions replay goes ahead without the symbols of the \
                     orders the host knew, so the fills of those orders, finished or still open, are NOT \
                     emitted by the bridge (an order nobody taught emits no fill); reconcile finds them",
                    times.teach_wait.as_secs_f32()
                );
                taught.release();
            }
        } else {
            owed_since = None;
        }
        // The mapper's clock, and the ends IB made right after an accept whose hold for IB's words ran out.
        for event in mapper.tick(started.elapsed().as_millis() as i64) {
            // `CoreGone` = the host has exited = shutting down; nothing to deliver to.
            let _ = events.blocking_send(event);
        }
        // An order IB said nothing about is looked for in the venue's open orders, once ([`SILENT_SUBMIT_ASK`]). Never while
        // the open orders are being learned: this request's end would close the learning.
        if mapper.learning() != Learning::OpenOrders
            && !mapper.ids().stream_dead()
            && mapper.silent_submit_due(
                started.elapsed().as_millis() as i64,
                SILENT_SUBMIT_ASK.as_millis() as i64,
            )
        {
            transport.request_open_orders();
        }
        // 1) Drain one ready inbound (short blocking poll so we also service the command channel).
        if let Some(inbound) = transport.next_recv(Duration::from_millis(20)) {
            deliver(&mut mapper, transport.as_mut(), &events, inbound);
        }
        closes_out.observe(&mut mapper, times.row_settle);
        // The backstop for a transport that never ends a snapshot request (it normally says so itself):
        // learning that has not finished in `learn_deadline` is FAILED, not pending for ever.
        let learning_now = matches!(mapper.learning(), Learning::OpenOrders | Learning::Executions);
        if !learning_now || awaiting_teach {
            learning_since = None;
        } else if learning_since.get_or_insert_with(Instant::now).elapsed() >= learn_deadline {
            learning_since = None;
            mapper.abandon_learning();
            tracing::error!(
                "ibkr: the venue's open orders were NOT learned: no snapshot answer in {}s. Orders \
                 this client placed before this connection can be neither cancelled nor followed \
                 here; check them in TWS.",
                learn_deadline.as_secs_f32()
            );
        }
        // A learning that FAILED is tried again, a few times with growing waits, before the connection gives it
        // up: a request that errored or an unreadable snapshot is often gone a moment later.
        if mapper.learning() == Learning::Failed && !mapper.ids().stream_dead() {
            match times.retry.get(retries_used) {
                Some(wait) => {
                    let due = *retry_at.get_or_insert_with(|| Instant::now() + *wait);
                    if Instant::now() >= due {
                        retry_at = None;
                        retries_used += 1;
                        tracing::warn!(
                            attempt = retries_used + 1,
                            of = times.retry.len() + 1,
                            "ibkr: learning the venue's open orders AGAIN after a failed attempt"
                        );
                        mapper.begin_learning();
                        transport.request_open_orders();
                    }
                }
                None if !gave_up_said => {
                    gave_up_said = true;
                    tracing::error!(
                        attempts = times.retry.len() + 1,
                        "ibkr: GAVE UP learning the venue's open orders: this connection stays closed to \
                         orders and cannot manage what this client placed before it. Clear foreign or stale \
                         orders in TWS and restart the gatewayhub to rebuild the session"
                    );
                }
                None => {}
            }
        }
        // Whether a failed learning will be tried again: until the last attempt failed, what waits for the learning
        // waits for the retry too ([`learning_pending`]).
        let retry_left = retries_used < times.retry.len();
        retry_deferred(&mut mapper, transport.as_mut(), &events, &mut deferred, retry_left);
        retry_parked(
            &mut parked,
            &mut mapper,
            transport.as_mut(),
            &events,
            &mut closes_out,
            &times,
        );
        // 2) Poll one command (non-blocking).
        match rx.try_recv() {
            Ok(ExecutionClientActorCommand::Submit(req, queued_at, sessions)) => {
                let key = key_into(req.order_client_id, &sessions, mapper.ids().sessions());
                // vike contract: OrderSubmitted synchronously at submit.
                let submitted = Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: key,
                    timestamp: req.timestamp,
                });
                let _ = events.blocking_send(submitted);
                // On its LENT grid first (decision 0337 item 4), so each rule below judges what goes out; none: refused.
                let mut req = req;
                let lent =
                    grids.put_on_grid(&mut req).map_err(|why| RefusalIbkrOrder::Grid { why });
                // Its distances' step: the tick of the SAME read it was put on (`crate::instrument::tick_grid`).
                let step =
                    lent.as_ref().ok().map(|g| g.tick_size).filter(|t| t.is_finite() && *t > 0.0);
                let unsent = |why: &dyn ErrorEnum| rejection(&req, key, why);
                let refused = lent
                    .err()
                    .map(|why| unsent(&why))
                    .or_else(|| too_old_to_send(&req, queued_at).map(|why| unsent(&why)))
                    // A lifetime this bridge cannot send is refused FIRST, by name (post-only: IB has no such
                    // order) - the capability row's `Unsupported`, here too so an order that skipped the core's
                    // preflight is not sent as a plain GTC limit.
                    .or_else(|| {
                        match vike_venues::venue_time_in_force::deny_unsupported_time_in_force(
                            vike_model::Venue::Ibkr,
                            &req,
                        ) {
                            // The shared gate's own record, under this loop's key.
                            Some(Event::OrderRejected(rejected)) => {
                                Some(OrderRejected { order_client_id: key, ..rejected })
                            }
                            _ => None,
                        }
                    })
                    // The doors' order-terms rules, here too for a caller with no door in front: a trigger
                    // kind with no trigger (a stop-limit would go out with no `auxPrice`), a stop-limit with no
                    // limit, a price that is no number; an attribute or an adjustment its order cannot carry.
                    .or_else(|| {
                        vike_model::order_terms_refusal(
                            &req.order_type,
                            req.price,
                            req.trigger_price,
                            req.trail,
                            req.limit_offset,
                            req.peg.as_ref(),
                            req.trail_percent,
                        )
                        .or_else(|| {
                            vike_model::attributes_refusal(
                                &req.order_type,
                                req.time_in_force,
                                req.attributes.as_ref(),
                            )
                        })
                        .or_else(|| {
                            vike_model::stop_adjust_refusal(
                                &req.order_type,
                                req.side,
                                req.trigger_price,
                                req.adjust.as_ref(),
                            )
                        })
                        .map(|why| unsent(&RefusalIbkrOrder::OrderTerms { why }))
                    })
                    // An opening order priced off DELAYED data is refused here, without touching the transport
                    // (E07: a market order, or a price outside the band around the delayed mark;
                    // `crate::execution::delayed_order`). A venue event, so the journal carries it and a replay folds it.
                    .or_else(|| {
                        crate::execution::delayed_order::refusal(
                            &req,
                            crate::execution::delayed_order::recent_mark,
                        )
                        .map(|why| unsent(&why))
                    })
                    // A distance that rounds to nothing on the venue's grid is refused by name, never sent (N08,
                    // `crate::instrument::tick_grid`; a price off its band is the core gate's).
                    .or_else(|| {
                        crate::instrument::tick_grid::distance_refusal(&req, step)
                            .map(|why| unsent(&why))
                    })
                    // A dated future inside its delivery guard takes no opening order, and none at all once its
                    // last trading day has begun (`crates/vike-venues/src/venue_delivery_guard.rs`'s
                    // `delivery_verdict`; the clock is okx's at its send).
                    .or_else(|| {
                        crate::instrument::any_symbol::forex_future::delivery_refusal(
                            &req,
                            vike_model::now_ms(),
                        )
                        .map(|why| unsent(&why))
                    })
                    .or_else(|| {
                        submit_refusal(&mut mapper, transport.as_mut(), &events)
                            .map(|why| unsent(&why))
                    });
                if let Some(rejected) = refused {
                    // The venue cannot take this order — synth the terminal HERE rather than place
                    // it and hope. Never touches the transport: on the dead-stream arm the socket is
                    // gone, and a write into it would return `Ok` from the kernel buffer while the
                    // order became unreachable in both directions (`IbkrInbound::StreamDead`).
                    tracing::error!(
                        order_client_id = %mapper.ids().sessions().display(key),
                        symbol = %req.symbol,
                        error = ?rejected.error,
                        "ibkr: REFUSING submit — rejecting the intent instead of placing it"
                    );
                    let _ = events.blocking_send(Event::OrderRejected(rejected));
                } else {
                    // The order's distances go out on the venue's grid: a peg offset toward the passive side, a
                    // discretionary amount and a trail amount down (`crate::instrument::tick_grid::put_distances_on_grid`; one
                    // that rounds to nothing was refused above).
                    crate::instrument::tick_grid::put_distances_on_grid(&mut req, step);
                    settle_learning(
                        &mut mapper,
                        transport.as_mut(),
                        &events,
                        learn_wait,
                        &mut deferred,
                        retry_left,
                    );
                    // Asked again: the wait above can spend longer than the order had left, and it FOLDS what the venue
                    // queued, a death among it (on cpapi, whose connection never learns, every submit drains the queue
                    // there; on the socket, a submit waits out the executions replay): an order is never written into a
                    // stream the loop has just found dead, where it would be unreachable both ways.
                    if let Some(why) = submit_refusal(&mut mapper, transport.as_mut(), &events) {
                        refuse_unsent(&events, &req, key, &why);
                        continue;
                    }
                    if let Some(why) = too_old_to_send(&req, queued_at) {
                        refuse_unsent(&events, &req, key, &why);
                        continue;
                    }
                    if mapper.orders_unknown() {
                        // The wait is over and the connection still does not know which orders of this
                        // client rest at the venue (learning is running, or failed on its first request).
                        // An id handed out now could be a resting order's, and in IB's model that is a
                        // MODIFY of it. Refuse the intent, terminally and with words, instead.
                        tracing::error!(
                            order_client_id = %mapper.ids().sessions().display(key),
                            learning = ?mapper.learning(),
                            "ibkr: REFUSING submit - this connection has not learned the venue's open orders"
                        );
                        refuse_unsent(&events, &req, key, &RefusalIbkrOrder::Unlearned);
                        continue;
                    }
                    match typed_contract_of_user_name(&req.symbol) {
                        Ok(contract) => {
                            // Asked last: every wait above can make a close late.
                            if late.must_read(&req, queued_at) {
                                // Behind a close that is waiting it waits too: first come, first read, and a gateway
                                // that just did not answer is not asked out of turn, once per close.
                                let sized = if parked.list.is_empty() {
                                    size_late_close(
                                        &req,
                                        &contract,
                                        &mut mapper,
                                        transport.as_mut(),
                                        &mut closes_out,
                                        times.row_settle,
                                        false,
                                    )
                                } else {
                                    CloseSize::Wait(
                                        "the closes ahead of it are not sized yet".to_string(),
                                    )
                                };
                                match sized {
                                    CloseSize::Go(cut) => write_order(
                                        &req,
                                        key,
                                        &contract,
                                        cut,
                                        &mut mapper,
                                        transport.as_mut(),
                                        &events,
                                        &mut closes_out,
                                    ),
                                    CloseSize::Refuse(why) => refuse_close(
                                        &events,
                                        mapper.ids().sessions(),
                                        &req,
                                        key,
                                        &why,
                                    ),
                                    CloseSize::Wait(why) | CloseSize::NoRead(why) => parked.park(
                                        req,
                                        key,
                                        mapper.ids().sessions(),
                                        contract,
                                        why,
                                        &times,
                                    ),
                                }
                            } else {
                                write_order(
                                    &req,
                                    key,
                                    &contract,
                                    None,
                                    &mut mapper,
                                    transport.as_mut(),
                                    &events,
                                    &mut closes_out,
                                );
                            }
                        }
                        // The user name has no kept row, or its row's wire does not name exactly one
                        // contract → synth the terminal reject (the intent must never vanish) and carry
                        // the lookup's or the PARSER's own sentence through as the reason, so the operator
                        // is told what to add or which field could not be read. ⚠ This arm
                        // used to be the SILENT EQUITY DEFAULT's other half: it fired only on a
                        // malformed canonical, because `parse_simplified` answered `Some(STK)` for
                        // every well-formed one it did not recognise — so `ESZ5.GLOBEX.USD` was
                        // placed as a stock rather than arriving here.
                        Err(why) => {
                            tracing::error!(
                                order_client_id = %mapper.ids().sessions().display(key),
                                symbol = %req.symbol,
                                reason = %why,
                                "ibkr: REFUSING submit — the symbol does not name one contract"
                            );
                            let why = RefusalIbkrOrder::SubmitContractNotOne { why: Box::new(why) };
                            refuse_unsent(&events, &req, key, &why);
                        }
                    }
                }
            }
            Ok(ExecutionClientActorCommand::Cancel { key: keyed, .. }) => {
                let key = key_into(keyed.key, &keyed.sessions, mapper.ids().sessions());
                // The order's text, for the log lines and IB's own words below.
                let order_client_id = keyed.sessions.render(keyed.key);
                // Not sent yet: the cancel ends it here, or it would go out behind the caller's back.
                if let Some(close) = parked.take(key) {
                    let why = never_sized(&close.req, "a cancel ended it while it waited");
                    refuse_close(&events, mapper.ids().sessions(), &close.req, key, &why);
                    continue;
                }
                if mapper.ids().order_id_of(key).is_none() {
                    // Not known (yet): a teaching that came after this turn's head, then the learning if it runs.
                    absorb_taught(&taught, &mut mapper, transport.as_mut(), &events);
                    settle_learning(
                        &mut mapper,
                        transport.as_mut(),
                        &events,
                        learn_wait,
                        &mut deferred,
                        retry_left,
                    );
                }
                if mapper.ids().stream_dead() {
                    // Deliberately NOT synthesized as `OrderCanceled`: the stream died, so the order
                    // may well still be RESTING at IB. Claiming a cancel we never delivered would
                    // tell the platform it is flat while the venue holds live exposure — the exact
                    // inversion of the vanishing-order bug, and the more dangerous direction. NOT SENT is
                    // what is true (decision 0303): the non-terminal advisory, never written.
                    tracing::error!(
                        order_client_id = %order_client_id,
                        "ibkr: CANNOT CANCEL — the order-update stream is dead, so this cancel \
                         reached no venue. The order's true state is UNKNOWN; cancel it in TWS."
                    );
                    let not_sent = RefusalIbkrOrder::CancelStreamDead;
                    let _ = events.blocking_send(cancel_refused(key, not_sent.refusal(), not_sent));
                } else if let Some(order_id) = mapper.ids().order_id_of(key) {
                    send_cancel(
                        &mut mapper,
                        transport.as_mut(),
                        &events,
                        &order_client_id,
                        key,
                        order_id,
                    );
                } else {
                    // Unknown order client id: NOTHING is sent now, and the caller is told so. It used to be a silent
                    // no-op (the ExecutionClientActor surfaces only a dead-LANE reject), which left the caller
                    // believing an order was being cancelled while it may rest at IB. The advisory is
                    // NON-terminal: the order's state is not ours to claim.
                    if mapper.recently_finished_key(key) {
                        // A race the cancel lost: the order reached its terminal on this connection moments
                        // ago. Not the alarm an unknown order is.
                        tracing::info!(
                            order_client_id = %order_client_id,
                            "ibkr: cancel of an order that has just finished - nothing to cancel"
                        );
                    } else {
                        tracing::error!(
                            order_client_id = %order_client_id,
                            learning = ?mapper.learning(),
                            "ibkr: CANNOT CANCEL — no venue order is known for this order client id; \
                             nothing was sent"
                        );
                    }
                    let unknown = cancel_refused(
                        key,
                        RefusalOrderId::NotSent,
                        RefusalIbkrOrder::UnknownOrder,
                    );
                    let _ = events.blocking_send(unknown);
                    // The connection is still learning (the wait ran out), or its failed learning will be tried
                    // again: ONE retry when it ends, which is when an order the venue still holds becomes known.
                    if learning_pending(&mapper, retry_left) {
                        deferred.push(Deferred::Cancel(order_client_id, key));
                    }
                }
            }
            // No bulk-cancel path here, and this venue declares none — so `ExecutionClientActor` fanned the
            // batch out into the per-id `Cancel`s above before it ever reached this channel, and
            // this arm is unreachable. It exists because a new command variant is exhaustive; the
            // shared helper refuses every id NON-terminally rather than letting a future mis-wiring
            // drop them silently.
            Ok(ExecutionClientActorCommand::CancelBatch { keys, .. }) => {
                cancel_batch_undeclared(&events, &keys.keys)
            }
            // Unreachable the same way: this venue declares no bulk submit and no queued adopt.
            Ok(ExecutionClientActorCommand::SubmitBatch(requests, _, _)) => {
                submit_batch_undeclared(&events, &requests)
            }
            Ok(ExecutionClientActorCommand::Adopt(order, _)) => {
                vike_bridge_core::exec_actor::adopt_undeclared(&order)
            }
            Ok(ExecutionClientActorCommand::Modify {
                order,
                new_qty,
                new_price,
                new_trigger_price,
                queued_at,
                sessions,
            }) => {
                let key = key_into(order.order_client_id, &sessions, mapper.ids().sessions());
                // Resolve the resting order's numeric id from its key; unknown ⇒ nothing to modify. Every
                // outcome of a known order ends in an event (`modify`, which also refuses one queued too long). The
                // trigger reaches here because `lib.rs` declares `with_trigger_modify`.
                if mapper.ids().order_id_of(key).is_none() {
                    absorb_taught(&taught, &mut mapper, transport.as_mut(), &events);
                    settle_learning(
                        &mut mapper,
                        transport.as_mut(),
                        &events,
                        learn_wait,
                        &mut deferred,
                        retry_left,
                    );
                }
                // The new size, price and trigger go on the order's lent grid, as its submit did.
                let asked =
                    match grids.modified_on_grid(&order, new_qty, new_price, new_trigger_price) {
                        Ok(on_grid) => on_grid,
                        Err(why) => {
                            let why = RefusalIbkrOrder::Grid { why };
                            let at = modify_answer_time(None);
                            let refused = modify_refused(key, RefusalOrderId::NotSent, why, at);
                            let _ = events.blocking_send(refused);
                            continue;
                        }
                    };
                match modify(
                    &mut mapper,
                    transport.as_mut(),
                    &events,
                    &order,
                    key,
                    asked,
                    queued_at,
                ) {
                    Modified::Unknown => {
                        tracing::error!(
                            order_client_id = %mapper.ids().sessions().display(key),
                            learning = ?mapper.learning(),
                            "ibkr: CANNOT MODIFY — no venue order is known for this order client id; \
                             nothing was sent"
                        );
                        let unknown = modify_refused(
                            key,
                            RefusalOrderId::NotSent,
                            RefusalIbkrOrder::UnknownOrder,
                            modify_answer_time(None),
                        );
                        let _ = events.blocking_send(unknown);
                        if learning_pending(&mapper, retry_left) {
                            deferred.push(Deferred::Modify { order, key, asked, queued_at });
                        }
                    }
                    Modified::Handled => {}
                }
            }
            Ok(ExecutionClientActorCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                if let Some(key) = history_key(&events) {
                    vike_bridge_core::link_history::closed_by_us(key);
                }
                break;
            }
            Err(TryRecvError::Empty) => {}
        }
        // 3) Stranded-fill sweep: an execution whose commissionReport never arrived emits NO fill
        //    at all (the join is the only emitter), so on a never-cancelled order it would be held
        //    forever and the platform's position/realized PnL would silently run short. Ask IBKR to
        //    re-deliver the day's executions instead of inventing a commission.
        //    The dead-stream gate lives INSIDE `sweep_stranded_fills` rather than in this condition,
        //    so it sits in the function that has unit tests around it and a mutation to it is
        //    directly visible.
        if last_sweep.elapsed() >= PENDING_SWEEP_INTERVAL {
            last_sweep = Instant::now();
            sweep_tick(
                &mut mapper,
                transport.as_mut(),
                &events,
                started.elapsed().as_millis() as i64,
                PENDING_COMMISSION_GRACE_MS,
                CANCEL_COMMISSION_WAIT_MS,
            );
        }
    }
    // An end still held for IB's words goes out as it is: it must not die with the loop.
    for event in mapper.tick(i64::MAX) {
        // `CoreGone` = the host has exited = shutting down; nothing to deliver to.
        let _ = events.blocking_send(event);
    }
    parked.refuse_all(&events, mapper.ids().sessions(), "this connection is shutting down");
}

/// The terminal rejection of `req` (its order `key`), its `error` `why`'s.
fn rejection(req: &OrderRequest, key: OrderIdKey, why: &dyn ErrorEnum) -> OrderRejected {
    OrderRejected {
        cause: None,
        order_client_id: key,
        timestamp: req.timestamp,
        error: why.checked_error().map(vike_errors::NestedError::new),
    }
}

/// Refuse `req` (its order `key`), terminally, with nothing sent.
fn refuse_unsent(events: &EventSender, req: &OrderRequest, key: OrderIdKey, why: &dyn ErrorEnum) {
    let rejected = rejection(req, key, why);
    let _ = events.blocking_send(Event::OrderRejected(rejected));
}

/// Production connect: build the socket transport and hand it to the exec loop. With the
/// `ibkr-socket` feature ON, this connects the blocking `ibapi` client to the Gateway/TWS
/// named by `config`; with it OFF, it degrades to `Unavailable` — the app root then keeps the venue
/// paper, exactly like the dukascopy missing-sidecar gate. `events` names the account whose
/// one link cell (`vike_bridge_core::venue_link::venue_link`, by the route key) the transport's link watch writes; the
/// transport delivers all venue events through its
/// own pump. Beside it, the account the session trades (`IbkrTransportSocket::account`).
#[cfg(feature = "ibkr-socket")]
pub(crate) fn connect_socket(
    config: &crate::config::IbkrConfig,
    events: &EventSender,
) -> Result<(Box<dyn IbkrTransport>, String), crate::transport::error_codes::IbkrError> {
    let link = events.route_key.map(vike_bridge_core::venue_link::venue_link);
    let transport = crate::transport::IbkrTransportSocket::connect(config, link)?;
    let account = transport.account().to_string();
    Ok((Box::new(transport), account))
}

/// Feature-off variant: no socket backend compiled → always `Unavailable` (the account does not run).
#[cfg(not(feature = "ibkr-socket"))]
pub(crate) fn connect_socket(
    _config: &crate::config::IbkrConfig,
    _events: &EventSender,
) -> Result<(Box<dyn IbkrTransport>, String), crate::transport::error_codes::IbkrError> {
    Err(crate::transport::error_codes::IbkrError::Unavailable)
}

/// Production connect for the cpapi backend: build the `IbkrTransportCpapi` (REST + WS pump to a
/// running, browser-authenticated Client Portal Gateway) and hand it to the exec loop. With the
/// `ibkr-cpapi` feature OFF, or an unreachable/unauthenticated gateway, it degrades to
/// `Unavailable` → the account is NOT RUNNING (same gate as the socket path). `events` names the account whose stream
/// link (`vike_bridge_core::websocket_session::user::stream_link`, by the route key) the order-update pump writes.
#[cfg(feature = "ibkr-cpapi")]
pub(crate) fn connect_cpapi(
    config: &crate::config::IbkrConfig,
    events: &EventSender,
) -> Result<Box<dyn IbkrTransport>, crate::transport::error_codes::IbkrError> {
    let link = vike_bridge_core::websocket_session::user::stream_link::VenueLinkStream::of(events);
    let transport = crate::transport::IbkrTransportCpapi::connect(config, link)?;
    Ok(Box::new(transport))
}

/// Feature-off variant: no cpapi backend compiled → always `Unavailable` (the account does not run).
#[cfg(not(feature = "ibkr-cpapi"))]
pub(crate) fn connect_cpapi(
    _config: &crate::config::IbkrConfig,
    _events: &EventSender,
) -> Result<Box<dyn IbkrTransport>, crate::transport::error_codes::IbkrError> {
    Err(crate::transport::error_codes::IbkrError::Unavailable)
}

#[path = "execution_late_close_tests.rs"]
#[cfg(test)]
mod execution_late_close_tests;
#[path = "execution_tests.rs"]
#[cfg(test)]
mod execution_tests;
