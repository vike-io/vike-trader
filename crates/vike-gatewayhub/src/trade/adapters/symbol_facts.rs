//! **The venue facts of ANY symbol of an exchange, from its PUBLIC instrument list** (`TradeUp::SymbolProperties`,
//! decision 0173): what the node needs to admit a symbol the account's engine does not hold yet.
//!
//! * **Credential-free.** The rows come from the instrument catalog the daemon already serves (the same
//!   rows the bridges' exec grid parsers read), handed in as an
//!   [`InstrumentList`] by the composition root, so this module names no bridge and no account secret is
//!   touched.
//! * **Bounded.** A full listing per order would be abusive: each venue's listing is kept for
//!   [`LISTING_TTL`], and the fetch is SINGLE-FLIGHT per venue (a second asker waits on the slot's lock and
//!   then reads the fresh listing). A failed fetch is remembered for [`FAILED_TTL`] (a failing or rate-limited venue is not asked again by a flood of orders and previews: each fetch is a whole listing, a heavy request). The credentialed sources whose every fetch is a whole authenticated session or connect remember a failure for [`SESSION_FAILED_TTL`] instead.
//! * **Rate-bounded per venue.** A per-symbol lookup is one upstream request, so each venue has a token
//!   bucket (`vike_utility::token_bucket::TokenBucket`, whole-period refill: [`LOOKUP_BURST`], one token back per
//!   whole [`LOOKUP_REFILL`]: 20 lookups per 10 s) in front of it. A
//!   refused token answers the transient [`PROPERTIES_BUSY`] with no network call and is NOT remembered as the
//!   symbol's failure; a symbol already kept (or in its failure memory) costs no token. The slot table is
//!   a hard cap too ([`MAX_SLOTS`]).
//! * **One symbol at a time where the venue filters** (`SymbolPropertiesListSpec::one_at_a_time`, a
//!   [`SymbolLister`]): a symbol the venue's API answers alone (a few hundred bytes against a listing of several
//!   MB) is read alone; which symbols those are is the venue's spec's answer.
//!   Such a symbol is kept and single-flighted under its OWN slot, so a slow read holds up no other symbol and no
//!   other venue; "the venue has no such symbol" is remembered for [`FAILED_TTL`] only. Every other ask still
//!   reads one list per venue (and per network).
//! * **A failed or half read is a failure, never an unknown symbol.** A source that could not read all it
//!   needed returns an `Err` (not a partial `Ok`): it is worded [`PROPERTIES_LIST_UNAVAILABLE`] (transient, so the
//!   node does not remember it as a verdict), kept for [`FAILED_TTL`] and never stored as the listing. The
//!   picker's catalog is tolerant of one endpoint failing on purpose; this module's sources are not.
//! * **One generic answer, each venue's facts in its bridge** (owner ruling 2026-11-12). `facts_via` names no
//!   venue: it finds the venue's `vike_bridge_core::symbol_properties::SymbolPropertiesListSpec` in
//!   `symbol_facts_specs.rs`'s table and asks it, in the trait's order, how the symbol is spelled, keyed and read,
//!   which network's listing answers it and what the row is (each venue's spellings, classes and refusals are its
//!   spec's module doc). What every venue shares stays here: the not-found words, the `.P` lane's linear rule (a
//!   perpetual whose row is not linear is refused with the venue's own word rather than priced as linear, unless
//!   the spec judged the row whole), the fully-funded default (a spot lane's pair and a prediction market's outcome
//!   share are answered `Cash` at a margin rate of 1) and the tick and step checks. A venue with no spec answers
//!   [`NOT_ANSWERED`].
//! * **Whose list.** A venue whose list is PUBLIC is answered from the lists the composition root hands in. A venue
//!   whose list is NOT public is listed by [`SymbolPropertiesCacheAccount`] with the asking account's own credentials, under the
//!   same bounds (`docs/ops/any-symbol-remaining-venues-plan.md`); a venue whose spec `covers` only the account's
//!   own listing is answered ONLY so (a public list of its rows would admit what its fences refuse), fenced by its
//!   bridge's spec over [`SymbolPropertiesCacheAccountListed`] (for a node that converts a quote currency:
//!   [`SymbolPropertiesCacheAccountListed::facts_quoted`]). A venue whose facts are per key is not here
//!   (`keyed_facts.rs`). A market NAME the venue spells another way is resolved to its symbol BEFORE the facts are
//!   asked, by the lane (`TradeLaneBridge`, then [`SymbolPropertiesCache::facts_by_name`]). Which venue reads which way is its
//!   spec's: `crates/vike-gatewayhub/src/trade/adapters/symbol_facts_specs.rs`'s `SPECS` and each bridge's
//!   `SymbolPropertiesListSpec` impl.
//!   An answer that states a margin mode reaches only a node that said it books one
//!   (`TradeUp::SymbolProperties::modes`, `session.rs`'s `mode_refusal`).
//! * **A lent venue's GRID is the datahub's** (decision 0337: one store of the grid): with the door's grids handed in
//!   ([`SymbolPropertiesCache::with_datahub_grids`], the composition root's), a public-list venue the gatewayhub lends
//!   grids of (`super::grid_cells::lent_venue`) is answered on the grid its lent CELL holds now, else the datahub's
//!   kept row's (its `properties`: tick, lot, minimums, `contract_size`, the tiered tick), so the door and the wire never
//!   state two and the engine is never told a grid before the wire signs on it (a row the datahub wrote reaches the
//!   cells first). One list serves every network (decision 0337's item 1): a demo network with a list of its own
//!   (binance's and okx's demo, hyperliquid's testnet) takes live's grid too. What stays the venue's row read here:
//!   whether the account's network lists the symbol at all, the row's contract, class and venue words (the `.P` linear
//!   rule, the spec's refusals, its money model and margin mode, a delivery's day), every account-listed or keyed venue,
//!   a symbol the datahub holds no row of, and the grid detector's read of what the venue states now
//!   ([`SymbolPropertiesCache::facts_on_venue`], [`SymbolPropertiesCache::row_on`]). The leverage, the currency and its
//!   rate are not the row's at all (the session's and the account's reads).
//! * **Every refusal carries its CODE from where it is built** (decision 0301): a refusal is a
//!   [`SymbolPropertiesRefusal`], coded by the place that knows what kind of "no" it is ([`verdict`] unless it says
//!   otherwise, a bridge's kind through [`worded`]), and the session sends it as it came. Nothing reads a code back out
//!   of the words.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_bridge_core::symbol_properties::{
    SymbolPropertiesAccountSpec, SymbolPropertiesAnswer, SymbolPropertiesError,
    SymbolPropertiesListAnswer, SymbolPropertiesListSpec, SymbolPropertiesWords,
};
#[cfg(doc)]
use vike_gatewayhub_client::proto::PROPERTIES_BUSY;
use vike_gatewayhub_client::proto::{
    PROPERTIES_EXPIRED, PROPERTIES_LIST_UNAVAILABLE, PROPERTIES_NO_INSTRUMENT,
    PROPERTIES_RATE_UNAVAILABLE, SymbolPropertiesRefusal, SymbolPropertiesRefusalCode,
    SymbolPropertiesWire,
};
use vike_model::{Contract, ContractValue, Instrument, Margining, QuoteRate, SymbolProperties};
use vike_utility::errors::{CarriedRefusal, Declared};
use vike_utility::token_bucket::TokenBucket;

