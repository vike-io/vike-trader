//! `PriceTap` — the last price the CEX tick pump delivered for each `(venue, symbol)`, kept BESIDE
//! the core's ingest so the control door can tell whether a symbol it just admitted has a price yet
//! (decision 0174).
//!
//! The core holds prices in its engines' price boards, which only the fold thread reads; the door
//! must not enter the fold. [`DataClientSinkPriceTap`] sits between [`super::pump_book::L2BookFold`] and the
//! core's lane sink, forwards every verb unchanged and records the price of the three that carry
//! one (a quote's mid, a trade, a folded book's mid). One mutex, taken on the FEED's thread per
//! message and on a connection thread per door lookup: never on the fold.
//!
//! The tables a message touches are keyed by its [`InstrumentKey`] (`ByKey`): no text is built or hashed per
//! message, and a door's words become a key once (`key_of`).

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vike_core::MAX_PRICE_AGE;
use vike_data::DataClientSink;
use vike_marketdata::{Bar, L2Book, L2BookUpdate, TickQuote, TickTrade, WordHash};
use vike_model::{
    InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord, Venue,
};
use vike_venues::link_deadman::DeadManLinkSource;

/// A table keyed by one instrument, hashed by the seedless [`WordHash`] (the venue's byte and the symbol's stored
/// hash, no text read): every key is one a feed of this process delivered or its own rows named, none a peer chooses.
type ByKey<V> = HashMap<InstrumentKey, V, BuildHasherDefault<WordHash>>;

/// [`ByKey`]'s set.
type KeySet = HashSet<InstrumentKey, BuildHasherDefault<WordHash>>;

/// The key of a door's `(venue, symbol)` words, `None` for a word no venue of this build holds: every key a
/// table holds came typed from a feed (or the rows), so no table holds one for it.
fn key_of(venue: &str, symbol: &str) -> Option<InstrumentKey> {
    Some(InstrumentKey::new(Venue::from_word(venue)?, symbol))
}

// How old the last price may be and still be a price is `vike_core::MAX_PRICE_AGE`, the one constant
// the core's risk sweeps (`venue_arming/deadman.rs`'s `price_only_config`) and its held releases read
// too. A pump that died (or a symbol that stopped quoting) must not leave an order to be priced and
// marked at a number from hours ago: past it the answer is "none yet", which the door turns into a
// prompt retry.

/// How often [`DataClientSinkPriceTap`] hands the core a MARK for a lane twin's own symbol while its pump ticks (a venue's mark
/// stream is a one-second feed; the engine reads the slot only when an order or a valuation asks).
const TWIN_MARK_EVERY: Duration = Duration::from_millis(500);

/// **The paper fill clock of a venue whose paper book has no bar series of its own** ([`PriceTap::set_paper_bars`]):
/// the interval a bar folded from the venue's quotes is filed under, and its width. One minute, the window a cTrader or
/// Polymarket paper mount's synthesizer runs at on a `1m` mount (`vike_tradehub_core::TickBarSynthesizer`).
const PAPER_BAR_INTERVAL: (&str, i64) = ("1m", 60_000);

/// How recently the VENUE must have stated a mark of its own for a mount's tap mark ([`PriceTap::set_mount_mark`])
/// to stand aside: a perpetual's kline lane carries the exchange's mark price, and the quote's mid must not
/// alternate with it on the same engine.
const NATIVE_MARK_FRESH: Duration = Duration::from_secs(5);

/// **The symbols this process's account rows mount a DERIVED lane twin on**, `(venue, symbol)`. The twin's symbol is
/// its parent row's `lane_twin_symbol` fact (owner, 2026-11-13: no symbol is compiled in), so the tap learns it from
/// the rows every time this process reads them ([`note_lane_twins`]: the boot's read and the account watcher's at
/// every change of the rows, both before any engine they start can take an order). Only ever GROWS: the tap does not
/// know whether a twin RUNS (a vanished twin is kept up while it holds anything), and a mark for a symbol no engine
/// trades is harmless.
static LANE_TWIN_SYMBOLS: Mutex<KeySet> =
    Mutex::new(HashSet::with_hasher(BuildHasherDefault::new()));

/// Moved on each growth of [`LANE_TWIN_SYMBOLS`], under its lock: a tap asks the set again for every answer it
/// cached before ([`PriceTap::is_lane_twin`]).
static LANE_TWIN_GROWN: AtomicU64 = AtomicU64::new(0);

/// The venues [`LANE_TWIN_SYMBOLS`] holds a symbol of, one bit each ([`venue_bit`]), set under its lock as it grows
/// (it never shrinks): a key whose venue's bit is clear is no lane twin's, answered with no lock taken
/// ([`PriceTap::is_lane_twin`]), so a feed of a venue with no twin pays one load per message for the question.
static LANE_TWIN_VENUES: AtomicU64 = AtomicU64::new(0);

/// `venue`'s bit of [`LANE_TWIN_VENUES`]. A discriminant past 63 shares a bit with another venue: such a key may take
/// the set's lookup for nothing, never miss an answer.
fn venue_bit(venue: Venue) -> u64 {
    1 << (venue as u8 & 63)
}

