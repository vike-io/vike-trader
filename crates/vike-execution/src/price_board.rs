//! PriceBoard — per-(venue, symbol) multi-source price cells + the side-aware read-side
//! resolver (Rust-native surface, no Python twin; chain semantics source-verified against
//! a reference portfolio engine's price lookup).
//!
//! WRITE side (hot fold): each mark write-site also stores `(px, ts)` into the matching source
//! slot — plain field stores, no logging, no reads; non-positive or NaN prices are ignored.
//! READ side (cold paths only — snapshot publish, sweeps, timers): [`PriceBoard::resolve`] walks
//! the chain below, and `note` keeps the per-venue missing-price set, warning once per episode.
//! Deliberately NOT serialized: the board sits outside `EngineSnapshot`, so the journal
//! determinism-fence hash is untouched.
//!
//! # THE VALUATION LAW — what each slot means and who fills it
//!
//! The chain is ordered by how closely a price answers "what is this position worth to me RIGHT
//! NOW, if I had to act on it"; a slot is consulted only when every slot above it is absent or
//! stale, so the ordering IS the law:
//!
//! | rung | slot | meaning | producers |
//! |------|------|---------|-----------|
//! | 1 | `mark` | the VENUE's own mark/index price — the number its liquidation and funding engines key off. It YIELDS to a fresh side quote stamped more than [`crate::DEFAULT_MARK_STALENESS_MS`] after it, so a mark nothing refreshes cannot freeze the price under live quotes | crypto perps' mark streams: binance-family `@markPrice@1s`, bybit `tickers.markPrice`, okx `mark-price`, hyperliquid `activeAssetCtx.markPx` default ON; aster `@markPrice@1s` default OFF (grammar unverified — opt in with a `venue.aster.mark_streams = 1` row); a `venue.<venue>.mark_streams = 0` row turns one off. ALSO, on ANY venue: a fill's `mark_price` and a reconcile pass's `ExecReport::position_mark_price` (`apply_snapshot`) |
//! | 2 | `bid`/`ask` | the live top of book, SIDE-AWARE: a LONG at the BID, a SHORT at the ASK (the side it would cross to exit), so the spread is booked against the position, never for it (owner, 2026-11-15: never the mid) | any subscribed quote/BBO or L2 feed (`set_quote`); and the node's price tap's throttled top of book for a symbol whose engine hears no tick of it (a lane twin's or a labelled account's own symbol, decision 0208), on every engine of the venue |
//! | 3 | `last_trade` | the last traded price: real and recent, but one-sided | any subscribed trade feed, including one a chart asked for (`ensure_trade_feed_on`) |
//! | 4 | `bar_close` | the last completed candle's close — LOWEST by design, up to a whole bar old; the last resort, not a mark | every kline feed, every venue. ALSO the price an admission's `initial_mark` seeds (`Engine::seed_initial_mark`): a price the node SAW, the weakest the engine holds, so the first quote, trade or mark replaces it (in rung 1 it never aged and outranked every quote of a venue that states no mark) |
//! | 5 | LAST-KNOWN | not a slot: rungs 1-4 walked AGAIN with the freshness gate RELAXED. Opt-in (`PriceBoardConfig::stale_fallback`, OFF by default) and surfaced as [`PriceBoardResolution::Stale`], never as a fresh [`PriceBoardResolution::Priced`] | the highest-priority surviving slot of rungs 1-4, or with [`PriceBoardConfig::last_known_by_recency`] the newest one |
//!
//! Freshness is per-rung and OFF by default ([`PriceBoardConfig`]'s max-age fields are all `None`), so
//! under the default cfg nothing is ever stale and rung 5 is unreachable. [`PriceBoard::classify`]
//! is the ONE place fresh-vs-stale-vs-missing is decided; `resolve` and the missing/stale operator
//! queries project from it. [`PriceBoard::classify_closed_bar`] is that walk for a reader that knows
//! the width of the symbol's bars (a live core's held release): the bar-close rung, stamped with its
//! bar's open, aged from the bar's close.
//!
//! The candle close sits at the TAIL deliberately: when kline feeds wrote into `mark`, a stale
//! candle OUTRANKED a live quote and trade. So a venue with no venue mark but a quote or trade feed
//! (alpaca, IBKR, binance spot, an aster perp not opted into its mark stream, any perp with
//! `mark_streams = 0`) is valued at the live side-aware quote or the last trade — toward the price
//! the position could actually be exited at.
//!
//! # The board is NOT the account mark, but it holds the account mark's last price
//!
//! Every rung write here is UNCONDITIONAL: slots are source-tagged, so a candle close and a venue mark
//! can both land without either destroying the other. The ACCOUNT MARK (`Engine::account_mark`) is the opposite
//! shape — ONE untagged scalar per symbol, read by `LiveBroker.price`'s hooks without a price of their own, the
//! published `CoreSnapshot::marks` and the fallbacks — and its precedence rule lives in [`crate::MarkSource`]. Do not
//! reimplement it in the resolver: a freshness predicate on this board is how a first fix ended up bypassable by
//! every lane not calling it.
//!
//! # One price, one store (decision 0309 as amended 2026-12-02)
//!
//! A bar's close and a tick's price are written into THIS board alone: the rung the resolver walks, and the cell's
//! [`LastPrice`], the account mark's last price that was no venue mark (its price, its source and the core clock it
//! was written at). The account's own slot (`Account.marks`) keeps the venue's marks and the order the keys first
//! took a price in, and the account mark is a view over the two: `MarkSource`'s law applied at READ, in closed form
//! (`Account::mark_over`). A venue mark through its engine door (`Engine::write_venue_mark`) clears the cell's
//! [`LastPrice`], so what the cell holds was written after the slot's venue mark, at the latest core clock any of it
//! was written at.
//!
//! - **A bar's close**: `Engine::write_bar_close`, at the cell index its caller kept from the key's last close
//!   ([`BarCloseSlots`]), then the engine's valuation table caught up when the write found or made its cell (the
//!   "Every write that makes a cell says so" bullet below). The closed-bar lane (a moment's closing
//!   price), a tick lane's bar close and the mirror onto a venue's other accounts all call it. An admission's seed
//!   (`Engine::seed_initial_mark`) is not a bar close: it states a `TradeTick` last price and the board's weakest rung.
//! - **A tick's price**: `Engine::write_tick`, this board's quote or last-trade rung ([`TickPrice`]) and the last
//!   price at the tick's mid (a print's price), at the cell index the tick row kept. Every reader after the tick
//!   arrives (a paper book's fills on it, a stop it fires, the strategies) reads one price.
//! - **The mirror onto a venue's other accounts** (a multi-account core): a tick's mid reaches their cells as a last
//!   price alone, never as a quote rung (their resolver does not move), each at the cell index its engine's mirror
//!   kept (`Engine::write_last_price_slot`).
//!
//! # Every write that makes a cell says so
//!
//! A cell's index is what the engine's dense valuation table holds (`Engine::sync_valuation_slots`), so a write that
//! makes a cell (or, through a kept index, finds its cell again after the layout moved) moves that table's key. Each
//! setter returns whether it did, and its caller syncs the table then: [`PriceBoard::set_bar_close_slot`] whether it
//! FOUND its cell rather than writing at its kept index, the by-key ones ([`PriceBoard::set_mark`],
//! [`PriceBoard::set_quote`], [`PriceBoard::set_last_trade`], [`PriceBoard::set_bar_close`], [`PriceBoard::set_last`])
//! whether they MADE it, [`PriceBoard::set_last_slot`] whether it made it too, and [`PriceBoard::forget`]'s caller always. So the closed-bar lane, which writes at its kept
//! index, pays no comparison of the table's key per bar. The tick lane's kept-index writers
//! ([`PriceBoard::set_quote_slot`], [`PriceBoard::set_last_trade_slot`]) say nothing and their door syncs nothing
//! (`Engine::write_tick`'s doc says why).