use super::grid_cells::lent_venue;
use super::grid_watch::DoorGridOf;
use super::symbol_facts_specs::list_spec;

mod slots;

/// The whole instrument list of one venue, or the reason it could not be had. Called with the venue slug.
// shortcut: a listing's failure crosses as its text alone (a bridge's catalog id stops here, worded as the list's
// failure); carry a `CarriedRefusal` through the listers when a person must read that id.
pub type InstrumentList = Arc<dyn Fn(&str) -> Result<Vec<Instrument>, String> + Send + Sync>;

/// How long a venue's listing is kept.
pub const LISTING_TTL: Duration = Duration::from_secs(600);

/// How long a venue's FAILED listing fetch is remembered (the answer is the failure, served again).
pub const FAILED_TTL: Duration = Duration::from_secs(30);

/// How long a FAILED fetch is remembered by a CREDENTIALED source whose every fetch costs a whole
/// authenticated session or connect (an application and account auth, a login, or a data connect from a small
/// hourly budget). At [`FAILED_TTL`] an outage would dial a new session every 30 s
/// (about twenty in ten minutes); at this one, about two. The public and per-symbol REST sources keep
/// [`FAILED_TTL`].
pub const SESSION_FAILED_TTL: Duration = Duration::from_secs(300);

/// The answer of a venue this module does not serve (also the trait default's words).
pub const NOT_ANSWERED: &str = "this venue's adapter does not answer symbol facts";

/// One venue's rows for ONE symbol (the venue's own spelling, see `SymbolPropertiesListSpec::one_at_a_time`): the venue
/// slug and the symbol it is asked for. An empty `Ok` is the venue's "no such symbol"; a failed or partial
/// read MUST be an `Err` (it is remembered briefly and worded as a failure, never as an unknown symbol).
pub type SymbolLister = Arc<dyn Fn(&str, &str) -> Result<Vec<Instrument>, String> + Send + Sync>;

/// Slots kept (one slot per venue listing or per looked-up symbol): a HARD cap, so a flood of distinct
/// symbols cannot grow the map without bound. A full map drops the expired slots, then the OLDEST finished
/// one; a slot whose read is in flight is never dropped (and if every slot is, the ask is answered "busy").
const MAX_SLOTS: usize = 512;

/// Names kept by [`SymbolPropertiesCache::facts_by_name`]: a hard cap, like [`MAX_SLOTS`].
const MAX_NAMES: usize = 256;

/// How many per-symbol upstream lookups one venue may make in a burst, from a full bucket.
pub const LOOKUP_BURST: u32 = 10;

/// One lookup token comes back this often: with [`LOOKUP_BURST`], 20 lookups per 10 s per venue. Every
/// per-symbol lookup is one upstream request against a per-IP weight the gatewayhub's data REST shares, and only the
/// number IN FLIGHT was bounded before (`session.rs`'s `MAX_SYMBOL_FACTS_INFLIGHT`), not how many in a minute.
pub const LOOKUP_REFILL: Duration = Duration::from_millis(500);

type Listing = Arc<HashMap<String, Instrument>>;
/// One slot's state: the kept rows (taken at, kept for, rows), and the last failure.
#[derive(Default)]
struct SlotState {
    listing: Option<(Instant, Duration, Listing)>,
    failed: Option<(Instant, SymbolPropertiesRefusal)>,
}

impl SlotState {
    /// When this slot last finished a read (rows or failure); `None` = never.
    fn taken_at(&self) -> Option<Instant> {
        self.listing.as_ref().map(|(at, ..)| *at).max(self.failed.as_ref().map(|(at, _)| *at))
    }
}

type Slot = Arc<Mutex<SlotState>>;

/// The names an operator typed, by `venue \u{1f} text`, and the symbol each resolved to (or the refusal), with
/// the moment it was learned ([`SymbolPropertiesCache::facts_by_name`]).
type NameBook = HashMap<String, (Instant, Result<String, SymbolPropertiesRefusal>)>;

/// See the module doc.
pub struct SymbolPropertiesCache {
    list: InstrumentList,
    /// How a venue that can answer for ONE symbol is asked (`None` = every venue reads its whole list).
    one: Option<SymbolLister>,
    ttl: Duration,
    failed_ttl: Duration,
    slots: Mutex<HashMap<String, Slot>>,
    /// Per venue, the tokens a PER-SYMBOL upstream lookup spends (`burst`, one back per `refill`).
    buckets: Mutex<HashMap<String, TokenBucket>>,
    burst: u32,
    refill: Duration,
    /// What an operator TYPED for a symbol the venue spells another way (a market's name) and the symbol
    /// the lane resolved it to, or the refusal: kept for [`Self::ttl`] (a refusal for `failed_ttl`) so the same name
    /// costs one venue read, however many times the node asks ([`Self::facts_by_name`]).
    names: Mutex<NameBook>,
    /// Whether this source is an [`SymbolPropertiesCacheAccount`]' inner one, the only kind a spec whose `covers` asks for an
    /// account's own listing answers: its fences (the account's currency, the instrument class) are its spec over
    /// [`SymbolPropertiesCacheAccountListed`], so a PUBLIC list of its rows handed to a plain `SymbolPropertiesCache` would
    /// admit what it refuses.
    account_scoped: bool,
    /// The grids a lent venue's facts are answered on ([`Self::with_datahub_grids`]); `None`: every answer is the
    /// venue's row (a test's facts).
    datahub: Option<DoorGridOf>,
    /// The clock a TEST hands in ([`SymbolPropertiesCache::with_clock`]); every other build reads `Instant::now`.
    #[cfg(test)]
    clock: Option<FactsTestClock>,
}

/// A test's clock for a facts cache: the keep times, the failure memory and the lookup bucket then move only when the
/// test moves it ([`ManualFactsClock`]), never with how fast the box runs the test (a 20 ms refill that refilled under
/// CI load was the flake of 2026-11-28).
#[cfg(test)]
pub(crate) type FactsTestClock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// A clock that starts where it is made and moves only by [`ManualFactsClock::advance`].
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ManualFactsClock(Arc<Mutex<Instant>>);

