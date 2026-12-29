//! **The ONE market-data engine of a venue whose connections it owns** ([`DataClientBusEngine`] over the venue's
//! [`DataClientBusVenue`]; `docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`).
//! One engine per venue per process: every holder (a pump, a recorder lane, a strategy lane, a DOM window) of one
//! venue stream holds the SAME stream, on the same connection, with one book and one seed. A venue keeps its
//! transport's address, its subscribe and unsubscribe messages, its frame reader and decoders, its seed source and its
//! limits row; everything else is here once.
//!
//! - **One number decides sharing** (the row's `streams_per_connection`, per class: decision 0333). A stream is placed
//!   on the first connection of its class and route with room, else on a new connection while the row's
//!   `max_connections` allows, else refused in words. At `1` no connection ever has room, so every stream gets its
//!   own: the same code serves both modes, and nothing above the engine knows which a venue runs.
//! - **A connection never carries two classes**, so a top-of-book reset costs no book re-seed, except on a venue that
//!   gives a route ONE connection for every class ([`DataClientBusVenue::ONE_CONNECTION`]: ig's link, alpaca's socket
//!   per route), where each class counts against its own number on that one connection. Each connection is one
//!   thread on the shared market driver (`crate::websocket_session::market`'s `run_market_on`: the row's watchdogs,
//!   keepalive, notice and the one reconnect ladder). Its dial carries every stream it holds (the replay after a
//!   reconnect, batched by construction); a stream that joins or leaves an open connection is an in-place subscribe
//!   or unsubscribe message, written before the next read. A new connection waits the row's `dial_spacing` after the
//!   last, and any wait the venue holds its dials for ([`DataClientBusVenue::dial_hold`]: a lockout, a closed market).
//! - **A `Reopen` row's stream set is fixed at open** (oanda's `instruments=`): a stream that joins or leaves sends no
//!   message; a connection carrying the new set is dialled on a thread of its own while the old one serves, and
//!   replaces it at the next read once it is up (make before break: no read stops, no stream it carried hears a word).
//!   Its newly carried streams are told `Open`; a dial that fails says its word to them alone and is asked again after
//!   the session's backoff.
//! - **Every subscribe and unsubscribe message is paced**: one gate per engine at the row's `subscribe_pacing` (a
//!   market-data number of its own: never a venue's order-path rate row, so a costly subscribe, deribit's 3,000 credits,
//!   never slows an order socket; none: unpaced).
//! - **The per-IP ceilings** (the row's `max_connections` and `max_subscriptions`, every class together) are counted
//!   in a [`DataClientBusIpBudget`]: the venue's shared one where its exec side's sockets spend the same ceiling
//!   (hyperliquid: [`DataClientBusVenue::ip_budget`]), else the engine's own. A stream past either is refused in words.
//! - **Frames are routed by their OWN stream name**, never by the connection's: the venue's reader names the stream a
//!   frame belongs to ([`DataClientBusFrame`]), and a frame of no held stream is dropped, counted and said in the
//!   journal (once a minute), never handed to another stream. A stream's decoder state (a bar's rollover cursor, a
//!   trade tape's) lives with the stream ([`DataClientBusDecoder`]), across reconnects, and goes with it. A venue's
//!   refusal frame ([`DataClientBusFrame::Refused`]) is said in the journal and ends nothing: a refusal is no
//!   transport outage (decision 0336), so it opens no gap on any stream of the connection; it used to end the
//!   connection, which opened a gap on every stream it carried and, after the reconnect, left the refused one's open
//!   for good (a link dead-man trip of the whole venue on a mistyped name). A refusal the venue can attribute
//!   ([`DataClientBusFrame::RefusedOf`]: a subscribe's echoed id, deribit; the quoted subscription, hyperliquid) is
//!   acted on per stream: a rate limit asks those streams again after the venue's depth backoff through the
//!   subscribe pacing, a refusal for good makes them `Stale` (their first frame after says `Live`), a refusal for now
//!   ([`DataClientBusFrame::RefusedFor`]) makes them `Stale` and asks again after the venue's wait, and a refused
//!   stream opens no gap when its connection drops later.
//! - **How a connection ended is the venue's word, per answer** ([`DataClientBusEnd`]): a dial that failed says it
//!   ([`DataClientBusDialError`]), and so does a frame that ends the connection ([`DataClientBusFrame::Ends`]); every
//!   gap the end opens says `GapStart` for a transport end and `Stale` for one the venue ANSWERED (a 4xx, a refused
//!   login: the link is up, so the dead-man counts nothing, decision 0336). Never an engine rule: ibkr's persistent
//!   refusal is a drop on purpose (decision 0220).
//! - **One book per book stream, per holder grid**: the stream's diffs are folded once per distinct grid its holders
//!   ask for (a pump's tick, or the grid the seed infers), from one seed. A holder hands its grid at `hold` (a session
//!   lane, the grid its venue answers: [`super::client::DataClientBusClientVenue::book_grid`]); a holder's grid the
//!   venue's fold moves (polymarket's `tick_size_change`) is the grid its book is rebuilt on after a drop. A holder's
//!   grid moves when the symbol's does ([`DataClientBusLease::regrid`]: the tick pump follows its symbol's grid cell,
//!   G4-b): it leaves its grid's book for the new grid's, re-seeded where no holder folds it yet.
//! - **Book re-seeds are per BOOK, in place** (decision 0333): a gap re-seeds that book alone after the venue's depth
//!   backoff, never reconnecting a connection; a connection's reset re-seeds that connection's books, queued; a book
//!   with no checksum re-seeds on a timer whose phase is its own and whose interval the seed budget bounds
//!   (`super::seed`). A REST seed (a `Rest` row) goes through the venue's per-IP seed gate and is charged into the
//!   gatewayhub's ledger; its diffs are held from the moment its request goes out and spliced onto the snapshot by the
//!   venue's own fold rule; a held tail that does not line up is a gap.
//! - **A book that seeds on its own stream** (a `Resubscribe` row: bybit, okx, deribit, hyperliquid) is seeded by the
//!   whole-book frame its subscribe brings ([`DataClientBusVenue::book_snapshot`]): a connection's open, a gap's retry
//!   and a timed re-seed (a venue with one: deribit's `prev_change_id` chain needs none) are an unsubscribe and a
//!   subscribe of the book on the open connection, no REST and no reconnect; a frame that is a whole book every time
//!   (okx's `books5`, hyperliquid's `l2Book`) rebuilds the book on each. The re-subscribes one pass of a connection finds
//!   due go out together, at most the row's `args_per_op` books a message, and the row's `reseed_window` floors every
//!   book's timed phase so the books of one window are due together (okx's 480 subscribe operations an hour per
//!   connection).
//! - **A snapshot stream** ([`DataClientBusVenue::book_snapshot_stream`]: the binance family's `@depth20@100ms`) seeds
//!   on its own frames on any row: each whole book rebuilds its book, no seed is asked (no REST, no re-subscribe, no
//!   timer), and a frame of it that is no whole book is dropped, never folded.
//! - **The health voice**: per book, `GapStart` once per outage, `Live` before the first book after one, `Stale`
//!   when the book stops updating behind a live socket ([`crate::stream_health::StreamHealth`]); per top-of-book
//!   stream, `GapStart` when its connection drops and `Live` before its first quote after, so a recorded L1 tape
//!   carries its holes (a session lane says them on `StreamLabel::Quotes` and as the quote tape's hole,
//!   `vike_model::StreamWord::TapeHole`, the one word the recorder stores it under; a pump's link hears the BOOK
//!   stream's alone, so a quotes gap trips neither the reconcile gate nor the dead-man); per connection,
//!   [`DataClientBusHolderEvent::Open`], [`DataClientBusHolderEvent::Live`] and [`DataClientBusHolderEvent::Down`].
//!   A non-book stream's voice is its venue's ([`DataClientBusVenue::voice`]): its gaps (a top stream's by default, a
//!   bars stream's `Live` after the frame's events, a stream's `Live` at any frame of it where the venue says so:
//!   polymarket's trades), its freshness, and a stall that re-subscribes it alone.
//! - **What a book says beside itself** (a recorded snapshot, delta or anchor, a derived quote:
//!   [`DataClientBusVenue::book_events`]) is told to its holders after the book; the whole-book lane writes it.
//!
//! ⚠ **A holder never calls the engine from its `event`**: events are delivered under the connection's lock, so a
//! `hold` or a lease drop from inside one would wait for itself. A holder's work that may block (a warm-up fetch) runs
//! on a thread of its own.
//!
//! - **A polled route** ([`DataClientBusVenue::polls`]: oanda's candles, fxcm's Offers table) dials nothing: its
//!   connection reads by the venue's request ([`DataClientBusVenue::poll`]), one at a time, the row's `poll` quiet after
//!   each, end to start (a longer one when the venue says every wanted market is closed, ended by a newly held stream),
//!   and each frame it answers is routed and decoded as a stream's frame, never deduplicated. A poll that fails or panics
//!   ends the session in the venue's word, so the health voice and the session's backoff are a stream's.
//! - **A venue of ONE connection** (a row of `max_connections` 1) whose connection holds its most of a class refuses the
//!   next by its cap ([`RefusalDataClientBus::SymbolsFull`], the row's number), not by connections.
//! - **A connection whose last stream left is closing until its thread ends**, still counted in the per-IP ceilings; a
//!   stream they would refuse meanwhile takes it back (the same connection, its thread going on) instead.
//! - **A holder that panics is detached** (`HolderGuarded`): said once, told nothing more, its lease still its stream's;
//!   the connection's thread, the poll and the borrowed hand-off serve the stream's other holders on.
//! - **A connection the venue's exec side owns is BORROWED** (a `Borrowed` row: ctrader's actor, ibkr's gateway session,
//!   dukascopy's sidecar): no thread, no dial and no socket of the engine's; the venue's hand subscribes through its own
//!   handle and its own thread pushes the decoded events in ([`borrowed`]'s module doc is that half's contract).
//! - **What an engine holds is read in one step** ([`sockets`]): its connections and streams per class, and its dials,
//!   session ends and REST seeds since its start, counted per dial, end and seed, never per frame.
//!
//! The rows this engine serves today: `Owned`, `Poll` with the row's pace, or `Borrowed` subscribing in place; `InPlace`,
//! or `Reopen` where the dial carries its streams; a REST seed (the binance family), a seed on the stream
//! (`Resubscribe`: bybit, okx, deribit, hyperliquid), or none (`Snapshot`) on a row with no book class or a borrowed one;
//! a snapshot stream seeds on its own frames on any of them.
//! A row it does not serve is refused at construction, in words.

pub mod borrowed;
pub mod sockets;

use std::any::Any;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use vike_data::DataClientError;
use vike_data::market_data_limits::{
    MarketDataClass, MarketDataLimits, MarketDataOwnership, MarketDataPoll, MarketDataSeed,
    MarketDataSubscribe,
};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol};
use vike_model::{StreamStatus, Venue};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;
use vike_venues::reconnect::ReconnectBackoff;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_timings::{VenueTimingsDepth, VenueTimingsValue};

use super::ip_budget::{DataClientBusIpBudget, DataClientBusIpTicket, DataClientBusIpUse};
use super::seed::{
    DataClientBusPriority, DataClientBusSeedCost, DataClientBusSeeds, DataClientBusSnapshot,
    SeedDone, SeedJob, next_reseed_ms, reseed_interval_ms, reseed_phase_ms, seed_budget_per_min,
    seed_run,
};
use crate::data_client::event::DataClientEvent;
use crate::depth::{
    FAULT_LOG_EVERY, RESEED_HELD_DIFFS_MAX, WebsocketSessionDepthFaultLog,
    WebsocketSessionDepthOperation, infer_tick_size,
};
use crate::ratelimit::RateGate;
use crate::stream_health::StreamHealth;
use crate::websocket::WebsocketSessionUserStreamTungstenite;
use crate::websocket_session::market::{
    WebsocketSessionFrameOutcome, WebsocketSessionMarketOptions, WebsocketSessionMarketStream,
    WebsocketSessionMarketStreamTungstenite, WebsocketSessionStatus, connect_market_socket,
    run_market_on,
};
use crate::websocket_session::user::WebsocketSessionUserError;

vike_errors::error_enum! {
    /// The engine's own refusals of a stream (`DataClientBusEngine`'s `hold`): a venue's refusal of its name is the
    /// venue's own, carried with its id ([`DataClientBusVenue::wire`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDataClientBus with ids RefusalDataClientBusId {
        /// The venue's most connections of this class are open: a retry meets the cap again, an operator mends it.
        ConnectionsFull { venue: Venue, open: usize, class: &'static str, max: usize, stream: String }
            => "bridge.market_data.connections_full":
            "{venue}: {open} {class} connections are open, the venue's most ({max}): `{stream}` was not subscribed",
        /// The venue's most subscriptions are held on this IP, its exec side's included: a retry meets the ceiling
        /// again until a stream or an account's socket goes.
        SubscriptionsFull { venue: Venue, open: usize, max: usize, stream: String }
            => "bridge.market_data.subscriptions_full":
            "{venue}: {open} subscriptions are held on this IP (its order side's included), the venue's most ({max}): \
             `{stream}` was not subscribed",
        /// A venue of ONE connection (a row of `max_connections` 1: fxcm's poll, dukascopy's sidecar, ig's link) holds
        /// its most symbols of this class: its cap is the row's number, which a retry meets again until one goes.
        SymbolsFull { venue: Venue, open: usize, class: &'static str, max: usize, stream: String }
            => "bridge.market_data.symbols_full":
            "{venue}: {open} {class} symbols are held, the venue's most ({max}): `{stream}` was not subscribed",
        /// A borrowed connection the venue's hand could not open (its gateway refused the dial, a port is closed): the
        /// hold is refused, and so is every hold until the venue's backoff has run.
        NoConnection { venue: Venue, symbol: String, why: String }
            => "bridge.market_data.no_connection": "{venue}: no market-data connection for {symbol}: {why}",
        /// The OS refused the connection's thread: nothing was subscribed.
        ThreadUnstarted { venue: Venue, class: &'static str, why: String }
            => "bridge.market_data.thread_unstarted": "{venue}: the {class} connection thread could not start: {why}",
    }
}

/// The name of every engine connection thread (`{hub}-{role}`, at most 15 bytes): the venue, the class and the route
/// are fields of its span.
pub const DATA_CLIENT_BUS_THREAD: &str = "gw-md-conn";

/// How often a connection that keeps reading data looks at its books' timers (a dataless read tick looks every time).
const SCAN_EVERY_MS: i64 = 250;

/// One stream a holder asks for: its class, its symbol (the holder's spelling) and, for a bar stream, its interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataClientBusStream {
    /// The folded L2 book.
    Book(Symbol),
    /// The book's top levels, the stream a reader that needs only the top holds (the tick pump): the venue's shallow
    /// book stream (bybit's `orderbook.50`, okx's `books5` snapshot, the binance family's `@depth20@100ms` snapshot); a
    /// venue with none names its `Book` stream's wire, so the two are ONE stream there (deribit, hyperliquid).
    ShallowBook(Symbol),
    /// Top of book.
    Top(Symbol),
    /// Trade prints.
    Trades(Symbol),
    /// One bar series.
    Bars(Symbol, BarInterval),
    /// The venue's mark (and the funding its frame states).
    Mark(Symbol),
}

impl DataClientBusStream {
    /// The class whose pool the stream rides.
    #[must_use]
    pub fn class(&self) -> MarketDataClass {
        match self {
            Self::Book(_) | Self::ShallowBook(_) => MarketDataClass::Book,
            Self::Top(_) => MarketDataClass::Top,
            Self::Trades(_) => MarketDataClass::Trades,
            Self::Bars(..) | Self::Mark(_) => MarketDataClass::BarsMark,
        }
    }

    /// The symbol, as the holder spelled it.
    #[must_use]
    pub fn symbol(&self) -> Symbol {
        match self {
            Self::Book(s)
            | Self::ShallowBook(s)
            | Self::Top(s)
            | Self::Trades(s)
            | Self::Bars(s, _)
            | Self::Mark(s) => *s,
        }
    }
}

/// Where a stream rides and what the venue calls it: the connection route (the address a connection of its class
/// dials, without the stream list) and the stream's wire name. Two holders whose streams have the same wire hold ONE
/// stream.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DataClientBusWire {
    /// The connection's route (a URL base).
    pub route: String,
    /// The stream's name on the wire.
    pub name: String,
}

