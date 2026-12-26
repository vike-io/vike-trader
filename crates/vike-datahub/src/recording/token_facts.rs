//! **A recorded polymarket token's FACTS, written into the store beside its recorded rows** (PM-2, the owner's
//! choice A of 2026-11-16): its price step, minimum size, share step, venue hold and class, as one `kind=properties`
//! row of the token (`vike_data::HistoryStore::append_symbol_properties`, the store's existing per-symbol facts
//! shape), so a backtest or tick replay over the recorded rows reads them back (`properties_as_of`) and judges an
//! order as the venue would. `<project>/instruments/polymarket.json`, the kept list, does not grow per token.
//!
//! * **When**: at record time. [`RecordsTokenFacts`] wraps the polymarket recorder feed's resolver, and the first
//!   time a tick resolves a token it reads the token's facts row through the gatewayhub (the venue's catalog search
//!   by token id: Gamma, then the CLOB's hold) and writes it, stamped at that tick, before the token's first
//!   recorded row. A read that fails is said once per token and asked again at the next tick; nothing is written
//!   for a token the venue lists no row of. One row per token per UTC day (the commit key, namespaced `token-facts:`
//!   and declared on the `properties` kind's row of `vike_data::store::store_kind`), so a restart rewrites nothing.
//! * **A `tick_size_change`**: the feed re-grids the token's book and every recorded book update from then on
//!   carries the new tick (`vike_polymarket`'s feed, the pmxt mapper's rule). [`TickWatch`], the recorder's sink,
//!   notes a book update whose tick differs from the facts written, and the next tick writes a facts row with the
//!   new tick stamped at the change, so the recorded step follows the venue from that moment on.
//! * **Rows recorded before this have no facts**: nothing is written for them, and a run over them keeps its
//!   warnings.
//! * **Each family's live tokens are left for the server** ([`TokenFacts::publishing`]): on every tick the family's
//!   resolved tokens whose row was read, each with its outcome and its window's end as the row states them, replace
//!   the family's entry in `crate::live_family_tokens::LiveFamilyTokensHeld` wholesale, which
//!   `Request::LiveFamilyTokens` answers from. No read is made for it: the row is the one the facts came from.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vike_data::live::SymbolResolver;
use vike_data::{DataClientSink, HistoryStore};
use vike_datahub_client::family::LiveFamilyToken;
use vike_gatewayhub_client::client::GatewayLink;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookUpdate, Symbol, TickQuote, TickTrade, WordHash,
};
use vike_model::{
    Contract, Instrument, InstrumentKey, SeriesKey, SeriesOrigin, StreamDelay, StreamStatus,
    StreamWord, SymbolProperties, Venue,
};

use crate::live_family_tokens::LiveFamilyTokensHeld;

/// The venue whose recorded tokens carry their facts.
const VENUE: &str = "polymarket";

/// Where every [`TokenFacts`]' generation is drawn from: one number names one writer's `written` at one moment,
/// in this whole process, so a feed thread's [`SEEN_TICKS`] can never answer for another writer or another moment.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

/// What one feed thread last read of a writer's `written`, at one generation: each token's written tick (`None`:
/// no facts written), keyed by the token's interned [`Symbol`] (hashed by its stored hash, equal by its handle), so a
/// book update asks no lock and reads no 78-byte token.
#[derive(Default)]
struct SeenTicks {
    generation: u64,
    by_token: HashMap<Symbol, Option<f64>, BuildHasherDefault<WordHash>>,
}

/// More tokens than one feed thread binds: past it [`SEEN_TICKS`] starts again (a bound, never a behaviour: a
/// token it forgot is asked under the lock again).
const SEEN_TICKS_CAP: usize = 4_096;

thread_local! {
    static SEEN_TICKS: RefCell<SeenTicks> = RefCell::default();
}

fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// One token's facts rows, read from the venue: `Ok(empty)` when it lists none.
pub type FactsLookup = Arc<dyn Fn(&str) -> Result<Vec<Instrument>, String> + Send + Sync>;

/// The production lookup: the gatewayhub's keyless catalog search by token id, given up after the family
/// resolve's own bound (`vike_gatewayhub_client::resolve::RESOLVE_REPLY_BOUND`), since a recorder tick waits for it.
#[must_use]
pub fn gateway_lookup(link: GatewayLink) -> FactsLookup {
    let lookup = crate::server::keyless_lookup(link);
    Arc::new(move |token: &str| lookup(VENUE, token))
}

/// The facts the recorder has written, and the tick changes its sink saw since the last tick.
#[derive(Default)]
struct Kept {
    /// token → the facts last written for it.
    written: HashMap<String, SymbolProperties>,
    /// `(token, ts, tick)`: a recorded book update whose tick differs from the facts written.
    changes: Vec<(String, i64, f64)>,
    /// Tokens whose read failed and was said, so the next failure is not said again.
    said: HashSet<String>,
    /// token → its outcome and its window's end, off the row read for its facts: what [`TokenFacts::publish`]
    /// leaves for the server. Kept while a family holds the token.
    outcomes: HashMap<String, (String, Option<i64>)>,
}

