//! The `stream` class of the live-data wire: one frame per `DataClientSink` verb, keyed by a per-session
//! `k`. These are the frames the tube carries (`docs/decisions/0167-one-live-data-tube-vike-market-stream-on-a-data-plane-tier.md`):
//! [`StreamUp`] from the subscriber, [`StreamDown`] from the sender.
//!
//! The handshake, the socket classes and the `Request`/`Response` that open a `stream` socket are the
//! hosting protocol's (for the gatewayhub, `crates/vike-gatewayhub-client/src/proto.rs`); what rides the
//! socket AFTER its open reply is this module's, so a `match` on [`StreamDown`] is a complete
//! protocol and anything else is a desync.
//!
//! # The 14 sink verbs
//!
//! Fourteen of `DataClientSink`'s methods are each a [`StreamDown`] frame: `seed_bars`
//! ([`StreamDown::Seed`]), `close_bar` ([`StreamDown::BarClose`]), `fill_bars` ([`StreamDown::BarFill`], only on a
//! session that asked for it with [`StreamUp::BarFill`]; any other session is sent each bar as a `BarClose`), `forming_bar`
//! ([`StreamDown::Forming`]), `mark_tick` ([`StreamDown::Mark`]), `bar_close_tick`
//! ([`StreamDown::BarCloseTick`]), `l2_snapshot` ([`StreamDown::Depth`]), `quote`, `trade`, `book`,
//! `book_update` ([`StreamDown::BookDelta`]), `stream_status` ([`StreamDown::Status`]),
//! `data_delay` ([`StreamDown::Delay`]) and `funding` ([`StreamDown::Funding`], only on a session that
//! asked for it with [`StreamUp::Funding`]). A fifteenth method, `top_of_book_tick`, is NOT a frame: only the
//! tradehub's price tap sends it, in process, to its own core (decision 0208's amendment of 2026-11-15), and a
//! tube's sink inherits its no-op. The two trade-count verbs (`<n>t`, decision 0315) ride their time twins' frames
//! with the bar's own close beside it: `close_count_bar` a `BarClose` with `close_ms`, `seed_count_bars` a `Seed`
//! with `closes`, fields a time bar's frame never carries and an older receiver ignores. Frames carry the
//! session-assigned key id `k` instead of
//! repeating the venue and symbol (a polymarket token id is 78 digits): the venue is the session's,
//! the symbol is bound by [`StreamDown::SubscribeOk`] (or announced by [`StreamDown::Key`]).
//!
//! * **Ordering**: one TCP stream, so wire order IS delivery order; the receiver delivers every frame
//!   INLINE into the sink on its reader thread, in order.
//! * **`seq`** is assigned by the sender per `(session, k, verb)` BEFORE any drop decision,
//!   strictly +1, on every data frame. The six LOSSLESS verbs ([`StreamGapVerb`]) must be continuous; a
//!   jump with no [`StreamDown::Gap`] before it is a silent loss and the receiver discloses it as one.
//!   The five CONFLATABLE verbs (`forming_bar`, `mark_tick`, `bar_close_tick`, `l2_snapshot`,
//!   `funding`) supersede in place by contract, so a `seq` jump on them is not a loss.
//! * **The delivery class of a subscription is the subscriber's to raise** ([`DataClientSinkDelivery`]): a
//!   recorder that writes `l2_snapshot` rows into a tape cannot take a superseded frame as "not a
//!   loss", so a [`StreamUp::Subscribe`] may carry a `class` and a [`StreamUp::Delivery`] changes it on a
//!   live subscription. A raised `l2_snapshot` is the seventh lossless verb ([`StreamGapVerb::Depth`]):
//!   queued by the lossless rule, a loss owed as a [`StreamDown::Gap`]. The sender tells the receiver
//!   WHERE in the frame order the class changed with [`StreamDown::Delivery`], so the receiver checks
//!   `seq` continuity exactly from there and never before. The verb table is
//!   `vike_data::delivery`'s; the feature string that gates all of it is the hosting protocol's
//!   (the gatewayhub's `stream_class`, never a version bump).
//! * **Back-pressure** never blocks a venue pump: an overflow is a [`StreamDown::Gap`] before the
//!   next surviving frame of the key, or [`StreamDown::Bye`]`(TooSlow)` and a closed socket after
//!   which the receiver reconnects and replays its held set. Nothing is ever dropped silently.
//!
//! # Numbers, not words (decision 0167's amendment of 2026-12-16)
//!
//! Every enum here crosses a binary body (msgpack, the form both hubs negotiate) as its CODE
//! (`vike_hub_protocol::coded_enum!`: the codes are each enum's list, fixed for good; a retired variant's code is never
//! reused), and so does every closed vocabulary a frame holds (the bar interval, the tick lane, the delivery class:
//! `vike_hub_protocol::vocabulary!`, the modules below). A JSON body keeps the words, so the goldens and a person's
//! log read as before. A frame does not repeat the name its key bound: `crate::keyed` leaves it out of a tick, a bar
//! and a funding row, and a name that is NOT the key's crosses as the text it is. What still crosses as text is
//! a key's name once ([`StreamDown::Key`], a subscription's symbol), a refusal's words and a feed's own spelling.
//!
//! The wire's bytes are pinned by the committed goldens in `fixtures/stream_wire/`, read by
//! `crates/vike-market-stream/tests/stream_tag_fixtures.rs`. The per-tick frames cross as binary bodies
//! (`crate::binary_ticks`, the same values) on every session.

use std::fmt;

use serde::{Deserialize, Serialize};
use vike_data::DataClientError;
use vike_data::delivery::DataClientSinkDelivery;
use vike_data::source::carried_text;
use vike_hub_protocol::{coded_enum, vocabulary};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade,
};
use vike_model::{StreamDelay, StreamLabel, StreamStatus, StreamWord};
use vike_utility::errors::{CarriedRefusal, Declared};

vocabulary! {
    /// A bar interval: [`BarInterval::code`] on a binary body, its word in JSON.
    pub(crate) mod interval: BarInterval as "bar interval" {
        code: |v: &BarInterval| v.code(),
        from_code: BarInterval::from_code,
        word: |v: &BarInterval| v.word().as_str().to_owned(),
        from_word: BarInterval::from_word,
    }
}

