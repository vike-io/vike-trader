//! Live IG market data on the ONE market-data engine (`vike_bridge_core::data_client::bus::engine`'s
//! `DataClientBusEngine`, decision 0333) over [`DataClientSpecIg`], this venue's half of it, over a transport no other
//! venue has: Lightstreamer TLCP 2.1.0 spoken RAW over the shared tungstenite WS stack (`Sec-WebSocket-Protocol:
//! TLCP-2.1.0.lightstreamer.com` — no Lightstreamer client crate, per the one-transport-stack rule). The pure codec is
//! [`crate::feed::decode::lightstreamer`]; the field normalizers are [`crate::feed::decode`]; this module and
//! [`crate::feed::link`] hold the session, the ladders and the watches. A session's client is the engine's
//! `DataClientBusClient`, on the account's one engine the gatewayhub keeps.
//!
//! **Verbs served** (declared caps `{bars, quotes}` — see `vike_venues::venue_caps::IG`). A subscription names the
//! USER name (`EURUSD`, decision 0290), which keys every sink call and status; the item IG is asked for is the epic
//! of its KEPT row (`crate::epic`), and a name with no row is refused in words on the caller's thread, nothing dialled:
//! - `subscribe_quotes` → `PRICE:{accountId}:{epic}` on the `Pricing` data adapter (MERGE, snapshot)
//!   → `DataClientSink::quote`, stamped at receipt. L1 only — the ladder's top tier; `book`/`depth` stay refusable.
//!   ⚠ `MARKET:{epic}` is gone (IG answers every ask `REQERR,1,21,Invalid group`); see
//!   [`crate::feed::decode`] for what the replacement item needs.
//! - `subscribe_bars` → `CHART:{epic}:{scale}` (MERGE, snapshot) → `forming_bar` and `close_bar` (each candle's close
//!   ticks the bar-close cache ahead of it, the engine's one emission). Streaming scales only
//!   ([`crate::feed::decode::ig_scale`]: 1s/1m/5m/1h); other intervals are a `Subscribe` refusal naming the set, on the
//!   caller's thread. ⚠ NO REST seed before streaming, deliberately: IG meters `/prices` on a weekly per-account
//!   allowance (~10k points), which an auto-seed on every chart open would silently burn — a chart fills from the first
//!   live close forward (the hyperliquid convention). `trades`, `book` and `depth` are refused by the engine's client
//!   through `vike_data::require_live_verb`: IG is a dealer venue with no public trade tape and no ladder.
//!
//! **One login and one socket for the whole client** (decision 0202: IG's FAQ asks a client not to hold several
//! concurrent connections, since that may get the API key suspended). The engine gives the venue ONE connection for
//! every class (`DataClientBusVenue::ONE_CONNECTION`, the gatewayhub's `IG_ROW`: `max_connections` 1, quotes and
//! candles each on its own number, 40 together, IG's per connection), and every stream is a `control LS_op=add` on its
//! session. The engine's dial is the link's ([`crate::feed::link`]): one REST login, cached across reconnects, the
//! WebSocket, and the `create_session` handshake; the session's stream numbers its subscriptions and names each line's
//! stream, so the engine routes it by its own name. A refused, silent or stalled subscription costs a `delete` and a new
//! `add` on the session, and only a connection that really ends is dialled again.
//!
//! **A refused subscribe is not a dropped socket, and nothing is redialled at the pump's fixed 3 s for ever.** A
//! `REQERR` answering an `add` is IG's verdict on the item (group, epic, schema or adapter): that stream alone is
//! `Stale` (IG answered, so it is no gap: the engine's `RefusedFor`) and asked again after its own ladder
//! ([`Refusals`], [`refusal_wait`]: 6 s doubling to 10 min, a minute for a stream that has been live in its first few
//! refusals). The CONNECTION has a ladder of its own, held in the engine's dial (`DataClientBusVenue::dial_hold`): every
//! ended session (a `CONERR`, a refused login, an `END`, a `LOOP`, a dial or read failure) counts into one run, whose
//! next dial waits on top of the pump's fixed 3 s; the CEILING depends on the kind of the latest failure
//! ([`failure_cap`]: a REFUSAL, a `CONERR` that is a verdict or a login refused for its credentials, climbs to 10 min,
//! a plain TRANSPORT failure to a minute), a refused login waits the longest wait at once (IG's documented lockout), the
//! first `CONERR` or drop of a run is a FREE try, and no dial is made while the FX market is closed on the client's
//! clock (`IgConfig::fx_held_pause`, owner ruling 2026-11-13). The journal is the operator's surface: one `warn` for the
//! first failure of a run and again at every dial at the longest wait ([`Refusals::say`]), one `info` when the run
//! recovers.
//!
//! **What a refusal says: `Stale`, never a gap** ([`refused_says`], decision 0336). A session IG ANSWERED (a `CONERR`
//! that is a verdict, a login refused for its credentials) ends in the engine's answered word, and a refused `add` is
//! the stream's `Stale`; a transport end (a dial or read failure, an `END`, a `LOOP`, the idle bound) is the
//! `GapStart` the node's connection dead-man counts. A stream that was live keeps the gap its first transport end
//! opened; a `CONERR` ending a session that delivered is a transport end (the link was up and went).
//!
//! **An acknowledged item can still be dead, and a live one can stop** ([`Silence`]). A SUBOK proves nothing about data:
//! a quote stream with no update [`SILENT_AFTER`] behind its ack is `Stale` (the engine's freshness, armed at the ack;
//! the journal says so once). And once updates have flowed, a quote stream that keeps getting `PROBE`s and no updates
//! while its `DLG_FLAG` says the market is open ([`STALLED_AFTER`], doubled per stall the market did not answer by
//! moving) is called stalled: the engine says `GapStart` and subscribes it again in place, alone, and its fresh
//! snapshot closes the gap (`DataClientBusVenue::voice`'s stall watch, gated on this venue's own watch).
//!
//! **Sessions and tokens.** The link logs in with [`crate::transport::IgSession::login`] (the crate's ONE login path)
//! and caches the CST/XST pair across reconnects; the first `CONERR` of a run (and a later one, once the pair is
//! [`RELOGIN_AFTER`] old) drops the cache so the next dial re-logs-in with fresh tokens. Cost: ONE IG REST session and
//! ONE Lightstreamer socket per account however many epics and bar intervals it streams, renewed only on failure. The
//! exec stream, the reconcile client and the facts lane are other sessions of the same key and are not folded in.

pub mod decode;
pub(crate) mod link;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDial, DataClientBusEnd, DataClientBusEngine,
    DataClientBusFrame, DataClientBusRefused, DataClientBusStall, DataClientBusStream,
    DataClientBusVenue, DataClientBusVoice, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket::WebsocketSessionUserStreamTungstenite;
use vike_bridge_core::websocket_session::market::{
    WebsocketSessionMarketOptions, WebsocketSessionMarketStream,
    WebsocketSessionMarketStreamTungstenite,
};
use vike_bridge_core::websocket_session::spec;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_marketdata::{L2Book, Symbol, TickQuote};
use vike_transport::websocket::{WsSocket, configure_websocket_stream};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;
use vike_venues::venue_timings;
use vike_venues::venue_timings::{VenueTimingsDepth, VenueTimingsReconnect, VenueTimingsValue};

use crate::config::IgConfig;
use crate::feed::decode::lightstreamer::{
    LS_WEBSOCKET_SUBPROTOCOL, LightstreamerFrame, create_session_request, parse_frame,
};
use crate::feed::decode::{CandleEvent, CandleFold, QuoteFold, chart_item, ig_scale};
use crate::feed::link::LightstreamerLink;

const VENUE: vike_model::Venue = vike_model::Venue::Ig;
/// The one route of the client's connection: the link dials the endpoint its login names, so the route is a name.
const ROUTE: &str = "ig";
/// Wall-clock budget for the create_session → CONOK handshake inside the dial: the market lane's `handshake_timeout`
/// in `vike_venues::venue_timings::IG`. It is the one market-lane fact the venue's `pump_spec` row cannot carry (the
/// pump's replayed-subscribe-frame shape cannot express a deadline inside the dial); every other IG market knob is that
/// row's.
const HANDSHAKE_BUDGET: Duration = venue_timings::IG.market().handshake_timeout();
/// The session's socket poll: how soon a `control` the engine queued goes out, and how soon a stop is seen. The pump
/// row's 2 s read would hold an `add` that long on a quiet session (IG's `PROBE` comes every 5 s).
const LINK_POLL: Duration = Duration::from_millis(250);

/// IG serves no book, so the engine reads this depth row only for a lifted refusal's backoff, which IG never says (a
/// `REQERR` waits on the stream's own ladder); its numbers are the pump row's.
const NO_BOOK: VenueTimingsDepth = VenueTimingsDepth {
    idle_threshold: VenueTimingsValue::secs(60, "ig serves no book: the pump row's idle bound"),
    freshness_threshold: VenueTimingsValue::secs(
        60,
        "ig serves no book: the pump row's idle bound",
    ),
    reseed_interval: None,
    backoff: VenueTimingsValue::secs(3, "ig serves no book: the pump row's fixed redial"),
};

/// IG's half of the one market-data engine: the account's login shape and the client's state the engine's dial, reader
/// and decoders share ([`IgShared`]). The client is the engine's `DataClientBusClient` over [`Self::engine`].
pub struct DataClientSpecIg {
    shared: Arc<IgShared>,
}

/// What the dial, the session's stream and the venue half share: the account's ONE login ([`LightstreamerLink`]), the
/// ladder of each subscription and the watch of each quote stream.
pub(crate) struct IgShared {
    /// The SAME login shape the exec side uses ([`crate::load_ig_config_from`]): the link opens its own session from it
    /// and never shares the exec side's.
    pub(crate) config: IgConfig,
    timing: Timing,
    /// The client's ONE login and the ladder of its one connection.
    pub(crate) link: LightstreamerLink,
    /// The user name each wire name was asked under (a frame names its stream by the wire name).
    names: Mutex<HashMap<String, Symbol>>,
    /// Each subscription's ladder of refused `add`s, by its wire name.
    refusals: Mutex<HashMap<String, Refusals>>,
    /// Each quote stream's watch, by its user name.
    watches: Mutex<HashMap<Symbol, QuoteWatch>>,
}

/// A quote stream's watch ([`Silence`]) and whether its `add` is on the live session (only then is it judged).
#[derive(Default)]
struct QuoteWatch {
    silence: Silence,
    added: bool,
}

/// How long a stream waits before it is called silent, and before its first re-ask after a refusal.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    /// SUBOK to the first update, on the quote lane: see [`Silence`].
    silent_after: Duration,
    /// [`REFUSED_FIRST_WAIT`].
    refused_first_wait: Duration,
    /// The wait after a login IG answered with a credentials error: [`REFUSED_MAX_WAIT`] in production.
    credentials_wait: Duration,
    /// The quote lane's quiet bound once updates have flowed: [`STALLED_AFTER`] in production.
    stalled_after: Duration,
    /// How old a cached login must be before a later `CONERR` of the same run may drop it again:
    /// [`RELOGIN_AFTER`] in production.
    relogin_after: Duration,
    /// The shared pump's fixed wait before it dials a lane again. `None` in production: the `ig` row of
    /// `vike_bridge_core::websocket_session::spec` (3 s) is used as it stands; only [`DataClientSpecIg::with_test_redial`] sets it.
    redial: Option<Duration>,
}

/// Measured on the demo gateway (2026-10-19): a served `PRICE` item delivers its snapshot right behind the
/// SUBOK (every epic asked had an update within the second), and the one that never will (the wrong adapter)
/// delivers nothing but `PROBE`. Fifteen seconds is generous for the first and quick for the second.
const SILENT_AFTER: Duration = Duration::from_secs(15);

/// How long a quote lane whose updates HAVE been flowing may go without one, while its `DLG_FLAG` says the
/// market is open, before the lane is called stalled and redialed (see [`Silence::stalled`]). Derived from the
/// cadence measured on the demo gateway (2026-10-19, FX week, `ig_pricing_stream_probe`): the slowest of three
/// epics gave 7 updates in 8 s (EURUSD), the busiest ~3 a second, and `PRICE` sends an update whenever
/// `TIMESTAMP` moves, price or not. Thirty seconds is about 27 times the slowest mean gap and half the 60 s a
/// quote may age at the price tap (`crates/vike-core/src/runtime/config.rs`'s `MAX_PRICE_AGE`), so a
/// redial (a WebSocket handshake and a fresh snapshot, ~4 s with the pump's 3 s) lands before consumers go
/// blind. Quiet hours and the weekend were NOT measured: [`STALLED_MAX`] bounds what that ignorance can cost.
const STALLED_AFTER: Duration = Duration::from_secs(30);

