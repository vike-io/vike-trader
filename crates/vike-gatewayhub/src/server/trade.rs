//! The `trade` class: the WIRE ADAPTER of `crate::trade`. It owns the socket and the two threads of a
//! lease; everything else is `crate::trade`'s (and `crate::trade` names nothing in here).
//!
//! `TradeOpen` is the MODE SWITCH. After the `TradeOpened` reply (the last positional frame this socket
//! carries) every client frame is a `TradeUp` and every server frame a `TradeDown`; a refusal BEFORE the
//! reply (a held lease, a tier that does not match, a venue this build carries no adapter for) is a
//! positional `LeaseHeld`, `TradeRefused` or `Error` and the connection stays positional. The lease speaks the
//! codec its `TradeOpen` came in (`Connection::codec`): the writer writes every `TradeDown` in it and the reader
//! reads either body, so a tradehub that saw `wire_msgpack` advertised runs a msgpack lease and one that writes JSON a
//! JSON lease. An undecodable frame ends the lease with `TradeBye::Protocol` under either codec.
//!
//! # Order keys only
//!
//! Every order id a lease frame names crosses as its sender's KEY (decision 0317's N5″ amendment;
//! `vike_gatewayhub_client::proto`'s `order_keys`): the writer encodes each frame through the connection's
//! `LeaseKeysOut`, which puts the session declarations it needs ahead of it, and the reader decodes each through the
//! connection's `LeaseKeysIn`, which takes the client's declarations in. A key the client did not declare is a
//! desynced client and ends the lease (`TradeBye::Protocol`). A client that did not say
//! `vike_gatewayhub_client::proto::TRADE_ORDER_KEYS_WORD` in its `Reads` (an older tradehub, which writes the text
//! form) is refused by name at `TradeOpen` (`TradeRefused`, `ArmingBlock::TradeWireTooOld`): no lease opens and no
//! frame is read.
//!
//! # Two threads, one socket
//!
//! The connection thread becomes the lease's READER: it waits for a frame to begin in short slices (so
//! it notices a fence, a `Bye` or the daemon's stop between them), reads it under the trade up ceiling,
//! decodes it and hands it to `TradeLeaseHold::handle`. A named WRITER thread (`gw-trade-write`) is the only one
//! that writes the socket after the reply: it asks `TradeLeaseHold::next` for the next frame (control frames, then
//! the account's event ring in `seq` order), writes it under its ceiling, together with every frame `next` has
//! ready at that moment in ONE write (`write_loop`'s coalescing, which never waits for a frame), and writes a
//! `Heartbeat` when a full heartbeat period passed with nothing to say. They share nothing but the lease and
//! the socket, so an `AdapterStart` that blocks the reader in a venue login never stops the heartbeat, and a
//! client that stops reading stops only its writer (a write timeout ends the lease; the ring keeps the events).
//!
//! # Liveness, both ways
//!
//! A trade connection is exempt from the idle read timeout (`SERVER_IDLE_READ_TIMEOUT`): a client that has
//! nothing to send is silent by design, and what proves it alive is its `Ping` at the heartbeat period
//! the daemon stated in `TradeOpened`. The daemon holds the other end of the same bargain: a lease silent
//! for `max(read_floor, 3 x heartbeat)` is released (`TRADE-LINK:` line), so a ghost client cannot hold a
//! lease, and the daemon's `Heartbeat` is what lets the client call a silent daemon dead.
//!
//! # The end
//!
//! However the reader leaves (EOF, a fence, a `Bye`, a protocol violation, the stop, a panic), the guard
//! closes the lease, joins the writer (after forcing the socket shut if it will not end) and calls
//! `TradeLeaseHold::finish`, which releases the session's hold, lets a fenced open proceed and, after a final
//! detach, tears the adapter down. The client's final `Detach` is answered `Bye(ClientClosed)` and the
//! client closes first.