vocabulary! {
    /// A tick lane: [`StreamLabel::code`] on a binary body, its serde tag (the variant name) in JSON.
    pub(crate) mod lane: StreamLabel as "stream label" {
        code: |v: &StreamLabel| u64::from(v.code()),
        from_code: StreamLabel::from_code,
        word: |v: &StreamLabel| format!("{v:?}"),
        from_word: |w: &str| StreamLabel::ALL.iter().copied().find(|l| format!("{l:?}") == w),
    }
}

vocabulary! {
    /// A delivery class: [`DataClientSinkDelivery::code`] on a binary body, its serde tag in JSON.
    pub(crate) mod class: DataClientSinkDelivery as "delivery class" {
        code: |v: &DataClientSinkDelivery| u64::from(v.code()),
        from_code: DataClientSinkDelivery::from_code,
        word: |v: &DataClientSinkDelivery| format!("{v:?}"),
        from_word: |w: &str| (0..3).filter_map(DataClientSinkDelivery::from_code).find(|c| format!("{c:?}") == w),
    }
}

vocabulary! {
    /// A book update's kind: [`L2BookUpdateKind::code`] on a binary body, its serde tag in JSON.
    pub(crate) mod book_kind: L2BookUpdateKind as "book update kind" {
        code: |v: &L2BookUpdateKind| u64::from(v.code()),
        from_code: L2BookUpdateKind::from_code,
        word: |v: &L2BookUpdateKind| format!("{v:?}"),
        from_word: |w: &str| (0..5).filter_map(L2BookUpdateKind::from_code).find(|k| format!("{k:?}") == w),
    }
}

/// A client frame on a `stream` socket, after the hosting protocol's open reply (the gatewayhub's
/// `Response::DataOpened`). Small by construction: the daemon reads them under its up-frame ceiling
/// (`GATEWAY_UP_FRAME_CEILING_BYTES`).
///
/// Codes 7 and 8 were `BinaryTicks` and `KeyedTicks`, the asks for the binary and keyed tick bodies, retired on
/// 2026-12-16 when every session became binary and keyed (decision 0167's amendment of that day): never reuse them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamUp {
    /// Start one stream. `sid` is allocated by the CLIENT, so the call is idempotent: re-sending the
    /// same `sid` (a reconnect replaying its held set) yields the same answer, and the daemon dedups
    /// on it. Answered by [`StreamDown::SubscribeOk`] or [`StreamDown::SubscribeError`] with the same `sid`.
    Subscribe {
        /// The client's subscription id (`DataClientSubscriptionId.0`), unique per client.
        sid: u64,
        /// Which `DataClient::subscribe_*` call.
        op: SubscriptionOperation,
        /// The delivery class floor the subscriber wants for the subscription's lane, `None` for the
        /// verbs' own classes (the default, and what every peer without `stream_class` sees: the
        /// field is then absent from the frame). The class is applied BEFORE the venue is asked, so
        /// even a frame a venue client emits from inside `subscribe_*` is queued under it.
        #[serde(default, skip_serializing_if = "Option::is_none", with = "class::option")]
        class: Option<DataClientSinkDelivery>,
    },
    /// Change the delivery class floor of the live subscription `sid` names (a recorder joined a depth
    /// key the market-data hub already held, or left it). Keyed like [`StreamUp::Unsubscribe`]: by the
    /// client's own `sid`, which survives a reconnect where the session's `k` does not. An unknown
    /// `sid`, or a subscription with no tick lane, is a no-op; no reply (the receiver learns of the
    /// change in frame order from [`StreamDown::Delivery`]). Only sent to a peer that advertised the
    /// hosting protocol's `stream_class` feature.
    Delivery {
        /// The subscription whose class changes.
        sid: u64,
        /// The new floor.
        #[serde(with = "class")]
        class: DataClientSinkDelivery,
    },
    /// Stop exactly the stream `sid` names. Unknown ids are a no-op. No reply.
    Unsubscribe {
        /// The subscription to stop.
        sid: u64,
    },
    /// Raise the stop flags of every client of this session and RETURN AT ONCE — phase one of the
    /// two-phase teardown (`DataClient::begin_shutdown`). The session stays usable afterwards, exactly
    /// as an in-process client does: the datahub's broker may subscribe again once its drain ends.
    BeginShutdown,
    /// Stop everything and close (`DataClient::shutdown`). The daemon answers
    /// [`StreamDown::Bye`]`(ClientClosed)` and closes the socket.
    Close,
    /// Liveness probe; the daemon answers with a [`StreamDown::Heartbeat`] at once.
    Ping,
    /// Send this session the venue's FUNDING frames ([`StreamDown::Funding`]). Sent once, right after the
    /// open and before any `Subscribe`, and only to a peer whose hosting protocol advertised the funding
    /// feature ([`crate::opener::StreamConnection::funding`]): a session that never sends it is sent no funding
    /// frame, which is what keeps a subscriber that cannot decode one whole (decision 0112). No reply.
    Funding,
    /// Send this session a series' missed closes as ONE fill ([`StreamDown::BarFill`]). Sent once, right after the
    /// open and before any `Subscribe`, and only to a peer whose hosting protocol advertised the fill feature
    /// ([`crate::opener::StreamConnection::bar_fill`]): a session that never sends it is sent each bar of a fill as
    /// the plain [`StreamDown::BarClose`] it always read (decision 0112's rule). No reply.
    BarFill,
}

coded_enum!(StreamUp {
    Subscribe = 0,
    Delivery = 1,
    Unsubscribe = 2,
    BeginShutdown = 3,
    Close = 4,
    Ping = 5,
    Funding = 6,
    BarFill = 9,
});

