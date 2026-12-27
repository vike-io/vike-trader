//! The REAL socket backend: `IbkrTransportSocket` wraps the blocking `ibapi` client
//! (`ibapi::client::blocking::Client`, the registry crate `ibapi`, `=`-pinned in the root manifest, sync-only) and
//! implements the `IbkrTransport` seam. Thin glue ONLY — every order-correctness decision lives
//! in the pure modules (`event_mapper`/`order`/`contract`/`id_registry`); this file just marshals
//! vike types ⇄ ibapi types and pumps ibapi's global order-update stream onto an internal channel
//! that the exec loop drains via `next_recv`.
//!
//! The ibapi client is reached through the small [`IbkrApiSession`] seam (the real one is
//! [`IbkrApiSessionClient`]), so the connect sequence ([`IbkrTransportSocket::start_watched`]), the pump and the snapshot
//! bookkeeping are exercised by unit tests over a double: the production call site and the seed it
//! queues are tested, not a copy of them. What no test can reach is ibapi itself and the gateway behind it:
//! the runtime validation is the paper smoke against a live IB Gateway
//! (`docs/ops/ibkr-socket-gateway.md` is the bring-up).
//!
//! ⚠ That smoke has now RUN, on the CI box 2026-08-19, against a real IB Gateway — submit → accept →
//! cancel on the paper account, with the order client id intact on both terminal events. Until then this file
//! had been compiled and reviewed but never spoken to a gateway, so every mapping decision below
//! was an argument from `ibapi`'s published source rather than an observation. ⚠ **The connect-time
//! learning below (`reqAllOpenOrders` + `reqExecutions` + their end markers) has NOT yet run against
//! a real gateway**; the ibapi behaviour it relies on was read from the 4.2.0 source and re-read on every bump since,
//! 6.2.0 last (see "What ibapi does"), and the first attended run is the IBKR rollout step.
//!
//! ## Mapping decisions (verified against `ibapi`'s source, 4.2.0 through 6.2.0, not the research notes)
//! - Placement uses `Client::submit_order` (fire-and-forget) + a single global
//!   `Client::order_update_stream()` as the event pump — the ibapi-documented pairing. The stream
//!   yields `OrderUpdate::{OrderStatus, ExecutionData, CommissionAndFeesReport, OpenOrder, OrderBound}` for
//!   ALL of this client's orders, which we translate into `IbkrInbound`.
//! - ibapi's `OrderStatus` has NO `orderRef` field, so status inbound resolves by numeric `order_id`
//!   (the exec loop binds `order_id → order_client_id` at submit; dual resolution still covers exec/commission,
//!   which DO carry `order_ref`).
//! - A subscription `Notice` → `IbkrInbound::Error{code, order_id, msg}` ([`polled_notice`]): `order_id` is the
//!   notice's `request_id` (since 5.2.0 ibapi copies only ORDER-bound notices onto this stream, by the id's range, so
//!   it names the order; 0 when absent, as 4.2.0's always was), `msg` is IB's own `[code] text`. The mapper drops advisories via
//!   `classify_code`; an order-rejection-class code ends the order it names, and an id-less one is attributed
//!   to the sole still-unacked order so nothing vanishes (see `EventMapper::on_error` — routing lives in the
//!   pure module, not here). A terminal subscription `Err` (connection
//!   reset/shutdown) → `IbkrInbound::StreamDead` and stops the pump — this backend has NO
//!   auto-reconnect, and the variant says so.
//! - Fill `ts` is stamped at receive time in epoch-millis (vike's `FillEvent.ts` unit, matching the
//!   crypto bridges). ibapi surfaces the exchange fill time only as a preformatted `String`
//!   (`Execution.time`); parsing it to epoch-millis needs the account timezone and is deferred to
//!   the live smoke (STILL deferred: the smoke rests a limit far from the market, so no `Execution`
//!   was ever observed). The forex `symbol` echo (`SYMBOL.EXCHANGE.CURRENCY` rebuilt from
//!   `ed.contract.{symbol,exchange,currency}`) is likewise unobserved for a `CASH` pair, and is NOT what a fill
//!   carries: the exec loop stamps the symbol the order was submitted under (`EventMapper::fill_symbol`), because the engine
//!   drops a fill whose symbol it does not mount in silence.
//!
//! ## Connect-time learning (what a REBUILT connection asks, and why it is bounded)
//! IB replays nothing on its own, so a fresh connection's order client id⇄orderId map is empty: it could neither
//! cancel an order that rested across the outage nor follow its fills. [`socket_connect_seed`] therefore
//! ends with `Connected`, on which the exec loop asks for the open orders; when the venue says that
//! snapshot ended it asks for the day's executions; when those ended the connection announces itself
//! learned (`ExecLink{up: true}`, `execution::run_execution`'s `deliver`). Three properties are this file's:
//! - **Non-blocking.** `Client::all_open_orders` and `Client::executions` WRITE the request and return
//!   (4.2.0 through 6.2.0: `send_shared_request` / `send_request`, neither waits for a reply), so the exec
//!   thread, which also services Shutdown and the readiness gate, is never stalled. The *end* of each request
//!   arrives only on the per-request subscription, which a short-lived thread (`ibkr-snapshot`) reads, bounded by
//!   [`SNAPSHOT_DEADLINE`]. The open-order rows arrive on the global stream; the execution rows (6.2.0: on the
//!   request's subscription alone) are read by that same thread and sent onto the inbound channel as it reads them
//!   ([`session::reply_read`]), so they too are queued before the end.
//! - **Ordered.** That end marker travels a different queue than the global stream's rows, so it is released into
//!   the inbound channel only by the pump, and only when the pump has drained the stream (a poll that found
//!   it empty): every row the venue sent before the end is on the channel before the marker.
//! - **Bounded in failure.** A request that errors, whose subscription ends in an error, or that does not
//!   end in time yields `SnapshotEnd { complete: false }`; the connection is then NOT announced as
//!   learned and the host keeps whatever hold it has (the gatewayhub holds the session).
//!
//! ## What ibapi does (read from the registry source, 4.2.0 first, re-read on each bump, 6.2.0 last; not from docs.rs)
//! - `process_orders` (`order_routing_strategy`) copies this client's `OpenOrder`, `OrderStatus`, live
//!   `ExecutionData` and a live fill's first commission report onto the global `order_update_stream` FIRST
//!   (`send_order_update`), then to the order or request channel, so open-order rows land in the pump whether or
//!   not their subscription is read.
//! - An `executions` REPLY row (its request id names the request) and its commission report go to that request
//!   ALONE since 6.0 (`ByRequestId`): a reply is a snapshot, and the live fill reached the stream when it happened.
//!   [`session::reply_read`] therefore forwards each row to the inbound channel itself.
//! - Since 5.2.0 a frame naming another client id (`is_foreign`, a decoded `clientId` that is not ours, 0 included)
//!   goes only to the request that asked, so the pump never sees it. A frame with no `clientId` still counts as ours.
//!   `translate` keeps its filter: it is what decides for a frame the library took as ours.
//! - `Orders`/`Executions` send no cancel frame when dropped; `OpenOrderEnd` / `ExecutionDataEnd` are their
//!   `END_MESSAGES`, after which `Subscription::next_timeout` reports `None` at once — indistinguishable from a
//!   timeout except by the time it took, which [`wait_for_end`] uses.
//! - A subscription dropped before its `ExecutionDataEnd` arrives makes that frame unroutable
//!   (a `warn!` in ibapi, nothing else): the waiter therefore keeps the subscription until the end.
//! - **A write that FAILED put no whole frame on the wire** (owner ruling F-5; read in 5.7.0's `transport/sync.rs`
//!   and `connection/sync.rs`, 2026-11-24, re-read in 6.2.0's), so a failed `submit_order`, modify or `cancel_order` is NOT SENT
//!   (decision 0303) and its synthesized answer stands. Every refusal before the socket (`verify_order`, the encode,
//!   the session gate a reconnect holds, `ensure_connected`) writes nothing. The write itself is ONE `write_all` of the
//!   length-prefixed packet (`Connection::write_raw`) under `TcpSocket`'s writer lock, which a reconnect also takes, so
//!   no frame straddles two connections; it is never written again after a failure; and the `TcpStream` blocks with no
//!   send timeout (only `set_read_timeout`), so a send fails only once the connection is broken and carries no byte
//!   more. TWS acts on a whole frame only, and holds a cut one at most. Re-read these on each ibapi bump.
//!
//! ## ⚠ The fill is STILL unobserved — and what it would take
//! 1. **The account is exclusive, and handing it back is the expensive half.** Starting IB Gateway
//!    EVICTS the Client Portal Gateway session the CI box normally holds — one account, one claimant,
//!    across both products (`docs/ops/ibkr-socket-gateway.md`).
//! 2. **An open session.** A marketable order fills only while the venue trades; `CASH`/IDEALPRO forex
//!    has the widest window.
//! 3. **A marketable order and a flatten.** One unit through the touch, then the opposite side.
//!
//! ⚠ The cpapi backend cannot stand in for this. Its fill path was measured DEAD on 2026-08-23 (its
//! WS `sor` topic answers nothing — `transport/cpapi/mod.rs`'s module doc), so a fill produced there
//! would emit no event at all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ibapi::client::blocking::{Client, NoticeStream, Subscription};
use ibapi::contracts::{Contract, Currency, Exchange, Expiry, OptionRight, SecurityType, Symbol};
use ibapi::notices::Notice;
use ibapi::orders::conditions::{PriceCondition, TriggerMethod};
use ibapi::orders::{
    Action, ExecutionFilter, ExecutionSide, Executions, Order, OrderCondition, OrderType,
    OrderUpdate, TimeInForce as IbTif,
};
use ibapi::subscriptions::SubscriptionItem;
use vike_bridge_core::venue_link::VenueLink;
use vike_marketdata::OptionKind;

