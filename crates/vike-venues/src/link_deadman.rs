//! [`link_deadman_default`] — the per-venue table saying whether the CONNECTION-state dead-man
//! defaults ON at a venue, and, when it does not, the reason an operator is told at mount. No
//! Python twin; a Rust-native operational safeguard (M13).
//!
//! ## What the switch this table gates observes
//!
//! `vike_execution::link_deadman::DeadManLinkConfig` watches the per-`(venue, symbol)` `FeedStatus` transitions the
//! bridges disclose: a [`vike_model::FeedStatus::Disconnected`] starts a grace window, a `Live` for the
//! same key clears it, and a link still down when the grace expires cancels that VENUE's orders that
//! can open, keeping every order that only reduces (decision 0343), and, by default, engages HALT. [`vike_model::FeedStatus::Stale`] is deliberately excluded —
//! silence is the thing this switch exists NOT to react to.
//!
//! **That exclusion is the whole point, and it is a re-ruling rather than a preference.** The
//! silence-observing dead-man (`vike_config::Policy::deadman_timeout_ms`, whose doc carries the
//! three halts it bought) shipped one morning as default-ON and was made opt-in the same day: it counts
//! ingest, so a market that merely CLOSED reads exactly like a dead socket, and an FX or equity
//! mount halted itself at every session close. `docs/decisions/0038-the-dead-man-observes-the-
//! connection-not-silence.md` is the record.
//!
//! ## Why a per-venue table exists at all
//!
//! Because "does this venue's bridge report the link DOWN when its market merely closed" is a
//! per-adapter fact with three different answers on today's roster, and getting it wrong in the
//! permissive direction reproduces the exact defect the re-ruling fixed. Each row was read from
//! the emitter it cites, and there are TWO shapes of emitter: the call site that hands
//! `vike_model::StreamStatus::GapStart` to a `DataClientSink` (which `vike_tradehub_core::CoreLaneSink`'s
//! `stream_status` projects onto `FeedStatus::Disconnected`), and — on the HFT tick-track pumps,
//! which own no sink at all — the call site that pushes a `FeedStatus` straight onto
//! `vike_execution::TickSender` (`StreamStatus::feed_status` is that
//! map). Both land on the same `Ingest::StreamStatus` arm and the switch cannot tell them apart;
//! what they change is WHICH SUBSCRIPTION carries the disclosure, which is what a row's `scope`
//! has to say.
//!
//! ⚠ **The measurement that shaped this table: most roster venues emit NO disconnect at all.** Of
//! the fourteen roster venues, four disclose one (binance/aster/bybit/okx, from their BOOK sockets
//! and nowhere else), hyperliquid and deribit do through the one market-data engine's health voice
//! (decision 0333), two more do (ig, oanda) and are session-bounded, polymarket does, and the
//! remaining five disclose nothing this switch can act on from their own sockets (ibkr's price
//! supervisor aside).
//!
//! ## Market hours (decision 0336)
//!
//! A [`LinkDeadMan::SessionBounded`] row is ARMED WHILE ITS MARKET IS OPEN: the latch sleeps while
//! the market is closed and for [`LINK_DEADMAN_REOPEN_GRACE`] after the open, and a link that drops
//! then is remembered down, neither tripped nor forgotten. The clock is [`crate::session::session_for`]
//! and the symbol's own calendar (`vike_execution::link_deadman::DeadManLinkClock`); no calendar is copied into a row.
//! Every FX and equities venue is such a row: oanda and ig, whose own sockets disclose a disconnect,
//! and ctrader, fxcm, dukascopy, alpaca and ibkr, for which the two hub links speak.
//!
//! `git grep -n 'stream_status(' crates/bridges` is the census, and it sees BOTH emitter shapes —
//! the sink-side `DataClientSink::stream_status` and the tick-lane `TickSender::stream_status` — so
//! it is still one command. ⚠ What CHANGED on 2026-09-06 is not the census but the tree: the four
//! CEX tick pumps had no emitter of either shape, so this table read "only from their DEPTH lane"
//! and was right, while `vike-tradehub` subscribed the tick pump and nothing else. Those pumps now
//! disclose (`crates/vike-bridge-core/src/depth.rs`'s `disclose_link`, one copy for the binance
//! family, bybit and okx), which is what makes an armed row on those four venues reach that daemon at all.
//!
//! ## Row ownership
//!
//! The rows live here, in `vike-model`, for the reason every other per-venue table does
//! ([`crate::venue_caps`]'s module doc argues it once): this is the bottom crate every consumer
//! already depends on, and the consumer here is a composition root (`vike-tradehub`'s live mount)
//! that must not grow a bridge dependency to ask the question. Completeness is enforced over
//! [`vike_model::VENUES`], so a new bridge crate reddens this table until its row is written.

