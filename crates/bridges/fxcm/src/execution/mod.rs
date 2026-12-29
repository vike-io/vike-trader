//! The dedicated-thread bridge: the session thread behind the shared `ExecutionClientActor`. See the module docs.

// Closing a trade by its id on a HEDGING account (a reduce-only market order must not open the opposite trade): the pure
// routing, planner and fill tracker. Crate-private: the exec thread is its only caller.
pub(crate) mod close;
// What a CLOSING fill owes in commission, from what the opening fill already booked. Crate-private: the exec thread's drain.
pub(crate) mod commission;
// PUBLIC because `crates/vike-bridge-core/tests/bridge_conformance.rs` drives it as the fxcm
// `ConformanceBridge`: `event_mapper` is the crate's whole PURE layer — the stateless
// shim-envelope decode plus the request preflight and the placement mapper lifted out of [`execution`].
pub mod event_mapper;
// A STOP-LOSS and a TAKE-PROFIT on a HEDGING account (a reduce-only stop or limit is bound to ONE open trade, because the
// plain resting order is an entry that OPENS a trade): the pure binder. Crate-private: the exec thread is its only caller.
pub(crate) mod exit;
// PUBLIC for one function, `funding::rollover_funding`: the grammar gate ablates the shim's `rollover` key through it.
// The rest is the exec drain's: the realized rollover of a closed trade, booked as funding (A26).
pub mod funding;
// Which of the venue's orders are ours, by venue order id (the reconcile listing names our order client id with it).
pub(crate) mod registry;
// Which trade a partially closed trade's remainder really is (the reconcile fill report and the exits follow the chain).
mod budget;
mod commands;
mod confirm;
mod drain;
mod exit_session;
mod restore;
mod routes;
mod session;
pub(crate) mod trade_roots;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::execution::close::{CloseDesk, CloseTracker, Route};
use crate::execution::commission::OpenCommissions;
use crate::execution::event_mapper::{
    closes_routing, ends_cancelability, is_market, kind_refusal, map_modify, map_placement,
    map_routed_event, modify_needs_reread, plan_modify, preflight_request, resolve_unknown_modify,
    venue_rate_differs,
};
use crate::execution::exit::group::{ExitGroup, Want};
use crate::execution::exit::{Ask, ExitLeg, ExitVenue};
use crate::execution::funding::{RolloverBooked, stated_account_currency};
use crate::refusals::RefusalFxcmOrder;
use crate::transport::sys::{FxcmError, FxcmSession, OrderSideWire, PendingLookup, PlacedOrder};
use vike_bridge_core::exec_actor::{
    ConfirmFn, ExecutionClientActor, ExecutionClientActorCancelOutcome,
    ExecutionClientActorCommand, ExecutionClientActorLateCloses, Sending, cancel_batch_undeclared,
    cancel_event, late_close_size, sending, submit_batch_undeclared, too_old_to_modify,
    too_old_to_send,
};
use vike_bridge_core::execution_client::hooks::AdoptRestoredFn;
use vike_bridge_core::execution_client::order_client_id::FifoMap;
use vike_bridge_core::exit::ExitKind;
use vike_bridge_core::grid_cell::{GridBookLent, GridLender};
use vike_bridge_core::link_gap::GapWindow;
use vike_bridge_core::rest::{OrderCancelAck, modify_answer_time};
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};
use vike_bridge_core::venue_adapter::refuse_command;
use vike_execution::{EventSender, OrderKeyIndex, TradeLinkUpdate};
use vike_model::events::{Event, OrderSubmitted};
use vike_model::orders::client_id::{OrderIdKey, OrderIdKeyDisplay};
use vike_model::{OrderClientId, OrderRequest, OrderType, OrderVenueId, RefusalOrderId};
use vike_order_sessions::OrderSessions;

use super::config::FxcmConfig;
use crate::account::venue_link::{FRESH, StatusChanges, from_status, login_failed, say};
use crate::reconcile::redial::{CREDENTIALS_REFUSED, one_retry_at_a_time, pause_to_a_login};
use vike_bridge_core::venue_link::VenueLink;

use budget::{CLOSE_LEG_START_MS, CONFIRM_DRAIN_BUDGET};
use commands::{
    answer_stale_modify, cancel_resting, echo_venue_rate, edit_resting, ensure_for_order,
    leg_failure, nothing_to_act_on, with_subscription_note,
};
use confirm::{
    ConfirmRequest, UnknownPlacement, UnknownTable, ask_execution_thread, serve_confirms,
};
use drain::{drain_events, register_close};
use exit_session::{ExitVenueSession, bind_exit, cancel_exit, modify_exit, rest_refused};
use restore::{adopt_restored_hook, adopt_taught};
use routes::RouteTable;
use session::{announce_learned, open_session, quote_of};
// What only the tests reach through `super::`.
#[cfg(test)]
use crate::execution::event_mapper::map_drained_event;
#[cfg(test)]
use commands::{Placement, no_resting_order, settle_lost_modify};
#[cfg(test)]
use confirm::{MAX_UNKNOWN, confirm_unknown};
#[cfg(test)]
use drain::{fold_drained, fold_envelope, fold_with_rollover, note_split, order_client_id_of};
#[cfg(test)]
use exit_session::rest_missed;
#[cfg(test)]
use restore::bind_restored;
#[cfg(test)]
use routes::MAX_ROUTES;
#[cfg(test)]
use session::{Spell, refuse_every_command};

/// Cadence for polling the shim's async order-event queue between commands (audit A3 fill lane).
const EVENT_POLL: Duration = Duration::from_millis(100);