/// **Learn the lane twins `accounts` derive**, and the symbol each one's row states ([`LANE_TWIN_SYMBOLS`]).
pub(crate) fn note_lane_twins(accounts: &vike_secrets::account_directory::AccountDirectory) {
    let found: Vec<InstrumentKey> = vike_venues::LANE_TWINS
        .iter()
        .filter(|twin| accounts.is_derived_lane_twin(twin.venue, twin.label))
        .filter_map(|twin| {
            let label = vike_model::accounts::account_keys::AccountLabel::parse(twin.label).ok()?;
            let symbol =
                vike_config::account_arming::account_symbol(Some(accounts), twin.venue, &label)?;
            key_of(twin.venue, symbol)
        })
        .collect();
    learn_lane_twins(found);
}

/// Add `found` to [`LANE_TWIN_SYMBOLS`], and move [`LANE_TWIN_GROWN`] when the set grew.
fn learn_lane_twins(found: Vec<InstrumentKey>) {
    if found.is_empty() {
        return;
    }
    let mut twins = LANE_TWIN_SYMBOLS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = twins.len();
    let venues = found.iter().fold(0, |bits, key| bits | venue_bit(key.venue));
    twins.extend(found);
    if twins.len() != before {
        // the venues' bits first: a reader that sees the new generation sees them too
        LANE_TWIN_VENUES.fetch_or(venues, Ordering::Release);
        LANE_TWIN_GROWN.fetch_add(1, Ordering::Release);
    }
}

/// Whether `key` is a symbol its venue's DERIVED lane twin engine is mounted on, by the rows this process read
/// ([`note_lane_twins`]).
fn is_lane_twin_symbol(key: InstrumentKey) -> bool {
    LANE_TWIN_SYMBOLS.lock().unwrap_or_else(PoisonError::into_inner).contains(&key)
}

/// Whether `quote` is two-sided: finite, a positive bid and an ask not below it. A one-sided quote's mid is HALF
/// the price (or negative), which is no mark.
fn two_sided(quote: &TickQuote) -> bool {
    quote.bid.is_finite() && quote.ask.is_finite() && quote.bid > 0.0 && quote.ask >= quote.bid
}

/// One `(venue, symbol)`'s last price, when it arrived, and the last TWO-SIDED top of book (`bid`, `ask`, when it
/// arrived) the quote or book that carried it stated: a trade print moves the price and leaves the top, which is
/// only ever what a venue said was its best bid and best ask ([`PriceTap::door_top`]).
type Last = (f64, Instant, Option<(f64, f64, Instant)>);

/// The last price seen per `(venue, symbol)`, and the symbols whose VENUE socket has a gap open.
#[derive(Default)]
pub struct PriceTap {
    last: Mutex<ByKey<Last>>,
    /// Whether a key is a lane twin's own symbol ([`Self::is_lane_twin`]): [`LANE_TWIN_SYMBOLS`]' answer per key
    /// the feed delivered, taken once, and the [`LANE_TWIN_GROWN`] it was taken at.
    twins: Mutex<(u64, ByKey<bool>)>,
    /// `(venue, symbol)` of a LANE TWIN's own symbol -> when the tap last handed the core a mark for it
    /// ([`DataClientSinkPriceTap`]'s rule, [`Self::door_price`]'s reading).
    marked: Mutex<ByKey<Instant>>,
    /// `(venue, symbol)` of a LABELLED engine's own symbol whose price lane the engine holds
    /// ([`Self::set_labelled_mark`]): marked in the core like a lane twin's, because the core hands a venue's quote,
    /// trade and book to the venue's default engine only.
    labelled: Mutex<KeySet>,
    /// Whether [`Self::labelled`] holds a key, written under its lock whenever the set changes, as
    /// [`Self::mounted_any`] and [`Self::paper_bars_any`] are for theirs: a message of a node that marks nothing and
    /// folds no paper bars takes none of those three locks (each set's answer for every key would be "none").
    labelled_any: AtomicBool,
    /// `(venue, symbol)` of a strategy MOUNT on a labelled account ([`Self::set_mount_mark`], decision 0245): marked
    /// in the core like a lane twin's, but only while the venue states no mark of its own ([`Self::native`]).
    mounted: Mutex<KeySet>,
    /// Whether [`Self::mounted`] holds a key ([`Self::labelled_any`]'s rule).
    mounted_any: AtomicBool,
    /// When the VENUE last stated a mark for a [`Self::mounted`] key (the mark a feed passes through
    /// [`DataClientSinkPriceTap::mark_tick`], never the tap's own).
    native: Mutex<ByKey<Instant>>,
    /// `(venue, symbol)` with a venue-source `GapStart` not yet closed by a `Live` (the core's link
    /// dead-man keeps the same window), with the stream word that opened it and when ([`Self::gap_open`]).
    /// Closing a pump closes the window with it ([`Self::end_gap`]), so the core never holds one for a
    /// stream nobody listens to any more. Keyed by text, as [`Self::labels`]: the sink's text verbs write
    /// both (`stream_status`, `data_delay`), never per tick.
    gaps: Mutex<HashMap<(String, String), (StreamWord, i64)>>,
    /// The sink the tap sits in front of ([`DataClientSinkPriceTap::new`] binds it, once): where [`Self::end_gap`] says `Live`.
    /// Unbound on a tap nobody wrapped (a test), where ending a gap only forgets it.
    sink: OnceLock<Arc<dyn DataClientSink>>,
    /// `Some` for a [`Self::labelled_quotes`] tap: the stream label the venue last sent per `(venue, symbol)`.
    labels: Option<Mutex<HashMap<(String, String), StreamDelay>>>,
    /// `true` for a [`Self::venue_clocked`] tap: a quote's age is counted from its VENUE time.
    venue_clocked: bool,
    /// The last TRADE PRINT per `(venue, symbol)` and when it arrived ([`Self::last_trade`]): a `Price` alert's
    /// fallback where the core holds no bar series of the pair (owner, 2026-11-15).
    trades: Mutex<ByKey<(f64, Instant)>>,
    /// `(venue, symbol)` of a PAPER engine's own symbol on a venue priced through its demo login
    /// (`crate::feeds::paper_quotes_through_demo`), each with the fold that turns its quotes into the paper book's
    /// bars and their sides ([`Self::set_paper_bars`], decision 0285).
    paper_bars: Mutex<ByKey<vike_tradehub_core::TickBarSynthesizer>>,
    /// Whether [`Self::paper_bars`] holds a fold ([`Self::labelled_any`]'s rule).
    paper_bars_any: AtomicBool,
}

