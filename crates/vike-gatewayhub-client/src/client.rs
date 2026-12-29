//! The blocking gatewayhub client: a thin wrapper over one socket (loopback TCP, or the daemon's unix socket on
//! this box: [`GatewayClient::connect`]'s "The socket") that speaks the
//! [`crate::proto`] protocol — the dial, the handshake, `exchange` for the positional verbs, `fetch`
//! for the progress-framed family, and the two socket-class openers the remote seams build on.
//!
//! One client owns one connection and issues requests sequentially; it is not internally
//! synchronized. **The positional seams DIAL PER CALL** (a describe, a presence word, an options
//! REST call): a loopback dial plus one HMAC is microseconds, a fresh connection can never be stale
//! or half-open, and a dropped connection is the cancellation the daemon already understands (a link
//! drop cancels every fetch that connection started). Three seams deliberately HOLD a connection:
//! a history SOURCE (`KlineSourceGateway`, `FundingRateSourceGateway`, `GatewayTicks`) holds ONE, lazily dialled, for
//! the life of the request it was built for (the daemon keeps per-connection state such as the
//! read-once OANDA token memo, so a connection per day chunk would be a store read per chunk), and
//! `SymbolResolverGateway` holds one for the daemon's per-connection planner. The two long-lived
//! sockets — a `stream` session and an options `feed` — are owned by their own reconnecting readers
//! (`vike_market_stream::market`, `options`).
//!
//! A reply is waited for by CLASS ([`ReplyWait`], every hub client's one class): a pure lookup is bounded in seconds
//! (`LOOKUP_REPLY_TIMEOUT`), a REST-backed call in minutes (`REPLY_IDLE_TIMEOUT`), a fetch per frame
//! by the cadence the daemon states. A client frame over `GATEWAY_UP_FRAME_CEILING_BYTES` is refused
//! locally before its first byte, so no request can wedge the daemon's read bound.
//!
//! # The connect handshake
//!
//! [`GatewayClient::connect`] bounds the dial (`vike_hub_protocol::frame::connect_bounded`), sends
//! `Hello`, checks the daemon's version (naming BOTH numbers) and that its `Welcome` advertises the
//! plane sentinel, and only then signs: a mac signed toward the wrong service is a mac for another
//! service. There is no key-less path — a daemon that offers no authentication is refused.
//!
//! # The codec: ONE switch per connection
//!
//! The handshake is JSON. Past it, a client writes every frame in msgpack with field names when the daemon's
//! `Welcome` advertised `wire_msgpack` (`proto::gateway_codec`), and JSON otherwise; the
//! daemon answers in the codec the request came in, and this client reads either body. So every class rides the
//! one switch: the positional verbs, the fetch pages, the arming and preflight one-shots, the options feed and
//! the trade lease (whose frames the lease's own threads write in [`TradeLeaseStream::features`]' codec). An older
//! daemon advertises no `wire_msgpack` and is spoken to in JSON; an older client writes JSON and is answered in JSON.
//!
//! # Bounding a reply
//!
//! Past the handshake every positional verb goes through ONE exchange, [`GatewayClient::exchange`],
//! which arms the socket's IDLE read bound for that verb before writing it, from the exhaustive
//! [`reply_wait`] class. A socket read timeout is per syscall, so a large reply streaming steadily
//! is never clipped. The fetch family is the exception ([`GatewayClient::fetch`]): its bound is per
//! FRAME and per REQUEST — `max(fetch_stall_floor, 3 × the daemon's stated next_in_ms)` — so a long
//! paged fetch that keeps emitting progress never times out sooner than the in-process fetch would
//! (drift register R8), while a wedged daemon is still called dead.
//!
//! ⚠ **A failed exchange makes the client UNUSABLE.** A timeout or any transport error mid-frame
//! leaves the stream desynced, so every later verb on that client is refused LOCALLY as
//! [`HubCallError::NotSent`] (kind [`io::ErrorKind::NotConnected`]), naming the first failure.
//!
//! # What a failure DID ([`HubCallError`])
//!
//! The dial, the handshake, [`GatewayClient::require_feature`] and every exchange return a
//! [`HubCallError`], its variant chosen here by the PHASE that failed (decision 0301): a dial or a
//! handshake that broke before any request is `NotSent` whatever the OS said; a refused key or scope
//! (and a link with no key for it) is `AccessDenied`; a feature string the daemon did not advertise is
//! `NotOffered`; a `Welcome` or a reply this client cannot speak to is `Protocol`, as is a request
//! refused before its first byte (the connection stays usable); anything after the request began to
//! leave is `OutcomeUnknown`; the daemon's own `Response::Error` is `Refused`. The `stream` openers
//! keep `io::Result` (the tube's `StreamOpener` contract) and carry the variant inside it (`From`).
//!
//! ⚠ **Every failure this client makes names the gatewayhub and its address** (`gatewayhub <addr>…`, a raw
//! socket error through `named`), and only the daemon's own words (`Refused`, `NotNow`) do not. So
//! [`gateway_text`] decides on the VARIANT alone (decision 0301): the address is written once, and a refused
//! key reads `error [hub.access.denied]: gatewayhub <addr>: auth denied (…): <reason>`.

use std::io;
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_data::source::SourceError;
use vike_hub_protocol::auth::{self, HubKeys, Scope, scope_admits};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::conn::{REQUEST_WRITE_TIMEOUT, ReplyWait};
use vike_hub_protocol::features::{
    FEATURE_GATEWAY_STATUS, advertised_market_data_venues, market_data_venue_feature,
};
use vike_hub_protocol::frame::{BodyCodec, connect_bounded, write_frame, write_frame_as};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_hub_protocol::limits::SERVER_HANDSHAKE_MAX_FRAME_LEN;
use vike_hub_protocol::stream::{HubStream, Transport};
use vike_market_stream::frame::{is_timeout, read_capped, write_up_in};
use vike_market_stream::opener::{RECONNECT_BASE, RECONNECT_MAX, StreamConnection, StreamTimings};

use crate::proto::{
    FEATURE_GATEWAY_CREDENTIALS_CHANGED, FEATURE_GATEWAY_DATA, FEATURE_GATEWAY_FEED_TICK,
    FEATURE_GATEWAY_FETCH_CREDENTIALED, FEATURE_GATEWAY_FETCH_PROGRESS,
    FEATURE_GATEWAY_GRID_CHANGES, FEATURE_GATEWAY_LEASE, FEATURE_GATEWAY_OPTIONS,
    FEATURE_GATEWAY_STREAM_BAR_FILL, FEATURE_GATEWAY_STREAM_CLASS, FEATURE_GATEWAY_STREAM_FUNDING,
    FEATURE_GATEWAY_STREAM_NETWORK, FEATURE_GATEWAY_TRADE, FEATURE_GATEWAY_TRADE_CURSOR,
    FEATURE_GATEWAY_TRADE_ORDER_KEYS, FetchAssembler, FetchWhat, GATEWAY_DOWN_FRAME_CEILING_BYTES,
    GATEWAY_STREAM_HEARTBEAT_MAX, GATEWAY_STREAM_HEARTBEAT_MIN, GATEWAY_STREAM_READ_FLOOR,
    GATEWAY_SUB_REPLY_TIMEOUT, GATEWAY_TRADE_HEARTBEAT_MAX, GATEWAY_TRADE_HEARTBEAT_MIN,
    GATEWAY_TRADE_WRITE_TIMEOUT, GATEWAY_UP_FRAME_CEILING_BYTES, GATEWAYHUB_DOMAIN,
    GATEWAYHUB_PROTO_VERSION, GatewayStatusReport, GridChangesDown, GridChangesUp, GridRecorded,
    LOOKUP_REPLY_TIMEOUT, OptionsFeedSpec, REPLY_IDLE_TIMEOUT, Request, Response,
    TRADE_ORDER_KEYS_WORD, TradeOpened, advertised_credentialed_data_venues, advertised_cs_venues,
    advertised_trade_venues, credentialed_data_venue_feature, cs_venue_feature, gateway_codec,
    plane_mismatch_message, reply_wait, request_kind, required_scope, trade_compact_word,
    trade_order_keys, trade_venue_feature, welcome_is_gatewayhub,
};
use vike_hub_protocol::progress::{PROGRESS_EVERY, PROGRESS_STALL_FLOOR, stall_bound};
use vike_model::EventRingCursor;
use vike_utility::errors::CarriedRefusal;