use indexmap::{IndexMap, IndexSet};
use std::hash::BuildHasherDefault;
use vike_marketdata::WordHash;
use vike_model::InstrumentKey;

/// Cells up to which a board lookup scans instead of hashing: below it a scan is a few handle
/// compares, past it the scan is the dearer side. Not a limit: the board holds any number.
const LINEAR_SCAN_CELLS: usize = 8;

/// Where a key's last bar close was written by `Engine::write_bar_close` (the module doc's "One price, one store"),
/// with the layout stamp it was found at: the default, no index, for a caller that keeps none.
#[derive(Debug, Clone, Copy, Default)]
pub struct BarCloseSlots {
    /// The board cell's index and its generation ([`PriceBoard::set_bar_close_slot`]).
    pub cell: Option<(u64, usize)>,
}

/// Where `Engine::account_mark_kept` found a key's account mark, kept by its caller (a mount's broker keeps one) so the
/// next read of that key goes to both entries by index: the key, its board cell's index with the generation it was
/// found at, and the index of its provenance entry in the account's mark slot (`Account::mark_over_at`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountMarkSlots {
    pub(crate) key: InstrumentKey,
    pub(crate) cell: (u64, usize),
    pub(crate) meta: usize,
}

/// The account mark's last price that was no venue mark (the module doc's "One price, one store"): a bar's close, a
/// tick's mid or print, an admission's seed. `at` is the CORE clock, the latest any write since the slot's last venue
/// mark was stamped at, so `MarkSource`'s law reads it in closed form (`Account::mark_over`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LastPrice {
    pub px: f64,
    pub at: i64,
    pub source: crate::MarkSource,
}

/// What a tick says the price of its pair is (`Engine::write_tick`): a quote's two sides, or a trade print's price.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TickPrice {
    /// A quote, or a book's top: the board's quote rung, the account mark's last price at the mid.
    Quote { bid: f64, ask: f64 },
    /// A trade print: the board's last-trade rung, the account mark's last price at the price.
    Trade(f64),
}

/// One (venue, symbol)'s last-known price per source. `(px, ts)` — ts is the producer's
/// timestamp (ms) where the lane carries one, else the dispatch clock.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PriceBoardCell {
    pub mark: Option<(f64, i64)>,
    pub bid: Option<(f64, i64)>,
    pub ask: Option<(f64, i64)>,
    pub last_trade: Option<(f64, i64)>,
    pub bar_close: Option<(f64, i64)>,
    /// The account mark's last price that was no venue mark, written since the slot's last venue mark (`None`: none
    /// was). No resolver rung reads it.
    pub last: Option<LastPrice>,
}

impl PriceBoardCell {
    /// File `px`, stamped `now` (the core clock), as the cell's [`LastPrice`]: the account mark slot's guard (a price
    /// that is not finite and positive is refused, `Account::set_mark_from`), the time the latest of the writes since
    /// the slot's last venue mark. Returns whether the cell held no last price before (the account's cold step,
    /// `Account::note_mark_key`).
    ///
    /// `inline(always)`: every mark write files its last price here; F0 2026-12-08, this crate's and vike-paper's 17
    /// marks made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    fn note_last(&mut self, px: f64, source: crate::MarkSource, now: i64) -> bool {
        if !(px > 0.0 && px < f64::INFINITY) {
            return false;
        }
        match &mut self.last {
            Some(last) => {
                *last = LastPrice { px, at: last.at.max(now), source };
                false
            }
            None => {
                self.last = Some(LastPrice { px, at: now, source });
                true
            }
        }
    }

    /// The instant the bar close `px` of a bar opened at `open`, `bar_ms` wide, became this cell's price: the bar's
    /// close (`vike_marketdata::interval::bar_close`), but never after the core clock its write stamped the cell's
    /// [`LastPrice`] at (a forming bar's close is the price of that instant, a bar heard late is no fresher than its
    /// hearing) and never before `open`. `open` itself, as the rung is stamped, when the cell's last price is not that
    /// close (a later tick, a venue mark, an admission's seed) or the width is 0.
    ///
    /// How often: once per [`PriceBoard::classify_closed_bar`].
    fn bar_closed_at(&self, px: f64, open: i64, bar_ms: i64) -> i64 {
        match self.last {
            Some(last)
                if last.source == crate::MarkSource::BarClose
                    && last.px.to_bits() == px.to_bits() =>
            {
                vike_marketdata::interval::bar_close(open, bar_ms).min(last.at).max(open)
            }
            _ => open,
        }
    }
}

