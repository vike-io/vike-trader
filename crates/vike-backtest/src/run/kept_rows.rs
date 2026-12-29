//! **The KEPT instrument rows a run reads its per-symbol facts from**: the datahub's lists
//! (`<project>/instruments/<venue>.json`, which only the datahub reads and writes:
//! `docs/decisions/0084-only-the-datahub-touches-the-store.md`), asked ONCE per run by the door that resolves the
//! profile (`ProfileBacktest::read_kept_rows`) through the run's own store (`vike_data::HistoryStore::kept_instruments`,
//! the datahub's `Request::InstrumentLists`). Six readers:
//!
//! - an input's coverage: its market's session class (`crate::run::data_plan`'s trading calendar over
//!   `vike_catalog::trading_calendar`);
//! - the ledger guard: a symbol's fiat quote (`vike_catalog::kept_fiat_quote`);
//! - the coin ledger: an inverse contract's face where only its row states it (`vike_catalog::kept_contract_value`);
//! - the strategy's tick where `[risk]` states none ([`KeptRows::ticks`], the owner's rulings of 2026-11-19 and
//!   2026-12-28; under `run.attach_dated_ticks` only where no dated properties record states one either): the row's
//!   TICK alone, its lot and minimums unread;
//! - the fill grid of a run under `exchange.snap_to_properties` ([`KeptRows::grids`], decision 0337 and the owner's
//!   ruling of 2026-12-20): the row's grid as live reads it, the list's NOW for the whole run, a venue's symbol its
//!   kept list holds no row of refused (a series no list covers runs with no grid, as before);
//! - the commission of a run that states none ([`KeptRows::commissions`], the owner's law of 2026-12-25): the venue's
//!   commission table by the row, else none; and the currency a row names for its money amount
//!   ([`KeptRows::commissions_in_account_currency`], the owner's word of 2026-12-27).
//!
//! A series with no kept row keeps today's answer for each reader (class unknown, the quote and the face its name
//! gives, no commission from the table) and the run's data warnings name it; a binance COIN-M or okx inverse series, whose face no name gives, is
//! refused (`crate::run::run_ledger_coin`). A store that serves no kept list (`Ok(None)`: a test's store, the
//! lab's, anything but the datahub's handle) hands nothing and warns nothing, so such a run is what it was before the
//! lists reached a backtest, but for that refusal.
//!
//! A door that knows the venues its run reads (`crate::run::data_plan::kept_venues`: its series, the
//! inputs the strategy declares, its conversion pairs and option chain) asks for those venues' rows alone
//! (`vike_data::HistoryStore::kept_instruments_and_splits_of`), and every lookup after is of one of them, so it answers
//! what the whole lists answer. A sandboxed child asks its parent the same way
//! (`crates/vike-backtesthub/src/strategy_sandbox/pipe_store.rs`'s `PipeHistStore`).
//!
//! ⚠ **A venue the door did not ask is never answered "no row"** ([`KeptRows::asked`]): a missing row changes money
//! (no commission from the table, no grid, the name's quote and face), so a lookup outside the asked venues is a
//! fault, said out loud. A name with a venue part (an input, a conversion pair) and a series' splits are refused in
//! words ([`KeptRows::refuse_unasked`], through [`KeptRows::store_name`] and [`KeptRows::splits_of`]);
//! [`KeptRows::row`] of such a venue PANICS (it has no error to answer, and the daemon answers a job's panic in
//! words). Whoever adds a lookup of another venue adds that venue to `crate::run::data_plan::kept_venues` first.
//!
//! # The names (decision 0290)
//!
//! A profile's symbols, a strategy's inputs and a conversion pair name an instrument by its USER name, typed in any
//! ASCII case (`bybit` `btcusdt.p`); the series read is its STORE name ([`KeptRows::store_name`]: the one row of
//! the venue's kept list the name names, `vike_catalog::names_of_user_name`). A name its venue's list carries no row
//! of, or no list at all, is refused before the run in the translator's words; a polymarket name is an outcome's
//! token id (`vike_catalog::is_outcome_token`), which no list needs to carry; the user venue's series (decision 0272)
//! is no venue's instrument and is read as typed. Where no list was served ([`KeptRows::lists`] `None`: a test's
//! store, a datahub too old to keep them) every name is read as typed, as before decision 0290. Every fact lookup
//! after that is by the store name (`vike_catalog::kept_row_of_store_name`).
//!
//! # The operator's share splits ([`KeptRows::splits`], decision 0289)
//!
//! Served by the datahub with the same lists (`vike_data::HistoryStore::stock_splits`), asked by the same doors, of the
//! same venues. A run reading a series that has a split from the venue's own
//! candles adjusts it ([`KeptRows::adjust_for_splits`], as TradingView shows a share's history): every bar earlier than
//! a split has its prices divided by the ratio and its volume multiplied by it, later splits compounding, and the
//! report says so in one line per split. The stored bars are never rewritten. A series with no split, a lane's bars
//! and a file's bars (which may come adjusted already) are read as they are, and a store that serves no splits adjusts
//! nothing, so every run that names no split's series is what it was.

use std::sync::Arc;

