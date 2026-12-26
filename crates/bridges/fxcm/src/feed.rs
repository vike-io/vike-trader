//! FXCM's PRICE LANE (any-symbol, decision 0174): how a live two-sided quote of a pair the engine was not started on
//! reaches the control door, from a venue that has no market-data seam at all (`DataClientCapabilities::NONE`).
//!
//! # A POLL on the one market-data engine (decision 0333, step 7)
//!
//! The lane is a `Poll` row of the one engine (`vike_bridge_core::data_client::bus::engine`'s `DataClientBusEngine`
//! over [`FxcmPrices`], `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `FXCM_ROW`): the engine owns
//! everything that is no venue fact, once, as for every venue on it:
//!
//! * **the holders and the cap**: one stream per pair, however many hold it (the strategy lane and the recorder behind
//!   the datahub's one client, decision 0193); at most the row's sixteen pairs at once, the 17th refused by the
//!   engine's `bridge.market_data.symbols_full`, the same figure as one engine's `vike_execution::MAX_EXTRA_SYMBOLS`;
//! * **the cadence** (the row's `poll`): LAZY (nothing is asked until a pair is held, and the poll ends with the last
//!   holder), one request at a time, 2 s of quiet after each (end to start), 30 s while every held pair's market is
//!   closed (a weekend costs a request every half minute), a newly held pair ending that slow wait at 2 s after the last
//!   request: the lane's load on the shared session is a request every two seconds at most, whatever the number of
//!   pairs;
//! * **the failure**: a read that fails, or panics, ends the session and is asked again after the market lane's backoff
//!   (`vike_venues::venue_timings`' `FXCM`, a fixed 10 s), said once a minute in the engine's fault log. A poller that
//!   died is that reconnect: no `want` has to restart it.
//!
//! What stays here is the venue's: the handle ([`OffersSource`], the running RECONCILE session), the request
//! ([`FxcmPrices`]' poll: one `forex_connect_offers` refresh for the held pairs, which subscribes a pair FXCM holds as
//! not tradable first, `crate::account::reads::AccountReads::priced_offers`) and the reader ([`judge`] and the
//! frozen-quote backstop). The same rows state each pair's GRID: a poll that finds a pair's grid moved (or reads it
//! the first time) tells the gatewayhub's grid detector (`vike_bridge_core::grid_events`, decision 0337's instant
//! path), with no read of its own (`grid_moves`).
//!
//! # No second login, no new FFI
//!
//! FXCM sessions are scarce and the daemon already holds the account's RECONCILE session, logged in for read-only table
//! questions ([`crate::account::reads`]). The lane **polls the Offers table on that session** (the shim's optional read
//! the conversion rate already uses), so it opens nothing and adds no export to the shim. It never touches the EXEC
//! session: a price read can never delay an order.
//!
//! # The fail-closed rules (the reader's)
//!
//! * **ONE spelling.** The USER name (`USDJPY`, `USOIL.CFD`; decision 0290), the engine's own and the quote's key; the
//!   venue's row (`USD/JPY`, `USOil`) is the one whose user name it is (`crate::account::quote_rate`'s `row_for`).
//! * **A QUOTE IS JUDGED BY ITS OWN TIME** ([`judge`]): the row must be of a class the SDK names, subscribed for trading,
//!   its market open (`trading_status` `O`), both sides TRADABLE (`T`: indicative and unflagged sides are not), positive
//!   and uncrossed ([`crate::account::quote_rate::live_sides`]), and its age
//!   ([`crate::account::quote_rate::quote_age`], the row's own time against the session's server time) known, no more
//!   than [`vike_execution::DEFAULT_QUOTE_RATE_TTL_MS`] (120 s) and no more than
//!   [`vike_execution::QUOTE_RATE_FUTURE_SKEW_MS`] (5 s) ahead. The tick is stamped `asked - age`: the moment the engine
//!   ASKED, read before the request goes out, minus the quote's age, never newer than the quote. A closed market, a
//!   frozen quote, a row with no time and a missing symbol each give NO PRICE, never a stale price made fresh by the
//!   refresh that fetched it. Said once when a market closes (`info`, until it reopens) and, for anything else, at
//!   `warn` at most every ten minutes per pair.
//! * **A live quote is delivered at every poll**, never deduplicated (the consumer's own age bound counts from the
//!   venue's time, which the tradehub's tap reads from `ts`: `PriceTap::venue_clocked`). `ts` jitters by the request's
//!   latency from poll to poll for a quote that did not move, so "unchanged" cannot be told by `ts`.
//! * **A FROZEN QUOTE IS CAUGHT TWICE.** The age above rests on two UNMEASURED assumptions: that the row's `getTime()`
//!   is the time of its last price update, and that `getServerTime()` keeps ticking. The backstop needs neither: a
//!   pair whose bid AND ask are bit-identical at every poll for more than [`FROZEN_AFTER`] (120 s) while its market
//!   reads open is refused as frozen until either side moves. (A genuinely static quote of a thin pair is refused
//!   too: fail closed.)
//! * **No session, no price.** With reconciliation off, or the reconcile login failed, no session is registered: a
//!   pair is refused in words when it is held ([`FxcmPrices`]' `wire`), and nothing is assumed. A second login is
//!   never opened.
//! * **QUOTES ONLY, real-time and two-sided**: the engine's client asks no caps row for this price lane
//!   (`PRICE_LANE`) and refuses every other verb by the caps row; every quote emitted passed [`judge`], and its stream
//!   is labelled real-time once, ahead of its first quote ([`vike_model::StreamDelay::RealTime`]).
//! * It discloses NO link state: its streams' voice opens no gap, so a dead session, a refused read and a closed market
//!   all read as silence, and a refusal can never reach the link dead-man as a drop (decision 0336 point 7); the two
//!   hub links speak for the venue (the tradehub's `price_only_link_disclosure`; its `vike_venues::link_deadman_default`
//!   row is `SessionBounded`, armed while the FX week is open). What is said is said in this daemon's log.
//!
//! The session itself is SCRIPTED in every test (docs-shaped rows, `feed_tests.rs`): nothing here has met a
//! ForexConnect session.
//!
//! ⚠ **What this needs from the box**: a shim that exports `forex_connect_offers` (an older one is refused in words by the
//! read, once a minute), and an FXCM `demo` account running with reconciliation ON.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDialError, DataClientBusEngine, DataClientBusFrame,
    DataClientBusPollNext, DataClientBusPolled, DataClientBusStream, DataClientBusVenue,
    DataClientBusVoice, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec::{self, WebsocketSessionKnobs};
