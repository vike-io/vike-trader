//! The feed-object types the daemon holds from mount to teardown.
//!
//! Every price feed this daemon holds is a dial to the datahub's STRATEGY LANE
//! (`vike_datahub_client::strat::DataClientStrategyLane`, decision 0164 verdict 2): the venue sockets are the
//! gatewayhub's, and the datahub carries them to this process over the tube. What lives here is only
//! what the daemon must hold to stop them in the right order: the feed, and the subscriptions it took on
//! it.
//!
//! # Release before shutdown
//!
//! A feed that is shut down with its subscriptions still held leaves the strat-link gaps it disclosed
//! open (`DataClientStrategyLane`'s link-loss rule: a `Disconnected` is always closed by a `Live` from the same source
//! or by process exit). Every feed here therefore **unsubscribes what it holds, then shuts down**
//! ([`DataClientTracking`], [`StrategyLaneCex`]): a gap that is open when the daemon stops is closed by that last unsubscribe
//! rather than left for the dead-man to count.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use vike_data::delivery::DataClientSinkDelivery;
use vike_data::{DataClient, DataClientError, DataClientSubscriptionId};
use vike_datahub_client::strat::DataClientStrategyLane;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::StreamLabel;
use vike_model::feed_status::DataClientStatus;

use super::price_tap::PriceTap;

#[cfg(doc)]
use super::{StrategyLaneFactories, wire_venue_feeds};

/// A [`DataClient`] that releases every subscription it handed out before it shuts down.
///
/// It forwards every verb to the feed it wraps and remembers the ids that came back `Ok`; `unsubscribe`
/// forgets one; [`DataClient::shutdown`] unsubscribes what is left, THEN shuts the feed down. That is the
/// whole of it: it exists so the teardown order does not depend on each arm remembering its ids.
pub struct DataClientTracking {
    inner: Box<dyn DataClient + Send>,
    ids: Vec<DataClientSubscriptionId>,
    /// Whether [`DataClient::shutdown`] ran: a feed dropped WITHOUT it (an arm that met a refusal after its first
    /// subscription and returned `Err`) is shut down in order by `Drop`; one that was shut down is not again.
    closed: bool,
}

impl DataClientTracking {
    /// Track `inner`'s subscriptions.
    pub fn new(inner: Box<dyn DataClient + Send>) -> Self {
        Self { inner, ids: Vec::new(), closed: false }
    }

    fn keep(
        &mut self,
        r: Result<DataClientSubscriptionId, DataClientError>,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if let Ok(id) = &r {
            self.ids.push(*id);
        }
        r
    }
}

impl DataClient for DataClientTracking {
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let r = self.inner.subscribe_bars(symbol, interval);
        self.keep(r)
    }
    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let r = self.inner.subscribe_quotes(symbol);
        self.keep(r)
    }
    fn subscribe_trades(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let r = self.inner.subscribe_trades(symbol);
        self.keep(r)
    }
    fn subscribe_book(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let r = self.inner.subscribe_book(symbol);
        self.keep(r)
    }
    fn subscribe_depth(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let r = self.inner.subscribe_depth(symbol);
        self.keep(r)
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.ids.retain(|held| *held != id);
        self.inner.unsubscribe(id);
    }
    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        self.inner.set_delivery(symbol, lane, class)
    }
    fn is_dead(&self, id: DataClientSubscriptionId) -> bool {
        self.inner.is_dead(id)
    }
    fn begin_shutdown(&mut self) {
        self.inner.begin_shutdown();
    }
    fn shutdown(&mut self) {
        self.closed = true;
        for id in std::mem::take(&mut self.ids) {
            self.inner.unsubscribe(id);
        }
        self.inner.shutdown();
    }
}

impl Drop for DataClientTracking {
    /// **A partial feed is released in order too.** A feed arm that refuses on its second subscription drops the
    /// feed it built (`?` returns the `Err`); without this it was torn down by the feed's own `Drop` alone, which
    /// closes the strat-link gaps but unsubscribes nothing in the order the daemon keeps.
    fn drop(&mut self) {
        if !self.closed {
            DataClient::shutdown(self);
        }
    }
}

/// One tick-class lane of a symbol on a quote dial, named by the [`DataClient`] verb that opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickLane {
    /// `subscribe_quotes`: the venue's L1 quote (`on_tick_quote`).
    Quotes,
    /// `subscribe_trades`: its executed prints (`on_tick_trade`, the price board's last-trade rung).
    Trades,
    /// `subscribe_book`: its lossless L2 book (`on_l2_book`).
    Book,
}

impl TickLane {
    /// **The tick lanes ONE symbol of `venue` is heard on, in the order they open**: what the venue's mounted arm
    /// subscribes per distinct symbol, and what its feed's watcher opens for a symbol the boot did not mount (a mount
    /// added while the node runs, held by the lane keeper; a symbol the door admits), through the one
    /// `subscribe_tick_lanes`. So a runtime mount hears what a boot mount hears. Every other quote-dial venue hears
    /// its quote alone (ctrader, oanda and ig: the arm's own quote helper; the price-only venues). A CEX venue's lanes
    /// are its tick pump, one subscription ([`StrategyLaneCex`]).
    #[must_use]
    pub const fn of(venue: vike_model::Venue) -> &'static [TickLane] {
        match venue {
            vike_model::Venue::Hyperliquid | vike_model::Venue::Alpaca => {
                &[TickLane::Quotes, TickLane::Trades]
            }
            vike_model::Venue::Deribit => &[TickLane::Quotes, TickLane::Trades, TickLane::Book],
            _ => &[TickLane::Quotes],
        }
    }

    /// The verb that opens the lane, as a refusal names it.
    #[must_use]
    pub const fn verb(self) -> &'static str {
        match self {
            TickLane::Quotes => "subscribe_quotes",
            TickLane::Trades => "subscribe_trades",
            TickLane::Book => "subscribe_book",
        }
    }
}