/// Which `DataClient::subscribe_*` verb a [`StreamUp::Subscribe`] is. One variant per verb — the variant IS
/// the lane, so a conflated depth subscription can never be mistaken for the lossless book.
///
/// The symbol is the one name a subscription spells ONCE: every frame after it carries the key `k` its
/// [`StreamDown::SubscribeOk`] binds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum SubscriptionOperation {
    /// `subscribe_bars(symbol, interval)`.
    Bars {
        /// The venue's own symbol spelling.
        symbol: String,
        /// The bar interval, typed at the subscriber's door (`vike_data::DataClient::subscribe_bars` takes it so).
        #[serde(with = "interval")]
        interval: BarInterval,
    },
    /// `subscribe_quotes(symbol)`.
    Quotes {
        /// The venue's own symbol spelling.
        symbol: String,
    },
    /// `subscribe_trades(symbol)`.
    Trades {
        /// The venue's own symbol spelling.
        symbol: String,
    },
    /// `subscribe_book(symbol)` — the LOSSLESS L2 lane.
    Book {
        /// The venue's own symbol spelling.
        symbol: String,
    },
    /// `subscribe_depth(symbol)` — the CONFLATING L2 lane.
    Depth {
        /// The venue's own symbol spelling.
        symbol: String,
    },
    /// The CEX tick PUMP (`spawn_*_market_data`): one subscription that carries a symbol's `quote`,
    /// `trade` and `book` frames at the pump's own granularity, its book on the symbol's ONE price grid at the
    /// sender (the gatewayhub's grid cell, G4-b). It is not a `DataClient` verb (`vike_data::DataClient` has a lane
    /// per label and no tick verb, and is a measured crate, so it is not edited): the tube's client answers it with
    /// the inherent [`crate::market::DataClientStream::subscribe_ticks`] and a sender hosts the pump behind it. Its
    /// link-health word is the [`StreamWordWire::Link`] `"ticks"` word, not a lane label.
    ///
    /// The subscriber names no grid: the frame of a peer from before G4-b also carried a `tick_size`, which reads
    /// back as an unknown field and is ignored (the gatewayhub's protocol 6 refuses such a peer at its handshake).
    Ticks {
        /// The venue's own symbol spelling.
        symbol: String,
    },
}

coded_enum!(SubscriptionOperation { Bars = 0, Quotes = 1, Trades = 2, Book = 3, Depth = 4, Ticks = 5 });

impl SubscriptionOperation {
    /// The venue's own symbol spelling this subscription names.
    pub fn symbol(&self) -> &str {
        match self {
            SubscriptionOperation::Bars { symbol, .. }
            | SubscriptionOperation::Quotes { symbol }
            | SubscriptionOperation::Trades { symbol }
            | SubscriptionOperation::Book { symbol }
            | SubscriptionOperation::Depth { symbol }
            | SubscriptionOperation::Ticks { symbol, .. } => symbol,
        }
    }

    /// The `stream` a status disclosure for this subscription carries: the interval for a bar
    /// lane, the [`StreamLabel`] for a tick lane, the pump's link word for
    /// [`SubscriptionOperation::Ticks`]. Exhaustive.
    pub fn stream(&self) -> StreamWordWire {
        match self {
            SubscriptionOperation::Bars { interval, .. } => StreamWordWire::Bar(*interval),
            SubscriptionOperation::Quotes { .. } => StreamWordWire::Lane(StreamLabel::Quotes),
            SubscriptionOperation::Trades { .. } => StreamWordWire::Lane(StreamLabel::Trades),
            SubscriptionOperation::Book { .. } => StreamWordWire::Lane(StreamLabel::Book),
            SubscriptionOperation::Depth { .. } => StreamWordWire::Lane(StreamLabel::Depth),
            SubscriptionOperation::Ticks { .. } => StreamWordWire::Link,
        }
    }

    /// The tick lane this subscription is on, `None` for a bar lane (a bar lane's words are
    /// intervals, and its class is the verbs' own: only a tick lane has a floor to raise) and for the
    /// pump, whose frames are quotes, trades and books at the verbs' own classes.
    pub fn lane(&self) -> Option<StreamLabel> {
        match self.stream() {
            StreamWordWire::Lane(lane) => Some(lane),
            _ => None,
        }
    }

    /// Why a hub refuses this subscription's symbol before anything is asked, or `None`: a blank value, one over
    /// the HOST's `max_bytes` (each hosting protocol's own ceiling), or a control character. The ONE rule of the
    /// hubs; a client's framing limit is its own. (A bar interval is typed: the frame cannot carry a bad one.)
    pub fn refuse_spelling(&self, max_bytes: usize) -> Option<String> {
        let symbol = self.symbol();
        if symbol.trim().is_empty() {
            return Some("the symbol is blank".to_string());
        }
        if symbol.len() > max_bytes {
            return Some(format!(
                "the symbol is {} bytes, over the {max_bytes}-byte limit",
                symbol.len()
            ));
        }
        if symbol.chars().any(char::is_control) {
            return Some("the symbol carries a control character".to_string());
        }
        None
    }
}