use vike_data::market_data_limits::MarketDataClass;
use vike_gatewayhub_client::market_data_limits::FXCM_ROW;
use vike_marketdata::{L2Book, TickQuote};
use vike_model::{StreamDelay, StreamLabel, StreamWord, SymbolProperties};
use vike_utility::errors::CarriedRefusal;
use vike_venues::session::MarketState;
use vike_venues::venue_timings::VenueTimingsReconnect;

use crate::account::quote_rate::{InstrumentType, Offer, live_sides, market_state, quote_age};
use crate::instrument::subscription::Status;
use crate::refusals::RefusalFxcmPrice;

/// Shared tracing target (the crate's other session-side modules log on `vike_fxcm`).
const TARGET: &str = "vike_fxcm";

/// The registry label of the account whose session is polled: the DEFAULT account's (`""`), the account the
/// gatewayhub's other credentialed streams log in as. A box whose only FXCM account is labelled prices nothing,
/// and a pair is refused so.
pub const PRICED_ACCOUNT: &str = "";

/// The one route of the lane: the default account's Offers table.
const OFFERS_ROUTE: &str = "offers";

/// How long a pair's bid and ask may stay bit-identical, at every poll, while its market reads open, before it is
/// refused as frozen. The quote's age ([`vike_execution::DEFAULT_QUOTE_RATE_TTL_MS`]) is the same figure.
pub const FROZEN_AFTER: Duration = Duration::from_secs(120);

/// How often a pair's lack of a price (anything but a closed market, which is said once per closing) is said at
/// `warn`.
const REFUSED_SAY_EVERY: Duration = Duration::from_secs(600);

/// One live quote the lane accepted: two-sided, uncrossed, from an open market, current by its own time.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceTick {
    /// Canonical symbol (`USDJPY`).
    pub symbol: String,
    /// The bid.
    pub bid: f64,
    /// The ask.
    pub ask: f64,
    /// The quote's own moment, epoch ms on this process's clock: when the venue was asked minus the row's age.
    pub timestamp: i64,
}