/// The facts writer shared by [`RecordsTokenFacts`] and [`TickWatch`].
pub struct TokenFacts {
    store: Arc<dyn HistoryStore + Send + Sync>,
    lookup: FactsLookup,
    kept: Mutex<Kept>,
    /// The market-rules writer the same tick feeds (`super::token_rules`), when the box records texts.
    rules: Option<super::token_rules::TokenRules>,
    /// Where each family's live tokens are left for `Request::LiveFamilyTokens`.
    live: LiveFamilyTokensHeld,
    /// Which moment of `written` a feed thread's [`SEEN_TICKS`] may answer for: a fresh number from
    /// [`GENERATIONS`] after every change of `written`, taken under the `kept` lock.
    generation: AtomicU64,
}

impl TokenFacts {
    /// A writer into `store`, reading each token's facts through `lookup`.
    #[must_use]
    pub fn new(store: Arc<dyn HistoryStore + Send + Sync>, lookup: FactsLookup) -> Arc<Self> {
        Self::publishing(store, lookup, None, LiveFamilyTokensHeld::default())
    }

    /// [`TokenFacts::new`], with the market-rules writer each tick also feeds (`None`: no rules are kept), leaving
    /// each family's live tokens in `live` too (the module doc).
    #[must_use]
    pub fn publishing(
        store: Arc<dyn HistoryStore + Send + Sync>,
        lookup: FactsLookup,
        rules: Option<super::token_rules::TokenRules>,
        live: LiveFamilyTokensHeld,
    ) -> Arc<Self> {
        let generation = AtomicU64::new(next_generation());
        Arc::new(Self { store, lookup, kept: Mutex::default(), rules, live, generation })
    }

    /// `written` changed: no feed thread answers from what it read before. Called under the `kept` lock.
    fn written_moved(&self) {
        self.generation.store(next_generation(), Ordering::Release);
    }

    /// Leave `family`'s live tokens for the server: each of `tokens` whose row was read, with its outcome and end.
    /// A token no family holds any more is forgotten.
    pub fn publish(&self, family: &str, tokens: &BTreeSet<String>) {
        let live: Vec<LiveFamilyToken> = {
            let kept = self.kept();
            tokens
                .iter()
                .filter_map(|token| {
                    kept.outcomes.get(token).map(|(outcome, end_ms)| LiveFamilyToken {
                        family: family.to_string(),
                        token: token.clone(),
                        outcome: outcome.clone(),
                        end_ms: *end_ms,
                    })
                })
                .collect()
        };
        self.live.set_family(family, live);
        self.kept().outcomes.retain(|token, _| self.live.holds(token));
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write the facts of every token of `tokens` none were written for yet (stamped `now_ms`), then the tick
    /// changes [`TickWatch`] noted. Store failures are logged: recording never stops on a facts row.
    pub fn record(&self, tokens: &BTreeSet<String>, now_ms: i64) {
        {
            // A token that rotated out is forgotten: the next window's tokens are new ones.
            let mut kept = self.kept();
            let before = kept.written.len();
            kept.written.retain(|t, _| tokens.contains(t));
            if kept.written.len() != before {
                self.written_moved();
            }
            kept.said.retain(|t| tokens.contains(t));
        }
        let new: Vec<String> =
            tokens.iter().filter(|t| !self.kept().written.contains_key(*t)).cloned().collect();
        for token in new {
            let Some(facts) = self.read(&token) else { continue };
            let date = vike_model::time::epoch_ms_to_utc_date(now_ms);
            if self.write(&token, now_ms, facts, &format!("token-facts:{VENUE}:{token}:{date}")) {
                let mut kept = self.kept();
                kept.said.remove(&token);
                kept.written.insert(token, facts);
                self.written_moved();
            }
        }
        let changes = std::mem::take(&mut self.kept().changes);
        for (token, ts, tick) in changes {
            let Some(mut facts) = self.kept().written.get(&token).copied() else { continue };
            if facts.tick_size == tick {
                continue;
            }
            facts.tick_size = tick;
            if self.write(&token, ts, facts, &format!("token-facts:{VENUE}:{token}:tick:{ts}")) {
                tracing::info!(
                    token = %token,
                    tick,
                    ts,
                    "recorder: a polymarket token's tick changed; its facts follow"
                );
                let mut kept = self.kept();
                kept.written.insert(token, facts);
                self.written_moved();
            }
        }
        if let Some(rules) = &self.rules {
            rules.record(tokens, now_ms);
        }
    }

    /// The token's facts row as the venue states it, its class set, or `None` (said once per token).
    fn read(&self, token: &str) -> Option<SymbolProperties> {
        let row = (self.lookup)(token).and_then(|rows| {
            rows.into_iter().find(|r| r.raw_symbol == token).ok_or_else(|| {
                "the venue lists no open market with this token, so no facts were written"
                    .to_string()
            })
        });
        match row {
            Ok(row) => {
                if let Contract::PredictionOutcome(outcome) = &row.contract {
                    let held = (outcome.outcome.clone(), outcome.resolution_ms);
                    self.kept().outcomes.insert(token.to_string(), held);
                }
                Some(SymbolProperties { asset_class: Some(row.asset_class()), ..row.properties })
            }
            Err(why) => {
                if self.kept().said.insert(token.to_string()) {
                    tracing::warn!(token, %why, "recorder: a polymarket token's facts could not be read; asked again next tick");
                }
                None
            }
        }
    }

    fn write(&self, token: &str, ts: i64, facts: SymbolProperties, key: &str) -> bool {
        let origin = SeriesOrigin::venue(Venue::Polymarket);
        match self.store.append_symbol_properties(origin, token, &[(ts, facts)], Some(key)) {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(token, error = %e, "recorder: a polymarket token's facts could not be written; written again next tick");
                false
            }
        }
    }