/// Why one subscription was not started — the in-process `DataClientError` variants, with the daemon's
/// own reasons added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamSubscriptionErrorKind {
    /// `DataClientError::Unsupported`: the venue's client serves no such verb. The text is the
    /// client's own `&'static str`, forwarded verbatim; the CLIENT maps it back through
    /// [`crate::intern`] (the same canonical string, without a leak).
    Unsupported(String),
    /// `DataClientError::Subscribe`: the in-process call returned an error, text verbatim. Each carried refusal
    /// crosses as its text alone (`carried_text`), its id beside it in [`StreamDown::SubscribeError`]'s `refusal_id`.
    Subscribe(#[serde(with = "carried_text")] CarriedRefusal),
    /// The symbol is not one the daemon will carry (blank, over-long, a control byte). Text verbatim.
    SymbolRejected(String),
    /// A daemon budget or cap is full: transient, the caller's retry cadence is the remedy.
    Budget {
        /// Which budget or cap.
        scope: StreamBudgetScope,
        /// How many are held.
        held: u32,
        /// The cap.
        cap: u32,
    },
    /// The session is draining after a [`StreamUp::BeginShutdown`]: transient.
    Draining,
    /// `DataClientError::NotNow`: nothing was started and the caller's next pass may start it (a link that is
    /// down behind the daemon, a join still in progress). Text verbatim. Sent only to a subscriber that said it
    /// reads it (`vike_hub_protocol::features::FEATURE_REFUSAL_FRAME`); an older one is sent a `Subscribe` worded
    /// as it reads one (`crate::legacy`).
    NotNow(#[serde(with = "carried_text")] CarriedRefusal),
    /// `DataClientError::Cap`: a cap behind the daemon is full (a pump, session or stream cap) and only an
    /// operator mends it. Text verbatim; sent as [`StreamSubscriptionErrorKind::NotNow`] is.
    Cap(#[serde(with = "carried_text")] CarriedRefusal),
}

coded_enum!(StreamSubscriptionErrorKind {
    Unsupported = 0,
    Subscribe = 1,
    SymbolRejected = 2,
    Budget = 3,
    Draining = 4,
    NotNow = 5,
    Cap = 6,
});

/// Which budget a [`StreamSubscriptionErrorKind::Budget`] names: a closed set of the hosts' own budgets, so it
/// crosses as its code, and its words ([`StreamBudgetScope::word`]) are a person's, made where the refusal is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamBudgetScope {
    /// The symbols one session binds at once (`crate::sink::StreamSinkLimits::max_keys`).
    SymbolsPerSession,
    /// The key ids one session can number (a session that bound `u32::MAX` keys).
    KeyIdsPerSession,
    /// The subscriptions one session holds (each host's own cap).
    SubscriptionsPerSession,
    /// The keys the datahub's strategy lane holds across every session.
    StrategyKeys,
    /// The keys the datahub's strategy lane holds on one venue.
    StrategyKeysOnVenue,
}

coded_enum!(StreamBudgetScope {
    SymbolsPerSession = 0,
    KeyIdsPerSession = 1,
    SubscriptionsPerSession = 2,
    StrategyKeys = 3,
    StrategyKeysOnVenue = 4,
});

impl StreamBudgetScope {
    /// The budget's words, for the refusal a person reads.
    pub const fn word(self) -> &'static str {
        match self {
            StreamBudgetScope::SymbolsPerSession => "symbols per session",
            StreamBudgetScope::KeyIdsPerSession => "key ids per session",
            StreamBudgetScope::SubscriptionsPerSession => "subscriptions per session",
            StreamBudgetScope::StrategyKeys => "strategy keys",
            StreamBudgetScope::StrategyKeysOnVenue => "strategy keys on this venue",
        }
    }
}

impl StreamSubscriptionErrorKind {
    /// Whether retrying the SAME subscription can never help, so a client replaying it after a lost
    /// link may stop trying: the venue's client serves no such verb ([`StreamSubscriptionErrorKind::Unsupported`]) or
    /// the daemon will not carry the spelling ([`StreamSubscriptionErrorKind::SymbolRejected`]). Everything else is
    /// retried at the client's reconnect backoff: a venue start failure
    /// ([`StreamSubscriptionErrorKind::Subscribe`]: a refused thread, a venue that was briefly unreachable, a symbol
    /// the venue's list has not caught up with), a full budget ([`StreamSubscriptionErrorKind::Budget`]), a draining
    /// session ([`StreamSubscriptionErrorKind::Draining`]), a not-now ([`StreamSubscriptionErrorKind::NotNow`]) and a
    /// cap ([`StreamSubscriptionErrorKind::Cap`]: a place may free up, and a replay that waits for it costs one
    /// frame per backoff). EXHAUSTIVE: a new refusal must say which it is.
    pub fn is_permanent(&self) -> bool {
        match self {
            StreamSubscriptionErrorKind::Unsupported(_)
            | StreamSubscriptionErrorKind::SymbolRejected(_) => true,
            StreamSubscriptionErrorKind::Subscribe(_)
            | StreamSubscriptionErrorKind::Budget { .. }
            | StreamSubscriptionErrorKind::Draining
            | StreamSubscriptionErrorKind::NotNow(_)
            | StreamSubscriptionErrorKind::Cap(_) => false,
        }
    }

    /// The wire form of an in-process start failure — the daemon's half of
    /// [`StreamSubscriptionErrorKind::into_live_error`]. Each `DataClientError` keeps its CLASS (`NotNow` and `Cap`
    /// cross as themselves, so the datahub forwarding its gatewayhub's refusal to a tradehub keeps it) and its text
    /// verbatim; a variant this crate does not know (the enum is `#[non_exhaustive]`) crosses as a `Subscribe`
    /// carrying its `Display`, so a new variant is a message and never a dropped refusal.
    pub fn from_live_error(error: &DataClientError) -> Self {
        match error {
            DataClientError::Unsupported(reason) => {
                StreamSubscriptionErrorKind::Unsupported((*reason).to_string())
            }
            DataClientError::Subscribe(text) => {
                StreamSubscriptionErrorKind::Subscribe(text.clone())
            }
            DataClientError::NotNow(text) => StreamSubscriptionErrorKind::NotNow(text.clone()),
            DataClientError::Cap(text) => StreamSubscriptionErrorKind::Cap(text.clone()),
            other => StreamSubscriptionErrorKind::Subscribe(other.to_string().into()),
        }
    }

    /// The refusal a `Subscribe`, `NotNow` or `Cap` carries, `None` for the daemon's own kinds.
    #[must_use]
    pub fn refusal(&self) -> Option<&CarriedRefusal> {
        match self {
            StreamSubscriptionErrorKind::Subscribe(carried)
            | StreamSubscriptionErrorKind::NotNow(carried)
            | StreamSubscriptionErrorKind::Cap(carried) => Some(carried),
            StreamSubscriptionErrorKind::Unsupported(_)
            | StreamSubscriptionErrorKind::SymbolRejected(_)
            | StreamSubscriptionErrorKind::Budget { .. }
            | StreamSubscriptionErrorKind::Draining => None,
        }
    }

    /// The frame that refuses subscription `sid` with this kind, its carried refusal's id beside it.
    #[must_use]
    pub fn into_frame(self, sid: u64) -> StreamDown {
        let refusal_id = self.refusal().and_then(Declared::declared_id).map(str::to_owned);
        StreamDown::SubscribeError { sid, err: self, refusal_id }
    }

    /// This kind as a frame read it (its carried refusal's text alone), with the frame's `refusal_id` put back.
    #[must_use]
    pub fn with_refusal_id(self, refusal_id: Option<String>) -> Self {
        let Some(id) = refusal_id else { return self };
        let put =
            |carried: CarriedRefusal| CarriedRefusal::new(Some(id), carried.text().to_owned());
        match self {
            StreamSubscriptionErrorKind::Subscribe(carried) => {
                StreamSubscriptionErrorKind::Subscribe(put(carried))
            }
            StreamSubscriptionErrorKind::NotNow(carried) => {
                StreamSubscriptionErrorKind::NotNow(put(carried))
            }
            StreamSubscriptionErrorKind::Cap(carried) => {
                StreamSubscriptionErrorKind::Cap(put(carried))
            }
            other => other,
        }
    }