/// Resting distance (pips) for a limit that names NO price: the shim computes the rate from the live
/// quote (`forex_connect_place_entry`). A limit that names a price never uses it — it rests at that rate
/// (`forex_connect_place_entry_at`).
const RESTING_PIPS: i32 = 50;

/// **The live FXCM exec client**: the shared [`ExecutionClientActor`] over the session thread, with this venue's two hooks.
/// `submit`/`cancel` enqueue onto the session thread (non-blocking); every venue event returns through the core ingest.
/// Dropping it stops the thread (logout). The start hands it the HALT sentinel with `ExecutionClientActor::with_halt_path`.
///
/// ⚠ **When the login FAILS the thread stays alive and REFUSES every command with the reason**
/// ([`refuse_every_command`](session::refuse_every_command)) — it does not exit — **and logs in again** after a growing pause
/// (30 s, 1 min, 2 min, 5 min, then every 10 min: `crate::reconcile::redial::pause_after`, held to the FX open while
/// the FX market is closed by `crate::reconcile::redial::pause_to_a_login`), for the life of
/// the mount (`open_session`). That is the half of "a login failure says why" that an operator
/// actually meets: this doc used to read "the thread exits immediately and later submits are
/// no-ops", and those no-ops were a silent vanish the venue-adapter contract forbids. No session
/// still means no orders reach FXCM; the intent comes back REJECTED, naming the failure, until a
/// retry opens the session, and then the mount works as after a normal start.
///
/// ⚠ **`confirm` is wired** (the stuck-order watchdog's active prod at `submit_ack_timeout`): it
/// asks the exec thread - the session's one owner, no second login - to look a placement whose
/// reply was lost up again in a fresh Orders table by its RequestID. Found -> `OrderAccepted`;
/// otherwise nothing, and the order waits for reconcile and the watchdog's last resort. A MARKET
/// order whose reply is lost fills at once and leaves the Orders table, so this cannot find it:
/// its fill arrives on the Trades lane for an order id this process never learned (dropped with a
/// `warn!`, see [`event_mapper::map_drained_event`]) and reconcile books it.
///
/// `ExecutionClient::adopt_restored` is the actor's [`adopt_restored_hook`]. `sessions` is the order-key table the caller's
/// requests are keyed in: the session thread reads each key's text in it (a log, the reconcile listing's binding).
/// `grids` is the gatewayhub's lender (`AdapterRequest::grids`): an order's rate and size go on its symbol's lent grid,
/// and with none it is refused with nothing sent ([`GridBookLent`]); the session's base unit still sizes the LOTS the
/// shim places.
pub fn spawn_execution_client(
    config: FxcmConfig,
    events: EventSender,
    sessions: Arc<OrderSessions>,
    grids: Option<GridLender>,
) -> ExecutionClientActor {
    spawn(config, events, VenueLink::default(), false, sessions, grids)
}

/// [`spawn_execution_client`] whose session states itself on `link` (the account's
/// `vike_bridge_core::venue_link::venue_link`, in [`crate::account::venue_link`]'s words) and announces to its HOST that it
/// has learned the venue once its session opens ([`announce_learned`]): what a venue start passes, so the gatewayhub's
/// status verb can say whether the ForexConnect session is up and its supervised rebuild is not held. The cell is CLAIMED
/// here (`VenueLink::claim`): what an earlier client of the account said is history, and what it says from now on (an exec
/// thread that outlived the gatewayhub's bounded join) lands nowhere. `sessions` is the host's order session table
/// (`AdapterInputs::order_sessions`): every key this client holds and sends an event with is one of its. `grids` as
/// [`spawn_execution_client`]'s.
pub(crate) fn spawn_execution_client_reporting(
    config: FxcmConfig,
    events: EventSender,
    link: VenueLink,
    sessions: Arc<OrderSessions>,
    grids: Option<GridLender>,
) -> ExecutionClientActor {
    spawn(config, events, link, true, sessions, grids)
}

/// The two spawns' one body: `hosted` is a start's (the gatewayhub's) client, which announces `ExecLink{up:true}`; the front
/// door's callers (the smokes) read venue events only.
fn spawn(
    config: FxcmConfig,
    events: EventSender,
    link: VenueLink,
    hosted: bool,
    sessions: Arc<OrderSessions>,
    grids: Option<GridLender>,
) -> ExecutionClientActor {
    let link = link.claim();
    let (confirm_tx, confirm_rx) = channel::<ConfirmRequest>();
    let (taught_tx, taught_rx) = channel();
    // The exec thread sends the events itself; this closure only waits for its ack.
    let confirm: ConfirmFn = Arc::new(move |key: OrderIdKey, _: &OrderSessions| {
        ask_execution_thread(&confirm_tx, key);
        Vec::new()
    });
    ExecutionClientActor::spawn("fxcm-session", events.clone(), move |rx| {
        let grids = GridBookLent::new(grids);
        run(config, events, rx, confirm_rx, taught_rx, &link, hosted, sessions, grids)
    })
    .with_confirm(confirm)
    .with_adopt_restored(adopt_restored_hook(taught_tx))
}

/// `req` put on its USER name's LENT grid in place (decision 0337 item 4, the gate's own law:
/// `GridBookLent::put_on_grid`), or the refusal it is rejected with, nothing sent. The session's base unit still turns
/// the size into the LOTS the shim places ([`preflight_request`]).
fn on_lent_grid(grids: &mut GridBookLent, req: &mut OrderRequest) -> Result<(), RefusalFxcmOrder> {
    grids.put_on_grid(req).map(drop).map_err(|why| RefusalFxcmOrder::Shared { why })
}