/// What the lane may ask of the running session: implemented over [`crate::account::reads`] in production, scripted in
/// the tests.
pub trait OffersSource: Send + Sync {
    /// Whether a session exists to ask, judged WITHOUT asking it.
    ///
    /// # Errors
    /// No reconcile session is running ([`RefusalFxcmPrice::NoSession`]).
    fn ready(&self) -> Result<(), RefusalFxcmPrice>;

    /// The CURRENT Offers table, parsed: one refresh through the session (bounded in the shim and by
    /// [`crate::account::reads::OFFERS_WAIT`]).
    ///
    /// # Errors
    /// The session is gone ([`RefusalFxcmPrice::NoSession`]); the installed shim exports no `forex_connect_offers`, or
    /// the refresh or the parse failed (the read's own refusal, [`RefusalFxcmPrice::Row`]).
    fn offers(&self) -> Result<Vec<Offer>, RefusalFxcmPrice>;

    /// [`Self::offers`], after the rows among `symbols` (user names) that FXCM holds as not tradable have been
    /// subscribed (once per symbol per session): the lane that is asked for a price makes the symbol tradable
    /// itself instead of reporting it "not subscribed". A source that cannot subscribe reads the table as it is.
    ///
    /// # Errors
    /// As [`Self::offers`].
    fn offers_for(&self, _symbols: &[String]) -> Result<Vec<Offer>, RefusalFxcmPrice> {
        self.offers()
    }
}

/// The default account's running reconcile session ([`PRICED_ACCOUNT`]).
struct OffersSourceSession;

impl OffersSource for OffersSourceSession {
    fn ready(&self) -> Result<(), RefusalFxcmPrice> {
        crate::account::reads::account_reads(PRICED_ACCOUNT)
            .map(|_| ())
            .ok_or(RefusalFxcmPrice::NoSession)
    }

    fn offers(&self) -> Result<Vec<Offer>, RefusalFxcmPrice> {
        crate::account::reads::account_reads(PRICED_ACCOUNT)
            .ok_or(RefusalFxcmPrice::NoSession)?
            .offers()
            .map_err(|why| RefusalFxcmPrice::Row { why })
    }

    fn offers_for(&self, symbols: &[String]) -> Result<Vec<Offer>, RefusalFxcmPrice> {
        crate::account::reads::account_reads(PRICED_ACCOUNT)
            .ok_or(RefusalFxcmPrice::NoSession)?
            .priced_offers(symbols)
            .map_err(|why| RefusalFxcmPrice::Row { why })
    }
}

/// The one spelling the lane prices and keys a quote by: the USER name (decision 0290: `EURUSD`, `XAUUSD`,
/// `US30.CFD`, `USOIL.CFD`, `NVDA.EXT.CFD`), whose fxcm grammar is upper case, letters, digits and dots. The row it
/// names is found in the table each poll ([`judge`]); the venue's own spelling (`EUR/USD`) is no user name.
fn canonical(symbol: &str) -> Result<String, RefusalFxcmPrice> {
    let up = symbol.trim().to_ascii_uppercase();
    if !up.is_empty()
        && up.len() <= 32
        && up.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
    {
        Ok(up)
    } else {
        Err(RefusalFxcmPrice::NotAUserName { symbol: symbol.to_string() })
    }
}

/// **The one judgement of a symbol's quote**: the row of `offers` that names it, as a live two-sided quote
/// stamped with its own moment, or the reason it is not a price.
///
/// # Errors
/// The symbol is not in the table (or names several rows), is of no class the SDK names, is not subscribed for
/// trading, its market is not open, a side is missing, untradable or crossed, or its own time is absent, older than 120 s
/// or more than 5 s ahead of the server. Every class the SDK names is priced like a forex pair: a CFD's quote is the same
/// two tradable sides of the same row.
pub fn judge(symbol: &str, offers: &[Offer], asked_ms: i64) -> Result<PriceTick, RefusalFxcmPrice> {
    let refused = |why| RefusalFxcmPrice::Row { why };
    let row = match crate::account::quote_rate::row_for(offers, symbol).map_err(refused)? {
        Some(row) => row,
        None => return Err(RefusalFxcmPrice::NotListed { symbol: symbol.to_string() }),
    };
    let name = row.instrument.clone();
    if InstrumentType::of(row.instrument_type).is_none() {
        return Err(RefusalFxcmPrice::UnknownType { name, instrument_type: row.instrument_type });
    }
    if Status::parse(&row.subscription) != Status::Tradable {
        return Err(RefusalFxcmPrice::NotSubscribed {
            name,
            subscription: row.subscription.clone(),
        });
    }
    let (bid, ask) = live_sides(row).map_err(refused)?;
    let age = quote_age(row).map_err(refused)?;
    Ok(PriceTick { symbol: symbol.to_string(), bid, ask, timestamp: asked_ms.saturating_sub(age) })
}