    /// The in-process error a daemon refusal is, its class kept and its text unchanged — the client's half. The
    /// `&'static str` of `Unsupported` comes from [`crate::intern`] (the canonical reasons without a leak, anything
    /// else leaked once into a bounded set); `SymbolRejected` is a `Subscribe` with the daemon's words; a full
    /// budget and a draining session are `NotNow`, worded under `peer`: the daemon that refused
    /// (`crate::opener::StreamOpener::peer`), since the datahub's strategy lane sends them too. A `Subscribe` from a
    /// daemon that predates the classes is classed by its words, in `crate::legacy` alone.
    pub fn into_live_error(self, peer: &str) -> DataClientError {
        match self {
            StreamSubscriptionErrorKind::Unsupported(text) => {
                DataClientError::Unsupported(crate::intern::unsupported_reason(&text))
            }
            StreamSubscriptionErrorKind::Subscribe(text) => crate::legacy::classed(text),
            StreamSubscriptionErrorKind::SymbolRejected(text) => {
                DataClientError::Subscribe(text.into())
            }
            StreamSubscriptionErrorKind::Budget { scope, held, cap } => DataClientError::NotNow(
                format!("{peer} budget: {} holds {held} of {cap}", scope.word()).into(),
            ),
            StreamSubscriptionErrorKind::Draining => DataClientError::NotNow(
                format!("{peer}: the session is draining after a begin_shutdown").into(),
            ),
            StreamSubscriptionErrorKind::NotNow(text) => DataClientError::NotNow(text),
            StreamSubscriptionErrorKind::Cap(text) => DataClientError::Cap(text),
        }
    }
}