/// What a frame is, as the venue's reader says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataClientBusFrame<'f> {
    /// A frame of the stream named so on the wire: borrowed from the frame, or built where the frame names its stream
    /// apart (okx's `funding-rate` push names the mark stream it rides with).
    Stream(Cow<'f, str>),
    /// A frame of the connection itself (a subscribe ack, a pong): no stream's.
    Control,
    /// A frame that names no stream: dropped and counted, never routed.
    Unnamed,
    /// The venue refused a request of the connection that it does not name, in its words. **A refusal is no
    /// transport outage** (decision 0336): the venue answered, so the connection stays and none of its streams opens a
    /// gap (a gap there is a link dead-man window, and a mistyped name would cancel and halt the venue). The refusal
    /// is said in the journal, at most once a minute per connection. A venue that can name what it refused says
    /// [`Self::RefusedOf`] instead.
    Refused(String),
    /// The venue's answer refuses the streams [`DataClientBusRefused`] names. `retry`: a refusal the venue lifts (a
    /// rate limit), so the engine sends their subscribe again after the venue's depth backoff, through the subscribe
    /// pacing; otherwise for good (an unknown or expired name): their holders are told `Stale` once and the journal
    /// says so once, the connection and every other stream untouched. Neither opens a gap. A stream's first frame
    /// after says `Live`. An answer that refuses nothing (every name served) is an acknowledgement.
    RefusedOf { of: DataClientBusRefused<'f>, retry: bool, why: String },
    /// The venue's answer refuses the streams [`DataClientBusRefused`] names FOR NOW: their holders are told `Stale`
    /// once (an episode's first refusal), and their subscribe goes out again after `after`, the venue's own wait (ig's
    /// ladder); no gap, the connection and every other stream untouched. A stream's first frame after says `Live`.
    RefusedFor { of: DataClientBusRefused<'f>, after: Duration, why: String },
    /// The venue's answer ENDS the connection (alpaca's `402`/`406`/`409` before it closes the socket, ig's `CONERR`):
    /// it ends now, its streams' gaps say `end`'s word (`DataClientBusEnd`), and it reopens after its backoff.
    Ends { why: String, end: DataClientBusEnd },
}

/// How a connection ended, as its venue reads the end: the word every gap the end opens says (decision 0336 point 7).
/// It is the VENUE's choice, per answer, never a rule of the engine: ibkr's persistent data refusal is a drop on
/// purpose (decision 0220).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataClientBusEnd {
    /// The transport ended (a dial or a timeout, a dropped or ended socket, a 5xx): `GapStart`, a link outage.
    #[default]
    Transport,
    /// The venue ANSWERED (a 4xx on the open, a refused login, a verdict frame): the link is up and the streams have no
    /// data, so their gaps say `Stale`, which the link dead-man never counts; the next data says `Live` all the same.
    Answered,
}

impl DataClientBusEnd {
    /// The word `gap` (a `GapStart` a stream's health just opened) is said in: itself, or `Stale` at its start.
    #[must_use]
    pub fn says(self, gap: StreamStatus) -> StreamStatus {
        match (self, gap) {
            (Self::Answered, StreamStatus::GapStart { at_timestamp_ms }) => StreamStatus::Stale {
                newest_data_timestamp_ms: at_timestamp_ms,
                now_ms: at_timestamp_ms,
            },
            (_, other) => other,
        }
    }
}

/// A dial that failed, and how (`DataClientBusEnd`): a dial of the day's `String` is a transport failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataClientBusDialError {
    /// The failure, in its words (never the URL: it may carry an account).
    pub why: String,
    /// The word the gaps it opens say.
    pub end: DataClientBusEnd,
}

impl DataClientBusDialError {
    /// A failed open the venue ANSWERED (a 4xx, a refused login).
    #[must_use]
    pub fn answered(why: impl Into<String>) -> Self {
        Self { why: why.into(), end: DataClientBusEnd::Answered }
    }
}

impl From<String> for DataClientBusDialError {
    fn from(why: String) -> Self {
        Self { why, end: DataClientBusEnd::Transport }
    }
}

impl From<&str> for DataClientBusDialError {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

/// What one poll of a route answered ([`DataClientBusVenue::poll`]): its frames, each routed and decoded as a frame of
/// the stream it names, and when the next poll is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataClientBusPolled {
    /// The frames, in order (a frame per wanted symbol it priced, or one for several: the venue's reader routes them).
    pub frames: Vec<String>,
    /// The quiet before the next poll.
    pub next: DataClientBusPollNext,
}

/// The quiet after a poll, the venue's reading of its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataClientBusPollNext {
    /// The row's `poll.every` (fxcm's 2 s).
    Every,
    /// Every wanted symbol's market was closed: the row's `poll.closed_every` (fxcm's 30 s), ended by a newly wanted
    /// stream.
    Closed,
    /// The venue's own quiet (oanda's candle cadence, a twelfth of the interval).
    After(Duration),
}

/// How a non-book stream says its health (the module doc's health voice), the venue's per stream
/// ([`DataClientBusVenue::voice`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DataClientBusVoice {
    /// The stream says its connection's drops: `GapStart` (or `Stale`, an answered end), and `Live` at its next data.
    pub gaps: bool,
    /// `Stale` once no data came for this long behind a live connection, `Live` at the next: armed when its subscribe
    /// goes out and again at a frame of it that holds no data (an ack); a quote or a trade ages by its own stamp.
    pub freshness: Option<Duration>,
    /// A stream that had data and stalled ([`DataClientBusStall`]); `None`: a quiet stream is no stall (or not now).
    pub stall: Option<DataClientBusStall>,
    /// Its gap closes (`Live`) at its first routed frame after the drop, whatever the frame decodes to; `false` (the
    /// default): at its next data. Polymarket's trades: a print can be hours away, and the `book` frame a reconnect's
    /// subscribe brings proves the stream flows.
    pub live_at_frame: bool,
}

/// A stall watch: a stream that had data and has none for `after` behind a live connection says `GapStart` and is
/// subscribed again in place, alone (a re-open of the set on a `Reopen` row); each stall in a row doubles `after`, at
/// most `max`; its next data resets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataClientBusStall {
    /// The first silence that counts.
    pub after: Duration,
    /// The longest a doubled silence grows.
    pub max: Duration,
}

/// What a venue's refusal names ([`DataClientBusFrame::RefusedOf`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataClientBusRefused<'f> {
    /// Every name request `id` asked: the number the engine gave its subscribe ([`DataClientBusVenue::subscribe_frame`]),
    /// which a venue whose replies echo it ([`DataClientBusVenue::ANSWERS_BY_ID`]) hands back.
    Request(u64),
    /// The names request `id` asked that are NOT among these, the names the venue served: deribit answers a subscribe
    /// with the channels it matched, so one missing there was refused.
    RequestExcept(u64, Vec<String>),
    /// One stream, by its wire name (hyperliquid's error quotes the subscription it refused).
    Stream(Cow<'f, str>),
}

/// One stream's decoder state, the venue's own (a bar's rollover cursor, a trade tape's): `None` when the stream
/// starts, kept across its connection's reconnects, dropped with the stream.
pub type DataClientBusDecoder = Option<Box<dyn Any + Send>>;

/// The stream's decoder state as a `T`, made by `T::default()` on the stream's first frame; `None` only when it holds
/// another type (a venue keeping two kinds of state on one stream: its bug).
pub fn decoder_state<T: Default + Send + 'static>(
    state: &mut DataClientBusDecoder,
) -> Option<&mut T> {
    let state: &mut (dyn Any + Send) =
        &mut **state.get_or_insert_with(|| -> Box<dyn Any + Send> { Box::new(T::default()) });
    state.downcast_mut()
}

/// A venue on the engine: only what is the venue's. A venue whose connections the engine owns (`Owned`, `Poll`) answers
/// the transport hooks; one whose connection it borrows (`Borrowed`) the `borrow_*` hooks, and its transport hooks are
/// never asked.
pub trait DataClientBusVenue: Send + Sync + 'static {
    /// The venue every journal line and seed charge names.
    const VENUE: Venue;
    /// Whether a dial's address carries its streams (binance's combined URL); `false`: the address is the route alone
    /// and every stream is subscribed by a message once the connection opens (bybit, okx).
    const DIAL_CARRIES_STREAMS: bool = true;
    /// Whether the venue's reply to a subscribe echoes the `id` the engine numbered it with
    /// ([`DataClientBusVenue::subscribe_frame`]), so a refusal can name it ([`DataClientBusRefused::Request`]): the
    /// engine then keeps each subscribe's names until its answer, or the connection's end (deribit's JSON-RPC).
    const ANSWERS_BY_ID: bool = false;
    /// Whether the venue gives a route ONE connection for every class (ig's one link, alpaca's socket per route: a
    /// second one is refused or suspends the key): a connection is then found by its route alone and carries streams of
    /// several classes, each class up to its own `streams_per_connection`. `false`: a connection holds one class.
    const ONE_CONNECTION: bool = false;
    /// A `Borrowed` row: how many pushed events wait between the venue's reader and the holders (dukascopy's sidecar
    /// reader is never held back by a holder); a tick past it is dropped and counted. `0`: the venue's thread hands
    /// each event to the holders itself.
    const PUSH_QUEUE: usize = 0;

    /// `stream`'s route and wire name; `Err` is the venue's refusal, its id kept (a refusal enum's `.carried()`; free
    /// text, a name with no kept row, `.into()`).
    ///
    /// # Errors
    /// The venue cannot route `stream`.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal>;

    /// The address a connection of `route` dials, carrying `names` from its open where
    /// [`DataClientBusVenue::DIAL_CARRIES_STREAMS`].
    fn dial_url(&self, route: &str, names: &[&str]) -> String;

    /// The message that subscribes `names` on an open connection; `id` numbers it.
    fn subscribe_frame(&self, names: &[&str], id: u64) -> String;

    /// The message that unsubscribes `names` on an open connection.
    fn unsubscribe_frame(&self, names: &[&str], id: u64) -> String;

    /// Which stream `frame` belongs to.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f>;

    /// Decode one frame of the non-book `stream`: every event it holds, each with its sequence (a trade's id; `0`
    /// when it has none). `stream` is a holder's spelling; `state` is the stream's own (the venue's to fill).
    fn decode(
        &self,
        stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    );

    /// Fold one book frame into every one of `books` (one per grid, all on one sequence): `Updated` (with the frame's
    /// venue time in ms, `0` for none), `Gap` (folded nowhere), or `Ignored`.
    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation;

    /// The book frame `frame` when it is a WHOLE book, with its venue time in ms (`0` for none): the frame a subscribe
    /// brings, or every frame of a snapshot stream; `None` for a diff or any other frame. Asked of every book frame of
    /// a book that seeds on its own stream (a `Resubscribe` row) before its fold, so a diff must be told apart cheaply.
    fn book_snapshot(&self, _frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        None
    }

    /// Whether `stream`'s book re-seeds on the timer (a book with no checksum); `false` for a stream whose every frame
    /// is a whole book.
    fn timed_reseed(&self, _stream: &DataClientBusStream) -> bool {
        true
    }

    /// Whether `stream` is a snapshot stream, every frame of it a WHOLE book that seeds its book whatever the row's
    /// seed (the binance family's `@depth20@100ms`): no REST seed, no re-subscribe and no timed re-seed is asked for
    /// it, each frame [`Self::book_snapshot`] reads rebuilds the book, and any other frame of it is dropped, never
    /// folded. The answer is the same for every stream of one wire. `false`: the row's seed.
    fn book_snapshot_stream(&self, _stream: &DataClientBusStream) -> bool {
        false
    }

    /// The book's REST seed (blocking, bounded by the venue's agent); never asked of a venue whose books seed on their
    /// own stream (a `Resubscribe` row).
    ///
    /// # Errors
    /// The fetch failed, in its words.
    fn seed(&self, _stream: &DataClientBusStream) -> Result<DataClientBusSnapshot, String> {
        // not-a-refusal: a REST row on a venue with no REST seed is a table bug, said in the book's fault log
        Err(format!(
            "{}: the venue's books seed on their own stream, never by REST",
            Self::VENUE.word()
        ))
    }

    /// Where a REST seed of `stream` spends: a book's snapshot, or a bars stream's fill (its venue's `bars_seed`, asked
    /// where the venue `FILLS_BARS`: `super::client::DataClientBusClientVenue`); nothing by default, for a venue whose
    /// books seed on their own stream.
    fn seed_cost(&self, _stream: &DataClientBusStream) -> DataClientBusSeedCost {
        DataClientBusSeedCost { pool: "", market: VenueRateLimitsMarket::Perp, weight: 0 }
    }

    /// The session options of a connection of `class` on `route`: the venue's pump row (watchdogs, keepalive, the
    /// reconnect ladder, the dial bound) and its notice hook.
    fn session(
        &self,
        class: MarketDataClass,
        route: &str,
    ) -> WebsocketSessionMarketOptions<'static>;

    /// The venue's depth row: the book's backoff, freshness and timed re-seed. A venue with no book takes
    /// [`BOOKLESS_DEPTH`], whose backoff alone is read (a refusal the venue lifts asks again after it).
    fn depth_timings(&self) -> VenueTimingsDepth {
        BOOKLESS_DEPTH
    }

    /// The per-IP count the venue's exec side shares with the engine (its own sockets count in it); `None`: the
    /// engine counts its own connections and subscriptions alone.
    fn ip_budget(&self) -> Option<Arc<DataClientBusIpBudget>> {
        None
    }

    /// A wait the next dial of `route` takes first, stop-aware, asked again when it has run (ig: a refused login's
    /// lockout, a closed FX market); `None`: dial now.
    fn dial_hold(&self, _route: &str) -> Option<Duration> {
        None
    }

    /// Whether `route`'s connections are a POLL: the venue has no stream there and reads it by a request (oanda's
    /// candles, fxcm's Offers table), which the engine asks through [`Self::poll`] on the row's `poll` pace, never
    /// dialling. A stream joining or leaving one sends no message: the next poll reads the streams held then.
    fn polls(&self, _route: &str) -> bool {
        false
    }

    /// One poll of `route` for the streams `names` (blocking, bounded by the venue), asked at `asked` (the engine's
    /// clock, ms; fxcm stamps a quote `asked - age`): its frames and the quiet before the next. `Err`: it failed, in the
    /// venue's word ([`DataClientBusDialError`]: an answered refusal is `Stale`); the connection ends and polls again
    /// after the session's backoff, a panic the same.
    ///
    /// # Errors
    /// The poll failed.
    fn poll(
        &self,
        _route: &str,
        _names: &[&str],
        _asked: i64,
    ) -> Result<DataClientBusPolled, DataClientBusDialError> {
        // not-a-refusal: a route the venue says it polls with no poll of its own is the venue's bug
        Err(format!("{}: the venue polls no route", Self::VENUE.word()).into())
    }

    /// How the non-book `stream` says its health; asked when it starts, and again at each check for its stall watch.
    /// The default is today's: a top-of-book stream says its connection's gaps, every other says nothing.
    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        DataClientBusVoice { gaps: stream.class() == MarketDataClass::Top, ..Default::default() }
    }

    /// What one applied frame of the book `stream` says BESIDE the book, into `out` (polymarket's recorded snapshots,
    /// deltas and anchors, its derived quote); asked after every frame that changed the book (a fold's `Updated`, a
    /// whole book), with the stream's own decoder state and the book as folded (its first grid's). The holders hear
    /// each after the book. None by default.
    fn book_events(
        &self,
        _stream: &DataClientBusStream,
        _state: &mut DataClientBusDecoder,
        _frame: &str,
        _book: &L2Book,
        _out: &mut dyn FnMut(DataClientEvent),
    ) {
    }

    /// A `Borrowed` row: open the venue's hand on the connection its exec side owns, lazily, at the first stream held,
    /// on that caller's thread (ibkr dials through its gateway gate; ctrader's actor is up already). Every event of the
    /// connection goes in through `push` from then on ([`borrowed::DataClientBusPush`]). A failed open is remembered
    /// for the venue's session backoff: every hold inside it answers its words and asks nothing.
    ///
    /// # Errors
    /// The connection could not be opened, in the venue's word.
    fn borrow_open(
        &self,
        _push: borrowed::DataClientBusPush,
    ) -> Result<(), DataClientBusDialError> {
        // not-a-refusal: a borrowed row on a venue with no hand is the venue's bug
        Err(format!("{}: the venue lends no connection", Self::VENUE.word()).into())
    }

    /// A `Borrowed` row: subscribe the stream `name` through the venue's handle, on the caller's thread (it may wait for
    /// the venue's answer). `joining`: the stream streams already and one more holder joins it (a venue that answers
    /// each holder, ctrader's trend-bar seed per subscribe; every other answers `Ok` at once). A bars holder awaits the
    /// seed its subscribe asks.
    ///
    /// # Errors
    /// The venue refused it, in its words (the hold's error; the connection is not touched).
    fn borrow_subscribe(
        &self,
        _stream: &DataClientBusStream,
        _name: &str,
        _joining: bool,
    ) -> Result<(), DataClientError> {
        // not-a-refusal: a borrowed row on a venue with no hand is the venue's bug
        Err(DataClientError::Unsupported("the venue lends no connection"))
    }

    /// A `Borrowed` row: the stream `name`'s last holder left; unsubscribe it through the handle (never fails).
    fn borrow_unsubscribe(&self, _stream: &DataClientBusStream, _name: &str) {}

    /// A `Borrowed` row: the engine is going; the hand opened by [`Self::borrow_open`] lets the connection go.
    fn borrow_close(&self) {}

    /// A `Borrowed` row: the stream `stream` stands on, on the venue's wire (ctrader's trend bars need their symbol's
    /// spots): held first and let go last, by a holder that takes nothing.
    fn requires(&self, _stream: &DataClientBusStream) -> Option<DataClientBusStream> {
        None
    }

    /// A `Borrowed` row: the places of `class` the venue's own readers hold on the connection and cannot give up now
    /// (dukascopy's rate and terms readers on its sidecar's eight), counted toward the row's cap.
    fn places_in_use(&self, _class: MarketDataClass) -> usize {
        0
    }
}