impl PriceTap {
    /// **A tap that ages a QUOTE from the venue's own time, not from its arrival** (oanda). The tick carries both
    /// the venue's `ts` and the receiving machine's `local_timestamp`, so what it was already worth when it got here is
    /// `local_timestamp - ts`; the price is then usable for [`MAX_PRICE_AGE`] minus THAT. OANDA's REST first price
    /// (`crates/bridges/oanda/src/feed/bar/seed.rs`) arrives up to its bound old, and aged from arrival it would
    /// stay a door price for the whole [`MAX_PRICE_AGE`] after it: the door admitting on a price the core's
    /// price-only sweep (which ages by the venue's `ts`, `PriceOnlyConfig::max_price_age`) already calls stale. A
    /// stream tick arrives a few hundred ms old, so for it nothing moves. A tick with no `ts` or no `local_timestamp` is
    /// aged from arrival, as ever. Every other tap ages from arrival: a venue whose quote `ts` is the time of its
    /// last CHANGE (a quiet stock's NBBO) would otherwise be refused while its stream is live.
    pub fn venue_clocked() -> Self {
        Self { venue_clocked: true, ..Self::default() }
    }

    /// How old `quote` already was on arrival, on a [`Self::venue_clocked`] tap (zero on any other, and when
    /// either stamp is missing or the venue's clock reads ahead of ours).
    fn quote_age(&self, quote: &TickQuote) -> Duration {
        if !self.venue_clocked || quote.timestamp <= 0 || quote.local_timestamp <= 0 {
            return Duration::ZERO;
        }
        Duration::from_millis(u64::try_from(quote.local_timestamp - quote.timestamp).unwrap_or(0))
    }

    /// **A tap that prices from a two-sided quote of a stream the venue has LABELLED, whatever the label** (ibkr,
    /// decisions 0140 and 0174: an order MAY be priced off delayed data, the label is information and never a gate;
    /// it used to be `real_time_only`, which refused a delayed or frozen stream by name and so every new stock on
    /// an account with no real-time entitlement). The label is KEPT per `(venue, symbol)` and travels on to the
    /// core (the order's record and its `PRE-TRADE` line, `vike-core`'s `stamp_data_delay`): a real-time label
    /// when the venue serves real-time, which is what IBKR does for any class the account IS entitled to, so
    /// real-time is what prices wherever it exists. A trade print or a folded book never prices here, a
    /// one-sided or crossed quote is ignored, and [`Self::door_price`] answers "none yet" until the stream has a
    /// label at all (so a stream that never labels itself is never a price: fail-closed). Every other tap prices
    /// as it always did.
    ///
    /// ⚠ The price is only as old as its label says: a delayed one is about 15 minutes behind the market (IBKR's
    /// own figure; the tick states none) and a frozen one is the last value IBKR holds, from the close or earlier.
    /// What judges an order at such a mark (a market order's notional, the account exposure, an opted-in price
    /// collar) judges THAT price.
    pub fn labelled_quotes() -> Self {
        Self { labels: Some(Mutex::default()), ..Self::default() }
    }

    /// **What the control door asks** ([`crate::feeds::StrategyLaneCexWatcher::door_price`]): the latest price, or the
    /// reason there can be none. `Ok(None)` is "none yet" (retry); an `Err` is a refusal in words, which no tap
    /// produces now (the seam stays: the door and the facts source speak `Result`).
    ///
    /// **A lane twin's own symbol is "none yet" until the core was handed its mark.** The door reads a price
    /// here as "the engine can be judged at it", and the core routes a venue's quote, trade and book to the
    /// venue's DEFAULT engine (plus the labelled engines that admitted the symbol on demand), so the twin
    /// engine's own mounted symbol is priced in the twin only by the mark [`DataClientSinkPriceTap`] hands the core for it
    /// (`vike-core`'s `drain_market` mirrors a venue mark to every engine of the venue).
    ///
    /// # Errors
    /// None today.
    pub fn door_price(&self, venue: &str, symbol: &str) -> Result<Option<f64>, String> {
        let Some(key) = key_of(venue, symbol) else { return Ok(None) };
        let priced = self.labelled_price(venue, symbol);
        Ok(priced.filter(|_| !is_lane_twin_symbol(key) || self.marked(key)))
    }