use vike_analytics::record::DataWarning;
use vike_data::{HistoryStore, HistoryStoreError};
use vike_fills::costs::commission_schedule_of;
use vike_marketdata::Bar;
use vike_model::{Instrument, SeriesOrigin, StockSplit, StoreKindId, SymbolProperties};

use crate::HarnessError;
use crate::run::data_notes::NoteBacktestData;
use crate::run::profile::ProfileData;
use crate::run::refusals::RefusalBacktestProfile;
use crate::run::tick_replay::ProfileDataSeries;

/// How a split's report line starts ([`KeptRows::adjust_for_splits`], `NoteBacktestData::SplitAdjusted`'s words): a run
/// says each such line once, whichever read made it (`crate::run::dispatch`'s `load_series_bars`, and the search's shared bars that replay its lines).
pub(crate) const SPLIT_ADJUSTED: &str = "split-adjusted:";

/// What a run holds of the kept lists (`ProfileBacktest::kept`). `Default`: nothing asked, nothing warned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptRows {
    /// The kept row of each of the run's series that has one, and every row served of a venue whose row can name a
    /// session class (`vike_catalog::session_venue`), because a strategy's inputs on such a venue are named only by the
    /// built strategy (a door that names them is served their rows alone). In the lists' order. Shared by every copy of the profile (a search point's, a walk window's).
    pub rows: Arc<Vec<Instrument>>,
    /// The run's sentences about what the rows do not cover: added to its data warnings (`crate::run::data_plan::enforce`).
    pub warnings: Vec<DataWarning>,
    /// The operator's share splits, every series' (an input's series is named only by the built strategy): what
    /// [`Self::adjust_for_splits`] reads. Empty: nothing is adjusted.
    pub splits: Vec<StockSplit>,
    /// Every kept row the store served, every venue's (an input's venue is named only by the built strategy): what
    /// [`Self::store_name`] reads a typed name against. Of a venue the door named its lookups of, only the rows those
    /// names read (`crate::run::data_plan::kept_venues_and_names`). `None`: no list was served, and a name is read as
    /// typed.
    pub lists: Option<Arc<Vec<Instrument>>>,
    /// The row of each of the run's own series, resolved ONCE where the rows are kept ([`Self::of`]) and read by
    /// [`Self::row`] after: a run's lookups of its series (a search point makes 12 of one series) compare its names
    /// instead of walking the venue's list and building a store name per row. Shared by every copy of the profile.
    pub resolved: KeptRowsResolved,
    /// **A recorded polymarket token's facts, its row for a run** (PM-2): `(venue, store name, facts)` of each of the
    /// run's polymarket series whose facts the datahub's recorder wrote beside its rows (`kind=properties`, classed a
    /// prediction market), the latest, read once by the door of a run under `exchange.snap_to_properties`
    /// ([`Self::with_recorded_facts`]). What [`Self::grids`] answers such a series with. Empty: none read.
    pub facts: Vec<(String, String, SymbolProperties)>,
    /// **The venues whose rows the door asked its store for** (`ProfileBacktest::read_kept_rows`, over
    /// `crate::run::data_plan::kept_venues`), where it asked some and the store served lists. `None`: every
    /// venue's rows are here (asked whole, or handed whole), or no list was served. A lookup of a venue outside
    /// them is refused ([`Self::refuse_unasked`]), never answered "no row".
    pub asked: Option<Vec<SeriesOrigin>>,
}

/// [`KeptRows::resolved`]: each series as `(venue, store name)` with its row's place in the rows it was resolved
/// against, which it HOLDS, so no other list can take their place while it does: [`KeptRows::row`] reads it only while
/// [`KeptRows::rows`] are those rows (rows set by hand after are walked as before). A cache of the rows, so every two
/// are equal.
#[derive(Debug, Clone, Default)]
pub struct KeptRowsResolved {
    rows: Arc<Vec<Instrument>>,
    series: Arc<Vec<(String, String, Option<usize>)>>,
}

impl PartialEq for KeptRowsResolved {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl KeptRows {
    /// **Ask `store` for the kept lists and keep what a run of `series` (`(venue, symbol)`) reads** ([`Self::of`]),
    /// and for the operator's share splits ([`Self::with_splits`]): of `venues` alone
    /// (`crate::run::data_plan::kept_venues`), every venue's for `None`. A store that serves none is
    /// [`Self::default`]; one that fails is no rows and the failure as the warning.
    pub fn read(
        store: &dyn HistoryStore,
        series: &[(String, String)],
        venues: Option<&[SeriesOrigin]>,
    ) -> Self {
        let (answer, splits) = match venues {
            Some(venues) => store.kept_instruments_and_splits_of(venues),
            None => store.kept_instruments_and_splits(),
        };
        let needing = Self::needing_rows(store, answer.as_ref().map(Option::as_deref), series);
        Self::answered(answer, &needing)
            .with_splits(splits.as_ref().map(Option::as_deref))
            .with_asked(venues)
    }

    /// These rows as the answer of a store asked `venues` alone ([`Self::asked`]; `None`: every venue's). Kept only
    /// where lists were served: a store that serves none answers every venue alike, whatever was asked.
    #[must_use]
    pub fn with_asked(mut self, venues: Option<&[SeriesOrigin]>) -> Self {
        if self.lists.is_some() {
            self.asked = venues.map(<[SeriesOrigin]>::to_vec);
        }
        self
    }