use super::gateway_gate::{SettleCount, Settling, gate_for};
use super::link_watch::{Notices, Watch, WatchTimes, Watching, notice_code};
use super::{
    IbkrInbound, IbkrTransport, ModifyOutcome, OwnOrders, SnapshotRequest, socket_connect_seed,
};
use crate::config::IbkrConfig;
use crate::execution::event_mapper::{
    IbkrCommissionReport, IbkrExecutionDetails, IbkrOpenOrder, IbkrOrderStatus,
};
use crate::execution::order::{IbkrOrderSpec, IbkrSide, IbkrTif};
use crate::instrument::contract::{IbkrContract, SecType};
use crate::refusals::RefusalIbkrOrder;
use crate::transport::error_codes::IbkrError;

mod pump;
mod seam;
mod session;

/// How long a snapshot request (`reqAllOpenOrders`, `reqExecutions`) may take to end before it is
/// reported as NOT complete. Generous: the day's executions of a busy account are a few hundred rows.
pub(crate) const SNAPSHOT_DEADLINE: Duration = Duration::from_secs(10);

/// How long ONE network step of an adapter OPEN (the exec connect, the reconcile connect, the grid
/// pre-fetch) may take before the open gives up on it. `ibapi`'s `Client::connect` dials with no timeout
/// and its handshake / `next_valid_order_id` / `contract_details` wait with none either, so a gateway that
/// accepts the socket but has lost its link to IBKR's servers (2026-10-17: errors 2110/2103) would hold the
/// open, and the tradehub's serial lease boot behind it, for ever. Above [`SNAPSHOT_DEADLINE`] and the
/// reconcile `READ_DEADLINE` (10 s each), so a slow answer the gateway does give still wins.
pub(crate) const OPEN_DEADLINE: Duration = Duration::from_secs(15);

/// How long a close that waited may hold the exec thread on its position read ([`IbkrTransport::held_position`]). The
/// answer comes from the gateway's memory, and a cancel may be queued behind it.
const HELD_READ_WAIT: Duration = Duration::from_secs(5);

/// How long one `contract_details` read may hold the exec thread (it has no timeout of its own): the contract id of a
/// trailing order's price condition ([`IbkrTransportSocket::activation_condition`]) and the lot of an iceberg
/// ([`IbkrTransportSocket::lot_refusal`]).
const DETAILS_READ_WAIT: Duration = Duration::from_secs(5);