use std::io::{self, ErrorKind, Write};
use std::net::Shutdown;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use vike_errors::{ErrorCode, NestedError, ParamValue};
use vike_gatewayhub_client::client::TradeOpenArgs;
use vike_gatewayhub_client::proto::{
    FEATURE_GATEWAY_TRADE, GATEWAY_DOWN_FRAME_CEILING_BYTES,
    GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES, GATEWAY_TRADE_UP_FRAME_CEILING_BYTES, LeaseKeysIn,
    LeaseKeysOut, Response, TradeBye, TradeDown, TradeUp, decode_trade_up, encode_compact_down,
};
use vike_hub_protocol::frame::{BodyCodec, read_frame_raw_capped};
use vike_hub_protocol::stream::HubStream;
use vike_market_stream::frame::{StreamFrameReady, encode_capped_in, wait_readable};
use vike_model::ArmingBlock;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderSessions;
use vike_utility::thread::join_within;

use super::features::not_served;
use super::limits::ServerConfig;
use super::shared::{Connection, ServerAfter};
use crate::budget::ledger::Budget;
use crate::trade::TradeConfig;
use crate::trade::lane::TradeLane;
use crate::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use crate::trade::session::{
    AccountSessions, TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal, TradeLeaseOpenRequest,
};

/// How long the reader waits for a frame to begin before it looks at its flags again: the longest a
/// fence, a `Bye` or the daemon's stop can go unnoticed by a reader parked in a read.
const READER_SLICE: Duration = Duration::from_millis(100);

/// What the daemon is handed to mount the trade lane: the venue half, the paths the sessions need and
/// the shared request budget. Built by the composition root.
pub struct TradeSetup {
    /// The venue half (`TradeLaneBridge` in production, `TradeLaneScript` in the testkit).
    pub lane: Arc<dyn TradeLane>,
    /// The project's state directory (`LIVE-*.lock`, `gateway-id`): `Booted::state_dir`.
    pub state_dir: Option<PathBuf>,
    /// The project's settings directory (`Booted::settings_dir`): the store the key-material writes the tradehub
    /// forwards land in (`crate::server::keys`). `None` refuses them (`RefusalGatewayhubKeyWrite::NoKeyStore`).
    pub settings_dir: Option<PathBuf>,
    /// The HALT sentinel's path: `vike_boot::halt::halt_path_from_env()` after the boot declared the
    /// project. `None` = no gate at the sessions' seam (the bridges keep their own).
    pub halt_path: Option<PathBuf>,
    /// The request budget (`StreamFrameReady::budget`): every order-class command is counted against it.
    pub budget: Arc<Budget>,
    /// The program this daemon runs (`vike_hub_protocol::hash::sha256_hex_of_running_program`, hashed by the root),
    /// advertised as `trade_compact=<build>` so a tradehub of the SAME program runs its lease in the compact form
    /// (`vike_gatewayhub_client::proto::encode_compact_down`). `None` advertises none: every lease is named.
    pub build: Option<String>,
}

/// The hub for `setup`, with the server's numbers.
pub(super) fn build_hub(setup: TradeSetup, config: &ServerConfig) -> Arc<AccountSessions> {
    let (t, l) = (&config.timings, &config.limits);
    let config_value = TradeConfig {
        heartbeat: t.trade_heartbeat,
        read_floor: t.trade_read_floor,
        ring_events: l.trade_ring_events,
        dedup_order_client_ids: l.trade_dedup_order_client_ids,
        command_queue: l.trade_command_queue,
        control_queue: l.trade_control_queue,
        event_channel: l.trade_event_channel,
        max_leases: l.max_trade_leases,
        orphan_ttl: t.trade_orphan_ttl,
        reconcile_progress: t.fetch_progress_every,
        reconcile_page_bytes: l.fetch_page_ceiling,
        fence_drain: t.trade_fence_drain,
        account_currency_retry_after: crate::trade::ACCOUNT_CURRENCY_RETRY_AFTER,
        state_dir: setup.state_dir,
        halt_path: setup.halt_path,
    };
    AccountSessions::new(setup.lane, config_value, setup.budget)
}