    /// **`series` without the ones whose facts the store RECORDED beside their rows and no kept row names** (PM-2):
    /// a recorded polymarket outcome token's facts row (`kind=properties`, classed a prediction market, written by
    /// the datahub's recorder) is that token's row for a run, and an outcome token's kept row would add nothing a
    /// reader here asks (its quote is the venue's USDC, it has no face and its venue's commission table is free), so such a series is not named
    /// missing. Rows recorded before the facts were have none, and stay named. A store that serves no kept list, or
    /// fails to, keeps every series.
    pub fn needing_rows(
        store: &dyn HistoryStore,
        answer: Result<Option<&[Instrument]>, &HistoryStoreError>,
        series: &[(String, String)],
    ) -> Vec<(String, String)> {
        let Ok(Some(all)) = answer else { return series.to_vec() };
        let recorded = |v: &str, s: &str| recorded_facts(store, v, s).ok().flatten().is_some();
        series
            .iter()
            .filter(|(v, s)| {
                vike_catalog::kept_row_of_store_name(all, v, s).is_ok() || !recorded(v, s)
            })
            .cloned()
            .collect()
    }

    /// These rows with the recorded facts of each of `series`' (`(venue, store name)`) polymarket tokens that has
    /// them ([`Self::facts`], PM-2): what a door whose run snaps reads, once, beside the lists. No other venue's
    /// series is asked, so the per-day `kind=properties` tape stays unread (decision 0337).
    ///
    /// # Errors
    /// The store's, for a read that failed: the run is refused rather than run with that token unchecked.
    pub fn with_recorded_facts(
        mut self,
        store: &dyn HistoryStore,
        series: &[(String, String)],
    ) -> Result<Self, HistoryStoreError> {
        for (venue, symbol) in
            series.iter().filter(|(v, _)| v == vike_model::Venue::Polymarket.word())
        {
            if let Some(facts) = recorded_facts(store, venue, symbol)? {
                self.facts.push((venue.clone(), symbol.clone(), facts));
            }
        }
        Ok(self)
    }

    /// **Each of `series`' fill grid under `exchange.snap_to_properties`: its CURRENT kept row's** (decision 0337;
    /// the owner's ruling of 2026-12-20, a backtest reads the same kept list as live), under the slot the engine asks
    /// by (`ProfileDataSeries::leg_name`), through `vike_catalog::trading_grid`: `None` for a row that states none a
    /// base-sized fill can round on. A recorded polymarket token's facts are its row ([`Self::facts`], PM-2). ONE grid
    /// a series for the whole run, the list's now: a run across a past grid change rounds on today's, and its data
    /// warnings say so (`crate::run::data_plan::enforce`).
    ///
    /// A series with no row and no list to hold one is `None` too, the run's answer before decision 0337: a user's
    /// lane, a data provider's series (no venue), a polymarket token (its id needs no row, decision 0290), a venue
    /// the store served no kept list of (`keeps_list_of`).
    ///
    /// # Errors
    /// The sentence refusing a run of a VENUE's symbol its served kept list holds no row of, in the catalog's words
    /// (`vike_catalog::kept_row_of_store_name` over [`Self::lists`]): the refusal a live mount with no row meets.
    pub fn grids(
        &self,
        series: &[ProfileDataSeries],
    ) -> Result<Vec<(String, Option<SymbolProperties>)>, String> {
        let all = self.lists.as_deref().map_or(&[][..], Vec::as_slice);
        let facts = |venue: &str, symbol: &str| {
            self.facts.iter().find(|(v, s, _)| v == venue && s == symbol).map(|(_, _, f)| *f)
        };
        series
            .iter()
            .map(|s| -> Result<(String, Option<SymbolProperties>), String> {
                let grid = match (facts(&s.venue, &s.symbol), self.row(&s.venue, &s.symbol)) {
                    (Some(facts), _) => Some(facts),
                    (None, Some(row)) => vike_catalog::trading_grid(row),
                    (None, None) if !self.keeps_list_of(&s.venue) => None,
                    (None, None) => vike_catalog::kept_row_of_store_name(all, &s.venue, &s.symbol)
                        .map(vike_catalog::trading_grid)
                        .map_err(|why| {
                            format!(
                                "exchange.snap_to_properties is on and {why}: a run rounds its fills on its \
                                 symbol's row of the datahub's kept instrument list, the one live trading reads \
                                 (decision 0337), so it is refused rather than run unchecked. Nothing ran"
                            )
                        })?,
                };
                Ok((s.leg_name(), grid))
            })
            .collect()
    }

    /// Whether [`Self::lists`] holds a kept list of `venue` that a symbol with no row is refused against, as a live
    /// mount is: a VENUE's list the store served at least one row of. Never the user's lanes, nor polymarket's (an
    /// outcome token needs no row), nor a data provider's (no venue keeps a list under its word).
    fn keeps_list_of(&self, venue: &str) -> bool {
        let refusable = venue != vike_model::Venue::User.word()
            && venue != vike_model::Venue::Polymarket.word();
        refusable
            && self.lists.as_deref().is_some_and(|all| all.iter().any(|r| r.venue.word() == venue))
    }