/// The session thread. `sessions` is the host's order session table: every command names its order by a key of it, every
/// map below holds orders by those keys, and every order event names its order by its key. `grids` is the lent grid each
/// order signs on (decision 0337 item 4: this venue keeps no grid of its own).
fn run(
    config: FxcmConfig,
    events: EventSender,
    rx: &Receiver<ExecutionClientActorCommand>,
    confirms: Receiver<ConfirmRequest>,
    taught: Receiver<Vec<vike_execution::RestoredOrder>>,
    link: &VenueLink,
    hosted: bool,
    sessions: Arc<OrderSessions>,
    mut grids: GridBookLent,
) {
    let Some(session) = open_session(
        || {
            let login = FxcmSession::login(
                &config.user,
                config.password.expose(),
                &config.url,
                &config.connection,
            );
            // The reading only: `open_session` decides the retry and the refusals exactly as before.
            if let Err(e) = &login {
                let why = format!("{}: {e}", crate::SESSION_UNAVAILABLE);
                say(link, login_failed(&why, e.credentials_refused()));
            }
            login
        },
        &events,
        rx,
        &confirms,
        |failures| pause_to_a_login(config.fx_clock.as_ref(), failures),
    ) else {
        return;
    };
    if hosted {
        announce_learned(&events);
    }
    // The cancel map: order key -> the ids `delete_order` needs. Pruned on every terminal, since a
    // terminal order has no resting order to cancel (`ends_cancelability`).
    let mut placed: OrderKeyIndex<PlacedOrder> = OrderKeyIndex::default();
    // The re-taught orders `placed` could not be rebuilt for (order key -> why), so their cancel says why ([`adopt_taught`]).
    let mut unbuilt: OrderKeyIndex<String> = OrderKeyIndex::default();
    // The fill-routing map, bounded — venue order_id -> order key. Pruned only when nothing further can
    // arrive for that order (`closes_routing`); a FILL deliberately keeps its row.
    let mut routes = RouteTable::new(Arc::clone(&sessions));
    // FXCM instrument -> its base unit size on THIS session's account: the number `qty` is divided
    // by to get the lot count the shim places. Cached for the life of the session because that is
    // exactly the scope over which it cannot change — it is per-instrument AND per-ACCOUNT, and a
    // session has one account (`firstAccount`). A cache miss costs one FFI round trip on the first
    // order for an instrument and nothing after; without it every submit pays one.
    let mut base_units: HashMap<String, f64> = HashMap::new();
    // What THIS session already asked FXCM to subscribe for trading, and how it went (`crate::instrument::subscription`).
    let mut subscribed = crate::instrument::subscription::Attempts::default();
    // Why this session cannot make an instrument tradable itself (an older shim, a `Real` connection), asked once.
    let cannot_subscribe = session.cannot_subscribe();
    if let Some(gap) = &cannot_subscribe {
        tracing::warn!(
            target: "vike_fxcm",
            venue = "fxcm",
            "fxcm: this session cannot subscribe an instrument for trading itself: {gap}. An order on an instrument \
             that is already tradable is placed as before; one that is not is refused with this reason"
        );
    }
    // The placements whose reply was LOST (order key -> what the shim sent), for `confirm`. In memory like
    // `routes`: after a restart the question falls to reconcile.
    let mut unknown = UnknownTable::default();
    // THE ACCOUNT'S MODE, read once (a login-time row): on a HEDGING account an opposite market order opens a second
    // trade, so a reduce-only market order closes the trades facing it BY ID instead (`crate::execution::close`). `Unknown` (a shim
    // without `forex_connect_account_traits`, a failed read) is not assumed to net.
    let traits = session.account_traits_json();
    let account_mode = close::position_mode(traits.as_ref().ok().and_then(|t| t.as_deref()));
    tracing::info!(
        target: "vike_fxcm",
        venue = "fxcm",
        mode = close::position_mode_words(account_mode),
        traits = ?traits,
        "fxcm: the account's traits (`maintenance_type` \"0\" is a netting account; a reduce-only market order closes \
         trades by id on any other, and on an unreadable one)"
    );
    // Why this shim cannot close a trade by its id, if it cannot: asked once, like `cannot_subscribe`.
    let close_gap = session.close_gap();
    if let Some(gap) = &close_gap {
        tracing::warn!(
            target: "vike_fxcm",
            venue = "fxcm",
            "fxcm: this session cannot close a trade by its id: {gap}. A reduce-only market order is refused with this \
             reason unless the account is known to net"
        );
    }
    // Why this shim cannot bind a stop or a take-profit to a trade, if it cannot: asked once, like `close_gap`.
    let exit_gap = session.exit_gap();
    if let Some(gap) = &exit_gap {
        tracing::warn!(
            target: "vike_fxcm",
            venue = "fxcm",
            "fxcm: this session cannot bind a stop or a take-profit to a trade: {gap}. A reduce-only stop or limit is \
             refused with this reason unless the account is known to net"
        );
    }
    // The closes in progress (order key -> what their fills still owe), so the several fills of one close read as ONE order.
    let mut closes: OrderKeyIndex<CloseTracker> = OrderKeyIndex::default();
    // The exits in force (order key -> the venue orders it is made of, one per trade it covers), so a cancel, a modify, a fill and the
    // venue's removal of one leg read as the ONE order the core knows ([`crate::execution::exit::group`]).
    let mut exits: OrderKeyIndex<ExitGroup> = OrderKeyIndex::default();
    // What each opening fill carried in commission, so a closing fill books only what is still owed ([`crate::execution::commission`]).
    let mut opens = OpenCommissions::default();
    // The closing fills whose rollover interest was booked as funding, and the account's currency once read
    // ([`crate::execution::funding`]).
    let mut rollover = RolloverBooked::default();
    // The routing of a submit that may be a close: the account's mode, the shim's gap and the instruments with a close of
    // UNKNOWN outcome (further reduce-only closes of them are held for a minute).
    let mut close_desk = CloseDesk::new(account_mode, close_gap, exit_gap);
    let mut late = ExecutionClientActorLateCloses::default();
    // The idle-limit evidence (no behaviour): one line per change of the SDK's session status, and once a minute the
    // longest gap between the envelopes `drain_events` takes off the shim's queue (`vike_bridge_core::link_gap`).
    let mut statuses = StatusChanges::default();
    let mut gaps = GapWindow::new(Instant::now());

    // recv_timeout (not recv): between commands we poll the shim's async event queue so a delayed
    // fill / cancel / reject — and, after a ForexConnect reconnect, the re-surfaced trades (audit
    // A3) — reach the core. An empty queue makes poll_event return None, so this idles. (It said
    // "In the stub build poll_event returns None" until 2026-09-28; #1720 deleted the stub build —
    // a box with no shim never opens a session, and `refuse_every_command` answers there instead.)
    loop {
        // The SDK's word on the session, every pass (a local read): what the gatewayhub's status verb reports, and a
        // line when it changed. Then the minute's gap summary, when one is due.
        let now = Instant::now();
        let status = session.session_status();
        statuses.note(status, now);
        say(link, from_status(status));
        if let Some(summary) = gaps.take_due(now) {
            summary.say("fxcm");
        }
        let command = rx.recv_timeout(EVENT_POLL);
        // The orders a previous process placed: before this command (the core taught them before it sent it) and before
        // this pass drains their events.
        adopt_taught(
            &taught,
            &mut routes,
            &mut placed,
            &mut exits,
            &mut unbuilt,
            || {
                let trades = session
                    .open_trades_json()
                    .map_err(|e| e.to_string())
                    .and_then(|json| close::parse_open_trades(&json))?;
                let open = session
                    .open_exits_json()
                    .map_err(|e| e.to_string())
                    .and_then(|json| exit::parse_open_exits(&json))?;
                Ok((trades, open))
            },
            // The account id is the login-time row (no round trip); the Offers table is one bounded refresh.
            || {
                let account = session
                    .account_id()
                    .map_err(|e| format!("the account could not be read: {e}"))?;
                let offers = session
                    .offers_json()
                    .map_err(|e| format!("the Offers table could not be read: {e}"))?
                    .ok_or_else(|| {
                        "the installed shim exports no `forex_connect_offers`, so no offer id can be read"
                            .to_string()
                    })?;
                let offers = crate::account::quote_rate::parse_offers(&offers)
                    .map_err(|why| why.to_string())?;
                Ok((account, offers))
            },
        );
        match answer_stale_modify(&events, command) {
            Ok(ExecutionClientActorCommand::Submit(req, queued_at, _)) => {
                let mut req = req;
                let key = req.order_client_id;
                let send = |event: Event| {
                    let _ = events.blocking_send(event);
                };
                send(Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: key,
                    timestamp: req.timestamp,
                }));
                // A kind this adapter places no order of, then an order too old to send: refused by name
                // before it costs a session read or a round trip (`preflight_request` below asks the kind
                // again, as the pure function it is). A cancel and a close have no age arm.
                if let Some((why, refusal)) = kind_refusal(&req.order_type)
                    .map(|why| (why, RefusalOrderId::VenueCapability))
                    .or_else(|| {
                        too_old_to_send(&req, queued_at)
                            .map(|why| (RefusalFxcmOrder::Shared { why }, RefusalOrderId::NotSent))
                    })
                {
                    let refused = Err((&why, refusal));
                    map_placement(key, req.timestamp, refused).into_iter().for_each(send);
                    continue;
                }
                // The venue's own name of the order's USER name, off its KEPT row (decision 0290: `EURUSD` sends
                // `EUR/USD`, `USOIL.CFD` sends `USOil`). No list, no row or two rows: refused in words, nothing sent.
                let instrument = match crate::instrument::names::wire_name(&req.symbol) {
                    Ok(wire) => wire,
                    Err(why) => {
                        let refused = Err((&why, RefusalOrderId::NotSent));
                        map_placement(key, req.timestamp, refused).into_iter().for_each(send);
                        continue;
                    }
                };
                // Its rate, trigger and size go on the USER name's LENT grid (the gate's own law); a name with none is
                // refused with nothing sent, never placed on a grid of this bridge's own. The base unit below still
                // converts the size into the LOTS the shim places, and refuses a size that is not whole lots.
                if let Err(why) = on_lent_grid(&mut grids, &mut req) {
                    let refused = Err((&why, RefusalOrderId::NotSent));
                    map_placement(key, req.timestamp, refused).into_iter().for_each(send);
                    continue;
                }
                // A close that waited, on a netted account where it goes out as a plain opposite order, asks the
                // open trades first (`ExecutionClientActorLateCloses`); a hedged one closes by trade and cannot open.
                let late_quantity = if close_desk.nets() && late.must_read(&req, queued_at) {
                    let held = session
                        .open_trades_json()
                        .map_err(|e| e.to_string())
                        .and_then(|json| close::parse_open_trades(&json))
                        .map(|trades| close::net_units(&trades, &instrument));
                    match late_close_size(&req, held) {
                        Ok(cut) => cut,
                        Err(why) => {
                            let why = RefusalFxcmOrder::Shared { why };
                            let refused = Err((&why, RefusalOrderId::NotSent));
                            map_placement(key, req.timestamp, refused).into_iter().for_each(send);
                            continue;
                        }
                    }
                } else {
                    None
                };
                let side = if req.side >= 0 { OrderSideWire::Buy } else { OrderSideWire::Sell };
                // THE SUBSCRIPTION. FXCM holds most of its Offers table as view-only or disabled, and only a `T` row
                // trades; the bridge makes the instrument tradable ITSELF the first time this session is asked to
                // trade it (`crate::instrument::subscription`; the owner's "any ticker of the venue"), bounded and never
                // repeated inside the memory of `Attempts`. A DEFINITE refusal ends the order here, in FXCM's
                // words. An UNKNOWN outcome (or a shim too old to ask) places the order anyway: the shim's own
                // offer lookup judges the row, so an instrument that is `T` trades exactly as it always did, and
                // the reason rides on the refusal if the row is not.
                //
                // ⚠ A CLOSE NEVER SUBSCRIBES (`reduce_only`): it must not pay a venue round trip, nor a refusal, on
                // the way out of a position (a flatten after a restart is the first order of its session).
                // A session that cannot subscribe at all (an older shim, a `Real` connection) is said ONCE, at
                // its start, and then neither asks nor repeats itself at every order.
                let (not_ensured, asked) = ensure_for_order(
                    req.reduce_only || req.order_type == OrderType::Stop,
                    cannot_subscribe.as_deref(),
                    &instrument,
                    &mut subscribed,
                    || {
                        session.subscribe_tradable(
                            &instrument,
                            crate::instrument::subscription::EXECUTION_BUDGET_MS,
                        )
                    },
                );
                if asked
                    && let Some(failure) = &not_ensured
                    && failure.transient
                {
                    tracing::warn!(
                        target: "vike_fxcm",
                        venue = "fxcm",
                        instrument = %instrument,
                        "{}; the order is placed anyway and the venue judges the instrument",
                        failure.why
                    );
                }
                // THE SIZING CONVERSION. `req.qty` is BASE UNITS (as it is at every other venue,
                // and as a fill's `last_qty` comes back); the shim places LOTS. So the instrument's
                // base unit size has to be read from the live session before the request can be
                // sized at all — it is per-instrument, per-account, and nothing static knows it.
                //
                // A session that cannot answer REFUSES the order. It must: the alternative is
                // assuming a multiplier, and this venue's whole sizing history is one silent
                // substitution after another. The refusal rides the same `Err` arm the preflight's
                // own refusals do, so it lands as a terminal `OrderRejected` like everything else.
                let refused_subscription = not_ensured
                    .as_ref()
                    .filter(|f| !f.transient)
                    .map(|f| RefusalFxcmOrder::Subscribe { why: f.why.clone() });
                let base_unit = match (refused_subscription, base_units.get(&instrument).copied()) {
                    (Some(why), _) => Err(why),
                    (None, Some(b)) => Ok(b),
                    (None, None) => match session.base_unit_size(&instrument) {
                        Ok(b) => {
                            let b = f64::from(b);
                            base_units.insert(instrument.clone(), b);
                            Ok(b)
                        }
                        Err(e) => Err(RefusalFxcmOrder::BaseUnitUnread {
                            instrument: instrument.clone(),
                            error: Box::new(e.refused()),
                        }),
                    },
                };
                // REFUSE, before the shim sees anything, every request shape this adapter would
                // otherwise silently substitute — a size that is not a whole number of lots, and a
                // limit price that cannot be a rate. `preflight_request` owns both
                // arguments; a refusal becomes the same terminal `OrderRejected` a dead venue path
                // would synthesize, so the intent is refused VISIBLY rather than filled at a size
                // or price nobody chose.
                // The subscription and the unit read above can spend longer than the order had left: asked again.
                let sized = base_unit
                    .clone()
                    .and_then(|b| {
                        preflight_request(
                            &req.order_type,
                            late_quantity.unwrap_or(req.qty),
                            req.price,
                            b,
                        )
                    })
                    .and_then(|lots| {
                        too_old_to_send(&req, queued_at)
                            .map_or(Ok(lots), |why| Err(RefusalFxcmOrder::Shared { why }))
                    });
                // The legs of a close, past the first: their order ids (routes) and what their fills owe (`closes`).
                let mut close_reg: Option<(Vec<OrderVenueId>, CloseTracker)> = None;
                // The legs of an exit (one or several trades): routed to this order and kept as its group (`exits`).
                let mut exit_reg: Option<ExitGroup> = None;
                let outcome = match sized {
                    // Every one a check before the send (the kind was asked above).
                    Err(reason) => Err((RefusalOrderId::NotSent, Box::new(reason), None)),
                    // The ONE place `order_type` is read for ROUTING. A market request goes to the
                    // shim's true-market placement (executes now); a limit that NAMES a price rests
                    // AT that rate (`forex_connect_place_entry_at`); a limit with no price keeps the fixed
                    // resting entry at RESTING_PIPS, which is what the caps row declares for it.
                    // (`preflight_request` has already refused every other kind.) Before the split
                    // every submit rested at RESTING_PIPS regardless of the requested kind — the
                    // silent-substitution defect the `fxcm` caps row denied.
                    Ok(lots) => {
                        // Base units, the unit the venue's `Amount` is in: what a later lookup of a
                        // lost placement checks a candidate row against.
                        let amount =
                            lots.saturating_mul(base_unit.as_ref().map_or(0, |b| *b as i32));
                        // ⚠ A REDUCE-ONLY order on an account that may HEDGE does not go out as an opposite order: that
                        // opens a second trade (`crate::execution::close`, which owns the rules). A market one closes the trades
                        // facing it by id; a priced limit and a stop are bound to the trade they protect
                        // (`crate::execution::exit`); an unpriced limit, and a stop that is not reduce-only, are refused by name;
                        // a plain order and a netting account are exactly what they were. A reduce-only limit the market
                        // already reaches (a fired stop-limit) closes by trade id now, never worse than its price.
                        let route = close_desk.route_order(
                            &instrument,
                            &req,
                            &sessions,
                            || quote_of(&session, &instrument),
                            || session.close_limit_gap(),
                            Instant::now(),
                        );
                        match route {
                            // shortcut: a reduce-only hold after a close of unknown outcome is NOT SENT, not a
                            // capability; type `Route::Refuse` if the difference ever matters.
                            Route::Refuse(why) => {
                                Err((RefusalOrderId::VenueCapability, Box::new(why), None))
                            }
                            Route::BindExit(kind) => {
                                match exit::exit_shape(
                                    &req.order_type,
                                    req.price,
                                    req.trigger_price,
                                    req.trigger_by,
                                ) {
                                    // shortcut: a missing or non-positive rate is a terms check (NOT SENT),
                                    // the rest a kind fxcm binds no exit of.
                                    Err(why) => {
                                        Err((RefusalOrderId::VenueCapability, Box::new(why), None))
                                    }
                                    Ok((_, rate)) => {
                                        let ask = Ask {
                                            instrument: &instrument,
                                            buy: side == OrderSideWire::Buy,
                                            kind,
                                            units: i64::from(amount),
                                            rate,
                                        };
                                        let mut venue = ExitVenueSession::new(
                                            &session,
                                            &instrument,
                                            side,
                                            kind,
                                        );
                                        let ours = |oid: &OrderVenueId| routes.placed_here(oid);
                                        bind_exit(&ask, &sessions.display(key), &ours, &mut venue)
                                            .map(|(first, group)| {
                                                exit_reg = Some(group);
                                                first
                                            })
                                            .map_err(|(unknown, why, lookup)| {
                                                (leg_failure(unknown, &why), why, lookup)
                                            })
                                    }
                                }
                            }
                            Route::CloseByTrade => {
                                let started = Instant::now();
                                let bound = close::close_bound(&req);
                                let result = close::close_by_trade(
                                    &instrument,
                                    side == OrderSideWire::Buy,
                                    i64::from(amount),
                                    || session.open_trades_json(),
                                    |trade_id, units| match bound {
                                        Some(rate) => {
                                            session.close_trade_limit(trade_id, units, rate)
                                        }
                                        None => session.close_trade(trade_id, units),
                                    },
                                    || started.elapsed().as_millis() < CLOSE_LEG_START_MS,
                                );
                                // A close whose reply was lost may have happened with nothing to route its fill: hold
                                // further reduce-only closes of this instrument (`close::UNKNOWN_CLOSE_HOLD`).
                                if close_desk.settle(&instrument, &result, Instant::now()) {
                                    tracing::warn!(
                                        target: "vike_fxcm",
                                        venue = "fxcm",
                                        instrument = %instrument,
                                        order_client_id = %sessions.display(key),
                                        "fxcm close: a close was sent and its outcome is UNKNOWN; further reduce-only \
                                         closes of {instrument} are refused for {} s",
                                        close::UNKNOWN_CLOSE_HOLD.as_secs()
                                    );
                                }
                                let buy = side == OrderSideWire::Buy;
                                match (result, bound) {
                                    // A Close Limit the venue refused outright (the price moved past the limit before it
                                    // arrived, or any other definite refusal): its limit rests as the trade's own `L`, as
                                    // one the market does not reach does (the review of 2026-11-16, finding 1).
                                    (Err((false, missed)), Some(rate)) => {
                                        // `rest_refused` answers in the exit's failure shape.
                                        let ask = Ask {
                                            instrument: &instrument,
                                            buy,
                                            kind: ExitKind::Limit,
                                            units: i64::from(amount),
                                            rate,
                                        };
                                        let mut venue = ExitVenueSession::new(
                                            &session,
                                            &instrument,
                                            side,
                                            ExitKind::Limit,
                                        );
                                        let ours = |oid: &OrderVenueId| routes.placed_here(oid);
                                        rest_refused(
                                            &missed,
                                            &ask,
                                            &sessions.display(key),
                                            &ours,
                                            &mut venue,
                                        )
                                            .map(|(first, group)| {
                                                exit_reg = Some(group);
                                                first
                                            })
                                            .map_err(|(unknown, why, lookup)| {
                                                (leg_failure(unknown, &why), why, lookup)
                                            })
                                    }
                                    (result, bound) => result
                                        .map(|done| {
                                            if let Some(why) = &done.stopped {
                                                tracing::warn!(
                                                    venue = "fxcm",
                                                    order_client_id = %sessions.display(key),
                                                    reason = %why,
                                                    "fxcm close: only part of the close was sent; the order ends \
                                                     cancelled after the fills of the legs that were"
                                                );
                                            }
                                            let track = CloseTracker::new(done.units, done.stopped)
                                                .with_legs(done.legs);
                                            let track = match bound {
                                                Some(rate) => track.resting_at(close::LimitRest {
                                                    instrument: instrument.clone(),
                                                    buy,
                                                    rate,
                                                }),
                                                None => track,
                                            };
                                            close_reg = Some((done.more_ids, track));
                                            done.first
                                        })
                                        .map_err(|(unknown, why)| {
                                            (leg_failure(unknown, &why), Box::new(why), None)
                                        }),
                                }
                            }
                            Route::Place => {
                                let placement = if is_market(&req.order_type) {
                                    session.place_market(&instrument, side, lots, amount)
                                } else if let Some(px) = req.price {
                                    session.place_limit_at(&instrument, side, px, lots, amount)
                                } else {
                                    session.place_limit_entry(
                                        &instrument,
                                        side,
                                        RESTING_PIPS,
                                        lots,
                                        amount,
                                    )
                                };
                                // The first is what the failure was (`OutcomeUnknown`: SENT, see below); the
                                // third is what a later `confirm` needs to find the order, when the shim handed
                                // it back.
                                placement.map_err(|e| {
                                    let refusal = e.refusal();
                                    let why = Box::new(e.refused());
                                    (refusal, why, e.into_lookup())
                                })
                            }
                        }
                    }
                };
                // The reason the instrument could not be subscribed rides on the refusal of an order the venue then
                // refuses (an unknown outcome or a shim too old to ask let the order go to the venue).
                let outcome = with_subscription_note(not_ensured.as_ref(), outcome);
                let evs = match &outcome {
                    Ok(p) => map_placement(key, req.timestamp, Ok(p.order_id.as_str())),
                    // ⚠ SENT, outcome UNKNOWN (no answer, or no order id, and the shim's Orders
                    // lookup found nothing either): NO terminal event. The order may rest on the
                    // venue, and an `OrderRejected` would leave a live order the book does not
                    // know. It stays Submitted for the stuck-order watchdog; reconcile reports it
                    // if it rests.
                    Err((RefusalOrderId::OutcomeUnknown, reason, lookup)) => {
                        // Only a placement the shim handed a RequestID for can be looked up again.
                        let next = if lookup.is_some() {
                            "the watchdog's confirm will look the order up again"
                        } else {
                            "the shim returned no RequestID, so confirm CANNOT look it up: it is \
                             left to reconcile and the watchdog's last resort"
                        };
                        tracing::warn!(
                            venue = "fxcm",
                            order_client_id = %sessions.display(key),
                            reason = %reason,
                            "fxcm placement outcome UNKNOWN: no terminal event emitted; {next}"
                        );
                        Vec::new()
                    }
                    Err((refusal, why, _)) => {
                        map_placement(key, req.timestamp, Err((&**why, *refusal)))
                    }
                };
                let mut echo = None;
                match outcome {
                    Ok(p) => {
                        // Route a LATER async fill for this venue order back to its order.
                        routes.insert(p.order_id.clone(), key);
                        // A close (a Close Limit included) rests nothing, so it has no resting rate to echo.
                        let closing = close_reg.is_some();
                        // A close that sent several legs: every leg's fill routes to the same order.
                        if let Some((more_ids, track)) = close_reg.take() {
                            register_close(&mut routes, &mut closes, key, more_ids, track);
                        }
                        // An exit that covers several trades: every leg's fill, removal and echo routes to the same order.
                        if let Some(group) = exit_reg.take() {
                            for leg in group.legs().iter().skip(1) {
                                routes.insert(leg.order_id.clone(), key);
                            }
                            exits.insert(key, group);
                        }
                        if !is_market(&req.order_type) && !closing {
                            echo = Some((p.order_id.clone(), p.account_id.clone(), p.rate));
                        }
                        placed.insert(key, p);
                    }
                    // Remember what was sent, for `confirm`.
                    Err((RefusalOrderId::OutcomeUnknown, _, Some(lookup))) => {
                        unknown
                            .insert_key(key, UnknownPlacement { lookup, timestamp: req.timestamp });
                    }
                    Err(_) => {}
                }
                evs.into_iter().for_each(send);
                // AFTER the accept is out, so the venue read (a refresh round trip) never delays it.
                if let Some((order_id, account_id, sent)) = echo {
                    echo_venue_rate(
                        &session,
                        "place",
                        &sessions.display(key),
                        order_id.as_str(),
                        &account_id,
                        req.price.or(req.trigger_price).unwrap_or(sent),
                        sent,
                    );
                }
            }
            Ok(ExecutionClientActorCommand::Cancel { key: keyed, .. }) => {
                let key = keyed.key;
                // A panic inside leaves the cancel of unknown outcome (`sending`), answered by the dead exec thread.
                let what = || Sending::Cancels(vec![key]);
                let evs = if exits.contains_key(key) {
                    // An exit (of one trade or several): every leg goes, and the events say what holds.
                    let done = sending(what(), || {
                        exits.get_mut(key).map(|group| {
                            let mut venue = ExitVenueSession::of(&session, group);
                            cancel_exit(group, &mut routes, key, &mut venue)
                        })
                    });
                    match done {
                        Some((evs, gone)) => {
                            if gone {
                                exits.remove(key);
                                placed.remove(key);
                            }
                            evs
                        }
                        None => Vec::new(),
                    }
                } else {
                    vec![sending(what(), || {
                        cancel_resting(&mut placed, &mut routes, &unbuilt, key, |p| {
                            session.delete_order(p.order_id.as_str(), &p.account_id, &p.offer_id)
                        })
                    })]
                };
                for event in evs {
                    let _ = events.blocking_send(event);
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
            Ok(ExecutionClientActorCommand::Modify { order, new_qty, new_price, .. }) => {
                let key = order.order_client_id;
                // A new size and rate go on the order's lent grid, as its placement's did; with none the order keeps its terms.
                let (new_qty, new_price) = match grids
                    .modified_on_grid(&order, new_qty, new_price, None)
                {
                    Ok((qty, price, _)) => (qty, price),
                    Err(why) => {
                        let why = RefusalFxcmOrder::Shared { why };
                        let refused = Err((&why, RefusalOrderId::NotSent));
                        let event = map_modify(key, None, modify_answer_time(None), 0.0, refused);
                        let _ = events.blocking_send(event);
                        continue;
                    }
                };
                // A panic inside leaves the modify of unknown outcome (`sending`), answered by the dead exec thread.
                let what = || Sending::Modify(key);
                // The ids of a modify the venue ACCEPTED, for the echo that follows the event.
                let mut echo = None;
                let evs = if exits.contains_key(key) {
                    // An exit (of one trade or several): its rate and its SIZE (whole trades' exits added or removed),
                    // told as what holds and what was refused ([`modify_exit`]).
                    sending(what(), || {
                        exits.get_mut(key).map(|group| {
                            let mut venue = ExitVenueSession::of(&session, group);
                            modify_exit(group, &mut routes, &order, new_qty, new_price, &mut venue)
                        })
                    })
                    .unwrap_or_default()
                } else {
                    // Price-only modify of a resting entry (`EditOrder`, `forex_connect_edit_order`). EVERY outcome is
                    // one explicit event: `OrderModified` on success, else the NON-terminal
                    // `OrderModifyRejected` (the resting order keeps its terms) — a size change, an order
                    // this process did not place, an off-grid rate, a shim that predates ABI 2, and the
                    // venue's own refusal all included. Every answer is stamped when it is made, the venue's after
                    // its reply (`vike_bridge_core::rest::modify_answer_time`: the session states no time).
                    vec![match plan_modify(order.qty, new_qty, new_price) {
                        Err((why, refusal)) => map_modify(
                            key,
                            None,
                            modify_answer_time(None),
                            0.0,
                            Err((&why, refusal)),
                        ),
                        Ok(rate) => match placed.get(key) {
                            None => {
                                let why = nothing_to_act_on(&unbuilt, key, &sessions);
                                map_modify(
                                    key,
                                    None,
                                    modify_answer_time(None),
                                    rate,
                                    Err((&why, RefusalOrderId::NotSent)),
                                )
                            }
                            Some(p) => {
                                let res = sending(what(), || {
                                    crate::instrument::names::wire_name(&order.symbol)
                                        .map_err(|why| (why, RefusalOrderId::NotSent))
                                        .and_then(|instrument| {
                                            edit_resting(
                                                &session,
                                                p.order_id.as_str(),
                                                &p.account_id,
                                                &instrument,
                                                rate,
                                            )
                                        })
                                });
                                if res.is_ok() {
                                    echo = Some((p.order_id.clone(), p.account_id.clone(), rate));
                                }
                                // The event carries the rate that was REQUESTED: the venue accepted the
                                // EditOrder, and a read-back (which can take its whole refresh timeout)
                                // must not delay it. The echo below only logs.
                                map_modify(
                                    key,
                                    Some(&p.order_id),
                                    modify_answer_time(None),
                                    rate,
                                    res.as_ref()
                                        .map(|_| ())
                                        .map_err(|(why, refusal)| (why, *refusal)),
                                )
                            }
                        },
                    }]
                };
                for event in evs {
                    let _ = events.blocking_send(event);
                }
                // AFTER the event is out, as for a placement: info, and WARN past half a tick.
                if let Some((order_id, account_id, rate)) = echo {
                    echo_venue_rate(
                        &session,
                        "modify",
                        &sessions.display(key),
                        order_id.as_str(),
                        &account_id,
                        rate,
                        rate,
                    );
                }
            }
            Ok(ExecutionClientActorCommand::Shutdown) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // Answer the watchdog's `confirm`s, here because this thread owns the session. The loop wakes
        // at least every EVENT_POLL, so a confirm waits at most that long behind an idle thread.
        serve_confirms(
            &confirms,
            CONFIRM_DRAIN_BUDGET,
            &mut unknown,
            &mut placed,
            &mut routes,
            |l| session.find_order(l).map_err(|e| e.to_string()),
            |event| {
                let _ = events.blocking_send(event);
            },
        );
        // Drain any async order events the shim queued (fills/terminals). No-op on an empty queue.
        drain_events(
            &session,
            &mut routes,
            &mut placed,
            &mut closes,
            &mut exits,
            &mut opens,
            &mut rollover,
            &events,
            &mut gaps,
        );
    }
    // `session` drops here → forex_connect_logout
}

#[path = "execution_tests.rs"]
#[cfg(test)]
pub(crate) mod execution_tests;

#[path = "execution_property_tests.rs"]
#[cfg(test)]
mod execution_property_tests;

#[path = "execution_commission_tests.rs"]
#[cfg(test)]
mod execution_commission_tests;

#[path = "execution_rollover_tests.rs"]
#[cfg(test)]
mod execution_rollover_tests;

#[path = "order_id_goldens_tests.rs"]
#[cfg(test)]
mod order_id_goldens;