/// **Open `symbol`'s `lanes` on `feed`, in order: the ONE path a symbol's ticks open by on a quote dial**, for a mount
/// the boot wired (its venue's arm, once per distinct symbol) and for a symbol it did not ([`StrategyLaneQuote`]'s
/// watcher). All or nothing: a refusal unsubscribes the lanes this call opened and names its verb.
pub(super) fn subscribe_tick_lanes(
    feed: &mut dyn DataClient,
    lanes: &[TickLane],
    symbol: Symbol,
) -> Result<Vec<DataClientSubscriptionId>, (&'static str, DataClientError)> {
    let mut ids = Vec::with_capacity(lanes.len());
    for lane in lanes {
        let opened = match lane {
            TickLane::Quotes => feed.subscribe_quotes(symbol),
            TickLane::Trades => feed.subscribe_trades(symbol),
            TickLane::Book => feed.subscribe_book(symbol),
        };
        match opened {
            Ok(id) => ids.push(id),
            Err(e) => {
                for id in ids {
                    feed.unsubscribe(id);
                }
                return Err((lane.verb(), e));
            }
        }
    }
    Ok(ids)
}

/// The CEX feed of one venue: ONE strategy-lane dial carrying both lanes the maker needs, and the
/// subscriptions it took on each, so they are released in the order the daemon has always stopped them.
///
/// ⚠ **Two lanes, and the pair is the whole point of the CEX arm.** binance/bybit/okx/aster declare
/// `live_data.book = false` (`vike_venues::venue_caps`), and their `DataClient::subscribe_quotes` (the
/// recorder's L1 lane: the engine's top-of-book stream) carries no book and is no link-death signal, so the
/// hyperliquid arm's model is not copied. The obvious substitute, `subscribe_depth`, is a SILENT NO-OP: it emits
/// `DataClientSink::l2_snapshot`, whose body is the trait's default and which NEITHER sink this daemon owns
/// overrides (`vike_tradehub_core::CoreLaneSink` says so in its module doc). A depth-wired maker connects,
/// seeds, validates checksums, reports healthy, and posts zero orders forever, because
/// the spread maker (`strategies/market_making/spread_maker.rs`'s `SpreadMaker`) reaches `requote`
/// from exactly `on_tick_quote` and `on_l2_book`.
///
/// * **BARS** (`subscribe_bars`) are the closed-bar cadence of the account-wide margin-call watchdog and
///   the equity-drawdown latch (`CoreConfig::margin_call` / `max_drawdown`), which also run on the core's
///   risk CLOCK for every engine, a mounted one included (owner ruling 2026-10-25). The clock reads
///   what the TICKS below put on the engine's price board: a mount with bars and no tick lane has nothing
///   writing its board between bars, its price reads stale a minute after each close, the clock skips its
///   margin call as stale, and it is still judged once per closed bar. A quote-only CEX mount would run a
///   live account with the bar-cadence watchdogs dead.
/// * **TICKS** (`DataClientStrategyLane::subscribe_ticks`, the tube's `SubscriptionOperation::Ticks`) are the venue's quote/trade/book
///   pump: the lane the maker acts on, and this daemon's ONLY link-death signal for a CEX venue (the pump
///   discloses its own transport state, which arms the CONNECTION-state dead-man;
///   `crates/vike-tradehub/src/tradehub_cli/tests/deadman.rs`'s
///   `the_cex_arm_subscribes_the_tick_pump_that_reports_a_dead_link` is the gate that refuses to let that
///   happen quietly). Its book arrives as an anchor plus deltas and is folded back into the book the
///   engine always saw by `feeds/pump_book.rs`.
///
/// Every CEX venue here PUBLISHES a quote and drives BOTH maker verbs; what differs is only where the
/// quote comes from ([`crate::StrategyLanePlanCex::quote_source`]).
pub struct StrategyLaneCex {
    inner: Arc<CexShared>,
    tap: Arc<PriceTap>,
}

/// What the feed holds, shared with every [`StrategyLaneCexWatcher`], so a symbol admitted at the control door can
/// subscribe its tick pump on the SAME dial and the teardown still releases it in order.
///
/// Two locks, deliberately: `client` is the dial (a subscribe or an unsubscribe is a datahub round trip
/// that needs `&mut DataClientStrategyLane`, so those serialise on it, and only on it), and `book` is the
/// bookkeeping, which is NEVER held across one. The watcher\'s checks and the teardown\'s flag read the
/// book without queueing behind a subscribe.
struct CexShared {
    client: Mutex<DataClientStrategyLane>,
    book: Mutex<Book>,
}

struct Book {
    bars: Vec<DataClientSubscriptionId>,
    ticks: Vec<DataClientSubscriptionId>,
    /// The tick pumps a [`StrategyLaneCexWatcher`] subscribed for symbols that were not mounted, by symbol. Only
    /// [`StrategyLaneCexWatcher::close_ticks`] unsubscribes one before the teardown, and its caller does that for a
    /// symbol that was never admitted and has no venue gap open: closing a lane under a gap would leave
    /// the core\'s link dead-man window for (venue, symbol) unclosed, and it trips after its grace.
    watched: HashMap<String, DataClientSubscriptionId>,
    /// Symbols a watcher is subscribing right now (the round trip runs with no `book` lock held).
    opening: std::collections::HashSet<String>,
    /// Whether [`StrategyLaneCex::shutdown`] ran (see [`DataClientTracking`]\'s field of the same name).
    closed: bool,
}

impl CexShared {
    fn client(&self) -> MutexGuard<'_, DataClientStrategyLane> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl StrategyLaneCex {
    /// A CEX feed over `client`, holding nothing yet; `tap` is where its sink records prices.
    pub fn new(client: DataClientStrategyLane, tap: Arc<PriceTap>) -> Self {
        Self {
            inner: Arc::new(CexShared {
                client: Mutex::new(client),
                book: Mutex::new(Book {
                    bars: Vec::new(),
                    ticks: Vec::new(),
                    watched: HashMap::new(),
                    opening: std::collections::HashSet::new(),
                    closed: false,
                }),
            }),
            tap,
        }
    }

    /// Subscribe the BAR lane of `symbol` at `interval`.
    pub(super) fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<(), DataClientError> {
        let id = self.inner.client().subscribe_bars(symbol, interval)?;
        self.inner.book().bars.push(id);
        Ok(())
    }

    /// Subscribe the tick pump of `symbol`, its book on the symbol's one grid at the gatewayhub (G4-b).
    pub(super) fn subscribe_ticks(&mut self, symbol: &str) -> Result<(), DataClientError> {
        let id = self.inner.client().subscribe_ticks(symbol)?;
        self.inner.book().ticks.push(id);
        Ok(())
    }

    /// Whether the strategy-lane session is open and acknowledged right now.
    pub fn is_up(&self) -> bool {
        self.inner.client().is_up()
    }