    /// [`Self::grids`] as the engine's `vike_simulator::StrategyEngineConfig::properties`: each slot's grid, whatever
    /// time it is asked at and whatever venue (the engine names its one `default_venue`; a slot is one series, whose
    /// own venue found its row). An ask compares the slot against the run's few, so it builds and hashes nothing.
    ///
    /// # Errors
    /// [`Self::grids`]'.
    #[expect(clippy::type_complexity)] // mirrors the `StrategyEngineConfig.properties` field type
    pub fn grid_source(
        &self,
        series: &[ProfileDataSeries],
    ) -> Result<Arc<dyn Fn(&str, &str, i64) -> Option<SymbolProperties> + Send + Sync>, String>
    {
        let grids: Vec<(String, SymbolProperties)> = self
            .grids(series)?
            .into_iter()
            .filter_map(|(slot, grid)| Some((slot, grid?)))
            .collect();
        Ok(Arc::new(move |_venue: &str, slot: &str, _ts: i64| {
            grids.iter().find(|(s, _)| s == slot).map(|(_, grid)| *grid)
        }))
    }

    /// These rows with the store's share splits (`vike_data::HistoryStore::stock_splits`'s answer): all of them, a store
    /// that serves none leaves none, and one that fails leaves none with the failure as a warning.
    #[must_use]
    pub fn with_splits(
        mut self,
        answer: Result<Option<&[StockSplit]>, &HistoryStoreError>,
    ) -> Self {
        match answer {
            Ok(None) => {}
            Ok(Some(all)) => self.splits = all.to_vec(),
            Err(e) => self
                .warnings
                .push(DataWarning::of(&NoteBacktestData::SplitsUnread { error: e.to_string() })),
        }
        self
    }

    /// **`bars` of `symbol` on `venue`, split-adjusted in place**: each bar earlier than a split of the series
    /// ([`StockSplit::effective_ms`], 00:00 UTC of its date) has its open, high, low and close divided by
    /// the product of those splits' ratios and its volume multiplied by it. The answer is the report line of each split
    /// that moved a bar (`split-adjusted: AAPLUSUSD 2020-08-31 ×4`). No split of the series changes nothing.
    ///
    /// # Errors
    /// [`HarnessError::Data`] for a split of the series that is no split (a row read back that does not hold): the
    /// run is refused rather than run on prices the operator said are not the series'.
    pub fn adjust_for_splits(
        &self,
        venue: &str,
        symbol: &str,
        bars: &mut [Bar],
    ) -> Result<Vec<DataWarning>, HarnessError> {
        let splits = self.splits_of(venue, symbol)?;
        if splits.is_empty() {
            return Ok(Vec::new());
        }
        for bar in bars.iter_mut() {
            let factor: f64 =
                splits.iter().filter(|(at, _)| bar.timestamp < *at).map(|(_, s)| s.ratio).product();
            if factor != 1.0 {
                bar.open /= factor;
                bar.high /= factor;
                bar.low /= factor;
                bar.close /= factor;
                bar.volume *= factor;
            }
        }
        let first = bars.first().map(|b| b.timestamp);
        Ok(splits
            .iter()
            .filter(|(at, _)| first.is_some_and(|t| t < *at))
            .map(|(_, s)| {
                let (symbol, date, ratio) = (s.symbol.clone(), s.date.clone(), s.ratio);
                DataWarning::of(&NoteBacktestData::SplitAdjusted { symbol, date, ratio })
            })
            .collect())
    }

    /// The splits of `symbol` on `venue`, each with the instant it takes effect.
    ///
    /// # Errors
    /// [`HarnessError::Data`] naming a split of the series that is no split.
    pub(crate) fn splits_of(
        &self,
        venue: &str,
        symbol: &str,
    ) -> Result<Vec<(i64, &StockSplit)>, HarnessError> {
        self.refuse_unasked(venue).map_err(HarnessError::Data)?;
        self.splits
            .iter()
            .filter(|s| s.venue == venue && s.symbol == symbol)
            .map(|s| {
                s.effective_ms().map(|at| (at, s)).map_err(|why| {
                    HarnessError::Data(format!(
                        "the split of {symbol} on {venue} dated {:?} is no split ({why}), so the run is refused \
                         rather than run unadjusted: correct it with `vike-trader data splits`",
                        s.date
                    ))
                })
            })
            .collect()
    }

    /// [`Self::read`] over the store's answer already in hand (`vike_data::HistoryStore::kept_instruments`'s), its
    /// rows MOVED into [`Self::lists`], never copied (a datahub serves ~24k of them).
    pub fn answered(
        answer: Result<Option<Vec<Instrument>>, HistoryStoreError>,
        series: &[(String, String)],
    ) -> Self {
        match answer {
            Ok(None) => Self::default(),
            Ok(Some(all)) => Self::of_owned(all, series),
            Err(e) => Self {
                warnings: vec![DataWarning::of(&NoteBacktestData::ListsUnread {
                    error: e.to_string(),
                })],
                ..Self::default()
            },
        }
    }

    /// The rows of `all` a run of `series` (each by its STORE name) reads ([`Self::rows`]), `all` as
    /// [`Self::lists`], and one warning naming each series none of them is the row of
    /// (`vike_catalog::kept_row_of_store_name` over the kept rows, the lookup every reader makes: `AAPL.CFD` for
    /// dukascopy's `AAPL.US/USD`).
    #[must_use]
    pub fn of(all: &[Instrument], series: &[(String, String)]) -> Self {
        Self::of_owned(all.to_vec(), series)
    }