/// The depth row of a venue with no book (`DataClientBusVenue::depth_timings`' default): only its backoff is read.
pub const BOOKLESS_DEPTH: VenueTimingsDepth = VenueTimingsDepth {
    idle_threshold: VenueTimingsValue::secs(60, "a venue with no book: no book watchdog reads it"),
    freshness_threshold: VenueTimingsValue::secs(
        60,
        "a venue with no book: no book's freshness reads it",
    ),
    reseed_interval: None,
    backoff: VenueTimingsValue::secs(
        3,
        "a venue with no book: the wait before a stream whose refusal the venue lifts is asked again",
    ),
};

/// What a holder is told about one stream it holds.
#[derive(Debug)]
pub enum DataClientBusHolderEvent<'a> {
    /// A decoded event of a non-book stream, with its sequence (a trade's id; `0` when it has none).
    Data(&'a DataClientEvent, u64),
    /// The stream's book on the holder's grid.
    Book(&'a Arc<L2Book>),
    /// The book's health.
    Health(StreamStatus),
    /// The stream's connection opened: the stream flows from now on (a holder joining an open stream hears it at once).
    Open,
    /// The connection's session confirmed (its first data or ack).
    Live,
    /// The connection ended, in its words; it reopens after the row's backoff.
    Down(&'a str),
}

/// One holder of engine streams (a pump, a client lane). It is told on the connection's thread; see the module doc's
/// rule about calling the engine back.
pub trait DataClientBusHolder: Send + Sync {
    /// `event` about `stream` (as this holder asked for it).
    fn event(&self, stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>);
}

/// **A holder that panics is detached, and the others are told on** (the old bus's rule: only the faulty consumer
/// went). Every holder [`DataClientBusEngine::hold`] is handed is told through this guard, on every row: a panic of its
/// `event` is caught, said once, and the holder hears nothing more, so the connection's thread, the poll and the
/// borrowed hand-off keep serving the stream's other holders. Its lease still lets its stream go.
struct HolderGuarded {
    holder: Arc<dyn DataClientBusHolder>,
    venue: Venue,
    detached: AtomicBool,
}

impl DataClientBusHolder for HolderGuarded {
    fn event(&self, stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if self.detached.load(Ordering::Relaxed) {
            return;
        }
        let told = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.holder.event(stream, event)
        }));
        if told.is_err() && !self.detached.swap(true, Ordering::Relaxed) {
            tracing::error!(
                venue = self.venue.word(),
                stream = ?stream,
                "a market-data holder panicked: it is detached and hears nothing more, and the stream's other holders \
                 are told on"
            );
        }
    }
}

/// How the engine dials a connection: the production dial, a venue's own transport (a chunked HTTP stream), or a
/// test's scripted stream. A failure says how it failed ([`DataClientBusDialError`]); the stream is `Send` because a
/// `Reopen` row's new connection is dialled on a thread of its own.
pub type DataClientBusDial = Arc<
    dyn Fn(
            &str,
            &WebsocketSessionMarketOptions<'_>,
        ) -> Result<Box<dyn WebsocketSessionMarketStream + Send>, DataClientBusDialError>
        + Send
        + Sync,
>;

/// The dial one connection's body calls, on its own thread (a [`DataClientBusDial`] or a harness's scripted dial).
pub type DataClientBusDialMut<'d> = dyn FnMut(
        &str,
        &WebsocketSessionMarketOptions<'_>,
    ) -> Result<Box<dyn WebsocketSessionMarketStream>, DataClientBusDialError>
    + 'd;

/// The engine's clock (epoch ms): the wall clock, or a test's.
pub type DataClientBusClock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The production dial: the shared bounded dial (`connect_market_socket`) with the session's windows.
#[must_use]
pub fn production_dial() -> DataClientBusDial {
    Arc::new(|url, opts| {
        let socket = connect_market_socket(url, opts.read_timeout, opts.connect_timeout, None)?;
        Ok(Box::new(WebsocketSessionMarketStreamTungstenite::new(
            WebsocketSessionUserStreamTungstenite(socket),
        )))
    })
}

/// A holder's place in one stream: dropping it lets the stream go (the stream stops when its last holder leaves, and
/// its connection when its last stream does). Never blocks.
pub struct DataClientBusLease {
    release: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// How [`Self::regrid`] reaches the engine (`None`: a borrowed stream, whose book is its exec session's).
    regrid: Option<Box<dyn Fn(f64) + Send + Sync>>,
}

impl DataClientBusLease {
    /// Let the stream go now (idempotent; the drop does the same).
    pub fn release(&self) {
        if let Some(release) = lock(&self.release).take() {
            release();
        }
    }

    /// **Move this holder's book onto the `tick` grid** (the symbol's one grid moved, G4-b): it leaves its grid's book
    /// and joins the one on `tick`, handed at once when another holder folds it live, else built by a re-seed while the
    /// books in hand keep folding. A non-book stream, a released lease and a borrowed stream change nothing. Never waits
    /// on the venue.
    pub fn regrid(&self, tick: f64) {
        if let Some(regrid) = &self.regrid {
            regrid(tick);
        }
    }
}

impl Drop for DataClientBusLease {
    fn drop(&mut self) {
        self.release();
    }
}

impl std::fmt::Debug for DataClientBusLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataClientBusLease").finish_non_exhaustive()
    }
}

/// One open connection, as [`DataClientBusEngine::connections`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataClientBusConnection {
    pub class: MarketDataClass,
    pub route: String,
    /// The wire names it carries.
    pub streams: Vec<String>,
}

/// A row the engine serves, at `streams_per_connection` in every class, a REST seed and a quarter of the pool (the
/// binance family's numbers at 1): for a test or a smoke that builds an engine with no gatewayhub, whose table
/// (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `MARKET_DATA_LIMITS`) is the production row.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn row_for_tests(venue: &'static str, streams_per_connection: usize) -> MarketDataLimits {
    MarketDataLimits {
        venue,
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [Some(streams_per_connection); 4],
        max_connections: None,
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Rest,
        seed_budget_percent: 25,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

/// The engine of one venue (the module doc).
pub struct DataClientBusEngine<V: DataClientBusVenue> {
    inner: Arc<Inner<V>>,
}

struct Inner<V: DataClientBusVenue> {
    venue: V,
    limits: MarketDataLimits,
    dial: DataClientBusDial,
    clock: DataClientBusClock,
    state: Mutex<State>,
    seeds: DataClientBusSeeds,
    /// Book streams held now that seed (a snapshot stream seeds nothing): the timed re-seed's budget bound counts them.
    books: AtomicUsize,
    /// Frames of no held stream, dropped.
    unroutable: AtomicU64,
    /// Since its start: the dials, the session ends and the REST book seeds asked ([`sockets`]).
    dials: AtomicU64,
    endings: AtomicU64,
    seeds_asked: AtomicU64,
    /// Holder ids and message ids.
    next_id: AtomicU64,
    /// When the next new connection may dial (`dial_spacing`).
    next_dial_ms: Mutex<i64>,
    /// The per-IP count (the module doc).
    budget: Arc<DataClientBusIpBudget>,
    /// The one gate every subscribe and unsubscribe message passes (the row's `subscribe_pacing`; `None`: unpaced).
    sends: Option<RateGate>,
    /// A `Borrowed` row's connection (the [`borrowed`] module); `None` on every other row.
    borrowed: Option<borrowed::Borrowed>,
}

#[derive(Default)]
struct State {
    /// Which connection carries each held stream.
    streams: HashMap<DataClientBusWire, Arc<Conn>>,
    conns: Vec<Arc<Conn>>,
    /// The connections whose last stream left and whose thread has not ended yet: each still holds its share of the
    /// per-IP count, so a stream the row's `max_connections` would refuse takes one back instead (`Inner::revive`).
    closing: Vec<Weak<Conn>>,
    threads: Vec<JoinHandle<()>>,
}

struct Conn {
    class: MarketDataClass,
    route: String,
    stop: Arc<AtomicBool>,
    shared: Mutex<ConnShared>,
    seed_tx: Sender<SeedDone>,
    seed_rx: Mutex<Receiver<SeedDone>>,
    /// The connection's share of the per-IP count, given back the moment its thread decides to end (`Conn::end`, under
    /// the state lock): never counted once ended, never uncounted while it can be taken back.
    budget: Mutex<Option<DataClientBusIpTicket>>,
}

struct ConnShared {
    /// Each held stream, by wire name.
    streams: HashMap<String, StreamRt>,
    /// Messages to write before the next read.
    outbox: Vec<String>,
    /// A session is up (dialled, not yet ended).
    open: bool,
    /// The session confirmed.
    live: bool,
    /// No stream is left: the thread is told to stop and no stream may be placed here (until `Inner::revive`).
    closing: bool,
    /// Its thread decided to end (under the engine's state lock): it can no longer be revived.
    ended: bool,
    /// When the frame path last looked at the books' timers.
    scanned_ms: i64,
    /// Unroutable frames since the journal last said so, and when it did.
    unroutable: (u64, Option<i64>),
    /// The venue's refusals since the journal last said so, and when it did.
    refused: (u64, Option<i64>),
    /// The names of each subscribe sent on this session and not yet answered, by its id: kept only for a venue whose
    /// replies echo the id ([`DataClientBusVenue::ANSWERS_BY_ID`]), cleared when the session ends.
    requests: HashMap<u64, Vec<String>>,
    /// How the coming end of the session ends (a failed dial's, an `Ends` frame's); taken by the end, `Transport` when
    /// none was said.
    end: Option<DataClientBusEnd>,
    /// A `Reopen` row: when the session's stream set changed and a connection carrying the new set is due (ms), the
    /// old one serving until it is up; `None`: the session carries what is held.
    reopen: Option<i64>,
    /// A polled route: a stream joined since the last poll, so the next comes no later than the row's `every` after
    /// it (a closed market's longer quiet ends).
    poll_soon: bool,
    fault_log: WebsocketSessionDepthFaultLog,
}

struct HolderSlot {
    id: u64,
    stream: DataClientBusStream,
    holder: Arc<dyn DataClientBusHolder>,
    /// The grid's tick bits (`None`: the grid the seed infers).
    grid: Option<u64>,
    priority: DataClientBusPriority,
}

struct StreamRt {
    /// The stream's own class (a connection of a [`DataClientBusVenue::ONE_CONNECTION`] venue carries several).
    class: MarketDataClass,
    holders: Vec<HolderSlot>,
    book: Option<BookRt>,
    /// A non-book stream's health ([`DataClientBusVenue::voice`]); `None` for a stream that says none.
    health: Option<StreamHealth>,
    /// The voice it was started with.
    voice: DataClientBusVoice,
    /// When its last data came (ms), since its subscribe went out; `None`: none yet (its stall watch waits for one).
    data_ms: Option<i64>,
    /// Its stall watch's silence now (doubled by each stall in a row; `None`: no stall watch).
    stall_after: Option<Duration>,
    /// The session carries it (a `Reopen` row's stream placed on an open session is not carried until the reopen).
    carried: bool,
    decoder: DataClientBusDecoder,
    /// The venue refused the stream ([`DataClientBusFrame::RefusedOf`]); `None` once a frame of it arrives.
    refused: Option<StreamRefused>,
    /// The stream's subscription in the per-IP count.
    _budget: Option<DataClientBusIpTicket>,
}

/// A stream the venue refused ([`DataClientBusFrame::RefusedOf`]).
#[derive(Debug, Clone, Copy)]
struct StreamRefused {
    /// When it was first refused (epoch ms).
    since: i64,
    /// Its holders were told `Stale` (a refusal for good), so its first frame says `Live`.
    stale: bool,
    /// When its subscribe is sent again (a refusal the venue lifts); `None`: not again on this session.
    retry_at: Option<i64>,
}

/// What an attributed refusal does to the streams it names.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    /// The venue lifts it (a rate limit): asked again after the depth backoff, no word ([`DataClientBusFrame::RefusedOf`]).
    Lifted,
    /// For good: `Stale` once ([`DataClientBusFrame::RefusedOf`]).
    ForGood,
    /// For now: `Stale` once, asked again after the venue's wait ([`DataClientBusFrame::RefusedFor`]).
    For(Duration),
}