    /// A handle that subscribes more tick pumps on this dial and reads the prices they deliver
    /// (decision 0174: a symbol admitted at the control door needs a price).
    pub fn watcher(&self) -> StrategyLaneCexWatcher {
        let inner = Arc::clone(&self.inner);
        let feed: Arc<dyn PriceLane> = inner;
        StrategyLaneCexWatcher { feed, tap: Arc::clone(&self.tap) }
    }

    /// Release the pump FIRST (the lane the strategy acts on, so no quote can arrive for a bar window
    /// that is already closing), then the bars, then close the dial.
    pub fn shutdown(&mut self) {
        let (watched, ticks, bars) = {
            let mut book = self.inner.book();
            book.closed = true;
            (
                std::mem::take(&mut book.watched),
                std::mem::take(&mut book.ticks),
                std::mem::take(&mut book.bars),
            )
        };
        let mut client = self.inner.client();
        for id in watched.into_values().chain(ticks).chain(bars) {
            client.unsubscribe(id);
        }
        client.shutdown();
    }
}

impl Drop for StrategyLaneCex {
    /// A CEX feed whose pump subscription was refused after its kline subscription succeeded is released in
    /// the order a shutdown keeps (pump first, then bars, then the dial), not just dropped.
    fn drop(&mut self) {
        let closed = self.inner.book().closed;
        if !closed {
            self.shutdown();
        }
    }
}

/// What a [`StrategyLaneCexWatcher`] opens a price subscription on: a venue's feed dial, shared with the feed's
/// teardown. A lane is closed only through [`PriceLane::close`], by [`StrategyLaneCexWatcher::close_ticks`] (the idle reaper).
trait PriceLane: Send + Sync {
    /// Subscribe the price lane of `symbol` once (a repeat, or a subscribe already in flight, is `Ok` and
    /// does nothing). A pump's book stands on the symbol's grid at the gatewayhub: no lane names one.
    fn subscribe(&self, symbol: &str) -> Result<(), DataClientError>;

    /// Unsubscribe the lane a watcher opened for `symbol` (never a mount's own: those live to the
    /// teardown); `true` when one was closed. The datahub round trip runs with no `book` lock held. The
    /// caller ends the symbol's venue gap, if one is open ([`StrategyLaneCexWatcher::close_ticks`]).
    fn close(&self, symbol: &str) -> bool;

    /// Subscribe the BAR lane `(symbol, interval)` of a mount the boot did not wire (a runtime mount,
    /// decision 0245). Held to the feed's teardown, which releases it with the mounts' own lanes; the caller
    /// asks each series once.
    fn subscribe_bars(&self, symbol: Symbol, interval: BarInterval) -> Result<(), DataClientError>;
}

impl PriceLane for CexShared {
    fn subscribe_bars(&self, symbol: Symbol, interval: BarInterval) -> Result<(), DataClientError> {
        if self.book().closed {
            return Err(DataClientError::Subscribe("the price feed is shut down".into()));
        }
        // The round trip: the dial's lock only, no bookkeeping lock held.
        let id = self.client().subscribe_bars(symbol, interval)?;
        let mut book = self.book();
        if book.closed {
            drop(book);
            self.client().unsubscribe(id);
        } else {
            book.bars.push(id);
        }
        Ok(())
    }

    fn close(&self, symbol: &str) -> bool {
        let id = self.book().watched.remove(symbol);
        if let Some(id) = id {
            self.client().unsubscribe(id);
        }
        id.is_some()
    }

    fn subscribe(&self, symbol: &str) -> Result<(), DataClientError> {
        {
            let mut book = self.book();
            if book.closed {
                return Err(DataClientError::Subscribe("the price feed is shut down".into()));
            }
            if book.watched.contains_key(symbol) || !book.opening.insert(symbol.to_string()) {
                return Ok(());
            }
        }
        // The round trip: the dial's lock only, no bookkeeping lock held.
        let subscribed = self.client().subscribe_ticks(symbol);
        let mut book = self.book();
        book.opening.remove(symbol);
        let id = subscribed?;
        if book.closed {
            drop(book);
            self.client().unsubscribe(id);
        } else {
            book.watched.insert(symbol.to_string(), id);
        }
        Ok(())
    }
}

/// A cloneable handle on one venue's feed dial: subscribes the price lane of a symbol that was not
/// mounted (a CEX venue's tick pump, [`StrategyLaneCex`]; Hyperliquid's quote lane, [`StrategyLaneQuote`]) and reads
/// its latest price. After the feed's shutdown it refuses.
#[derive(Clone)]
pub struct StrategyLaneCexWatcher {
    feed: Arc<dyn PriceLane>,
    tap: Arc<PriceTap>,
}

impl StrategyLaneCexWatcher {
    /// Subscribe the price lane of `symbol`, once: a CEX tick pump (its book on the symbol's grid at the gatewayhub,
    /// G4-b) or Hyperliquid's quote lane.
    pub fn subscribe_ticks(&self, symbol: &str) -> Result<(), DataClientError> {
        self.feed.subscribe(symbol)
    }