/// Which source priced a resolution — surfaced to snapshot views for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSource {
    Mark,
    Bid,
    Ask,
    LastTrade,
    BarClose,
}

impl PriceSource {
    /// Every source, in the resolver's rung order.
    pub const ALL: [PriceSource; 5] = [
        PriceSource::Mark,
        PriceSource::Bid,
        PriceSource::Ask,
        PriceSource::LastTrade,
        PriceSource::BarClose,
    ];

    /// The source's word, as the observe frame carries it beside a priced position
    /// (`vike_tradehub_client::wire::PositionViewWire::mark_source`); [`Self::from_word`] reads it back.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            PriceSource::Mark => "mark",
            PriceSource::Bid => "bid",
            PriceSource::Ask => "ask",
            PriceSource::LastTrade => "last_trade",
            PriceSource::BarClose => "bar_close",
        }
    }

    /// The source a word names, or `None` for a word this build does not know.
    #[must_use]
    pub fn from_word(word: &str) -> Option<PriceSource> {
        Self::ALL.into_iter().find(|s| s.as_str() == word)
    }
}

// The observe wire's `PositionViewWire::mark_source` holds it as a `vike_model::Named` (its word, or one kept).
vike_model::named_word! {
    PriceSource => PriceSource::from_word, |s: &PriceSource| s.as_str();
}

/// Outcome of a read-side price resolution. `Missing` is a first-class answer — callers decide
/// skip/zero and feed it back through [`PriceBoard::note`].
///
/// `Stale` is the last-known floor (rung 5): a real price past its freshness window, returned ONLY
/// when the caller opted into [`PriceBoardConfig::stale_fallback`]. DISTINCT from `Priced` so a consumer
/// can tell fresh from stale, with the same `(px, source, ts)` so "any price beats zero" can use
/// it uniformly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PriceBoardResolution {
    Priced { price: f64, source: PriceSource, timestamp: i64 },
    Stale { price: f64, source: PriceSource, timestamp: i64 },
    Missing,
}

/// Freshness classification of a (venue, symbol) cell — the ONE decision [`PriceBoard::classify`]
/// makes. Unlike [`PriceBoardResolution`] it ignores [`PriceBoardConfig::stale_fallback`] and ALWAYS reports fresh,
/// stale or absent, so an operator query sees "priced but stale" even when valuation does not
/// fall back to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MarkStatus {
    /// A price within its freshness window (rungs 1-4 respecting `*_max_age_ms`).
    Fresh { price: f64, source: PriceSource, timestamp: i64 },
    /// No fresh price, but a last-known value survives on some slot (rung 5). `age_ms` is how far
    /// past `now_ms` the value's `ts` sits (≥ 0; 0 for a value stamped in the future).
    Stale { price: f64, source: PriceSource, timestamp: i64, age_ms: i64 },
    /// No usable price at all — the cell is unknown or every slot is empty/dead.
    Missing,
}

/// Resolver knobs. Defaults are permissive (mark enabled, no freshness limits) so adopting
/// the resolver is behavior-preserving until a caller opts into tighter windows.
#[derive(Debug, Clone, Copy)]
pub struct PriceBoardConfig {
    pub use_mark: bool,
    pub mark_max_age_ms: Option<i64>,
    pub quote_max_age_ms: Option<i64>,
    pub trade_max_age_ms: Option<i64>,
    pub bar_max_age_ms: Option<i64>,
    /// Opt-in last-known floor (rung 5): when `true`, a cell whose every slot aged out resolves
    /// [`PriceBoardResolution::Stale`] with the freshest surviving price instead of [`PriceBoardResolution::Missing`].
    /// INERT under the permissive default cfg (no freshness windows ⇒ nothing is ever stale).
    pub stale_fallback: bool,
    /// Which slot the LAST-KNOWN walk (rung 5, [`PriceBoard::classify`]'s second pass) reports when no rung
    /// is fresh: `false` (the default) the highest-priority slot holding any value, `true` the slot with the
    /// NEWEST timestamp (ties to the higher rung). The priority answer can be old news: a venue mark written
    /// by a reconcile pass last night outranks the quote that ticked a minute ago. Only the walk that finds
    /// nothing fresh reads it, so the fresh path is untouched; it is set where a stale value must be the
    /// best one the board holds (the risk clock's view of a stale engine, `vike_core`'s
    /// `CoreThread::price_only_basis`), and nowhere else.
    pub last_known_by_recency: bool,
}

impl Default for PriceBoardConfig {
    fn default() -> Self {
        PriceBoardConfig {
            use_mark: true,
            mark_max_age_ms: None,
            quote_max_age_ms: None,
            trade_max_age_ms: None,
            bar_max_age_ms: None,
            stale_fallback: false,
            last_known_by_recency: false,
        }
    }
}

impl PriceBoardConfig {
    /// Whether a resolution under this config can depend on the clock: some rung has a freshness window. With none
    /// (the default, every backtest's) `fresh` never reads `now_ms` and the last-known walk's age is dropped by the
    /// projection (`PriceBoard::resolve`), so one board and one account valued at two clocks give the same bits.
    #[inline]
    pub fn reads_clock(&self) -> bool {
        self.mark_max_age_ms.is_some()
            || self.quote_max_age_ms.is_some()
            || self.trade_max_age_ms.is_some()
            || self.bar_max_age_ms.is_some()
    }
}

/// One resolver rung: the slot's `(px, ts)`, its freshness window, and the source it labels.
type Rung = (Option<(f64, i64)>, Option<i64>, PriceSource);