    /// **When the price [`Self::door_price`] answers as `px` was MADE**, epoch ms on this node's clock: the venue's
    /// own time where the lane states one (a price that arrived `age` old is stamped `age` back, [`Self::note_aged`]),
    /// else its arrival. Asked WITH the price, so a newer tick of another price is never paired with it: `None` when
    /// the door has no price for the symbol now or holds another one. An admission carries it as its first mark's
    /// time (`vike_execution::SymbolAdmission::initial_mark_ms`).
    pub fn door_price_made_ms(&self, venue: &str, symbol: &str, px: f64) -> Option<i64> {
        let door = self.door_price(venue, symbol).ok().flatten()?;
        let at = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key_of(venue, symbol)?)
            .filter(|(p, _, _)| p.to_bits() == px.to_bits() && door.to_bits() == px.to_bits())
            .map(|(_, at, _)| *at)?;
        let age = i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX);
        Some(vike_model::now_ms().saturating_sub(age))
    }

    /// **The best bid and best ask the venue last stated for `(venue, symbol)`, as the control door asks for a
    /// post-only order's crossing check**, or `None` when the tap holds no REAL top of book: it has seen no
    /// two-sided quote or book of the symbol, the last one is older than [`MAX_PRICE_AGE`], or the symbol has no
    /// [`Self::door_price`] (a lane twin's own symbol before its mark, a labelled stream that has stated no label).
    /// ⚠ A tap that only saw trade prints holds a last price and no top, and a mid is never turned into a bid and
    /// an ask: the caller then leaves the judgement to the venue. A labelled-quotes stream (ibkr) counts only
    /// while its label says real-time, because a delayed or frozen quote is not the book an order meets.
    pub fn door_top(&self, venue: &str, symbol: &str) -> Option<(f64, f64)> {
        self.door_price(venue, symbol).ok().flatten()?;
        if let Some(labels) = &self.labels {
            let real_time = labels
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&(venue.to_string(), symbol.to_string()))
                .is_some_and(|delay| matches!(delay, StreamDelay::RealTime));
            if !real_time {
                return None;
            }
        }
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key_of(venue, symbol)?)
            .and_then(|(_, _, top)| *top)
            .filter(|(_, _, at)| at.elapsed() <= MAX_PRICE_AGE)
            .map(|(bid, ask, _)| (bid, ask))
    }

    /// Whether the tap handed the core a mark for `key` no longer ago than [`MAX_PRICE_AGE`].
    fn marked(&self, key: InstrumentKey) -> bool {
        self.marked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .is_some_and(|at| at.elapsed() <= MAX_PRICE_AGE)
    }

    /// Turn the mark of a LABELLED engine's own symbol on or off (decision 0198): the registry that holds the
    /// engine's lane (`TradeLeaseRegistry`) says `on` while a labelled engine of `venue` holds `symbol`'s lane open and `off`
    /// when none does, so a symbol nobody holds is never marked.
    pub fn set_labelled_mark(&self, venue: &str, symbol: &str, on: bool) {
        let Some(key) = key_of(venue, symbol) else { return };
        let mut labelled = self.labelled.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            labelled.insert(key);
        } else {
            labelled.remove(&key);
        }
        self.labelled_any.store(!labelled.is_empty(), Ordering::Release);
    }

    /// Turn the mark of a strategy MOUNT on a labelled account on or off (decision 0245): a mount works by candles
    /// and by ticks, and the core hands a venue's quote, trade and book to the venue's DEFAULT engine only, so the
    /// mounted engine's board was written at its bar closes and nothing between them (the 30-second risk clock
    /// skipped it as stale). Unlike [`Self::set_labelled_mark`] this mark stands aside while the venue states its
    /// own (`NATIVE_MARK_FRESH`, five seconds), so an engine never alternates between an exchange mark and a mid.
    pub fn set_mount_mark(&self, venue: &str, symbol: &str, on: bool) {
        let Some(key) = key_of(venue, symbol) else { return };
        let mut mounted = self.mounted.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            mounted.insert(key);
            self.mounted_any.store(true, Ordering::Release);
        } else {
            mounted.remove(&key);
            self.mounted_any.store(!mounted.is_empty(), Ordering::Release);
            drop(mounted);
            self.native.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        }
    }

    /// **Fold the quotes of `(venue, symbol)` into a paper book's bars, or stop** (the owner's ruling of 2026-11-16): the
    /// registry says `on` while a PAPER engine trades `symbol` on a venue whose paper book has no bar series of its own
    /// and is priced through the venue's demo login (`TradeLeaseRegistry::sync_paper_quotes`). Each bar is
    /// [`PAPER_BAR_INTERVAL`] wide, the mid's path with the bid's and the ask's beside it, so the book fills a buy on
    /// the ask and a sell on the bid (decision 0285). A fold switched off forgets its open window. Idempotent.
    pub fn set_paper_bars(&self, venue: &str, symbol: &str, on: bool) {
        let Some(key) = key_of(venue, symbol) else { return };
        let mut bars = self.paper_bars.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            bars.entry(key).or_insert_with(|| {
                vike_tradehub_core::TickBarSynthesizer::new(PAPER_BAR_INTERVAL.1)
            });
        } else {
            bars.remove(&key);
        }
        self.paper_bars_any.store(!bars.is_empty(), Ordering::Release);
    }

    /// The paper bar `quote` closes for `key` with its sides, when the pair is folded
    /// ([`Self::set_paper_bars`]) and the quote is two-sided and crosses into a new window. One load, no lock, for
    /// every quote of a node that folds none ([`Self::paper_bars_any`]). A quote with no venue time is placed at its
    /// arrival.
    pub(crate) fn paper_bar(
        &self,
        key: InstrumentKey,
        quote: &TickQuote,
    ) -> Option<(Bar, Option<vike_marketdata::BarSides>)> {
        if !self.paper_bars_any.load(Ordering::Acquire) {
            return None;
        }
        let mut bars = self.paper_bars.lock().unwrap_or_else(PoisonError::into_inner);
        if bars.is_empty() || !two_sided(quote) {
            return None;
        }
        let fold = bars.get_mut(&key)?;
        if quote.timestamp > 0 {
            fold.on_quote(quote)
        } else {
            fold.on_quote(&TickQuote { timestamp: vike_model::now_ms(), ..quote.clone() })
        }
    }

    /// Whether a [`Self::set_mount_mark`] key is `key`: one load and no lock while no labelled mount is switched on
    /// (the common case, [`Self::mounted_any`]), else the set's answer.
    fn is_mounted(&self, key: InstrumentKey) -> bool {
        self.mounted_any.load(Ordering::Acquire)
            && self.mounted.lock().unwrap_or_else(PoisonError::into_inner).contains(&key)
    }

    /// The venue stated its own mark for `key`: noted only for a [`Self::set_mount_mark`] key, so a
    /// tap with no labelled mount (the common case) takes no lock and writes nothing.
    fn note_native_mark(&self, key: InstrumentKey) {
        if self.is_mounted(key) {
            self.native.lock().unwrap_or_else(PoisonError::into_inner).insert(key, Instant::now());
        }
    }

    /// Whether a labelled MOUNT's `key` is marked now: switched on and the venue has not stated a mark
    /// of its own within [`NATIVE_MARK_FRESH`].
    fn marks_mount(&self, key: InstrumentKey) -> bool {
        self.is_mounted(key)
            && !self
                .native
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&key)
                .is_some_and(|at| at.elapsed() <= NATIVE_MARK_FRESH)
    }

    /// Whether `key` is a lane twin's own symbol ([`is_lane_twin_symbol`]), per message: `false` with no lock while
    /// the set holds no symbol of `key`'s venue ([`LANE_TWIN_VENUES`]), else the shared set asked once per key, and
    /// again only after it grew ([`LANE_TWIN_GROWN`]).
    fn is_lane_twin(&self, key: InstrumentKey) -> bool {
        if LANE_TWIN_VENUES.load(Ordering::Acquire) & venue_bit(key.venue) == 0 {
            return false;
        }
        let grown = LANE_TWIN_GROWN.load(Ordering::Acquire);
        let mut twins = self.twins.lock().unwrap_or_else(PoisonError::into_inner);
        if twins.0 != grown {
            *twins = (grown, ByKey::default());
        }
        *twins.1.entry(key).or_insert_with(|| is_lane_twin_symbol(key))
    }

    /// Whether the core is handed a mark for `key`: a lane twin's own symbol (by the rows read), a
    /// labelled engine's own symbol whose lane is held ([`Self::set_labelled_mark`]), or the symbol of a mount on a
    /// labelled account while the venue states no mark of its own ([`Self::set_mount_mark`]).
    pub(crate) fn marks_symbol(&self, key: InstrumentKey) -> bool {
        if self.is_lane_twin(key) {
            return true;
        }
        let held = self.labelled_any.load(Ordering::Acquire)
            && self.labelled.lock().unwrap_or_else(PoisonError::into_inner).contains(&key);
        held || self.marks_mount(key)
    }

    /// Whether a mark for `key` is due now (none yet, or the last one is [`TWIN_MARK_EVERY`] old),
    /// and if so, note it as handed over: the caller sends it.
    fn mark_due(&self, key: InstrumentKey) -> bool {
        let mut marked = self.marked.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = marked.entry(key);
        match slot {
            std::collections::hash_map::Entry::Occupied(mut held) => {
                if held.get().elapsed() < TWIN_MARK_EVERY {
                    return false;
                }
                held.insert(Instant::now());
            }
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(Instant::now());
            }
        }
        true
    }

    /// The price of a [`Self::labelled_quotes`] tap's stream: none until the stream has stated a label, then the
    /// last price whatever the label says. Any other tap's is its last price.
    fn labelled_price(&self, venue: &str, symbol: &str) -> Option<f64> {
        let Some(labels) = &self.labels else { return self.price(venue, symbol) };
        let labelled = labels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&(venue.to_string(), symbol.to_string()));
        labelled.then(|| self.price(venue, symbol)).flatten()
    }

    /// Whether a trade print or a folded book may price (not on a [`Self::labelled_quotes`] tap).
    fn marks_from_prints(&self) -> bool {
        self.labels.is_none()
    }

    /// The price one quote records: its mid, but on a labelled-quotes tap only when it is two-sided (finite, a
    /// positive bid, an ask not below it).
    fn quote_price(&self, quote: &TickQuote) -> Option<f64> {
        (self.labels.is_none() || two_sided(quote)).then(|| quote.mid())
    }

    /// Record the label of a quote stream (labelled-quotes taps; the first label and every change). A price noted
    /// under another label is forgotten: it is not this label's, and a delayed price must never be read under a
    /// real-time one the moment the stream is relabelled. A label that is not real-time is said once per change,
    /// in the operator's words (the order's own record and its `PRE-TRADE` line are the core's).
    fn note_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let Some(labels) = &self.labels else { return };
        if stream != StreamWord::Lane(StreamLabel::Quotes) {
            return;
        }
        let changed = labels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((venue.to_string(), symbol.to_string()), delay)
            != Some(delay);
        if changed {
            match delay {
                StreamDelay::RealTime => {}
                StreamDelay::Delayed { .. } => tracing::info!(
                    venue,
                    symbol,
                    "{venue} {symbol}: delayed data (about 15 minutes old): an order on it is priced off it \
                     and recorded as priced off delayed data (decision 0140; not a gate)"
                ),
                StreamDelay::Frozen => tracing::info!(
                    venue,
                    symbol,
                    "{venue} {symbol}: frozen data (the last value the venue holds, from the close or earlier): \
                     an order on it is priced off it and recorded as priced off frozen data (decision 0140; \
                     not a gate)"
                ),
            }
            self.forget(venue, symbol);
        }
    }

    /// **The last trade PRINT of `symbol` on `venue`** no older than [`MAX_PRICE_AGE`], whatever the tap prices by
    /// (a labelled-quotes tap records prints too): a `Price` alert compares against it where the core holds no bar
    /// series of the pair. `None` when the lane delivered no print in that time.
    pub fn last_trade(&self, venue: &str, symbol: &str) -> Option<f64> {
        self.trades
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key_of(venue, symbol)?)
            .filter(|(_, at)| at.elapsed() <= MAX_PRICE_AGE)
            .map(|(px, _)| *px)
    }

    /// A price for `symbol` on `venue` no older than [`MAX_PRICE_AGE`], or `None` if the pump has
    /// delivered none (in that time).
    pub fn price(&self, venue: &str, symbol: &str) -> Option<f64> {
        self.price_at(venue, symbol, Instant::now())
    }

    fn price_at(&self, venue: &str, symbol: &str, now: Instant) -> Option<f64> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key_of(venue, symbol)?)
            .filter(|(_, at, _)| now.saturating_duration_since(*at) <= MAX_PRICE_AGE)
            .map(|(px, _, _)| *px)
    }

    /// A price noted now with no top, as a trade print notes one (the tests' door into the table).
    #[cfg(test)]
    fn note(&self, key: InstrumentKey, px: f64) {
        self.note_at(key, px, Instant::now(), None);
    }

    /// [`Self::note`] for a price that was already `age` old on arrival: it is stamped `age` ago, so
    /// [`Self::price`] gives it up `age` sooner. A price already past [`MAX_PRICE_AGE`] on arrival is
    /// never noted (it would be no price at once, and must not replace a younger one). `top` is the
    /// TWO-SIDED best bid and best ask the same tick stated, when it stated both ([`Self::door_top`]).
    fn note_aged(&self, key: InstrumentKey, px: f64, age: Duration, top: Option<(f64, f64)>) {
        if age > MAX_PRICE_AGE {
            return;
        }
        let now = Instant::now();
        self.note_at(key, px, now.checked_sub(age).unwrap_or(now), top);
    }

    /// One insert under the one lock this tap always took: a `top` replaces the kept one, `None` (a trade print)
    /// leaves it as it was, with its own stamp.
    fn note_at(&self, key: InstrumentKey, px: f64, at: Instant, top: Option<(f64, f64)>) {
        if px.is_finite() && px > 0.0 {
            let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = last.entry(key).or_insert((px, at, None));
            slot.0 = px;
            slot.1 = at;
            if let Some((bid, ask)) = top {
                slot.2 = Some((bid, ask, at));
            }
        }
    }

    /// Whether the venue's own socket has a gap open for `symbol` right now: the core's link dead-man holds a
    /// window for it that only a `Live` closes ([`Self::end_gap`] is the close that sends it).
    pub fn gap_open(&self, venue: &str, symbol: &str) -> bool {
        self.gap_since(venue, symbol).is_some()
    }

    /// When (epoch ms) the open venue gap for `symbol` began, `None` when no gap is open ([`Self::gap_open`]).
    pub fn gap_since(&self, venue: &str, symbol: &str) -> Option<i64> {
        self.gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|(_, at_ts_ms)| *at_ts_ms)
    }

    /// **The pump of `symbol` was closed, so its gap is over: say `Live` for it** to the sink the tap sits in
    /// front of, and forget the gap. The core's link dead-man keeps a window per `(venue, symbol, source)` from a
    /// venue `GapStart` until a venue `Live` (`crates/vike-execution/src/link_deadman.rs`), and a stream whose pump
    /// nobody listens to any more will never say it: left open, the window trips after its grace (cancel and a
    /// HALT of the whole venue) for a symbol no account admitted. The `Live` carries the stream word and the gap
    /// time the `GapStart` did, and nothing is sent for a symbol with no gap open. A no-op without a bound sink.
    ///
    /// ⚠ Call it AFTER the lane is closed (an unsubscribed pump cannot open a new gap behind the `Live`), and
    /// before [`Self::forget`], which clears the gap without telling anyone.
    pub fn end_gap(&self, venue: &str, symbol: &str) {
        let gap = self
            .gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(venue.to_string(), symbol.to_string()));
        if let (Some((stream, at_ts_ms)), Some(sink)) = (gap, self.sink.get()) {
            sink.stream_status(
                venue,
                symbol,
                stream,
                StreamStatus::Live { gap_started_timestamp_ms: Some(at_ts_ms) },
            );
        }
    }

    /// The pump of `symbol` was closed: drop its price and any gap it left open (a re-subscribe starts from
    /// none of either). A pump closed under an open gap goes through [`Self::end_gap`] first, which tells the core.
    pub fn forget(&self, venue: &str, symbol: &str) {
        if let Some(key) = key_of(venue, symbol) {
            self.last.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
            self.trades.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
            self.marked.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
            self.twins.lock().unwrap_or_else(PoisonError::into_inner).1.remove(&key);
        }
        let words = (venue.to_string(), symbol.to_string());
        self.gaps.lock().unwrap_or_else(PoisonError::into_inner).remove(&words);
    }

    /// Follow the window the core's link dead-man keeps for the venue source: a `GapStart` opens it, a
    /// `Live` closes it, `Stale` moves nothing, and the strat-link and trade-link words are other sources.
    pub(crate) fn note_status(
        &self,
        venue: &str,
        symbol: &str,
        stream: StreamWord,
        status: StreamStatus,
    ) {
        if DeadManLinkSource::of(stream) != DeadManLinkSource::Venue {
            return;
        }
        let key = (venue.to_string(), symbol.to_string());
        let mut gaps = self.gaps.lock().unwrap_or_else(PoisonError::into_inner);
        match status {
            // The FIRST word and time of an outage stay (the core's window is not moved by a repeat either).
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => {
                gaps.entry(key).or_insert((stream, at_ts_ms));
            }
            StreamStatus::Live { .. } => {
                gaps.remove(&key);
            }
            StreamStatus::Stale { .. } => {}
        }
    }
}