#[cfg(test)]
impl ManualFactsClock {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    /// This clock, as a facts cache reads it.
    pub(crate) fn clock(&self) -> FactsTestClock {
        let now = Arc::clone(&self.0);
        Arc::new(move || *now.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn advance(&self, by: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) += by;
    }
}

impl SymbolPropertiesCache {
    /// Now, by this cache's clock.
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(clock) = &self.clock {
            return clock();
        }
        Instant::now()
    }

    /// How long ago `at` was, by this cache's clock.
    fn age(&self, at: Instant) -> Duration {
        self.now().saturating_duration_since(at)
    }

    /// These facts on a test's clock ([`FactsTestClock`]).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_clock(mut self, clock: FactsTestClock) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Facts over `list`, each venue's listing kept for [`LISTING_TTL`].
    #[must_use]
    pub fn new(list: InstrumentList) -> Self {
        Self::with_ttl(list, LISTING_TTL)
    }

    /// [`SymbolPropertiesCache::new`] with an explicit keep time (the tests').
    #[must_use]
    pub fn with_ttl(list: InstrumentList, ttl: Duration) -> Self {
        Self::with_ttls(list, ttl, FAILED_TTL)
    }

    /// [`SymbolPropertiesCache::with_ttl`] with an explicit time to remember a failed fetch too.
    #[must_use]
    pub fn with_ttls(list: InstrumentList, ttl: Duration, failed_ttl: Duration) -> Self {
        Self {
            list,
            one: None,
            ttl,
            failed_ttl,
            slots: Mutex::new(HashMap::new()),
            buckets: Mutex::new(HashMap::new()),
            burst: LOOKUP_BURST,
            refill: LOOKUP_REFILL,
            names: Mutex::new(HashMap::new()),
            account_scoped: false,
            datahub: None,
            #[cfg(test)]
            clock: None,
        }
    }

    /// **These facts answering a lent venue's grid on `grids`** (decision 0337; the module doc): the composition root
    /// hands the table its cells are lent from (`super::grid_watch::door_grids`: a lent cell's grid, else the datahub's
    /// kept row's), so the engine is told only a grid the wire already signs on.
    #[must_use]
    pub fn with_datahub_grids(mut self, grids: DoorGridOf) -> Self {
        self.datahub = Some(grids);
        self
    }

    /// These facts with an explicit per-venue lookup rate (the tests'): `burst` tokens, one back per `refill`.
    #[must_use]
    pub fn with_lookup_rate(mut self, burst: u32, refill: Duration) -> Self {
        self.burst = burst;
        self.refill = refill;
        self
    }