/// The words of the refusal of a `TradeOpen` from a client that does not read order keys (the module doc).
pub const TRADE_WIRE_TOO_OLD_TEXT: &str = "this gatewayhub speaks order keys only; the tradehub is older (update it: deploy both hubs from one commit)";

/// `TradeOpen`: refuse, or open the lease and run it to its end.
pub fn serve(conn: &mut Connection, args: TradeOpenArgs) -> ServerAfter {
    let shared = Arc::clone(&conn.shared);
    let Some(hub) = shared.trade.clone() else {
        let text = not_served("TradeOpen", FEATURE_GATEWAY_TRADE);
        return match conn.reply_error(text) {
            Ok(()) => ServerAfter::Continue,
            Err(_) => ServerAfter::Close,
        };
    };
    if !conn.reads_trade_order_keys {
        tracing::warn!(peer = ?conn.peer, "TRADE-OPEN: refused: {TRADE_WIRE_TOO_OLD_TEXT}");
        let refused = Response::TradeRefused {
            block_word: ArmingBlock::TradeWireTooOld.into(),
            text: TRADE_WIRE_TOO_OLD_TEXT.to_string(),
        };
        return match conn.reply(&refused) {
            Ok(()) => ServerAfter::Continue,
            Err(_) => ServerAfter::Close,
        };
    }
    let socket = match conn.stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            let _ = conn.reply_error(format!("gatewayhub: could not open the lease: {e}"));
            return ServerAfter::Close;
        }
    };
    let closer: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = socket.shutdown(Shutdown::Both);
    });
    // The account a compact event leaves unsaid: the one the open names, as the client holds it.
    let account = Some(args.account);
    let request = TradeLeaseOpenRequest {
        client_id: args.client_id,
        account: args.account,
        tier: args.tier,
        resume: args.resume,
        takeover: args.takeover,
        key_id: conn.key_id.clone(),
        closer,
    };
    let response = match hub.open_at_row(request, args.row) {
        Ok(TradeLeaseOpenAcceptance { reply, lease }) => {
            if conn.reply(&Response::TradeOpened(reply)).is_err() {
                lease.close();
                lease.finish();
                return ServerAfter::Close;
            }
            run(conn, lease, account, Arc::clone(hub.order_sessions()));
            return ServerAfter::Close;
        }
        Err(TradeLeaseOpenRefusal::Error(text)) => Response::Error(text),
        Err(TradeLeaseOpenRefusal::LeaseHeld { holder_key_id, since_ms }) => {
            Response::LeaseHeld { holder_key_id, since_ms }
        }
        Err(TradeLeaseOpenRefusal::Refused { block, text }) => {
            Response::TradeRefused { block_word: block.into(), text }
        }
    };
    match conn.reply(&response) {
        Ok(()) => ServerAfter::Continue,
        Err(_) => ServerAfter::Close,
    }
}

/// Ends the lease however the reader leaves: close, join the writer, finish.
struct EndLease {
    lease: Arc<TradeLeaseHold>,
    writer: Option<JoinHandle<()>>,
    write_timeout: Duration,
}

impl Drop for EndLease {
    fn drop(&mut self) {
        self.lease.close();
        if let Some(writer) = self.writer.take()
            && let Err(writer) = join_within(writer, Duration::from_secs(1))
        {
            // A write to a peer that stopped reading: cut the socket so the writer wakes. Still
            // running after that, it is abandoned.
            self.lease.force_close();
            let _ = join_within(writer, self.write_timeout + Duration::from_secs(1));
        }
        self.lease.finish();
    }
}