/// The most [`STALLED_AFTER`] ever stretches to. Every stall that is not followed by a LIVE update (one beyond
/// the snapshot the redial itself delivers) doubles the bound for the next, so a market that is flagged open
/// but sends nothing (unmeasured: the weekend) costs a redial at 30 s, 1 min, 2 min ... and then one every half
/// hour (about 48 a day), not one every 33 s.
const STALLED_MAX: Duration = Duration::from_secs(30 * 60);

/// How old the cached login must be before a LATER `CONERR` of a run may drop it again. IG's own figures
/// disagree on a token's life (the FAQ: 12 hours sliding; the REST guide: 6 hours sliding to 72 at most) and
/// nothing here measured it; a run that never delivers (a lane refused or silent for hours) must still replace
/// a login that has outlived its token, and 30 minutes keeps that to at most 48 `POST /session` a day per lane,
/// against the one per attempt a drop on every `CONERR` costs.
const RELOGIN_AFTER: Duration = Duration::from_secs(30 * 60);

const PRODUCTION_TIMING: Timing = Timing {
    silent_after: SILENT_AFTER,
    refused_first_wait: REFUSED_FIRST_WAIT,
    credentials_wait: REFUSED_MAX_WAIT,
    stalled_after: STALLED_AFTER,
    relogin_after: RELOGIN_AFTER,
    redial: None,
};

/// **What a session IG refused says** (decision 0336): the end word every gap it opens is said in. IG ANSWERED a
/// `CONERR` that is a verdict and a login refused for its credentials (and a refused `add`, which the engine says as the
/// stream's `Stale` itself): the link is up and the streams have no data, so `Answered`, which says `Stale` and which the
/// node's connection dead-man never counts; a mistyped epic or a bad password cannot cancel and halt the venue after the
/// grace. Anything else (a dial or read failure, an `END`, a `LOOP`, a `CONERR` that is no verdict) is a transport end:
/// `GapStart`, the link outage the dead-man counts.
fn refused_says(kind: Kind) -> DataClientBusEnd {
    match kind {
        Kind::Subscribe | Kind::Conerr | Kind::Credentials => DataClientBusEnd::Answered,
        Kind::Dropped => DataClientBusEnd::Transport,
    }
}

/// The `warn` lines of a failure kind: the headline for the FIRST failure of a run, and the one repeated at
/// every dial made at the longest wait.
fn failure_headlines(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Subscribe => (
            "IG refused the market subscription; retrying with a growing wait",
            "IG still refuses the market subscription",
        ),
        Kind::Conerr => (
            "IG refused the Lightstreamer session; reconnecting, and waiting longer if it keeps refusing",
            "IG still refuses the Lightstreamer session",
        ),
        Kind::Credentials => (
            "IG refused the login; retrying only at the longest wait, a refused login is not cured by repeating it",
            "IG still refuses the login",
        ),
        Kind::Dropped => {
            ("IG market stream dropped; reconnecting", "IG market stream is still failing")
        }
    }
}

/// Extra wait before the next dial after the FIRST refused subscribe (see [`refusal_wait`]).
const REFUSED_FIRST_WAIT: Duration = Duration::from_secs(6);
/// The longest extra wait between dials of a lane IG keeps refusing: a refused lane costs a full TLS +
/// WS + `create_session` per try, so this is ~140 sessions a day at most, against the ~26,600 a day the
/// shared pump's fixed 3 s made of `MARKET`'s `REQERR 21`. Not infinite: a refusal an operator cures at
/// IG (a permission, a streaming entitlement) heals without a restart.
const REFUSED_MAX_WAIT: Duration = Duration::from_secs(600);
/// The longest extra wait for a lane that HAS been live, during its first [`LIVE_TRANSIENT_STREAK`] refusals
/// in a row: a refusal after quotes were flowing is more likely a blip than a verdict, and a lane that may
/// hold a position must not go dark for ten minutes over one.
const LIVE_REFUSED_MAX_WAIT: Duration = Duration::from_secs(60);
/// How many refusals in a row a lane that has been live is treated as transient (waits capped at
/// [`LIVE_REFUSED_MAX_WAIT`]) before it backs off like a lane that never was: about four minutes of quick
/// retries, then the standing-refusal cadence (and its log lines) of a never-live lane.
const LIVE_TRANSIENT_STREAK: u32 = 6;

/// The longest extra wait after a plain TRANSPORT failure (a dial failure, a drop, an `END`, a `LOOP`, an ack
/// or idle timeout, a `CONERR` that is not a refusal), whatever the lane was: the same ladder as a refusal
/// (`first`, doubling) but never past a minute, because a lane that was live must not go dark for ten minutes
/// after a long network outage. That is still ~1,400 dials a day against the ~26,600 of the pump's fixed 3 s.
const TRANSPORT_MAX_WAIT: Duration = Duration::from_secs(60);

/// The extra wait before a dial that follows `streak` consecutive failed sessions of kind `kind` (the latest of
/// the run; `0` = the last session delivered, no extra wait). It rides on top of the shared pump's own fixed
/// backoff (the `ig` row of `vike_bridge_core::websocket_session::spec`, a shared home that stays as it is): `first`, twice
/// that, four times ... up to [`failure_cap`]. `first` is [`REFUSED_FIRST_WAIT`] in production.
fn refusal_wait(kind: Kind, streak: u32, ever_live: bool, first: Duration) -> Duration {
    if streak == 0 {
        return Duration::ZERO;
    }
    let doublings = (streak - 1).min(16);
    first.saturating_mul(1 << doublings).min(failure_cap(kind, streak, ever_live))
}

/// The longest [`refusal_wait`] after `streak` failures in a row, by the KIND of the latest one. ⚠ The ceiling
/// follows the LAST failure; the doubling position follows the run: a drop after nine refusals waits a minute
/// (not ten), the refusal after it waits ten minutes again.
/// - a refusal (a `REQERR`, a refusing `CONERR`): a minute for a lane that has been live during its first
///   [`LIVE_TRANSIENT_STREAK`] failures (a blip after quotes flowed is not a verdict), ten minutes otherwise;
/// - a login refused for its credentials: [`REFUSED_MAX_WAIT`] (the wait itself is [`Refusals::wait`]'s);
/// - a plain transport failure: [`TRANSPORT_MAX_WAIT`], always.
fn failure_cap(kind: Kind, streak: u32, ever_live: bool) -> Duration {
    match kind {
        Kind::Dropped => TRANSPORT_MAX_WAIT,
        Kind::Credentials => REFUSED_MAX_WAIT,
        Kind::Subscribe | Kind::Conerr => {
            if ever_live && streak <= LIVE_TRANSIENT_STREAK {
                LIVE_REFUSED_MAX_WAIT
            } else {
                REFUSED_MAX_WAIT
            }
        }
    }
}

/// Is a `CONERR` of this code a REFUSAL (the server's verdict on this client or these credentials: Lightstreamer
/// 1 user/password check failed, 2 adapter set not available, 60/70/71 a client it does not accept, and a code at
/// or below zero, IG's own adapter) or a transient server-side decline (7-11: a session or load limit, new
/// sessions temporarily blocked, streaming unavailable) or a code nobody has seen? Only the first is a
/// refusal; a code that is not named is not a verdict this lane can name, and is never stretched past a minute
/// on a guess.
fn conerr_is_refusal(code: &str) -> bool {
    code.parse::<i32>().is_ok_and(|n| matches!(n, 1 | 2 | 60 | 70 | 71) || n <= 0)
}

/// What a `REQERR` code means, in words (Lightstreamer's client documentation lists 17 and 21-30; a
/// code at or below zero is the venue's own Metadata Adapter speaking, IG's `-1` being "Incorrect
/// instrument setup"). ⚠ IG's `21` does not tell a withdrawn group from an epic it does not know (a
/// bad epic under `MARKET` was `-1` while the group lived, and `21` once it was gone; under `PRICE` a
/// bad epic is `21`), so the words name both.
fn refusal_meaning(code: &str) -> &'static str {
    match code.parse::<i32>() {
        Ok(17) => "the data adapter is not served",
        Ok(21 | 22) => "the item (group or epic) is not served for this session",
        Ok(23) => "a field name of the schema is not served",
        Ok(n) if n <= 0 => {
            "the venue's own adapter refused it (a permission or an instrument setup)"
        }
        _ => "the server refused the subscription",
    }
}

/// What a `CONERR` code means, in words (Lightstreamer's client documentation: 1 the user/password check
/// failed, 2 the adapter set is not available, 7-11 the server's session, load or availability limits,
/// 60/70/71 a client the server does not accept; a code at or below zero is IG's own adapter refusing the
/// session). The number is the evidence: the words are a reading of the documented table.
fn conerr_meaning(code: &str) -> &'static str {
    match code.parse::<i32>() {
        Ok(1) => "the user/password check failed (the session tokens may have expired)",
        Ok(2) => "the adapter set is not available",
        Ok(7..=11) => {
            "the server declined the session (a session or load limit, or streaming unavailable)"
        }
        Ok(60 | 70 | 71) => {
            "this kind of client is not accepted (a client defect, not the account)"
        }
        Ok(n) if n <= 0 => "IG's own adapter refused the session",
        _ => "the server refused the session",
    }
}

/// The memory of a RUN of failures, two of them: each subscription's (a `REQERR` answering its `add`, held by
/// [`IgShared`] per wire name) and the connection's (a `CONERR` refusing the session, a login IG answered with a
/// credentials error, or any other end the shared pump redials at its fixed 3 s, held by
/// `crate::feed::link::LightstreamerLink`), each behind its lock. The same bytes get the same answer, so
/// [`Refusals::wait`] stretches the interval (the first `CONERR` or drop of a run is a free try: the common cause is
/// benign; the ceiling follows the KIND of the latest failure, [`failure_cap`]), only the FIRST failure of a run is
/// logged ([`Refusals::first`]) plus each dial at the longest wait ([`Refusals::at_cap`]). (The cached login is the
/// link's to drop: `crate::feed::link::ReloginGuard`.) A delivered update ends the run ([`Refusals::accepted`]).
struct Refusals {
    /// [`REFUSED_FIRST_WAIT`] in production (a test shortens it through [`DataClientSpecIg::with_test_timing`]).
    first_wait: Duration,
    /// [`REFUSED_MAX_WAIT`] in production: the wait after a credentials error (a test shortens it).
    credentials_wait: Duration,
    /// Consecutive failed sessions; `0` once one delivered.
    streak: Cell<u32>,
    /// How many failures at the start of a run are a free try: 0 for a verdict on the subscription or the
    /// credentials, 1 for a `CONERR` or a drop (set by the first failure of the run).
    grace: Cell<u32>,
    /// The kind of the latest failure.
    kind: Cell<Kind>,
    /// Whether this lane has ever delivered a quote (a failure after that is treated as transient first).
    ever_live: Cell<bool>,
    /// A failure ended the last session, so the next dial owes the wait, once ([`Refusals::due`]).
    owed: Cell<bool>,
    /// Failed sessions since the last `warn` of this run (the dials a throttled line counts).
    failures_since_warn: Cell<u32>,
    /// When the run's last `warn` was written, `None` before the first. ⚠ An [`Instant`], never the wall
    /// clock: a clock that steps backwards would suppress the throttled line for the size of the step and
    /// print a negative number of minutes in the recovery line.
    last_warn: Cell<Option<Instant>>,
    /// When the run's first failure was reported, for the recovery line.
    run_started: Cell<Option<Instant>>,
    /// What `on_text`, the handshake or the login saw of the session that is ending, and
    /// the lane's `on_error` hook has not yet counted.
    unread: RefCell<Option<Counted>>,
}

/// What kind of failure ended a session: it decides the free first try, the ceiling of the wait
/// ([`failure_cap`]: a REFUSAL climbs to ten minutes, a plain transport failure to a minute) and the wording.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A `REQERR` answering the subscribe. A refusal.
    Subscribe,
    /// A `CONERR` that is a REFUSAL (see [`conerr_is_refusal`]): the server's verdict on this client or these
    /// credentials. A refusal.
    Conerr,
    /// The REST login was answered with a credentials error. A refusal, and the longest wait at once.
    Credentials,
    /// Anything else the shared pump redials at its fixed 3 s, TRANSPORT-class: an `END`, a `LOOP`, an ack or
    /// idle timeout, a dial or read failure, a login that never reached IG, a `CONERR` that is not a refusal
    /// (a session or load limit, a code nobody has seen).
    Dropped,
}

/// What one ended session counted into the run.
struct Counted {
    kind: Kind,
    /// What to say of it (IG's own words for a verdict, the pump's for a drop).
    words: String,
}

impl Refusals {
    fn new(first_wait: Duration, credentials_wait: Duration) -> Self {
        Refusals {
            first_wait,
            credentials_wait,
            streak: Cell::new(0),
            grace: Cell::new(0),
            kind: Cell::new(Kind::Dropped),
            ever_live: Cell::new(false),
            owed: Cell::new(false),
            failures_since_warn: Cell::new(0),
            last_warn: Cell::new(None),
            run_started: Cell::new(None),
            unread: RefCell::new(None),
        }
    }