    /// Take one of `venue`'s lookup tokens as of `now`.
    fn take_lookup(&self, venue: &str, now: Instant) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        buckets
            .entry(venue.to_string())
            .or_insert_with(|| TokenBucket::fresh(now, self.burst, self.refill))
            .take(now)
    }

    /// These facts, with `one` answering the asks the venue's spec reads one at a time
    /// (`SymbolPropertiesListSpec::one_at_a_time`; a symbol is then
    /// kept and single-flighted per `(venue, symbol)`, so an unrelated symbol never waits on it).
    #[must_use]
    pub fn with_symbol_lister(mut self, one: SymbolLister) -> Self {
        self.one = Some(one);
        self
    }

    /// This source as an [`SymbolPropertiesCacheAccount`]' inner one (the only kind that answers a spec covering only the
    /// account's own listing).
    fn account_scoped(mut self) -> Self {
        self.account_scoped = true;
        self
    }

    /// The facts of `symbol` on `venue`, or the refusal saying why there are none.
    pub fn facts(
        &self,
        venue: &str,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        self.facts_via(venue, venue, symbol, self.one.as_ref(), None, true, &|_| Ok(()))
    }

    /// [`Self::facts`] for an account on `network` (`"mainnet"` or `"testnet"`, the words of
    /// `vike_model::VenueNetwork::word`): the asking ACCOUNT's network chooses the universe, never
    /// the daemon's. The venue's spec names the listing (`SymbolPropertiesListSpec::list_key`): a test or demo
    /// network with a listing of its own has a key of its own, kept and failure-remembered apart; every other
    /// network is answered exactly as [`Self::facts`] answers.
    pub fn facts_on(
        &self,
        venue: &str,
        network: &str,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let list_key = list_spec(venue).map_or(venue, |spec| spec.list_key(network));
        self.facts_via(venue, list_key, symbol, self.one.as_ref(), None, true, &|_| Ok(()))
    }

    /// [`Self::facts_on`] on the VENUE's row, never the datahub's grid (decision 0337): what the grid detector judges an
    /// order on while the venue's new grid waits for the datahub's record (`super::grid_watch::public_reader`).
    pub fn facts_on_venue(
        &self,
        venue: &str,
        network: &str,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let list_key = list_spec(venue).map_or(venue, |spec| spec.list_key(network));
        self.facts_via(venue, list_key, symbol, self.one.as_ref(), None, false, &|_| Ok(()))
    }

    /// **The grid of `symbol` on `venue` for an account on `network`, in the venue's own units, as the venue's row read
    /// here states it**: what `super::grid_cells::GridCells` lends a symbol the datahub's row does not answer (a lender
    /// with no detector), read through the same kept, single-flight listing or
    /// one-symbol slot [`Self::facts_on`] answers from. The row's grid before the venue's answer converts it (okx's
    /// contracts, binance's COIN-M lot): the exec client signs in the venue's units. A row with no usable tick or step
    /// lends nothing.
    ///
    /// # Errors
    /// The facts' own refusals: no spec, a listing that could not be read, no such row, no tick or step.
    pub fn grid_on(
        &self,
        venue: &str,
        network: &str,
        symbol: &str,
    ) -> Result<SymbolProperties, SymbolPropertiesRefusal> {
        let grid = self.row_on(venue, network, symbol)?.properties;
        if !(usable(grid.tick_size) && usable(grid.step_size)) {
            return Err(verdict(format!(
                "{venue}: instrument {symbol}: the venue's instrument list carries no tick size or step \
                 size, so there is no grid to sign on"
            )));
        }
        Ok(grid)
    }

    /// **The row [`Self::grid_on`] reads `symbol`'s grid from**, whole (the grid detector hands a NEW instrument's row to
    /// the datahub, decision 0337), through the same kept, single-flight listing or one-symbol slot.
    ///
    /// # Errors
    /// The facts' own refusals: no spec, a listing that could not be read, no such row (coded `NoInstrument`).
    pub fn row_on(
        &self,
        venue: &str,
        network: &str,
        symbol: &str,
    ) -> Result<Instrument, SymbolPropertiesRefusal> {
        let plan = self.row_plan(venue, network, symbol)?;
        let listing = match &plan.source {
            RowSource::List(key) => self.listing(key, &self.list)?,
            RowSource::One(lister_key, wanted) => match self.one.as_ref() {
                Some(lister) => self.symbol_listing(lister_key, wanted, lister)?,
                None => self.listing(lister_key, &self.list)?,
            },
        };
        let row =
            listing.get(&plan.key).or_else(|| plan.fallback.as_ref().and_then(|k| listing.get(k)));
        row.cloned().ok_or_else(|| {
            coded(
                SymbolPropertiesRefusalCode::NoInstrument,
                format!(
                    "{venue}{PROPERTIES_NO_INSTRUMENT}{} in the venue's instrument list ({})",
                    plan.symbol, plan.covers
                ),
            )
        })
    }

    /// **The whole list `symbol` of `venue` is read from on `network`**, or `None` where the venue answers it alone (its
    /// one-instrument read): the grid detector reads a whole list ONCE a pass for every watched symbol on it (decision
    /// 0337's hourly pass). `None` too for a symbol the facts do not answer.
    #[must_use]
    pub fn grid_lane(&self, venue: &str, network: &str, symbol: &str) -> Option<String> {
        match self.row_plan(venue, network, symbol).ok()?.source {
            RowSource::List(key) => Some(key),
            RowSource::One(..) => None,
        }
    }

    /// **The next read of `symbol`'s row asks the venue** (the grid detector's fresh read, decision 0337): the kept
    /// listing or one-symbol slot it is read from is dropped, so [`Self::row_on`] fetches it again, single-flight. A
    /// read in flight finishes as it began.
    pub fn refetch(&self, venue: &str, network: &str, symbol: &str) {
        let Ok(plan) = self.row_plan(venue, network, symbol) else { return };
        // The slot keys `listing` and `symbol_listing` keep them under.
        let slot = match plan.source {
            RowSource::List(key) => key,
            RowSource::One(lister_key, wanted) => format!("{lister_key}\u{1f}{wanted}"),
        };
        self.slots.lock().unwrap_or_else(PoisonError::into_inner).remove(&slot);
    }

    /// Where the row of `symbol` stands: the spec's spelling, key and source, the one plan [`Self::row_on`],
    /// [`Self::grid_lane`] and [`Self::refetch`] read.
    fn row_plan(
        &self,
        venue: &str,
        network: &str,
        symbol: &str,
    ) -> Result<RowPlan, SymbolPropertiesRefusal> {
        let Some(spec) = list_spec(venue) else { return Err(verdict(NOT_ANSWERED)) };
        let list_key = spec.list_key(network);
        let Some(covers) = spec.covers(list_key, self.account_scoped) else {
            return Err(verdict(NOT_ANSWERED));
        };
        if let Some(why) = spec.symbol_refusal(symbol, &WORDS) {
            return Err(verdict(why));
        }
        let symbol =
            if spec.case_kept(symbol) { symbol.to_string() } else { symbol.to_ascii_uppercase() };
        let key = spec.key(&symbol);
        let source = match spec.listed_elsewhere(&key, list_key) {
            Some(elsewhere) => RowSource::List(elsewhere.to_string()),
            None if self.one.is_some() && spec.one_at_a_time(&key) => {
                RowSource::One(spec.lister_key(list_key).to_string(), spec.wanted(&symbol, &key))
            }
            None => RowSource::List(list_key.to_string()),
        };
        let fallback = spec.row_fallback(&key).map(str::to_string);
        Ok(RowPlan { symbol, key, covers, source, fallback })
    }

    /// **The facts of a symbol the operator may have typed as a NAME** (a name the venue spells another way, which
    /// `resolve` turns into the venue's symbol with one read). The name is resolved first
    /// ([`Self::named`]), the facts of the RESOLVED symbol are the answer, and the answer says which symbol they
    /// are for ([`SymbolPropertiesWire::symbol`], only when it differs from `typed`), so the node admits and orders under
    /// the venue's one spelling. A symbol already in the venue's spelling resolves to itself.
    pub fn facts_by_name(
        &self,
        venue: &str,
        typed: &str,
        resolve: &dyn Fn(&str) -> Result<String, SymbolPropertiesRefusal>,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let symbol = self.named(venue, typed, resolve)?;
        let mut wire = self.facts(venue, &symbol)?;
        wire.symbol = (symbol != typed).then_some(symbol);
        Ok(wire)
    }

    /// `typed` resolved to `venue`'s symbol by `resolve`, kept (a refusal too, for a shorter time) so a name asked
    /// again within the keep time costs no venue read. NOT single-flight (two askers of one new name make two reads;
    /// the lease's own bound on running lookups, `MAX_SYMBOL_FACTS_INFLIGHT`, caps them), and a full table is
    /// emptied of its expired names and then cleared (`MAX_NAMES`): a flood of distinct names costs a read each, as
    /// before the table existed, and never grows it.
    fn named(
        &self,
        venue: &str,
        typed: &str,
        resolve: &dyn Fn(&str) -> Result<String, SymbolPropertiesRefusal>,
    ) -> Result<String, SymbolPropertiesRefusal> {
        let key = format!("{venue}\u{1f}{typed}");
        let kept = |at: &Instant, answer: &Result<String, SymbolPropertiesRefusal>| {
            self.age(*at) < if answer.is_ok() { self.ttl } else { self.failed_ttl }
        };
        if let Some((at, answer)) =
            self.names.lock().unwrap_or_else(PoisonError::into_inner).get(&key)
            && kept(at, answer)
        {
            return answer.clone();
        }
        // The read runs with no lock held.
        let answer = resolve(typed);
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if names.len() >= MAX_NAMES && !names.contains_key(&key) {
            names.retain(|_, (at, answer)| kept(at, answer));
            if names.len() >= MAX_NAMES {
                names.clear();
            }
        }
        names.insert(key, (self.now(), answer.clone()));
        answer
    }

    /// [`Self::facts`] with the per-symbol source (`one`) or the whole-list source (`whole`, instead of
    /// this source's own) supplied by the caller (the credentialed venue's, which holds the asking
    /// account's credentials and so cannot be kept here), and `check` run on the
    /// instrument's row once it is found, before any grid check: the hook the account-scoped venues' own
    /// fences (a currency, an instrument class) use, so a refusal names the fundamental reason instead
    /// of a grid detail. `list_key` names the whole listing asked for (the venue's slug, or the network's own
    /// key, `SymbolPropertiesListSpec::list_key`): the slot it is kept under and the key the [`InstrumentList`] is
    /// called with.
    ///
    /// Generic over the venue's [`SymbolPropertiesListSpec`] (`symbol_facts_specs::list_spec`), asked in the trait's
    /// order; what every venue shares stays here: the not-found words, the `.P` lane's linear rule, the fully-funded
    /// default and the tick and step checks. `datahub`: the row found is answered on the datahub's grid where
    /// [`Self::on_datahub_grid`] says so.
    fn facts_via(
        &self,
        venue: &str,
        list_key: &str,
        symbol: &str,
        one: Option<&SymbolLister>,
        whole: Option<&InstrumentList>,
        datahub: bool,
        check: &dyn Fn(&Instrument) -> Result<(), CarriedRefusal>,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let Some(spec) = list_spec(venue) else { return Err(verdict(NOT_ANSWERED)) };
        let Some(covers) = spec.covers(list_key, self.account_scoped) else {
            return Err(verdict(NOT_ANSWERED));
        };
        if let Some(why) = spec.symbol_refusal(symbol, &WORDS) {
            return Err(verdict(why));
        }
        let symbol =
            if spec.case_kept(symbol) { symbol.to_string() } else { symbol.to_ascii_uppercase() };
        let key = spec.key(&symbol);
        if let Some(listing) = spec.listed_elsewhere(&key, list_key) {
            let row = self.listing(listing, &self.list)?.get(&key).cloned().map(|row| {
                datahub.then(|| self.on_datahub_grid(&symbol, &row)).flatten().unwrap_or(row)
            });
            let answer = spec
                .answered_elsewhere(&key, list_key, row.as_ref(), vike_model::now_ms(), &WORDS)
                .map_err(|refusal| worded(venue, refusal))?;
            return answered(spec, &symbol, answer.properties.unwrap_or_default(), answer, false);
        }
        let single = one.filter(|_| spec.one_at_a_time(&key));
        let listing = match single {
            Some(lister) => {
                self.symbol_listing(spec.lister_key(list_key), &spec.wanted(&symbol, &key), lister)?
            }
            None => self.listing(list_key, whole.unwrap_or(&self.list))?,
        };
        let row =
            listing.get(&key).or_else(|| spec.row_fallback(&key).and_then(|k| listing.get(k)));
        let Some(row) = row else {
            // The venue's own not-found words are its verdict; the shared ones say the list has no such instrument.
            return Err(single.and_then(|_| spec.not_found(&symbol)).map_or_else(
                || {
                    coded(
                        SymbolPropertiesRefusalCode::NoInstrument,
                        format!(
                            "{venue}{PROPERTIES_NO_INSTRUMENT}{symbol} in the venue's instrument list ({covers})"
                        ),
                    )
                },
                verdict,
            ));
        };
        let on_datahub = datahub.then(|| self.on_datahub_grid(&symbol, row)).flatten();
        let row = on_datahub.as_ref().unwrap_or(row);
        check(row).map_err(verdict)?;
        let answer = spec
            .row_answer(&symbol, &key, row, vike_model::now_ms(), &WORDS)
            .map_err(|refusal| worded(venue, refusal))?;
        if !answer.whole
            && key.ends_with(".P")
            && row.contract.margining() != Some(Margining::Linear)
        {
            return Err(verdict(format!(
                "{venue}: {symbol} is {}, not a linear perpetual; the gatewayhub trades linear \
                 perpetuals only",
                row.contract_type.as_deref().unwrap_or("a non-linear contract")
            )));
        }
        // A FULLY FUNDED row is answered `Cash` at a margin rate of 1, never liquidated: a SPOT lane's pair (the
        // mode the node books a spot MOUNT in, `vike_catalog::names_spot_pair`; a venue whose spec states the mode
        // already keeps its own) and a prediction market's outcome share, bought outright for its price.
        let fully_funded = !answer.whole
            && (matches!(row.contract, Contract::PredictionOutcome(_))
                || (matches!(row.contract, Contract::CryptoSpot)
                    && vike_catalog::names_spot_pair(venue, &symbol)));
        answered(spec, &symbol, answer.properties.unwrap_or(row.properties), answer, fully_funded)
    }

    /// **`row` on the datahub's grid** (decision 0337; the module doc): a lent venue's row, read from any network's
    /// list, takes the grid (`properties`) the door's grids state of `symbol` (its user name: the lent cell's, else the
    /// datahub's kept row's), the rest of the row staying the venue's. `None` (the row as read answers) with no grids
    /// handed in, for an account's own listing, a venue whose grids are not lent, no grid of the symbol or one with no
    /// usable tick or lot, and a grid equal to the read one.
    fn on_datahub_grid(&self, symbol: &str, row: &Instrument) -> Option<Instrument> {
        let grids = self.datahub.as_ref()?;
        if self.account_scoped || !lent_venue(row.venue) {
            return None;
        }
        let grid = grids(row.venue, symbol)?;
        (usable(grid.tick_size) && usable(grid.step_size) && grid != row.properties)
            .then(|| row.clone().with_properties(grid))
    }
}