/// The lease after `TradeOpened`: start the writer, read until the end. `account`: the lease's
/// (the open's `TradeOpenArgs::account`), which its compact events leave unsaid. `sessions`: the daemon's order session
/// table (`AccountSessions::order_sessions`), which the lease's order keys are read into and written from.
fn run(
    conn: &mut Connection,
    lease: Arc<TradeLeaseHold>,
    account: Option<AccountRef>,
    sessions: Arc<OrderSessions>,
) {
    let timings = conn.shared.config.timings;
    let stop_lease = Arc::clone(&lease);
    conn.control.set_wake(move || stop_lease.stop());
    let writer_socket = match conn.stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "TRADE-LINK: could not clone the lease socket; closing");
            let _guard = EndLease { lease, writer: None, write_timeout: timings.write_timeout };
            return;
        }
    };
    let writer_lease = Arc::clone(&lease);
    let (heartbeat, write_timeout) = (timings.trade_heartbeat, timings.write_timeout);
    // The lease speaks the codec its `TradeOpen` came in, and its hot frames compact when the client runs this
    // very program (it said so in its `Reads`).
    let (codec, compact) = (conn.codec, conn.reads_trade_compact);
    let compact_down = account.filter(|_| compact);
    let writer_sessions = Arc::clone(&sessions);
    let writer = std::thread::Builder::new().name("gw-trade-write".into()).spawn(move || {
        write_loop(
            writer_socket,
            &writer_lease,
            codec,
            compact_down,
            &writer_sessions,
            heartbeat,
            write_timeout,
        )
    });
    let writer = match writer {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!(error = %e, "TRADE-LINK: could not start the lease writer; closing");
            None
        }
    };
    let have_writer = writer.is_some();
    let _guard = EndLease { lease: Arc::clone(&lease), writer, write_timeout };
    if !have_writer {
        return;
    }
    let deadline = timings.trade_read_floor.max(timings.trade_heartbeat.saturating_mul(3));
    read_loop(conn, &lease, deadline, compact, &sessions);
}

fn read_loop(
    conn: &mut Connection,
    lease: &Arc<TradeLeaseHold>,
    deadline: Duration,
    compact: bool,
    sessions: &Arc<OrderSessions>,
) {
    let frame_timeout = conn.shared.config.timings.frame_read_timeout;
    let mut idle = Duration::ZERO;
    // The client's order-key declarations on this connection (the module doc).
    let keys = LeaseKeysIn::default();
    loop {
        if lease.is_ended() {
            return;
        }
        match wait_readable(&conn.stream, READER_SLICE) {
            Ok(StreamFrameReady::Eof) => {
                tracing::info!(client = %lease.client_id, "TRADE-LINK: the client closed the connection");
                return;
            }
            Ok(StreamFrameReady::Timeout) => {
                if lease.is_fenced() {
                    // Quiet for a whole slice after the fence: everything the client had sent is read.
                    return;
                }
                idle += READER_SLICE;
                if idle >= deadline {
                    tracing::warn!(
                        client = %lease.client_id,
                        silent_ms = u64::try_from(idle.as_millis()).unwrap_or(u64::MAX),
                        "TRADE-LINK: the client is silent past the heartbeat deadline; the lease is released"
                    );
                    return;
                }
            }
            Ok(StreamFrameReady::Data) => {
                idle = Duration::ZERO;
                let body = match read_up_frame(&mut conn.stream, frame_timeout) {
                    Ok(body) => body,
                    Err(e) => {
                        tracing::warn!(client = %lease.client_id, error = %e, "TRADE-LINK: read fault; the lease is released");
                        return;
                    }
                };
                // An older tradehub's retired order client id key ends the lease by name: decoding it
                // would drop the id (`OrderRequest` defaults it) and the order would go out unnamed. Only
                // a JSON body can carry it (a tradehub that predates the rename predates msgpack too), and
                // the check passes a msgpack or compact body by its first byte, a NUL no JSON has.
                if let Some(why) = vike_model::retired_order_client_id_refusal(&body) {
                    lease.bye(TradeBye::Protocol(format!("gatewayhub: {why}")));
                    return;
                }
                // A compact body only on a lease that agreed the form: from any other client it is undecodable. The
                // frame's keys are the client's numbers translated into the daemon's table; one the client did not
                // declare fails the decode, a desynced client.
                let frame = match decode_trade_up(&body, compact, sessions, &keys) {
                    Ok(TradeUp::OrderSessions(declared)) => {
                        if let Err(why) = keys.take(declared, sessions) {
                            lease.bye(TradeBye::Protocol(format!(
                                "gatewayhub: the client broke the order-key protocol: {why}"
                            )));
                            return;
                        }
                        continue;
                    }
                    Ok(frame) => frame,
                    Err(e) => {
                        // A well-framed body that is not a known `TradeUp` is a desynced or newer
                        // client: this class has no positional recovery, so it ends, saying why.
                        lease.bye(TradeBye::Protocol(format!(
                            "gatewayhub: an undecodable trade frame: {e}"
                        )));
                        return;
                    }
                };
                if lease.handle(frame) == TradeLeaseHoldFlow::End {
                    return;
                }
            }
            Err(e) => {
                tracing::warn!(client = %lease.client_id, error = %e, "TRADE-LINK: read fault; the lease is released");
                return;
            }
        }
    }
}