/// Run one blocking `ibapi` open step on a throwaway thread and stop waiting for it after `within`:
/// `IbkrError::Connect` naming `what` when the deadline wins. The thread is ABANDONED, not joined (the
/// blocking wait is what is being escaped): it finishes whenever `ibapi` lets go, and whatever it built
/// (a connected client) is dropped there, which frees the gateway's client id. Same pattern as
/// `crates/vike-transport/src/dial.rs`'s `call_with_deadline`.
///
/// `settle` is the gateway's count of threads still settling (`GatewayGate::dial` passes it): the abandoned
/// thread is counted until it returns, and the next dial on that gateway waits for it, so a client id the
/// abandoned open still holds is not asked for a second time.
pub(crate) fn bounded<T: Send + 'static>(
    what: &str,
    within: Duration,
    settle: Option<&SettleCount>,
    f: impl FnOnce() -> Result<T, IbkrError> + Send + 'static,
) -> Result<T, IbkrError> {
    bounded_yielding(what, within, settle, || false, f)
}

/// How often [`bounded_yielding`] looks at its `yield_now` between waits for the open.
const YIELD_POLL: Duration = Duration::from_millis(25);

/// [`bounded`] that also stops waiting, at once, when `yield_now` answers `true` (polled every [`YIELD_POLL`]): the
/// DATA lane's dial gives the gateway's turn back to an order-lane connect that arrived while it waited. The open
/// thread is abandoned like a timeout's, and the error names the yield.
pub(crate) fn bounded_yielding<T: Send + 'static>(
    what: &str,
    within: Duration,
    settle: Option<&SettleCount>,
    mut yield_now: impl FnMut() -> bool,
    f: impl FnOnce() -> Result<T, IbkrError> + Send + 'static,
) -> Result<T, IbkrError> {
    // one-shot: at most 1 message (the closure's result).
    let (tx, rx) = mpsc::channel();
    let hold = settle.map(Settling::hold);
    thread::Builder::new()
        .name("ibkr-open".into())
        .spawn(move || {
            let _hold = hold;
            // Receiver gone = the open gave up; the late result is dropped here.
            let _ = tx.send(f());
        })
        .map_err(|e| IbkrError::Connect(format!("{what}: could not start its thread: {e}")))?;
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(YIELD_POLL)) {
            Ok(done) => return done,
            Err(mpsc::RecvTimeoutError::Timeout) if left > YIELD_POLL => {
                if yield_now() {
                    return Err(IbkrError::Connect(format!(
                        "{what} gave way to an order-lane connect on this gateway and was abandoned"
                    )));
                }
            }
            // The deadline, or the open thread ended without a result (a panic): the same answer.
            Err(_) => {
                return Err(IbkrError::Connect(format!(
                    "{what} did not answer within {} ms (the gateway took the connection but never \
                     completed it: its link to IBKR's servers may be down)",
                    within.as_millis()
                )));
            }
        }
    }
}

/// One poll of the order-update stream.
pub(crate) enum Polled {
    Update(Box<OrderUpdate>),
    /// A TWS notice bound to the stream: the order it names (0 = none), and IB's words.
    Notice {
        code: i32,
        order_id: i32,
        message: String,
    },
    /// A terminal transport error (connection reset / shutdown).
    Failed(String),
    /// The stream ended cleanly.
    Closed,
    /// Nothing arrived within the poll: the stream is drained at this instant.
    Idle,
}

/// The order-update stream, as the pump reads it.
pub(crate) trait Updates: Send {
    /// Block up to `within` (at least a few milliseconds: see [`IbkrApiSessionClient`]).
    fn poll(&mut self, within: Duration) -> Polled;
}

/// One snapshot request in flight (the per-request subscription of `all_open_orders` /
/// `executions`).
pub(crate) trait SnapshotHandle: Send {
    /// Wait up to `within` for the venue to end the request: `true` = it did, `false` = it failed or
    /// did not end in time.
    fn wait(self: Box<Self>, within: Duration) -> bool;
}

/// What the socket backend needs of an IB API session. The real one is [`IbkrApiSessionClient`]; the unit
/// tests' double scripts the same calls.
pub(crate) trait IbkrApiSession: Send + Sync {
    /// The next id the library itself would allocate (the fallback when IB's is unreadable).
    fn local_next_order_id(&self) -> i32;
    /// IB's `nextValidId` (a request to the server).
    fn next_valid_order_id(&self) -> Result<i32, String>;
    fn submit_order(&self, order_id: i32, contract: &Contract, order: &Order)
    -> Result<(), String>;
    fn cancel_order(&self, order_id: i32) -> Result<(), String>;
    /// `reqAllOpenOrders`: writes the request and returns at once.
    fn all_open_orders(&self) -> Result<Box<dyn SnapshotHandle>, String>;
    /// `reqExecutions` for one client id: writes the request and returns at once. Every row of the reply is handed to
    /// `rows` while the handle is waited on (ibapi 6 delivers a reply to its request alone: [`session::reply_read`]).
    fn executions(
        &self,
        client_id: i32,
        rows: Box<dyn FnMut(OrderUpdate) + Send>,
    ) -> Result<Box<dyn SnapshotHandle>, String>;
    /// The ONE global order-update stream.
    fn order_updates(&self) -> Result<Box<dyn Updates>, String>;
    /// The client's global notices (connectivity, farm status), bound before the connect so the handshake burst
    /// is in them; taken once. **Default `None`**: a session without them is not watched for its link.
    fn notices(&self) -> Option<Box<dyn Notices>> {
        None
    }
    /// Whether the client is connected to the gateway (`ibapi` reconnects by itself and is not while it does).
    fn connected(&self) -> bool {
        true
    }
    /// Close the client now: the gateway frees its client id and `ibapi` stops reconnecting a zombie that would
    /// take the id back. Idempotent. **Default no-op.**
    fn close(&self) {}
    /// What `account` holds of `contract` now, net and signed ([`IbkrTransport::held_position`]). **Default: an error.**
    fn held_position(&self, contract: &Contract, account: &str) -> Result<f64, String> {
        let _ = (contract, account);
        Err("this session cannot read a position".to_string())
    }
    /// The ONE contract id `contract_details` names for `contract` (a price condition names it). **Default: an error.**
    fn contract_id(&self, contract: &Contract) -> Result<i32, String> {
        let _ = contract;
        Err("this session cannot look a contract id up".to_string())
    }
    /// The lot `contract_details` states for `contract` ([`lot_of`]), `None` when it states none. **Default: an error.**
    fn lot_size(&self, contract: &Contract) -> Result<Option<f64>, String> {
        let _ = contract;
        Err("this session cannot look a lot size up".to_string())
    }
}