/// The words of the wire a bridge's spec puts in its sentences (no bridge names the wire).
const WORDS: SymbolPropertiesWords = SymbolPropertiesWords {
    not_answered: NOT_ANSWERED,
    no_instrument: PROPERTIES_NO_INSTRUMENT,
    expired: PROPERTIES_EXPIRED,
};

/// Where one symbol's row is read ([`SymbolPropertiesCache::row_plan`]).
struct RowPlan {
    /// The symbol as the spec spells it.
    symbol: String,
    /// The key its row stands under in a listing.
    key: String,
    /// What the listing covers, for the not-found words.
    covers: &'static str,
    source: RowSource,
    /// The second key the row may stand under.
    fallback: Option<String>,
}

/// A row's read: a whole list (its key), or the venue's own read of one symbol (the lister's key, the venue's spelling).
enum RowSource {
    List(String),
    One(String, String),
}

/// Whether a tick or step is one an order can be put on: finite and above zero.
fn usable(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

/// **The shared tail of every list-answered venue's facts**: the grid answered must carry a tick and a step, then the
/// venue's own grid fence (`SymbolPropertiesListSpec::grid_refusal`), then the answer on the wire, a fully funded
/// row's `Cash` mode and margin rate of 1 filling what the spec left unstated.
fn answered(
    spec: &dyn SymbolPropertiesListSpec,
    symbol: &str,
    properties: SymbolProperties,
    answer: SymbolPropertiesListAnswer,
    fully_funded: bool,
) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    let venue = spec.venue();
    for (what, value) in [("tick size", properties.tick_size), ("step size", properties.step_size)]
    {
        if !usable(value) {
            return Err(verdict(format!(
                "{venue}: instrument {symbol}: the venue's instrument list carries no {what} \
                 (missing or zero)"
            )));
        }
    }
    if let Some(why) = spec.grid_refusal(symbol, &properties) {
        return Err(verdict(why));
    }
    Ok(SymbolPropertiesWire {
        properties,
        contract_value: answer.contract_value,
        margin_mode: answer.margin_mode.or(fully_funded.then_some(vike_model::MarginMode::Cash)),
        margin_rate: answer.margin_rate.or(fully_funded.then_some(1.0)),
        ..SymbolPropertiesWire::default()
    })
}