    /// [`Self::of`] over rows the run owns, moved into [`Self::lists`].
    fn of_owned(all: Vec<Instrument>, series: &[(String, String)]) -> Self {
        let found: Vec<&Instrument> = series
            .iter()
            .filter_map(|(v, s)| vike_catalog::kept_row_of_store_name(&all, v, s).ok())
            .collect();
        let rows: Vec<Instrument> = all
            .iter()
            .filter(|r| {
                vike_catalog::session_venue(r.venue.word())
                    || found.iter().any(|f| std::ptr::eq(*f, *r))
            })
            .cloned()
            .collect();
        let mut missing: Vec<String> = Vec::new();
        let mut resolved = Vec::with_capacity(series.len());
        for (venue, symbol) in series {
            let row = vike_catalog::kept_row_of_store_name(&rows, venue, symbol).ok();
            let named = format!("{symbol} on {venue}");
            if row.is_none() && !missing.contains(&named) {
                missing.push(named);
            }
            let at = row.and_then(|row| rows.iter().position(|r| std::ptr::eq(r, row)));
            resolved.push((venue.clone(), symbol.clone(), at));
        }
        let warnings = if missing.is_empty() {
            Vec::new()
        } else {
            vec![DataWarning::of(&NoteBacktestData::NoKeptRow { missing: missing.join(", ") })]
        };
        let rows = Arc::new(rows);
        let resolved = KeptRowsResolved { rows: rows.clone(), series: Arc::new(resolved) };
        let lists = Some(Arc::new(all));
        Self { rows, warnings, splits: Vec::new(), lists, resolved, facts: Vec::new(), asked: None }
    }

    /// **Why nothing of `venue` can be looked up in these rows**: the door asked some venues' rows and not this
    /// one's ([`Self::asked`]), so what the lists hold of it is unknown here, and "no row" would be a guess that
    /// changes the run's money. `Ok` for a venue it asked, for every venue where it asked all, and for a word no
    /// venue holds (no kept row is filed under one: a provider's series, the lookups' own "no list" answer).
    ///
    /// How often: once a lookup that walks (an input's or a pair's name, a series' splits, a row that is not the
    /// run's own series'), never on the resolved rows a search point reads.
    ///
    /// # Errors
    /// The sentence naming `venue` and the venues asked: a fault of the program, never of the profile.
    pub fn refuse_unasked(&self, venue: &str) -> Result<(), String> {
        let Some(asked) = &self.asked else { return Ok(()) };
        if asked.iter().any(|v| v.word() == venue) || vike_model::Venue::from_word(venue).is_none()
        {
            return Ok(());
        }
        let words: Vec<&str> = asked.iter().map(|v| v.word()).collect();
        let asked =
            if words.is_empty() { "no venue's".to_string() } else { words.join(", ") + " alone" };
        // not-a-refusal: no profile can cause it (every venue a profile names is asked, `kept_venues`); a lookup
        // added without its venue is a bug of ours, said in plain words
        Err(format!(
            "the kept instrument rows of {venue} were not read for this run (its door asked {asked}), so nothing \
             of {venue} can be looked up, and a venue nobody asked is never read as having no row. This is a fault \
             of the program, not of the profile. Nothing ran"
        ))
    }

    /// The kept row of the STORE name `symbol` on `venue` among [`Self::rows`] (`vike_catalog::kept_row_of_store_name`):
    /// a series of the run's own by its [`Self::resolved`] answer, any other by the walk.
    ///
    /// # Panics
    /// A `venue` the door did not ask ([`Self::refuse_unasked`]'s sentence): this lookup has no error to answer and
    /// "no row" would change the run's commission, grid or ledger with no word said. Every venue a run looks up is in
    /// `crate::run::data_plan::kept_venues`, so only a lookup added without its venue reaches it.
    #[must_use]
    pub fn row(&self, venue: &str, symbol: &str) -> Option<&Instrument> {
        if Arc::ptr_eq(&self.resolved.rows, &self.rows)
            && let Some(&(_, _, at)) =
                self.resolved.series.iter().find(|(v, s, _)| v == venue && s == symbol)
        {
            return at.map(|at| &self.rows[at]);
        }
        if let Err(why) = self.refuse_unasked(venue) {
            panic!("{why}");
        }
        // No row at all: `vike_catalog::kept_row_of_store_name`'s no-list answer, without building its sentence.
        if self.rows.is_empty() {
            return None;
        }
        vike_catalog::kept_row_of_store_name(&self.rows, venue, symbol).ok()
    }

    /// **The STORE name a typed `name` of `venue` reads** (decision 0290; the module doc's "The names"): the
    /// store name of the one row of [`Self::lists`] whose user name it is, in any ASCII case, or whose store name it
    /// is exactly (a series the store lists, as the Studio's slice picker names it: a builder-dex `XYZ-TSLAUSDC.P`);
    /// a polymarket token id and a user-venue name as typed; every name as typed where no list was served.
    ///
    /// # Errors
    /// The translator's sentence: no list of `venue`, no row the name names, or two. A row the grammar names no
    /// instrument of (deribit's coin-settled option, which its door refuses) answers in that row's own words. A
    /// `venue` the door did not ask is [`Self::refuse_unasked`]'s.
    pub fn store_name(&self, venue: &str, name: &str) -> Result<String, String> {
        self.refuse_unasked(venue)?;
        store_name_in(self.lists.as_deref().map(Vec::as_slice), venue, name)
    }