/// One book stream's state (the module doc).
struct BookRt {
    grids: Vec<GridBook>,
    state: BookState,
    health: StreamHealth,
    fault_log: WebsocketSessionDepthFaultLog,
    /// The next timed re-seed (`None`: the venue's row has none, or the book is not live).
    next_reseed_ms: Option<i64>,
    /// A seed's generation: an answer of an older one is dropped.
    generation: u64,
    /// Whether the book published since its last seed or fault (the first publish after a gap closes it).
    published: bool,
}

struct GridBook {
    tick: Option<u64>,
    holders: usize,
    book: Option<Arc<L2Book>>,
    /// The tick its last book stood on when the book was let go (a drop, a gap): a holder's grid is rebuilt on it, so a
    /// grid the venue's fold moved (polymarket's `tick_size_change`) outlives a reconnect as the venue's book does.
    kept: Option<f64>,
}

impl BookRt {
    /// `slot` joins the book of its grid: handed it at once when another holder folds it live. `true` when the grid is
    /// new to a live book, which a re-seed then builds (the books in hand keep folding meanwhile).
    fn join_grid(&mut self, slot: &HolderSlot) -> bool {
        match self.grids.iter_mut().find(|g| g.tick == slot.grid) {
            Some(grid) => {
                grid.holders += 1;
                if let (Some(b), BookState::Live) = (&grid.book, &self.state) {
                    slot.holder.event(&slot.stream, DataClientBusHolderEvent::Book(b));
                }
                false
            }
            None => {
                self.grids.push(GridBook::new(slot.grid));
                matches!(self.state, BookState::Live)
            }
        }
    }

    /// A holder of the grid `tick` left it: its book goes with its last holder.
    fn leave_grid(&mut self, tick: Option<u64>) {
        if let Some(g) = self.grids.iter().position(|g| g.tick == tick) {
            self.grids[g].holders -= 1;
            if self.grids[g].holders == 0 {
                self.grids.remove(g);
            }
        }
    }
}

impl GridBook {
    fn new(tick: Option<u64>) -> Self {
        Self { tick, holders: 1, book: None, kept: None }
    }

    /// Let the book go, keeping the tick it stood on.
    fn drop_book(&mut self) {
        if let Some(book) = self.book.take() {
            self.kept = Some(book.tick_size);
        }
    }
}

enum BookState {
    /// No book: waiting for the connection, or for its first frame after an in-place subscribe.
    Unseeded,
    /// A seed is asked for. `timed`: the books in hand keep folding and publishing meanwhile.
    Seeding {
        started: Arc<AtomicBool>,
        held: Vec<String>,
        timed: bool,
    },
    Live,
    /// A gap: the books are gone until the re-seed due at `retry_at`.
    Gap {
        retry_at: i64,
    },
}

/// The engine's own refusal of a row it does not serve yet. A `Reopen` row needs a dial that carries its streams; the
/// `Snapshot` seed (no seed of the engine's) a row with no book class; a `Poll` row its `poll` pace.
fn served<V: DataClientBusVenue>(limits: &MarketDataLimits) -> Result<(), String> {
    let subscribe = match limits.subscribe {
        MarketDataSubscribe::InPlace => true,
        MarketDataSubscribe::Reopen => V::DIAL_CARRIES_STREAMS,
    };
    let seed = match limits.seed {
        MarketDataSeed::Rest | MarketDataSeed::Resubscribe => true,
        MarketDataSeed::Snapshot => limits.per_connection(MarketDataClass::Book).is_none(),
    };
    match (limits.ownership, limits.subscribe, limits.seed) {
        (MarketDataOwnership::Owned, ..) if subscribe && seed => Ok(()),
        // A poll needs the row's pace.
        (MarketDataOwnership::Poll, ..) if subscribe && seed && limits.poll.is_some() => Ok(()),
        // A borrowed connection subscribes in place on the venue's handle; its book, if any, is its exec session's.
        (MarketDataOwnership::Borrowed, MarketDataSubscribe::InPlace, MarketDataSeed::Snapshot) => {
            Ok(())
        }
        // not-a-refusal: the limits table is the repo's own; an engine built on a row it does not serve is a bug
        other => Err(format!(
            "market-data engine: `{}`'s row {other:?} is not served by the engine yet: its venue keeps its own client \
             until its move (decision 0333)",
            limits.venue
        )),
    }
}

impl<V: DataClientBusVenue> DataClientBusEngine<V> {
    /// The engine of `venue` on its `limits` row, dialling for real on the wall clock.
    ///
    /// # Errors
    /// A row the engine does not serve yet, in words.
    pub fn new(venue: V, limits: MarketDataLimits) -> Result<Self, String> {
        Self::with_dial(venue, limits, production_dial(), Arc::new(vike_model::now_ms))
    }

    /// [`Self::new`] over `dial` and `clock` (a test's).
    ///
    /// # Errors
    /// A row the engine does not serve yet, in words.
    pub fn with_dial(
        venue: V,
        limits: MarketDataLimits,
        dial: DataClientBusDial,
        clock: DataClientBusClock,
    ) -> Result<Self, String> {
        served::<V>(&limits)?;
        let sends = limits.subscribe_pacing.map(|pace| RateGate::new(pace.messages, pace.window));
        // A borrowed hand's failed open is remembered for the venue's session backoff, handed out exactly.
        let borrowed = (limits.ownership == MarketDataOwnership::Borrowed).then(|| {
            let row = venue.session(MarketDataClass::Top, "").backoff;
            borrowed::Borrowed::new(ReconnectBackoff::new(row.initial, row.max), V::PUSH_QUEUE)
        });
        let inner = Arc::new(Inner {
            seeds: DataClientBusSeeds::new(limits.seed_budget_percent),
            budget: venue.ip_budget().unwrap_or_default(),
            venue,
            limits,
            dial,
            clock,
            state: Mutex::default(),
            books: AtomicUsize::new(0),
            unroutable: AtomicU64::new(0),
            dials: AtomicU64::new(0),
            endings: AtomicU64::new(0),
            seeds_asked: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            next_dial_ms: Mutex::new(i64::MIN),
            sends,
            borrowed,
        });
        inner.start_drain()?;
        sockets::register(&inner);
        Ok(Self { inner })
    }

    /// The venue half.
    #[must_use]
    pub fn venue(&self) -> &V {
        &self.inner.venue
    }

    /// The engine's row.
    #[must_use]
    pub fn limits(&self) -> &MarketDataLimits {
        &self.inner.limits
    }

    /// The engine's clock.
    pub(super) fn clock(&self) -> DataClientBusClock {
        Arc::clone(&self.inner.clock)
    }

    /// Queue a bars lane's fill (`super::client`) on the engine's one seed worker: `fetch`, the venue's REST read of
    /// `stream`, passes its pool's gate at the venue's [`DataClientBusVenue::seed_cost`] of `stream` and is charged into
    /// the ledger, at a strategy lane's priority (`super::seed`'s module doc); `answer` hears its result on the worker.
    pub(super) fn request_fill(
        &self,
        stream: &DataClientBusStream,
        fetch: impl FnOnce(&V) -> Result<Vec<Bar>, String> + Send + 'static,
        answer: impl FnOnce(Result<Vec<Bar>, String>) + Send + 'static,
    ) {
        let from = Arc::clone(&self.inner);
        self.inner.seeds.ask(SeedJob {
            venue: V::VENUE.word(),
            symbol: stream.symbol().as_str().to_string(),
            what: "bars fill",
            cost: self.inner.venue.seed_cost(stream),
            priority: DataClientBusPriority::Other,
            run: seed_run(move || fetch(&from.venue), answer),
        });
    }

    /// Hold `stream` for `holder` (a book holder on `grid`: its tick, or `None` for the grid the seed infers; its
    /// seeds at `priority`). The stream starts when it has no holder yet, on a connection the one placement rule
    /// picks (the module doc). Dropping the lease lets it go.
    ///
    /// # Errors
    /// A class the row does not serve (`Unsupported`), a stream the venue cannot route (`Subscribe`), a stream past the
    /// row's `max_connections` or `max_subscriptions`, the exec side's sockets counted (`Cap`).
    pub fn hold(
        &self,
        stream: DataClientBusStream,
        holder: Arc<dyn DataClientBusHolder>,
        grid: Option<f64>,
        priority: DataClientBusPriority,
    ) -> Result<DataClientBusLease, DataClientError> {
        let inner = &self.inner;
        let holder: Arc<dyn DataClientBusHolder> =
            Arc::new(HolderGuarded { holder, venue: V::VENUE, detached: AtomicBool::new(false) });
        if inner.borrowed.is_some() {
            return self.hold_borrowed(stream, holder, false);
        }
        let class = stream.class();
        let Some(per) = inner.limits.per_connection(class) else {
            // not-a-refusal: a verb the caps row serves reaches here only when the limits row disagrees, a table bug
            return Err(DataClientError::Unsupported(
                "the venue's market-data engine serves no stream of this class",
            ));
        };
        let wire = inner.venue.wire(&stream).map_err(DataClientError::Subscribe)?;
        let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
        let slot = HolderSlot { id, stream, holder, grid: grid.map(f64::to_bits), priority };
        let mut state = lock(&inner.state);
        if let Some(conn) = state.streams.get(&wire).cloned() {
            conn.join(inner, &wire.name, slot);
        } else {
            let room = state
                .conns
                .iter()
                .find(|c| {
                    (V::ONE_CONNECTION || c.class == class)
                        && c.route == wire.route
                        && c.has_room(class, per)
                })
                .cloned();
            // A venue of ONE connection whose connection holds its most of the class: its cap is the row's number.
            if room.is_none()
                && inner.limits.max_connections == Some(1)
                && let Some(open) = state.conns.iter().find_map(|c| {
                    ((V::ONE_CONNECTION || c.class == class) && c.route == wire.route)
                        .then(|| c.held(class))
                        .flatten()
                })
            {
                let (venue, class, stream) = (V::VENUE, class.word(), wire.name.clone());
                let full =
                    RefusalDataClientBus::SymbolsFull { venue, open, class, max: per, stream };
                return Err(DataClientError::Cap(full.carried()));
            }
            // The stream's subscription, and a connection where no open one has room, taken in ONE step.
            let share =
                DataClientBusIpUse { connections: usize::from(room.is_none()), subscriptions: 1 };
            let (room, mut subscription) = match inner.take(share, &wire.name) {
                Ok(ticket) => (room, ticket),
                // Every connection the row allows is open and one is closing (its last stream just left, its thread
                // not yet ended): the stream takes that one back instead of being refused.
                Err(full) => {
                    let alone = DataClientBusIpUse { connections: 0, subscriptions: 1 };
                    let Some(ticket) =
                        room.is_none().then(|| inner.take(alone, &wire.name).ok()).flatten()
                    else {
                        return Err(full);
                    };
                    let Some(conn) = Inner::<V>::revive(&mut state, class, &wire.route) else {
                        return Err(full);
                    };
                    (Some(conn), ticket)
                }
            };
            let conn = match room {
                Some(conn) => {
                    conn.place(inner, &wire.name, slot, Some(subscription));
                    conn
                }
                None => {
                    let connection = subscription.split_off(DataClientBusIpUse::CONNECTION);
                    // The stream is placed before the thread starts, so its first dial (or message) carries it.
                    let conn = Arc::new(Conn {
                        budget: Mutex::new(Some(connection)),
                        ..Conn::new(class, &wire.route)
                    });
                    conn.place(inner, &wire.name, slot, Some(subscription));
                    state.threads.retain(|t| !t.is_finished());
                    match spawn_connection(Arc::clone(inner), Arc::clone(&conn)) {
                        Ok(thread) => state.threads.push(thread),
                        Err(e) => {
                            let (class, why) = (class.word(), e.to_string());
                            return Err(DataClientError::Subscribe(
                                RefusalDataClientBus::ThreadUnstarted {
                                    venue: V::VENUE,
                                    class,
                                    why,
                                }
                                .carried(),
                            ));
                        }
                    }
                    state.conns.push(Arc::clone(&conn));
                    conn
                }
            };
            if class == MarketDataClass::Book && !inner.venue.book_snapshot_stream(&stream) {
                inner.books.fetch_add(1, Ordering::Relaxed);
            }
            state.streams.insert(wire.clone(), conn);
        }
        let (back, at) = (Arc::downgrade(inner), wire.clone());
        let weak: Weak<dyn Release> = Arc::downgrade(inner) as Weak<dyn Release>;
        Ok(DataClientBusLease {
            release: Mutex::new(Some(Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.release(&wire, id);
                }
            }))),
            regrid: Some(Box::new(move |tick: f64| {
                if let Some(inner) = back.upgrade() {
                    inner.regrid(&at, id, tick);
                }
            })),
        })
    }

    /// The open connections, by class and route, with the streams each carries.
    #[must_use]
    pub fn connections(&self) -> Vec<DataClientBusConnection> {
        if let Some(borrowed) = &self.inner.borrowed {
            return borrowed.connection().into_iter().collect();
        }
        let state = lock(&self.inner.state);
        state
            .conns
            .iter()
            .map(|c| {
                let mut streams: Vec<String> = lock(&c.shared).streams.keys().cloned().collect();
                streams.sort();
                DataClientBusConnection { class: c.class, route: c.route.clone(), streams }
            })
            .collect()
    }

    /// **A harness's door**: run ONE connection carrying `stream` for `holder` on THIS thread over `dial` until `stop`,
    /// so a thread-entered virtual clock (`crate::pump_clock`) is the connection's (the link harness drives a venue's
    /// real row through it). The connection is no placement's: nothing else is held on it.
    ///
    /// # Errors
    /// The venue cannot route `stream`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn drive_here(
        &self,
        stream: DataClientBusStream,
        holder: Arc<dyn DataClientBusHolder>,
        stop: Arc<AtomicBool>,
        dial: &mut DataClientBusDialMut<'_>,
    ) -> Result<(), String> {
        let wire = self.inner.venue.wire(&stream).map_err(|why| why.rendered())?;
        let conn = Conn { stop, ..Conn::new(stream.class(), &wire.route) };
        let priority = DataClientBusPriority::Other;
        conn.place(
            &self.inner,
            &wire.name,
            HolderSlot { id: 0, stream, holder, grid: None, priority },
            None,
        );
        run_connection(&self.inner, &conn, dial);
        Ok(())
    }

    /// How many frames of no held stream were dropped.
    #[must_use]
    pub fn unroutable(&self) -> u64 {
        self.inner.unroutable.load(Ordering::Relaxed)
    }
}

impl<V: DataClientBusVenue> Drop for DataClientBusEngine<V> {
    /// Stop every connection and join them, then the seed worker; a borrowed hand lets its connection go.
    fn drop(&mut self) {
        self.inner.close_borrowed();
        let threads = {
            let mut state = lock(&self.inner.state);
            for conn in &state.conns {
                conn.stop.store(true, Ordering::Relaxed);
            }
            state.conns.clear();
            state.closing.clear();
            state.streams.clear();
            std::mem::take(&mut state.threads)
        };
        for thread in threads {
            let _ = thread.join();
        }
        self.inner.seeds.close();
    }
}

/// A lease's way back to its engine, without its venue type.
trait Release: Send + Sync {
    fn release(&self, wire: &DataClientBusWire, id: u64);
}

impl<V: DataClientBusVenue> Release for Inner<V> {
    fn release(&self, wire: &DataClientBusWire, id: u64) {
        if self.borrowed.is_some() {
            return self.release_borrowed(wire, id);
        }
        let mut state = lock(&self.state);
        let Some(conn) = state.streams.get(wire).cloned() else { return };
        let (gone, conn_empty) = conn.leave(self, &wire.name, id);
        if let Some(stream) = gone {
            state.streams.remove(wire);
            if stream.class() == MarketDataClass::Book && !self.venue.book_snapshot_stream(&stream)
            {
                self.books.fetch_sub(1, Ordering::Relaxed);
            }
        }
        if conn_empty {
            conn.stop.store(true, Ordering::Relaxed);
            state.conns.retain(|c| !Arc::ptr_eq(c, &conn));
            state.closing.retain(|c| c.strong_count() > 0);
            state.closing.push(Arc::downgrade(&conn));
        }
    }
}