/// One account's way to read ONE symbol's rows from its venue (the argument is the venue's symbol): it
/// owns what the call needs (for example a catalog holding the account's sandbox config), so it can be kept
/// past the borrow of the credentials.
pub type AccountLister = Arc<dyn Fn(&str) -> Result<Vec<Instrument>, String> + Send + Sync>;

/// **The facts of a venue whose instruments sit behind the asking account's OWN credentials** (decision 0174
/// verdict 1 says "public list", which such a venue has none of). It is [`SymbolPropertiesCache`] with the symbol source
/// supplied per ask, and everything
/// that bounds a public lookup bounds this one: an asset is kept for [`LISTING_TTL`] and fetched
/// single-flight per `(account, symbol)`, a failed fetch is remembered for [`FAILED_TTL`], and "no such
/// asset" for [`FAILED_TTL`] too. ⚠ The WHOLE asset list (several MB) is never read here: one lookup is
/// one small request. Everything is kept PER ACCOUNT (the caller's `account` key): a failure (an account
/// with no credentials reads nothing, and that refusal is its own) is never handed to another account, and
/// a fetch always runs with the credentials of the account it is for. The credentials never leave the
/// lister.
///
/// **Two ways to read, one set of bounds.** [`Self::facts`] reads ONE symbol per request;
/// [`Self::listed`] reads the account's WHOLE list per request, with the account's currency (a venue with no
/// per-symbol filter, whose currency is the account's too). Both are kept per account.
pub struct SymbolPropertiesCacheAccount {
    accounts: Mutex<HashMap<String, Arc<AccountSlot>>>,
    /// How long a failed fetch is remembered (by account slot): [`FAILED_TTL`], or [`SESSION_FAILED_TTL`]
    /// for a source whose fetch is a whole authenticated session.
    failed_ttl: Duration,
}

impl Default for SymbolPropertiesCacheAccount {
    fn default() -> Self {
        Self::with_failed_ttl(FAILED_TTL)
    }
}

/// One account's list of ALL its instruments and its currency, read with its own credentials the way its
/// venue's bridge reads them (one session, or an account summary and an instrument list).
pub type CurrencyLister = Arc<dyn Fn() -> Result<(String, Vec<Instrument>), String> + Send + Sync>;

/// One account's state in [`SymbolPropertiesCacheAccount`]: the bounded source and the currency of its last whole listing.
/// ⚠ It holds NO reader of the account's list: that holds the account's grant, so [`SymbolPropertiesCacheAccount::listed`]
/// takes it per ask and drops it when the ask returns.
struct AccountSlot {
    facts: SymbolPropertiesCache,
    /// The currency of the last successful whole listing (written by the per-ask reader `listed` builds).
    currency: Arc<Mutex<Option<String>>>,
}

impl AccountSlot {
    fn open(failed_ttl: Duration) -> Self {
        let facts = SymbolPropertiesCache::with_ttls(
            // Reached only by a venue asked through neither reader: `facts` answers per symbol, `listed`
            // brings its own list.
            Arc::new(|venue| {
                Err(format!("{venue}: this venue's assets are read one symbol at a time"))
            }),
            LISTING_TTL,
            failed_ttl,
        )
        .account_scoped();
        Self { facts, currency: Arc::default() }
    }
}

impl SymbolPropertiesCacheAccount {
    /// A source with no account yet: [`Self::facts`] opens one per account key it is asked for.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// [`Self::new`] remembering a failed fetch for `failed_ttl` (a source whose fetch is a session).
    #[must_use]
    pub fn with_failed_ttl(failed_ttl: Duration) -> Self {
        Self { accounts: Mutex::new(HashMap::new()), failed_ttl }
    }

    /// The slot of `account`, opened on first use.
    fn slot(&self, account: &str) -> Arc<AccountSlot> {
        let mut accounts = self.accounts.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            accounts
                .entry(account.to_string())
                .or_insert_with(|| Arc::new(AccountSlot::open(self.failed_ttl))),
        )
    }

    /// The facts of `symbol` on `venue` for `account` (any stable text that names ONE account: label and
    /// tier), reading the symbol through `lister` when that account's kept rows are stale.
    pub fn facts(
        &self,
        account: &str,
        venue: &str,
        symbol: &str,
        lister: AccountLister,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let one: SymbolLister = Arc::new(move |_venue, symbol| lister(symbol));
        self.slot(account)
            .facts
            .facts_via(venue, venue, symbol, Some(&one), None, false, &|_| Ok(()))
    }

    /// The facts of `symbol` on `venue` for `account`, from the account's WHOLE list read through
    /// `lister` when the kept one is stale (one read per [`LISTING_TTL`], single-flight, a failure
    /// remembered). `check` runs on the instrument's row with the account's currency once the row is
    /// found, before any grid check (the venue's own fence: `SymbolPropertiesCache::facts_via`); with no currency
    /// known, no row is admitted. ⚠ `lister` holds the account's grant: it is used for THIS ask and
    /// dropped when it returns (nothing in a slot keeps it).
    pub fn listed(
        &self,
        account: &str,
        venue: &str,
        symbol: &str,
        lister: CurrencyLister,
        check: &dyn Fn(&Instrument, &str) -> Result<(), CarriedRefusal>,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let slot = self.slot(account);
        let currency = Arc::clone(&slot.currency);
        let whole: InstrumentList = Arc::new(move |_venue| {
            let (deposit, rows) = lister()?;
            *currency.lock().unwrap_or_else(PoisonError::into_inner) = Some(deposit);
            Ok(rows)
        });
        slot.facts.facts_via(venue, venue, symbol, None, Some(&whole), false, &|row| {
            let held = slot.currency.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let Some(currency) = held else {
                // Unreachable after a listing, and fail-closed if it ever is: no currency, no admission.
                return Err(format!(
                    "{venue}: the account's currency is not known, so a quote currency cannot be \
                     checked against it"
                )
                .into());
            };
            check(row, &currency)
        })
    }
}

/// **The per-account facts (`T`: [`SymbolPropertiesCacheAccountListed`]) of every account of one venue, each kept for the
/// CREDENTIALS it was read with.** The map is keyed by the wire account text (`""` = the default account),
/// and each entry carries a non-reversible fingerprint of the account id behind it (`None` = the venue has
/// none, or the account holds no credentials). An operator who swaps the credentials under one label
/// (another account, with its own instrument list and its own currency) changes the fingerprint, and the
/// next ask gets a FRESH `T`: otherwise the old account's listing and currency would answer for up to
/// [`LISTING_TTL`], and the currency fence would judge a pair against a currency the account no longer
/// holds. Only the fingerprint is kept: no token, no account id.
pub struct PerAccount<T> {
    held: Mutex<HashMap<String, Held<T>>>,
}