fn read_up_frame(stream: &mut HubStream, timeout: Duration) -> io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
    read_frame_raw_capped(stream, GATEWAY_TRADE_UP_FRAME_CEILING_BYTES)
}

/// The most bytes one write of the writer carries. Frames that are READY TOGETHER (a venue's answer is
/// `OrderSubmitted` and `OrderAccepted`, a fill is `Fill` and `OrderFilled`, a replay is a run of the ring) go out
/// in ONE write, so the client's reader wakes once for them instead of once per frame.
const COALESCE_BYTES: usize = 64 * 1024;

/// The writer: the only thread that writes the socket after `TradeOpened`, so a declaration and the frame that leans on
/// it go out in order. Every frame names its orders by their keys in `sessions`, the daemon's table.
///
/// ⚠ **Coalescing adds no wait.** The first frame of a write is the one `TradeLeaseHoldNext` hands over after
/// waiting up to a heartbeat; the frames after it are only those it has READY at that moment (asked with a zero
/// wait), in the order it hands them over, until it has none or [`COALESCE_BYTES`] are encoded. Then the batch is
/// written. No timer holds a frame back for one that is not there yet, and the bytes are the frames' own, back
/// to back, so the client reads exactly what single writes would have carried.
fn write_loop(
    mut socket: HubStream,
    lease: &Arc<TradeLeaseHold>,
    codec: BodyCodec,
    compact: Option<AccountRef>,
    sessions: &Arc<OrderSessions>,
    heartbeat: Duration,
    write_timeout: Duration,
) {
    let _ = socket.set_write_timeout(Some(write_timeout));
    let next = |wait| lease.next(wait);
    let client = &lease.client_id;
    let written = write_frames(&mut socket, codec, compact, sessions, heartbeat, client, next);
    if let Err(e) = written {
        tracing::warn!(client = %lease.client_id, error = %e, "TRADE-LINK: write fault; the lease is released");
        lease.close();
    }
    let _ = socket.shutdown(Shutdown::Both);
}

/// [`write_loop`]'s frames onto `socket`, from `next` (`TradeLeaseHold::next`), until the lease's `Bye` is
/// written or it is closed: `Ok`. An `Err` is a write fault, which ends the lease (what the batch held is what
/// a broken connection loses: the events stay in the ring for the client's resume, an unanswered submit is
/// UNKNOWN to it, as for a frame lost in a kernel buffer). `compact`: the hot frames in the compact form
/// ([`encode_down`]). `sessions`: the daemon's order session table, which every frame's orders are keys of.
fn write_frames<W: Write>(
    socket: &mut W,
    codec: BodyCodec,
    compact: Option<AccountRef>,
    sessions: &Arc<OrderSessions>,
    heartbeat: Duration,
    client: &str,
    mut next: impl FnMut(Duration) -> TradeLeaseHoldNext,
) -> io::Result<()> {
    let mut batch = Vec::new();
    // What this connection declared: a batch that fails to leave ends the lease, so a declaration counts once appended.
    let keys = LeaseKeysOut::default();
    // A batch is open: ask only for what is ready now, never wait.
    let mut gathering = false;
    loop {
        let frame = match next(if gathering { Duration::ZERO } else { heartbeat }) {
            TradeLeaseHoldNext::Frame(frame) => frame,
            TradeLeaseHoldNext::Idle if !gathering => TradeDown::Heartbeat,
            // Nothing more is ready: the batch goes out.
            TradeLeaseHoldNext::Idle => {
                gathering = false;
                write_batch(socket, &mut batch)?;
                continue;
            }
            TradeLeaseHoldNext::Bye(bye) => {
                write_batch(socket, &mut batch)?;
                // the lease's last frame is a lease frame too: written by its writer, so its tag is its place
                let bye = TradeDown::Bye(bye);
                let _ = encode_down(&mut batch, &keys, codec, compact, sessions, client, &bye)
                    .and_then(|()| write_batch(socket, &mut batch));
                return Ok(());
            }
            TradeLeaseHoldNext::Closed => return write_batch(socket, &mut batch),
        };
        encode_down(&mut batch, &keys, codec, compact, sessions, client, &frame)?;
        gathering = batch.len() < COALESCE_BYTES;
        if !gathering {
            write_batch(socket, &mut batch)?;
        }
    }
}