/// Whether `symbol`'s row is in the table and its market is not open (`trading_status` other than `O`).
fn market_closed(symbol: &str, offers: &[Offer]) -> bool {
    crate::account::quote_rate::row_for(offers, symbol)
        .ok()
        .flatten()
        .is_some_and(|o| market_state(&o.trading_status) != MarketState::Open)
}

/// The last bid and ask a pair showed, and since when they have been exactly those (the frozen-quote backstop).
struct HeldQuote {
    bits: (u64, u64),
    since: Instant,
}

/// That a pair has no price was said at `at`; `closed` tells a closed market (said once per closing) from any other
/// reason (said at most every [`REFUSED_SAY_EVERY`]).
struct Said {
    at: Instant,
    closed: bool,
}

/// What the reader keeps of the held pairs between two polls, each forgotten at the first poll that no longer asks it.
#[derive(Default)]
struct Judging {
    /// Which pairs' lack of a price is already said (cleared when the price returns).
    refused: BTreeMap<String, Said>,
    /// The bid and ask each pair showed at its last poll ([`FROZEN_AFTER`]).
    held: BTreeMap<String, HeldQuote>,
    /// The grid each pair's row stated at its last poll, told to the grid detector when it moves ([`grid_moves`]).
    grids: BTreeMap<String, SymbolProperties>,
}

/// **The pairs whose row states another grid than at the last poll** (or that the poll states one of for the first
/// time), noted in `grids`: what the poll tells the grid detector (`vike_bridge_core::grid_events`, decision 0337's
/// instant path: an fxcm offer update). The grid is the row's one rule (`crate::account::quote_rate::grid_of`, the
/// one the instrument list and the facts read); a row with no usable precision or lot states none.
fn grid_moves(
    grids: &mut BTreeMap<String, SymbolProperties>,
    wanted: &[String],
    offers: &[Offer],
) -> Vec<(String, SymbolProperties)> {
    grids.retain(|symbol, _| wanted.contains(symbol));
    let mut moved = Vec::new();
    for symbol in wanted {
        let Ok(Some(row)) = crate::account::quote_rate::row_for(offers, symbol) else { continue };
        if !(0..=8).contains(&row.digits) || row.base_unit <= 0 {
            continue;
        }
        let grid = crate::account::quote_rate::grid_of(row);
        if grids.get(symbol) != Some(&grid) {
            grids.insert(symbol.clone(), grid);
            moved.push((symbol.clone(), grid));
        }
    }
    moved
}

/// **fxcm's half of the one market-data engine** (the module doc): the session it polls, the request and the reader.
pub struct FxcmPrices {
    source: Arc<dyn OffersSource>,
    frozen_after: Duration,
    /// The wait after a failed read: the market lane's row ([`vike_venues::venue_timings::FXCM`]), a test's shorter.
    backoff: VenueTimingsReconnect,
    judging: Mutex<Judging>,
}

impl FxcmPrices {
    /// The lane over `source`, on the production clocks.
    #[must_use]
    pub fn over(source: Arc<dyn OffersSource>) -> Self {
        Self::tuned(source, FROZEN_AFTER, spec::row(crate::reconcile::VENUE.word()).backoff)
    }

    /// [`Self::over`] with the frozen-quote limit and the wait after a failed read chosen (a test's; production never
    /// does).
    #[must_use]
    pub fn tuned(
        source: Arc<dyn OffersSource>,
        frozen_after: Duration,
        backoff: VenueTimingsReconnect,
    ) -> Self {
        Self { source, frozen_after, backoff, judging: Mutex::default() }
    }