#[inline]
fn fresh(slot: Option<(f64, i64)>, max_age: Option<i64>, now_ms: i64) -> Option<(f64, i64)> {
    let (px, ts) = slot?;
    match max_age {
        Some(a) if now_ms - ts > a => None,
        _ => Some((px, ts)),
    }
}

#[derive(Debug)]
pub struct PriceBoard {
    /// instrument -> cell, insertion-ordered like every other venue-keyed map here. Every door takes the typed
    /// [`InstrumentKey`] (a caller holding text builds one once, at its own door), so a lookup reads no text: a
    /// scan comparing keys, past `LINEAR_SCAN_CELLS` the key's hash, the venue's byte and the symbol's stored hash
    /// (`WordHash`, seedless: the names are this process's own).
    cells: IndexMap<InstrumentKey, PriceBoardCell, BuildHasherDefault<WordHash>>,
    /// The stamp of the cells' layout: new at construction and whenever a cell leaves the board ([`Self::forget`],
    /// which shifts every later cell down one index), drawn from one counter for the process, so no other board and no
    /// earlier layout of this one shows it. With the cell count, what tells a holder of cached cell indices (`Engine`'s
    /// valuation slots, the closed-bar lane's kept cell) that they may have moved. Cells are otherwise only appended.
    generation: u64,
    /// The instruments that failed to resolve (maintained by `note`), in the order they first missed.
    missing: IndexSet<InstrumentKey, BuildHasherDefault<WordHash>>,
}

impl Default for PriceBoard {
    fn default() -> Self {
        PriceBoard {
            cells: IndexMap::default(),
            generation: next_generation(),
            missing: IndexSet::default(),
        }
    }
}