/// Write the gathered frames in ONE write and empty the batch.
fn write_batch<W: Write>(socket: &mut W, batch: &mut Vec<u8>) -> io::Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let written = socket.write_all(batch).and_then(|()| socket.flush());
    // A large reply (a reconcile page) is not kept for the life of the lease.
    if batch.capacity() > 4 * COALESCE_BYTES {
        *batch = Vec::new();
    } else {
        batch.clear();
    }
    written
}

/// `frame`'s ceiling: the event ceiling for an event, the down ceiling for everything else.
fn ceiling(frame: &TradeDown) -> u32 {
    match frame {
        TradeDown::Event { .. } => GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES,
        _ => GATEWAY_DOWN_FRAME_CEILING_BYTES,
    }
}

/// Append `frame` to the batch under its ceiling, through `keys` (the connection's `LeaseKeysOut`): its keys as the
/// daemon's numbers in `sessions`, the table they are keys of, and the declarations they need ahead of it, each under
/// the down ceiling (one that is not is a fault). In the compact form when the lease agreed it (`compact` is the
/// lease's account then) and the frame has one (`vike_gatewayhub_client::proto::encode_compact_down`), else in
/// `codec`. A frame that cannot be encoded under its ceiling adds nothing and the lease goes on, with an event never
/// lost in silence ([`encode_oversize`]); an `Err` is a fault that ends the lease.
fn encode_down(
    batch: &mut Vec<u8>,
    keys: &LeaseKeysOut,
    codec: BodyCodec,
    compact: Option<AccountRef>,
    sessions: &Arc<OrderSessions>,
    client: &str,
    frame: &TradeDown,
) -> io::Result<()> {
    keys.write_frame(
        batch,
        sessions,
        |batch| {
            if let Some(lease) = compact
                && encode_compact_down(batch, frame, ceiling(frame), lease)
            {
                return Ok(());
            }
            match encode_capped_in(batch, codec, frame, ceiling(frame)) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::InvalidData => {
                    encode_oversize(batch, codec, client, frame, &e)
                }
                Err(e) => Err(e),
            }
        },
        |batch, due| {
            encode_capped_in(
                batch,
                codec,
                &TradeDown::OrderSessions(due),
                GATEWAY_DOWN_FRAME_CEILING_BYTES,
            )
        },
    )
}

/// The longest text param a rejected-class event's `error` keeps when its frame does not fit the event ceiling.
const MAX_SHRUNK_REASON_BYTES: usize = 4096;