    fn judging(&self) -> MutexGuard<'_, Judging> {
        self.judging.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **The frozen-quote backstop** ([`FROZEN_AFTER`]): `tick` passes unless its bid and ask have been bit-identical
    /// at every poll for longer than the limit. The held pair's clock restarts whenever either side moves, and is
    /// dropped when the pair has no quote at all (a closed market, a missing row).
    fn not_frozen(&self, st: &mut Judging, tick: PriceTick) -> Result<PriceTick, RefusalFxcmPrice> {
        let bits = (tick.bid.to_bits(), tick.ask.to_bits());
        let since = match st.held.get(&tick.symbol) {
            Some(held) if held.bits == bits => held.since,
            _ => Instant::now(),
        };
        st.held.insert(tick.symbol.clone(), HeldQuote { bits, since });
        if since.elapsed() > self.frozen_after {
            return Err(RefusalFxcmPrice::Frozen {
                symbol: tick.symbol,
                bid: tick.bid,
                ask: tick.ask,
                seconds: since.elapsed().as_secs(),
            });
        }
        Ok(tick)
    }
}

impl Judging {
    /// `symbol` has no price, for `why`: said once per closing for a closed market, else at most every
    /// [`REFUSED_SAY_EVERY`].
    fn refuse(&mut self, symbol: &str, why: &RefusalFxcmPrice, closed: bool) {
        let due = match self.refused.get(symbol) {
            None => true,
            Some(said) if said.closed != closed => true,
            Some(said) => !closed && said.at.elapsed() >= REFUSED_SAY_EVERY,
        };
        if !due {
            return;
        }
        if closed {
            tracing::info!(target: TARGET, symbol, "{why} (said once until the market reopens)");
        } else {
            tracing::warn!(
                target: TARGET,
                symbol,
                "{why} (said at most every ten minutes; the price returns when the quote is live again)"
            );
        }
        self.refused.insert(symbol.to_string(), Said { at: Instant::now(), closed });
    }
}

/// One accepted quote as the poll's frame: the pair's user name (the stream's wire name, no space in it), the bid, the
/// ask and the stamp. A float prints and parses back to the same bits.
fn frame_of(tick: &PriceTick) -> String {
    format!("{} {} {} {}", tick.symbol, tick.bid, tick.ask, tick.timestamp)
}

/// The quote a poll's frame carries (`frame_of`'s), sizeless: the Offers table carries no size.
fn quote_of(frame: &str) -> Option<TickQuote> {
    let mut parts = frame.split(' ').skip(1);
    let (bid, ask, ts) = (parts.next()?, parts.next()?, parts.next()?);
    Some(TickQuote {
        timestamp: ts.parse().ok()?,
        local_timestamp: 0,
        bid: bid.parse().ok()?,
        ask: ask.parse().ok()?,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    })
}

impl DataClientBusVenue for FxcmPrices {
    const VENUE: vike_model::Venue = crate::reconcile::VENUE;