/// A server frame on a `stream` socket, after the hosting protocol's open reply (the gatewayhub's
/// `Response::DataOpened`). See the module doc for the fourteen framed sink verbs, `k`, `seq` and the back-pressure rule.
///
/// ⚠ **`Seed`, `BarClose` (and `BarFill`, on its sequence), `Quote`, `Trade`, `Book` and `BookDelta` are LOSSLESS** ([`StreamGapVerb`]) — a
/// missed one is a hole downstream — and `Forming`, `Mark`, `BarCloseTick`, `Depth` and `Funding` are
/// CONFLATABLE (latest-wins by the sink's own contract) - except that a subscriber may raise `Depth` to
/// lossless ([`DataClientSinkDelivery`], told in frame order by [`StreamDown::Delivery`]), when its `seq` is
/// continuous and a loss is a [`StreamDown::Gap`] naming [`StreamGapVerb::Depth`]. `Status`, `Delay`,
/// `DataClientSinkDelivery`, `Gap`, `Heartbeat` and `Bye` ride a reserved control lane and are never evicted.
///
/// ⚠ **A tick's, a bar's and a funding row's symbol is left out where it is the key's own name** (`crate::keyed`): in
/// memory it is then `crate::keyed::key_name`, which the receiver's decode resolves to the name the key bound
/// (`crate::binary_ticks::decode_stream_down_bound`), and a different own name crosses as itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamDown {
    /// Reply to [`StreamUp::Subscribe`]: the stream started (the in-process `subscribe_*` returned) and
    /// frames for the symbol carry key `k`. Sent BEFORE any frame carrying that `k`. A second
    /// subscription on the same symbol MAY return the same `k`.
    SubscribeOk {
        /// The `sid` of the `Subscribe`.
        sid: u64,
        /// The session-assigned key id for the subscription's symbol.
        k: u32,
    },
    /// Reply to [`StreamUp::Subscribe`]: the stream did not start.
    SubscribeError {
        /// The `sid` of the `Subscribe`.
        sid: u64,
        /// Why.
        err: StreamSubscriptionErrorKind,
        /// The id of the refusal `err` carries (`fxcm.price.…`), `None` for free text and the daemon's own kinds: its
        /// catalog NUMBER in a msgpack body, its word in JSON (`vike_hub_protocol::catalog_id`). Written from `err`
        /// and put back into it by the reader ([`StreamSubscriptionErrorKind::with_refusal_id`]). Additive: skipped
        /// while empty, so a frame without one is the bytes it always was, and an older peer's frame reads `None`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "vike_hub_protocol::catalog_id::option"
        )]
        refusal_id: Option<String>,
    },
    /// Bind key `k` to `symbol` without a subscription: the escape for a feed that emits a symbol
    /// spelling it was not asked for. A `k` already bound to a different symbol is a protocol fault.
    Key {
        /// The key id.
        k: u32,
        /// The venue's own symbol spelling, crossing ONCE for the key.
        symbol: String,
    },
    /// `DataClientSink::seed_bars`. LOSSLESS.
    Seed {
        /// The key.
        k: u32,
        /// The `(k, Seed)` sequence number.
        sequence: u64,
        /// The bar interval.
        #[serde(with = "interval")]
        interval: BarInterval,
        /// The seed, ts-ascending.
        #[serde(with = "crate::keyed::bars")]
        bars: Vec<Bar>,
        /// A TRADE-COUNT seed's closes, index for index (`DataClientSink::seed_count_bars`); empty, and absent
        /// from the frame, for every time bar. A receiver that predates it ignores it and seeds the bars alone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        closes: Vec<i64>,
    },
    /// `DataClientSink::close_bar`. LOSSLESS. (Named apart from [`StreamUp::Close`], which stops the
    /// session.)
    BarClose {
        /// The key.
        k: u32,
        /// The `(k, BarClose)` sequence number.
        sequence: u64,
        /// The bar interval.
        #[serde(with = "interval")]
        interval: BarInterval,
        /// The closed bar.
        #[serde(with = "crate::keyed::BarKeyed")]
        bar: Bar,
        /// A TRADE-COUNT bar's close, its `n`th trade's time (`DataClientSink::close_count_bar`); `None`, and
        /// absent from the frame, for every time bar. A receiver that predates it ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        close_ms: Option<i64>,
    },
    /// `DataClientSink::fill_bars`: the closes of one series a reconnect missed. LOSSLESS, on the series' CLOSE
    /// sequence (one number for the whole fill), so it is ordered and holed with the closes around it. Over the
    /// frame ceiling a fill is sent as consecutive parts, never cut: every part carries the fill's `sequence` and
    /// each but the last says `more`; the receiver hands the parts on as one fill. Sent only on a session that
    /// asked for it ([`StreamUp::BarFill`]).
    BarFill {
        /// The key.
        k: u32,
        /// The `(k, BarClose)` sequence number the fill takes.
        sequence: u64,
        /// The bar interval.
        #[serde(with = "interval")]
        interval: BarInterval,
        /// This part's bars, oldest first.
        #[serde(with = "crate::keyed::bars")]
        bars: Vec<Bar>,
        /// Another part of this fill follows.
        more: bool,
    },
    /// `DataClientSink::forming_bar`. CONFLATABLE.
    Forming {
        /// The key.
        k: u32,
        /// The `(k, Forming)` sequence number (jumps are not a loss).
        sequence: u64,
        /// The bar interval.
        #[serde(with = "interval")]
        interval: BarInterval,
        /// The forming bar's latest snapshot.
        #[serde(with = "crate::keyed::BarKeyed")]
        bar: Bar,
    },
    /// `DataClientSink::mark_tick` — a venue-published mark/index price. CONFLATABLE.
    Mark {
        /// The key.
        k: u32,
        /// The `(k, Mark)` sequence number (jumps are not a loss).
        sequence: u64,
        /// The mark price.
        price: f64,
        /// The stamp, epoch-ms.
        timestamp: i64,
    },
    /// `DataClientSink::bar_close_tick` — a kline feed's candle-close snapshot. CONFLATABLE.
    BarCloseTick {
        /// The key.
        k: u32,
        /// The `(k, BarCloseTick)` sequence number (jumps are not a loss).
        sequence: u64,
        /// The candle-close price.
        price: f64,
        /// The stamp, epoch-ms.
        timestamp: i64,
    },
    /// `DataClientSink::l2_snapshot` — a depth snapshot. CONFLATABLE, unless the subscriber raised the
    /// lane ([`StreamDown::Delivery`]): then LOSSLESS like `Quote`.
    Depth {
        /// The key.
        k: u32,
        /// The `(k, Depth)` sequence number (jumps are not a loss while the lane is conflatable).
        sequence: u64,
        /// The feed's authoritative price grid; `0.0` means the feed did not know.
        tick_size: f64,
        /// Bids, best first, as the feed passed them.
        bids: Vec<L2BookLevel>,
        /// Asks, best first, as the feed passed them.
        asks: Vec<L2BookLevel>,
        /// The venue/receipt stamp, epoch-ms.
        timestamp: i64,
    },
    /// `DataClientSink::quote`. LOSSLESS.
    Quote {
        /// The key.
        k: u32,
        /// The `(k, Quote)` sequence number.
        sequence: u64,
        /// The tick, its `symbol` the key's own name or the feed's own spelling (`crate::keyed`).
        #[serde(with = "crate::keyed::QuoteKeyed")]
        quote: TickQuote,
    },
    /// `DataClientSink::trade`. LOSSLESS.
    Trade {
        /// The key.
        k: u32,
        /// The `(k, Trade)` sequence number.
        sequence: u64,
        /// The print, its `symbol` the key's own name or the feed's own spelling (`crate::keyed`).
        #[serde(with = "crate::keyed::TradeKeyed")]
        trade: TickTrade,
    },
    /// `DataClientSink::book` — the folded L2 state, whole. LOSSLESS. BOXED: the largest sink payload.
    Book {
        /// The key.
        k: u32,
        /// The `(k, Book)` sequence number.
        sequence: u64,
        /// The folded book.
        book: Box<L2Book>,
    },
    /// `DataClientSink::book_update` — a raw delta, snapshot anchor or status marker. LOSSLESS.
    BookDelta {
        /// The key.
        k: u32,
        /// The `(k, BookDelta)` sequence number.
        sequence: u64,
        /// The update, its kind as its code and its `symbol` the key's own name or the feed's own spelling.
        #[serde(with = "crate::keyed::book_update")]
        update: Box<L2BookUpdate>,
    },
    /// `DataClientSink::stream_status`. Control lane.
    Status {
        /// The key.
        k: u32,
        /// Which lane the transition is about.
        stream: StreamWordWire,
        /// The transition, verbatim.
        #[serde(with = "status")]
        status: StreamStatus,
    },
    /// `DataClientSink::data_delay`. Control lane.
    Delay {
        /// The key.
        k: u32,
        /// Which lane the label is about.
        stream: StreamWordWire,
        /// The label, verbatim.
        #[serde(with = "delay")]
        delay: StreamDelay,
    },
    /// `DataClientSink::funding` — the venue's public funding rate and next settlement. CONFLATABLE.
    /// Sent only on a session that asked for it ([`StreamUp::Funding`]).
    Funding {
        /// The key.
        k: u32,
        /// The `(k, Funding)` sequence number (jumps are not a loss).
        sequence: u64,
        /// The observation, its `symbol` the key's own name or the feed's own spelling (`crate::keyed`).
        #[serde(with = "crate::keyed::FundingKeyed")]
        funding: FundingRate,
    },
    /// **Frames were LOST and here is how many.** The daemon synthesizes it immediately BEFORE the
    /// next surviving frame of the key (structural ordering): an overflow drops the oldest frames of
    /// a lossless verb, counts them, and owes this marker. The client discloses it to the sink as a
    /// `GapStart` then `Live` on `stream`, **both stamped `from_timestamp_ms`** and never the client's
    /// clock: the recorder files a `GapStart` under its `at_timestamp_ms` and replay orders rows by
    /// `(ts, seq)`, so a marker stamped with the arrival time of a late frame would land AFTER the
    /// survivors it is supposed to precede. SEVERAL holes merge into one marker at the earliest frame
    /// any of them precedes.
    Gap {
        /// The key.
        k: u32,
        /// Which lossless verb's sequence has the hole.
        verb: StreamGapVerb,
        /// The lane the hole is in, so the disclosure names the right stream.
        stream: StreamWordWire,
        /// How many frames were lost.
        dropped: u64,
        /// The `seq` of the last frame delivered before the hole.
        from_sequence: u64,
        /// The `seq` of the first frame delivered after it.
        to_sequence: u64,
        /// **When the hole opens, epoch-ms, on the clock the frames themselves carry**: the stamp of the
        /// last frame delivered before the hole (a bar's `ts`, a quote's, a trade's, a book update's;
        /// the last bar of a seed). With nothing delivered before the hole it is the stamp of the first
        /// frame LOST, and for a verb whose payload carries no stamp (`book`, the folded state) it is
        /// the daemon's receive clock for the frame. Never later than the stamp of the first frame
        /// after the hole for a feed whose stamps do not run backwards.
        from_timestamp_ms: i64,
    },
    /// **The delivery class of lane `lane` of key `k` changed, from this frame on.** Queued in the
    /// control lane's emission order, so every data frame of the lane ahead of it was queued under the
    /// OLD class and every one behind it under `class`: the receiver restarts its `seq` check for the
    /// lane here (superseded frames before the marker are not a loss; a gap after it is). `class` is the
    /// lane's EFFECTIVE class (the verbs' own, or the subscriber's floor if stronger). Sent on every
    /// effective change a [`StreamUp::Subscribe`] `class` or a [`StreamUp::Delivery`] makes, never otherwise.
    Delivery {
        /// The key.
        k: u32,
        /// The lane whose class changed.
        #[serde(with = "lane")]
        lane: StreamLabel,
        /// The lane's class from here on.
        #[serde(with = "class")]
        class: DataClientSinkDelivery,
    },
    /// Written after the session's heartbeat period of silence, and in answer to [`StreamUp::Ping`],
    /// so a quiet stream proves the link is alive rather than merely silent.
    Heartbeat,
    /// The server is ending this stream, and why. The socket closes after it.
    Bye(StreamByeReason),
    /// **The datahub recorded a grid change of `venue`** (decision 0337): its kept list's rows of `symbols` (every
    /// symbol of the venue when empty: a whole write) moved at `stamp` (epoch ms), so a reader holding one of them
    /// reads it again now. Sent by the datahub's strategy lane alone, on every session of the venue, with no ask: the
    /// datahub's protocol version (12) pins both ends. Bound to no key; a gatewayhub never sends it.
    GridMoved {
        /// The venue whose kept list moved.
        #[serde(with = "vike_model::venues::venue_coded")]
        venue: vike_model::Venue,
        /// The symbols (the user names the kept rows store) whose rows moved; empty: every symbol of the venue.
        symbols: Vec<String>,
        /// When the datahub wrote it, epoch ms.
        stamp: i64,
    },
}