    /// Subscribe the bar lane `(symbol, interval)` of a mount the boot did not wire (decision 0245) or of a mount's
    /// input (decision 0271): the same dial, so the bars reach the core through the sink the mounted arm built.
    /// cTrader's are the venue's own trendbars, which its bridge closes when the next period begins
    /// (`crates/bridges/ctrader/src/feed/bar.rs`); a dial that serves no bar lane refuses.
    pub fn subscribe_bars(
        &self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<(), DataClientError> {
        self.feed.subscribe_bars(symbol, interval)
    }

    /// The latest price the lane delivered for `symbol` on `venue`.
    pub fn price(&self, venue: &str, symbol: &str) -> Option<f64> {
        self.tap.price(venue, symbol)
    }

    /// **The price as the control door asks it**: [`Self::price`], except that ibkr's labelled-quotes tap answers
    /// "none yet" until its stream has stated a label ([`PriceTap::door_price`]); a delayed one is priced.
    ///
    /// # Errors
    /// The tap's refusal, which no tap produces today.
    pub fn door_price(&self, venue: &str, symbol: &str) -> Result<Option<f64>, String> {
        self.tap.door_price(venue, symbol)
    }

    /// The last trade print the lane delivered for `symbol` ([`PriceTap::last_trade`]): a `Price` alert's fallback.
    pub fn last_trade(&self, venue: &str, symbol: &str) -> Option<f64> {
        self.tap.last_trade(venue, symbol)
    }

    /// When the door's price `px` for `symbol` was made ([`PriceTap::door_price_made_ms`]).
    pub fn door_price_made_ms(&self, venue: &str, symbol: &str, px: f64) -> Option<i64> {
        self.tap.door_price_made_ms(venue, symbol, px)
    }

    /// **The best bid and best ask the venue last stated for `symbol`**, for the door's post-only crossing check
    /// ([`PriceTap::door_top`]): `None` when the lane has delivered no two-sided quote or book lately, and the
    /// order is then left to the venue.
    pub fn door_top(&self, venue: &str, symbol: &str) -> Option<(f64, f64)> {
        self.tap.door_top(venue, symbol)
    }

    /// Have the tap hand the core a mark for a LABELLED engine's own `symbol` (or stop doing so): the engine's held
    /// lane ([`PriceTap::set_labelled_mark`]).
    pub fn set_labelled_mark(&self, venue: &str, symbol: &str, on: bool) {
        self.tap.set_labelled_mark(venue, symbol, on);
    }

    /// Have the tap hand the core a mark for the symbol of a MOUNT on a labelled account (or stop doing so), unless
    /// the venue states its own: the mounted engine's held lane ([`PriceTap::set_mount_mark`], decision 0245).
    pub fn set_mount_mark(&self, venue: &str, symbol: &str, on: bool) {
        self.tap.set_mount_mark(venue, symbol, on);
    }

    /// Have the tap fold `symbol`'s quotes into a PAPER book's bars (or stop): a paper engine's own symbol on a venue
    /// priced through its demo login ([`PriceTap::set_paper_bars`]).
    pub fn set_paper_bars(&self, venue: &str, symbol: &str, on: bool) {
        self.tap.set_paper_bars(venue, symbol, on);
    }

    /// Whether the venue's own socket has a gap open for `symbol` ([`PriceTap::gap_open`]).
    pub fn gap_open(&self, venue: &str, symbol: &str) -> bool {
        self.tap.gap_open(venue, symbol)
    }

    /// When the open venue gap for `symbol` began, epoch ms ([`PriceTap::gap_since`]).
    pub fn gap_since(&self, venue: &str, symbol: &str) -> Option<i64> {
        self.tap.gap_since(venue, symbol)
    }

    /// **Close the tick pump this watcher subscribed for `symbol`** (a symbol that was never admitted and
    /// that nobody asked about for a while), end any venue gap it had open and forget its price. Only a pump
    /// of [`Self::subscribe_ticks`] is touched: the mount's own pumps are `StrategyLaneCex::subscribe_ticks`'s and live
    /// to the teardown. ⚠ **A pump closed under an open venue gap closes the core's link dead-man window for
    /// it too** ([`PriceTap::end_gap`], after the lane is closed): the stream is gone and will never say
    /// `Live`, and a window left open trips after its grace (cancel and a HALT of the venue). `true` when a
    /// pump was closed. The datahub round trip runs with no `book` lock held.
    pub fn close_ticks(&self, venue: &str, symbol: &str) -> bool {
        let closed = self.feed.close(symbol);
        self.tap.end_gap(venue, symbol);
        self.tap.forget(venue, symbol);
        closed
    }
}

/// Hyperliquid's feed: the [`DataClientTracking`] dial the arm built, shared with the [`StrategyLaneCexWatcher`] a symbol
/// admitted at the control door (decision 0174) or a runtime mount (decision 0245) subscribes its tick lanes through,
/// so the teardown still releases everything in order. Hyperliquid has no tick pump: the symbol's lanes
/// ([`TickLane::of`] the venue, [`Self::with_tick_lanes`]; its quote by default) deliver its price, and the tap the arm
/// put in front of the core's sink records it. Two
/// locks, as [`StrategyLaneCex`]: the dial (a subscribe is a datahub round trip) and the bookkeeping, which is
/// never held across one.
pub struct StrategyLaneQuote {
    inner: Arc<QuoteShared>,
    tap: Arc<PriceTap>,
}

/// How long a capped feed ([`StrategyLaneQuote::with_lane_cap`]) refuses every subscribe after one failed: a retried
/// order must not spend an IG login each.
const LANE_FAILURE_TTL: Duration = Duration::from_secs(30);

/// What a [`StrategyLaneQuote`] holds, shared with every [`StrategyLaneCexWatcher`] it hands out.
///
/// ⚠ **No lock is held across a datahub round trip.** A first ctrader handshake takes ~12 s and an IG
/// subscribe is a login, so [`PriceLane::subscribe`] LENDS the dial out of `client` ([`Lent`]), runs the round
/// trip with neither lock held and gives it back; [`PriceLane::close`] and [`StrategyLaneQuote::shutdown`] meanwhile
/// never wait for it (a close is deferred to the giving back, a shutdown is finished by it). Other
/// subscribers still queue for the dial on `returned`, as they queued on the old mutex: the feed has ONE
/// `&mut` dial.
struct QuoteShared {
    client: Mutex<Dial>,
    /// Signalled when the dial is given back or shut down.
    returned: Condvar,
    book: Mutex<QuoteBook>,
}

/// The dial of a [`QuoteShared`], and what happened to it while a subscriber had it out.
struct Dial {
    /// `None` while a subscriber has it out ([`Lent`]).
    feed: Option<DataClientTracking>,
    /// Lanes closed while the dial was out: unsubscribed when it comes back.
    deferred: Vec<DataClientSubscriptionId>,
    /// [`StrategyLaneQuote::shutdown`] ran: the dial is closed as soon as it is in hand, and nothing takes it again.
    shut: bool,
}

struct QuoteBook {
    /// The tick lanes a watcher opened for symbols that were not mounted, by symbol (one id per lane of
    /// [`Self::lanes`]): unsubscribed only by the idle reaper ([`PriceLane::close`]) or the teardown.
    watched: HashMap<String, Vec<DataClientSubscriptionId>>,
    /// The lanes a watcher opens per symbol ([`StrategyLaneQuote::with_tick_lanes`]; the quote alone by default).
    lanes: &'static [TickLane],
    /// Symbols a watcher is subscribing right now (the round trip runs with no `book` lock held).
    opening: std::collections::HashSet<String>,
    /// Whether [`StrategyLaneQuote::shutdown`] ran.
    closed: bool,
    /// The most quote lanes a watcher may hold open at once (`None` = unbounded, every venue but ig): a
    /// subscription beyond it is refused, naming the cap.
    cap: Option<usize>,
    /// How long a failed subscribe is remembered ([`StrategyLaneQuote::with_lane_cap`]; `None` = not remembered).
    failure_ttl: Option<Duration>,
    /// The last failed subscribe and its words: while it is younger than `failure_ttl` every subscribe is
    /// refused with it, so a retried order cannot spend a login each (a failing login is not a lane, so
    /// the cap never counted it). A success clears it.
    failed: Option<(Instant, String)>,
}

impl QuoteShared {
    fn client(&self) -> MutexGuard<'_, Dial> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn book(&self) -> MutexGuard<'_, QuoteBook> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the dial out for a round trip, waiting (on no lock) while another subscriber has it.
    fn lend(&self) -> Result<Lent<'_>, DataClientError> {
        let mut dial = self.client();
        loop {
            if dial.shut {
                return Err(DataClientError::Subscribe("the price feed is shut down".into()));
            }
            if let Some(feed) = dial.feed.take() {
                return Ok(Lent { shared: self, feed: Some(feed), release: Vec::new() });
            }
            dial = self.returned.wait(dial).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The words of a subscribe that failed less than the failure memory ago, if any.
    fn remembered_failure(&self) -> Option<String> {
        let book = self.book();
        let (at, why) = book.failed.as_ref()?;
        let ttl = book.failure_ttl?;
        (at.elapsed() < ttl)
            .then(|| format!("the last subscribe failed ({why}); not retried for {ttl:?}"))
    }

    /// Unsubscribe `ids` now, or when the dial comes back if a subscriber has it out. Never waits.
    fn release(&self, ids: Vec<DataClientSubscriptionId>) {
        let mut dial = self.client();
        match dial.feed.as_mut() {
            Some(feed) => ids.into_iter().for_each(|id| feed.unsubscribe(id)),
            None => dial.deferred.extend(ids),
        }
    }
}

/// The dial of a [`QuoteShared`] while a subscriber has it out. Giving it back (also by unwinding) applies
/// the closes that came meanwhile, `release` (lanes the subscriber itself must undo) and a shutdown that
/// came meanwhile, then wakes the next subscriber.
struct Lent<'a> {
    shared: &'a QuoteShared,
    feed: Option<DataClientTracking>,
    release: Vec<DataClientSubscriptionId>,
}

impl Lent<'_> {
    fn feed(&mut self) -> &mut DataClientTracking {
        self.feed.as_mut().expect("the dial is in hand until it is given back")
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let Some(mut feed) = self.feed.take() else { return };
        let mut dial = self.shared.client();
        for id in dial.deferred.drain(..).chain(self.release.drain(..)) {
            feed.unsubscribe(id);
        }
        if dial.shut {
            feed.shutdown();
        }
        dial.feed = Some(feed);
        self.shared.returned.notify_all();
    }
}