/// One label's facts and the fingerprint of the credentials they were read with.
type Held<T> = (Option<u64>, Arc<T>);

impl<T> Default for PerAccount<T> {
    fn default() -> Self {
        Self { held: Mutex::new(HashMap::new()) }
    }
}

impl<T: Default> PerAccount<T> {
    /// The facts of `account` read with the credentials whose fingerprint is `fingerprint`: the held ones
    /// while the fingerprint is unchanged, a fresh one (replacing the held one, so the map never outgrows
    /// the accounts) when it changed.
    pub fn of(&self, account: &str, fingerprint: Option<u64>) -> Arc<T> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = held.entry(account.to_string()).or_insert_with(|| (fingerprint, Arc::default()));
        if slot.0 != fingerprint {
            *slot = (fingerprint, Arc::default());
        }
        Arc::clone(&slot.1)
    }
}

/// **One account's facts of a venue whose instrument list and currency are the ACCOUNT's** (`S`: the bridge's
/// [`SymbolPropertiesAccountSpec`] of a venue whose spec covers only the account's own listing):
/// [`SymbolPropertiesCacheAccount::listed`] (the account's own listing, one read per ten minutes, single-flight, a failure remembered for
/// [`SESSION_FAILED_TTL`] when one read is a whole authenticated session, else [`FAILED_TTL`]) plus the venue's
/// fences, run in the spec's order: the asking node's row refusal with the account's currency BEFORE any grid check,
/// the generic grid checks, then the adapter's grid fence on the grid the answer carries. Unlike a shared per-symbol
/// listing there is one of these per account ([`PerAccount`], which `TradeLaneBridge` keeps).
pub struct SymbolPropertiesCacheAccountListed<S> {
    facts: SymbolPropertiesCacheAccount,
    spec: PhantomData<fn() -> S>,
}

impl<S: SymbolPropertiesAccountSpec> Default for SymbolPropertiesCacheAccountListed<S> {
    fn default() -> Self {
        Self::with_failed_ttl(if S::LISTING_IS_A_SESSION { SESSION_FAILED_TTL } else { FAILED_TTL })
    }
}

impl<S: SymbolPropertiesAccountSpec> SymbolPropertiesCacheAccountListed<S> {
    /// These facts remembering a failed listing for `failed_ttl` (the tests').
    #[must_use]
    pub fn with_failed_ttl(failed_ttl: Duration) -> Self {
        Self { facts: SymbolPropertiesCacheAccount::with_failed_ttl(failed_ttl), spec: PhantomData }
    }

    /// The facts of `symbol` (the engine's spelling) for a node that converts NOTHING, listing through `lister`
    /// when the kept listing is stale: the account's currency and its instrument rows.
    pub fn facts(
        &self,
        symbol: &str,
        lister: CurrencyLister,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        // The row, kept from the row check for the grid fence below: the wire facts carry the grid, not the class.
        let seen = RefCell::new(None::<Instrument>);
        let wire = self.facts.listed(
            S::VENUE.word(),
            S::VENUE.word(),
            symbol,
            lister,
            &|row, currency| {
                *seen.borrow_mut() = Some(row.clone());
                S::plain_refusal(symbol, row, currency).map_or(Ok(()), Err)
            },
        )?;
        if let Some(row) = seen.into_inner()
            && let Some(why) = S::grid_refusal(symbol, &row, &wire.properties)
        {
            return Err(verdict(why));
        }
        Ok(wire)
    }

    /// [`Self::facts`] for a node that CONVERTS a quote currency (`TradeUp::SymbolProperties::quoted`, decision 0183,
    /// phase 1): a symbol quoted in the account's own currency is answered exactly as before; one quoted in ANOTHER
    /// is answered with its quote currency and the rate `rate` reads for it (asked NOW: only the listing is kept,
    /// never a rate), instead of being refused for that alone. The row fence is the converting one (every refusal
    /// but the foreign quote), the adapter's grid fence still runs, and a row `rate` cannot price is refused: no
    /// rate, no admission. The answer states the ledger it is in (the listing's currency, which the rate was read
    /// against): the node refuses it when its engine was anchored to another (second review, HIGH-1).
    pub fn facts_quoted(
        &self,
        symbol: &str,
        lister: CurrencyLister,
        rate: &RateSource,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        // The row and the account's currency, kept from the row check.
        let seen = RefCell::new(None::<(Instrument, String)>);
        let mut wire = self.facts.listed(
            S::VENUE.word(),
            S::VENUE.word(),
            symbol,
            lister,
            &|row, currency| {
                if let Some(why) = S::quoted_refusal(symbol, row, currency) {
                    return Err(why);
                }
                *seen.borrow_mut() = Some((row.clone(), currency.to_string()));
                Ok(())
            },
        )?;
        let (row, currency) = seen.into_inner().ok_or_else(|| {
            verdict(format!(
                "{}: the account's currency is not known, so a quote currency cannot be converted",
                S::VENUE
            ))
        })?;
        if let Some(why) = S::grid_refusal(symbol, &row, &wire.properties) {
            return Err(verdict(why));
        }
        if let Some(quoted) = rate(&S::rate_subject(symbol, &row), &currency)? {
            wire.quote_rate = Some(quoted.account_per_quote.get());
            wire.quote_currency = Some(quoted.quote_currency);
            wire.rate_as_of_ms = Some(quoted.as_of_ms);
        }
        wire.account_currency = vike_model::Asset::from_word(&currency);
        Ok(wire)
    }
}

/// How [`SymbolPropertiesCacheAccountListed::facts_quoted`] asks the venue for a conversion, handed in by the composition (this module names no bridge): `(the spec's rate subject, the account's
/// currency)`, the subject being what the venue's spec names (an instrument, or the row's QUOTE CURRENCY). `Ok(None)` = the instrument is quoted in the home currency,
/// so nothing converts; `Ok(Some(rate))` = it is quoted in another and this is the rate (`vike_model`'s one record:
/// account-currency units per ONE quote-currency unit, finite and positive by its type, stamped with the moment
/// the venue was asked); `Err` = no rate could be had, or the instrument names no quote currency, as its refusal. The
/// symbol is then NOT admitted: an absent rate is never read as par.
pub type RateSource =
    Arc<dyn Fn(&str, &str) -> Result<Option<QuoteRate>, SymbolPropertiesRefusal> + Send + Sync>;