    /// The fiat quote of `symbol` on `venue`: its kept row's where the row states a fiat one, else its name's;
    /// `vike_model::FiatQuote::Unknown` for a broker's symbol of no known currency and `Minor` for a row quoted in a
    /// minor unit (`vike_catalog::kept_fiat_quote`).
    #[must_use]
    pub fn fiat_quote(&self, venue: &str, symbol: &str) -> Option<vike_model::FiatQuote> {
        vike_catalog::kept_fiat_quote(venue, symbol, self.row(venue, symbol))
    }

    /// **Each of `series`' tick from its CURRENT kept row**, under the slot the strategy trades it as
    /// (`ProfileDataSeries::leg_name`): what the engine answers a strategy's tick read with where the run's `[risk]`
    /// states none and, under `run.attach_dated_ticks`, no dated properties record covers the bar
    /// (`vike_simulator::StrategyEngineConfig::kept_ticks`, the owner's rulings of 2026-11-19 and 2026-12-28). The
    /// row's TICK alone: its lot, minimum quantity and minimum notional are not read. A series no kept row covers, or
    /// whose row states no tick, has none. Both `StrategyEngineConfig` sites of `crate::run::dispatch` read it.
    #[must_use]
    pub fn ticks(&self, series: &[ProfileDataSeries]) -> Vec<(String, f64)> {
        let tick = |s: &ProfileDataSeries| {
            let tick = self.row(&s.venue, &s.symbol)?.properties.tick_size;
            (tick > 0.0).then(|| (s.leg_name(), tick))
        };
        series.iter().filter_map(tick).collect()
    }

    /// **Each of `series`' commission from the venue's table, by its CURRENT kept row, where the run states none**
    /// (the owner's law of 2026-12-25, `vike_fills::costs::commission_schedule_of`: the run's `commission` param, else
    /// what the strategy states, else the table by the kept row, else none), under the slot the engine charges it by
    /// (`ProfileDataSeries::leg_name`): what both `StrategyEngineConfig` sites of `crate::run::dispatch` hand the
    /// engine as `vike_simulator::StrategyEngineConfig::fee_schedules`. Entries ONLY where the TABLE answered: a run
    /// that states its own commission charges it on every symbol, so it lists nothing; a series with no row, a free
    /// row, and an option's row (charged on its underlying, which a backtest does not apply yet: the options task)
    /// list nothing either and pay none ([`Self::commission_warnings`] says so). The row is the one the run's own lists
    /// hold ([`Self::row`]), never the process's, so a sandboxed child reads it through its parent like every fact.
    ///
    /// How often: once a run, at its engine's build (a walk's window and a search's point each build one).
    #[must_use]
    pub fn commissions(
        &self,
        costs: &vike_model::Costs,
        series: &[ProfileDataSeries],
    ) -> Vec<(String, vike_model::CommissionSchedule)> {
        if commission_schedule_of(Some(costs), None).is_some() {
            return Vec::new();
        }
        let charged = |s: &ProfileDataSeries| {
            let table = self.table_commission(s).filter(|t| !is_charged_on_underlying(t));
            Some((s.leg_name(), commission_schedule_of(Some(costs), table)?))
        };
        series.iter().filter_map(charged).collect()
    }