impl<V: DataClientBusVenue> Inner<V> {
    fn now(&self) -> i64 {
        (self.clock)()
    }

    /// Holder `id` of `wire` moves its book onto `tick` ([`DataClientBusLease::regrid`]). The state lock is let go
    /// before the connection's is taken: a stream gone meanwhile changes nothing.
    fn regrid(self: &Arc<Self>, wire: &DataClientBusWire, id: u64, tick: f64) {
        let conn = lock(&self.state).streams.get(wire).cloned();
        if let Some(conn) = conn {
            conn.regrid(self, &wire.name, id, tick);
        }
    }

    /// A closing connection of `class` (any, on a one-connection venue) on `route` whose thread has not ended, taken
    /// back under the state lock `state` is: no longer closing, its stop lowered, listed again. Its thread decides to
    /// end only under that lock, so it goes on (`spawn_connection`).
    fn revive(state: &mut State, class: MarketDataClass, route: &str) -> Option<Arc<Conn>> {
        state.closing.retain(|c| c.strong_count() > 0);
        let at = state.closing.iter().position(|c| {
            c.upgrade().is_some_and(|c| {
                (V::ONE_CONNECTION || c.class == class)
                    && c.route == route
                    && !lock(&c.shared).ended
            })
        })?;
        let conn = state.closing.swap_remove(at).upgrade()?;
        lock(&conn.shared).closing = false;
        conn.stop.store(false, Ordering::Relaxed);
        state.conns.push(Arc::clone(&conn));
        Some(conn)
    }

    /// `share` of the per-IP count, within the row's ceilings; past one, the venue's refusal of `name` in words.
    fn take(
        &self,
        share: DataClientBusIpUse,
        name: &str,
    ) -> Result<DataClientBusIpTicket, DataClientError> {
        let (max_connections, max_subscriptions) =
            (self.limits.max_connections, self.limits.max_subscriptions);
        self.budget.take(share, max_connections, max_subscriptions).map_err(|used| {
            let (venue, stream) = (V::VENUE, name.to_string());
            let refusal = match max_connections {
                Some(max) if used.connections + share.connections > max => {
                    // A count the exec side shares says so in the class's word.
                    let class = if self.venue.ip_budget().is_some() {
                        "market-data and order-side"
                    } else {
                        "market-data"
                    };
                    let open = used.connections;
                    RefusalDataClientBus::ConnectionsFull { venue, open, class, max, stream }
                }
                _ => {
                    let (open, max) = (used.subscriptions, max_subscriptions.unwrap_or_default());
                    RefusalDataClientBus::SubscriptionsFull { venue, open, max, stream }
                }
            };
            DataClientError::Cap(refusal.carried())
        })
    }

    /// Wait for the row's `dial_spacing` since the last new dial (stop-aware); `Err` when stopped meanwhile.
    fn pace_dial(&self, stop: &AtomicBool) -> Result<(), String> {
        let spacing = i64::try_from(self.limits.dial_spacing.as_millis()).unwrap_or(i64::MAX);
        if spacing == 0 {
            return Ok(());
        }
        let wait_until = {
            let mut next = lock(&self.next_dial_ms);
            let at = (*next).max(self.now());
            *next = at.saturating_add(spacing);
            at
        };
        while self.now() < wait_until {
            if stop.load(Ordering::Relaxed) {
                // not-a-refusal: the connection's own stop, read by its driver alone
                return Err("stopped before its dial".to_string());
            }
            crate::pump_clock::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Wait while the venue holds the dials of `route` ([`DataClientBusVenue::dial_hold`]), stop-aware, asking again
    /// each time a wait has run; `Err` when stopped meanwhile.
    fn hold_dial(&self, route: &str, stop: &AtomicBool) -> Result<(), String> {
        while let Some(wait) = self.venue.dial_hold(route) {
            let until =
                self.now().saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX));
            while self.now() < until {
                if stop.load(Ordering::Relaxed) {
                    // not-a-refusal: the connection's own stop, read by its driver alone
                    return Err("stopped while the venue held its dial".to_string());
                }
                crate::pump_clock::sleep(Duration::from_millis(20));
            }
        }
        Ok(())
    }

    /// Whether the row's stream set is fixed at open (a `Reopen` row): a change re-opens the connection.
    fn reopens(&self) -> bool {
        self.limits.subscribe == MarketDataSubscribe::Reopen
    }

    /// Whether the row's books seed on their own stream (a `Resubscribe` row), never by REST.
    fn stream_seeded(&self) -> bool {
        self.limits.seed == MarketDataSeed::Resubscribe
    }

    /// `names` in messages of at most the row's `args_per_op` each: a subscribe, or an unsubscribe.
    fn messages(&self, names: &[&str], subscribe: bool) -> Vec<String> {
        names
            .chunks(self.limits.args_per_op.max(1))
            .map(|chunk| {
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                if subscribe {
                    self.venue.subscribe_frame(chunk, id)
                } else {
                    self.venue.unsubscribe_frame(chunk, id)
                }
            })
            .collect()
    }

    /// [`Self::messages`]' subscribe, each message's names kept under its id in `requests` for a venue whose replies
    /// echo it ([`DataClientBusVenue::ANSWERS_BY_ID`]).
    fn subscribes(&self, names: &[&str], requests: &mut HashMap<u64, Vec<String>>) -> Vec<String> {
        names
            .chunks(self.limits.args_per_op.max(1))
            .map(|chunk| {
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                self.asked(requests, id, chunk);
                self.venue.subscribe_frame(chunk, id)
            })
            .collect()
    }

    /// Keep the names of subscribe `id` until its answer, for a venue whose replies echo it.
    fn asked(&self, requests: &mut HashMap<u64, Vec<String>>, id: u64, names: &[&str]) {
        if V::ANSWERS_BY_ID {
            requests.insert(id, names.iter().map(|n| (*n).to_string()).collect());
        }
    }

    /// The re-subscribe of the books `names` on their open connection, batched: per message of at most `args_per_op`
    /// books, its unsubscribe, then its subscribe (whose whole-book frames re-seed them; kept in `requests` as
    /// [`Self::subscribes`] keeps its own).
    fn resubscribe(
        &self,
        names: &mut [String],
        requests: &mut HashMap<u64, Vec<String>>,
    ) -> Vec<String> {
        names.sort_unstable();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        refs.chunks(self.limits.args_per_op.max(1))
            .flat_map(|chunk| {
                let id = self.next_id.fetch_add(2, Ordering::Relaxed);
                self.asked(requests, id + 1, chunk);
                [self.venue.unsubscribe_frame(chunk, id), self.venue.subscribe_frame(chunk, id + 1)]
            })
            .collect()
    }

    /// Ask a seed of the book `name` (its state becomes `Seeding`). A REST seed is queued for the venue's gate (the
    /// fetch holds the engine until it ran); a book that seeds on its own stream waits for the whole-book frame its
    /// subscribe brings, and `true` asks the caller to send that re-subscribe ([`Inner::resubscribe`], batched).
    fn request_seed(
        self: &Arc<Self>,
        conn: &Conn,
        name: &str,
        rt: &mut StreamRt,
        timed: bool,
    ) -> bool {
        let Some(first) = rt.holders.first() else { return false };
        let stream = first.stream;
        let priority =
            rt.holders.iter().map(|h| h.priority).min().unwrap_or(DataClientBusPriority::Other);
        let Some(book) = rt.book.as_mut() else { return false };
        book.generation += 1;
        // A seed on the stream holds no diff: the whole-book frame comes in order with them.
        let started = Arc::new(AtomicBool::new(false));
        book.state = BookState::Seeding { started: Arc::clone(&started), held: Vec::new(), timed };
        if self.venue.book_snapshot_stream(&stream) {
            // A snapshot stream's next frame is its seed: nothing to fetch, nothing to send.
            return false;
        }
        if self.stream_seeded() {
            return true;
        }
        let fetch_from = Arc::clone(self);
        let (reply, name, generation) = (conn.seed_tx.clone(), name.to_string(), book.generation);
        self.seeds_asked.fetch_add(1, Ordering::Relaxed);
        self.seeds.ask(SeedJob {
            venue: V::VENUE.word(),
            symbol: stream.symbol().as_str().to_string(),
            what: "book seed",
            cost: self.venue.seed_cost(&stream),
            priority,
            run: seed_run(
                move || {
                    started.store(true, Ordering::Release);
                    fetch_from.venue.seed(&stream)
                },
                move |result| {
                    let _ = reply.send(SeedDone { name, generation, result });
                },
            ),
        });
        false
    }

    /// The timed re-seed due after `now` for a book of `stream`, or `None` when the venue re-seeds none (its row, or a
    /// stream whose every frame is a whole book).
    fn next_timed(&self, stream: &DataClientBusStream, now: i64) -> Option<i64> {
        if !self.venue.timed_reseed(stream) || self.venue.book_snapshot_stream(stream) {
            return None;
        }
        let row = self.venue.depth_timings().reseed_interval?.value;
        let interval = if self.stream_seeded() {
            // A re-subscribe spends no REST weight: the row's interval stands.
            i64::try_from(row.as_millis()).unwrap_or(i64::MAX)
        } else {
            let cost = self.venue.seed_cost(stream);
            let budget =
                seed_budget_per_min(V::VENUE.word(), cost.market, self.limits.seed_budget_percent);
            let books = self.books.load(Ordering::Relaxed);
            reseed_interval_ms(row, books, cost.weight, budget)
        };
        let window = i64::try_from(self.limits.reseed_window.as_millis()).unwrap_or(0);
        let phase = reseed_phase_ms(V::VENUE.word(), stream.symbol().as_str(), interval, window);
        Some(next_reseed_ms(now, phase, interval))
    }
}

impl Conn {
    fn new(class: MarketDataClass, route: &str) -> Self {
        let (seed_tx, seed_rx) = channel();
        Self {
            class,
            route: route.to_string(),
            stop: Arc::new(AtomicBool::new(false)),
            shared: Mutex::new(ConnShared {
                streams: HashMap::new(),
                outbox: Vec::new(),
                open: false,
                live: false,
                closing: false,
                ended: false,
                scanned_ms: i64::MIN,
                unroutable: (0, None),
                refused: (0, None),
                requests: HashMap::new(),
                end: None,
                reopen: None,
                poll_soon: false,
                fault_log: WebsocketSessionDepthFaultLog::new(),
            }),
            seed_tx,
            seed_rx: Mutex::new(seed_rx),
            budget: Mutex::new(None),
        }
    }

    /// Its thread ends: it can no longer be taken back, and its share of the per-IP count is given back in the same
    /// step. The caller holds the engine's state lock, which every placement takes, so no stream ever sees a
    /// connection that is ended yet counted.
    fn end(&self) {
        let mut shared = lock(&self.shared);
        if !shared.ended {
            shared.ended = true;
            lock(&self.budget).take();
        }
    }

    /// Whether a stream of `class` fits: fewer than `per` of its class here (every stream, on a one-class connection).
    fn has_room(&self, class: MarketDataClass, per: usize) -> bool {
        self.held(class).is_some_and(|held| held < per)
    }

    /// How many streams of `class` it holds; `None` once it is closing (no stream may join it).
    fn held(&self, class: MarketDataClass) -> Option<usize> {
        let shared = lock(&self.shared);
        (!shared.closing).then(|| shared.streams.values().filter(|rt| rt.class == class).count())
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.shared).streams.keys().cloned().collect();
        names.sort();
        names
    }

    /// A new stream `name` on this connection, with its first holder: written in place on an open session (its book,
    /// if any, seeds at its first frame, or by the whole-book frame the subscribe brings), else carried by the next
    /// dial.
    fn place<V: DataClientBusVenue>(
        &self,
        inner: &Arc<Inner<V>>,
        name: &str,
        slot: HolderSlot,
        subscription: Option<DataClientBusIpTicket>,
    ) {
        let mut shared = lock(&self.shared);
        let class = slot.stream.class();
        let book = (class == MarketDataClass::Book).then(|| {
            let timings = inner.venue.depth_timings();
            BookRt {
                grids: vec![GridBook::new(slot.grid)],
                state: BookState::Unseeded,
                health: StreamHealth::new(
                    i64::try_from(timings.freshness_threshold().as_millis()).unwrap_or(i64::MAX),
                ),
                fault_log: WebsocketSessionDepthFaultLog::new(),
                next_reseed_ms: None,
                generation: 0,
                published: false,
            }
        });
        // A non-book stream says what its venue's voice says (by default a top stream its transport gaps alone, never a
        // quiet market).
        let voice = if book.is_some() {
            DataClientBusVoice::default()
        } else {
            inner.venue.voice(&slot.stream)
        };
        let health = (voice.gaps || voice.freshness.is_some() || voice.stall.is_some())
            .then(|| StreamHealth::new(voice.freshness.map_or(i64::MAX, duration_ms)));
        let mut rt = StreamRt {
            class,
            holders: vec![slot],
            book,
            health,
            voice,
            data_ms: None,
            stall_after: voice.stall.map(|s| s.after),
            carried: false,
            decoder: None,
            refused: None,
            _budget: subscription,
        };
        let polled = inner.venue.polls(&self.route);
        if shared.open && inner.reopens() && !polled {
            // The open session's set is fixed: a connection carrying this one too is dialled before the old one goes.
            shared.reopen.get_or_insert(inner.now());
        } else if shared.open {
            if polled {
                // A poll sends no message: its next poll, brought forward, reads this stream too.
                shared.poll_soon = true;
            } else {
                let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
                inner.asked(&mut shared.requests, id, &[name]);
                shared.outbox.push(inner.venue.subscribe_frame(&[name], id));
            }
            rt.carry(inner.now());
            tell(&rt.holders, || DataClientBusHolderEvent::Open);
            if shared.live {
                tell(&rt.holders, || DataClientBusHolderEvent::Live);
            }
            if inner.stream_seeded() {
                // The subscribe just queued is the book's seed.
                inner.request_seed(self, name, &mut rt, false);
            }
        }
        shared.streams.insert(name.to_string(), rt);
    }

    /// One more holder of the held stream `name`: told the connection's state and handed the book of its grid at once;
    /// a grid the book does not fold yet is built by a re-seed (the books in hand keep folding meanwhile).
    fn join<V: DataClientBusVenue>(&self, inner: &Arc<Inner<V>>, name: &str, slot: HolderSlot) {
        let mut shared = lock(&self.shared);
        let (open, live) = (shared.open, shared.live);
        let Some(rt) = shared.streams.get_mut(name) else { return };
        if open && rt.carried {
            slot.holder.event(&slot.stream, DataClientBusHolderEvent::Open);
            if live {
                slot.holder.event(&slot.stream, DataClientBusHolderEvent::Live);
            }
        }
        let reseed = rt.book.as_mut().is_some_and(|book| book.join_grid(&slot));
        // A stream the venue refused for good is `Stale` to every holder, a late one too.
        if let Some(StreamRefused { since, stale: true, .. }) = rt.refused {
            let stale =
                StreamStatus::Stale { newest_data_timestamp_ms: since, now_ms: inner.now() };
            slot.holder.event(&slot.stream, DataClientBusHolderEvent::Health(stale));
        }
        rt.holders.push(slot);
        if reseed && inner.request_seed(self, name, rt, true) {
            let ConnShared { requests, outbox, .. } = &mut *shared;
            outbox.extend(inner.resubscribe(&mut [name.to_string()], requests));
        }
    }

    /// Holder `id` of `name` moves its book onto the grid `tick` ([`DataClientBusLease::regrid`]): it leaves its grid's
    /// book and joins `tick`'s, the way a holder joining on `tick` would.
    fn regrid<V: DataClientBusVenue>(&self, inner: &Arc<Inner<V>>, name: &str, id: u64, tick: f64) {
        let mut shared = lock(&self.shared);
        let Some(rt) = shared.streams.get_mut(name) else { return };
        let Some(at) = rt.holders.iter().position(|h| h.id == id) else { return };
        let grid = Some(tick.to_bits());
        let left = std::mem::replace(&mut rt.holders[at].grid, grid);
        let Some(book) = rt.book.as_mut().filter(|_| left != grid) else { return };
        book.leave_grid(left);
        if book.join_grid(&rt.holders[at]) && inner.request_seed(self, name, rt, true) {
            let ConnShared { requests, outbox, .. } = &mut *shared;
            outbox.extend(inner.resubscribe(&mut [name.to_string()], requests));
        }
    }

    /// Holder `id` leaves `name`: the stream (its last holder's spelling) when it went (its last holder left), and
    /// whether the connection is now empty (it is then closing).
    fn leave<V: DataClientBusVenue>(
        &self,
        inner: &Inner<V>,
        name: &str,
        id: u64,
    ) -> (Option<DataClientBusStream>, bool) {
        let mut shared = lock(&self.shared);
        let Some(rt) = shared.streams.get_mut(name) else { return (None, false) };
        let Some(at) = rt.holders.iter().position(|h| h.id == id) else { return (None, false) };
        let slot = rt.holders.remove(at);
        if let Some(book) = rt.book.as_mut() {
            book.leave_grid(slot.grid);
        }
        if !rt.holders.is_empty() {
            return (None, false);
        }
        shared.streams.remove(name);
        let empty = shared.streams.is_empty();
        // A poll sends no message: its next poll reads the streams held then.
        let polled = inner.venue.polls(&self.route);
        if shared.open && inner.reopens() && !polled {
            // The open session's set is fixed: one without this stream is dialled (an empty one closes instead).
            if !empty {
                shared.reopen.get_or_insert(inner.now());
            }
        } else if shared.open && !polled {
            let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
            shared.outbox.push(inner.venue.unsubscribe_frame(&[name], id));
        }
        shared.closing |= empty;
        (Some(slot.stream), empty)
    }
}