/// How often a probed fetch re-checks its stop probe while it waits for the next frame.
const FETCH_PROBE_SLICE: Duration = Duration::from_millis(250);

/// The text of a fetch abandoned at the caller's stop probe (`SourceError::Fetch`, per the wire
/// design's B.6).
pub const FETCH_CANCELLED: &str = "gatewayhub fetch cancelled by the caller's stop probe";

/// Every wait this crate makes, in one value the caller can narrow in a test.
///
/// The defaults ARE the protocol constants ([`REPLY_IDLE_TIMEOUT`], [`PROGRESS_STALL_FLOOR`],
/// [`GATEWAY_STREAM_READ_FLOOR`], [`GATEWAY_SUB_REPLY_TIMEOUT`]) and the tube's reconnect delays
/// ([`RECONNECT_BASE`], [`RECONNECT_MAX`]); production passes [`GatewayTimings::default`]
/// and a test passes shorter ones so a stall is watched in milliseconds rather than half a minute.
/// ⚠ The values are floors in production's mouth: a window shorter than the daemon's own cadence
/// (progress every [`PROGRESS_EVERY`], heartbeats every [`crate::proto::GATEWAY_STREAM_HEARTBEAT`])
/// tears a healthy link down, which is why nothing but a test narrows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayTimings {
    /// The idle reply bound of a positional verb that calls a venue (an options chain, a family resolve).
    pub reply_idle: Duration,
    /// The idle reply bound of a pure lookup (a describe, a presence word, a status snapshot, an open
    /// acknowledgement).
    pub lookup_reply: Duration,
    /// The floor of a fetch's per-frame idle bound.
    pub fetch_stall_floor: Duration,
    /// How often a probed fetch re-checks its stop probe.
    pub fetch_probe_slice: Duration,
    /// The waits of a long-lived socket (a stream, a feed, the trade lease): how long a
    /// `subscribe_*` waits for its `SubscribeOk`/`SubscribeError`, the floor of a heartbeat deadline, and the
    /// reconnect delays. The tube engine reads exactly these.
    pub stream: StreamTimings,
}

impl Default for GatewayTimings {
    fn default() -> Self {
        Self {
            reply_idle: REPLY_IDLE_TIMEOUT,
            lookup_reply: LOOKUP_REPLY_TIMEOUT,
            fetch_stall_floor: PROGRESS_STALL_FLOOR,
            fetch_probe_slice: FETCH_PROBE_SLICE,
            stream: StreamTimings {
                sub_reply: GATEWAY_SUB_REPLY_TIMEOUT,
                stream_read_floor: GATEWAY_STREAM_READ_FLOOR,
                reconnect_base: RECONNECT_BASE,
                reconnect_max: RECONNECT_MAX,
            },
        }
    }
}

/// What a strategy-lane stream session asks beyond the keyless default ([`GatewayClient::open_stream`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamAsk {
    /// The venue's network (a `vike_model::VenueNetwork::word`), for the one venue that takes one.
    pub network: Option<String>,
    /// A credentialed venue (`cs_venue=`): the daemon logs in as the account the strategy trades.
    pub credentialed: bool,
    /// The session hosts a tick pump (`SubscriptionOperation::Ticks`): `gateway_feed_tick` must be advertised.
    pub pump: bool,
}

/// `gatewayhub.sock` — the name of the gatewayhub's UNIX SOCKET in the project's settings STATE directory (the
/// directory `vike_paths` resolves: `<settings>/state/gatewayhub.sock`), owner-only, made at the daemon's start beside
/// its loopback port and removed at its clean stop (decision 0025's amendment of 2026-11-27). The daemon binds it and the
/// tradehub of the same project dials it first, so the name lives in the crate both ends of the link share. A
/// socket carries no file content: it is no store and no credential source.
pub const GATEWAYHUB_SOCKET_FILE: &str = "gatewayhub.sock";

/// Where the gatewayhub is and how to prove who we are: an address, the hub keys (as parameters —
/// this crate reads no store) and the timings. Cheap to clone (the keys are shared) and carried by
/// every remote seam, which dials from it (per call, or once per request for a source).
///
/// `Debug` shows the address and which scopes have a key, never a key (`HubKeys` redacts).
#[derive(Debug, Clone)]
pub struct GatewayLink {
    addr: String,
    keys: Arc<HubKeys>,
    timings: GatewayTimings,
    build: Option<Arc<str>>,
    /// The daemon's unix socket on this box, dialled FIRST by [`GatewayClient::connect`] (decision 0025's
    /// amendment of 2026-11-27); `None` dials `addr` alone, as every link did before.
    unix_socket: Option<PathBuf>,
}

impl GatewayLink {
    /// A link to the gatewayhub at `addr` (`host:port`), signing with `keys`.
    pub fn new(addr: impl Into<String>, keys: HubKeys) -> Self {
        Self {
            addr: addr.into(),
            keys: Arc::new(keys),
            timings: GatewayTimings::default(),
            build: None,
            unix_socket: None,
        }
    }

    /// The same link stating the program this process runs (`vike_hub_protocol::hash::sha256_hex_of_running_program`,
    /// handed in by the root): a trade lease to a daemon that advertises the same build speaks the compact form
    /// ([`crate::proto::FEATURE_TRADE_COMPACT_PREFIX`]). `None` (the default) states none, and every lease is named.
    #[must_use]
    pub fn with_build(mut self, build: Option<String>) -> Self {
        self.build = build.map(Arc::from);
        self
    }

    /// The program this link states it runs ([`GatewayLink::with_build`]).
    pub fn build(&self) -> Option<&str> {
        self.build.as_deref()
    }

    /// The same link dialling the daemon's unix socket at `path` first (the tradehub's: its project's
    /// `<state_dir>/gatewayhub.sock`), and TCP whenever that fails, for any reason; `None` keeps TCP alone. On a
    /// platform without unix sockets the path is never dialled.
    #[must_use]
    pub fn with_unix_socket(mut self, path: Option<PathBuf>) -> Self {
        self.unix_socket = path;
        self
    }

    /// The same link with other timings — a test's tool; see [`GatewayTimings`].
    #[must_use]
    pub fn with_timings(mut self, timings: GatewayTimings) -> Self {
        self.timings = timings;
        self
    }

    /// The daemon's address as given.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// The timings this link dials with.
    pub fn timings(&self) -> GatewayTimings {
        self.timings
    }

    /// Whether this link holds a non-empty key for `scope` — whether a dial under it can be signed.
    pub fn can_sign(&self, scope: Scope) -> bool {
        self.keys.has(scope)
    }
}

/// A connected, authenticated gatewayhub client over one positional connection. See the module doc.
#[derive(Debug)]
pub struct GatewayClient {
    stream: HubStream,
    addr: String,
    features: Vec<String>,
    scope: Scope,
    timings: GatewayTimings,
    next_rid: u64,
    /// Whether the fetch in progress (or the last one) read at least one reply frame. A link failure
    /// BEFORE any frame on a held connection is a stale connection, not a failed fetch
    /// ([`GatewayClient::heard_a_reply`]).
    heard: bool,
    /// Whether the fetch in progress (or the last one) ended on a TIMEOUT: the stall bound fired, or a
    /// frame that had begun never finished ([`GatewayClient::timed_out`]).
    timed_out: bool,
    unusable: Option<String>,
}

/// What a finished [`GatewayClient::fetch`] hands back: the reassembly and the terminal frame's
/// totals, closed by one of [`FetchAssembler`]'s typed `finish_*` methods.
#[derive(Debug)]
pub struct FetchReply {
    /// The pages, in order.
    pub assembler: FetchAssembler,
    /// `FetchDone.pages`.
    pub pages: u32,
    /// `FetchDone.rows`.
    pub rows: u64,
}

/// Why a fetch did not produce rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The daemon answered with a failure; the in-process `SourceError`/`CatalogError` variant and
    /// inner text, unchanged, and its refusal's id (the frame's `refusal_id`) put back.
    Failed(SourceError),
    /// The link failed or the daemon misbehaved: a complete `gatewayhub <addr>: ...` sentence (the door's refusal
    /// under its id, [`gateway_carried`]). NEVER an empty answer and never a `Refused` — nothing says the request
    /// cannot be expressed.
    Link(CarriedRefusal),
    /// The caller's stop probe fired and the fetch was abandoned ([`FETCH_CANCELLED`]).
    Cancelled,
}