    /// **The slots of [`Self::commissions`] whose table row states its MONEY AMOUNT in the run's LEDGER currency**
    /// (the owner's word of 2026-12-27, «usd»; decision 0243's amendment of that date), under the same slot names:
    /// what both `StrategyEngineConfig` sites of `crate::run::dispatch` hand the engine as
    /// `vike_simulator::StrategyEngineConfig::commission_schedules_in_account_currency`. A row names the currency its
    /// venue documents the amount in (`vike_venues::commission_currency_for_row`: ibkr's FX minimum of 2.00 is dollars;
    /// every other row names none, is left out and stays the quote's money). Compared ONCE here, as
    /// [`vike_model::Asset`] numbers (the dollar and its coins are one, `Asset::is_dollar`), against the ledger
    /// (`account_currency`, the run's `account.account_currency`) and the symbol's quote ([`Self::fiat_quote`]):
    ///
    /// - the ledger's: listed. A symbol the run converts then has the amount written in quote money at each new rate
    ///   (`vike_model::CommissionSchedule::in_quote`), by every engine alike; one quoted in the ledger's own currency
    ///   is what it was, listed or not;
    /// - the quote's: left out, charged in quote money as before, which is right;
    /// - neither: the run is refused.
    ///
    /// Nothing for a run that states its own commission (an explicit zero too): only [`Self::commissions`]' slots.
    ///
    /// How often: once a run, at its engine's build, beside [`Self::commissions`].
    ///
    /// # Errors
    /// `profile.commission.currency_needs_rate` for a row whose amount is neither the ledger's money nor the quote's
    /// (ibkr USDJPY on a yen ledger): no rate of the run books it, and a run reads no rate series by itself. An
    /// `account_currency` that is no currency is `crate::run::profile`'s own refusal.
    pub fn commissions_in_account_currency(
        &self,
        costs: &vike_model::Costs,
        series: &[ProfileDataSeries],
        account_currency: Option<&str>,
    ) -> Result<Vec<String>, HarnessError> {
        // only a slot the TABLE charges: a run that states its commission (an explicit zero too) lists none
        let charged = self.commissions(costs, series);
        if charged.is_empty() {
            return Ok(Vec::new());
        }
        let ledger = crate::run::profile::resolve_ledger_currency(account_currency)?;
        let is = |code: &str, named: vike_model::Asset| {
            vike_model::currency_asset(code)
                .is_some_and(|asset| asset == named || (asset.is_dollar() && named.is_dollar()))
        };
        let mut slots = Vec::new();
        for s in series {
            let slot = s.leg_name();
            if !charged.iter().any(|(name, _)| *name == slot) {
                continue;
            }
            let named =
                self.row(&s.venue, &s.symbol).and_then(vike_venues::commission_currency_for_row);
            let Some(named) = named else { continue };
            if is(ledger, named) {
                slots.push(slot);
                continue;
            }
            let quote = match self.fiat_quote(&s.venue, &s.symbol) {
                Some(vike_model::FiatQuote::Code(quote)) if is(quote, named) => continue,
                Some(vike_model::FiatQuote::Code(quote)) => quote.to_string(),
                _ => "unknown".to_string(),
            };
            return Err(HarnessError::from(RefusalBacktestProfile::CommissionCurrencyNeedsRate {
                symbol: s.symbol.clone(),
                venue: s.venue.clone(),
                currency: named.word().to_string(),
                ledger: ledger.to_string(),
                quote,
            }));
        }
        Ok(slots)
    }

    /// **What [`Self::commissions`] could not charge, as the run's data warnings**, where the run states no commission
    /// and the store served the kept lists (a store that serves none warns nothing, as every reader here): each series
    /// with no kept row on a venue whose table charges (`vike_venues::commission_table_charges`, so oanda's, ig's,
    /// fxcm's, alpaca's and polymarket's free tables say nothing), in one line; and each option whose table row it left
    /// out, in another, with every leg of `chain` (`[data.options]`) on a venue whose table charges: a leg is an option
    /// whatever row it has, uncharged until the options task.
    ///
    /// How often: once a run, beside its engine's build.
    #[must_use]
    pub fn commission_warnings(
        &self,
        costs: &vike_model::Costs,
        series: &[ProfileDataSeries],
        chain: Option<&crate::run::profile::ProfileDataOptions>,
    ) -> Vec<DataWarning> {
        if self.lists.is_none() || commission_schedule_of(Some(costs), None).is_some() {
            return Vec::new();
        }
        let (mut missing, mut options) = (Vec::new(), Vec::new());
        for s in series {
            let named = format!("{} on {}", s.symbol, s.venue);
            let list = match self.table_commission(s) {
                None if vike_venues::commission_table_charges(&s.venue) => &mut missing,
                Some(table) if is_charged_on_underlying(&table) => &mut options,
                _ => continue,
            };
            if !list.contains(&named) {
                list.push(named);
            }
        }
        let legs = chain.filter(|c| vike_venues::commission_table_charges(&c.venue));
        for leg in
            legs.iter().flat_map(|c| c.legs.iter().map(|leg| format!("{leg} on {}", c.venue)))
        {
            if !options.contains(&leg) {
                options.push(leg);
            }
        }
        let mut warnings = Vec::new();
        if !missing.is_empty() {
            let missing = missing.join(", ");
            warnings.push(DataWarning::of(&NoteBacktestData::CommissionNoKeptRow { missing }));
        }
        if !options.is_empty() {
            let options = options.join(", ");
            warnings
                .push(DataWarning::of(&NoteBacktestData::CommissionOptionNotApplied { options }));
        }
        warnings
    }

    /// The venue table's schedule for `s`' kept row (`vike_venues::commission_schedule_for_row`), `None` with no row.
    /// How often: once a symbol, at a run's build.
    fn table_commission(&self, s: &ProfileDataSeries) -> Option<vike_model::CommissionSchedule> {
        self.row(&s.venue, &s.symbol).map(vike_venues::commission_schedule_for_row)
    }

    /// **Each of `series`' trading calendar** (decision 0329), under the slot the strategy trades it as
    /// (`ProfileDataSeries::leg_name`): the calendar its KEPT row resolves to (`vike_catalog::trading_calendar`, the
    /// rule a live mount's series calendar and an input's coverage read). What a run on the live core hands its core
    /// (`vike_core::CoreConfig::series_calendar`) and what [`Self::market_days`] reads each day off. A series no row
    /// gives a calendar is left out.
    #[must_use]
    pub fn calendars(
        &self,
        series: &[ProfileDataSeries],
    ) -> Vec<(String, vike_venues::SessionCalendar)> {
        let calendar = |s: &ProfileDataSeries| {
            let row = self.row(&s.venue, &s.symbol);
            Some((s.leg_name(), vike_catalog::trading_calendar(&s.venue, row)?))
        };
        series.iter().filter_map(calendar).collect()
    }