/// A refusal of the kind `code`, in the operator's `reason`: a bridge's refusal keeps its id on the wire
/// (`SymbolPropertiesRefusal::refusal_id`), free text and the daemon's own words have none.
pub(crate) fn coded(
    code: SymbolPropertiesRefusalCode,
    reason: impl Into<CarriedRefusal>,
) -> SymbolPropertiesRefusal {
    let reason = reason.into();
    let refusal_id = reason.declared_id().map(str::to_owned);
    SymbolPropertiesRefusal { code, reason: reason.text().to_owned(), refusal_id }
}

/// **A verdict on the symbol**, in the operator's `reason`: what every refusal is unless the place that builds it
/// says it is another kind ("not now", "gone").
pub(crate) fn verdict(reason: impl Into<CarriedRefusal>) -> SymbolPropertiesRefusal {
    coded(SymbolPropertiesRefusalCode::Verdict, reason)
}

/// A bridge's "not now" detail worded `{venue}: {marker}: {why}` (its BARE text), its id kept.
pub(crate) fn not_now(venue: &str, marker: &str, why: &CarriedRefusal) -> CarriedRefusal {
    CarriedRefusal::new(why.declared_id().map(str::to_owned), format!("{venue}: {marker}: {why}"))
}

/// **A bridge's refusal of a symbol, on the wire**: a verdict and a gone instrument pass as their own sentence under
/// their code; the two "not now" kinds are worded `<venue>: <marker>: <detail>` with the wire's own markers
/// ([`PROPERTIES_LIST_UNAVAILABLE`], [`PROPERTIES_RATE_UNAVAILABLE`]) and coded so the node asks again and remembers
/// nothing about the symbol. The one place a bridge's [`SymbolPropertiesError`] meets the wire.
pub(crate) fn worded(venue: &str, refusal: SymbolPropertiesError) -> SymbolPropertiesRefusal {
    match refusal {
        SymbolPropertiesError::Refused(why) => verdict(why),
        SymbolPropertiesError::NoInstrument(why) => {
            coded(SymbolPropertiesRefusalCode::NoInstrument, why)
        }
        SymbolPropertiesError::Expired(why) => coded(SymbolPropertiesRefusalCode::Expired, why),
        SymbolPropertiesError::ListUnavailable(why) => coded(
            SymbolPropertiesRefusalCode::ListUnavailable,
            not_now(venue, PROPERTIES_LIST_UNAVAILABLE, &why),
        ),
        SymbolPropertiesError::RateUnavailable(why) => coded(
            SymbolPropertiesRefusalCode::RateUnavailable,
            not_now(venue, PROPERTIES_RATE_UNAVAILABLE, &why),
        ),
    }
}

/// **A refusal on its way back out of a bridge call that also hands back the gatewayhub's own** (ibkr's converting
/// facts read the kept lookup through the bridge): the gatewayhub's, coded where it was built, or the bridge's, worded
/// once at the end ([`Self::worded`]).
#[cfg(feature = "ibkr")]
pub(crate) enum Carried {
    /// The gatewayhub's own refusal, as it was coded.
    Coded(SymbolPropertiesRefusal),
    /// The bridge's.
    Bridge(SymbolPropertiesError),
}

#[cfg(feature = "ibkr")]
impl From<SymbolPropertiesError> for Carried {
    fn from(refusal: SymbolPropertiesError) -> Self {
        Self::Bridge(refusal)
    }
}

#[cfg(feature = "ibkr")]
impl Carried {
    /// The refusal on the wire: the gatewayhub's as it came, the bridge's through [`worded`].
    pub(crate) fn worded(self, venue: &str) -> SymbolPropertiesRefusal {
        match self {
            Self::Coded(refusal) => refusal,
            Self::Bridge(refusal) => worded(venue, refusal),
        }
    }
}

/// **A bridge's answer for a symbol, on the wire**: the grid, what one unit of quantity stands for (`None` = the wire's
/// default, linear 1.0), the symbol's own margin rate when the venue states one, the quote currency with its rate and
/// its stamp when the symbol is quoted in another currency than the account's (absent at par, exactly as an older
/// daemon answers), and the ledger currency the answer is expressed in (`account_currency`, `None` = no statement), so the
/// node can refuse an answer in a currency its engine was not anchored to. The ONE mapping every venue's answer takes
/// (a converted answer and a plain one alike); it names no venue.
pub(crate) fn wire_facts(
    properties: SymbolProperties,
    contract_value: Option<ContractValue>,
    margin_rate: Option<f64>,
    quote: Option<QuoteRate>,
    account_ccy: Option<String>,
) -> SymbolPropertiesWire {
    SymbolPropertiesWire {
        properties,
        contract_value,
        margin_rate,
        quote_currency: quote.as_ref().map(|q| q.quote_currency),
        quote_rate: quote.as_ref().map(|q| q.account_per_quote.get()),
        rate_as_of_ms: quote.map(|q| q.as_of_ms),
        account_currency: account_ccy.as_deref().and_then(vike_model::Asset::from_word),
        ..SymbolPropertiesWire::default()
    }
}

/// **The wire's answer as a bridge writes it** (`vike_bridge_core::symbol_properties::SymbolPropertiesAnswer`): a
/// bridge's spec builds its answer through it, so its mapping of the venue's own types stays in the bridge, and the
/// parts land on the wire through the one [`wire_facts`]. A newtype because neither the trait nor the wire's type is
/// this crate's.
pub(crate) struct WireAnswer(pub(crate) SymbolPropertiesWire);

impl SymbolPropertiesAnswer for WireAnswer {
    fn of(
        properties: SymbolProperties,
        contract_value: Option<ContractValue>,
        margin_rate: Option<f64>,
        quote: Option<QuoteRate>,
        account_ccy: Option<String>,
    ) -> Self {
        Self(wire_facts(properties, contract_value, margin_rate, quote, account_ccy))
    }

    fn with_rate(mut self, rate: QuoteRate, ledger: String) -> Self {
        self.0.quote_currency = Some(rate.quote_currency);
        self.0.quote_rate = Some(rate.account_per_quote.get());
        self.0.rate_as_of_ms = Some(rate.as_of_ms);
        self.0.account_currency = vike_model::Asset::from_word(&ledger);
        self
    }
}

impl std::fmt::Debug for SymbolPropertiesCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SymbolProperties").field("ttl", &self.ttl).finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "symbol_facts_tests.rs"]
mod symbol_facts_tests;

#[cfg(test)]
#[path = "symbol_facts_one_tests.rs"]
mod symbol_facts_one_tests;

#[cfg(test)]
#[path = "symbol_facts_oanda_grid_tests.rs"]
mod symbol_facts_oanda_grid_tests;

#[cfg(test)]
#[path = "symbol_facts_pin_tests.rs"]
mod symbol_facts_pin_tests;