impl StrategyLaneQuote {
    /// The feed over `feed`, holding no extra symbol yet; `tap` is where its sink records prices.
    pub fn new(feed: DataClientTracking, tap: Arc<PriceTap>) -> Self {
        Self {
            inner: Arc::new(QuoteShared {
                client: Mutex::new(Dial { feed: Some(feed), deferred: Vec::new(), shut: false }),
                returned: Condvar::new(),
                book: Mutex::new(QuoteBook {
                    watched: HashMap::new(),
                    lanes: &[TickLane::Quotes],
                    opening: std::collections::HashSet::new(),
                    closed: false,
                    cap: None,
                    failure_ttl: None,
                    failed: None,
                }),
            }),
            tap,
        }
    }

    /// This feed with at most `cap` quote lanes held open for symbols that were not mounted (ig: its stream
    /// ceiling, and the venue's caps are unmeasured), and a failed subscribe remembered for
    /// `LANE_FAILURE_TTL` (30 s; a failing attempt is no lane, so the cap alone never bounded retries).
    /// The idle reaper closes only the lane of a symbol no account admitted (`TradeLeaseRegistry::close_idle_pumps`) and frees its place; an ADMITTED symbol's lane
    /// stays open until its account's engine stops or the node restarts.
    #[must_use]
    pub fn with_lane_cap(self, cap: usize) -> Self {
        self.with_lane_limits(cap, LANE_FAILURE_TTL)
    }

    /// This feed with a watcher opening `lanes` per symbol (its venue's [`TickLane::of`]) instead of the quote alone:
    /// the lanes the venue's mounted arm opens for a boot mount, so a runtime mount hears the same.
    #[must_use]
    pub fn with_tick_lanes(self, lanes: &'static [TickLane]) -> Self {
        self.inner.book().lanes = lanes;
        self
    }

    /// [`Self::with_lane_cap`] with the failure memory's length chosen (tests).
    #[must_use]
    pub(super) fn with_lane_limits(self, cap: usize, failure_ttl: Duration) -> Self {
        {
            let mut book = self.inner.book();
            book.cap = Some(cap);
            book.failure_ttl = Some(failure_ttl);
        }
        self
    }

    /// The tap this feed's sink records prices into: what a new dial of the feed records into too
    /// ([`Self::redial`]).
    pub(crate) fn tap(&self) -> Arc<PriceTap> {
        Arc::clone(&self.tap)
    }

    /// A handle that subscribes more quote lanes on this dial and reads the prices they deliver.
    pub fn watcher(&self) -> StrategyLaneCexWatcher {
        let inner = Arc::clone(&self.inner);
        let feed: Arc<dyn PriceLane> = inner;
        StrategyLaneCexWatcher { feed, tap: Arc::clone(&self.tap) }
    }