/// The lot an iceberg's display must be a multiple of: IB's `suggestedSizeIncrement` (`ContractDetails`), when every row
/// of the details names the same positive one (a stock on SMART answers one row), else none. It is the ROUND LOT, not the
/// order's size step (`minSize`/`sizeIncrement`, 1 share on a US stock): Regulation NMS Rule 600(b)(93) sets a US stock's
/// round lot by its average closing price since 2025-11-03 (100 shares up to $250, 40 up to $1,000, 10 up to $10,000, 1
/// above; reassigned each May and November), and the field moved from the 100 of ibapi 5.2.0's own US-stock fixture to the
/// 40 IB answered for AAPL on paper 2026-11-09. Exchanges take a reserve order's displayed size in round lots. That IB's
/// `[201] Display size should be a multiple of lot size` means this lot is MEASURED (`tests/ibkr_smokes/ibkr_iceberg_lot_smoke.rs`,
/// paper 2026-11-10): AAPL display 40 accepted, 1 and 100 refused by IB with that `[201]`.
fn lot_of(rows: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let mut agreed = None;
    for lot in rows {
        let lot = lot.filter(|l| l.is_finite() && *l > 0.0)?;
        if agreed.is_some_and(|a| a != lot) {
            return None;
        }
        agreed = Some(lot);
    }
    agreed
}

/// The end markers of finished snapshot requests, waiting for the pump to release them in order.
#[derive(Default)]
struct Markers(Mutex<Vec<(SnapshotRequest, bool)>>);

impl Markers {
    fn push(&self, snapshot: SnapshotRequest, complete: bool) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push((snapshot, complete));
    }

    fn take(&self) -> Vec<(SnapshotRequest, bool)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn pending(&self) -> bool {
        !self.0.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
    }
}

/// The live socket-backed transport. Owns the session (for place/cancel/the snapshot requests) and the
/// receiving end of the pump channel (for `next_recv`); a background thread owns the order-update
/// stream and translates each item onto `tx`.
pub struct IbkrTransportSocket {
    session: Arc<dyn IbkrApiSession>,
    /// The API client id this connection places orders under: the filter applied to the execution
    /// replay (`request_executions`) and half of [`IbkrTransport::ownership`].
    client_id: i32,
    /// The account every order is placed in (`build_order`): [`Self::account`].
    account: String,
    /// `config.extended_hours` (`venue.ibkr.<tier>.extended_hours`): see [`Self::order_for`]. OFF unless
    /// [`Self::with_extended_hours`] set it, which is what keeps every other door of this type as it was.
    extended_hours: bool,
    /// A clone of the pump channel's sender, used ONLY to synthesize an order-rejection inbound when
    /// `submit_order` fails synchronously (so a rejected intent never silently vanishes).
    tx: Sender<IbkrInbound>,
    inbound: mpsc::Receiver<IbkrInbound>,
    markers: Arc<Markers>,
    /// How long a snapshot request may take to end ([`SNAPSHOT_DEADLINE`]; a test shortens it).
    snapshot_deadline: Duration,
    /// How long the exec thread waits for a position read ([`HELD_READ_WAIT`]; a test shortens it).
    held_read_wait: Duration,
    /// The position read still out, abandoned at [`Self::held_read_wait`]: [`IbkrTransport::held_position`] asks no second.
    held_read_out: SettleCount,
    /// Set when the transport is dropped; the pump checks it every poll and then ends, which drops its
    /// order-update stream and with it the last hold on the ibapi client (see `Drop` below).
    stop: Arc<AtomicBool>,
    /// The gateway's settling count, when watched: the drop takes a hold on it at once and hands it to the pump,
    /// which lets go after closing the client, so a dial never starts inside the up-to-[`IDLE_POLL`] window
    /// between the drop and the close (the old client id is still held then).
    settle: Option<SettleCount>,
    closing: Closing,
    /// The link watchdog's word on the server link ([`IbkrTransport::server_link_broken`]), when watched.
    server_down: Option<Arc<AtomicBool>>,
}

/// The settling hold a dropped transport hands its pump (see [`IbkrTransportSocket::settle`]). `Done` is the pump
/// saying it has already ended, so a drop after that holds nothing (a hold nobody would release).
#[derive(Default)]
enum ClosingState {
    #[default]
    Running,
    /// Held for its DROP only (the count goes down when the state is replaced).
    Holding(#[expect(dead_code)] Settling),
    Done,
}

type Closing = Arc<Mutex<ClosingState>>;

/// ⚠ The pump owns the order-update `Subscription`, which holds an `Arc` of ibapi's message bus. ibapi's
/// `Client::drop` only half-closes the socket and does not wake that stream, so a pump that waits for its
/// receiver to fail (it only notices on a send, and an idle stream sends nothing) keeps the bus, and so the
/// TCP connection and the gateway's client id, alive after the session was retired. Setting the flag lets
/// the pump end within one poll ([`IDLE_POLL`]) and release them.
impl Drop for IbkrTransportSocket {
    fn drop(&mut self) {
        // The hold first, then the flag: the pump cannot finish before the hold exists.
        if let Some(settle) = &self.settle {
            let mut state = self.closing.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(*state, ClosingState::Running) {
                *state = ClosingState::Holding(Settling::hold(settle));
            }
        }
        self.stop.store(true, Ordering::Release);
    }
}

impl IbkrTransportSocket {
    /// Connect the blocking ibapi client to the Gateway/TWS at `config.host:config.port` under
    /// `config.client_id`, seed the id/account signals, and spawn the order-update pump. Maps any ibapi
    /// connect/stream failure to `IbkrError::Connect` (→ `Unavailable` at the app root → the account does not run).
    /// `link`: the account's [`VenueLink`], which the link watch writes (`None`: nothing is reported).
    pub fn connect(
        config: &IbkrConfig,
        link: Option<VenueLink>,
    ) -> Result<IbkrTransportSocket, IbkrError> {
        Self::open(config, OPEN_DEADLINE, link)
    }

    /// [`Self::connect`] under a `within` bound ([`bounded`]), reporting to no link: the dial, the handshake and the
    /// next-valid-id read of [`Self::start_watched`] are all `ibapi` waits with no timeout of their own. The tests' door.
    #[cfg(test)]
    pub(crate) fn connect_within(
        config: &IbkrConfig,
        within: Duration,
    ) -> Result<IbkrTransportSocket, IbkrError> {
        Self::open(config, within, None)
    }