coded_enum!(StreamDown {
    SubscribeOk = 0,
    SubscribeError = 1,
    Key = 2,
    Seed = 3,
    BarClose = 4,
    Forming = 5,
    Mark = 6,
    BarCloseTick = 7,
    Depth = 8,
    Quote = 9,
    Trade = 10,
    Book = 11,
    BookDelta = 12,
    Status = 13,
    Delay = 14,
    Funding = 15,
    Gap = 16,
    Delivery = 17,
    Heartbeat = 18,
    Bye = 19,
    GridMoved = 20,
    BarFill = 21,
});

impl StreamDown {
    /// [`StreamDown::Seed`]'s code in the list above: the writer frames a seed from the queue's borrowed bars
    /// (`crate::writer`), as `StreamDown`'s own serde would (`wire_tests.rs` pins the two equal).
    pub(crate) const SEED_CODE: u32 = 3;
    /// [`StreamDown::Book`]'s code, for the writer's borrowed book the same way.
    pub(crate) const BOOK_CODE: u32 = 11;
}

/// Why the daemon is ending a stream or feed. Carried by [`StreamDown::Bye`] and
/// the gatewayhub's `OptionsFeedDown::Bye`, the last frame on that socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamByeReason {
    /// The subscriber accumulated more lapses than the daemon's budget inside its window: a client
    /// that cannot keep up is being lied to more slowly. The client reconnects and re-seeds.
    TooSlow {
        /// How many lapses were counted.
        lapses: u64,
    },
    /// The daemon is shutting down.
    ServerStopping,
    /// The session held nothing for long enough that keeping the socket bought nothing.
    SessionIdle,
    /// The reserved CONTROL lane overflowed: the subscriber could not absorb even the status frames
    /// its own keys produced.
    ControlLaneOverflow,
    /// The answer to [`StreamUp::Close`].
    ClientClosed,
}

coded_enum!(StreamByeReason {
    TooSlow = 0,
    ServerStopping = 1,
    SessionIdle = 2,
    ControlLaneOverflow = 3,
    ClientClosed = 4,
});

/// The lossless verbs, the ones a [`StreamDown::Gap`] can name and whose `seq` must be continuous.
/// Exhaustive over the sink: a new lossless verb fails to compile in `market.rs` until decided.
///
/// [`StreamGapVerb::Depth`] is lossless only on a lane a subscriber raised ([`DataClientSinkDelivery`]); on any other
/// it is a conflatable verb and a `Gap` never names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamGapVerb {
    /// `seed_bars`.
    Seed,
    /// `close_bar`.
    BarClose,
    /// `quote`.
    Quote,
    /// `trade`.
    Trade,
    /// `book`.
    Book,
    /// `book_update`.
    BookDelta,
    /// `l2_snapshot` - on a depth lane whose subscriber raised it to lossless (decision 0167, the delivery
    /// class): a recorder's `kind=depth` tape owes a marker for a snapshot it lost, which latest-wins
    /// would not give it.
    Depth,
}

coded_enum!(StreamGapVerb {
    Seed = 0,
    BarClose = 1,
    Quote = 2,
    Trade = 3,
    Book = 4,
    BookDelta = 5,
    Depth = 6,
});