use std::time::Duration;

use vike_model::{StreamWord, Venue};

/// **How long a [`LinkDeadMan::SessionBounded`] key stays asleep after its market OPENS** (decision 0336):
/// a link that drops in it is remembered, a `Live` forgets it, and one still down at the end gets a fresh
/// grace window. Five minutes, because every FX venue logs in at the open (the login is held all weekend,
/// [`crate::session::fx_login_closed_until`]), subscribes and re-seeds, and five minutes covers a login plus
/// one retry step; a link that never comes back trips at open + 5 min + the grace (+ at most one sweep).
/// One venue fact beside the table, not a `policy` row. Each venue's real open is read from the CI box before a
/// venue's own socket is armed on the clock; a slower one raises this number.
pub const LINK_DEADMAN_REOPEN_GRACE: Duration = Duration::from_secs(5 * 60);

/// Whether the connection-state dead-man defaults ON at a venue, and why not when it does not.
///
/// The three variants are three DIFFERENT answers, not two dispositions and a rounding:
/// [`Self::Armed`] arms around the clock, [`Self::SessionBounded`] while the market is open, and
/// [`Self::Inert`] only where the arming fold hears a hub link for it; each is told to the operator at
/// mount so "this venue has no automatic link stop" is a line in the log rather than a discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDeadMan {
    /// **Defaults ON.** The venue trades continuously (no session close to mistake for an outage)
    /// AND its bridge discloses a disconnect. `emitter` cites the call site that emits
    /// `StreamStatus::GapStart`, and `scope` says which SUBSCRIPTION carries it — a venue whose
    /// only emitter is one lane can only trip while that lane is subscribed, and that is a
    /// property an operator has to be able to read off the row.
    Armed { emitter: &'static str, scope: &'static str },
    /// **Armed WHILE ITS MARKET IS OPEN** (decision 0336): the venue's market has SESSIONS, and a
    /// close is not distinguishable from an outage at this seam, so the latch sleeps while the market
    /// is closed and for [`LINK_DEADMAN_REOPEN_GRACE`] after the open (the module doc's "Market
    /// hours"). `why` says what discloses for the venue and when its market closes.
    SessionBounded { why: &'static str },
    /// **Defaults OFF, and could not trip if it were on** — a DECLARED RESIDUAL. Nothing in this
    /// venue's bridge hands a `GapStart` to the sink, so the switch would never see a link die
    /// there. `why` states what the venue discloses instead.
    ///
    /// ⚠ Off rather than on: a row that armed an inert venue would silently become a REAL armed
    /// switch the day that venue grew an emitter, with nobody re-reading the session question.
    Inert { why: &'static str },
}

impl LinkDeadMan {
    /// Whether the link dead-man arms for this venue AROUND THE CLOCK when the policy grace is on.
    #[must_use]
    pub const fn is_on(self) -> bool {
        matches!(self, LinkDeadMan::Armed { .. })
    }

    /// Whether the link dead-man arms for this venue while its market is open
    /// ([`Self::SessionBounded`], decision 0336): the venues the latch's market clock is told about.
    #[must_use]
    pub const fn obeys_market_hours(self) -> bool {
        matches!(self, LinkDeadMan::SessionBounded { .. })
    }

    /// The one-line reason a venue is NOT armed around the clock, for the mount-time report. `None`
    /// for [`Self::Armed`] — an armed venue's line names its emitter instead.
    #[must_use]
    pub const fn off_reason(self) -> Option<&'static str> {
        match self {
            LinkDeadMan::Armed { .. } => None,
            LinkDeadMan::SessionBounded { why } | LinkDeadMan::Inert { why } => Some(why),
        }
    }
}