    fn open(
        config: &IbkrConfig,
        within: Duration,
        link: Option<VenueLink>,
    ) -> Result<IbkrTransportSocket, IbkrError> {
        // The MASTER client (id 0) is bound by TWS to every order made by hand, and a hand-typed `Order Ref`
        // on one passes the ownership test of this bridge: an exec account may not use it (review 18, R4).
        refuse_master_client(config.client_id)?;
        let config = config.clone();
        let gate = gate_for(&format!("{}:{}", config.host, config.port));
        // A gateway whose link to IBKR was lost is rebuilt on a spaced schedule: a refused attempt dials nothing.
        gate.permit_execution()?;
        let watching = Watching { gate: Arc::clone(&gate), times: WatchTimes::PRODUCTION, link };
        let (opened, timed_out) = gate.dial("exec connect", within, move || {
            let addr = format!("{}:{}", config.host, config.port);
            let (client, notices) = Client::builder()
                .address(addr.clone())
                .client_id(config.client_id)
                .connect_with_notice_stream()
                .map_err(|e| {
                    IbkrError::Connect(format!("{addr} (client_id={}): {e}", config.client_id))
                })?;
            // The login named its accounts at the handshake: a stored `ACCOUNT` must be one of them,
            // and an account that stores none trades the login's one (refused: the client drops here).
            let account = crate::config::account_from_gateway(
                &config.account,
                client.handshake_managed_accounts(),
            )
            .map_err(|why| IbkrError::Unsupported(why.to_string()))?;
            Self::start_watched(
                Arc::new(IbkrApiSessionClient::new(client, notices)),
                config.client_id,
                &account,
                Some(watching),
            )
            .map(|transport| transport.with_extended_hours(config.extended_hours))
        });
        if opened.is_err() {
            gate.execution_failed(timed_out);
        }
        opened
    }

    /// [`Self::start_watched`] with no link watchdog: the unit tests' door (a double has no notices).
    #[cfg(test)]
    pub(crate) fn start(
        session: Arc<dyn IbkrApiSession>,
        client_id: i32,
        account: &str,
    ) -> Result<IbkrTransportSocket, IbkrError> {
        Self::start_watched(session, client_id, account, None)
    }

    /// Everything `connect` does once the session exists. Separate so the unit tests drive THE
    /// production sequence (the seed, the stream, the pump) over a double. `watching` is the link watchdog
    /// the pump runs beside the stream (`link_watch`); `None` = unwatched.
    pub(crate) fn start_watched(
        session: Arc<dyn IbkrApiSession>,
        client_id: i32,
        account: &str,
        watching: Option<Watching>,
    ) -> Result<IbkrTransportSocket, IbkrError> {
        let (tx, rx) = mpsc::channel::<IbkrInbound>();

        // Seed the exec loop: IB's server-assigned next valid order id (the local floor if it is
        // unreadable), the account readiness (the blocking handshake has completed once the session
        // exists) and `Connected`, which makes the exec loop LEARN the venue. All three are folded by
        // the exec loop before it takes a command.
        let seed = session.next_valid_order_id().unwrap_or_else(|_| session.local_next_order_id());
        for inbound in socket_connect_seed(seed) {
            let _ = tx.send(inbound);
        }

        // The ONE global order-update stream = the event pump. Create it before any order so no
        // status/exec/commission is missed.
        let updates = session
            .order_updates()
            .map_err(|e| IbkrError::Connect(format!("order_update_stream: {e}")))?;

        let markers = Arc::new(Markers::default());
        let stop = Arc::new(AtomicBool::new(false));
        let settle = watching.as_ref().map(|w| Arc::clone(w.gate.settling()));
        let closing = Closing::default();
        let watch = watching.map(|w| Watch::new(w, session.notices(), Instant::now()));
        let server_down = watch.as_ref().map(Watch::server_link_flag);
        let pump = InboundReader {
            closing: Arc::clone(&closing),
            updates,
            tx: tx.clone(),
            markers: Arc::clone(&markers),
            own: OwnOrders { client_id, account: account.to_string() },
            stop: Arc::clone(&stop),
            session: Arc::clone(&session),
            watch,
            settle: settle.clone(),
        };
        thread::Builder::new()
            .name("ibkr-pump".into())
            .spawn(move || pump.run())
            .map_err(|e| IbkrError::Connect(format!("pump thread spawn: {e}")))?;

        Ok(IbkrTransportSocket {
            session,
            client_id,
            account: account.to_string(),
            extended_hours: false,
            tx,
            inbound: rx,
            markers,
            snapshot_deadline: SNAPSHOT_DEADLINE,
            held_read_wait: HELD_READ_WAIT,
            held_read_out: SettleCount::default(),
            stop,
            settle,
            closing,
            server_down,
        })
    }

    /// The account every order is placed in: the stored `ACCOUNT`, or the one the gateway's login named at
    /// the connect ([`crate::config::account_from_gateway`]).
    pub(crate) fn account(&self) -> &str {
        &self.account
    }

    /// This transport with the account's `extended_hours` switch applied ([`Self::order_for`]). Said once,
    /// loudly, when on: it changes which orders IBKR may fill outside the regular session.
    pub(crate) fn with_extended_hours(mut self, on: bool) -> Self {
        if on {
            tracing::warn!(
                account = %self.account,
                "ibkr: EXTENDED HOURS is ON for this account (`venue.ibkr.<tier>.extended_hours`): every \
                 US-stock LIMIT order is sent with outsideRth and includeOvernight, so it may fill \
                 pre-market, after-hours and in the overnight session, and a GTC one goes out as DAY (IBKR \
                 refuses GTC with includeOvernight: error 10052); an IOC or FOK one is flagged for the \
                 pre-market and after-hours only (outsideRth alone: IBKR refuses includeOvernight with \
                 them); market and stop orders are not flagged"
            );
        }
        self.extended_hours = on;
        self
    }