impl FetchError {
    /// The `SourceError` this is: a daemon failure keeps its variant and text; a link failure and a
    /// cancel are `Fetch` (retryable), never `Refused`.
    pub fn into_source_error(self) -> SourceError {
        match self {
            FetchError::Failed(failure) => failure,
            FetchError::Link(why) => SourceError::Fetch(why),
            FetchError::Cancelled => SourceError::Fetch(FETCH_CANCELLED.into()),
        }
    }

    /// The text of this error, whatever the variant — what a `String`-error seam (the tick fetch) carries.
    pub fn into_text(self) -> String {
        self.into_carried().text().to_owned()
    }

    /// The refusal inside this error, whatever the variant, its id kept (a link failure and a cancel are
    /// free text): what a `CatalogError` carries.
    pub fn into_carried(self) -> CarriedRefusal {
        match self {
            FetchError::Failed(SourceError::Fetch(why) | SourceError::Refused(why)) => why,
            FetchError::Link(why) => why,
            FetchError::Cancelled => FETCH_CANCELLED.into(),
        }
    }
}

/// An opened options `feed`: the socket after [`Response::OptionsFeedOpened`], speaking
/// [`crate::proto::OptionsFeedDown`] only.
#[derive(Debug)]
pub struct FeedOptionsStream {
    /// The socket, write timeout armed.
    pub stream: TcpStream,
    /// The daemon's epoch.
    pub epoch: u64,
    /// The stated heartbeat period, clamped into the protocol's range.
    pub heartbeat: Duration,
}

/// An opened `grid_changes` class (decision 0337): the socket after [`Response::GridChangesOpened`], speaking
/// [`GridChangesDown`] from the daemon and [`GridChangesUp`] to it. Its read deadline is armed at
/// `max(GATEWAY_STREAM_READ_FLOOR, 3 × heartbeat)`, so a silent daemon reads as a timeout, never a hang.
#[derive(Debug)]
pub struct GridChangesStream {
    stream: HubStream,
    codec: BodyCodec,
    /// The stated heartbeat period, clamped into the protocol's range.
    pub heartbeat: Duration,
}

impl GridChangesStream {
    /// The daemon's next frame: a difference, or a heartbeat.
    ///
    /// # Errors
    /// The socket's: a timeout past the read deadline, a closed link, a frame that does not decode.
    pub fn read(&mut self) -> std::io::Result<GridChangesDown> {
        read_capped(&mut self.stream, GATEWAY_DOWN_FRAME_CEILING_BYTES)
    }

    /// Tell the daemon its difference of `recorded`'s symbol is on disk.
    ///
    /// # Errors
    /// The socket's.
    pub fn recorded(&mut self, recorded: GridRecorded) -> std::io::Result<()> {
        let up = GridChangesUp::Recorded(recorded);
        write_up_in(&mut self.stream, self.codec, &up, GATEWAY_UP_FRAME_CEILING_BYTES)
    }
}

/// What a caller asks of [`GatewayClient::open_trade`]: one lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeOpenArgs {
    /// The caller's id for the lease, stable across its reconnects.
    pub client_id: String,
    /// The account: `Request::TradeOpen` writes it as its two keys, its venue and its label.
    pub account: vike_model::accounts::account_keys::AccountRef,
    /// The tier the caller believes the account runs at.
    pub tier: vike_model::AccountTier,
    /// Where to resume the event ring from, if the caller holds a cursor.
    pub resume: Option<EventRingCursor>,
    /// Take the lease over from its holder.
    pub takeover: bool,
    /// The `account` row id the account's engine started on (`Request::TradeOpen::row`); `None` sends none.
    pub row: Option<i64>,
}

/// An opened `trade` lease: the socket after [`Response::TradeOpened`], speaking
/// [`crate::proto::TradeUp`] / [`crate::proto::TradeDown`] only.
#[derive(Debug)]
pub struct TradeLeaseStream {
    /// The socket (the unix socket or TCP, `GatewayClient::connect`'s choice), write timeout armed, read timeout
    /// cleared (the owner arms its own deadline).
    pub stream: HubStream,
    /// The open reply, verbatim.
    pub opened: TradeOpened,
    /// The stated heartbeat period, clamped into the protocol's range.
    pub heartbeat: Duration,
    /// The daemon's advertised features (the lease owner checks per-verb strings against them).
    pub features: Vec<String>,
}

/// Why a lease did not open. `LeaseHeld` and `Refused` are the DAEMON's answers about the account and
/// are never retried blindly; `Link` is a transport or negotiation failure.
#[derive(Debug)]
pub enum TradeLeaseOpenError {
    /// Dial, handshake, a missing feature string or a transport error, decided by its variant
    /// ([`HubCallError::failure_outcome`]: `Refused` is a deployment no retry changes, the rest an outage).
    Link(HubCallError),
    /// Another client holds the lease.
    LeaseHeld {
        /// The holder's key id.
        holder_key_id: String,
        /// When it took the lease, epoch ms.
        since_ms: i64,
    },
    /// The daemon refused the account's state; `block_word` is its `ArmingBlock`, as the wire carries it.
    Refused {
        /// The daemon's block (its word; an unknown one reads as "adapter failed").
        block_word: vike_model::ArmingBlockWire,
        /// The daemon's text.
        text: String,
    },
    /// A [`Response::Error`] of the daemon, verbatim.
    Daemon(String),
}

impl std::fmt::Display for TradeLeaseOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TradeLeaseOpenError::Link(e) => write!(f, "{e}"),
            TradeLeaseOpenError::LeaseHeld { holder_key_id, since_ms } => write!(
                f,
                "the trade lease is held by {holder_key_id} since {since_ms}; take it over \
                 explicitly or stop the other trade client"
            ),
            TradeLeaseOpenError::Refused { block_word, text } => {
                write!(f, "the gatewayhub refused the lease ({block_word}): {text}")
            }
            TradeLeaseOpenError::Daemon(text) => write!(f, "{text}"),
        }
    }
}

impl std::error::Error for TradeLeaseOpenError {}

impl From<HubCallError> for TradeLeaseOpenError {
    fn from(e: HubCallError) -> Self {
        TradeLeaseOpenError::Link(e)
    }
}

/// A stated trade heartbeat period as a `Duration`, clamped into
/// [`GATEWAY_TRADE_HEARTBEAT_MIN`]`..=`[`GATEWAY_TRADE_HEARTBEAT_MAX`]: a period outside the range is a daemon bug
/// and the client runs the nearest legal deadline rather than believe it.
pub fn stated_trade_heartbeat(heartbeat_ms: u64) -> Duration {
    Duration::from_millis(heartbeat_ms)
        .clamp(GATEWAY_TRADE_HEARTBEAT_MIN, GATEWAY_TRADE_HEARTBEAT_MAX)
}

/// A stated heartbeat period as a `Duration`, clamped into
/// [`GATEWAY_STREAM_HEARTBEAT_MIN`]`..=`[`GATEWAY_STREAM_HEARTBEAT_MAX`] — the range a server may run. A
/// period outside it is a daemon bug and the client would rather run the nearest legal deadline than
/// believe it.
pub fn stated_heartbeat(heartbeat_ms: u64) -> Duration {
    Duration::from_millis(heartbeat_ms)
        .clamp(GATEWAY_STREAM_HEARTBEAT_MIN, GATEWAY_STREAM_HEARTBEAT_MAX)
}

/// A failed call to the gatewayhub at `addr` as its `gatewayhub <addr>: ...` sentence, the one spelling every
/// remote seam reports so an operator greps one word, the address written ONCE. Decided on the variant (this
/// module's doc): this client's own failures name the gatewayhub already; the daemon's words are prefixed.
pub fn gateway_text(addr: &str, e: &HubCallError) -> String {
    gateway_carried(addr, e).rendered()
}

/// [`gateway_text`] as a carried refusal: the door's refusal keeps its one id (`hub.access.denied`) beside its BARE
/// sentence, so whatever carries it renders that id once; every other failure is its sentence, free text.
pub fn gateway_carried(addr: &str, e: &HubCallError) -> CarriedRefusal {
    match e {
        HubCallError::AccessDenied(why) => {
            vike_hub_protocol::call::RefusalHubAccess::Denied { why: why.clone() }.carried()
        }
        HubCallError::Refused { .. } | HubCallError::NotNow { .. } => gateway_words(addr, e).into(),
        HubCallError::NotSent(_)
        | HubCallError::OutcomeUnknown(_)
        | HubCallError::NotOffered { .. }
        | HubCallError::Protocol(_) => e.to_string().into(),
    }
}