    /// **Each of `series`' market day** (decision 0329): its calendar ([`Self::calendars`]) as its typed kind
    /// (`vike_venues::SessionCalendar::market_day_kind`), what the engine answers a strategy's `market_day` read with
    /// (`vike_simulator::StrategyEngineConfig::market_days`), so a frame it builds is cut where the stores cut its
    /// bars. A series no row gives a calendar keeps the UTC day and is left out. Both `StrategyEngineConfig` sites of
    /// `crate::run::dispatch` read it.
    #[must_use]
    pub fn market_days(
        &self,
        series: &[ProfileDataSeries],
    ) -> Vec<(String, vike_model::MarketDayKind)> {
        let day = |(slot, calendar): (String, vike_venues::SessionCalendar)| {
            let day = calendar.market_day_kind();
            (day != vike_model::MarketDayKind::Utc).then_some((slot, day))
        };
        self.calendars(series).into_iter().filter_map(day).collect()
    }
}

/// Whether a table schedule charges an option on its UNDERLYING (deribit's option row): a row a backtest leaves out of
/// [`KeptRows::commissions`] until the options task, because it needs the underlying's series loaded and pays a
/// delivery fee beside it (`vike_venues::option_delivery_fee_for`).
/// How often: once a symbol, at a run's build.
fn is_charged_on_underlying(table: &vike_model::CommissionSchedule) -> bool {
    matches!(table, vike_model::CommissionSchedule::PercentOfUnderlying { .. })
}

/// The latest facts the datahub's recorder wrote beside a recorded polymarket token's rows (PM-2): its `kind=properties`
/// row classed a prediction market, else none. A venue word no origin spells recorded nothing.
fn recorded_facts(
    store: &dyn HistoryStore,
    venue: &str,
    symbol: &str,
) -> Result<Option<SymbolProperties>, HistoryStoreError> {
    let Some(origin) = SeriesOrigin::of_kind(StoreKindId::Properties, venue) else {
        return Ok(None);
    };
    let facts = store.properties_as_of(origin, symbol, i64::MAX)?;
    Ok(facts.filter(|f| f.asset_class == Some(vike_model::AssetClass::PredictionMarket)))
}

/// [`KeptRows::store_name`] against `lists`, the store's kept rows (`None`: none served, `name` as typed).
fn store_name_in(lists: Option<&[Instrument]>, venue: &str, name: &str) -> Result<String, String> {
    let Some(all) = lists else { return Ok(name.to_string()) };
    // A provider that is no venue (tardis' coinbase, yahoo's tickers) keeps no list: its series is filed under the
    // provider's own name, read as typed, like the user venue's.
    let provider = vike_model::DataProvider::from_word(venue);
    if venue == vike_model::Venue::User.word()
        || provider.is_some_and(|p| !matches!(p, vike_model::DataProvider::Venue(_)))
    {
        return Ok(name.to_string());
    }
    if venue == "polymarket" {
        return if vike_catalog::is_outcome_token(name) {
            Ok(name.to_string())
        } else {
            Err(format!(
                "`{name}` is no polymarket outcome token id (20 or more digits): a polymarket series \
                 is filed under its outcome's token id, the one name of the position (decision 0290)"
            ))
        };
    }
    vike_catalog::names_of_user_name(all, venue, name)
        .or_else(|why| vike_catalog::names_of_store_name(all, venue, name.trim()).map_err(|_| why))
        .map(|names| vike_paths::store_path::store_name_of_user_name(&names.user))
        .map_err(|why| {
            // The venue's own spelling of a row is no user name: say the row's, or why the row has none.
            let spelled =
                all.iter().find(|r| r.venue.word() == venue && r.raw_symbol == name.trim());
            match spelled.map(|row| (row, vike_catalog::user_name_of_row(row))) {
                Some((row, Ok(user))) => {
                    format!("{why}; {venue}'s own spelling `{}` is named `{user}`", row.raw_symbol)
                }
                Some((_, Err(own))) => own,
                None => why,
            }
        })
}

/// **A profile's symbols read as decision 0290 reads a name** (the module doc's "The names"): each of `data`'s
/// becomes its STORE name against `lists`, the store's kept rows (`None`: as typed). `ProfileBacktest::read_kept_rows`
/// calls it once, before the run fans out, so the run reads, plans, addresses and reports the store's series.
///
/// # Errors
/// [`HarnessError::Data`] naming the first symbol its venue's kept list names no instrument by.
pub(crate) fn read_store_names(
    data: &mut ProfileData,
    lists: Option<&[Instrument]>,
) -> Result<(), HarnessError> {
    let read = |venue: &str, symbol: &mut String| {
        *symbol = store_name_in(lists, venue, symbol).map_err(|why| {
            HarnessError::Data(format!(
                "data symbol {symbol:?} on {venue} is refused before the run: {why}"
            ))
        })?;
        Ok::<(), HarnessError>(())
    };
    // The venue the symbols are judged by: a provider's market's venue where `data.market` names one (binance's list
    // names tardis' binance series), else `data.venue`.
    let venue = data.default_venue();
    for symbol in &mut data.symbols {
        read(&venue, symbol)?;
    }
    for series in &mut data.series {
        read(&series.venue, &mut series.symbol)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "kept_rows_tests.rs"]
mod kept_rows_tests;