    /// The session that is ending failed in `kind`, in `words`.
    fn saw_as(&self, kind: Kind, words: String) {
        *self.unread.borrow_mut() = Some(Counted { kind, words });
    }

    /// `on_text` saw a `REQERR` answering the subscribe.
    fn saw(&self, code: &str, message: &str) {
        self.saw_as(Kind::Subscribe, format!("REQERR {code} {message}: {}", refusal_meaning(code)));
    }

    /// `on_text` (or the handshake) saw a `CONERR`.
    fn saw_conerr(&self, code: &str, message: &str) {
        let kind = if conerr_is_refusal(code) { Kind::Conerr } else { Kind::Dropped };
        self.saw_as(kind, format!("CONERR {code} {message}: {}", conerr_meaning(code)));
    }

    /// The REST login was answered with a credentials error (`words` is IG's status and `errorCode`, never
    /// a credential).
    fn saw_login(&self, words: &str) {
        self.saw_as(Kind::Credentials, words.to_string());
    }

    /// A session ended with `error`: counted into the run, by the kind of failure it was (what was seen of
    /// it, or a drop: an `END`, a `LOOP`, a timeout, a dial or read failure, a login that never reached IG).
    fn ended(&self, error: &str) -> Counted {
        let counted = self
            .unread
            .borrow_mut()
            .take()
            .unwrap_or_else(|| Counted { kind: Kind::Dropped, words: error.to_string() });
        let streak = self.streak.get().saturating_add(1);
        if streak == 1 {
            self.grace.set(match counted.kind {
                Kind::Subscribe | Kind::Credentials => 0,
                Kind::Conerr | Kind::Dropped => 1,
            });
        }
        self.streak.set(streak);
        self.kind.set(counted.kind);
        self.owed.set(true);
        self.failures_since_warn.set(self.failures_since_warn.get().saturating_add(1));
        counted
    }

    /// What the failure just counted ([`Refusals::ended`]) says at `warn` level, at `now`. The FIRST
    /// failure of a run speaks at once. After it, a failure speaks only at its kind's longest wait
    /// ([`Refusals::at_cap`]): a REFUSAL at its ten minutes, every dial (about 144 lines a day); a plain
    /// TRANSPORT failure at its minute, once per [`TRANSPORT_WARN_EVERY`] counting the dials in between
    /// (a standing outage would otherwise write a line every 63 s).
    fn say(&self, now: Instant) -> RefusalSay {
        let dials = self.failures_since_warn.get();
        let spoke = |say| {
            self.last_warn.set(Some(now));
            self.failures_since_warn.set(0);
            say
        };
        if self.first() {
            self.run_started.set(Some(now));
            return spoke(RefusalSay::First);
        }
        if !self.at_cap() {
            return RefusalSay::Quiet;
        }
        if self.kind.get() == Kind::Dropped
            && self
                .last_warn
                .get()
                .is_some_and(|at| now.saturating_duration_since(at) < TRANSPORT_WARN_EVERY)
        {
            return RefusalSay::Quiet;
        }
        spoke(RefusalSay::Cap { dials })
    }

    /// A session delivered while a run of failures was open: the run's summary, once (the next call, with no
    /// run open, is `None`). `now` is read only when a run was open.
    fn recovered(&self, now: impl FnOnce() -> Instant) -> Option<Recovery> {
        let (failures, started) = (self.streak.get(), self.run_started.get());
        if !self.accepted() {
            return None;
        }
        let elapsed = started.map_or(Duration::ZERO, |at| now().saturating_duration_since(at));
        Some(Recovery { failures, elapsed })
    }

    /// The failures of this run that count against the wait: the free first try of a `CONERR` or a drop is
    /// not one.
    fn effective(&self) -> u32 {
        self.streak.get().saturating_sub(self.grace.get())
    }

    /// Is the current failure the first of its run (the only one that is logged and disclosed)?
    fn first(&self) -> bool {
        self.streak.get() == 1
    }

    /// Has the wait reached the longest it will be for this lane (each such dial is logged, so the standing
    /// cadence stays audible in the journal)?
    fn at_cap(&self) -> bool {
        if self.streak.get() == 0 {
            return false;
        }
        if self.kind.get() == Kind::Credentials {
            return true;
        }
        let effective = self.effective();
        effective > 0
            && self.wait() == failure_cap(self.kind.get(), effective, self.ever_live.get())
    }

    /// The extra wait before the next dial: the longest at once after a credentials error (the same
    /// credentials get the same answer, and a documented lockout waits at the end of repeated tries),
    /// otherwise [`refusal_wait`] over the failures that count.
    fn wait(&self) -> Duration {
        if self.streak.get() > 0 && self.kind.get() == Kind::Credentials {
            // The longest wait at once, whether or not the lane has been live: every retry is a FAILED
            // `POST /session` against IG's documented lockout, which also blocks the exec lane's re-login
            // (the batch-4 review's MEDIUM-3; `a_credentials_error_waits_the_longest_wait_at_once`).
            return self.credentials_wait;
        }
        refusal_wait(self.kind.get(), self.effective(), self.ever_live.get(), self.first_wait)
    }

    /// What `connect` sleeps before this dial: the wait if a failure ended the last session, else nothing.
    fn due(&self) -> Duration {
        if self.owed.replace(false) { self.wait() } else { Duration::ZERO }
    }

    /// The lane delivered a quote.
    fn live(&self) {
        self.ever_live.set(true);
    }

    /// A session delivered data: the run is over.
    fn accepted(&self) -> bool {
        self.owed.set(false);
        self.grace.set(0);
        self.kind.set(Kind::Dropped);
        self.failures_since_warn.set(0);
        self.last_warn.set(None);
        self.run_started.set(None);
        self.streak.replace(0) > 0
    }
}

/// What one failed session says at `warn` level ([`Refusals::say`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefusalSay {
    /// Nothing: not the first of the run, and not at its kind's longest wait (or inside the throttle).
    Quiet,
    /// The first failure of the run.
    First,
    /// A dial made at the kind's longest wait: `dials` failed sessions since the last line.
    Cap { dials: u32 },
}

/// How long a run of failures lasted when a session delivered again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Recovery {
    /// Failed sessions in the run.
    failures: u32,
    /// From the first reported failure to the delivering session (monotonic, never negative).
    elapsed: Duration,
}

/// A plain transport failure at its longest wait writes one `warn` per this long, counting the dials between.
const TRANSPORT_WARN_EVERY: Duration = Duration::from_secs(600);

/// A quote stream's watch on a subscription IG ACKNOWLEDGED and then said nothing on. A SUBOK proves
/// nothing about data (measured: `PRICE` on the wrong adapter is ACKed and stays silent, and the shared pump
/// cannot tell: its ack watchdog is satisfied by the SUBOK, its idle watchdog by the server's `PROBE`s), but
/// a served item sends its snapshot (`LS_snapshot=true`) behind the SUBOK, so "no update at all
/// [`SILENT_AFTER`] after the SUBOK" is a precise dead-stream test. The engine's freshness (armed at the ack) says
/// its `Stale`, and this watch the one `warn` ([`IgShared::silent_scan`], on the server's `PROBE`); nothing
/// reconnects, which would not cure a mis-addressed item anyway; the first update closes it as usual.
///
/// **The same struct watches the stream AFTER its first update** ([`Silence::stalled`]): IG may keep sending
/// `PROBE` (the server's keepalive, which satisfies the pump's 60 s idle watchdog) and stop sending updates, or
/// drop the item server-side without a word, and the stream would stay `LIVE · IG` with no quotes and no
/// disclosure. The engine's stall watch asks it ([`IgShared::stall`]) at each check once the stream has had data:
/// a stall says `GapStart` and subscribes it again in place, alone, and its snapshot closes the gap.
#[derive(Default)]
struct Silence {
    /// When this session's SUBOK arrived, until its first update does.
    waiting_since: Cell<Option<Instant>>,
    /// Whether this session has been called silent already (once per session, not per tick).
    told: Cell<bool>,
    /// When the latest update of THIS session arrived, and whether the folded `DLG_FLAG` then said a deal can
    /// be done. `None` before the session's first update and once the session was called stalled.
    last_update: Cell<Option<(Instant, bool)>>,
    /// Updates of this session: the first is the snapshot a (re)subscribe delivers, which proves nothing about
    /// a market still moving.
    updates: Cell<u32>,
    /// When the latest LIVE update (one beyond a session's snapshot) arrived, across sessions: the next one
    /// resets the ladder only if it follows this one within the base bound.
    previous_live: Cell<Option<Instant>>,
    /// Sessions in a row called stalled without the market being shown to move in between: each doubles the
    /// next bound, up to [`STALLED_MAX`].
    stalls: Cell<u32>,
}

impl Silence {
    /// The SUBOK arrived: a new session's watch starts (its updates are counted afresh).
    fn acked(&self) {
        self.waiting_since.set(Some(Instant::now()));
        self.told.set(false);
        self.last_update.set(None);
        self.updates.set(0);
    }

    /// An update of the lane arrived at `now`, with the market `dealable` or not: the lane is not silent.
    fn heard(&self, now: Instant, dealable: bool, base: Duration) {
        self.waiting_since.set(None);
        self.last_update.set(Some((now, dealable)));
        let updates = self.updates.get().saturating_add(1);
        self.updates.set(updates);
        if updates >= 2 {
            // A LIVE update (one beyond the snapshot a redial delivers). The ladder resets only when the market
            // is shown to MOVE: this one came within `base` of the previous live one. A thin market that
            // speaks once every 45 s would otherwise have the stall's doubling wiped by the very update that
            // ends each gap, and be redialed at the base bound once per gap for ever.
            if self.previous_live.get().is_some_and(|p| now.saturating_duration_since(p) < base) {
                self.stalls.set(0);
            }
            self.previous_live.set(Some(now));
        }
    }

    /// Has the lane gone quiet? `Some(bound)` once, when its latest update is `bound` old or older while the
    /// flag said the market was open; `None` otherwise (including every closed market, which legitimately
    /// sends nothing). `base` is [`STALLED_AFTER`] in production; the bound doubles for every stall in a row
    /// that was not followed by the market being shown to move (two live updates within `base` of each other:
    /// the `stalls` count, [`Silence::heard`]), up to [`STALLED_MAX`].
    fn stalled(&self, now: Instant, base: Duration) -> Option<Duration> {
        let (at, dealable) = self.last_update.get()?;
        let bound = base.saturating_mul(1 << self.stalls.get().min(16)).min(STALLED_MAX.max(base));
        if !dealable || now.saturating_duration_since(at) < bound {
            return None;
        }
        self.last_update.set(None); // judged once: the session ends on it
        self.stalls.set(self.stalls.get().saturating_add(1));
        Some(bound)
    }

    /// The session ended, however it did (a stall, an idle watchdog, a reset, an `END`, a `LOOP`, a refusal):
    /// nothing it saw may be judged against the NEXT session's frames.
    fn session_over(&self) {
        self.last_update.set(None);
        self.waiting_since.set(None);
    }

    /// Is the lane silent past `after`? True once per session.
    fn overdue(&self, after: Duration) -> bool {
        match self.waiting_since.get() {
            Some(since) if !self.told.get() && since.elapsed() >= after => {
                self.told.set(true);
                true
            }
            _ => false,
        }
    }
}

/// The journal's word on a failure just counted ([`Refusals::say`]'s discipline): the first of a run at once, then one
/// at every dial made at the kind's longest wait (a refusal at its ten minutes, about 144 lines a day; a plain transport
/// failure at its minute once per [`TRANSPORT_WARN_EVERY`], counting the dials between). `stream` names the
/// subscription, `None` the connection. Never a credential: a refused login carries IG's status and `errorCode` only.
fn say_failure(refusals: &Refusals, counted: &Counted, next: Duration, stream: Option<&str>) {
    let (headline, again) = failure_headlines(counted.kind);
    let stream = stream.unwrap_or(CONNECTION);
    match refusals.say(Instant::now()) {
        RefusalSay::First => {
            tracing::warn!(target: "vike_ig::feed", stream, error = %counted.words, next_try_s = next.as_secs(), "{headline}");
        }
        RefusalSay::Cap { dials } => {
            let line = if counted.kind == Kind::Dropped {
                format!("{again}: {dials} dials in the last 10 min")
            } else {
                again.to_string()
            };
            tracing::warn!(target: "vike_ig::feed", stream, error = %counted.words, failures = refusals.streak.get(), next_try_s = next.as_secs(), "{line}");
        }
        RefusalSay::Quiet => {}
    }
}

/// What the journal names the connection by where a line is no subscription's.
const CONNECTION: &str = "the market-data connection";