/// Words that are no hub call's failure (a reply that does not assemble, a stream's socket error, a reply of
/// another verb in this client's words) as the same `gatewayhub <addr>: ...` sentence.
pub fn gateway_words(addr: &str, words: &dyn std::fmt::Display) -> String {
    format!("gatewayhub {addr}: {words}")
}

/// A socket error of the connection to `addr`, named as every failure of this client is (this module's doc).
pub(crate) fn named(addr: &str, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), gateway_words(addr, &e))
}

/// A timeout in `msg`'s words (which name the gatewayhub), any other error [`named`].
fn legible_stall(addr: &str, e: io::Error, msg: impl FnOnce() -> String) -> io::Error {
    if is_timeout(&e) { io::Error::new(io::ErrorKind::TimedOut, msg()) } else { named(addr, e) }
}

/// `what` refused over the unix socket: it is opened on a TCP connection (`GatewayClient::connect_observed`).
fn unix_refused(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "{what} is opened over TCP (GatewayClient::connect_observed), not the unix socket; nothing was sent"
        ),
    )
}

/// A link with no key for `scope` dials nothing.
fn refuse_unsigned(link: &GatewayLink, scope: Scope) -> Result<(), HubCallError> {
    if link.keys.has(scope) {
        return Ok(());
    }
    Err(HubCallError::AccessDenied(format!(
        "gatewayhub {}: no {} hub key is configured for this link, so a {scope:?} \
         connection cannot be signed (nothing was dialled)",
        link.addr,
        scope.name()
    )))
}

/// The bounded TCP dial of `link`'s address.
fn dial_tcp(link: &GatewayLink) -> Result<TcpStream, HubCallError> {
    connect_bounded(link.addr.as_str()).map_err(|e| {
        HubCallError::NotSent(io::Error::new(
            e.kind(),
            format!("gatewayhub {}: cannot connect: {e}", link.addr),
        ))
    })
}

/// The unix socket's attempt ([`GatewayClient::connect`]): the client over it, or why TCP carries the connection.
fn unix_first(link: &GatewayLink, scope: Scope) -> Result<GatewayClient, String> {
    let Some(path) = link.unix_socket.as_deref() else {
        // not-a-refusal: the reason a log line gives for dialling TCP, never a failure anyone is shown
        return Err("this link names no unix socket".to_string());
    };
    #[cfg(unix)]
    {
        let stream =
            vike_hub_protocol::stream::connect_unix_bounded(path).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => format!(
                    "no unix socket at {} (an older gatewayhub, or one that could not make it)",
                    path.display()
                ),
                io::ErrorKind::ConnectionRefused => {
                    format!("nothing listens on the unix socket {} (a stale file)", path.display())
                }
                _ => format!("the unix socket {} did not answer: {e}", path.display()),
            })?;
        GatewayClient::on_stream(link, scope, stream)
            // not-a-refusal: the reason a log line gives for dialling TCP; the TCP attempt's answer is the answer
            .map_err(|e| format!("the unix socket {} failed its handshake: {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = scope;
        // not-a-refusal: the reason a log line gives for dialling TCP, never a failure anyone is shown
        Err(format!("this platform has no unix sockets ({} not dialled)", path.display()))
    }
}

/// The one line per connection naming its socket (and, for TCP, why): `info` for a trade lease, `debug` for the
/// rest (a dial per call).
fn say_transport(
    scope: Scope,
    addr: &str,
    transport: Transport,
    path: Option<&std::path::Path>,
    why_tcp: &str,
) {
    let path = path.map(|p| p.display().to_string());
    if scope == Scope::Trade {
        tracing::info!(
            transport = transport.word(),
            addr,
            unix = ?path,
            why = why_tcp,
            "gatewayhub link: connected over {}",
            transport.word()
        );
    } else {
        tracing::debug!(
            transport = transport.word(),
            addr,
            unix = ?path,
            why = why_tcp,
            "gatewayhub link: connected over {}",
            transport.word()
        );
    }
}

impl GatewayClient {
    /// Dial `link`, handshake and authenticate under `scope`.
    ///
    /// Fails with [`HubCallError::AccessDenied`] when the link holds no key for `scope` (nothing is
    /// dialled) or the daemon refuses the mac, [`HubCallError::Protocol`] on a version skew (naming both
    /// numbers), a peer that is not a gatewayhub (no plane sentinel — refused BEFORE `Auth` is written)
    /// or a `Welcome` carrying no usable challenge, [`HubCallError::NotOffered`] for `Scope::Trade` to a
    /// daemon without `gateway_trade`, and [`HubCallError::NotSent`] when the dial or the handshake's own
    /// I/O broke, whatever the OS kind.
    ///
    /// **The socket.** A link that names the daemon's unix socket ([`GatewayLink::with_unix_socket`]) dials it
    /// first, on a platform that has them; when that dial or its handshake fails, for ANY reason (no file there,
    /// an older daemon that makes none, nothing listening, a permission, a peer that is not a gatewayhub), it
    /// dials TCP exactly as a link without one does, and that attempt's answer is the answer. ONE line per
    /// connection says which socket carries it and, for TCP, why (`info` for a trade lease, `debug` for a call).
    pub fn connect(link: &GatewayLink, scope: Scope) -> Result<Self, HubCallError> {
        refuse_unsigned(link, scope)?;
        let why_tcp = match unix_first(link, scope) {
            Ok(client) => {
                say_transport(scope, &link.addr, Transport::Unix, link.unix_socket.as_deref(), "");
                return Ok(client);
            }
            Err(why) => why,
        };
        let client = Self::on_stream(link, scope, dial_tcp(link)?.into())?;
        say_transport(scope, &link.addr, Transport::Tcp, None, &why_tcp);
        Ok(client)
    }

    /// [`GatewayClient::connect`] over TCP alone, handing `observe` the freshly dialled socket BEFORE the handshake
    /// reads from it. A long-lived owner (the stream reader) stores a clone so that a shutdown can break
    /// a dial parked in `Welcome` on a daemon that accepted and went quiet, instead of waiting out the
    /// handshake deadline. The data lane's openers dial this way (the tube's writer is a TCP one).
    pub fn connect_observed(
        link: &GatewayLink,
        scope: Scope,
        observe: impl FnOnce(&TcpStream),
    ) -> Result<Self, HubCallError> {
        refuse_unsigned(link, scope)?;
        let stream = dial_tcp(link)?;
        observe(&stream);
        Self::on_stream(link, scope, stream.into())
    }

    /// Which socket this client speaks over.
    pub fn transport(&self) -> Transport {
        self.stream.transport()
    }

    /// `what` needs a TCP connection (the tube's writer and the feed's are TCP ones; [`GatewayClient::connect_observed`]
    /// dials TCP): refused locally, nothing sent, over the unix socket.
    fn require_tcp(&self, what: &str) -> Result<(), HubCallError> {
        match self.stream.transport() {
            Transport::Tcp => Ok(()),
            Transport::Unix => {
                Err(HubCallError::Protocol(named(&self.addr, unix_refused(what)).into()))
            }
        }
    }