/// A `stream` word on the wire — what a status or delay disclosure's `stream` argument is.
///
/// `DataClientSink::stream_status` takes a [`StreamWord`]; the wire carries it in this shape, one variant per
/// [`StreamWord`] arm and the conversion total both ways (`From`): [`StreamWordWire::Bar`] for a bar interval (its
/// code on a binary body), [`StreamWordWire::Lane`] for a tick label, [`StreamWordWire::Link`] for the CEX pump's
/// link word and one variant per reserved word. The sender converts at its door and the receiver back at its own,
/// so no word is parsed per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamWordWire {
    /// A bar interval (`"1m"`).
    Bar(#[serde(with = "interval")] BarInterval),
    /// A tick-lane label. Its readable tag is [`StreamLabel`]'s own serde tag, the variant name, never the sink
    /// word ([`StreamLabel::word`]).
    Lane(#[serde(with = "lane")] StreamLabel),
    /// The CEX tick pump's link-health word ([`StreamWord::TickLink`]).
    Link,
    /// The recorder's quote-tape hole ([`StreamWord::TapeHole`]).
    TapeHole,
    /// The strategy lane's link word ([`StreamWord::StrategyLink`]).
    StrategyLink,
    /// The trade link's word ([`StreamWord::TradeLink`]).
    TradeLink,
}

coded_enum!(StreamWordWire {
    Bar = 0,
    Lane = 1,
    Link = 2,
    TapeHole = 3,
    StrategyLink = 4,
    TradeLink = 5,
});

impl From<StreamWord> for StreamWordWire {
    /// The wire form of the `stream` a feed passed to the sink. Total.
    fn from(word: StreamWord) -> Self {
        match word {
            StreamWord::Lane(lane) => StreamWordWire::Lane(lane),
            StreamWord::Bars(interval) => StreamWordWire::Bar(interval),
            StreamWord::TickLink => StreamWordWire::Link,
            StreamWord::TapeHole => StreamWordWire::TapeHole,
            StreamWord::StrategyLink => StreamWordWire::StrategyLink,
            StreamWord::TradeLink => StreamWordWire::TradeLink,
        }
    }
}

impl From<StreamWordWire> for StreamWord {
    /// The sink's word a wire word stands for. Total: the receiver reads no text.
    fn from(word: StreamWordWire) -> Self {
        match word {
            StreamWordWire::Lane(lane) => StreamWord::Lane(lane),
            StreamWordWire::Bar(interval) => StreamWord::Bars(interval),
            StreamWordWire::Link => StreamWord::TickLink,
            StreamWordWire::TapeHole => StreamWord::TapeHole,
            StreamWordWire::StrategyLink => StreamWord::StrategyLink,
            StreamWordWire::TradeLink => StreamWord::TradeLink,
        }
    }
}

impl fmt::Display for StreamWordWire {
    /// The word ([`StreamWord`]'s `Display`), for a log line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&StreamWord::from(*self), f)
    }
}

/// [`StreamStatus`] on this wire: the same JSON as its own serde, and its variant's code on a binary body. A twin,
/// because `StreamStatus` itself crosses other wires and the journal by name ([`status`] converts at the field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamStatusWire {
    /// [`StreamStatus::GapStart`].
    GapStart {
        /// When the gap opened (epoch-ms).
        at_timestamp_ms: i64,
    },
    /// [`StreamStatus::Live`].
    Live {
        /// The episode this recovery closes, if any.
        gap_started_timestamp_ms: Option<i64>,
    },
    /// [`StreamStatus::Stale`].
    Stale {
        /// The newest data stamp seen (epoch-ms).
        newest_data_timestamp_ms: i64,
        /// When the staleness was judged (epoch-ms).
        now_ms: i64,
    },
}

coded_enum!(StreamStatusWire { GapStart = 0, Live = 1, Stale = 2 });

/// [`StreamDelay`] on this wire, as [`StreamStatusWire`] is [`StreamStatus`]'s ([`delay`] converts at the field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum StreamDelayWire {
    /// [`StreamDelay::RealTime`].
    RealTime,
    /// [`StreamDelay::Delayed`].
    Delayed {
        /// The lag the venue stated, in milliseconds, when it states one.
        lag_ms: Option<u64>,
    },
    /// [`StreamDelay::Frozen`].
    Frozen,
}

coded_enum!(StreamDelayWire { RealTime = 0, Delayed = 1, Frozen = 2 });

/// A [`StreamStatus`] field through its twin [`StreamStatusWire`]. Exhaustive both ways.
pub(crate) mod status {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use vike_model::StreamStatus;

    use super::StreamStatusWire;

    pub fn serialize<S: Serializer>(status: &StreamStatus, s: S) -> Result<S::Ok, S::Error> {
        let wire = match *status {
            StreamStatus::GapStart { at_timestamp_ms } => {
                StreamStatusWire::GapStart { at_timestamp_ms }
            }
            StreamStatus::Live { gap_started_timestamp_ms } => {
                StreamStatusWire::Live { gap_started_timestamp_ms }
            }
            StreamStatus::Stale { newest_data_timestamp_ms, now_ms } => {
                StreamStatusWire::Stale { newest_data_timestamp_ms, now_ms }
            }
        };
        Serialize::serialize(&wire, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<StreamStatus, D::Error> {
        Ok(match <StreamStatusWire as Deserialize>::deserialize(d)? {
            StreamStatusWire::GapStart { at_timestamp_ms } => {
                StreamStatus::GapStart { at_timestamp_ms }
            }
            StreamStatusWire::Live { gap_started_timestamp_ms } => {
                StreamStatus::Live { gap_started_timestamp_ms }
            }
            StreamStatusWire::Stale { newest_data_timestamp_ms, now_ms } => {
                StreamStatus::Stale { newest_data_timestamp_ms, now_ms }
            }
        })
    }
}

/// A [`StreamDelay`] field through its twin [`StreamDelayWire`]. Exhaustive both ways.
pub(crate) mod delay {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use vike_model::StreamDelay;

    use super::StreamDelayWire;

    pub fn serialize<S: Serializer>(delay: &StreamDelay, s: S) -> Result<S::Ok, S::Error> {
        let wire = match *delay {
            StreamDelay::RealTime => StreamDelayWire::RealTime,
            StreamDelay::Delayed { lag_ms } => StreamDelayWire::Delayed { lag_ms },
            StreamDelay::Frozen => StreamDelayWire::Frozen,
        };
        Serialize::serialize(&wire, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<StreamDelay, D::Error> {
        Ok(match <StreamDelayWire as Deserialize>::deserialize(d)? {
            StreamDelayWire::RealTime => StreamDelay::RealTime,
            StreamDelayWire::Delayed { lag_ms } => StreamDelay::Delayed { lag_ms },
            StreamDelayWire::Frozen => StreamDelay::Frozen,
        })
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod wire_tests;