    /// **Put `fresh` (a new dial of the same venue, on another network) in this feed's place, and open on it every
    /// quote lane the watchers hold** (decision 0314: Hyperliquid's price-only feed moved to the main network beside
    /// its first `live` account). The tap, every watcher handed out and the lanes' bookkeeping stay, so the door and
    /// the lane keeper see the one feed they bound, now priced by the new dial; the old dial is shut down once the new
    /// one holds every lane. A one-time act: the lanes' book is held for its round trips, so a close or a subscribe
    /// asked meanwhile waits for it (never the other way round: the book is taken before the dial, the order
    /// [`Self::shutdown`] takes them in).
    ///
    /// # Errors
    /// The feed is shut down, or a lane could not be opened on the new dial: `fresh` is then shut down and the old
    /// dial stays in place, untouched.
    pub fn redial(&self, mut fresh: DataClientTracking) -> Result<(), String> {
        let mut lent = self.inner.lend().map_err(|e| e.to_string())?;
        let mut book = self.inner.book();
        if book.closed {
            fresh.shutdown();
            // not-a-refusal: the move's own failure, said in the log line that names it; no person sees it as an answer.
            return Err("the price feed is shut down".to_string());
        }
        let mut moved = Vec::with_capacity(book.watched.len());
        for symbol in book.watched.keys() {
            match subscribe_tick_lanes(&mut fresh, book.lanes, Symbol::new(symbol)) {
                Ok(ids) => moved.push((symbol.clone(), ids)),
                Err((verb, e)) => {
                    fresh.shutdown();
                    // not-a-refusal: the move's own failure, said in the log line that names it.
                    return Err(format!(
                        "cannot open {symbol}'s lane ({verb}) on the new dial: {e}"
                    ));
                }
            }
        }
        book.watched.extend(moved);
        // A close made while the dial was out named an OLD dial's lane, which the old dial's shutdown releases: it
        // must not reach the new dial, whose ids are its own.
        // shortcut: a reaper close that read its id before this book lock and releases it after the swap still reaches
        // the new dial (ids carry no dial generation); one redial per process makes that window tiny, and a lane it
        // drops reads stale, which the door refuses. Tag ids with the dial if redials ever repeat.
        self.inner.client().deferred.clear();
        let old = lent.feed.replace(fresh);
        drop(book);
        if let Some(mut old) = old {
            old.shutdown();
        }
        Ok(())
    }

    /// Release every subscription (the mounted ones and the watcher's: [`DataClientTracking`] holds every id it
    /// handed out), then close the dial: the [`DataClientTracking`] order. Never waits for a subscribe round trip in
    /// flight: that one closes the dial itself when it gives it back.
    pub fn shutdown(&mut self) {
        {
            let mut book = self.inner.book();
            book.closed = true;
            book.watched.clear();
        }
        let mut dial = self.inner.client();
        dial.shut = true;
        if let Some(feed) = dial.feed.as_mut() {
            feed.shutdown();
        }
        self.inner.returned.notify_all();
    }
}

impl Drop for StrategyLaneQuote {
    /// A feed dropped without its shutdown is released in order too: a [`StrategyLaneCexWatcher`] outliving it keeps
    /// the dial alive, so [`DataClientTracking`]'s own `Drop` would not run.
    fn drop(&mut self) {
        let closed = self.inner.book().closed;
        if !closed {
            self.shutdown();
        }
    }
}

impl PriceLane for QuoteShared {
    /// The dial is lent out for the round trip like a quote subscribe's; [`DataClientTracking`] holds the id and releases
    /// it at the feed's shutdown, so nothing is kept here.
    fn subscribe_bars(&self, symbol: Symbol, interval: BarInterval) -> Result<(), DataClientError> {
        if self.book().closed {
            return Err(DataClientError::Subscribe("the price feed is shut down".into()));
        }
        let mut dial = self.lend()?;
        dial.feed().subscribe_bars(symbol, interval).map(|_| ())
    }

    /// Hyperliquid's lanes close like a CEX tick pump: the reaper's rules (an idle symbol no
    /// account admitted, no venue gap open) are the caller's, and the mount's own lanes are not in
    /// `watched`.
    fn close(&self, symbol: &str) -> bool {
        let ids = self.book().watched.remove(symbol);
        let closed = ids.is_some();
        if let Some(ids) = ids {
            self.release(ids);
        }
        closed
    }

    /// Opens the symbol's [`QuoteBook::lanes`] through [`subscribe_tick_lanes`], the path the mounted arm opens a boot
    /// mount's by.
    fn subscribe(&self, symbol: &str) -> Result<(), DataClientError> {
        let lanes = {
            let mut book = self.book();
            if book.closed {
                return Err(DataClientError::Subscribe("the price feed is shut down".into()));
            }
            if book.watched.contains_key(symbol) || book.opening.contains(symbol) {
                return Ok(());
            }
            if let Some(cap) = book.cap
                && book.watched.len() + book.opening.len() >= cap
            {
                return Err(DataClientError::Subscribe(format!(
                    "this feed holds at most {cap} extra quote lanes and all are open (the idle \
                     reaper frees only the lane of a symbol no account admitted; the lane of an \
                     admitted symbol stays open until its account's engine stops or the node \
                     restarts)"
                ).into()));
            }
            book.opening.insert(symbol.to_string());
            book.lanes
        };
        // The round trip: the dial is lent out, so neither lock is held (a close or a shutdown meanwhile
        // is applied when it comes back). A subscriber that waited for the dial re-reads the failure
        // memory: the one it queued behind may have failed.
        let lent = self.lend().and_then(|dial| match self.remembered_failure() {
            Some(why) => Err(DataClientError::Subscribe(why.into())),
            None => Ok(dial),
        });
        let mut dial = match lent {
            Ok(dial) => dial,
            Err(e) => {
                self.book().opening.remove(symbol);
                return Err(e);
            }
        };
        let subscribed =
            subscribe_tick_lanes(dial.feed(), lanes, Symbol::new(symbol)).map_err(|(_, e)| e);
        let mut book = self.book();
        book.opening.remove(symbol);
        match subscribed {
            Ok(ids) if book.closed => {
                dial.release = ids;
                Ok(())
            }
            Ok(ids) => {
                book.failed = None;
                book.watched.insert(symbol.to_string(), ids);
                Ok(())
            }
            Err(e) => {
                if book.failure_ttl.is_some() {
                    book.failed = Some((Instant::now(), e.to_string()));
                }
                Err(e)
            }
        }
    }
}