    /// The handshake and the authentication under `scope` over a socket dialled already.
    fn on_stream(
        link: &GatewayLink,
        scope: Scope,
        stream: HubStream,
    ) -> Result<Self, HubCallError> {
        let mut client = Self {
            stream,
            addr: link.addr.clone(),
            features: Vec::new(),
            scope,
            timings: link.timings,
            next_rid: 0,
            heard: false,
            timed_out: false,
            unusable: None,
        };
        let nonce = client.handshake()?;
        // `Auth` under `Scope::Trade` is never written to a daemon that did not advertise the class:
        // the same refusal-before-signing the plane sentinel makes, because a mac signed with the ORDER
        // key toward a daemon that does not serve orders is a mac for nothing the operator meant.
        if scope == Scope::Trade {
            client.require_feature(FEATURE_GATEWAY_TRADE)?;
        }
        let mac = auth::sign(
            GATEWAYHUB_DOMAIN,
            link.keys.key_for(scope),
            &nonce,
            GATEWAYHUB_PROTO_VERSION,
            scope,
        );
        write_frame(&mut client.stream, &HandshakeFrame::Auth { scope, mac })
            .map_err(|e| HubCallError::NotSent(named(&client.addr, e)))?;
        match client.read_handshake_reply()? {
            HandshakeReply::AuthOk { scope: granted, .. } if granted == scope => {}
            HandshakeReply::AuthOk { scope: granted, .. } => {
                return Err(HubCallError::Protocol(
                    format!(
                        "gatewayhub {}: asked for {scope:?} and the daemon granted {granted:?}",
                        client.addr
                    )
                    .into(),
                ));
            }
            HandshakeReply::AuthDenied { reason } => {
                return Err(HubCallError::AccessDenied(format!(
                    "gatewayhub {}: auth denied ({}): {reason}",
                    client.addr,
                    scope.name()
                )));
            }
            other => {
                return Err(HubCallError::Protocol(
                    format!(
                        "gatewayhub {}: auth: expected AuthOk/AuthDenied, got {}",
                        client.addr,
                        other.kind()
                    )
                    .into(),
                ));
            }
        }
        let not_sent = |e| HubCallError::NotSent(named(&link.addr, e));
        client.stream.set_read_timeout(None).map_err(not_sent)?;
        client.stream.set_write_timeout(Some(REQUEST_WRITE_TIMEOUT)).map_err(not_sent)?;
        // To a daemon that advertised the refusal frame, the word that this client (and the stream engine a session
        // on this connection feeds) reads it and the typed stream refusals; to one that runs this very program, the
        // word that this client reads the trade lease's compact form (`proto::compact`); to one that speaks order
        // keys, the word that this client reads them (`proto::order_keys`). No reply comes.
        let mut reads = match vike_hub_protocol::handshake::reads_answer(&client.features) {
            Some(HandshakeFrame::Reads { features }) => features,
            _ => Vec::new(),
        };
        reads.extend(trade_compact_word(&client.features, link.build()));
        if trade_order_keys(&client.features) {
            reads.push(TRADE_ORDER_KEYS_WORD.to_string());
        }
        if !reads.is_empty() {
            write_frame(&mut client.stream, &HandshakeFrame::Reads { features: reads })
                .map_err(not_sent)?;
        }
        Ok(client)
    }

    /// `Hello` → `Welcome`: check the version and the plane, keep the features, return the nonce.
    fn handshake(&mut self) -> Result<[u8; 32], HubCallError> {
        let hello = HandshakeFrame::Hello { proto_version: GATEWAYHUB_PROTO_VERSION };
        write_frame(&mut self.stream, &hello)
            .map_err(|e| HubCallError::NotSent(named(&self.addr, e)))?;
        match self.read_handshake_reply()? {
            HandshakeReply::Welcome { proto_version, features, nonce, .. } => {
                if proto_version != GATEWAYHUB_PROTO_VERSION {
                    return Err(HubCallError::Protocol(
                        format!(
                            "gatewayhub {}: protocol version mismatch — this client speaks \
                             {GATEWAYHUB_PROTO_VERSION}, the daemon speaks {proto_version}. \
                             Upgrade whichever side is older.",
                            self.addr
                        )
                        .into(),
                    ));
                }
                self.features = features;
                if !welcome_is_gatewayhub(&self.features) {
                    return Err(HubCallError::Protocol(
                        plane_mismatch_message(&self.addr, &self.features).into(),
                    ));
                }
                // The daemon always mints one (it has no key-less mode).
                nonce.ok_or_else(|| {
                    HubCallError::Protocol(
                        format!("gatewayhub {}: its Welcome carried no challenge", self.addr)
                            .into(),
                    )
                })
            }
            other => Err(HubCallError::Protocol(
                format!(
                    "gatewayhub {}: handshake: expected Welcome, got {}",
                    self.addr,
                    other.kind()
                )
                .into(),
            )),
        }
    }