    /// The `ibapi` order `place_order` and `modify_order` both hand the session. **Only a LIMIT order on a
    /// STOCK is ever flagged `outside_rth` + `include_overnight`, and only when the account's switch is on**
    /// (of the kinds the node sends only a limit order is eligible outside the regular session, and the
    /// overnight session is US stocks and ETFs): a market, stop or stop-limit (`STP LMT`) order, and a forex
    /// or futures order, are built exactly as with the switch off. A limit-on-open (`LMT` with TIF `OPG`) is
    /// not flagged either: it takes part in the opening auction and nothing else, so no session flag means
    /// anything to it (and `extended_hours_flags` would send it `DAY`).
    /// The modify re-places the order under its own id, so it goes through here and keeps its flags.
    fn order_for(&self, spec: &IbkrOrderSpec, contract: &IbkrContract) -> Order {
        build_order(spec, &self.account, self.flagged(spec, contract))
    }

    /// Whether [`Self::order_for`] flags this order for extended hours.
    fn flagged(&self, spec: &IbkrOrderSpec, contract: &IbkrContract) -> bool {
        self.extended_hours
            && spec.order_type == "LMT"
            && spec.tif != IbkrTif::Opg
            && contract.sec_type == SecType::Stk
    }

    /// Why this order is not sent: a flagged one that goes out with `includeOvernight` (a GTC or DAY one,
    /// [`extended_hours_flags`]) carrying an attribute IB takes on no order it may route to its overnight venue.
    /// MEASURED on the paper gateway 2026-11-09 with the switch on, each ACCEPTED and then ended by IB with `[201] Order
    /// rejected - reason:<kind> orders not supported for this combination of exchange and security type`: an iceberg, an
    /// all-or-none, a sweep-to-fill, a discretionary and a good-after order. A `hidden` one was accepted (IB's row:
    /// `OVERNIGHT + DAY`) and stays sent. An IOC or FOK goes out with `outsideRth` alone and is not judged here.
    fn overnight_refusal(
        &self,
        spec: &IbkrOrderSpec,
        contract: &IbkrContract,
    ) -> Option<RefusalIbkrOrder> {
        if !(self.flagged(spec, contract) && extended_hours_flags(spec.tif).2) {
            return None;
        }
        let (_, what) = [
            (spec.display_size.is_some(), "an iceberg (`displaySize`)"),
            (spec.all_or_none, "an all-or-none order (`allOrNone`)"),
            (spec.sweep_to_fill, "a sweep-to-fill order (`sweepToFill`)"),
            (
                spec.discretionary_amt.is_some_and(|d| d != 0.0),
                "a discretionary amount (`discretionaryAmt`)",
            ),
            (spec.good_after_time.is_some(), "a time release (`goodAfterTime`)"),
        ]
        .into_iter()
        .find(|(asked, _)| *asked)?;
        Some(RefusalIbkrOrder::OvernightRefused { what: what.to_string() })
    }

    /// Why an iceberg is not sent: its display size is not a multiple of the contract's lot ([`lot_of`], one bounded
    /// `contract_details` on the exec thread). MEASURED on the paper gateway 2026-11-09: an AAPL iceberg with a display of 1
    /// was ACCEPTED and ended by IB with `[201] Order rejected - reason:Display size should be a multiple of lot size.`
    /// Refused, never rounded: the bridge's convention for a display size it cannot send as asked
    /// (`crate::execution::order::map_order_request` refuses a display that is not a whole number). A read that fails, or details
    /// that state no lot, send the order: IB judges the display then, and its refusal ends the order in its words.
    fn lot_refusal(&self, spec: &IbkrOrderSpec, contract: &Contract) -> Option<RefusalIbkrOrder> {
        let shown = spec.display_size?;
        let (session, asked) = (Arc::clone(&self.session), contract.clone());
        let read = bounded("the lot size of an iceberg", DETAILS_READ_WAIT, None, move || {
            session.lot_size(&asked).map_err(IbkrError::DataUnavailable)
        });
        let lot = match read {
            Ok(lot) => lot?,
            Err(e) => {
                tracing::warn!(
                    order_ref = %spec.order_ref,
                    error = %e,
                    "ibkr: the lot size of an iceberg could not be read; it is sent and IB judges its display"
                );
                return None;
            }
        };
        let lots = f64::from(shown) / lot;
        if (lots - lots.round()).abs() <= 1e-9 {
            return None;
        }
        Some(RefusalIbkrOrder::DisplayNotLotMultiple {
            shown,
            symbol: contract.symbol.to_string(),
            lot,
        })
    }

    /// The price condition a trailing order with an activation is held behind (`crate::execution::order`'s module doc): the
    /// contract's own id (read with one bounded `contract_details` when the name pins none), its exchange, the
    /// level, crossed UPWARD for a sell and DOWNWARD for a buy (vike's activation: a sell protects a long, so the
    /// price comes up to it), IB's default trigger method, the condition activating the order (ibapi's defaults:
    /// `conditions_cancel_order` false, `conditions_ignore_rth` false). `Err` is the order's rejection, in words.
    fn activation_condition(
        &self,
        level: f64,
        action: IbkrSide,
        contract: &Contract,
    ) -> Result<OrderCondition, RefusalIbkrOrder> {
        let contract_id = if contract.contract_id != 0 {
            contract.contract_id
        } else {
            let (session, asked) = (Arc::clone(&self.session), contract.clone());
            bounded("the contract id of a price condition", DETAILS_READ_WAIT, None, move || {
                session.contract_id(&asked).map_err(IbkrError::DataUnavailable)
            })
            .map_err(|e| RefusalIbkrOrder::ActivationNoContractId { words: e.to_string() })?
        };
        Ok(OrderCondition::Price(PriceCondition {
            contract_id,
            exchange: contract.exchange.as_str().to_string(),
            price: level,
            trigger_method: TriggerMethod::Default,
            is_more: action == IbkrSide::Sell,
            is_conjunction: true,
        }))
    }