    /// Whether `tick` may differ from the facts written for `token`, answered from this feed thread's
    /// [`SEEN_TICKS`] with no lock and no read of the token's text: `false` when it is the written tick or no facts
    /// are written (nothing for [`Self::observe_tick`] to note), `true` sends the update there to be decided
    /// under the lock.
    fn tick_may_differ(&self, token: Symbol, tick: f64) -> bool {
        let generation = self.generation.load(Ordering::Acquire);
        let written = SEEN_TICKS.try_with(|seen| {
            let mut seen = seen.borrow_mut();
            if seen.generation != generation || seen.by_token.len() >= SEEN_TICKS_CAP {
                seen.generation = generation;
                seen.by_token.clear();
            }
            if let Some(written) = seen.by_token.get(&token) {
                return *written;
            }
            let written = self.kept().written.get(token.as_str()).map(|f| f.tick_size);
            seen.by_token.insert(token, written);
            written
        });
        match written {
            Ok(written) => written.is_some_and(|w| w != tick),
            // A thread being torn down (its map gone) asks under the lock.
            Err(_) => true,
        }
    }

    /// Note a recorded book update of `token` whose tick differs from the facts written for it.
    pub fn observe_tick(&self, token: &str, ts: i64, tick: f64) {
        let mut kept = self.kept();
        let differs = kept.written.get(token).is_some_and(|f| f.tick_size != tick)
            && !kept.changes.iter().any(|(t, _, k)| t == token && *k == tick);
        if differs && tick.is_finite() && tick > 0.0 {
            kept.changes.push((token.to_string(), ts, tick));
        }
    }
}

/// The polymarket recorder feed's resolver, writing the facts of each token it resolves ([`TokenFacts::record`]).
pub struct RecordsTokenFacts {
    inner: Box<dyn SymbolResolver>,
    facts: Arc<TokenFacts>,
}

impl RecordsTokenFacts {
    #[must_use]
    pub fn new(inner: Box<dyn SymbolResolver>, facts: Arc<TokenFacts>) -> Self {
        Self { inner, facts }
    }
}

impl SymbolResolver for RecordsTokenFacts {
    fn group(&self) -> Option<&str> {
        self.inner.group()
    }

    fn desired(&mut self, now_ms: i64) -> Result<BTreeSet<String>, String> {
        let tokens = self.inner.desired(now_ms)?;
        self.facts.record(&tokens, now_ms);
        if let Some(family) = self.inner.group() {
            self.facts.publish(family, &tokens);
        }
        Ok(tokens)
    }
}

/// The recorder's sink, passing every verb to `inner` (a typed one typed, so the recorder reads no name) and noting a
/// polymarket book update's tick ([`TokenFacts::observe_tick`]): an unchanged tick is a compare on the feed's thread
/// with no lock (`TokenFacts::tick_may_differ`), a changed one a lock and a compare, never a write.
pub struct TickWatch {
    inner: Arc<dyn DataClientSink>,
    facts: Arc<TokenFacts>,
}

impl TickWatch {
    #[must_use]
    pub fn new(inner: Arc<dyn DataClientSink>, facts: Arc<TokenFacts>) -> Self {
        Self { inner, facts }
    }
}

impl DataClientSink for TickWatch {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.inner.seed_bars(key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.close_bar(key, bar);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.forming_bar(key, bar);
    }
    vike_data::forward_l2_snapshot!(inner);
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.inner.quote(key, quote);
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.inner.trade(key, trade);
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.inner.book(key, book);
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        if key.venue == Venue::Polymarket
            && self.facts.tick_may_differ(key.symbol, update.tick_size)
        {
            self.facts.observe_tick(key.symbol.as_str(), update.timestamp, update.tick_size);
        }
        self.inner.book_update(key, update);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.inner.mark_tick(key, px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.inner.bar_close_tick(key, px, ts);
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        self.inner.funding(key, funding);
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.inner.stream_status(venue, symbol, stream, status);
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.inner.data_delay(venue, symbol, stream, delay);
    }
}

#[path = "token_facts_tests.rs"]
#[cfg(test)]
mod token_facts_tests;