    /// One handshake reply. A body that does not decode or is over the ceiling (the codec's
    /// `InvalidData`) is a peer that is not a gatewayhub ([`HubCallError::Protocol`]); a read that broke
    /// is [`HubCallError::NotSent`], since no request has left yet.
    fn read_handshake_reply(&mut self) -> Result<HandshakeReply, HubCallError> {
        read_capped(&mut self.stream, SERVER_HANDSHAKE_MAX_FRAME_LEN).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData => HubCallError::Protocol(named(&self.addr, e).into()),
            _ => HubCallError::NotSent(named(&self.addr, e)),
        })
    }

    /// The daemon's advertised feature strings.
    pub fn features(&self) -> &[String] {
        &self.features
    }

    /// The codec this client writes in past the handshake (the module doc's "The codec").
    pub fn codec(&self) -> BodyCodec {
        gateway_codec(&self.features)
    }

    /// The scope this connection authenticated under.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The daemon's address as given to the link.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// Whether this client may still send: `false` once an exchange failed mid-frame.
    pub fn is_usable(&self) -> bool {
        self.unusable.is_none()
    }

    /// Whether the latest [`GatewayClient::fetch`] read at least one reply frame. A link failure with
    /// `false` here, on a connection that had been idle, is a STALE connection (the daemon reaped it) and
    /// not a failed fetch: nothing reached the venue, so repeating the fetch on a fresh connection is safe.
    pub fn heard_a_reply(&self) -> bool {
        self.heard
    }

    /// Whether the latest [`GatewayClient::fetch`] ended on a TIMEOUT: the per-frame stall bound fired
    /// (nothing arrived), or a frame that had begun never finished. **A timeout is never a stale
    /// connection**: a reaped connection fails at once (EOF or a reset), whereas a daemon that read the
    /// request and went quiet may well be spending the venue on it, so a caller that repeats a failed
    /// fetch on a fresh connection must not repeat one that timed out, however little it heard
    /// ([`GatewayClient::heard_a_reply`] is `false` for a stall that fired before the first frame).
    pub fn timed_out(&self) -> bool {
        self.timed_out
    }

    /// **Refuse locally, naming the string**, unless the daemon advertised `feature` — the client leg
    /// of decision 0112: [`HubCallError::NotOffered`]. Nothing has been sent when this fails, and the
    /// message says what to do.
    pub fn require_feature(&self, feature: &str) -> Result<(), HubCallError> {
        if self.features.iter().any(|f| f == feature) {
            return Ok(());
        }
        Err(HubCallError::NotOffered {
            feature: feature.to_string(),
            text: format!(
                "gatewayhub at {} does not advertise {feature:?} — the daemon predates this verb or \
                 was built without the lane; upgrade vike-gatewayhub. Nothing was sent.",
                self.addr
            ),
        })
    }

    /// **The ONE post-handshake exchange for positional verbs**: arm the verb's idle reply bound,
    /// write it, read one response.
    ///
    /// ⚠ Any transport error from the write or the read MARKS THE CLIENT UNUSABLE (the module doc) and
    /// is [`HubCallError::OutcomeUnknown`]; every later call is [`HubCallError::NotSent`]. A connection
    /// whose scope does not admit the verb is [`HubCallError::AccessDenied`], nothing sent. The fetch
    /// family is refused here ([`HubCallError::Protocol`], nothing sent): its reply is many frames and
    /// goes through [`GatewayClient::fetch`]. The daemon's `Response::Error` is a reply, returned as is.
    pub fn exchange(&mut self, request: &Request) -> Result<Response, HubCallError> {
        self.exchange_bounded(request, None)
    }

    /// [`GatewayClient::exchange`] with the reply wait ALSO capped at `cap`: the verb's class bound
    /// ([`reply_wait`]) or `cap`, whichever is SHORTER. For a caller whose own latency budget is
    /// tighter than the class's (the recorder's tick resolves a family with a stop signal waiting
    /// behind it, `crate::resolve::RESOLVE_REPLY_BOUND`). The handshake bound is not narrowed, and a
    /// timeout is the same failure it always is: the client is unusable afterwards.
    pub fn exchange_within(
        &mut self,
        request: &Request,
        cap: Duration,
    ) -> Result<Response, HubCallError> {
        self.exchange_bounded(request, Some(cap))
    }

    fn exchange_bounded(
        &mut self,
        request: &Request,
        cap: Option<Duration>,
    ) -> Result<Response, HubCallError> {
        let verb = request_kind(request);
        if let Some(first) = &self.unusable {
            return Err(HubCallError::NotSent(io::Error::new(
                io::ErrorKind::NotConnected,
                format!(
                    "gatewayhub {} {verb}: not sent — this connection is unusable since {first}; \
                     drop the client and dial a new one",
                    self.addr
                ),
            )));
        }
        if !scope_admits(self.scope, required_scope(request)) {
            return Err(HubCallError::AccessDenied(format!(
                "gatewayhub {} {verb}: not sent — this connection authenticated as {} and the \
                 verb needs more",
                self.addr,
                self.scope.name()
            )));
        }
        let narrowed = |class_bound: Duration| cap.map_or(class_bound, |c| class_bound.min(c));
        let bound = match reply_wait(request) {
            ReplyWait::Lookup => Some(narrowed(self.timings.lookup_reply)),
            ReplyWait::Bounded => Some(narrowed(self.timings.reply_idle)),
            // No gatewayhub verb is client-sized (`reply_wait`); the class would wait for `cap` alone.
            ReplyWait::Unbounded => cap,
            ReplyWait::Progress => {
                return Err(HubCallError::Protocol(
                    format!(
                        "gatewayhub {} {verb}: a progress-framed verb goes through fetch()",
                        self.addr
                    )
                    .into(),
                ));
            }
        };
        self.stream
            .set_read_timeout(bound)
            .map_err(|e| HubCallError::NotSent(named(&self.addr, e)))?;
        let codec = self.codec();
        if let Err(e) =
            write_up_in(&mut self.stream, codec, request, GATEWAY_UP_FRAME_CEILING_BYTES)
        {
            // `InvalidData` is the frame codec's refusal BEFORE the first byte: nothing reached the
            // wire, the stream is in step, and the client stays usable.
            if e.kind() == io::ErrorKind::InvalidData {
                return Err(HubCallError::Protocol(named(&self.addr, e).into()));
            }
            let addr = self.addr.clone();
            let e = legible_stall(&self.addr, e, || {
                format!(
                    "gatewayhub {addr} {verb}: the daemon accepted no request byte for \
                     {REQUEST_WRITE_TIMEOUT:?} (it stopped reading)"
                )
            });
            return Err(HubCallError::OutcomeUnknown(self.mark_unusable(verb, e)));
        }
        match read_capped::<_, Response>(&mut self.stream, GATEWAY_DOWN_FRAME_CEILING_BYTES) {
            Ok(response) => Ok(response),
            Err(e) => {
                let addr = self.addr.clone();
                let e = legible_stall(&self.addr, e, || {
                    let bound = bound.map_or_else(|| "its bound".to_string(), |b| format!("{b:?}"));
                    format!(
                        "gatewayhub {addr} {verb}: no reply byte for {bound} — the link is dead or \
                         the daemon is wedged; this connection is not reused"
                    )
                });
                Err(HubCallError::OutcomeUnknown(self.mark_unusable(verb, e)))
            }
        }
    }

    fn mark_unusable(&mut self, verb: &str, e: io::Error) -> io::Error {
        self.unusable = Some(format!("{verb} failed mid-exchange ({e})"));
        e
    }

    /// `GatewayStatus` → the daemon's status report (names and counters, never values). Refuses locally,
    /// naming `gateway_status`, when the daemon does not advertise it.
    pub fn status(&mut self) -> Result<GatewayStatusReport, HubCallError> {
        self.require_feature(FEATURE_GATEWAY_STATUS)?;
        match self.exchange(&Request::GatewayStatus)? {
            Response::StatusIs(report) => Ok(*report),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => Err(unexpected(&self.addr, "StatusIs", &other)),
        }
    }

    /// `Status` → the daemon's status block, the one every hub answers. Refuses locally, naming
    /// `daemon_status`, when the daemon does not advertise it.
    pub fn daemon_status(
        &mut self,
    ) -> Result<vike_hub_protocol::status::DaemonStatus, HubCallError> {
        self.require_feature(vike_hub_protocol::features::FEATURE_DAEMON_STATUS)?;
        match self.exchange(&Request::Status)? {
            Response::Status(status) => Ok(*status),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => Err(unexpected(&self.addr, "Status", &other)),
        }
    }

    /// `CredentialsChanged` → the route keys of the sessions the daemon reconnected on the store's credentials of
    /// `account` (empty: it runs none of that account). Only the row id is sent, never a value. Refuses locally,
    /// naming `gateway_credentials_changed`, when the daemon does not advertise it.
    pub fn credentials_changed(&mut self, account: i64) -> Result<Vec<String>, HubCallError> {
        self.require_feature(FEATURE_GATEWAY_CREDENTIALS_CHANGED)?;
        match self.exchange(&Request::CredentialsChanged { account })? {
            Response::CredentialsReloaded { reconnected } => Ok(reconnected),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => Err(unexpected(&self.addr, "CredentialsReloaded", &other)),
        }
    }

    /// `Ping` → `Pong`.
    pub fn ping(&mut self) -> Result<(), HubCallError> {
        match self.exchange(&Request::Ping)? {
            Response::Pong => Ok(()),
            other => Err(unexpected(&self.addr, "Pong", &other)),
        }
    }

    /// **One fetch**: write `Fetch` (or `FetchCredentialed`), then read the progress / page /
    /// terminal sequence, reassembling the pages.
    ///
    /// * Local refusals send nothing: a daemon that does not advertise the lane's feature, the
    ///   progress contract or (credentialed) the venue, and a connection whose scope does not admit
    ///   the verb ([`required_scope`]).
    /// * The idle bound is per FRAME: `max(fetch_stall_floor, 3 × next_in_ms)` of the latest
    ///   [`Response::FetchProgress`]; any frame resets it, so a fetch that keeps emitting frames runs
    ///   as long as the in-process one would. Before the first frame the bound is
    ///   `max(floor, 3 × PROGRESS_EVERY)`.
    /// * `should_stop`, when given, is polled every `fetch_probe_slice` while waiting. On `true` the
    ///   client writes `FetchCancel`, drops the connection and returns [`FetchError::Cancelled`] —
    ///   faster than a chunk boundary, and a dropped connection cancels the daemon's work anyway.
    ///   The wait is a `peek`, never a timed-out frame read, so a probe tick can never desync the
    ///   stream.
    ///
    /// The client stays usable after a terminal frame, and is unusable after any link error or cancel.
    pub fn fetch(
        &mut self,
        what: &FetchWhat,
        credentialed: bool,
        should_stop: Option<&dyn Fn() -> bool>,
    ) -> Result<FetchReply, FetchError> {
        self.next_rid += 1;
        self.heard = false;
        self.timed_out = false;
        let rid = self.next_rid;
        let request = if credentialed {
            Request::FetchCredentialed { rid, what: what.clone() }
        } else {
            Request::Fetch { rid, what: what.clone() }
        };
        let verb = request_kind(&request);
        if let Some(first) = &self.unusable {
            return Err(self.link_error(format!(
                "{verb}: not sent — this connection is unusable since {first}"
            )));
        }
        let mut needed = vec![what.feature(), FEATURE_GATEWAY_FETCH_PROGRESS];
        if credentialed {
            needed.push(FEATURE_GATEWAY_FETCH_CREDENTIALED);
        }
        for feature in needed {
            if let Err(e) = self.require_feature(feature) {
                return Err(FetchError::Link(e.to_string().into()));
            }
        }
        if credentialed && let FetchWhat::Klines { venue, .. } = what {
            let served = advertised_credentialed_data_venues(&self.features);
            if !served.iter().any(|v| v == venue) {
                return Err(FetchError::Link(
                    format!(
                        "gatewayhub at {} does not advertise {:?} — it holds no credential for \
                     {venue} history. Nothing was sent.",
                        self.addr,
                        credentialed_data_venue_feature(venue)
                    )
                    .into(),
                ));
            }
        }
        if !scope_admits(self.scope, required_scope(&request)) {
            return Err(self.link_error(format!(
                "{verb}: not sent — this connection authenticated as {} and the verb needs more",
                self.scope.name()
            )));
        }
        let codec = self.codec();
        if let Err(e) =
            write_up_in(&mut self.stream, codec, &request, GATEWAY_UP_FRAME_CEILING_BYTES)
        {
            if e.kind() == io::ErrorKind::InvalidData {
                return Err(self.link_error(format!("{verb}: {e}")));
            }
            let e = self.mark_unusable(verb, e);
            return Err(self.link_error(format!("{verb}: the request could not be written: {e}")));
        }

        let floor = self.timings.fetch_stall_floor;
        let slice = self.timings.fetch_probe_slice;
        let mut gap = stall_bound(floor, PROGRESS_EVERY.as_millis() as u64);
        let mut last = Instant::now();
        let mut assembler = FetchAssembler::new(rid);
        loop {
            // 1. Wait until a frame has BEGUN, polling the stop probe between slices.
            loop {
                if let Some(stop) = should_stop
                    && stop()
                {
                    let _ = write_frame_as(&mut self.stream, codec, &Request::FetchCancel { rid });
                    self.unusable = Some(format!("{verb} {rid} was cancelled by the caller"));
                    let _ = self.stream.shutdown(Shutdown::Both);
                    return Err(FetchError::Cancelled);
                }
                let waited = last.elapsed();
                if waited >= gap {
                    self.timed_out = true;
                    self.unusable = Some(format!("{verb} {rid} went silent"));
                    let _ = self.stream.shutdown(Shutdown::Both);
                    return Err(self.link_error(format!(
                        "{verb} {rid}: no frame for {waited:?} (the bound is {gap:?}) — the link is \
                         dead or the daemon is wedged"
                    )));
                }
                let remaining = gap - waited;
                let wait = if should_stop.is_some() { remaining.min(slice) } else { remaining };
                if let Err(e) =
                    self.stream.set_read_timeout(Some(wait.max(Duration::from_millis(1))))
                {
                    return Err(self.fail(verb, rid, e));
                }
                let mut probe = [0u8; 1];
                match self.stream.peek(&mut probe) {
                    Ok(0) => {
                        self.unusable = Some(format!("{verb} {rid} lost its connection"));
                        return Err(self.link_error(format!(
                            "{verb} {rid}: the daemon closed the connection mid-fetch"
                        )));
                    }
                    Ok(_) => break,
                    Err(e) if is_timeout(&e) || e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(self.fail(verb, rid, e)),
                }
            }
            // 2. Read the whole frame. Its bytes are on the way: the per-syscall bound is generous.
            if let Err(e) = self.stream.set_read_timeout(Some(floor)) {
                return Err(self.fail(verb, rid, e));
            }
            let response = match read_capped::<_, Response>(
                &mut self.stream,
                GATEWAY_DOWN_FRAME_CEILING_BYTES,
            ) {
                Ok(r) => r,
                Err(e) => return Err(self.fail(verb, rid, e)),
            };
            last = Instant::now();
            self.heard = true;
            match response {
                Response::FetchProgress(p) if p.rid == rid => {
                    gap = stall_bound(floor, p.next_in_ms);
                }
                Response::FetchPage { rid: r, page, rows } => {
                    if let Err(why) = assembler.push(r, page, rows) {
                        self.unusable = Some(format!("{verb} {rid} sent a bad page ({why})"));
                        return Err(self.link_error(format!("{verb} {rid}: {why}")));
                    }
                }
                Response::FetchDone { rid: r, pages, rows } if r == rid => {
                    return Ok(FetchReply { assembler, pages, rows });
                }
                Response::FetchFailed { rid: r, failure, refusal_id } if r == rid => {
                    return Err(FetchError::Failed(Response::source_failure(failure, refusal_id)));
                }
                Response::FetchCancelled { rid: r } if r == rid => {
                    self.unusable = Some(format!("{verb} {rid} was cancelled by the daemon"));
                    return Err(self.link_error(format!(
                        "{verb} {rid}: the daemon cancelled the fetch (it is stopping)"
                    )));
                }
                Response::Error(text) => {
                    return Err(FetchError::Failed(SourceError::Fetch(text.into())));
                }
                other => {
                    self.unusable = Some(format!("{verb} {rid} desynced"));
                    return Err(self.link_error(format!(
                        "{verb} {rid}: unexpected {} in a fetch reply",
                        response_kind(&other)
                    )));
                }
            }
        }
    }

    /// A link failure of fetch `rid`: mark the client unusable and render it.
    fn fail(&mut self, verb: &str, rid: u64, e: io::Error) -> FetchError {
        self.timed_out |= is_timeout(&e);
        self.unusable = Some(format!("{verb} {rid} failed ({e})"));
        self.link_error(format!("{verb} {rid}: {e}"))
    }

    fn link_error(&self, msg: String) -> FetchError {
        FetchError::Link(format!("gatewayhub {}: {msg}", self.addr).into())
    }

    /// Open a `stream` session for `venue`, consuming this client: the connection becomes a
    /// [`StreamConnection`] and is the caller's to read.
    ///
    /// Refuses locally, naming the string, when the daemon does not advertise `gateway_data` or the venue's
    /// `market_data_venue=` entry; a daemon-side refusal ([`Response::Error`]) is a
    /// [`HubCallError::Refused`] carrying the daemon's text unchanged, inside the `io::Error` the tube's
    /// opener contract takes.
    pub fn open_data(self, venue: &str) -> io::Result<StreamConnection> {
        self.open_stream(venue, &StreamAsk::default())
    }

    /// [`GatewayClient::open_data`] with what a strategy-lane session may add (`ask`): a network, a
    /// credentialed venue (the venue is then checked against `cs_venue=`, and this connection must be
    /// `Scope::Write`) and a tick pump (`gateway_feed_tick` required).
    ///
    /// Every check is LOCAL and names the string: a daemon that does not advertise `stream_network`
    /// would ignore the unknown field and open the main network, so a network is never sent to one.
    pub fn open_stream(mut self, venue: &str, ask: &StreamAsk) -> io::Result<StreamConnection> {
        self.require_tcp("a data stream")?;
        self.require_feature(FEATURE_GATEWAY_DATA)?;
        let (served, entry) = if ask.credentialed {
            (advertised_cs_venues(&self.features), cs_venue_feature(venue))
        } else {
            (advertised_market_data_venues(&self.features), market_data_venue_feature(venue))
        };
        if !served.iter().any(|v| v == venue) {
            return Err(HubCallError::NotOffered {
                text: format!(
                    "gatewayhub at {} does not advertise {entry:?} — it serves no live stream for                      {venue}. Nothing was sent.",
                    self.addr,
                ),
                feature: entry,
            }
            .into());
        }
        // The word becomes the wire's venue here, once; one a newer daemon advertises and this build has no venue
        // for cannot be written.
        let Some(typed) = vike_model::Venue::from_word(venue) else {
            return Err(HubCallError::NotOffered {
                text: format!(
                    "gatewayhub at {} advertises {entry:?}, a venue this build does not know. Nothing was \
                     sent.",
                    self.addr,
                ),
                feature: entry,
            }
            .into());
        };
        if ask.credentialed && self.scope != Scope::Write {
            return Err(HubCallError::AccessDenied(format!(
                "gatewayhub at {}: the credentialed stream of {venue} needs a control-scope \
                 connection (this one is {}). Nothing was sent.",
                self.addr,
                self.scope.name()
            ))
            .into());
        }
        if ask.network.is_some() {
            self.require_feature(FEATURE_GATEWAY_STREAM_NETWORK)?;
        }
        if ask.pump {
            self.require_feature(FEATURE_GATEWAY_FEED_TICK)?;
        }
        let open = Request::DataOpen { venue: typed, network: ask.network.clone() };
        match self.exchange(&open)? {
            Response::DataOpened { session, epoch, heartbeat_ms } => {
                self.stream.set_write_timeout(Some(crate::proto::GATEWAY_STREAM_WRITE_TIMEOUT))?;
                let stream = self.stream.into_tcp().map_err(|_| unix_refused("a data stream"))?;
                Ok(StreamConnection {
                    stream,
                    session,
                    epoch,
                    heartbeat: stated_heartbeat(heartbeat_ms),
                    delivery_class: self.features.iter().any(|f| f == FEATURE_GATEWAY_STREAM_CLASS),
                    funding: self.features.iter().any(|f| f == FEATURE_GATEWAY_STREAM_FUNDING),
                    bar_fill: self.features.iter().any(|f| f == FEATURE_GATEWAY_STREAM_BAR_FILL),
                    // The session's frames up are in this connection's codec, and the daemon writes its frames down
                    // in it too (the ticks as keyed binary bodies, with no ask).
                    codec: gateway_codec(&self.features),
                })
            }
            Response::Error(text) => {
                Err(HubCallError::Refused { id: None, text, error: None }.into())
            }
            // The refusal frame, decided by its id: the session cap is a `StreamOpenCapped`.
            Response::Refused(refusal) => Err(crate::refusals::open_refused(refusal)),
            other => Err(unexpected(&self.addr, "DataOpened", &other).into()),
        }
    }

    /// Open an options `feed`, consuming this client; see [`GatewayClient::open_data`]. A daemon-side
    /// refusal ([`Response::Error`]) is [`HubCallError::Refused`].
    pub fn open_options_feed(
        mut self,
        spec: &OptionsFeedSpec,
    ) -> Result<FeedOptionsStream, HubCallError> {
        self.require_tcp("an options feed")?;
        self.require_feature(FEATURE_GATEWAY_OPTIONS)?;
        match self.exchange(&Request::OptionsFeedOpen { feed: spec.clone() })? {
            Response::OptionsFeedOpened { epoch, heartbeat_ms } => {
                // The daemon has opened the feed: a socket option refused now is not "not sent".
                self.stream
                    .set_write_timeout(Some(crate::proto::GATEWAY_STREAM_WRITE_TIMEOUT))
                    .map_err(|e| HubCallError::OutcomeUnknown(named(&self.addr, e)))?;
                let stream = self
                    .stream
                    .into_tcp()
                    .map_err(|_| HubCallError::OutcomeUnknown(unix_refused("an options feed")))?;
                Ok(FeedOptionsStream { stream, epoch, heartbeat: stated_heartbeat(heartbeat_ms) })
            }
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => Err(unexpected(&self.addr, "OptionsFeedOpened", &other)),
        }
    }

    /// **Open the `grid_changes` class** (decision 0337), consuming this client: on success the connection is a
    /// [`GridChangesStream`]. Refuses locally, naming the string, when the daemon does not advertise
    /// [`FEATURE_GATEWAY_GRID_CHANGES`]; nothing is sent. A daemon-side refusal ([`Response::Error`]) is
    /// [`HubCallError::Refused`].
    pub fn open_grid_changes(mut self) -> Result<GridChangesStream, HubCallError> {
        self.require_feature(FEATURE_GATEWAY_GRID_CHANGES)?;
        match self.exchange(&Request::GridChangesOpen)? {
            Response::GridChangesOpened { heartbeat_ms } => {
                let heartbeat = stated_heartbeat(heartbeat_ms);
                // The daemon has opened the class: a socket option refused now is not "not sent".
                let unknown = |e| HubCallError::OutcomeUnknown(named(&self.addr, e));
                self.stream
                    .set_write_timeout(Some(crate::proto::GATEWAY_STREAM_WRITE_TIMEOUT))
                    .map_err(unknown)?;
                self.stream
                    .set_read_timeout(Some(GATEWAY_STREAM_READ_FLOOR.max(heartbeat * 3)))
                    .map_err(unknown)?;
                Ok(GridChangesStream {
                    stream: self.stream,
                    codec: gateway_codec(&self.features),
                    heartbeat,
                })
            }
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => Err(unexpected(&self.addr, "GridChangesOpened", &other)),
        }
    }

    /// Open a `trade` lease, consuming this client: on success the connection becomes a
    /// [`TradeLeaseStream`] and is the caller's to read and write.
    ///
    /// Refuses locally, naming the string, when the daemon does not advertise `gateway_trade`, `gateway_lease`,
    /// the venue's `trade_venue=` entry, or (a resume) `gateway_trade_cursor`; nothing is sent. The daemon's
    /// own answers keep their shape: [`TradeLeaseOpenError::LeaseHeld`], [`TradeLeaseOpenError::Refused`].
    pub fn open_trade(
        mut self,
        args: &TradeOpenArgs,
    ) -> Result<TradeLeaseStream, TradeLeaseOpenError> {
        self.require_feature(FEATURE_GATEWAY_TRADE)?;
        self.require_feature(FEATURE_GATEWAY_LEASE)?;
        if args.resume.is_some() {
            self.require_feature(FEATURE_GATEWAY_TRADE_CURSOR)?;
        }
        // A daemon of the text phase cannot read a keys-only lease (decision 0317's N5″ amendment): refused by name.
        if !trade_order_keys(&self.features) {
            return Err(TradeLeaseOpenError::Link(HubCallError::NotOffered {
                text: format!(
                    "gatewayhub at {} does not speak order keys (update it: deploy both hubs from one \
                     commit). Nothing was sent.",
                    self.addr
                ),
                feature: FEATURE_GATEWAY_TRADE_ORDER_KEYS.into(),
            }));
        }
        let venue = args.account.venue.word();
        if !advertised_trade_venues(&self.features).iter().any(|served| served == venue) {
            let feature = trade_venue_feature(venue);
            return Err(TradeLeaseOpenError::Link(HubCallError::NotOffered {
                text: format!(
                    "gatewayhub at {} does not advertise {feature:?} - it carries no trade adapter \
                     for {venue}. Nothing was sent.",
                    self.addr
                ),
                feature,
            }));
        }
        let open = Request::TradeOpen {
            client_id: args.client_id.clone(),
            venue: args.account.venue,
            account: args.account.label,
            tier: args.tier,
            resume: args.resume,
            takeover: args.takeover,
            row: args.row,
        };
        match self.exchange(&open)? {
            Response::TradeOpened(opened) => {
                // The daemon has opened the lease: a socket option refused now is not "not sent".
                let unknown = |e| HubCallError::OutcomeUnknown(named(&self.addr, e));
                self.stream
                    .set_write_timeout(Some(GATEWAY_TRADE_WRITE_TIMEOUT))
                    .map_err(unknown)?;
                self.stream.set_read_timeout(None).map_err(unknown)?;
                let heartbeat = stated_trade_heartbeat(opened.heartbeat_ms);
                Ok(TradeLeaseStream {
                    stream: self.stream,
                    opened,
                    heartbeat,
                    features: self.features,
                })
            }
            Response::LeaseHeld { holder_key_id, since_ms } => {
                Err(TradeLeaseOpenError::LeaseHeld { holder_key_id, since_ms })
            }
            Response::TradeRefused { block_word, text } => {
                Err(TradeLeaseOpenError::Refused { block_word, text })
            }
            Response::Error(text) => Err(TradeLeaseOpenError::Daemon(text)),
            other => Err(unexpected(&self.addr, "TradeOpened", &other).into()),
        }
    }
}