/// A run of failures ended on a delivered update: said once, with how many and how long.
fn say_recovered(recovery: Recovery, stream: Option<&str>) {
    let (failures, minutes) = (recovery.failures, recovery.elapsed.as_secs_f64() / 60.0);
    let stream = stream.unwrap_or(CONNECTION);
    tracing::info!(target: "vike_ig::feed", stream, failures, minutes, "IG {stream} recovered after {failures} failures / {minutes:.1} min");
}

/// What a lane IG does not serve is refused with: the caps row refuses trades, book and depth first, and no bar pairs a
/// mark, so this is never asked.
const NO_LANE: &str = "ig serves no such lane (its market data is quotes and candles)";

/// The words a bar interval IG streams no candle for is refused in (the client's words since the move onto the shared
/// data engine).
fn no_scale(interval: &str) -> String {
    format!(
        "ig streams no {interval} candles (Lightstreamer scales: 1s/1m/5m/1h; other resolutions are \
         REST-history only)"
    )
}

/// A quote stream's wire name: the epic's `PRICE` item without the account, which the session names it after
/// ([`crate::feed::link`]'s `item`) once its login is known.
fn quote_name(epic: &str) -> String {
    format!("{QUOTE_PREFIX}{epic}")
}

/// The prefix of a quote stream's wire name.
pub(crate) const QUOTE_PREFIX: &str = "PRICE:";

impl IgShared {
    fn new(config: IgConfig, timing: Timing) -> Self {
        Self {
            link: LightstreamerLink::new(config.clone(), timing),
            config,
            timing,
            names: Mutex::default(),
            refusals: Mutex::default(),
            watches: Mutex::default(),
        }
    }

    /// The user name the wire name `name` was asked under.
    fn symbol_of(&self, name: &str) -> Option<Symbol> {
        lock(&self.names).get(name).copied()
    }

    /// IG refused the `add` of `name` (`REQERR`): counted into its own ladder and said by the ladder's discipline. Its
    /// wait before the next `add` (never while the FX market is closed) and IG's words.
    fn stream_refused(&self, name: &str, code: &str, message: &str) -> (Duration, String) {
        let symbol = self.symbol_of(name);
        let mut ladders = lock(&self.refusals);
        let ladder = ladders.entry(name.to_string()).or_insert_with(|| {
            Refusals::new(self.timing.refused_first_wait, self.timing.credentials_wait)
        });
        ladder.saw(code, message);
        let counted = ladder.ended("subscribe refused");
        // The engine waits it: nothing more is owed.
        let wait = ladder.due();
        let label = symbol.map_or_else(|| name.to_string(), |s| format!("{} {name}", s.as_str()));
        say_failure(ladder, &counted, wait, Some(&label));
        (self.config.fx_held_pause(wait), counted.words)
    }

    /// A frame of the stream `name` delivered data (a quote, a candle): its ladder knows it has been live, and a run of
    /// refusals it had ends, said once.
    fn stream_delivered(&self, name: &str) {
        let mut ladders = lock(&self.refusals);
        let ladder = ladders.entry(name.to_string()).or_insert_with(|| {
            Refusals::new(self.timing.refused_first_wait, self.timing.credentials_wait)
        });
        ladder.live();
        if let Some(recovery) = ladder.recovered(Instant::now) {
            say_recovered(recovery, Some(name));
        }
    }

    /// An update of `symbol`'s quote stream arrived, the market `dealable` or not.
    fn quote_heard(&self, symbol: Symbol, dealable: bool) {
        let mut watches = lock(&self.watches);
        let watch = watches.entry(symbol).or_default();
        watch.silence.heard(Instant::now(), dealable, self.timing.stalled_after);
    }

    /// IG acknowledged `symbol`'s quote subscription (`SUBOK`): its watch starts afresh.
    fn quote_acked(&self, symbol: Symbol) {
        lock(&self.watches).entry(symbol).or_default().silence.acked();
    }

    /// The session's `add` (`true`) or `delete` of `names` goes out: a quote stream's watch judges only what is on it.
    fn added(&self, names: &[&str], added: bool) {
        for name in names {
            if name.starts_with(QUOTE_PREFIX)
                && let Some(symbol) = self.symbol_of(name)
            {
                lock(&self.watches).entry(symbol).or_default().added = added;
            }
        }
    }

    /// The session ended, however it did: no subscription holds, and nothing it saw is judged against the next
    /// session's frames ([`Silence::session_over`]).
    pub(crate) fn session_over(&self) {
        for watch in lock(&self.watches).values_mut() {
            watch.added = false;
            watch.silence.session_over();
        }
    }

    /// `symbol`'s quote stream's stall watch. Asked by the engine when the stream starts (the watch is on: the engine's
    /// own clock waits for data first) and at each check once it has had data and been quiet: a stall only on a
    /// session that carries it, while its market flag says open, its bound doubled per stall the market did not answer
    /// by moving ([`Silence::stalled`]).
    fn stall(&self, symbol: Symbol) -> Option<DataClientBusStall> {
        let base = self.timing.stalled_after;
        let stall = DataClientBusStall { after: base, max: STALLED_MAX.max(base) };
        let mut watches = lock(&self.watches);
        let Some(watch) = watches.get_mut(&symbol).filter(|w| w.added) else { return Some(stall) };
        let bound = watch.silence.stalled(Instant::now(), base)?;
        tracing::warn!(target: "vike_ig::feed", symbol = symbol.as_str(), bound = ?bound, "IG quote stream went quiet: no update for {bound:?} while the market flag says it is open; subscribed again");
        Some(stall)
    }

    /// A `PROBE` came (IG sends it while it has no data): a quote stream IG acknowledged and has sent no update since
    /// [`SILENT_AFTER`] is said once in the journal (the engine's freshness says its `Stale`).
    fn silent_scan(&self) {
        let after = self.timing.silent_after;
        for (symbol, watch) in lock(&self.watches).iter() {
            if watch.added && watch.silence.overdue(after) {
                tracing::warn!(target: "vike_ig::feed", symbol = symbol.as_str(), after = ?after, "IG acknowledged the market subscription and has sent no update since: the item may be mis-addressed (data adapter) or not streamed to this account");
            }
        }
    }
}

impl DataClientSpecIg {
    /// The venue half over `config`, the SAME login shape the exec side uses ([`crate::load_ig_config_from`]); the
    /// account's engine is [`Self::engine`].
    pub fn new(config: IgConfig) -> Self {
        Self::with_timing(config, PRODUCTION_TIMING)
    }

    fn with_timing(config: IgConfig, timing: Timing) -> Self {
        Self { shared: Arc::new(IgShared::new(config, timing)) }
    }

    /// ⚠ Test-only: shorten the three waits the offline suites would otherwise sit through for real
    /// (`crates/bridges/ig/tests/offline/quote_feed.rs`). The shared pump's own 3 s redial is
    /// [`DataClientSpecIg::with_test_redial`]'s. Not public API.
    #[doc(hidden)]
    #[must_use]
    pub fn with_test_timing(
        self,
        silent_after: Duration,
        refused_first_wait: Duration,
        credentials_wait: Duration,
    ) -> Self {
        let timing =
            Timing { silent_after, refused_first_wait, credentials_wait, ..self.shared.timing };
        Self::with_timing(self.shared.config.clone(), timing)
    }

    /// ⚠ Test-only, like [`DataClientSpecIg::with_test_timing`]: shorten the two bounds that are minutes long in
    /// production, so an offline suite can age a login past [`RELOGIN_AFTER`] and let a stream go quiet past
    /// [`STALLED_AFTER`] without sitting through them. Not public API.
    #[doc(hidden)]
    #[must_use]
    pub fn with_test_watch_timing(self, stalled_after: Duration, relogin_after: Duration) -> Self {
        let timing = Timing { stalled_after, relogin_after, ..self.shared.timing };
        Self::with_timing(self.shared.config.clone(), timing)
    }

    /// ⚠ Test-only, like [`DataClientSpecIg::with_test_timing`]: the shared pump's fixed wait before it dials the
    /// connection again, in place of the 3 s of the `ig` row of `vike_bridge_core::websocket_session::spec` (that row, a
    /// shared home, is not touched: only this client's connection runs on `redial`). Not public API.
    #[doc(hidden)]
    #[must_use]
    pub fn with_test_redial(self, redial: Duration) -> Self {
        let timing = Timing { redial: Some(redial), ..self.shared.timing };
        Self::with_timing(self.shared.config.clone(), timing)
    }

    /// The account's ONE engine on `limits` (the gatewayhub's `IG_ROW`), dialling through this half's own dial
    /// ([`Self::dial`]) on the wall clock.
    ///
    /// # Errors
    /// A row the engine does not serve, in its words.
    pub fn engine(self, limits: MarketDataLimits) -> Result<DataClientBusEngine<Self>, String> {
        let dial = self.dial();
        DataClientBusEngine::with_dial(self, limits, dial, Arc::new(vike_model::now_ms))
    }

    /// The engine's dial: the client's ONE login and the Lightstreamer session over it (`crate::feed::link`'s `open`).
    #[must_use]
    pub fn dial(&self) -> DataClientBusDial {
        let shared = Arc::clone(&self.shared);
        Arc::new(move |_url, opts| link::open(&shared, opts))
    }
}

impl DataClientBusVenue for DataClientSpecIg {
    const VENUE: vike_model::Venue = VENUE;
    /// The session is the route alone: every stream is an `add` once it is open.
    const DIAL_CARRIES_STREAMS: bool = false;
    /// IG's one link per key (decision 0202): quotes and candles share it.
    const ONE_CONNECTION: bool = true;