/// WHO disclosed a link state: the three links a `Disconnected`/`Live` can describe once the
/// tradehub reaches the world through two hubs.
///
/// The connection-state dead-man keeps one window PER SOURCE per `(venue, symbol)`: a `Live` from one
/// source must never erase an outage another source disclosed (a strat-lane `Live` is no evidence the
/// venue's book socket came back, and a venue `Live` is none for the trade link).
/// [`DeadManLinkSource::of`] is the ONE place that derives the source from the stream word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeadManLinkSource {
    /// A venue's own socket, disclosed by its bridge: every stream word that is not reserved below
    /// (`"quotes"`, `"trades"`, `"book"`, `"depth"`, a bar interval, `"ticks"`, ...).
    Venue,
    /// The account's trade link to its venue gateway ([`StreamWord::TradeLink`], `gateway-trade`).
    TradeLink,
    /// The strategy-lane feed's link to the datahub ([`StreamWord::StrategyLink`]).
    StrategyLink,
}

impl DeadManLinkSource {
    /// The source a `StreamStatusUpdate::stream` word names: the two RESERVED hub-link words name their
    /// links, every other word is [`Self::Venue`]. ⚠ **LOAD-BEARING for the safety latch**: dispatch ROUTES a
    /// status by `(venue, symbol)` alone, but the core's connection-state dead-man keys its window by this
    /// source, so a producer, a relay or a coalescer that rewrites the word changes which window a `Live`
    /// closes. Exhaustive: a word `StreamWord` grows is classified here, where a `_ =>` would file it under the
    /// venue in silence.
    #[must_use]
    pub fn of(stream: StreamWord) -> DeadManLinkSource {
        match stream {
            StreamWord::TradeLink => DeadManLinkSource::TradeLink,
            StreamWord::StrategyLink => DeadManLinkSource::StrategyLink,
            StreamWord::Lane(_)
            | StreamWord::Bars(_)
            | StreamWord::TapeHole
            | StreamWord::TickLink => DeadManLinkSource::Venue,
        }
    }
}

/// The BOOK-lane caveat binance/aster/bybit/okx share: their kline, mark and trade lanes ride
/// `vike_bridge_core::websocket_session::market`, which discloses no link state at all, so the disclosure comes
/// from one of the venue's two BOOK-bearing sockets and from nowhere else. Both read the venue's
/// own L2 from the same public host — two depths of one book on binance/aster (`@depth@100ms` vs
/// `@depth20@100ms`), bybit (`orderbook.200` vs `orderbook.50`) and okx (`books` vs
/// `books5`) — so they are two sockets onto one venue-side signal, not two different signals.
///
/// ⚠ **Which of the two a mount gets is the mount's business, and both are real.** The DOM feed
/// (`subscribe_depth`, through a `DataClientSink`) is what the datahub's market-data hub subscribes
/// for the desktop's ladders (the Trade window's now; `vike-app` subscribed it itself until
/// 2026-09-09); the HFT tick pump
/// (`spawn_*_market_data`, straight onto `vike_execution::TickSender`) is what `vike-tradehub`'s
/// `StrategyLanePlan::Cex` arm subscribes. Until 2026-09-06 only the first disclosed, and the daemon's own
/// fold therefore refused to arm these four venues on every default build — the reach gap decision
/// `0038` recorded and named two ways to close. An ARMED row here is still a statement about the
/// ADAPTER, never a promise about a mount: the mount's own reading is
/// `crates/vike-tradehub/src/venue_arming/deadman.rs`'s `adapter_link_disclosure`, and a mount that
/// subscribes NEITHER book lane still arms nothing.
const CEX_BOOK_LANES: &str = "the venue's two BOOK-bearing sockets and nothing else — the DOM depth feed (subscribe_depth, \
     through a DataClientSink) and the HFT quote/trade/book tick pump (spawn_*_market_data, straight \
     onto the core tick lane). The kline/mark/trade lanes on the shared market_pump disclose no \
     link state at all, so a mount that subscribes neither book lane can never trip this \
     (vike-tradehub's live mount subscribes the tick pump; vike-app subscribes the DOM feed)";