/// A response variant's name, for a desync message — never its payload.
pub fn response_kind(r: &Response) -> &'static str {
    match r {
        Response::Pong => "Pong",
        Response::Error(_) => "Error",
        Response::DataOpened { .. } => "DataOpened",
        Response::OptionsFeedOpened { .. } => "OptionsFeedOpened",
        Response::FetchProgress(_) => "FetchProgress",
        Response::FetchPage { .. } => "FetchPage",
        Response::FetchDone { .. } => "FetchDone",
        Response::FetchFailed { .. } => "FetchFailed",
        Response::FetchCancelled { .. } => "FetchCancelled",
        Response::CatalogDescribed { .. } => "CatalogDescribed",
        Response::OptionsReplied(_) => "OptionsReplied",
        Response::FamilyResolved { .. } => "FamilyResolved",
        Response::PresenceIs { .. } => "PresenceIs",
        Response::StatusIs(_) => "StatusIs",
        Response::ArmingTable(_) => "ArmingTable",
        Response::PreflightLegs { .. } => "PreflightLegs",
        Response::CredentialsReloaded { .. } => "CredentialsReloaded",
        Response::CredentialWritten { .. } => "CredentialWritten",
        Response::Registration { .. } => "Registration",
        Response::TradeOpened(_) => "TradeOpened",
        Response::LeaseHeld { .. } => "LeaseHeld",
        Response::TradeRefused { .. } => "TradeRefused",
        Response::Refused(_) => "Refused",
        Response::Status(_) => "Status",
        Response::GridChangesOpened { .. } => "GridChangesOpened",
    }
}

/// The error for a reply of the wrong kind: the two ends do not speak alike ([`HubCallError::Protocol`]).
pub fn unexpected(addr: &str, wanted: &str, got: &Response) -> HubCallError {
    HubCallError::Protocol(
        format!("gatewayhub {addr}: expected {wanted}, got {}", response_kind(got)).into(),
    )
}