/// ONE live venue's market feed — one variant per live-wired venue, so the daemon's teardown stays
/// venue-agnostic. Every variant is a dial to the datahub's strategy lane, and each releases its
/// subscriptions before it closes ([`DataClientTracking`], [`StrategyLaneCex`]).
///
/// The daemon holds a COLLECTION of these — one entry per DISTINCT mounted venue, in mount order
/// (`live_runtime`'s `feeds` vec; a single-mount profile holds one) — and each venue's feed arm is wired
/// exactly once however many mounts share the venue.
pub enum StrategyLanesLive {
    /// Hyperliquid: bars + quotes + trades, on the network the venue's armed accounts' exec dials; the dial is shared with
    /// the price handle of a symbol the control door admits ([`StrategyLaneQuote`]).
    Hyperliquid(StrategyLaneQuote),
    /// One feed (its own dial + `TickSink` bar synth) per DISTINCT mounted token: a `TickSink` folds
    /// EVERY price it sees into ITS token's synth bars, so two tokens through one sink would corrupt both
    /// mounts' paper-fill bars — the per-token split is correctness, not tidiness. (Two mounts on ONE token
    /// share one entry; a same-token interval mismatch is refused before the core spawns — see
    /// `live_runtime`'s planning pass.)
    Polymarket(Vec<DataClientTracking>),
    /// polymarket (any-symbol price lane, decision 0174): the PRICE-ONLY feed of the outcome tokens the control door
    /// admits, wired only when NO mount names polymarket (a mount's feeds are [`StrategyLanesLive::Polymarket`], one dial and
    /// one `TickSink` per token, with no price handle): the dial to the datahub's strategy lane with nothing
    /// subscribed, whose quote lane the door opens per token through the feed's watcher. Quotes only; the venue's
    /// quote is the best bid and ask its book pump derives.
    PolymarketQuotes(StrategyLaneQuote),
    /// binance/bybit/okx/aster: the tick pump AND the kline lane, both required (see [`StrategyLaneCex`] for why
    /// neither alone is a working mount).
    Cex(StrategyLaneCex),
    /// alpaca (split-plane I9): the ONE multiplexed, OAuth-authenticated market-data client — real 1m bar
    /// closes + quotes + trades through `CoreLaneSink`. A credentialed stream at the gatewayhub. Held as a
    /// [`StrategyLaneQuote`] (as Hyperliquid's and deribit's): a quote subscription delivers the price of a symbol
    /// the control door admits (decision 0174).
    Alpaca(StrategyLaneQuote),
    /// ctrader (split-plane I9): quotes over the gatewayhub's dedicated data socket. The mount's closed bars
    /// are SYNTHESIZED from quote mids by the [`vike_tradehub_core::TickSink`] the feed delivers into; the
    /// venue's own trendbar closes, on a series the bar keeper opens (an input's, decision 0271), reach the
    /// plain core lane. Held as a
    /// [`StrategyLaneQuote`] (as alpaca's): a quote subscription delivers the price of a symbol the control door
    /// admits (decision 0174), through a sink that keeps the quotes of any symbol but the mount's, and the
    /// bars of any interval but the mount's, out of the mount's bar synthesizer.
    Ctrader(StrategyLaneQuote),
    /// oanda (split-plane I9): quotes off the chunked-HTTP `/pricing/stream` line stream, bars POLLED off
    /// the candles REST endpoint, both Bearer-authed against one account. Held behind the [`DataClient`]
    /// seam since the arm was routed through [`StrategyLaneFactories`]: production stores the strategy-lane dial, the
    /// deterministic splice test stores its scripted double. Held as a [`StrategyLaneQuote`] (as alpaca's): a quote
    /// subscription delivers the price of an instrument the control door admits (decision 0174), so a
    /// foreign position has a mark.
    Oanda(StrategyLaneQuote),
    /// deribit (split-plane I9): the widest feed this daemon mounts — FOUR live verbs (bars, quotes,
    /// trades, book) off the venue's KEYLESS public MAINNET host. The book verb here is the LOSSLESS
    /// `DataClientSink::book` lane (which `vike_tradehub_core::CoreLaneSink` really forwards) rather than the
    /// conflating `l2_snapshot` one the CEX arm has to route around. Held behind the [`DataClient`] seam
    /// like oanda's, and shared with the price handle of a perpetual the control door admits
    /// ([`StrategyLaneQuote`], as Hyperliquid's: a quote subscription delivers the price).
    Deribit(StrategyLaneQuote),
    /// ibkr (any-symbol price lane, decision 0174): NEVER a mount (no profile names ibkr, it has no
    /// `FEED_ARMS` row) - only the PRICE-ONLY feed of the stocks the control door admits: the dial to the
    /// datahub's strategy lane with nothing subscribed, whose quote lane the door opens per symbol through the
    /// feed's watcher, over a [`PriceTap::labelled_quotes`] (a two-sided quote of a labelled stream is a price,
    /// delayed included: decision 0140).
    /// Quotes only; the gatewayhub's end is a credentialed stream that dials the IB Gateway on that first symbol.
    Ibkr(StrategyLaneQuote),
    /// dukascopy (any-symbol price lane, decision 0174): NEVER a mount (no profile names dukascopy, it has no
    /// `FEED_ARMS` row) - only the PRICE-ONLY feed of the pairs the control door admits: the dial to the datahub's
    /// strategy lane with nothing subscribed, whose quote lane the door opens per pair through the feed's watcher.
    /// Quotes only; the gatewayhub's end is a credentialed stream that logs in to nothing (it carries the quotes of
    /// the JForex sidecar the trade lane started).
    Dukascopy(StrategyLaneQuote),
    /// fxcm (any-symbol price lane, decision 0174): NEVER a mount (the venue has no market-data seam, so it has no
    /// `FEED_ARMS` row) - only the PRICE-ONLY feed of the pairs the control door admits: the dial to the datahub's
    /// strategy lane with nothing subscribed, whose quote lane the door opens per pair through the feed's watcher.
    /// Quotes only; the gatewayhub's end is a credentialed stream that logs in to nothing (it polls the Offers table
    /// of the account's running reconcile session).
    Fxcm(StrategyLaneQuote),
    /// ig (split-plane I9): the NARROWEST live feed this daemon mounts — TWO verbs (`subscribe_quotes` +
    /// `subscribe_bars`) and no more: trades and book are caps refusals, because a DEALER venue publishes
    /// its own two-sided price and no public tape or ladder exists behind them. Held as a [`StrategyLaneQuote`] with
    /// a lane cap (`vike_gatewayhub_client::credentialed_limits::IG`): a quote subscription delivers the price of an
    /// epic the control door admits (decision 0174), and each lane is one more subscription on the IG socket.
    Ig(StrategyLaneQuote),
}