    /// A pair's stream is its user name on the one route; held only while a session exists to ask.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let DataClientBusStream::Top(symbol) = stream else {
            // The client's caps row refuses every other lane before it reaches here.
            return Err("fxcm's price stream carries quotes only".into());
        };
        let name = canonical(symbol.as_str()).map_err(|why| why.carried())?;
        // The stream wire keeps the id it carries for this: the source's refusal crosses it as its words.
        self.source
            .ready()
            .map_err(|why| RefusalFxcmPrice::SourceNotReady { why: why.to_string() }.carried())?;
        Ok(DataClientBusWire { route: OFFERS_ROUTE.to_string(), name })
    }

    // A poll dials nothing and sends no message: the three below are never asked.
    fn dial_url(&self, _route: &str, _names: &[&str]) -> String {
        String::new()
    }

    fn subscribe_frame(&self, _names: &[&str], _id: u64) -> String {
        String::new()
    }

    fn unsubscribe_frame(&self, _names: &[&str], _id: u64) -> String {
        String::new()
    }

    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        match frame.split_once(' ') {
            Some((name, _)) => DataClientBusFrame::Stream(Cow::Borrowed(name)),
            None => DataClientBusFrame::Unnamed,
        }
    }

    /// A poll's frame is one live quote; its stream is labelled real-time ahead of its first.
    fn decode(
        &self,
        _stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let Some(quote) = quote_of(frame) else { return };
        if let Some(labelled) = decoder_state::<bool>(state)
            && !std::mem::replace(labelled, true)
        {
            out(
                DataClientEvent::Delay(
                    StreamWord::Lane(StreamLabel::Quotes),
                    StreamDelay::RealTime,
                ),
                0,
            );
        }
        out(DataClientEvent::Quote(quote), 0);
    }

    fn fold(&self, _frame: &str, _books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionKnobs { backoff: self.backoff, ..spec::row(Self::VENUE.word()) }
            .opts(None, None)
    }

    fn polls(&self, _route: &str) -> bool {
        true
    }

    /// One `forex_connect_offers` refresh for the held pairs, each judged; a frame per live quote, and the slow wait
    /// when every held pair's market reads closed.
    fn poll(
        &self,
        _route: &str,
        names: &[&str],
        asked: i64,
    ) -> Result<DataClientBusPolled, DataClientBusDialError> {
        let wanted: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
        // The lane says no link state, so this word reaches no switch: answered, a refusal never reads as a drop.
        let offers = self
            .source
            .offers_for(&wanted)
            .map_err(|why| DataClientBusDialError::answered(why.to_string()))?;
        let mut st = self.judging();
        st.refused.retain(|symbol, _| wanted.contains(symbol));
        st.held.retain(|symbol, _| wanted.contains(symbol));
        let moved = grid_moves(&mut st.grids, &wanted, &offers);
        let (mut frames, mut all_closed) = (Vec::new(), true);
        for symbol in &wanted {
            let judged = judge(symbol, &offers, asked);
            let closed = judged.is_err() && market_closed(symbol, &offers);
            all_closed &= closed;
            // A row that is no quote at all (a closed market, a missing or untimed row) restarts the frozen clock; a
            // quote that is one but frozen keeps it running.
            let judged = match judged {
                Ok(tick) => self.not_frozen(&mut st, tick),
                Err(why) => {
                    st.held.remove(symbol);
                    Err(why)
                }
            };
            match judged {
                Err(why) => st.refuse(symbol, &why, closed),
                Ok(tick) => {
                    if st.refused.remove(symbol).is_some() {
                        tracing::info!(target: TARGET, symbol = %symbol, "fxcm: {symbol} is priced again");
                    }
                    frames.push(frame_of(&tick));
                }
            }
        }
        let next =
            if all_closed { DataClientBusPollNext::Closed } else { DataClientBusPollNext::Every };
        // Told with the reader's lock let go: the detector reads the datahub's row.
        drop(st);
        for (symbol, grid) in moved {
            vike_bridge_core::grid_events::announce(Self::VENUE, &symbol, grid);
        }
        Ok(DataClientBusPolled { frames, next })
    }

    /// No link state (the module doc): no gap, no freshness watch.
    fn voice(&self, _stream: &DataClientBusStream) -> DataClientBusVoice {
        DataClientBusVoice::default()
    }
}

impl DataClientBusClientVenue for FxcmPrices {
    const DISPLAY: &'static str = "FXCM";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    const SEEDS_BARS: bool = false;
    const DEPTH_LEVELS: usize = 0;
    /// The caps row states no live data on purpose (no profile feed venue): its quotes are this price lane's.
    const PRICE_LANE: bool = true;
}

/// The process's ONE price engine, over the default account's running reconcile session on fxcm's row of the one limits
/// table: the gatewayhub's price stream holds its pairs here. Process-wide because the session is registered by the trade
/// lane's reconcile client and the stream is built by the data lane, on another thread and another schedule.
///
/// # Errors
/// The engine does not serve the row, in words (a table bug, said by every stream that asks).
pub fn process_engine() -> Result<Arc<DataClientBusEngine<FxcmPrices>>, String> {
    static ENGINE: OnceLock<Result<Arc<DataClientBusEngine<FxcmPrices>>, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let source: Arc<dyn OffersSource> = Arc::new(OffersSourceSession);
            DataClientBusEngine::new(FxcmPrices::over(source), FXCM_ROW).map(Arc::new)
        })
        .clone()
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;

#[path = "feed_stream_tests.rs"]
#[cfg(test)]
mod feed_stream_tests;