impl StreamRt {
    /// Its session now carries it: its data is waited for anew, and its freshness clock (if any) armed from `now`.
    fn carry(&mut self, now: i64) {
        self.carried = true;
        self.data_ms = None;
        if self.voice.freshness.is_some()
            && let Some(health) = self.health.as_mut()
        {
            health.reset_freshness(now);
        }
    }
}

/// A duration in ms, saturating.
fn duration_ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Start `conn`'s thread.
fn spawn_connection<V: DataClientBusVenue>(
    inner: Arc<Inner<V>>,
    conn: Arc<Conn>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(DATA_CLIENT_BUS_THREAD.to_string()).spawn(move || {
        vike_utility::affinity::pin_current_thread(
            vike_utility::affinity::Role::MarketData,
            V::VENUE.word(),
        );
        let dial = Arc::clone(&inner.dial);
        let _unwinding = ConnThreadEnd { inner: &inner, conn: &conn };
        loop {
            run_connection(&inner, &conn, &mut |url, opts| {
                dial(url, opts).map(|s| s as Box<dyn WebsocketSessionMarketStream>)
            });
            // It ends unless a stream took it back meanwhile (`Inner::revive`, under this same lock).
            let _state = lock(&inner.state);
            if conn.stop.load(Ordering::Relaxed) {
                conn.end();
                break;
            }
        }
    })
}

/// A connection thread that unwinds (a venue's decoder panicked) ends as a stopped one does, under the state lock:
/// listed no more, so no stream is placed on it, and its share of the per-IP count given back.
struct ConnThreadEnd<'a, V: DataClientBusVenue> {
    inner: &'a Inner<V>,
    conn: &'a Arc<Conn>,
}

impl<V: DataClientBusVenue> Drop for ConnThreadEnd<'_, V> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let mut state = lock(&self.inner.state);
        state.conns.retain(|c| !Arc::ptr_eq(c, self.conn));
        self.conn.end();
    }
}

/// One connection's body, until its stop: the shared market driver over the venue's dial, every frame routed.
fn run_connection<V: DataClientBusVenue>(
    inner: &Arc<Inner<V>>,
    conn: &Conn,
    dial: &mut DataClientBusDialMut<'_>,
) {
    let _span = tracing::info_span!(
        "market_data_engine",
        venue = V::VENUE.word(),
        class = conn.class.word(),
        route = %conn.route
    )
    .entered();
    let opts = inner.venue.session(conn.class, &conn.route);
    let clock = Arc::clone(&inner.clock);
    let now = move || clock();
    run_market_on(
        || {
            inner.hold_dial(&conn.route, &conn.stop)?;
            if inner.venue.polls(&conn.route) {
                // A poll dials nothing: its reads are the venue's requests, on the row's pace.
                let Some(pace) = inner.limits.poll else {
                    // not-a-refusal: a polled route on a row with no poll pace is a table bug
                    return Err(format!("`{}`'s row has no poll pace", inner.limits.venue));
                };
                if conn.names().is_empty() {
                    // not-a-refusal: a closing connection's own state, read by its driver alone
                    return Err("no stream is left on the connection".to_string());
                }
                conn.opened(inner, &conn.names());
                let poll = Some(PollState::new(pace, opts.read_timeout));
                let stream: Box<dyn WebsocketSessionMarketStream> = Box::new(NoStream);
                return Ok(Outbox { stream, conn, inner, reopening: None, poll });
            }
            inner.pace_dial(&conn.stop)?;
            let names = conn.names();
            if names.is_empty() {
                // not-a-refusal: a closing connection's own state, read by its driver alone
                return Err("no stream is left on the connection".to_string());
            }
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            inner.dials.fetch_add(1, Ordering::Relaxed);
            let stream = dial(&inner.venue.dial_url(&conn.route, &refs), &opts).map_err(|e| {
                // The end this failure is said as: the venue's word for it.
                lock(&conn.shared).end = Some(e.end);
                e.why
            })?;
            conn.opened(inner, &names);
            Ok(Outbox { stream, conn, inner, reopening: None, poll: None })
        },
        &opts,
        &conn.stop,
        &now,
        |txt| conn.frame(inner, txt),
        || conn.service(inner, true),
        |status| match status {
            WebsocketSessionStatus::Live => conn.live(),
            WebsocketSessionStatus::Error(why) | WebsocketSessionStatus::Announced(why) => {
                conn.closed(inner, why);
            }
        },
    );
}

/// The connection's stream: before each read it writes the messages queued for the open session, each through the
/// engine's one send gate (a wait of at most its window). On a `Reopen` row it also re-opens: a connection carrying
/// the new stream set is dialled on a thread of its own while this one serves, and replaces it at the next read once it
/// is up (make before break).
struct Outbox<'c, V: DataClientBusVenue> {
    stream: Box<dyn WebsocketSessionMarketStream>,
    conn: &'c Conn,
    inner: &'c Arc<Inner<V>>,
    reopening: Option<Reopening>,
    /// A polled route's reads, in place of the stream's.
    poll: Option<PollState>,
}

/// A `Reopen` row's connection being dialled for `names`, the old one serving meanwhile.
struct Reopening {
    names: Vec<String>,
    answer: Receiver<Result<Box<dyn WebsocketSessionMarketStream + Send>, DataClientBusDialError>>,
    thread: JoinHandle<()>,
    /// The second connection's share of the per-IP count while both may be open.
    _ticket: DataClientBusIpTicket,
}

/// The name of a `Reopen` row's dialling thread.
const REOPEN_THREAD: &str = "gw-md-reopen";

impl<V: DataClientBusVenue> Outbox<'_, V> {
    /// A `Reopen` row's step before a read: swap in a connection that came up, say a dial that failed, or start the
    /// dial a changed set is due.
    fn reopen(&mut self) {
        let now = self.inner.now();
        if let Some(reopening) = &self.reopening {
            let answer = match reopening.answer.try_recv() {
                Ok(answer) => answer,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // not-a-refusal: the dialling thread's own end, said as the reopen's failure
                    Err("the reopen's dial ended with no answer".into())
                }
            };
            let Some(Reopening { names, thread, .. }) = self.reopening.take() else { return };
            let _ = thread.join();
            match answer {
                Ok(stream) => {
                    // The old connection is let go only now, with the new one up.
                    self.stream = stream as Box<dyn WebsocketSessionMarketStream>;
                    self.conn.reopened(self.inner, &names, now);
                }
                Err(failure) => {
                    let backoff =
                        self.inner.venue.session(self.conn.class, &self.conn.route).backoff;
                    self.conn.reopen_failed(&names, &failure, now, duration_ms(backoff.initial));
                }
            }
            return;
        }
        {
            let mut shared = lock(&self.conn.shared);
            if shared.closing || !shared.reopen.is_some_and(|at| now >= at) {
                return;
            }
            shared.reopen = None;
        }
        let names = self.conn.names();
        let backoff = self.inner.venue.session(self.conn.class, &self.conn.route).backoff;
        let retry = duration_ms(backoff.initial);
        let ticket = match self.inner.take(DataClientBusIpUse::CONNECTION, &self.conn.route) {
            Ok(ticket) => ticket,
            Err(refused) => {
                let failure = DataClientBusDialError::from(refused.to_string());
                self.conn.reopen_failed(&names, &failure, now, retry);
                return;
            }
        };
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let url = self.inner.venue.dial_url(&self.conn.route, &refs);
        let (tx, answer) = channel();
        let (inner, stop) = (Arc::clone(self.inner), Arc::clone(&self.conn.stop));
        let (class, route) = (self.conn.class, self.conn.route.clone());
        let spawned =
            std::thread::Builder::new().name(REOPEN_THREAD.to_string()).spawn(move || {
                let dialled = inner
                    .hold_dial(&route, &stop)
                    .and_then(|()| inner.pace_dial(&stop))
                    .map_err(DataClientBusDialError::from)
                    .and_then(|()| {
                        inner.dials.fetch_add(1, Ordering::Relaxed);
                        (inner.dial)(&url, &inner.venue.session(class, &route))
                    });
                let _ = tx.send(dialled);
            });
        match spawned {
            Ok(thread) => {
                self.reopening = Some(Reopening { names, answer, thread, _ticket: ticket })
            }
            Err(e) => {
                let failure = DataClientBusDialError::from(e.to_string());
                self.conn.reopen_failed(&names, &failure, now, retry);
            }
        }
    }
}

impl<V: DataClientBusVenue> Drop for Outbox<'_, V> {
    /// A reopen in flight ends with its dial (its own bounds): nothing is left running.
    fn drop(&mut self) {
        if let Some(reopening) = self.reopening.take() {
            let _ = reopening.thread.join();
        }
    }
}

/// A polled route's reads ([`DataClientBusVenue::polls`]): one poll at a time, its frames handed out one a read, and the
/// row's quiet after it, end to start; between polls a read is a read tick (the driver's stop poll and checks). A poll
/// that fails, or panics, ends the session in the venue's word, so the driver's backoff, the venue's session row, is the
/// wait before the next; no stream's data is ever deduplicated here (fxcm re-delivers each live quote every poll).
struct PollState {
    pace: MarketDataPoll,
    /// The longest one read tick sleeps (the session's read timeout).
    tick: Duration,
    frames: std::collections::VecDeque<String>,
    /// When the next poll is due, and when the last one ended (ms).
    next_ms: i64,
    last_ms: i64,
}

/// A polled route's stand-in socket: it sends nothing and reads nothing (the poll reads).
struct NoStream;

impl WebsocketSessionMarketStream for NoStream {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        Err(WebsocketSessionUserError::Timeout)
    }

    fn send_text(&mut self, _: &str) -> Result<(), WebsocketSessionUserError> {
        Ok(())
    }
}

impl PollState {
    fn new(pace: MarketDataPoll, tick: Duration) -> Self {
        let tick = if tick.is_zero() { Duration::from_millis(100) } else { tick };
        Self {
            pace,
            tick,
            frames: std::collections::VecDeque::new(),
            next_ms: i64::MIN,
            last_ms: i64::MIN,
        }
    }

    /// One read of the polled route: a frame of the last poll, else the next poll when due, else a read tick.
    fn read<V: DataClientBusVenue>(
        &mut self,
        inner: &Inner<V>,
        conn: &Conn,
    ) -> Result<String, WebsocketSessionUserError> {
        if let Some(frame) = self.frames.pop_front() {
            return Ok(frame);
        }
        let now = inner.now();
        if std::mem::take(&mut lock(&conn.shared).poll_soon) {
            // A newly held stream ends a longer quiet: still `every` after the last poll.
            let soon = self.last_ms.saturating_add(duration_ms(self.pace.every));
            self.next_ms = self.next_ms.min(soon);
        }
        if now < self.next_ms {
            let wait = u64::try_from(self.next_ms.saturating_sub(now)).unwrap_or(0);
            crate::pump_clock::sleep(self.tick.min(Duration::from_millis(wait)));
            return Err(WebsocketSessionUserError::Timeout);
        }
        let names = conn.names();
        if names.is_empty() {
            return Err(WebsocketSessionUserError::Timeout);
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            inner.venue.poll(&conn.route, &refs, now)
        }));
        self.last_ms = inner.now();
        let polled = match polled {
            Ok(Ok(polled)) => polled,
            Ok(Err(failure)) => {
                lock(&conn.shared).end = Some(failure.end);
                return Err(WebsocketSessionUserError::Closed(failure.why));
            }
            Err(_) => {
                // not-a-refusal: the venue's poll panicked, its bug, said as the session's end
                return Err(WebsocketSessionUserError::Closed("the venue's poll panicked".into()));
            }
        };
        let quiet = match polled.next {
            DataClientBusPollNext::Every => self.pace.every,
            DataClientBusPollNext::Closed => self.pace.closed_every,
            DataClientBusPollNext::After(quiet) => quiet,
        };
        self.next_ms = self.last_ms.saturating_add(duration_ms(quiet));
        self.frames.extend(polled.frames);
        self.frames.pop_front().ok_or(WebsocketSessionUserError::Timeout)
    }
}

impl<V: DataClientBusVenue> WebsocketSessionMarketStream for Outbox<'_, V> {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if let Some(poll) = self.poll.as_mut() {
            // A poll sends no message (a stream that joined is read by the next poll).
            lock(&self.conn.shared).outbox.clear();
            return poll.read(self.inner, self.conn);
        }
        if self.inner.reopens() {
            self.reopen();
        }
        let pending = std::mem::take(&mut lock(&self.conn.shared).outbox);
        for message in pending {
            if let Some(gate) = self.inner.sends.as_ref() {
                gate.proceed();
            }
            self.stream.send_text(&message)?;
        }
        self.stream.read_frame()
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.stream.send_text(s)
    }

    fn since_last_frame(&self) -> Duration {
        self.stream.since_last_frame()
    }
}

/// Hand `event` to every holder of a stream.
fn tell(holders: &[HolderSlot], event: impl Fn() -> DataClientBusHolderEvent<'static>) {
    for h in holders {
        h.holder.event(&h.stream, event());
    }
}

/// Hand each holder the book of its grid.
fn publish(holders: &[HolderSlot], grids: &[GridBook]) {
    for h in holders {
        if let Some(book) = grids.iter().find(|g| g.tick == h.grid).and_then(|g| g.book.as_ref()) {
            h.holder.event(&h.stream, DataClientBusHolderEvent::Book(book));
        }
    }
}