impl StrategyLanesLive {
    /// The handle the control door subscribes a newly admitted symbol's price through: the CEX
    /// feed's, Hyperliquid's, deribit's, alpaca's, ctrader's, oanda's, ig's, ibkr's, dukascopy's, fxcm's or polymarket's (`None` for
    /// every other venue, whose adapters the door does not admit for).
    pub fn price_watcher(&self) -> Option<StrategyLaneCexWatcher> {
        match self {
            StrategyLanesLive::Cex(feed) => Some(feed.watcher()),
            StrategyLanesLive::Hyperliquid(feed)
            | StrategyLanesLive::Deribit(feed)
            | StrategyLanesLive::Alpaca(feed)
            | StrategyLanesLive::Ctrader(feed)
            | StrategyLanesLive::Oanda(feed)
            | StrategyLanesLive::Ig(feed)
            | StrategyLanesLive::Ibkr(feed)
            | StrategyLanesLive::Dukascopy(feed)
            | StrategyLanesLive::Fxcm(feed)
            | StrategyLanesLive::PolymarketQuotes(feed) => Some(feed.watcher()),
            _ => None,
        }
    }

    /// The per-venue feed-status handles for the reconcile HEALTH GATE — EMPTY for every venue, since
    /// wave 2.
    ///
    /// The CEX row was the one row this map ever carried: it keyed on the bridge's feed status string
    /// (`vike_bridge_core::feed_ctx`'s `live_status` now spells the healthy one), a handle this
    /// process no longer has — the venue sockets are the gatewayhub's. The health gate's evidence for a CEX venue is the
    /// gatewayhub's own (`ReconcileNotReady{Degraded}`, the recon task), and an absent row reads `Healthy`
    /// here, the fail-soft direction the gate always argued for: it can only ever SUPPRESS a pass.
    ///
    /// ⚠ Until that lands, a CEX venue's reconcile pass is no longer suppressed by a degraded feed
    /// string. The function stays, returning the map's type, only so `live_runtime`'s one caller and
    /// `reconcile_config::build_reconcile_config`'s parameter keep compiling; they leave with the recon task.
    pub fn reconcile_feed_statuses(&self) -> HashMap<String, Arc<Mutex<DataClientStatus>>> {
        HashMap::new()
    }

    pub fn shutdown(&mut self) {
        match self {
            StrategyLanesLive::Hyperliquid(f)
            | StrategyLanesLive::Deribit(f)
            | StrategyLanesLive::Alpaca(f)
            | StrategyLanesLive::Ctrader(f)
            | StrategyLanesLive::Oanda(f)
            | StrategyLanesLive::Ig(f)
            | StrategyLanesLive::Ibkr(f)
            | StrategyLanesLive::Dukascopy(f)
            | StrategyLanesLive::Fxcm(f)
            | StrategyLanesLive::PolymarketQuotes(f) => {
                f.shutdown();
            }
            StrategyLanesLive::Polymarket(list) => {
                for f in list {
                    f.shutdown();
                }
            }
            StrategyLanesLive::Cex(f) => f.shutdown(),
        }
    }
}

/// The MERGED per-venue feed-status map across every mounted venue's feed (split-plane I10) — what the
/// reconcile health gate takes now that `live_runtime` wires N venues. EMPTY since wave 2: see
/// [`StrategyLanesLive::reconcile_feed_statuses`].
pub fn reconcile_feed_statuses_of(
    feeds: &[StrategyLanesLive],
) -> HashMap<String, Arc<Mutex<DataClientStatus>>> {
    let mut merged = HashMap::new();
    for f in feeds {
        merged.extend(f.reconcile_feed_statuses());
    }
    merged
}

/// The LIVE arm's extra teardown handles (there are none in the paper arm). Held from mount to the
/// bounded shutdown so the venue feed threads are stopped+joined and the live-event forwarder is
/// quiesced in the load-bearing order (forwarder-stop BEFORE the core shutdown+join — see
/// `crates/vike-tradehub-core/src/node.rs`'s forwarder teardown-safety note).
/// Extra teardown run AFTER `feeds.shutdown()` and BEFORE the core join — the recorder's bounded flush
/// when `record-feeds` + the `flags.tradehub_record` row, else `None` (byte-identical to no recording).
/// ⚠ Always `None` since #2093 deleted `record-feeds` (2026-09-22): the slot stays so the teardown
/// tail keeps its shape (`crates/vike-tradehub/src/tradehub_cli.rs`'s `post_feeds`). Boxed
/// (and aliased) so the struct never names the feature-gated `RecorderHandle` type, and to keep the
/// recorder-open tuple under clippy's `type_complexity` bar.
pub type StrategyLanesPost = Option<Box<dyn FnOnce() + Send>>;

pub struct StrategyLanesLiveTeardown {
    /// One entry per mounted venue's feed (split-plane I10) — a single-mount daemon holds one.
    /// The teardown fans these out as one bounded task EACH, so every venue's feed quiesces
    /// inside the ONE shutdown deadline and a wedged venue cannot serialize its siblings.
    pub feeds: Vec<StrategyLanesLive>,
    pub forwarder_stop: Arc<AtomicBool>,
    pub post_feeds: StrategyLanesPost,
    /// The reconciliation driver, `Some` when the S2 reconcile gate said yes AND ≥1 live venue
    /// produced a ReconcileClient (`None` on a paper mount and on any run the operator refused). Shut
    /// down in the SEQUENTIAL tail BEFORE the core join (the teardown order vike-app's local core
    /// used): it holds only a WEAK core-ingest sender so it can never wedge the core, but joining it
    /// there bounds its `th-core-recon` thread to the daemon's lifetime rather than leaking it.
    pub reconcile_driver: Option<vike_tradehub_core::ReconcileDriver>,
    /// Where the control door looks up the facts of a symbol an engine was not started on: the open
    /// trade leases of this run (`crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry`, one per trait). None on a mount with
    /// no gatewayhub lease to ask (every field `None`). Not torn down: it only reads sessions the engines own.
    pub symbol_sources: crate::server::symbol_admission::SymbolSources,
    /// The account watcher's parts (decision 0169), taken out by `run` once the observe server exists and
    /// handed to [`crate::account_follow::spawn`]; `None` when nothing follows the account rows.
    pub follow: Option<crate::account_follow::AccountFollowParts>,
    /// The feeds that join the running node later (decision 0314), taken out by `run` and serviced on its main thread,
    /// which owns the core's handle and this very feed list; `None` when nothing can join (a mount whose dial
    /// constructor cannot be shared, the paper arm).
    pub late_feeds: Option<crate::late_feeds::LateFeeds>,
}