    /// Read `handle` to its end on its own short-lived thread, and queue the answer for the pump to
    /// release behind the rows.
    fn await_end(&self, snapshot: SnapshotRequest, handle: Box<dyn SnapshotHandle>) {
        let markers = Arc::clone(&self.markers);
        let deadline = self.snapshot_deadline;
        let spawned = thread::Builder::new().name("ibkr-snapshot".into()).spawn({
            let markers = Arc::clone(&markers);
            move || {
                let complete = handle.wait(deadline);
                markers.push(snapshot, complete);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(?snapshot, error = %e, "ibkr: could not start the snapshot waiter");
            markers.push(snapshot, false);
        }
    }
}

/// The master client id (0) is refused for an exec account: see [`IbkrTransportSocket::connect`].
pub(crate) fn refuse_master_client(client_id: i32) -> Result<(), IbkrError> {
    if client_id == 0 {
        return Err(IbkrError::Connect(
            "client id 0 is TWS's master client (TWS binds every order made by hand to it): this \
             account's CLIENT_ID credential field is 0 - set it to 1 or more (leave it unset for the \
             default 1); DATA_CLIENT_ID and RECON_CLIENT_ID default to the next two ids and must stay \
             unique across every account on the gateway"
                .to_string(),
        ));
    }
    Ok(())
}

/// The background pump: drain the order-update stream, translating each item into an `IbkrInbound` on
/// `tx`, and release the end markers of finished snapshot requests behind the rows (an end marker is
/// released only by a poll that found the stream EMPTY). Exits when the stream ends, on a terminal
/// error (after signalling `StreamDead`), or when the receiver is dropped (transport gone) - which an
/// idle stream never shows, so `stop` (set by `IbkrTransportSocket`'s `Drop`) is checked every iteration.
struct InboundReader {
    updates: Box<dyn Updates>,
    tx: Sender<IbkrInbound>,
    markers: Arc<Markers>,
    own: OwnOrders,
    stop: Arc<AtomicBool>,
    /// Closed when the pump ends, whatever ended it: the gateway frees the client id now, and `ibapi` stops
    /// reconnecting a zombie that would take it back (the daemon rebuilds with a NEW client).
    session: Arc<dyn IbkrApiSession>,
    /// The link watchdog (`link_watch`), when this transport is watched.
    watch: Option<Watch>,
    /// The gateway's settling count: a pump that is closing its client holds it, and the next dial waits.
    settle: Option<SettleCount>,
    /// The hold a dropped transport took for this pump (`IbkrTransportSocket`'s `Drop`), let go once the client is closed.
    closing: Closing,
}
/// The real [`IbkrApiSession`]: the blocking ibapi client, and the notice stream bound before its connect (taken once).
struct IbkrApiSessionClient(Arc<Client>, Mutex<Option<NoticeStream>>);
/// The client's notices, drained without blocking.
struct NoticesSocket(NoticeStream);
struct UpdatesSocket(Subscription<OrderUpdate>);
/// One snapshot request in flight: `read(step)` is one bounded read of its subscription (the glue of
/// `Subscription<Orders>` / `Subscription<Executions>`), `connected` asks the session whether it is up.
struct SnapshotRead<R: FnMut(Duration) -> Wait + Send> {
    read: R,
    connected: Arc<dyn Fn() -> bool + Send + Sync>,
}
/// What one bounded read of a snapshot subscription found.
enum Wait {
    /// A row or a notice: the request is still being answered.
    Row,
    /// The subscription failed (a reset, a TWS error).
    Failed,
    /// Nothing: a timeout, or the end (told apart by [`wait_for_end`] by how long the read took).
    NoneYet,
}
/// Build an `ibapi::Contract` from the vike `IbkrContract`.
pub(crate) fn build_contract(c: &IbkrContract) -> Contract {
    Contract {
        symbol: Symbol::from(c.symbol.as_str()),
        security_type: Some(sec_type(&c.sec_type)),
        exchange: Exchange::from(c.exchange.as_str()),
        currency: Currency::from(c.currency.as_str()),
        last_trade_date_or_contract_month: c.expiry.as_deref().and_then(wire_expiry),
        // `None` is ibapi 6's unset strike (5.x sent `0.0`, which IB read as none: no request sends a 0 strike).
        strike: c.strike,
        right: c.right.map(option_right),
        // A whole number by construction (`instrument::contract`'s `check_multiplier`), so the parse cannot fail; the
        // wire field is a protobuf double either way.
        multiplier: c.multiplier.as_deref().and_then(|m| m.parse().ok()),
        contract_id: c.con_id.unwrap_or(0) as i32,
        ..Contract::default()
    }
}

/// Build an `ibapi::Order` from the pure `IbkrOrderSpec`. `transmit` defaults to `true` (ibapi's
/// `Order::default`), so the order is live on submit. `account` is the configured `config.account`,
/// stamped on the order whenever it is set: on a login that manages several accounts an order
/// without one goes to the login's default account, and the reconcile client
/// (`crate::reconcile::socket`) reads only `config.account`, so exec and reconcile would see two accounts.
/// `extended_hours` is the caller's verdict ([`IbkrTransportSocket::order_for`]); only then are `outside_rth` and
/// `include_overnight` set, and with it `false` the order is the one this function always built (`ibapi`
/// defaults both flags to `false`). **A flagged GTC goes out as DAY**: IBKR answers `includeOvernight` with GTC by
/// error 10052 "Invalid time in force:GTC" (observed on the paper gateway, 5 of 5, 2026-10-25), and its overnight
/// session takes DAY limit orders. An IOC or FOK is flagged `outsideRth` alone, for the same reason: see
/// [`extended_hours_flags`], the table. The order type and its prices are the spec's as built
/// (`MIT`/`LIT`/`MTL`/`MOC`/`LOC`/`TRAIL`/`TRAIL MIT`/`PEG MID` included, `crate::execution::order::map_order_request`); an iceberg's `displaySize`, a trailing code's `lmtPriceOffset` and
/// `trailingPercent`, the attributes (`hidden`, `allOrNone`, `sweepToFill`, `discretionaryAmt`), the release's
/// `goodAfterTime`, a GTD's `goodTillDate` and the adjustable stop's `triggerPrice` + `adjusted*` fields are set only
/// when the spec carries one, so every other order keeps `Order::default`'s (a trailing order's price condition is
/// `IbkrTransportSocket::place_order`'s).
fn build_order(spec: &IbkrOrderSpec, account: &str, extended_hours: bool) -> Order {
    // The wire time in force and the two flags come out of ONE table when the switch is on, and are the
    // order's own (no flag) when it is off: the byte-identical order the bridge sent before the switch.
    let (wire_time_in_force, outside_rth, include_overnight) =
        if extended_hours { extended_hours_flags(spec.tif) } else { (tif(spec.tif), false, false) };
    let mut order = Order {
        action: match spec.action {
            IbkrSide::Buy => Action::Buy,
            IbkrSide::Sell => Action::Sell,
        },
        total_quantity: spec.total_qty,
        order_type: wire_order_type(spec.order_type),
        limit_price: spec.lmt_price,
        aux_price: spec.aux_price,
        limit_price_offset: spec.lmt_price_offset, // `Order::default`'s `None` on every order but a TRAIL LIMIT
        tif: wire_time_in_force,
        order_ref: spec.order_ref.clone(),
        account: account.trim().to_string(),
        outside_rth,
        include_overnight,
        // Each of these is `Order::default`'s value when the spec states none.
        hidden: spec.hidden,
        all_or_none: spec.all_or_none,
        sweep_to_fill: spec.sweep_to_fill,
        discretionary_amt: spec.discretionary_amt.unwrap_or_default(),
        trailing_percent: spec.trailing_percent,
        good_after_time: spec.good_after_time.clone().unwrap_or_default(),
        good_till_date: spec.good_till_date.clone().unwrap_or_default(),
        ..Order::default()
    };
    if spec.display_size.is_some() {
        order.display_size = spec.display_size;
    }
    if let Some(adjust) = spec.adjust {
        order.trigger_price = Some(adjust.trigger_price);
        order.adjusted_order_type = wire_order_type(adjust.order_type);
        order.adjusted_stop_price = Some(adjust.stop_price);
        order.adjusted_stop_limit_price = adjust.stop_limit_price;
        order.adjusted_trailing_amount = adjust.trailing_amount;
        order.adjustable_trailing_unit = adjust.trailing_unit.into();
    }
    order
}

/// **The time-in-force x extended-hours table**: what a FLAGGED stock limit order (the `extended_hours`
/// switch is on) sends for the time in force it was given, as `(wire time in force, outsideRth,
/// includeOvernight)`. One switch per tier stays the operator's control; the TIF decides which of the
/// two flags IBKR will take with it (measured on the paper gateway, 2026-10-25 and 2026-10-28; the rows
/// and codes are in `docs/ops/ibkr-socket-gateway.md`'s "Extended hours and the overnight session"):
///
/// | asked | sent | outsideRth | includeOvernight | IBKR |
/// |---|---|---|---|---|
/// | `GTC` | `DAY` | yes | yes | accepted (the default order: GTC with `includeOvernight` is refused, 10052) |
/// | `DAY` | `DAY` | yes | yes | accepted (warning 399 outside the session; ends with it) |
/// | `IOC` | `IOC` | yes | **no** | `includeOvernight` + `IOC` is refused 10052; `outsideRth` alone is accepted |
/// | `FOK` | `FOK` | yes | **no** | `includeOvernight` + `FOK` is refused 10052; `outsideRth` alone is accepted or refused 201 by the venue |
/// | `GTD` | `GTD` | yes | **no** | accepted, `goodTillDate` read back in US/Eastern (paper 2026-11-10, the w2 auction smoke's GTD row) |
///
/// So `includeOvernight` rides `DAY` only, and an `IOC`/`FOK` order is flagged for the pre-market and
/// after-hours sessions but NOT the overnight one (where it is accepted and ended by IBKR without a fill,
/// measured). Any other word (a post-only order is refused before the transport; a limit-on-open is not
/// flagged) takes `outsideRth` alone, the same rule: nothing but `DAY` is ever sent with `includeOvernight`.
fn extended_hours_flags(asked: IbkrTif) -> (IbTif, bool, bool) {
    match asked {
        IbkrTif::Gtc | IbkrTif::Day => (IbTif::Day, true, true),
        other => (tif(other), true, false),
    }
}

fn sec_type(s: &SecType) -> SecurityType {
    match s {
        SecType::Stk => SecurityType::Stock,
        SecType::Opt => SecurityType::Option,
        SecType::Fut => SecurityType::Future,
        SecType::Cash => SecurityType::ForexPair,
        SecType::Ind => SecurityType::Index,
        SecType::Crypto => SecurityType::Crypto,
        SecType::Other(code) => SecurityType::Unknown(code.clone()),
    }
}

/// The `ibapi` order type of a TWS code, sent back as the same code: a listed one is its variant, any other
/// (`TRAIL MIT`, `TRAIL LIT`) `OrderType::Unknown` carrying it verbatim. Empty is `None`, ibapi 6's unset field, which
/// writes no value exactly as 5.x's empty string did.
fn wire_order_type(code: &str) -> Option<OrderType> {
    code.parse().ok()
}

/// The TWS code of a row's order type as read back: the code itself, and `""` for an unset one (ibapi 6's `None`,
/// which 5.x decoded as `""`), so every reader of a code (the reconcile's kind and terms, the pump's limit filter)
/// still takes it as no known code.
pub(crate) fn order_type_code(order_type: Option<&OrderType>) -> &str {
    order_type.map_or("", OrderType::as_str)
}

/// The `ibapi` expiry of the contract's `YYYYMMDD`/`YYYYMM` (`instrument::contract`'s `check_expiry` admits nothing
/// else), sent back verbatim: text ibapi does not read as a date or a month is its `Expiry::Unknown`, which it writes
/// as given, as 5.x wrote the string. Empty is `None` (no expiry).
fn wire_expiry(expiry: &str) -> Option<Expiry> {
    (!expiry.is_empty())
        .then(|| expiry.parse().unwrap_or_else(|_| Expiry::Unknown(expiry.to_string())))
}

fn option_right(r: OptionKind) -> OptionRight {
    match r {
        OptionKind::Call => OptionRight::Call,
        OptionKind::Put => OptionRight::Put,
    }
}

/// The `ibapi` time in force of the order's own: one arm per lifetime, no default.
fn tif(asked: IbkrTif) -> IbTif {
    match asked {
        IbkrTif::Gtc => IbTif::GoodTillCanceled,
        IbkrTif::Day => IbTif::Day,
        IbkrTif::Ioc => IbTif::ImmediateOrCancel,
        IbkrTif::Fok => IbTif::FillOrKill,
        IbkrTif::Gtd => IbTif::GoodTillDate,
        IbkrTif::Opg => IbTif::OnOpen,
        IbkrTif::Auc => IbTif::Auction,
    }
}

#[path = "socket_build_tests.rs"]
#[cfg(test)]
mod socket_build_tests;

#[path = "socket_tests.rs"]
#[cfg(test)]
pub(crate) mod socket_tests;

#[path = "socket_watch_tests.rs"]
#[cfg(test)]
mod socket_watch_tests;