/// The next `PriceBoard::generation`: one counter for the process (`Relaxed`: only uniqueness is asked of it).
fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl PriceBoard {
    /// `false` for zero, negative, and NaN — the shared dead-price guard.
    #[inline]
    fn live(px: f64) -> bool {
        px > 0.0
    }

    /// Where `key`'s cell sits: a scan comparing keys up to `LINEAR_SCAN_CELLS` (an engine with its one mounted
    /// symbol, every venue mount), past it the key's hash (an engine that admitted symbols, decision 0173, whose scan
    /// would run per open position per valuation). No text is read: two handles of one text are one entry, and two
    /// texts differ in their hashes.
    #[inline]
    pub(crate) fn cell_index(&self, key: InstrumentKey) -> Option<usize> {
        if self.cells.len() <= LINEAR_SCAN_CELLS {
            self.cells.keys().position(|&k| k == key)
        } else {
            self.cells.get_index_of(&key)
        }
    }

    /// The cell every `set_*` writes, made on first sight ([`Self::insert_cell`]), and whether it was made (the module
    /// doc's "Every write that makes a cell says so").
    #[inline]
    fn cell_mut(&mut self, key: InstrumentKey) -> (&mut PriceBoardCell, bool) {
        match self.cell_index(key) {
            Some(at) => (self.found_cell_mut(at), false),
            None => (self.insert_cell(key), true),
        }
    }

    /// The cell at `at`, an index this board's own lookup answered (a kept one at its own generation, or
    /// [`Self::cell_index`]'s): in range, as cells are only appended while a generation stands. Read through the
    /// entries' slice, whose miss still panics with the slice's own bounds message: `IndexMap`'s `[at]` builds its
    /// panic message by `format!` at the call site, which spilled the index and the length to the stack and kept a
    /// frame around every reader of a cell (2026-12-08: `Engine::account_mark`, twice an order, and the tick lane's
    /// quote write).
    #[inline]
    fn found_cell(&self, at: usize) -> &PriceBoardCell {
        &self.cells.as_slice()[at]
    }

    /// [`Self::found_cell`], to write.
    #[inline]
    fn found_cell_mut(&mut self, at: usize) -> &mut PriceBoardCell {
        &mut self.cells.as_mut_slice()[at]
    }

    /// First sight of an instrument: the only place a write grows the board. A new cell lands last, so the order
    /// the board iterates in is the order the cells were first written.
    #[cold]
    #[inline(never)]
    fn insert_cell(&mut self, key: InstrumentKey) -> &mut PriceBoardCell {
        self.cells.entry(key).or_default()
    }

    /// [`Self::set_bar_close`] through `slot`, the cell index a caller kept from this cell's last write with the
    /// `generation` it was found at (the closed-bar lane keeps it on its series), and the close filed as the cell's
    /// [`LastPrice`] stamped `now` (the core clock; the module doc's "One price, one store"). At the same generation
    /// the cell there is still `key`'s (cells are only appended meanwhile), so it is written with no key compared; at
    /// another the index is a hint, used when the cell there is still `key`'s, else the cell is found (or made) by
    /// key. The same write; `slot` is updated in place to the stamped index to keep (untouched while it stands).
    /// Returns whether the cell held no last price before (the account's cold step), and whether the write FOUND its
    /// cell rather than writing at the kept index (it made the cell, or the layout moved since: the module doc's
    /// "Every write that makes a cell says so"). `inline`: the closed-bar lane calls it per bar, from another crate.
    /// The kept cell is read by `get_index_mut`, never by a panicking index: an index panic's message carries the index
    /// and the length, which spilled both to the stack on every bar and so kept a frame on the closed-bar lane's
    /// caller (callgrind, 2026-12-08). A kept index past the cells cannot stand at its generation (cells only grow
    /// meanwhile); it would take the found path, the same write.
    #[inline]
    pub fn set_bar_close_slot(
        &mut self,
        slot: &mut Option<(u64, usize)>,
        key: InstrumentKey,
        px: f64,
        ts: i64,
        now: i64,
    ) -> (bool, bool) {
        if !Self::live(px) {
            return (false, false);
        }
        if let Some((generation, at)) = *slot
            && generation == self.generation
            && let Some((&k, c)) = self.cells.get_index_mut(at)
        {
            debug_assert!(k == key);
            c.bar_close = Some((px, ts));
            return (c.note_last(px, crate::MarkSource::BarClose, now), false);
        }
        debug_assert!(
            slot.is_none_or(|(generation, _)| generation != self.generation),
            "a kept bar-close index past the cells at its own generation"
        );
        let (kept, first) = self.set_bar_close_found(*slot, key, px, ts, now);
        *slot = Some(kept);
        (first, true)
    }

    /// [`Self::set_bar_close_slot`] once its kept index no longer stands: the hint checked by key, else the cell found
    /// (or made); the stamped index to keep and whether the cell held no last price. Cold: a key's first close and the
    /// first after the layout moved.
    #[cold]
    #[inline(never)]
    fn set_bar_close_found(
        &mut self,
        slot: Option<(u64, usize)>,
        key: InstrumentKey,
        px: f64,
        ts: i64,
        now: i64,
    ) -> ((u64, usize), bool) {
        let kept = slot
            .map(|(_, at)| at)
            .filter(|&at| self.cells.get_index(at).is_some_and(|(&k, _)| k == key));
        let at = match kept.or_else(|| self.cell_index(key)) {
            Some(at) => at,
            None => {
                self.insert_cell(key);
                self.cells.len() - 1
            }
        };
        let c = &mut self.cells[at];
        c.bar_close = Some((px, ts));
        ((self.generation, at), c.note_last(px, crate::MarkSource::BarClose, now))
    }

    /// The venue's own mark of `key`'s instrument (a mark stream, a fill's `mark_price`, a reconcile pass). Returns
    /// whether it made the cell (the module doc's "Every write that makes a cell says so").
    pub fn set_mark(&mut self, key: InstrumentKey, px: f64, ts: i64) -> bool {
        if !Self::live(px) {
            return false;
        }
        let (c, made) = self.cell_mut(key);
        c.mark = Some((px, ts));
        made
    }

    /// Both quote sides in one call; a dead side (0/neg/NaN) leaves its slot untouched. Returns whether it made the
    /// cell, as [`Self::set_mark`].
    pub fn set_quote(&mut self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) -> bool {
        if !Self::live(bid) && !Self::live(ask) {
            return false;
        }
        let (c, made) = self.cell_mut(key);
        if Self::live(bid) {
            c.bid = Some((bid, ts));
        }
        if Self::live(ask) {
            c.ask = Some((ask, ts));
        }
        made
    }

    /// The last trade print of `key`'s instrument. Returns whether it made the cell, as [`Self::set_mark`].
    pub fn set_last_trade(&mut self, key: InstrumentKey, px: f64, ts: i64) -> bool {
        if !Self::live(px) {
            return false;
        }
        let (c, made) = self.cell_mut(key);
        c.last_trade = Some((px, ts));
        made
    }

    /// [`Self::set_quote`] by key through `slot`, the cell index a caller kept with the `generation` it was found at
    /// (the core's tick row keeps it), by [`Self::set_bar_close_slot`]'s rule: no key compared while the generation
    /// stands, and the quote's mid `(bid + ask) / 2` filed as the cell's [`LastPrice`] stamped `now` (a mid the
    /// account slot's guard refuses files none). The same write: a quote with no live side touches nothing, not even
    /// to make its cell (and its mid is then no positive price). Returns whether the cell held no last price before.
    /// `inline`: the tick lane calls it per quote, from another crate.
    #[inline]
    pub fn set_quote_slot(
        &mut self,
        slot: &mut Option<(u64, usize)>,
        key: InstrumentKey,
        bid: f64,
        ask: f64,
        ts: i64,
        now: i64,
    ) -> bool {
        if !Self::live(bid) && !Self::live(ask) {
            return false;
        }
        let c = self.slot_cell(slot, key);
        if Self::live(bid) {
            c.bid = Some((bid, ts));
        }
        if Self::live(ask) {
            c.ask = Some((ask, ts));
        }
        c.note_last((bid + ask) / 2.0, crate::MarkSource::TradeTick, now)
    }

    /// [`Self::set_last_trade`] through `slot`, as [`Self::set_quote_slot`]: the print's price is the last price.
    #[inline]
    pub fn set_last_trade_slot(
        &mut self,
        slot: &mut Option<(u64, usize)>,
        key: InstrumentKey,
        px: f64,
        ts: i64,
        now: i64,
    ) -> bool {
        if !Self::live(px) {
            return false;
        }
        let c = self.slot_cell(slot, key);
        c.last_trade = Some((px, ts));
        c.note_last(px, crate::MarkSource::TradeTick, now)
    }

    /// File `px` as `key`'s [`LastPrice`] alone, stamped `now` (the core clock), its cell made when the board holds
    /// none and the price passes the slot's guard: a price that reaches no rung of THIS board (the mirror of a tick
    /// onto a venue's other accounts, a labelled engine's fanned-out quote mid, an admission's seed). Returns whether
    /// the cell held no last price before, and whether it made the cell (the module doc's "Every write that makes a
    /// cell says so"). Cold beside the slot writers: no kept index.
    pub fn set_last(
        &mut self,
        key: InstrumentKey,
        px: f64,
        source: crate::MarkSource,
        now: i64,
    ) -> (bool, bool) {
        if !(px > 0.0 && px < f64::INFINITY) {
            return (false, false);
        }
        let (c, made) = self.cell_mut(key);
        (c.note_last(px, source, now), made)
    }

    /// [`Self::set_last`] through `slot`, the cell index a caller kept with the `generation` it was found at, by
    /// [`Self::set_quote_slot`]'s rule (no key compared while the generation stands, else the cell found or made by
    /// key and `slot` updated in place): the same write and the same answer, whether the cell held no last price before
    /// and whether the write made the cell. The mirror of a tick onto a venue's other accounts keeps one per engine
    /// (`vike_core`'s `CoreThread::mirror_tick_price`), so a quote finds no sibling's cell by key; its common case is
    /// [`Self::renew_last_slot`]'s.
    pub fn set_last_slot(
        &mut self,
        slot: &mut Option<(u64, usize)>,
        key: InstrumentKey,
        px: f64,
        source: crate::MarkSource,
        now: i64,
    ) -> (bool, bool) {
        if !(px > 0.0 && px < f64::INFINITY) {
            return (false, false);
        }
        if let Some((generation, at)) = *slot
            && generation == self.generation
        {
            debug_assert!(self.cells.get_index(at).is_some_and(|(&k, _)| k == key));
            return (self.found_cell_mut(at).note_last(px, source, now), false);
        }
        let before = self.cells.len();
        let at = self.slot_cell_found(*slot, key);
        *slot = Some((self.generation, at));
        let made = self.cells.len() != before;
        (self.found_cell_mut(at).note_last(px, source, now), made)
    }

    /// [`Self::set_last_slot`]'s common case alone, the cell's [`LastPrice`] renewed in place: `true` when `px` is no
    /// price [`Self::set_last`] takes (nothing is written, as there) or when the kept index stands and the cell holds a
    /// last price already, which takes `px`, `source` and the later of its stamp and `now` (`note_last`'s write, which
    /// answers "not the first" there); `false`, with nothing written, for any other case, which is `set_last_slot`'s.
    /// `inline`: the mirror asks it per tick and per account, from another crate.
    #[inline]
    pub fn renew_last_slot(
        &mut self,
        slot: Option<(u64, usize)>,
        px: f64,
        source: crate::MarkSource,
        now: i64,
    ) -> bool {
        if !(px > 0.0 && px < f64::INFINITY) {
            return true;
        }
        let Some((generation, at)) = slot else { return false };
        if generation != self.generation {
            return false;
        }
        match &mut self.found_cell_mut(at).last {
            Some(last) => {
                *last = LastPrice { px, at: last.at.max(now), source };
                true
            }
            None => false,
        }
    }

    /// A venue mark took `key`'s account slot (`Engine::write_venue_mark`): the cell's [`LastPrice`] was written
    /// before it and is no longer the slot's (the module doc's "One price, one store"). A board holding no cell is
    /// left so.
    pub fn clear_last(&mut self, key: InstrumentKey) {
        if let Some(at) = self.cell_index(key) {
            self.found_cell_mut(at).last = None;
        }
    }

    /// `key`'s cell through `slot` ([`Self::set_quote_slot`]'s rule), `slot` updated in place.
    #[inline]
    fn slot_cell(
        &mut self,
        slot: &mut Option<(u64, usize)>,
        key: InstrumentKey,
    ) -> &mut PriceBoardCell {
        if let Some((generation, at)) = *slot
            && generation == self.generation
        {
            debug_assert!(self.cells.get_index(at).is_some_and(|(&k, _)| k == key));
            return self.found_cell_mut(at);
        }
        let at = self.slot_cell_found(*slot, key);
        *slot = Some((self.generation, at));
        self.found_cell_mut(at)
    }

    /// [`Self::slot_cell`] once its kept index no longer stands: the hint checked by key, else the cell found (or
    /// made, last, as [`Self::cell_mut`] makes it). Cold: a key's first write and the first after the layout moved.
    #[cold]
    #[inline(never)]
    fn slot_cell_found(&mut self, slot: Option<(u64, usize)>, key: InstrumentKey) -> usize {
        let kept = slot
            .map(|(_, at)| at)
            .filter(|&at| self.cells.get_index(at).is_some_and(|(&k, _)| k == key));
        match kept.or_else(|| self.cell_index(key)) {
            Some(at) => at,
            None => {
                self.insert_cell(key);
                self.cells.len() - 1
            }
        }
    }

    /// A bar close of `key`'s instrument by key (no kept index). Returns whether it made the cell, as
    /// [`Self::set_mark`].
    pub fn set_bar_close(&mut self, key: InstrumentKey, px: f64, ts: i64) -> bool {
        if !Self::live(px) {
            return false;
        }
        let (c, made) = self.cell_mut(key);
        c.bar_close = Some((px, ts));
        made
    }

    /// Forget `key`'s instrument entirely: its cell and its place in the venue's missing-price set. The writer is
    /// `Engine::unadmit_symbol` (decision 0205): a price an engine no longer trades the symbol at must not
    /// come back as the first mark of a later admission. Absent is a no-op. COLD. A cell gone moves every later
    /// cell's index, so the caller syncs the engine's valuation table after.
    pub fn forget(&mut self, key: InstrumentKey) {
        if let Some(at) = self.cell_index(key) {
            self.cells.shift_remove_index(at);
            self.generation = next_generation();
        }
        self.missing.shift_remove(&key);
    }

    /// `key`'s cell, `None` while the board holds none.
    #[inline]
    pub fn cell(&self, key: InstrumentKey) -> Option<&PriceBoardCell> {
        self.cell_index(key).map(|at| self.found_cell(at))
    }

    /// Classify a cell's best available price: fresh (within its window), stale (a last-known
    /// value survives past every window), or missing — the ONE decision site ([`Self::resolve`]
    /// and the missing/stale operator queries project from it). Walks mark -> Bid/Ask -> last
    /// trade -> bar close; the `Fresh` early-return on rung 1 is the common case, and the mark is passed over
    /// when the side quote is fresh and stamped more than [`crate::DEFAULT_MARK_STALENESS_MS`] after it. Only when NO rung
    /// is fresh does it walk the four slots again with freshness relaxed (highest-priority present
    /// slot wins, or the newest one under [`PriceBoardConfig::last_known_by_recency`]). Allocation-free; COLD path only.
    pub fn classify(
        &self,
        key: InstrumentKey,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> MarkStatus {
        Self::classify_cell(self.cell(key), is_long, now_ms, config)
    }

    /// [`Self::classify`] with the bar-close rung aged from the instant the close BECAME the price
    /// (`PriceBoardCell::bar_closed_at`) instead of the bar's own time the rung is stamped with (its open), for a
    /// reader that holds the width of `key`'s bars (`bar_ms`, 0 when it knows none: the walk then reads the stamp).
    /// The same walk under the same `config`: only the rung's time moves. Out of line: no fold step calls it.
    ///
    /// How often: once per read of a held order's price condition on a live core (`vike_core`'s `release_price`).
    #[cold]
    #[inline(never)]
    pub fn classify_closed_bar(
        &self,
        key: InstrumentKey,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
        bar_ms: i64,
    ) -> MarkStatus {
        let Some(mut cell) = self.cell(key).copied() else {
            return MarkStatus::Missing;
        };
        if let Some((px, open)) = cell.bar_close {
            cell.bar_close = Some((px, cell.bar_closed_at(px, open, bar_ms)));
        }
        Self::classify_cell(Some(&cell), is_long, now_ms, config)
    }

    /// [`Self::classify`] of a cell already found (`None`: the board holds none, `Missing`), so the walk
    /// over a position's dense slot (`Engine::resolved_equity`, [`Self::resolve_cell`]) runs this one body.
    /// `inline(always)`: the equity walk runs it per position per call; the walk that finds no fresh rung is
    /// [`Self::classify_last_known`], out of line.
    #[inline(always)]
    fn classify_cell(
        cell: Option<&PriceBoardCell>,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> MarkStatus {
        let Some(c) = cell else {
            return MarkStatus::Missing;
        };
        if let Some((px, ts)) = Self::fresh_bar_close_alone(c, now_ms, config.bar_max_age_ms) {
            return MarkStatus::Fresh { price: px, source: PriceSource::BarClose, timestamp: ts };
        }
        let (side_slot, side_source) =
            if is_long { (c.bid, PriceSource::Bid) } else { (c.ask, PriceSource::Ask) };
        // `use_mark = false` drops the mark rung from BOTH walks.
        let mark = if config.use_mark { c.mark } else { None };
        let side = fresh(side_slot, config.quote_max_age_ms, now_ms);
        // A venue mark YIELDS to a fresh side quote stamped more than the streamed-mark window after it (the
        // account slot's `DEFAULT_MARK_STALENESS_MS`, ten missed ticks of a 1s stream): a mark nothing refreshes
        // any more (a fill's, a stream or the tap's mark lane that stopped) must not outrank live quotes for ever.
        let mark_yields = match (mark, side) {
            (Some((_, mark_timestamp)), Some((_, quote_ts))) => {
                quote_ts.saturating_sub(mark_timestamp) > crate::DEFAULT_MARK_STALENESS_MS
            }
            _ => false,
        };
        // The fresh walk, rung by rung in priority order (spelled out: it runs per valuation, and the stale
        // walk below builds the chain only when no rung is fresh).
        let mark_rung =
            if mark_yields { None } else { fresh(mark, config.mark_max_age_ms, now_ms) };
        let fresh_rung = mark_rung
            .map(|slot| (slot, PriceSource::Mark))
            .or_else(|| side.map(|slot| (slot, side_source)))
            .or_else(|| {
                fresh(c.last_trade, config.trade_max_age_ms, now_ms)
                    .map(|slot| (slot, PriceSource::LastTrade))
            })
            .or_else(|| {
                fresh(c.bar_close, config.bar_max_age_ms, now_ms)
                    .map(|slot| (slot, PriceSource::BarClose))
            });
        if let Some(((px, ts), source)) = fresh_rung {
            return MarkStatus::Fresh { price: px, source, timestamp: ts };
        }
        Self::classify_last_known(c, mark, (side_slot, side_source), now_ms, config)
    }

    /// **A cell holding ONLY a bar close** (a run fed bars alone: every backtest, a paper book on bars) is answered by
    /// that rung when it is fresh, as the full walk answers it: no mark to rank or yield, no side quote, no trade.
    /// `None` for any other cell, and for a bar close past `bar_max_age_ms`, which the walk's last-known floor judges.
    /// [`Self::classify_cell`]'s first answer, and the equity walk's (`Engine::resolved_equity`), so the two cannot
    /// disagree about which cell it is. `use_mark` is not read: the cell holds no mark.
    ///
    /// `inline(always)`: the equity walk's first rung on bars; F0 2026-12-08, this crate's and vike-paper's 17 marks
    /// made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    pub(crate) fn fresh_bar_close_alone(
        c: &PriceBoardCell,
        now_ms: i64,
        bar_max_age_ms: Option<i64>,
    ) -> Option<(f64, i64)> {
        if c.mark.is_none() && c.bid.is_none() && c.ask.is_none() && c.last_trade.is_none() {
            fresh(c.bar_close, bar_max_age_ms, now_ms)
        } else {
            None
        }
    }

    /// **A cell holding no venue mark the walk reads, and a FRESH quote on the position's side** (a run or a paper book
    /// fed quotes) is answered by that quote, as [`Self::classify_cell`]'s walk answers it: no mark to rank or yield, and
    /// the side quote outranks the last trade and the bar close. `None` for any other cell, which the walk judges. The
    /// equity walk's quote twin of [`Self::fresh_bar_close_alone`] (`Engine::resolved_equity`, whose debug build asserts
    /// each answer against the walk).
    ///
    /// `inline(always)`: the equity walk's first rung on quotes; F0 2026-12-08, this crate's and vike-paper's 17
    /// marks made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    pub(crate) fn fresh_side_quote_unmarked(
        c: &PriceBoardCell,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> Option<(f64, i64)> {
        if config.use_mark && c.mark.is_some() {
            return None;
        }
        fresh(if is_long { c.bid } else { c.ask }, config.quote_max_age_ms, now_ms)
    }

    /// [`Self::classify_cell`] once no rung is fresh: the last-known walk over the four slots (`mark` already
    /// dropped when `use_mark` is off, the side slot the position's).
    #[cold]
    #[inline(never)]
    fn classify_last_known(
        c: &PriceBoardCell,
        mark: Option<(f64, i64)>,
        (side_slot, side_source): (Option<(f64, i64)>, PriceSource),
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> MarkStatus {
        // The chain in priority order, for the last-known walk.
        let rungs: [Rung; 4] = [
            (mark, config.mark_max_age_ms, PriceSource::Mark),
            (side_slot, config.quote_max_age_ms, side_source),
            (c.last_trade, config.trade_max_age_ms, PriceSource::LastTrade),
            (c.bar_close, config.bar_max_age_ms, PriceSource::BarClose),
        ];
        // No fresh rung: the last-known floor — the highest-priority slot holding any value, or, when the
        // caller asked for recency, the NEWEST one (a strictly newer slot replaces the best so far, so a tie
        // stays with the higher rung).
        let mut best: Option<(f64, PriceSource, i64)> = None;
        for (slot, _max_age, source) in rungs {
            let Some((px, ts)) = slot else { continue };
            if best.is_none_or(|(_, _, best_timestamp)| {
                config.last_known_by_recency && ts > best_timestamp
            }) {
                best = Some((px, source, ts));
            }
        }
        match best {
            Some((px, source, ts)) => MarkStatus::Stale {
                price: px,
                source,
                timestamp: ts,
                age_ms: now_ms.saturating_sub(ts).max(0),
            },
            None => MarkStatus::Missing,
        }
    }

    /// Walk the chain: fresh mark -> Bid (long) / Ask (short) -> last trade -> bar close, then
    /// (only if [`PriceBoardConfig::stale_fallback`] is on) the last-known floor. A thin projection of
    /// [`Self::classify`]: `Fresh` -> `Priced`, `Stale` -> `PriceBoardResolution::Stale` when
    /// `stale_fallback`, else `Missing`. Allocation-free on the priced path. `key`'s cell is found by key
    /// ([`Self::cell_index`]), so an account position's key reads no text.
    ///
    /// `inline(always)`: the gate's builder (`Engine::risk_context`) inlines `Engine::resolved_position_price` since
    /// the registry became generic over its table, and left this walk out of line, 12 instructions an order (F0
    /// 2026-12-28, callgrind: `sampled-core 100000 denied`).
    #[inline(always)]
    pub fn resolve(
        &self,
        key: InstrumentKey,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> PriceBoardResolution {
        Self::resolve_cell(self.cell(key), is_long, now_ms, config)
    }

    /// [`Self::resolve`] of a cell already found (`None`: the board holds none): the classification and its
    /// projection, the walk every resolve runs.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub(crate) fn resolve_cell(
        cell: Option<&PriceBoardCell>,
        is_long: bool,
        now_ms: i64,
        config: &PriceBoardConfig,
    ) -> PriceBoardResolution {
        Self::resolution(Self::classify_cell(cell, is_long, now_ms, config), config)
    }

    /// The cell at `index` (a slot a holder cached while [`Self::slot_key`] stood as it stands now).
    #[inline]
    pub(crate) fn cell_at(&self, index: usize) -> Option<&PriceBoardCell> {
        self.cells.get_index(index).map(|(_, cell)| cell)
    }

    /// `(cells, generation)`: while it is unchanged, every cell sits at the index it had (cells are only appended,
    /// and a removal bumps the generation).
    #[inline]
    pub(crate) fn slot_key(&self) -> (usize, u64) {
        (self.cells.len(), self.generation)
    }

    /// [`Self::resolve`]'s projection of a classification.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    fn resolution(status: MarkStatus, config: &PriceBoardConfig) -> PriceBoardResolution {
        match status {
            MarkStatus::Fresh { price: px, source, timestamp: ts } => {
                PriceBoardResolution::Priced { price: px, source, timestamp: ts }
            }
            MarkStatus::Stale { price: px, source, timestamp: ts, .. } if config.stale_fallback => {
                PriceBoardResolution::Stale { price: px, source, timestamp: ts }
            }
            _ => PriceBoardResolution::Missing,
        }
    }

    /// Missing-price bookkeeping (the per-venue missing-price set): a Missing inserts
    /// the symbol into the per-venue set and warns ONCE per episode (first insertion only,
    /// with an actionable message); a Priced removes it, re-arming the warn for a
    /// future episode. COLD path only — callers are snapshot publish/sweeps, never the fold. The set holds
    /// the typed key; its words appear only in the warn.
    pub fn note(&mut self, key: InstrumentKey, res: &PriceBoardResolution) {
        match res {
            PriceBoardResolution::Missing => {
                if self.missing.insert(key) {
                    tracing::warn!(
                        venue = key.venue.word(),
                        symbol = key.symbol.as_str(),
                        "no price for open position — subscribe to quotes, trades or bars \
                         for continuous mark-to-market"
                    );
                }
            }
            // A Stale resolution is still a PRICE, so it clears the missing set like a fresh Priced;
            // "priced but stale" is the dedicated stale-mark query's job, not this set's.
            PriceBoardResolution::Priced { .. } | PriceBoardResolution::Stale { .. } => {
                self.missing.shift_remove(&key);
            }
        }
    }

    /// Symbols currently unpriceable on `venue`, in the order they first missed.
    pub fn missing_price_instruments(
        &self,
        venue: vike_model::Venue,
    ) -> Vec<vike_marketdata::Symbol> {
        self.missing.iter().filter(|k| k.venue == venue).map(|k| k.symbol).collect()
    }
}

/// Per-position resolver result for the snapshot read-model. NOT journaled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceBoardPosition {
    pub unrealized: f64,
    pub mark_source: Option<PriceSource>,
}

/// Mode-aware, resolver-priced equity for one account (cold publish path).
#[derive(Debug, Clone, PartialEq)]
pub struct PriceBoardEquity {
    pub equity: f64,
    pub unrealized_total: f64,
    /// OPEN positions (size not 0) the resolver found no price for; a flat row is not counted.
    pub missing: u32,
    pub per_position: Vec<PriceBoardPosition>,
}

#[path = "price_board_tests.rs"]
#[cfg(test)]
mod price_board_tests;