/// A frame did not fit its ceiling and nothing was added to the batch. **An event is never skipped in
/// silence**: its `seq` is already spent, and the client cannot otherwise tell a skipped event from a quiet ring.
///
/// 1. A reject-class event or a cancel (a venue's error body can be any size, and the reject is an order's terminal
///    event) is sent again with its error's texts cut to [`MAX_SHRUNK_REASON_BYTES`] each ([`shrunk`]).
/// 2. Anything else, or a frame that is still too large, is replaced by `ReplayUnavailable{floor}` with
///    `floor` just past the skipped `seq`: the client reconciles (the venue's own record has what the
///    frame would have said), and the next event follows as usual.
///
/// A frame that is not an event keeps the old answer: logged, the lease goes on (the requester times out).
fn encode_oversize(
    batch: &mut Vec<u8>,
    codec: BodyCodec,
    client: &str,
    frame: &TradeDown,
    cause: &io::Error,
) -> io::Result<()> {
    let TradeDown::Event { sequence: seq, .. } = frame else {
        tracing::error!(
            client = %client,
            error = %cause,
            "TRADE-LINK: a frame could not be encoded under its ceiling and was NOT sent"
        );
        return Ok(());
    };
    if let Some(small) = shrunk(frame) {
        match encode_capped_in(batch, codec, &small, ceiling(&small)) {
            Ok(()) => {
                tracing::warn!(
                    client = %client,
                    seq,
                    "TRADE-LINK: an event over the frame ceiling was sent with its error's text cut"
                );
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::InvalidData => {}
            Err(e) => return Err(e),
        }
    }
    tracing::error!(
        client = %client,
        seq,
        error = %cause,
        "TRADE-LINK: an event could not be encoded under its ceiling and was NOT sent; the client is told to reconcile"
    );
    let unavailable = TradeDown::ReplayUnavailable { floor: seq.saturating_add(1) };
    encode_capped_in(batch, codec, &unavailable, ceiling(&unavailable))
}

/// The event of `frame` with its over-long words cut, if it is a reject-class event or a cancel: every text its `error`
/// holds (a carried error's at any depth: a venue's body rides there), the only words an event carries (SPEC_NO_TEXT
/// §5).
fn shrunk(frame: &TradeDown) -> Option<TradeDown> {
    let TradeDown::Event {
        account,
        gateway_epoch,
        sequence: seq,
        timestamp_ms: ts_ms,
        replayed,
        event,
    } = frame
    else {
        return None;
    };
    let mut event = event.clone();
    let cut_error_of = |error: &mut Option<NestedError>| {
        if let Some(code) = error {
            *code = NestedError::new(cut_error(&code.written()));
        }
    };
    match &mut event {
        Event::OrderRejected(r) => cut_error_of(&mut r.error),
        Event::OrderCancelRejected(r) => cut_error_of(&mut r.error),
        Event::OrderModifyRejected(r) => cut_error_of(&mut r.error),
        Event::OrderCanceled(r) => cut_error_of(&mut r.error),
        _ => return None,
    }
    Some(TradeDown::Event {
        account: *account,
        gateway_epoch: *gateway_epoch,
        sequence: *seq,
        timestamp_ms: *ts_ms,
        replayed: *replayed,
        event,
    })
}

/// `text` cut to [`MAX_SHRUNK_REASON_BYTES`] on a character boundary, with a marker.
fn cut(text: &str) -> String {
    if text.len() <= MAX_SHRUNK_REASON_BYTES {
        return text.to_string();
    }
    let mut end = MAX_SHRUNK_REASON_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{} [cut: the venue's text was {} bytes]",
        text.get(..end).unwrap_or_default(),
        text.len()
    )
}

/// `code` with every text it holds cut as [`cut`] cuts one: its `Text` params, a carried error's and a list's text
/// items, at any depth.
fn cut_error(code: &ErrorCode) -> ErrorCode {
    let params: Vec<ParamValue> = code.params().iter().map(cut_param).collect();
    // The same count of params as `code`'s, so never past `MAX_PARAMS`.
    ErrorCode::new(code.id, &params).unwrap_or(*code)
}

/// One param of [`cut_error`], cut.
fn cut_param(param: &ParamValue) -> ParamValue {
    match *param {
        ParamValue::Text(text) => ParamValue::text(&cut(&text.written())),
        ParamValue::Error(inner) => ParamValue::error(cut_error(&inner.written())),
        ParamValue::List(list) => {
            let (items, more) = list.written();
            let items: Vec<ParamValue> = items.iter().map(cut_param).collect();
            // The same items as the list's, so the kind takes them.
            ParamValue::list(&items, more).unwrap_or(*param)
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "trade_tests.rs"]
mod trade_tests;