impl Conn {
    /// A session opened on `dialled`: every holder is told, and every book asks its seed. Where the dial carries its
    /// streams, its list is the replay, so a message queued for the session that ended is moot and a stream placed or
    /// let go while the dial was in flight is written in place now; where it does not, every stream is subscribed now,
    /// at most the row's `args_per_op` a message, and that subscribe is a stream-seeded book's seed.
    fn opened<V: DataClientBusVenue>(&self, inner: &Arc<Inner<V>>, dialled: &[String]) {
        let now = inner.now();
        let mut shared = lock(&self.shared);
        shared.open = true;
        shared.live = false;
        shared.outbox.clear();
        if inner.venue.polls(&self.route) {
            // A poll carries every stream it holds: each poll reads them all, and no message is sent.
            shared.requests.clear();
            let ConnShared { streams, .. } = &mut *shared;
            for (name, rt) in streams.iter_mut() {
                self.carried(inner, name, rt, false, now);
            }
            return;
        }
        if inner.reopens() {
            // A fixed set: the dial's own streams are carried, any other change is a reopen, never a message.
            shared.requests.clear();
            Self::differs(&mut shared, dialled, now);
            let ConnShared { streams, .. } = &mut *shared;
            for (name, rt) in streams.iter_mut() {
                if dialled.contains(name) {
                    self.carried(inner, name, rt, false, now);
                }
            }
            return;
        }
        let carried: &[String] = if V::DIAL_CARRIES_STREAMS { dialled } else { &[] };
        let mut added: Vec<String> =
            shared.streams.keys().filter(|n| !carried.contains(n)).cloned().collect();
        added.sort_unstable();
        let added: Vec<&str> = added.iter().map(String::as_str).collect();
        let gone: Vec<&str> = carried
            .iter()
            .filter(|n| !shared.streams.contains_key(*n))
            .map(String::as_str)
            .collect();
        // The ended session's requests are moot; the open asks every stream again, a refused one's retry included.
        shared.requests.clear();
        for rt in shared.streams.values_mut() {
            if let Some(refused) = rt.refused.as_mut() {
                refused.retry_at = None;
            }
        }
        let mut late = inner.subscribes(&added, &mut shared.requests);
        late.extend(inner.messages(&gone, false));
        shared.outbox = late;
        let ConnShared { streams, .. } = &mut *shared;
        for (name, rt) in streams.iter_mut() {
            self.carried(inner, name, rt, false, now);
        }
    }

    /// The session now carries `rt` (its open's dial or subscribe, or a reopen's connection): its holders are told
    /// `Open` (and `Live` when the session is), its health armed, and its book asks its seed (a stream-seeded book's is
    /// the subscribe that carried it: no re-subscribe is sent).
    fn carried<V: DataClientBusVenue>(
        &self,
        inner: &Arc<Inner<V>>,
        name: &str,
        rt: &mut StreamRt,
        live: bool,
        now: i64,
    ) {
        rt.carry(now);
        tell(&rt.holders, || DataClientBusHolderEvent::Open);
        if live {
            tell(&rt.holders, || DataClientBusHolderEvent::Live);
        }
        if let Some(book) = rt.book.as_mut() {
            book.health.reset_freshness(now);
            inner.request_seed(self, name, rt, false);
        }
    }

    /// A `Reopen` row: whether the held set differs from `carried` (a stream joined or left meanwhile), in which case a
    /// reopen is due now.
    fn differs(shared: &mut ConnShared, carried: &[String], now: i64) {
        let same = shared.streams.len() == carried.len()
            && carried.iter().all(|name| shared.streams.contains_key(name));
        if !same {
            shared.reopen.get_or_insert(now);
        }
    }

    /// A `Reopen` row's new connection is up, carrying `names`: the streams it newly carries are told so (the others
    /// heard nothing: their data never stopped), and a set that changed again meanwhile is due once more.
    fn reopened<V: DataClientBusVenue>(&self, inner: &Arc<Inner<V>>, names: &[String], now: i64) {
        let mut shared = lock(&self.shared);
        let live = shared.live;
        Self::differs(&mut shared, names, now);
        let ConnShared { streams, .. } = &mut *shared;
        for (name, rt) in streams.iter_mut() {
            if !rt.carried && names.contains(name) {
                self.carried(inner, name, rt, live, now);
            }
        }
    }

    /// A `Reopen` row's dial of `names` failed: the streams it would have newly carried open their gap in the failure's
    /// word (a refusal the venue answered is `Stale`), the old connection serves on, and the reopen is asked again after
    /// `retry` ms.
    fn reopen_failed(
        &self,
        names: &[String],
        failure: &DataClientBusDialError,
        now: i64,
        retry: i64,
    ) {
        let mut shared = lock(&self.shared);
        let ConnShared { streams, fault_log, reopen, .. } = &mut *shared;
        fault_log.fault(&self.route, &failure.why, now, FAULT_LOG_EVERY);
        for (name, rt) in streams.iter_mut() {
            if rt.carried || rt.refused.is_some() || !names.contains(name) {
                continue;
            }
            let gap = match (rt.health.as_mut(), rt.book.as_mut()) {
                (Some(health), _) => health.enter_gap(now),
                (None, Some(book)) => book.health.enter_gap(now),
                (None, None) => None,
            };
            if let Some(gap) = gap {
                tell(&rt.holders, || DataClientBusHolderEvent::Health(failure.end.says(gap)));
            }
        }
        reopen.get_or_insert(now.saturating_add(retry));
    }

    /// The session confirmed.
    fn live(&self) {
        let mut shared = lock(&self.shared);
        shared.live = true;
        for rt in shared.streams.values() {
            tell(&rt.holders, || DataClientBusHolderEvent::Live);
        }
    }

    /// The session ended (a fault, a watchdog, an announced close, a failed dial): every book on it opens its gap and
    /// drops its books and any seed in flight; every holder is told.
    fn closed<V: DataClientBusVenue>(&self, inner: &Inner<V>, why: &str) {
        inner.endings.fetch_add(1, Ordering::Relaxed);
        let now = inner.now();
        let mut shared = lock(&self.shared);
        let ConnShared { streams, open, live, fault_log, requests, end, reopen, .. } = &mut *shared;
        *open = false;
        *live = false;
        requests.clear();
        // The next session's dial carries every stream held then: no reopen is due.
        *reopen = None;
        // The venue's word for this end (a refusal it answered is `Stale`), a transport end's when it said none.
        let end = end.take().unwrap_or_default();
        fault_log.fault(&self.route, why, now, FAULT_LOG_EVERY);
        for rt in streams.values_mut() {
            rt.carried = false;
            for h in &rt.holders {
                h.holder.event(&h.stream, DataClientBusHolderEvent::Down(why));
            }
            // A stream the venue refused carried no data to lose: the drop opens no gap of it (decision 0336), so a
            // name refused for good never holds a dead-man window open across reconnects.
            let refused = rt.refused.is_some();
            if let Some(gap) =
                rt.health.as_mut().filter(|_| !refused).and_then(|health| health.enter_gap(now))
            {
                tell(&rt.holders, || DataClientBusHolderEvent::Health(end.says(gap)));
            }
            if let Some(book) = rt.book.as_mut() {
                book.generation += 1;
                book.state = BookState::Unseeded;
                book.next_reseed_ms = None;
                book.published = false;
                book.grids.iter_mut().for_each(GridBook::drop_book);
                if !refused && let Some(gap) = book.health.enter_gap(now) {
                    tell(&rt.holders, || DataClientBusHolderEvent::Health(end.says(gap)));
                }
            }
        }
    }

    /// One text frame of the session: routed by its own stream name (the module doc).
    fn frame<V: DataClientBusVenue>(
        &self,
        inner: &Arc<Inner<V>>,
        txt: &str,
    ) -> WebsocketSessionFrameOutcome {
        let now = inner.now();
        let outcome = match inner.venue.frame_stream(txt) {
            DataClientBusFrame::Control => WebsocketSessionFrameOutcome::Confirm,
            DataClientBusFrame::Unnamed => {
                self.unroutable(inner, "(no stream named)", now);
                WebsocketSessionFrameOutcome::Ignore
            }
            DataClientBusFrame::Refused(why) => {
                self.refused(inner, &why, now);
                WebsocketSessionFrameOutcome::Confirm
            }
            DataClientBusFrame::RefusedOf { of, retry, why } => {
                let kind = if retry { Refusal::Lifted } else { Refusal::ForGood };
                self.refused_of(inner, of, kind, &why, now);
                WebsocketSessionFrameOutcome::Confirm
            }
            DataClientBusFrame::RefusedFor { of, after, why } => {
                self.refused_of(inner, of, Refusal::For(after), &why, now);
                WebsocketSessionFrameOutcome::Confirm
            }
            DataClientBusFrame::Ends { why, end } => {
                lock(&self.shared).end = Some(end);
                WebsocketSessionFrameOutcome::Fatal(why)
            }
            DataClientBusFrame::Stream(name) => {
                let routed = {
                    let mut shared = lock(&self.shared);
                    match shared.streams.get_mut(&*name) {
                        None => false,
                        Some(rt) => {
                            // A refused stream that speaks again ends its episode, before its frame.
                            if let Some(refused) = rt.refused.take()
                                && refused.stale
                            {
                                let live = StreamStatus::Live {
                                    gap_started_timestamp_ms: Some(refused.since),
                                };
                                tell(&rt.holders, || DataClientBusHolderEvent::Health(live));
                            }
                            if rt.book.is_some() {
                                book_frame(inner, self, &name, rt, txt, now);
                            } else {
                                stream_frame(inner, rt, txt, now);
                            }
                            true
                        }
                    }
                };
                if routed {
                    WebsocketSessionFrameOutcome::Confirm
                } else {
                    self.unroutable(inner, &name, now);
                    WebsocketSessionFrameOutcome::Ignore
                }
            }
        };
        self.service(inner, false);
        outcome
    }

    /// A frame of no held stream: counted, and said at most once a minute.
    fn unroutable<V: DataClientBusVenue>(&self, inner: &Inner<V>, name: &str, now: i64) {
        inner.unroutable.fetch_add(1, Ordering::Relaxed);
        let mut shared = lock(&self.shared);
        shared.unroutable.0 += 1;
        let every = i64::try_from(FAULT_LOG_EVERY.as_millis()).unwrap_or(i64::MAX);
        if shared.unroutable.1.is_none_or(|at| now.saturating_sub(at) >= every) {
            tracing::warn!(
                venue = V::VENUE.word(),
                route = %self.route,
                stream = name,
                dropped = shared.unroutable.0,
                "market-data engine: a frame of no stream this connection holds was dropped; a frame is never \
                 routed to another stream"
            );
            shared.unroutable = (0, Some(now));
        }
    }

    /// A refusal frame of the venue ([`DataClientBusFrame::Refused`]): counted, and said at most once a minute. The
    /// connection and every stream on it go on as they were.
    fn refused<V: DataClientBusVenue>(&self, _: &Inner<V>, why: &str, now: i64) {
        let mut shared = lock(&self.shared);
        shared.refused.0 += 1;
        let every = i64::try_from(FAULT_LOG_EVERY.as_millis()).unwrap_or(i64::MAX);
        if shared.refused.1.is_none_or(|at| now.saturating_sub(at) >= every) {
            tracing::warn!(
                venue = V::VENUE.word(),
                route = %self.route,
                refused = shared.refused.0,
                error = %why,
                "market-data engine: the venue refused a request of this connection (a stream it matched to \
                 nothing gets no data); the connection stays up and no stream on it opens a gap: a refusal is no \
                 link outage"
            );
            shared.refused = (0, Some(now));
        }
    }

    /// An attributed refusal ([`DataClientBusFrame::RefusedOf`], [`DataClientBusFrame::RefusedFor`]): the streams it
    /// names, held here, are asked again after the venue's depth backoff (`Lifted`), or `Stale` for good, said once, or
    /// `Stale` and asked again after the venue's wait (`For`). Nothing else on the connection moves.
    fn refused_of<V: DataClientBusVenue>(
        &self,
        inner: &Inner<V>,
        of: DataClientBusRefused<'_>,
        kind: Refusal,
        why: &str,
        now: i64,
    ) {
        let mut shared = lock(&self.shared);
        let names: Vec<String> = match of {
            DataClientBusRefused::Request(id) => shared.requests.remove(&id).unwrap_or_default(),
            DataClientBusRefused::RequestExcept(id, served) => {
                let mut asked = shared.requests.remove(&id).unwrap_or_default();
                asked.retain(|name| !served.contains(name));
                asked
            }
            DataClientBusRefused::Stream(name) => vec![name.into_owned()],
        };
        let backoff = i64::try_from(inner.venue.depth_timings().backoff().as_millis()).unwrap_or(0);
        let (mut again, mut for_good, mut later) = (Vec::new(), Vec::new(), Vec::new());
        for name in names {
            let Some(rt) = shared.streams.get_mut(&name) else { continue };
            let refused = rt.refused.get_or_insert(StreamRefused {
                since: now,
                stale: false,
                retry_at: None,
            });
            let stale =
                StreamStatus::Stale { newest_data_timestamp_ms: refused.since, now_ms: now };
            match kind {
                Refusal::Lifted => {
                    refused.retry_at = Some(now.saturating_add(backoff));
                    again.push(name);
                }
                Refusal::ForGood => {
                    if !refused.stale {
                        refused.stale = true;
                        refused.retry_at = None;
                        tell(&rt.holders, || DataClientBusHolderEvent::Health(stale));
                        for_good.push(name);
                    }
                }
                Refusal::For(after) => {
                    refused.retry_at = Some(now.saturating_add(duration_ms(after)));
                    if !refused.stale {
                        refused.stale = true;
                        tell(&rt.holders, || DataClientBusHolderEvent::Health(stale));
                    }
                    later.push(name);
                }
            }
        }
        drop(shared);
        if let Refusal::For(after) = kind
            && !later.is_empty()
        {
            self.refused(
                inner,
                &format!("{why} (Stale, asked again in {after:?}: {later:?})"),
                now,
            );
        }
        if !for_good.is_empty() {
            tracing::warn!(
                venue = V::VENUE.word(),
                route = %self.route,
                streams = ?for_good,
                error = %why,
                "market-data engine: the venue refused these streams for good (an unknown or expired name): they \
                 are Stale and get no data; the connection and every other stream go on, and no gap is opened"
            );
        }
        if !again.is_empty() {
            self.refused(inner, &format!("{why} (asked again after the backoff: {again:?})"), now);
        }
    }