    /// A quote stream's name is its epic's `PRICE` item without the account (`PRICE:{epic}`), a candle stream's its
    /// `CHART:{epic}:{scale}` item; the epic is the USER name's kept row's, and a name with no row is refused in the
    /// translator's words, nothing dialled.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let symbol = stream.symbol();
        let name = match stream {
            DataClientBusStream::Top(_) => {
                quote_name(&crate::epic::epic_of(symbol.as_str()).map_err(CarriedRefusal::from)?)
            }
            DataClientBusStream::Bars(_, interval) => {
                let word = interval.to_string();
                let scale = ig_scale(&word).ok_or_else(|| CarriedRefusal::from(no_scale(&word)))?;
                let epic = crate::epic::epic_of(symbol.as_str()).map_err(CarriedRefusal::from)?;
                chart_item(&epic, scale)
            }
            _ => return Err(NO_LANE.into()),
        };
        lock(&self.shared.names).insert(name.clone(), symbol);
        Ok(DataClientBusWire { route: ROUTE.to_string(), name })
    }

    /// The link dials the endpoint its login names.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    /// The session's `add` of `names` (the row's `args_per_op` is 1), which its stream writes as a `control` under a
    /// subscription id of the session's own.
    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        self.shared.added(names, true);
        link::op("add", names)
    }

    /// The session's `delete` of `names`: that subscription ends, nothing else.
    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        self.shared.added(names, false);
        link::op("delete", names)
    }

    /// The session's stream names each line's stream (`{name}\n{line}`, `crate::feed::link`'s `route_line`): a line of
    /// a subscription is its stream's (its refusal, a `REQERR`, `Stale` and asked again after its own ladder); a line of
    /// the session's own is the connection's, an `END` or `LOOP` its transport end and a `CONERR` its end in IG's word.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        let (name, line) = frame.split_once('\n').unwrap_or(("", frame));
        if !name.is_empty() {
            return match parse_frame(line) {
                Some(LightstreamerFrame::Reqerr { code, message, .. }) => {
                    let (after, why) = self.shared.stream_refused(name, &code, &message);
                    DataClientBusFrame::RefusedFor {
                        of: DataClientBusRefused::Stream(Cow::Borrowed(name)),
                        after,
                        why,
                    }
                }
                _ => DataClientBusFrame::Stream(Cow::Borrowed(name)),
            };
        }
        match parse_frame(line) {
            Some(LightstreamerFrame::Conerr { code, message }) => {
                // A session that delivered was a live link that went: a transport end, the gap it is.
                let end = if self.shared.link.delivered_now() {
                    DataClientBusEnd::Transport
                } else if conerr_is_refusal(&code) {
                    refused_says(Kind::Conerr)
                } else {
                    refused_says(Kind::Dropped)
                };
                DataClientBusFrame::Ends { why: format!("CONERR,{code},{message}"), end }
            }
            Some(LightstreamerFrame::End { code, message }) => DataClientBusFrame::Ends {
                why: format!("session ended (END,{code},{message})"),
                end: DataClientBusEnd::Transport,
            },
            Some(LightstreamerFrame::Loop) => DataClientBusFrame::Ends {
                why: "server requested rebind (LOOP)".to_string(),
                end: DataClientBusEnd::Transport,
            },
            Some(LightstreamerFrame::Probe) => {
                self.shared.silent_scan();
                DataClientBusFrame::Control
            }
            _ => DataClientBusFrame::Control,
        }
    }

    /// A quote stream's update folded MERGE-wise ([`QuoteFold`], the stream's own state): a quote only when both sides
    /// are there and the flag says a deal can be done, stamped at receipt; a candle stream's update through its
    /// [`CandleFold`]: the forming candle, and a candle its close signal closed. Every update feeds the quote stream's
    /// watch; a SUBOK starts it afresh.
    fn decode(
        &self,
        stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let Some((name, line)) = frame.split_once('\n') else { return };
        match (parse_frame(line), stream) {
            (Some(LightstreamerFrame::Update(u)), DataClientBusStream::Top(symbol)) => {
                let Some(fold) = decoder_state::<QuoteFold>(state) else { return };
                let quote = fold.on_update(&u);
                self.shared.quote_heard(*symbol, fold.dealable());
                let Some(q) = quote else { return };
                self.shared.stream_delivered(name);
                // No venue time: the engine stamps the receipt as its time too (a resubscribe's snapshot is fresh).
                let quote = TickQuote {
                    timestamp: 0,
                    local_timestamp: 0,
                    bid: q.bid,
                    ask: q.offer,
                    bid_size: 0.0,
                    ask_size: 0.0,
                    symbol: *symbol,
                };
                out(DataClientEvent::Quote(quote), 0);
            }
            (Some(LightstreamerFrame::Update(u)), DataClientBusStream::Bars(..)) => {
                let Some(fold) = decoder_state::<CandleFold>(state) else { return };
                let events = fold.on_update(&u);
                if !events.is_empty() {
                    self.shared.stream_delivered(name);
                }
                for event in events {
                    let (bar, closed) = match event {
                        CandleEvent::Forming(bar) => (bar, false),
                        CandleEvent::Closed(bar) => (bar, true),
                    };
                    out(DataClientEvent::Bar(BarKline { bar, closed }), 0);
                }
            }
            (Some(LightstreamerFrame::Subok { .. }), DataClientBusStream::Top(symbol)) => {
                self.shared.quote_acked(*symbol);
            }
            _ => {}
        }
    }

    /// IG serves no book.
    fn fold(&self, _frame: &str, _books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// The pump row (the ack and idle watchdogs, the fixed 3 s redial), polled at [`LINK_POLL`] so an `add` goes out
    /// promptly; a test's redial in place of the row's.
    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let mut opts = spec::row(VENUE.word()).opts(None, None);
        opts.read_timeout = LINK_POLL;
        if let Some(every) = self.shared.timing.redial {
            opts.backoff = VenueTimingsReconnect::fixed(every, "the offline suites' test redial");
        }
        opts
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        NO_BOOK
    }

    /// The connection's ladder ([`LightstreamerLink::hold`]): a failed session's wait, the longest at once after a login
    /// refused for its credentials, and no dial while the FX market is closed.
    fn dial_hold(&self, _route: &str) -> Option<Duration> {
        self.shared.link.hold()
    }

    /// A quote stream says its gaps, is `Stale` after [`SILENT_AFTER`] with no update behind its ack, and has the stall
    /// watch ([`IgShared::stall`]); a candle stream says its gaps on its interval (a candle item is legitimately quiet
    /// between ticks: no freshness, no stall).
    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        match stream {
            DataClientBusStream::Top(symbol) => DataClientBusVoice {
                gaps: true,
                freshness: Some(self.shared.timing.silent_after),
                stall: self.shared.stall(*symbol),
                ..Default::default()
            },
            DataClientBusStream::Bars(..) => {
                DataClientBusVoice { gaps: true, ..Default::default() }
            }
            _ => DataClientBusVoice::default(),
        }
    }
}

impl DataClientBusClientVenue for DataClientSpecIg {
    const DISPLAY: &'static str = "IG";
    /// IG has no mark price to pair (a dealer venue's own two-sided price is the quote lane).
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    /// No REST seed (IG meters `/prices` on a weekly allowance): a chart fills from the first live close forward.
    const SEEDS_BARS: bool = false;
    /// IG publishes no ladder (its caps row refuses depth first).
    const DEPTH_LEVELS: usize = 0;

    /// Streaming scales only ([`ig_scale`]: 1s/1m/5m/1h); any other interval is refused on the caller's thread, never
    /// a socket.
    fn refuse_bars(&self, interval: &str) -> Result<(), CarriedRefusal> {
        ig_scale(interval).map(|_| ()).ok_or_else(|| CarriedRefusal::from(no_scale(interval)))
    }
}

/// Cached Lightstreamer credentials (from one [`crate::transport::IgSession::login`], made by the link), reused across
/// reconnects until a `CONERR` proves them dead ([`crate::feed::link::ReloginGuard`]).
#[derive(Clone)]
pub(crate) struct LightstreamerAuthentication {
    pub(crate) websocket_url: String,
    pub(crate) user: String,
    pub(crate) password: String,
    /// When the login that produced this pair was made: a `CONERR` only drops a pair a run has already
    /// replaced once if it is older than [`RELOGIN_AFTER`].
    pub(crate) logged_in: Instant,
}

/// Why an attempted TLCP session did not come up.
pub(crate) enum HandshakeErr {
    /// The server answered `CONERR` — the credentials (or session request) were refused; the first
    /// of a run (or a later one, past [`RELOGIN_AFTER`]) drops the cached tokens
    /// (`crate::feed::link::ReloginGuard`).
    Refused { code: String, message: String },
    /// Anything transport-shaped (dial/read/timeout) — retry with the same tokens.
    Transport(String),
}

/// Dial the Lightstreamer WS and run the TLCP handshake (`create_session` → `CONOK`). Returns the session's
/// stream with NO subscription on it: the link's reader ([`crate::feed::link`]) owns it from here, and each lane
/// adds its own `control LS_op=add`. `read_timeout` is the socket's poll (the link passes its reader's).
pub(crate) fn open_ls_session(
    auth: &LightstreamerAuthentication,
    read_timeout: Duration,
    connect_timeout: Option<Duration>,
    stop: &AtomicBool,
) -> Result<WebsocketSessionMarketStreamTungstenite, HandshakeErr> {
    let sock = dial_ls(&auth.websocket_url, connect_timeout).map_err(HandshakeErr::Transport)?;
    configure_websocket_stream(&sock, read_timeout);
    let mut stream =
        WebsocketSessionMarketStreamTungstenite::new(WebsocketSessionUserStreamTungstenite(sock));

    stream
        .send_text(&create_session_request(&auth.user, &auth.password))
        .map_err(|e| HandshakeErr::Transport(format!("create_session send: {e:?}")))?;

    // Wait for CONOK/CONERR (read ticks bounded by HANDSHAKE_BUDGET, stop-aware).
    let deadline = Instant::now() + HANDSHAKE_BUDGET;
    'conok: loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(HandshakeErr::Transport("stop requested mid-handshake".into()));
        }
        if Instant::now() >= deadline {
            return Err(HandshakeErr::Transport("no CONOK within handshake budget".into()));
        }
        let text = match stream.read_frame() {
            Ok(t) => t,
            Err(WebsocketSessionUserError::Timeout) => continue,
            Err(WebsocketSessionUserError::Closed(m)) => {
                return Err(HandshakeErr::Transport(format!("closed during handshake: {m}")));
            }
        };
        for line in text.lines().map(str::trim_end) {
            match parse_frame(line) {
                Some(LightstreamerFrame::Conok { .. }) => break 'conok,
                Some(LightstreamerFrame::Conerr { code, message }) => {
                    return Err(HandshakeErr::Refused { code, message });
                }
                Some(LightstreamerFrame::End { code, message }) => {
                    return Err(HandshakeErr::Transport(format!("END,{code},{message}")));
                }
                _ => {} // SERVNAME/CLIENTIP/CONS/... — inert preamble
            }
        }
    }

    Ok(stream)
}

/// `https://apd.marketdatasystems.com` (the login's `lightstreamerEndpoint`) → the TLCP WS URL.
///
/// ⚠ `pub` for ONE reason: `crates/bridges/ig/tests/ig_smokes/ig_market_group_probe.rs` dials the venue to
/// re-ask which Lightstreamer item groups IG still serves, and a probe that rebuilt this URL from
/// its own reading of the endpoint would be measuring a URL production does not send. Same shape
/// as the crate's other `#[doc(hidden)]` test-only exports. Not public API.
#[doc(hidden)]
pub fn ls_websocket_url(endpoint: &str) -> String {
    vike_utility::url::websocket_url_from_http(endpoint, "/lightstreamer")
}