/// A [`DataClientSink`] that records prices into a [`PriceTap`] and forwards everything to `inner`.
pub(crate) struct DataClientSinkPriceTap {
    inner: Arc<dyn DataClientSink>,
    tap: Arc<PriceTap>,
    /// The core's bar lane, where a paper bar folded from quotes goes ([`PriceTap::set_paper_bars`]); `None` on a
    /// sink that hands the core none.
    bars: Option<vike_execution::BarSender>,
}

impl DataClientSinkPriceTap {
    /// Wrap `inner`, recording into `tap`. The tap learns `inner` too, once, so closing a pump under an open
    /// gap can say `Live` where the gap was said ([`PriceTap::end_gap`]).
    pub(crate) fn new(inner: Arc<dyn DataClientSink>, tap: Arc<PriceTap>) -> Self {
        let _ = tap.sink.set(Arc::clone(&inner));
        Self { inner, tap, bars: None }
    }

    /// This sink handing the core the paper bars its tap folds ([`PriceTap::set_paper_bars`]) on `bars`.
    pub(crate) fn with_bars(mut self, bars: vike_execution::BarSender) -> Self {
        self.bars = Some(bars);
        self
    }

    /// **A lane twin's own symbol is priced in its engine by the throttled TOP OF BOOK**, handed to the core
    /// beside the tick on the conflating mark lane. `vike-core` routes a venue's quote, trade and book to the
    /// venue's DEFAULT engine and to the labelled engines holding a symbol admitted on demand
    /// (`CoreCold::admitted_fanout`), and the twin's own symbol is the mounted one: no tick of it ever reached
    /// the twin's price board, so an order there was judged with no price (a market order at notional zero, every
    /// cap passing; a limit order against itself). The lane mirrors to every engine of the venue
    /// (`drain_market`), and the same lane prices a position the twin holds. Throttled to [`TWIN_MARK_EVERY`];
    /// nothing for any other symbol but a LABELLED engine's own symbol while the engine holds its lane (decision
    /// 0198, [`PriceTap::marks_symbol`]): the same reason, the same lane, the same rules for a bad frame.
    ///
    /// ⚠ **The BID and the ASK, never a mid** (owner, 2026-11-15; decision 0208's amendment): the core files them
    /// as a side-aware quote (`DataClientSink::top_of_book_tick`), so a long is valued at the bid and a short at
    /// the ask, and a stop on the symbol triggers on its side (a sell on the bid, a buy on the ask). Only a quote
    /// or a folded book carries a top; a trade print hands the core nothing here.
    ///
    /// Called AFTER the tick is forwarded and BEFORE the price is recorded, so a price the door reads is behind
    /// both of them (the module's forward-first rule).
    ///
    /// ⚠ **Only a usable top is handed over** (review r2 re-review): finite, a positive bid and an ask not below
    /// it ([`two_sided`]'s rule), so a one-sided frame never prices the twin while the door still holds the
    /// previous good price; the throttle is spent only by a top that is sent. (`DataClientSink::top_of_book_tick`
    /// reports no outcome, so "handed over" is all the tap can know: a full ingest queue delays the top to the
    /// next publish.)
    ///
    /// ⚠ **The top's time is the venue's when the tick has one, else its arrival.** Binance's raw `@bookTicker`
    /// carries no event time (`decode_book_ticker`: `ts` 0), and the core's price-only sweep ages a price by
    /// that stamp (`price_only_basis`, bound [`MAX_PRICE_AGE`]): a 0 is a price from 1970, so a live, ticking
    /// twin read as stale for good, its engine was skipped by the margin call and (node-wide) the drawdown
    /// latch, and the door, which ages by arrival, called the same price fresh.
    fn mark_lane_twin(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        if bid.is_finite()
            && ask.is_finite()
            && bid > 0.0
            && ask >= bid
            && self.tap.marks_symbol(key)
            && self.tap.mark_due(key)
        {
            let ts = if ts > 0 { ts } else { vike_model::now_ms() };
            self.inner.top_of_book_tick(key, bid, ask, ts);
        }
    }
}