/// Does the connection-state dead-man default ON at `venue`? One NAMED row per [`vike_model::VENUES`]
/// entry, even where the answer equals the fallback — the named row is the declaration that the
/// venue was CLASSIFIED, not forgotten (the per-venue capability-table contract in
/// [`vike_model::venues`]' module doc).
///
/// ⚠ **This answers a question about the ADAPTER, not about a MOUNT.** [`LinkDeadMan::Armed`] means
/// "this venue's feed reports a dead link and has no session close to confuse it with"; it does not
/// mean the mount in front of you subscribed the lane that reports it, nor that the operator left
/// the grace on. `vike_tradehub`'s `link_deadman_config_from_policy` folds this table together with
/// the policy grace and the venues actually mounted, and reports the result per venue — the same
/// adapter-vs-mount split [`vike_model::orders::halt_admit`]'s two functions keep apart, for the same reason.
#[must_use]
pub fn link_deadman_default(venue: Venue) -> LinkDeadMan {
    match venue {
        // ── 24/7 venues that disclose a disconnect ───────────────────────────────────────────
        // TWO emitters each, both read, both on a BOOK socket (see `CEX_BOOK_LANES`):
        // the market-data engine's two book streams of the symbol, the DOM's deep one whose health its DOM lane hands
        // the lane's sink as `StreamStatus::GapStart` (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s
        // `DataClientBusLane`) and the pump's shallow one (`DataClientBusStream::ShallowBook`) whose health its tick
        // pump discloses as its link state onto the core tick lane (`DataClientBusTicks`, held by `hold_ticks`). Aster
        // holds the SAME family streams on its own engine, so one pair of citations covers both rows. Crypto perps/spot trade continuously — there is no close to
        // mistake.
        Venue::Binance | Venue::Aster => LinkDeadMan::Armed {
            emitter: "crates/vike-bridge-core/src/data_client/bus/client.rs's DataClientBusLane on the \
                      family's @depth@100ms stream (the DOM lane) and crates/vike-bridge-core/src/data_client/bus/client.rs's \
                      hold_ticks on its @depth20@100ms stream (the tick pump), on the one market-data engine",
            scope: CEX_BOOK_LANES,
        },
        // Bybit and okx are on the same engine with TWO book streams of a symbol: the DOM's deep one and the pump's
        // shallow one (`DataClientBusStream::ShallowBook`), each disclosing its own health the same two ways.
        Venue::Bybit => LinkDeadMan::Armed {
            emitter: "crates/vike-bridge-core/src/data_client/bus/client.rs's DataClientBusLane on \
                      bybit's orderbook.200 stream (the DOM lane) and \
                      crates/vike-bridge-core/src/data_client/bus/client.rs's hold_ticks on its \
                      orderbook.50 stream (the tick pump), on the one market-data engine",
            scope: CEX_BOOK_LANES,
        },
        Venue::Okx => LinkDeadMan::Armed {
            emitter: "crates/vike-bridge-core/src/data_client/bus/client.rs's DataClientBusLane on \
                      okx's books stream (the DOM lane) and \
                      crates/vike-bridge-core/src/data_client/bus/client.rs's hold_ticks on its \
                      books5 stream (the tick pump), on the one market-data engine",
            scope: CEX_BOOK_LANES,
        },
        // The one venue whose PRIMARY feed discloses it: every seated token's slot opens its own
        // transport gap on a session fault, and the CLOB runs continuously — no session close to
        // mistake for one.
        //
        // ⚠ The obvious objection is the venue's SCHEDULED CLOB MAINTENANCE, and it was checked
        // against a measured incident (2026-08-26, an upstream window booked for one hour that ran
        // three and a half) rather than reasoned about: through that window the recorder's sockets
        // stayed ESTABLISHED on ~50-90 bytes per 20 s of KEEPALIVES, and the disclosure was
        // `status='stale'` at ~20x the normal rate — never a gap. That is what the code has to
        // say: `market_pump`'s idle watchdog measures `since_last_frame`, which a keepalive
        // resets, so it cannot trip at 30 s; the driver then runs `on_alive_tick`, whose
        // `check_freshness` discloses `StreamStatus::Stale`. So a maintenance window reaches this
        // switch as `Stale`, which is inert — the switch stays quiet through one, and that is the
        // argument FOR arming rather than a residual against it.
        //
        // ⚠ The venue's ANALOGUE OF A SESSION CLOSE is a market RESOLVING, which is the class of
        // question this whole table exists to answer, so it is answered rather than left implied
        // by "the CLOB runs continuously". `crates/bridges/polymarket/src/feed/mod.rs` carries
        // no resolution handling at all: a resolved token simply stops printing behind a
        // connection that its other tokens keep busy and that the client's own PING holds open
        // regardless, so the disclosure is the engine's freshness check — `Stale`, which is
        // inert here — and never a gap. Read from the feed rather than assumed, and UNOBSERVED,
        // which is what the flip-condition in `scope` is for.
        Venue::Polymarket => LinkDeadMan::Armed {
            emitter: "crates/bridges/polymarket/src/feed/mod.rs's PolymarketBus, whose streams' drops the one \
                      market-data engine says (crates/vike-bridge-core/src/data_client/bus/engine.rs's closed)",
            scope: "every held token's book, quote and trade stream — the venue's primary feed, not a \
                    side lane. A scheduled CLOB maintenance is disclosed as Stale (the socket \
                    stays up on keepalives, so the engine's freshness check fires and the idle \
                    watchdog does not), so it cannot trip this; a token that RESOLVES reads the \
                    same way (no resolution handling in the feed, and its connection stays up), \
                    which is unobserved — a resolution seen to disclose a DISCONNECT would move \
                    this row to SessionBounded",
        },
        // ── session-bounded venues: armed while the market is open (decision 0336) ───────────
        // Two whose own sockets disclose a disconnect, so a stream the venue ends at the close reads
        // exactly like a dead link.
        Venue::Oanda => LinkDeadMan::SessionBounded {
            why: "FX has a weekend close (the FX week, crates/bridges/oanda/src/feed/mod.rs's module \
                  doc) and this venue's quote streams emit GapStart whenever their pricing stream's \
                  session ends or an open fails at the transport (the one market-data engine's health \
                  voice over crates/bridges/oanda/src/feed/tick.rs's pricing_dial; an open OANDA \
                  refuses with a 4xx is Stale, never a gap: crates/bridges/oanda/src/feed/mod.rs's \
                  answered_says), so a pricing stream the venue ends at the close reads exactly like a \
                  dead link: armed while the FX week is open, asleep from the Friday 17:00 New York \
                  close to 5 min after the Sunday open. Whether OANDA ends a stream at the close is \
                  unobserved",
        },
        Venue::Ig => LinkDeadMan::SessionBounded {
            why: "a CFD venue with session hours whose market streams emit GapStart at a transport \
                  end of their one Lightstreamer session (the one market-data engine over \
                  crates/bridges/ig/src/feed/mod.rs's DataClientSpecIg): an END or LOOP frame, a \
                  dial, ack or idle failure, a CONERR ending a session that was live, and a quote \
                  stream gone quiet while its market flag says open, which it subscribes again. A \
                  stream IG refused (its subscribe, a session or a login IG answered) or \
                  acknowledged and left silent is Stale, never a gap (refused_says): a mistyped epic \
                  cannot trip it. So a session IG ends at the close reads exactly like a dead link: \
                  armed while the FX week is open. An index \
                  or commodity CFD's own daily break is in no table, so a stream IG ends in one \
                  and does not return within the grace trips; whether IG holds one session across \
                  a weekend close is unobserved",
        },
        // Five for which the two hub links speak (the tradehub's `DeadManLinkDisclosure::arms`; ibkr's price
        // supervisor and alpaca's quote streams on the one market-data engine disclose beside them); their markets
        // close all the same, and a hub link that drops at a close must not halt them over the weekend or the night.
        Venue::Alpaca => LinkDeadMan::SessionBounded {
            why: "an equities venue with a daily close beside 24/7 coins: the two hub links speak \
                  for it, and its quote streams on the one market-data engine \
                  (crates/bridges/alpaca/src/feed/client.rs) say a transport end of their route's \
                  connection as a GapStart (a 402, 406 or 409 the venue answered is Stale, never a \
                  gap), per SYMBOL: a US share is asleep outside the regular session (09:30-16:00 \
                  New York, weekdays) and for 5 min after its open, a coin is armed around the \
                  clock. The bridge sends no extended-hours order; one that does needs those hours \
                  here first",
        },
        Venue::Ibkr => LinkDeadMan::SessionBounded {
            why: "an equities/futures venue with a daily close whose price stream's supervisor \
                  discloses a GapStart on a dead data connection \
                  (crates/bridges/vike-ibkr/src/feed/price/mod.rs's DataClientBusVenueIbkr::supervise) \
                  beside the two hub links. Its kept rows state no region, so no ibkr symbol has \
                  known hours and every key stays ARMED around the clock (unknown hours never \
                  sleep): its nightly logoff (about 80-100 s) stays inside the 120 s grace only by \
                  that margin",
        },
        Venue::Ctrader => LinkDeadMan::SessionBounded {
            why: "an FX venue with a weekend close: its live trendbars/spots ride the shared \
                  protobuf session actor (crates/bridges/ctrader/src/feed/mod.rs), which calls \
                  DataClientSink::stream_status nowhere, so the two hub links speak for it, armed \
                  while the FX week is open (its session drops at the close and logs in again at \
                  the Sunday open)",
        },
        Venue::Fxcm => LinkDeadMan::SessionBounded {
            why: "an FX venue with a weekend close: its price lane polls the Offers table over the \
                  SDK's own session (crates/bridges/fxcm/src/feed.rs, a native session, \
                  venue_connection's FXCM market row) on no market pump, so no venue thread can \
                  disclose a link state and the two hub links speak for it, armed while the FX \
                  week is open (its session drops after the close and logs in again at the open)",
        },
        Venue::Dukascopy => LinkDeadMan::SessionBounded {
            why: "an FX venue with a weekend close: keyless .bi5 tick HISTORY plus the JForex exec \
                  sidecar, whose ticks reach the price lane over the sidecar's own session \
                  (crates/bridges/dukascopy/src/feed.rs, a native session, venue_connection's \
                  DUKASCOPY market row) on no market pump, so nothing discloses a link state and \
                  the two hub links speak for it, armed while the FX week is open",
        },
        // ── 24/7 venues on the one market-data engine (decision 0333) ────────────────────────
        // Their feeds call `stream_status` nowhere themselves: the ENGINE speaks for every stream it holds, and a
        // session lane hands that to the sink (a top-of-book stream's health on `quotes`, a book's on `book`). A
        // venue's refusal of a subscribe opens no gap (the engine journals it and keeps the connection), so a
        // mistyped name never trips the venue. Crypto perps trade continuously: there is no close to mistake.
        Venue::Hyperliquid => LinkDeadMan::Armed {
            emitter: "crates/vike-bridge-core/src/data_client/bus/engine.rs's DataClientBusEngine \
                      (its health voice: a connection that drops is one GapStart on every \
                      top-of-book and book stream it carries, a Live before the first frame after), \
                      said on the quotes lane by crates/vike-bridge-core/src/data_client/bus/client.rs's \
                      DataClientBusLane",
            scope: "the quote stream of every held coin, through the session lane onto the \
                    datahub's strategy lane: a mount's quotes and the control door's price-only \
                    quotes alike. The bars and trades lanes disclose nothing. A network upgrade or \
                    an outage that holds the socket down past the grace trips, which is intended",
        },
        Venue::Deribit => LinkDeadMan::Armed {
            emitter: "crates/vike-bridge-core/src/data_client/bus/engine.rs's DataClientBusEngine \
                      (its health voice: a connection that drops is one GapStart on every \
                      top-of-book and book stream it carries, a Live before the first frame after; a \
                      book that gaps behind a live socket is one GapStart of its own), said on the \
                      quotes and book lanes by crates/vike-bridge-core/src/data_client/bus/client.rs's \
                      DataClientBusLane",
            scope: "the quote and book streams of every held instrument, through the session lane \
                    onto the datahub's strategy lane: a mount's quotes and book, and the control \
                    door's price-only quotes. The bars and trades lanes disclose nothing. The \
                    venue's scheduled maintenance closes the socket, so a maintenance longer than \
                    the grace trips, which is intended: resting orders behind a closed venue are \
                    what the switch is for",
        },
        // vike:new-venue:row // TODO(new-venue: {venue}): does this venue's live feed hand a `StreamStatus::GapStart` to
        // vike:new-venue:row // the sink, and does its market ever CLOSE? No emitter and 24/7 ⇒ keep this Inert row and say so.
        // vike:new-venue:row // A session close (emitter or not) ⇒ SessionBounded with the close stated. An emitter + a 24/7
        // vike:new-venue:row // market ⇒ Armed, citing the emitter (>30 chars — `every_row_reason_is_an_argument`).
        // vike:new-venue:row Venue::{Venue} => LinkDeadMan::Inert {
        // vike:new-venue:row     why: "a fresh bridge discloses no StreamStatus::GapStart, so nothing can reach the link dead-man for it",
        // vike:new-venue:row },
        // An unknown venue string. Conservative in the only direction that cannot surprise anyone:
        // nothing is armed for a venue this table has never heard of.
        Venue::User | Venue::Sim => LinkDeadMan::Inert {
            why: "unknown venue — no disconnect disclosure is claimed for it, so nothing arms",
        },
    }
}

#[path = "link_deadman_tests.rs"]
#[cfg(test)]
mod link_deadman_tests;