    /// The books' timers and the seeds that answered: on every dataless read tick, and at most every
    /// [`SCAN_EVERY_MS`] on the frame path. The re-subscribes one pass finds due go out together, batched.
    fn service<V: DataClientBusVenue>(&self, inner: &Arc<Inner<V>>, dataless: bool) {
        let now = inner.now();
        let mut shared = lock(&self.shared);
        let answers: Vec<SeedDone> = lock(&self.seed_rx).try_iter().collect();
        for done in answers {
            if let Some(rt) = shared.streams.get_mut(&done.name) {
                seeded(inner, &done.name, rt, done.generation, done.result, now);
            }
        }
        if !dataless && now.saturating_sub(shared.scanned_ms) < SCAN_EVERY_MS {
            return;
        }
        shared.scanned_ms = now;
        let open = shared.open;
        let names: Vec<String> = shared.streams.keys().cloned().collect();
        let mut resubscribe = Vec::new();
        let mut asked_again = Vec::new();
        let mut stalled = Vec::new();
        for name in names {
            let Some(rt) = shared.streams.get_mut(&name) else { continue };
            // A refusal the venue lifts: the stream's subscribe goes out again once its backoff has run.
            if open
                && let Some(refused) = rt.refused.as_mut()
                && refused.retry_at.is_some_and(|at| now >= at)
            {
                refused.retry_at = None;
                asked_again.push(name.clone());
            }
            if open && rt.carried && watch(inner, rt, now) {
                stalled.push(name.clone());
            }
            let due = {
                let StreamRt { holders, book, .. } = &mut *rt;
                let Some(book) = book.as_mut() else { continue };
                match book.state {
                    // A book placed on the open session seeds at its first frame, or here: a quiet one too.
                    BookState::Unseeded if open => Some(false),
                    BookState::Gap { retry_at } if now >= retry_at => Some(false),
                    BookState::Live => {
                        if let Some(stale) = book.health.check_freshness(now) {
                            tell(holders, || DataClientBusHolderEvent::Health(stale));
                        }
                        book.next_reseed_ms.is_some_and(|due| now >= due).then_some(true)
                    }
                    _ => None,
                }
            };
            if let Some(timed) = due
                && inner.request_seed(self, &name, rt, timed)
            {
                resubscribe.push(name);
            }
        }
        let ConnShared { requests, outbox, reopen, .. } = &mut *shared;
        if !resubscribe.is_empty() {
            outbox.extend(inner.resubscribe(&mut resubscribe, requests));
        }
        if !asked_again.is_empty() {
            let names: Vec<&str> = asked_again.iter().map(String::as_str).collect();
            outbox.extend(inner.subscribes(&names, requests));
        }
        if !stalled.is_empty() {
            // A stalled stream is subscribed again in place, alone; a fixed set is opened again.
            if inner.reopens() {
                reopen.get_or_insert(now);
            } else {
                outbox.extend(inner.resubscribe(&mut stalled, requests));
            }
        }
    }
}

/// A non-book stream's watch, on its connection's checks: its freshness, and its stall ([`DataClientBusStall`]: a
/// stream that had data and has none for its silence says `GapStart`, once an episode, and `true` asks the caller to
/// subscribe it again; asked of the venue's voice now, so a closed market stalls nothing).
fn watch<V: DataClientBusVenue>(inner: &Inner<V>, rt: &mut StreamRt, now: i64) -> bool {
    let StreamRt { holders, health, voice, data_ms, stall_after, refused, .. } = rt;
    let Some(health) = health.as_mut() else { return false };
    if voice.freshness.is_some()
        && let Some(fresh) = health.check_freshness(now)
    {
        tell(holders, || DataClientBusHolderEvent::Health(fresh));
    }
    let (Some(last), Some(after)) = (*data_ms, *stall_after) else { return false };
    if refused.is_some() || now.saturating_sub(last) < duration_ms(after) {
        return false;
    }
    let Some(stall) = holders.first().and_then(|h| inner.venue.voice(&h.stream).stall) else {
        return false;
    };
    if voice.freshness.is_some() {
        health.reset_freshness(now);
    }
    if let Some(gap) = health.enter_gap(now) {
        tell(holders, || DataClientBusHolderEvent::Health(gap));
    }
    // The next stall in a row waits twice as long; the silence counts from this re-subscribe.
    *stall_after = Some(after.saturating_mul(2).min(stall.max));
    *data_ms = Some(now);
    true
}

/// When a decoded event's data is from: a quote's or a trade's own stamp, else `now`.
fn data_stamp(event: &DataClientEvent, now: i64) -> i64 {
    let stamp = match event {
        DataClientEvent::Quote(quote) => quote.timestamp,
        DataClientEvent::Trade(trade) => trade.timestamp,
        DataClientEvent::Trades(trades) => trades.last().map_or(0, |t| t.timestamp),
        _ => 0,
    };
    if stamp > 0 { stamp } else { now }
}

/// One frame of a non-book stream: decoded into its holders' data, its health voice beside it (the module doc). A
/// top-of-book stream's gap closes before its first quote; any other's after the frame's events (a bar lane's caught-up
/// closes first). A frame of it with no data (its ack) arms its freshness anew while it has had none.
fn stream_frame<V: DataClientBusVenue>(inner: &Inner<V>, rt: &mut StreamRt, txt: &str, now: i64) {
    let Some(stream) = rt.holders.first().map(|h| h.stream) else { return };
    let StreamRt { class, holders, health, voice, data_ms, stall_after, decoder, .. } = rt;
    let (holders, before, fresh) =
        (&*holders, *class == MarketDataClass::Top, voice.freshness.is_some());
    // A stream whose gap any frame of it closes says `Live` before the frame's events.
    if voice.live_at_frame
        && let Some(live) = health.as_mut().and_then(StreamHealth::recover)
    {
        tell(holders, || DataClientBusHolderEvent::Health(live));
    }
    let mut had = false;
    inner.venue.decode(&stream, decoder, txt, &mut |event, seq| {
        if let Some(health) = health.as_mut() {
            if before && let Some(live) = health.recover() {
                tell(holders, || DataClientBusHolderEvent::Health(live));
            }
            if fresh {
                health.observe_data(data_stamp(&event, now));
                // Fresh data after a stale spell says `Live` before itself, as a book's does.
                if health.is_stale()
                    && let Some(status) = health.check_freshness(now)
                {
                    tell(holders, || DataClientBusHolderEvent::Health(status));
                }
            }
        }
        had = true;
        for h in holders {
            h.holder.event(&h.stream, DataClientBusHolderEvent::Data(&event, seq));
        }
    });
    let Some(health) = health.as_mut() else { return };
    if had {
        *data_ms = Some(now);
        *stall_after = voice.stall.map(|s| s.after);
        if !before && let Some(live) = health.recover() {
            tell(holders, || DataClientBusHolderEvent::Health(live));
        }
    } else if fresh && data_ms.is_none() {
        health.reset_freshness(now);
    }
    if fresh && let Some(status) = health.check_freshness(now) {
        tell(holders, || DataClientBusHolderEvent::Health(status));
    }
}

/// One frame of a book stream (the module doc's per-book rules).
fn book_frame<V: DataClientBusVenue>(
    inner: &Arc<Inner<V>>,
    conn: &Conn,
    name: &str,
    rt: &mut StreamRt,
    txt: &str,
    now: i64,
) {
    let snapshots = rt.holders.first().is_some_and(|h| inner.venue.book_snapshot_stream(&h.stream));
    if snapshots || inner.stream_seeded() {
        if let Some((snapshot, ts)) = inner.venue.book_snapshot(txt) {
            whole_book(inner, name, rt, snapshot, ts, now);
            book_events(inner, rt, txt);
            return;
        }
        if snapshots {
            // A snapshot stream's frame that is no whole book is never folded.
            return;
        }
    } else if matches!(rt.book.as_ref().map(|b| &b.state), Some(BookState::Unseeded)) {
        // A book subscribed in place seeds at its first frame: from then on its diffs flow.
        inner.request_seed(conn, name, rt, false);
        return;
    }
    if book_fold(inner, name, rt, txt, now) {
        book_events(inner, rt, txt);
    }
}

/// What the applied book frame `txt` says beside the book ([`DataClientBusVenue::book_events`]), told to the holders
/// after the book, from the stream's decoder state and its first grid's book.
fn book_events<V: DataClientBusVenue>(inner: &Inner<V>, rt: &mut StreamRt, txt: &str) {
    let StreamRt { holders, book, decoder, .. } = rt;
    let (Some(first), Some(book)) = (holders.first(), book.as_ref()) else { return };
    let Some(folded) = book.grids.first().and_then(|g| g.book.as_deref()) else { return };
    let stream = first.stream;
    inner.venue.book_events(&stream, decoder, txt, folded, &mut |event| {
        for h in holders.iter() {
            h.holder.event(&h.stream, DataClientBusHolderEvent::Data(&event, 0));
        }
    });
}

/// One diff frame of a book stream, folded by its state (the module doc's per-book rules): `true` when it changed the
/// book.
fn book_fold<V: DataClientBusVenue>(
    inner: &Arc<Inner<V>>,
    name: &str,
    rt: &mut StreamRt,
    txt: &str,
    now: i64,
) -> bool {
    let StreamRt { holders, book, .. } = rt;
    let Some(book) = book.as_mut() else { return false };
    let (fold, hold) = match &mut book.state {
        BookState::Unseeded | BookState::Gap { .. } => return false,
        BookState::Live => (true, false),
        BookState::Seeding { started, timed, .. } => (*timed, started.load(Ordering::Acquire)),
    };
    if hold && let BookState::Seeding { held, .. } = &mut book.state {
        if held.len() >= RESEED_HELD_DIFFS_MAX {
            gap(
                inner,
                book,
                holders,
                name,
                &format!(
                    "more than {RESEED_HELD_DIFFS_MAX} diffs queued behind the snapshot fetch"
                ),
                now,
            );
            return false;
        }
        held.push(txt.to_string());
    }
    if !fold {
        return false;
    }
    let mut views: Vec<&mut L2Book> =
        book.grids.iter_mut().filter_map(|g| g.book.as_mut().map(Arc::make_mut)).collect();
    if views.is_empty() {
        return false;
    }
    match inner.venue.fold(txt, &mut views) {
        WebsocketSessionDepthOperation::Updated(ts) => {
            updated(book, holders, ts, now);
            true
        }
        WebsocketSessionDepthOperation::Gap => {
            gap(inner, book, holders, name, "depth sequence gap", now);
            false
        }
        WebsocketSessionDepthOperation::Ignored => false,
    }
}

/// The book folded a frame of venue time `ts` (ms, `0` for none): its freshness hears it, and it is published.
fn updated(book: &mut BookRt, holders: &[HolderSlot], ts: i64, now: i64) {
    book.health.observe_data(if ts > 0 { ts } else { now });
    if book.health.is_stale()
        && let Some(fresh) = book.health.check_freshness(now)
    {
        tell(holders, || DataClientBusHolderEvent::Health(fresh));
    }
    publish_book(book, holders);
}

/// A whole-book frame of a book that seeds on its own stream (the module doc): every grid's book is rebuilt from it
/// (on the grid it had, else the holder's as the venue last moved it, else the one the frame infers), the book is live,
/// and a seed it answers (an open's, a gap's, a timed one) sets its next timed re-seed. A whole book after a gap closes
/// the gap, whatever brought it.
fn whole_book<V: DataClientBusVenue>(
    inner: &Inner<V>,
    name: &str,
    rt: &mut StreamRt,
    (seq, bids, asks): DataClientBusSnapshot,
    ts: i64,
    now: i64,
) {
    let Some(first) = rt.holders.first().map(|h| h.stream) else { return };
    let StreamRt { holders, book, .. } = rt;
    let Some(book) = book.as_mut() else { return };
    let mut inferred = None;
    for g in &mut book.grids {
        let tick = match (&g.book, g.tick) {
            (Some(b), _) => b.tick_size,
            (None, Some(tick)) => g.kept.unwrap_or(f64::from_bits(tick)),
            (None, None) => *inferred.get_or_insert_with(|| infer_tick_size(&bids, &asks)),
        };
        let mut fresh = L2Book::new(tick);
        fresh.apply_snapshot(seq, &bids, &asks);
        g.book = Some(Arc::new(fresh));
    }
    let state = std::mem::replace(&mut book.state, BookState::Live);
    if !matches!(state, BookState::Live) {
        book.next_reseed_ms = inner.next_timed(&first, now);
        if matches!(state, BookState::Seeding { timed: true, .. }) {
            // The proof the book ran a whole interval without a fault closes a fault streak in the journal.
            book.fault_log.recovered(name);
        }
    }
    updated(book, holders, ts, now);
}

/// Publish the book to its holders; the first publish after a gap closes it first.
fn publish_book(book: &mut BookRt, holders: &[HolderSlot]) {
    if !book.published {
        book.published = true;
        if let Some(live) = book.health.recover() {
            tell(holders, || DataClientBusHolderEvent::Health(live));
        }
    }
    publish(holders, &book.grids);
}

/// The book gapped: its gap opens (once per outage), its books go, any seed in flight is dropped, and it re-seeds in
/// place after the venue's depth backoff. The connection is not touched.
fn gap<V: DataClientBusVenue>(
    inner: &Inner<V>,
    book: &mut BookRt,
    holders: &[HolderSlot],
    name: &str,
    why: &str,
    now: i64,
) {
    book.fault_log.fault(name, why, now, FAULT_LOG_EVERY);
    book.generation += 1;
    book.published = false;
    book.next_reseed_ms = None;
    book.grids.iter_mut().for_each(GridBook::drop_book);
    if let Some(gap) = book.health.enter_gap(now) {
        tell(holders, || DataClientBusHolderEvent::Health(gap));
    }
    let backoff = i64::try_from(inner.venue.depth_timings().backoff().as_millis()).unwrap_or(0);
    book.state = BookState::Gap { retry_at: now.saturating_add(backoff) };
}

/// A seed answered: splice the held diffs onto it, per grid, by the venue's fold (the module doc).
fn seeded<V: DataClientBusVenue>(
    inner: &Inner<V>,
    name: &str,
    rt: &mut StreamRt,
    generation: u64,
    result: Result<DataClientBusSnapshot, String>,
    now: i64,
) {
    let Some(first) = rt.holders.first().map(|h| h.stream) else { return };
    let StreamRt { holders, book, .. } = rt;
    let Some(book) = book.as_mut() else { return };
    if generation != book.generation || !matches!(book.state, BookState::Seeding { .. }) {
        return;
    }
    let BookState::Seeding { held, timed, .. } =
        std::mem::replace(&mut book.state, BookState::Live)
    else {
        return;
    };
    let (seq, bids, asks) = match result {
        Ok(snapshot) => snapshot,
        Err(why) if timed => {
            // A timed re-seed that failed leaves the books in hand live, and asks again after the backoff.
            book.fault_log.fault(name, &format!("timed re-seed: {why}"), now, FAULT_LOG_EVERY);
            let backoff =
                i64::try_from(inner.venue.depth_timings().backoff().as_millis()).unwrap_or(0);
            book.next_reseed_ms = Some(now.saturating_add(backoff));
            return;
        }
        Err(why) => {
            gap(inner, book, holders, name, &format!("seed: {why}"), now);
            return;
        }
    };
    let inferred = infer_tick_size(&bids, &asks);
    let mut fresh: Vec<L2Book> = book
        .grids
        .iter()
        .map(|g| {
            let mut b = L2Book::new(g.tick.map_or(inferred, f64::from_bits));
            b.apply_snapshot(seq, &bids, &asks);
            b
        })
        .collect();
    let mut lined_up = false;
    for txt in &held {
        let mut views: Vec<&mut L2Book> = fresh.iter_mut().collect();
        match inner.venue.fold(txt, &mut views) {
            WebsocketSessionDepthOperation::Updated(_) => lined_up = true,
            WebsocketSessionDepthOperation::Gap => {
                gap(
                    inner,
                    book,
                    holders,
                    name,
                    "the held diffs do not line up with the snapshot",
                    now,
                );
                return;
            }
            WebsocketSessionDepthOperation::Ignored => {}
        }
    }
    for (grid, b) in book.grids.iter_mut().zip(fresh) {
        grid.book = Some(Arc::new(b));
    }
    book.next_reseed_ms = inner.next_timed(&first, now);
    if timed {
        // The proof the book ran a whole interval without a fault closes a fault streak in the journal.
        book.fault_log.recovered(name);
        // A snapshot newer than every held diff is published with the first live diff that lines up.
        if lined_up {
            publish_book(book, holders);
        }
    } else {
        publish_book(book, holders);
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_tests;