impl DataClientSink for DataClientSinkPriceTap {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.inner.seed_bars(key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.close_bar(key, bar);
    }
    // A fill goes on whole: the default would hand the inner sink its closes one by one.
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.inner.fill_bars(key, bars);
    }
    // A trade-count bar's close goes on beside it (decision 0315): the defaults would drop it into the time verbs.
    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        self.inner.seed_count_bars(key, bars, closes);
    }
    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.inner.close_count_bar(key, bar, close_ms);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.forming_bar(key, bar);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.tap.note_native_mark(key);
        self.inner.mark_tick(key, px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.inner.bar_close_tick(key, px, ts);
    }
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        self.inner.top_of_book_tick(key, bid, ask, ts);
    }
    vike_data::forward_l2_snapshot!(inner);
    // ⚠ **FORWARD FIRST, THEN RECORD, in the three verbs that carry a price.** The door treats a price in this tap
    // as "the engine can be judged at it" (an opening order on a symbol with a feed is held until one exists),
    // and the core folds its ingest queue in order: a tick handed to `inner` BEFORE the price is recorded is
    // ahead of any command the door sends after it sees the price. Recording first left a window in which the
    // door saw the price, sent the order, and the order folded before the tick: an engine with no mark for the
    // symbol (a lane twin's own symbol, whose admission cannot carry the mark) judges a market order at a
    // zero notional and every cap passes it. The price to record is read BEFORE the tick is moved.
    // The tap's tables are looked up by `key` itself (`ByKey`): no text is built or hashed per message.
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        let (px, ts, age) =
            (self.tap.quote_price(&quote), quote.timestamp, self.tap.quote_age(&quote));
        let markable = two_sided(&quote);
        // The best bid and ask this quote states, read BEFORE the tick is moved: the door's post-only check
        // meets them ([`PriceTap::door_top`]); a one-sided quote states no top.
        let top = markable.then_some((quote.bid, quote.ask));
        // A paper book's bar closes BEFORE the quote that closed it is forwarded (`vike_tradehub_core::TickSink`'s
        // order): the fill uses the quotes that stood through the window.
        if let Some(bars) = &self.bars
            && let Some((bar, sides)) = self.tap.paper_bar(key, &quote)
        {
            // the bar's names are typed here, where they enter the bar lane; a venue word this build does not
            // know is refused in its words (a paper book's pair is a roster venue's, so this is not expected)
            let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
            match vike_model::SeriesKey::from_words(venue, symbol, PAPER_BAR_INTERVAL.0) {
                Ok(series) => {
                    let sides = sides.map(Box::new);
                    let _ = bars.close(vike_execution::BarUpdate {
                        venue: series.instrument.venue,
                        symbol: series.instrument.symbol,
                        interval: series.interval,
                        bar,
                        sides,
                        lane: vike_execution::SeriesLaneNo::NONE,
                    });
                }
                Err(refusal) => {
                    tracing::warn!("a paper book's bar was refused: {}", refusal.rendered());
                }
            }
        }
        self.inner.quote(key, quote);
        if let Some((bid, ask)) = top {
            self.mark_lane_twin(key, bid, ask, ts);
        }
        if let Some(px) = px {
            // The door sizes a LIVE twin's priceless order at this price: for the twin's own symbol a one-sided
            // quote's half mid is not recorded either (every other symbol records what it always did).
            if markable || !self.tap.is_lane_twin(key) {
                self.tap.note_aged(key, px, age, top);
            }
        }
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let px = trade.price;
        self.inner.trade(key, trade);
        // one arrival time for both tables, read once
        let at = Instant::now();
        // A print states no top: it is never the lane's price (`mark_lane_twin`), only the door's.
        if self.tap.marks_from_prints() {
            self.tap.note_at(key, px, at, None);
        }
        // The last print, for a `Price` alert on a pair the core holds no bar series of (`PriceTap::last_trade`).
        if px.is_finite() && px > 0.0 {
            self.tap.trades.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (px, at));
        }
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        // The best bid and ask are read ONCE: the mid is `L2Book::mid`'s own `(bid + ask) / 2` (`Some` for a
        // two-sided book), and a locked-or-crossed or non-positive book states no real top.
        let (mid, top) = match (self.tap.marks_from_prints(), book.best_bid(), book.best_ask()) {
            (true, Some(bid), Some(ask)) => (
                Some((bid.price + ask.price) / 2.0),
                (bid.price > 0.0 && ask.price >= bid.price).then_some((bid.price, ask.price)),
            ),
            _ => (None, None),
        };
        self.inner.book(key, book);
        if let Some((bid, ask)) = top {
            // a book carries no time: `0` is stamped with the clock's reading, read only for a top that is handed over
            self.mark_lane_twin(key, bid, ask, 0);
        }
        if let Some(mid) = mid {
            self.tap.note_at(key, mid, Instant::now(), top);
        }
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.inner.book_update(key, update);
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.tap.note_status(venue, symbol, stream, status);
        self.inner.stream_status(venue, symbol, stream, status);
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.tap.note_delay(venue, symbol, stream, delay);
        self.inner.data_delay(venue, symbol, stream, delay);
    }
    fn funding(&self, key: InstrumentKey, funding: vike_marketdata::FundingRate) {
        self.inner.funding(key, funding);
    }
}

#[path = "price_tap_tests.rs"]
#[cfg(test)]
mod price_tap_tests;