/// Dial the Lightstreamer WS with the mandatory TLCP subprotocol header
/// (`Sec-WebSocket-Protocol: TLCP-2.1.0.lightstreamer.com`, which TLCP 2.1.0 requires of the WS
/// handshake), ALWAYS under a connect bound, through the shared dial's request form.
///
/// There is deliberately **no unbounded arm**. A `None` row falls back to
/// [`vike_bridge_core::websocket_session::spec::CONNECT_10S`] rather than to a bare `tungstenite::connect`,
/// because that call applies no connect bound at all: a feed thread whose SYNs are black-holed
/// ignores its stop flag for the OS's own SYN ladder (~127 s on Linux defaults) with the flag
/// already raised. `crates/vike-ops/tests/venues/feed_stop_windows_gate.rs`'s
/// `no_feed_path_file_opens_an_unbounded_window` is the gate, and it caught exactly that arm here.
fn dial_ls(websocket_url: &str, connect_timeout: Option<Duration>) -> Result<WsSocket, String> {
    let bound = connect_timeout.unwrap_or(vike_bridge_core::websocket_session::spec::CONNECT_10S);
    let mut req = websocket_url
        .into_client_request()
        .map_err(|e| format!("bad LS url {websocket_url}: {e}"))?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_static(LS_WEBSOCKET_SUBPROTOCOL));
    vike_transport::websocket_proxy::connect_websocket_request(req, None, Some(bound))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_websocket_url_rewrites_scheme_and_appends_path() {
        assert_eq!(
            ls_websocket_url("https://demo-apd.marketdatasystems.com"),
            "wss://demo-apd.marketdatasystems.com/lightstreamer"
        );
        assert_eq!(
            ls_websocket_url("https://apd.marketdatasystems.com:443/"),
            "wss://apd.marketdatasystems.com:443/lightstreamer"
        );
        assert_eq!(ls_websocket_url("http://local:8080"), "ws://local:8080/lightstreamer");
        assert_eq!(ls_websocket_url("push.ig.com"), "wss://push.ig.com/lightstreamer");
    }

    /// The create_session → CONOK deadline `open_ls_session` arms is the market row's 15 s.
    #[test]
    fn the_handshake_budget_is_the_market_rows_fifteen_seconds() {
        assert_eq!(HANDSHAKE_BUDGET, Duration::from_secs(15));
    }

    /// A production lane redials on the shared pump's own row, the fixed 3 s: no override is set (only
    /// `DataClientSpecIg::with_test_redial`, the offline suites', sets one).
    #[test]
    fn a_production_lane_redials_on_the_pump_rows_fixed_three_seconds() {
        use vike_bridge_core::websocket_session::spec;
        assert_eq!(PRODUCTION_TIMING.redial, None, "production keeps the pump row's redial");
        let row = spec::row(VENUE.word()).backoff;
        let three = Duration::from_secs(3);
        assert_eq!((row.initial, row.max), (three, three), "the ig pump row: a fixed 3 s");
    }

    /// **What a refusal says** (decision 0336): a session IG answered (a `CONERR` that is a verdict, a login refused for
    /// its credentials) and a refused `add` are `Answered`, which the engine says as `Stale`, never a gap; any other end
    /// is a transport end, the `GapStart` the node's connection dead-man counts.
    #[test]
    fn a_refusal_says_stale_and_only_a_transport_end_is_a_gap() {
        for kind in [Kind::Subscribe, Kind::Conerr, Kind::Credentials] {
            assert_eq!(refused_says(kind), DataClientBusEnd::Answered, "{kind:?}");
        }
        assert_eq!(refused_says(Kind::Dropped), DataClientBusEnd::Transport);
        let gap = vike_model::StreamStatus::GapStart { at_timestamp_ms: 7 };
        assert_eq!(
            refused_says(Kind::Conerr).says(gap),
            vike_model::StreamStatus::Stale { newest_data_timestamp_ms: 7, now_ms: 7 }
        );
    }

    /// A refused item is dialed less and less often, never more than `REFUSED_MAX_WAIT` apart: a day of
    /// refusals is a few hundred sessions, not the ~26,600 of the pump's fixed 3 s.
    #[test]
    fn refusal_wait_doubles_to_its_cap_and_bounds_a_days_dials() {
        let wait = |streak| refusal_wait(Kind::Subscribe, streak, false, REFUSED_FIRST_WAIT);
        assert_eq!(wait(0), Duration::ZERO);
        assert_eq!(wait(1), REFUSED_FIRST_WAIT);
        assert_eq!(wait(2), REFUSED_FIRST_WAIT * 2);
        assert_eq!(wait(3), REFUSED_FIRST_WAIT * 4);
        for n in 1..200 {
            assert!(wait(n + 1) >= wait(n), "never shortens");
            assert!(wait(n) <= REFUSED_MAX_WAIT, "never past the cap");
        }
        assert_eq!(wait(u32::MAX), REFUSED_MAX_WAIT);
        // A day of it: every dial costs the pump's fixed 3 s plus the wait.
        let (mut t, mut dials, mut streak) = (Duration::ZERO, 0_u32, 0_u32);
        while t < Duration::from_secs(86_400) {
            (dials, streak) = (dials + 1, streak + 1);
            t += Duration::from_secs(3) + wait(streak);
        }
        assert!(dials < 200, "{dials} dials in a day");
    }

    /// A lane that HAS been live is not stretched past a minute by a blip: a refusal after quotes were
    /// flowing waits at most `LIVE_REFUSED_MAX_WAIT` for its first `LIVE_TRANSIENT_STREAK` refusals in
    /// a row, then backs off like a lane that never was (a standing refusal is not a blip).
    #[test]
    fn a_lane_that_was_live_is_not_stretched_past_a_minute_by_a_blip() {
        let first = REFUSED_FIRST_WAIT;
        let wait = |streak, ever_live| refusal_wait(Kind::Subscribe, streak, ever_live, first);
        for streak in 1..=LIVE_TRANSIENT_STREAK {
            let (live, never) = (wait(streak, true), wait(streak, false));
            assert!(live <= LIVE_REFUSED_MAX_WAIT, "streak {streak}: {live:?}");
            assert!(live <= never, "a live lane never waits longer than a never-live one");
        }
        assert_eq!(wait(LIVE_TRANSIENT_STREAK, true), LIVE_REFUSED_MAX_WAIT);
        // the never-live lane is untouched at the same streak
        assert!(wait(LIVE_TRANSIENT_STREAK, false) > LIVE_REFUSED_MAX_WAIT);
        // a refusal that will not go away stops being transient
        assert!(wait(LIVE_TRANSIENT_STREAK + 1, true) > LIVE_REFUSED_MAX_WAIT);
        assert_eq!(wait(200, true), REFUSED_MAX_WAIT);
    }

    /// A plain TRANSPORT failure (a dial failure, a drop, an `END`, a `LOOP`, an ack or idle timeout) climbs
    /// the same ladder from `first` but never waits more than a minute between dials, however long the
    /// outage and whatever the lane was: a LIVE lane must not go dark for ten minutes after a long network
    /// outage. (The pump's own 3 s rides on top, so a dial is at most 63 s after the last.)
    #[test]
    fn a_long_transport_outage_never_waits_more_than_a_minute_between_dials() {
        for ever_live in [false, true] {
            let r = runs();
            if ever_live {
                r.live();
            }
            let mut waits = Vec::new();
            for _ in 0..40 {
                r.ended("closed: connection reset");
                waits.push(r.wait());
            }
            let first = REFUSED_FIRST_WAIT;
            // free first try, then 6, 12, 24, 48, and a minute from there on
            assert_eq!(
                waits[..7],
                [
                    Duration::ZERO,
                    first,
                    first * 2,
                    first * 4,
                    first * 8,
                    TRANSPORT_MAX_WAIT,
                    TRANSPORT_MAX_WAIT
                ],
                "ever_live {ever_live}"
            );
            assert!(waits.iter().all(|w| *w <= TRANSPORT_MAX_WAIT), "{waits:?}");
            // A day of it: 3 s of the pump plus the wait per dial; a minute's cadence, not ten.
            let (mut t, mut dials, mut streak) = (Duration::ZERO, 0_u32, 0_u32);
            let day = Duration::from_secs(86_400);
            while t < day {
                (dials, streak) = (dials + 1, streak + 1);
                t += Duration::from_secs(3)
                    + refusal_wait(Kind::Dropped, streak.saturating_sub(1), ever_live, first);
            }
            assert!((1_300..1_500).contains(&dials), "{dials} dials in a day");
        }
    }

    /// A REFUSAL still reaches the ten-minute cap: a refused subscription, and a `CONERR` that is a
    /// verdict (Lightstreamer 1, 2, 60, 70, 71 and anything at or below zero), after the free first try.
    #[test]
    fn a_refusal_still_reaches_the_ten_minute_cap() {
        let r = runs();
        for _ in 0..12 {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
        }
        assert_eq!(r.wait(), REFUSED_MAX_WAIT);
        for code in ["1", "2", "60", "70", "71", "0", "-1"] {
            let r = runs();
            for _ in 0..12 {
                r.saw_conerr(code, "refused");
                assert_eq!(r.ended("CONERR").kind, Kind::Conerr, "code {code}");
            }
            assert_eq!(r.wait(), REFUSED_MAX_WAIT, "code {code}");
        }
    }

    /// A `CONERR` that is not a verdict on this client (a server session or load limit, new sessions
    /// temporarily blocked, streaming unavailable: 7-11) or whose code nobody has seen is TRANSPORT-class: it
    /// climbs to a minute and no further.
    #[test]
    fn a_conerr_that_is_not_a_refusal_takes_the_transport_ladder() {
        for code in ["7", "8", "9", "10", "11", "99", "not a number"] {
            let r = runs();
            for _ in 0..12 {
                r.saw_conerr(code, "declined");
                assert_eq!(r.ended("CONERR").kind, Kind::Dropped, "code {code}");
            }
            assert_eq!(r.wait(), TRANSPORT_MAX_WAIT, "code {code}");
        }
        assert!(!conerr_is_refusal("7") && conerr_is_refusal("1") && conerr_is_refusal("-1"));
    }

    /// THE RULE, pinned: the ceiling follows the LATEST failure, the doubling position follows the RUN. So
    /// a transport failure after nine refusals waits a minute (it takes the transport ladder because the
    /// last failure is transport), the refusal after it waits ten minutes again (the run's position is
    /// kept, not restarted), and at-cap reporting follows the same kind's cap.
    #[test]
    fn the_ceiling_follows_the_latest_failure_and_the_doubling_follows_the_run() {
        let r = runs();
        for _ in 0..9 {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
        }
        assert_eq!((r.wait(), r.at_cap()), (REFUSED_MAX_WAIT, true));
        r.ended("closed: connection reset");
        assert_eq!(
            r.wait(),
            TRANSPORT_MAX_WAIT,
            "the last failure is transport: the transport ceiling"
        );
        assert!(r.at_cap(), "and a dial at THAT cap is reported");
        r.saw("21", "Invalid group");
        r.ended("subscribe refused");
        assert_eq!(
            r.wait(),
            REFUSED_MAX_WAIT,
            "the last failure is a refusal again: the refusal ceiling"
        );
        assert!(r.at_cap());
        // and a transport failure in the middle of the climb does not reset it
        let fresh = runs();
        fresh.saw("21", "Invalid group");
        fresh.ended("subscribe refused"); // 6 s
        fresh.ended("closed: reset"); // run position 2: 12 s, under the transport cap
        assert_eq!(fresh.wait(), REFUSED_FIRST_WAIT * 2);
    }

    /// Reporting at the cap follows the kind's own cap: a transport failure is "at cap" from the fifth
    /// counted failure (a minute), a refusal only at the eighth (ten minutes).
    #[test]
    fn a_transport_failure_is_reported_at_its_own_cap() {
        let r = runs();
        let at_cap: Vec<bool> = (0..8)
            .map(|_| {
                r.ended("closed: connection reset");
                r.at_cap()
            })
            .collect();
        // the first is the free try; 6, 12, 24, 48 are below a minute; a minute from the sixth failure
        assert_eq!(at_cap, [false, false, false, false, false, true, true, true]);
    }

    /// A day of plain transport outage, simulated: every dial is the pump's 3 s plus the owed wait, fails,
    /// and is asked what it says. The first failure speaks at once; after it a lane at its minute writes ONE
    /// `warn` per ten minutes, counting the dials between, instead of one per dial (~1,370 a day).
    #[test]
    fn a_simulated_day_of_transport_outage_writes_about_a_hundred_and_fifty_warns() {
        let r = runs();
        let at = clock();
        r.live(); // a lane that was live: the case the minute cap exists for
        let (mut t, day) = (0_i64, 86_400_000_i64);
        let mut said: Vec<(i64, RefusalSay)> = Vec::new();
        let mut dials = 0_u32;
        while t < day {
            r.ended("closed: connection reset");
            dials += 1;
            let say = r.say(at(t));
            if say != RefusalSay::Quiet {
                said.push((t, say));
            }
            t += 3_000 + r.wait().as_millis() as i64;
        }
        assert!(dials > 1_300, "{dials} dials in a day: the cadence is a minute, not ten");
        assert!((100..=150).contains(&said.len()), "{} warn lines in a day", said.len());
        assert_eq!(said[0], (0, RefusalSay::First), "the first failure speaks at once");
        for pair in said.windows(2) {
            assert!(
                pair[1].0 - pair[0].0 >= 600_000,
                "two lines closer than ten minutes: {pair:?}"
            );
        }
        // every later line counts the dials since the one before it, so no dial goes uncounted
        let counted: u32 = said
            .iter()
            .filter_map(
                |(_, s)| if let RefusalSay::Cap { dials } = s { Some(*dials) } else { None },
            )
            .sum();
        assert!(counted + 1 + 15 >= dials, "{counted} counted of {dials}");
        assert!(
            said.iter().skip(1).all(|(_, s)| matches!(s, RefusalSay::Cap { dials } if *dials >= 8))
        );
    }

    /// A REFUSAL at its ten-minute cap keeps one `warn` per dial (about 144 lines a day already).
    #[test]
    fn refusals_at_their_ten_minute_cap_keep_one_warn_per_dial() {
        let r = runs();
        let at = clock();
        let (mut t, mut capabilities, mut first) = (0_i64, Vec::new(), 0);
        for _ in 1..=40 {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
            match r.say(at(t)) {
                RefusalSay::First => first += 1,
                RefusalSay::Cap { dials } => capabilities.push(dials),
                RefusalSay::Quiet => {}
            }
            t += 3_000 + r.wait().as_millis() as i64;
        }
        assert_eq!(first, 1);
        // the cap is reached at the eighth refusal; every dial from there to the fortieth speaks
        assert_eq!(capabilities.len(), 33, "{capabilities:?}");
        assert!(capabilities[1..].iter().all(|d| *d == 1), "one dial per line: {capabilities:?}");
    }

    /// The first failure of a run speaks at once whatever its kind, and the failures before the cap stay quiet.
    #[test]
    fn the_first_failure_of_a_run_speaks_at_once_whatever_its_kind() {
        let at = clock();
        for kind in [Kind::Subscribe, Kind::Conerr, Kind::Credentials, Kind::Dropped] {
            let r = runs();
            match kind {
                Kind::Subscribe => r.saw("21", "x"),
                Kind::Conerr => r.saw_conerr("1", "x"),
                Kind::Credentials => r.saw_login("IG error 401: x"),
                Kind::Dropped => {}
            }
            assert_eq!(r.ended("closed: x").kind, kind);
            assert_eq!(r.say(at(1_000)), RefusalSay::First, "{kind:?}");
        }
        let r = runs();
        r.ended("closed: x");
        assert_eq!(r.say(at(0)), RefusalSay::First);
        r.ended("closed: x");
        assert_eq!(r.say(at(1)), RefusalSay::Quiet, "below the cap, after the first, nothing");
    }

    /// A run of failures that ends in a delivering session says so ONCE: how many failures, how long. No run
    /// open, no line, and the clock is not even read; the next run starts afresh.
    #[test]
    fn a_recovery_writes_its_summary_once() {
        let r = runs();
        let at = clock();
        assert_eq!(r.recovered(|| unreachable!("no run is open")), None);
        r.ended("closed: x");
        assert_eq!(r.say(at(1_000)), RefusalSay::First);
        for n in 1..5 {
            r.ended("closed: x");
            r.say(at(1_000 + n * 60_000));
        }
        let rec = r.recovered(|| at(301_000)).expect("a run was open");
        assert_eq!((rec.failures, rec.elapsed), (5, Duration::from_secs(300)));
        assert_eq!(r.recovered(|| at(400_000)), None, "once");
        r.ended("closed: y");
        assert_eq!(r.say(at(500_000)), RefusalSay::First, "a new run speaks at once again");
        let again = r.recovered(|| at(560_000)).expect("the second run");
        assert_eq!((again.failures, again.elapsed), (1, Duration::from_secs(60)));
    }

    /// The throttle and the recovery line read a MONOTONIC clock (an [`Instant`]): there is no reading of it
    /// that runs backwards, so a recovery stamped before its run began is a zero-length run, never a negative
    /// number of minutes, and the transport warn throttle cannot be held shut by a clock that stepped.
    #[test]
    fn the_throttle_and_the_recovery_line_cannot_run_backwards() {
        let (r, at) = (runs(), clock());
        r.ended("closed: x");
        assert_eq!(r.say(at(600_000)), RefusalSay::First);
        let rec = r.recovered(|| at(0)).expect("a run was open");
        assert_eq!(rec.elapsed, Duration::ZERO, "an earlier reading is a zero-length run");
        // a later failure of a transport outage still speaks once its ten minutes are up, whatever came before
        let r = runs();
        r.live();
        for _ in 0..7 {
            r.ended("closed: reset");
        }
        assert_eq!(r.say(at(0)), RefusalSay::Cap { dials: 7 });
        r.ended("closed: reset");
        assert_eq!(r.say(at(599_999)), RefusalSay::Quiet);
        r.ended("closed: reset");
        assert_eq!(r.say(at(600_000)), RefusalSay::Cap { dials: 2 });
    }

    /// One report per run of refusals; an accepted subscription ends the run (and the next refusal is
    /// reported again).
    #[test]
    fn only_the_first_refusal_of_a_run_is_reported() {
        let r = Refusals::new(REFUSED_FIRST_WAIT, REFUSED_MAX_WAIT);
        assert_eq!(r.wait(), Duration::ZERO, "nothing failed, nothing to wait");
        r.saw("21", "Invalid group");
        assert!(r.ended("subscribe refused").words.contains("21"));
        assert!(r.first());
        for _ in 0..50 {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
            assert!(!r.first(), "silent after the first");
        }
        assert_eq!(r.wait(), REFUSED_MAX_WAIT);
        assert!(r.accepted());
        assert_eq!(r.wait(), Duration::ZERO);
        assert!(!r.accepted(), "nothing to end twice");
        r.saw("21", "Invalid group");
        r.ended("subscribe refused");
        assert!(r.first(), "a new run is reported again");
    }

    /// The refuse -> accept recovery, on the struct the wiring uses: a live lane's blip is short, its
    /// recovery clears the run, and the next refusal starts a fresh one.
    #[test]
    fn a_refusal_then_an_accept_resets_the_run_and_the_wait() {
        let r = Refusals::new(REFUSED_FIRST_WAIT, REFUSED_MAX_WAIT);
        r.live();
        for n in 1..=LIVE_TRANSIENT_STREAK {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
            assert!(r.wait() <= LIVE_REFUSED_MAX_WAIT, "refusal {n}: {:?}", r.wait());
        }
        assert!(r.accepted(), "a refused run was ended");
        assert_eq!((r.wait(), r.due()), (Duration::ZERO, Duration::ZERO));
        r.saw("21", "Invalid group");
        r.ended("subscribe refused");
        assert!(
            r.first() && r.wait() == REFUSED_FIRST_WAIT,
            "a fresh run starts from the first wait"
        );
    }

    /// A failed session owes the next dial its wait ONCE: the dial sleeps it (`due` consumes it) and, if it
    /// fails in turn, that failure is counted and owes the NEXT wait; nothing is slept twice for one failure.
    #[test]
    fn a_failure_owes_the_next_dial_its_wait_once() {
        let r = Refusals::new(REFUSED_FIRST_WAIT, REFUSED_MAX_WAIT);
        assert_eq!(r.due(), Duration::ZERO, "nothing refused, nothing owed");
        r.saw("21", "Invalid group");
        r.ended("subscribe refused");
        assert_eq!(r.due(), REFUSED_FIRST_WAIT, "the refusal's wait is owed once");
        assert_eq!(
            r.due(),
            Duration::ZERO,
            "and a dial that failed before a session ran does not owe it again"
        );
        r.saw("21", "Invalid group");
        r.ended("subscribe refused");
        assert_eq!(r.due(), REFUSED_FIRST_WAIT * 2, "the next refusal owes the next wait");
    }

    /// Each dial at the longest wait is reported (the 10-minute cadence is audible in the journal), and the
    /// ones before it are not.
    #[test]
    fn a_lane_at_its_longest_wait_says_so_at_every_dial() {
        let r = Refusals::new(REFUSED_FIRST_WAIT, REFUSED_MAX_WAIT);
        let mut at_cap = Vec::new();
        for _ in 0..12 {
            r.saw("21", "Invalid group");
            r.ended("subscribe refused");
            at_cap.push(r.at_cap());
        }
        // 6, 12, 24, 48, 96, 192, 384 are below the cap; 600 from the eighth refusal on.
        assert_eq!(
            at_cap,
            [false, false, false, false, false, false, false, true, true, true, true, true]
        );
        assert!(r.accepted());
        assert!(!r.at_cap(), "an accepted lane is at no cap");
    }

    fn runs() -> Refusals {
        Refusals::new(REFUSED_FIRST_WAIT, REFUSED_MAX_WAIT)
    }

    /// A simulated clock of real [`Instant`]s: `at(ms)` is `ms` milliseconds after one origin.
    fn clock() -> impl Fn(i64) -> Instant {
        let origin = Instant::now();
        move |ms| origin + Duration::from_millis(ms.unsigned_abs())
    }

    /// Every session-level failure the shared pump redials at its fixed 3 s (a `CONERR`, an `END`, a `LOOP`,
    /// an ack or idle timeout, a dial or read failure, a login that never reached IG) is counted into the run:
    /// the FIRST costs nothing extra (the common cause is benign: a token that expired, a socket that
    /// dropped), and each one after it asks the next dial for the stretched wait, from `first` doubling.
    #[test]
    fn a_session_failure_gets_a_free_first_try_and_then_the_stretched_wait() {
        for (name, is_conerr) in [("CONERR", true), ("drop", false)] {
            let r = runs();
            let waits: Vec<Duration> = (0..4)
                .map(|_| {
                    if is_conerr {
                        r.saw_conerr("1", "Wrong credentials");
                        r.ended("CONERR,1,Wrong credentials");
                    } else {
                        r.ended("closed: connection reset");
                    }
                    r.wait()
                })
                .collect();
            let first = REFUSED_FIRST_WAIT;
            assert_eq!(waits, [Duration::ZERO, first, first * 2, first * 4], "{name}");
        }
    }

    /// The kinds are told apart, counted into ONE streak, and worded: a verdict in IG's words, a drop in the
    /// pump's.
    #[test]
    fn every_kind_of_session_failure_is_counted_and_worded() {
        let r = runs();
        r.saw("21", "Invalid group");
        assert_eq!(r.ended("subscribe refused").kind, Kind::Subscribe);
        r.saw_conerr("1", "Wrong credentials");
        let conerr = r.ended("CONERR,1,Wrong credentials");
        assert_eq!(conerr.kind, Kind::Conerr);
        assert!(conerr.words.contains("CONERR") && conerr.words.contains("Wrong credentials"));
        r.saw_login("IG error 401: error.security.invalid-details");
        let login = r.ended("login failed: IG error 401: error.security.invalid-details");
        assert_eq!(login.kind, Kind::Credentials);
        assert!(login.words.contains("error.security.invalid-details"));
        let dropped = r.ended("closed during handshake: reset");
        assert_eq!(
            (dropped.kind, dropped.words.as_str()),
            (Kind::Dropped, "closed during handshake: reset")
        );
        assert_eq!(r.streak.get(), 4, "one streak, not one per kind");
    }

    /// A recovered run gives the lane its free first try back (the cached LOGIN's one free drop is the link's
    /// now: `crate::feed::link::ReloginGuard`, tested in `feed/link_tests.rs`).
    #[test]
    fn a_recovery_ends_the_run_it_counted() {
        let r = runs();
        assert!(!r.accepted(), "no failure was counted, so nothing to end");
        r.saw_conerr("1", "x");
        r.ended("CONERR,1,x");
        assert!(r.accepted());
    }

    /// IG answered the LOGIN with a credentials error: the same credentials get the same answer, and a
    /// documented lockout (`too-many-failed-attempts`) waits at the end of repeated tries. So the wait is the
    /// longest at once, whatever the lane was before, and every dial at it is reported.
    ///
    /// ⚠ A lane that HAS been live gets NO quick retry either, and that is a decision (the batch-4 review's
    /// MEDIUM-3 reversed a first try at the opposite): every retry is a FAILED `POST /session`, IG documents a
    /// lockout for those (threshold unknown) that also blocks the exec lane's own re-login, N lanes of one
    /// identifier multiply the burst by N, and the case the quick retry was for (a 400, 401 or key-refusing
    /// 403 on a password that is good) was never observed: IG's maintenance and overload answer 5xx, 429 and
    /// allowance 403s, which `login_refused_for_good` already treats as an ordinary drop (as it does a 403 whose
    /// code it does not know).
    #[test]
    fn a_credentials_error_waits_the_longest_wait_at_once() {
        let r = runs();
        r.live(); // a lane that was live: no 60 s blip window for a verdict (a failed login is not free)
        r.saw_login("IG error 401: error.security.invalid-details");
        assert_eq!(r.ended("login failed").kind, Kind::Credentials);
        assert!(r.first());
        assert_eq!(r.wait(), REFUSED_MAX_WAIT);
        assert!(r.at_cap(), "every dial at the longest wait is reported");
        assert_eq!(r.due(), REFUSED_MAX_WAIT, "and it is owed by the next dial");
        assert_eq!(r.due(), Duration::ZERO);
        // a test shortens it, and only it
        let short = Refusals::new(REFUSED_FIRST_WAIT, Duration::from_secs(4));
        short.saw_login("IG error 401: x");
        short.ended("login failed");
        assert_eq!(short.wait(), Duration::from_secs(4));
    }

    /// CONERR, then success: the run ends, the wait is gone, and the next failure is a free first try again.
    #[test]
    fn a_conerr_then_an_accept_resets_the_run() {
        let r = runs();
        for _ in 0..3 {
            r.saw_conerr("1", "x");
            r.ended("CONERR,1,x");
        }
        assert!(r.wait() > Duration::ZERO && r.at_cap() == (r.wait() == REFUSED_MAX_WAIT));
        assert!(r.accepted(), "a session that delivered ends the run");
        assert_eq!((r.wait(), r.due()), (Duration::ZERO, Duration::ZERO));
        r.ended("closed: reset");
        assert!(
            r.first() && r.wait() == Duration::ZERO,
            "the next failure is a free first try again"
        );
    }

    /// A SUBOK with no update behind it is silent once `after` has passed, told once per session; an update
    /// clears it; the next session's SUBOK starts the watch afresh.
    #[test]
    fn a_subscription_with_no_update_behind_its_ack_is_silent_once() {
        let s = Silence::default();
        assert!(!s.overdue(Duration::ZERO), "no SUBOK, nothing to wait for");
        s.acked();
        assert!(!s.overdue(Duration::from_secs(3600)), "not yet");
        assert!(s.overdue(Duration::ZERO), "past the bound");
        assert!(!s.overdue(Duration::ZERO), "told once, not per tick");
        s.acked();
        s.heard(Instant::now(), true, STALLED_AFTER);
        assert!(!s.overdue(Duration::ZERO), "an update ends the watch");
        s.acked();
        assert!(s.overdue(Duration::ZERO), "a new session is watched afresh");
    }

    /// The mid-session watch. A lane whose updates have been flowing and then stop while the flag says the
    /// market is open is STALLED once its latest update is `base` old: told once per session, never while the
    /// market is closed, and never before an update (that is the first-update watch's).
    #[test]
    fn a_lane_whose_updates_stop_on_an_open_market_is_stalled_once() {
        let (s, at, base) = (Silence::default(), clock(), Duration::from_secs(30));
        assert_eq!(
            s.stalled(at(1_000_000), base),
            None,
            "no update yet: the first-update watch's business"
        );
        s.acked();
        assert_eq!(s.stalled(at(1_000_000), base), None, "a SUBOK is not an update");
        s.heard(at(0), true, base);
        assert_eq!(s.stalled(at(29_999), base), None, "not yet");
        assert_eq!(s.stalled(at(30_000), base), Some(base), "the bound is reached");
        assert_eq!(s.stalled(at(90_000), base), None, "told once: the session is ending");
        // an update moves the clock: a lane that speaks every few seconds is never stalled
        let s = Silence::default();
        s.acked();
        for t in (0..120_000).step_by(5_000) {
            s.heard(at(t), true, base);
            assert_eq!(s.stalled(at(t + 4_999), base), None, "t={t}");
        }
    }

    /// A market the flag says is closed legitimately sends nothing for hours (the pump's own row says so); a
    /// stall is only a stall on a market that is open.
    #[test]
    fn a_closed_market_that_sends_nothing_is_not_a_stall() {
        let (s, at, base) = (Silence::default(), clock(), Duration::from_secs(30));
        s.acked();
        s.heard(at(0), false, base);
        assert_eq!(s.stalled(at(3_600_000), base), None, "an hour of nothing on a closed market");
        // it re-opens: the flag flip is an update, and the clock starts from it
        s.heard(at(3_600_000), true, base);
        assert_eq!(s.stalled(at(3_629_999), base), None);
        assert_eq!(s.stalled(at(3_630_000), base), Some(base));
    }

    /// A redial delivers its snapshot at once, which proves nothing about a market still moving: a market
    /// flagged open that sends nothing else would stall, redial, get its snapshot and stall again every
    /// `base` seconds for ever. So each stall that no LIVE update (one beyond the snapshot) answers doubles
    /// the next bound, up to [`STALLED_MAX`], and a market that is MOVING (two live updates within `base` of
    /// each other, not merely one that spoke once after the redial) gives the bound back.
    #[test]
    fn a_redial_that_gets_only_its_snapshot_stalls_later_each_time_and_a_moving_market_resets_it() {
        let (s, at, base) = (Silence::default(), clock(), Duration::from_secs(30));
        let session = |snapshot_at: i64, live_at: &[i64]| {
            s.acked();
            s.heard(at(snapshot_at), true, base);
            for t in live_at {
                s.heard(at(*t), true, base);
            }
        };
        // updates flowed, then stopped: 30 s
        session(0, &[1_000]);
        assert_eq!(s.stalled(at(31_000), base), Some(Duration::from_secs(30)));
        // the redial delivers its snapshot and nothing else: 60 s, then 120 s, 240 s ...
        let mut t = 40_000;
        let mut bound = Duration::from_secs(30);
        for _ in 0..4 {
            session(t, &[]);
            bound *= 2;
            assert_eq!(
                s.stalled(at(t) + bound - Duration::from_millis(1), base),
                None,
                "{bound:?}"
            );
            assert_eq!(s.stalled(at(t) + bound, base), Some(bound));
            t += 1_000_000;
        }
        // the ceiling: it never stretches past STALLED_MAX
        for _ in 0..12 {
            session(t, &[]);
            s.stalled(at(t) + STALLED_MAX, base);
            t += 10_000_000;
        }
        session(t, &[]);
        assert_eq!(s.stalled(at(t) + STALLED_MAX, base), Some(STALLED_MAX));
        // the market is back, long after its last live update: ONE live update after the snapshot does not
        // prove it moves (it may be the one tick of a thin market), so the bound is still the ceiling ...
        let back = t + 10_000_000;
        session(back, &[back + 1_000]);
        assert_eq!(
            s.stalled(at(back + 1_000) + base, base),
            None,
            "one update is not a moving market"
        );
        // ... a second, within the base bound of the first, is
        s.heard(at(back + 1_200), true, base);
        assert_eq!(
            s.stalled(at(back + 1_200) + base, base),
            Some(base),
            "recovery gives the base bound back"
        );
    }

    /// A market that is open but THIN (a steady 45 s between ticks, longer than the bound but not endless) used
    /// to be redialed once per gap: the live update that ends each gap wiped the doubling that the stall before
    /// it had earned, so the next gap stalled at the base again (~2,400 redials a day, each a WebSocket, a `warn`,
    /// an `info`, a `GapStart`/`Live` pair and a blackout). The bound resets only when the market is shown to
    /// MOVE (two live updates within `base`), so a thin market earns a bound longer than its gap in a stall or
    /// two and is quiet from then on, and a market silent for ever settles at the ceiling's cadence.
    #[test]
    fn a_thin_open_market_is_redialed_a_few_times_and_then_left_alone() {
        let few = |gap: Option<i64>| redials_in_a_day(gap);
        assert_eq!(few(Some(1)), 0, "a market that ticks every second is never stalled");
        assert_eq!(few(Some(10)), 0, "nor one that ticks every 10 s");
        assert!(few(Some(45)) <= 2, "a steady 45 s gap: {} redials in a day", few(Some(45)));
        assert!(few(Some(300)) <= 5, "a steady 5 min gap: {} redials in a day", few(Some(300)));
        assert!(
            few(Some(1_200)) <= 7,
            "a steady 20 min gap: {} redials in a day",
            few(Some(1_200))
        );
        // flagged open and silent for ever (unmeasured: a weekend whose flag is not CLOSED): the ceiling's cadence
        let silent = few(None);
        assert!((40..=60).contains(&silent), "{silent} redials in a day: about 48 at the ceiling");
    }

    /// A day of one lane against a market that ticks every `gap_s` seconds (`None`: never), as the lane lives it:
    /// the server's keepalive frame arrives every 5 s, which is where `stalled` is asked; a stall costs the
    /// pump's 3 s and a handshake (4 s) before the redial's snapshot, and a tick during that blackout is lost.
    /// Returns the redials.
    fn redials_in_a_day(gap_s: Option<i64>) -> u32 {
        let (s, at, base) = (Silence::default(), clock(), Duration::from_secs(30));
        let (mut redials, mut resume_at) = (0_u32, None::<i64>);
        s.acked();
        s.heard(at(0), true, base); // the lane starts with its snapshot
        for t in 1..86_400_i64 {
            if let Some(back) = resume_at {
                if t == back {
                    resume_at = None;
                    s.acked();
                    s.heard(at(t * 1000), true, base); // the redial's snapshot
                }
                continue;
            }
            if gap_s.is_some_and(|g| t % g == 0) {
                s.heard(at(t * 1000), true, base);
            } else if t % 5 == 0 && s.stalled(at(t * 1000), base).is_some() {
                redials += 1;
                s.session_over();
                resume_at = Some(t + 4);
            }
        }
        redials
    }

    /// Whatever a session ended with, the NEXT session's first frames (`REQOK`, `CONS`, the `SUBOK` itself)
    /// are judged on their own: the old session's last update, however old, is not evidence about them. (It
    /// used to survive every end but a stall, so a redial more than the bound after the last update, which
    /// is every redial after the 60 s idle watchdog or a long outage, was called "quiet" before its SUBOK.)
    #[test]
    fn nothing_a_dead_session_saw_is_judged_against_the_next_sessions_frames() {
        let (s, at, base) = (Silence::default(), clock(), Duration::from_secs(30));
        s.acked();
        s.heard(at(0), true, base);
        s.heard(at(1_000), true, base);
        s.session_over();
        assert_eq!(s.stalled(at(60_000), base), None, "the new session's REQOK before its SUBOK");
        // a SUBOK that never got its first update does not leave the first-update watch armed either
        s.acked();
        s.session_over();
        assert!(!s.overdue(Duration::ZERO), "the dead session's SUBOK is not the next one's");
        s.acked();
        assert!(s.overdue(Duration::ZERO), "the next session's own SUBOK is");
    }

    #[test]
    fn refusal_codes_are_worded() {
        assert!(refusal_meaning("21").contains("item"));
        assert!(refusal_meaning("23").contains("field"));
        assert!(refusal_meaning("17").contains("adapter"));
        assert!(refusal_meaning("-1").contains("venue's own"));
        assert!(refusal_meaning("0").contains("venue's own"));
        assert!(refusal_meaning("not a number").contains("refused"));
    }

    /// The Lightstreamer dial is bounded through the handshake (it stopped at the TCP phase), like
    /// `crates/bridges/deribit/tests/offline/dial_bound.rs`'s: a peer that accepts and says nothing would
    /// hold the link for ever. The mandatory TLCP subprotocol still goes out. No IG host is dialled.
    #[test]
    fn a_silent_peer_cannot_hold_the_dial_and_the_subprotocol_still_goes_out() {
        let dial = vike_bridge_core::silent_peer::dial_silent_peer("127.0.0.1:0", |url| {
            dial_ls(&url, Some(Duration::from_millis(300))).map(drop)
        });
        let request = dial.request.to_ascii_lowercase();
        let header =
            format!("sec-websocket-protocol: {}", LS_WEBSOCKET_SUBPROTOCOL.to_ascii_lowercase());
        assert!(request.contains(&header), "the upgrade lost TLCP: {}", dial.request);
    }

    fn config() -> IgConfig {
        IgConfig {
            api_key: "key".to_string().into(),
            identifier: "ident".to_string().into(),
            password: "pw".to_string().into(),
            rest_base: "http://127.0.0.1:9".into(),
            account_pin: None,
            fx_clock: None,
        }
    }

    /// The gatewayhub's `IG_ROW` shape: quotes and candles on the one connection, each on its own number, no seed.
    fn row() -> MarketDataLimits {
        MarketDataLimits {
            streams_per_connection: [None, Some(16), None, Some(24)],
            max_connections: Some(1),
            seed: vike_data::market_data_limits::MarketDataSeed::Snapshot,
            seed_budget_percent: 0,
            ..vike_bridge_core::data_client::bus::engine::row_for_tests("ig", 16)
        }
    }

    /// A sink of a stream's health and its quotes.
    #[derive(Default)]
    struct Said(Mutex<Vec<String>>);

    impl vike_data::DataClientSink for Said {
        fn seed_bars(&self, _: vike_model::SeriesKey, _: Vec<vike_marketdata::Bar>) {}
        fn close_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
        fn forming_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
        fn mark_tick(&self, _: vike_model::InstrumentKey, _: f64, _: i64) {}
        fn quote(&self, key: vike_model::InstrumentKey, quote: TickQuote) {
            let line = format!("quote {} {}", key.symbol.as_str(), quote.bid);
            self.0.lock().unwrap().push(line);
        }
        fn trade(&self, _: vike_model::InstrumentKey, _: vike_marketdata::TickTrade) {}
        fn book(&self, _: vike_model::InstrumentKey, _: Arc<vike_marketdata::L2Book>) {}
        fn stream_status(
            &self,
            _: &str,
            symbol: &str,
            stream: vike_model::StreamWord,
            status: vike_model::StreamStatus,
        ) {
            let word = match status {
                vike_model::StreamStatus::GapStart { .. } => "GapStart",
                vike_model::StreamStatus::Stale { .. } => "Stale",
                vike_model::StreamStatus::Live { .. } => "Live",
            };
            self.0.lock().unwrap().push(format!("{symbol} {stream} {word}"));
        }
    }

    /// **The connection's session says `Connected` on its first confirmed frame, in the engine's words, and a line is
    /// routed by the stream its session names**: the session's own `PROBE` confirms it (`LIVE · IG`); a subscription's
    /// update is its quote stream's quote; a `REQERR` of another's is that stream's `Stale` alone (IG answered: no gap),
    /// its `add` asked again on its own ladder. The engine forwards its `Live` to the session client and writes nothing
    /// itself, so this is the pin that `crates/vike-ops/tests/venues/feed_success_disclosure_gate.rs`, a text scan of the
    /// engine's call site, cannot be.
    #[test]
    fn a_lanes_session_says_live_on_its_first_confirmed_frame() {
        use vike_bridge_core::data_client::bus::client::DataClientBusClient;
        use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
        use vike_data::DataClient;
        use vike_model::feed_status::DataClientConnectionState;
        crate::epic::hold_kept_list_for_tests();
        let wire = FakeWire::new();
        let spec = DataClientSpecIg::new(config()).with_test_timing(
            Duration::from_secs(60),
            Duration::from_secs(60),
            REFUSED_MAX_WAIT,
        );
        let engine =
            DataClientBusEngine::with_dial(spec, row(), wire.dial(), Arc::new(vike_model::now_ms))
                .expect("the engine serves the ig row");
        let said = Arc::new(Said::default());
        let mut client = DataClientBusClient::new(
            Arc::new(engine),
            Arc::clone(&said) as Arc<dyn vike_data::DataClientSink>,
            || {},
        );
        client.subscribe_quotes(Symbol::new("EURUSD")).expect("quotes");
        client.subscribe_quotes(Symbol::new("GBPUSD")).expect("quotes of another epic");
        wait_until("both adds", || wire.conns().first().is_some_and(|c| c.sent().len() == 2));
        let conn = wire.conns()[0].clone();
        assert_eq!(wire.conns().len(), 1, "one connection for the client");
        assert_eq!(
            conn.sent(),
            ["add\nPRICE:CS.D.EURUSD.MINI.IP", "add\nPRICE:CS.D.GBPUSD.MINI.IP"],
            "the engine's adds, which the session writes as controls"
        );
        conn.push("\nPROBE");
        wait_until("live", || client.status().state == DataClientConnectionState::Connected);
        assert_eq!(client.status().text, "LIVE · IG");
        conn.push("PRICE:CS.D.EURUSD.MINI.IP\nU,1,1,1.1|1.2|1792433954526|DEAL         ");
        conn.push("PRICE:CS.D.GBPUSD.MINI.IP\nREQERR,2,21,Invalid group");
        wait_until("the quote and the refusal", || said.0.lock().unwrap().len() >= 3);
        assert_eq!(
            *said.0.lock().unwrap(),
            ["quote EURUSD 1.1", "GBPUSD quotes Stale", "GBPUSD tape-hole Stale"]
        );
        client.shutdown();
    }
}
