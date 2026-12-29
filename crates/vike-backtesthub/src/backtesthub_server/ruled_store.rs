//! **A connection's reads, judged by its rule** (the research cloud's row 9.1): [`under`] puts the store a connection
//! reads behind its `vike_model::DataRule`, so a read of a closed kind or a closed provider's data is REFUSED by name
//! (`data.rule.kind_closed`, `data.rule.provider_closed`) before the store is asked, never answered empty: the typed
//! `vike_data::HistoryStoreError::Rule`, which keeps its id across the sandbox pipe and into the run's refusal
//! (`vike_backtest::HarnessError::DataRefused`, `super::verbs`' `harness`). Every read
//! of the connection goes through it: its run's bars and ticks, a strategy file's child (its relay reads this store), a
//! study's `ctx` (its fills and orders included, the plan's (п)), and an answer from a saved run, whose day stamps are
//! read here too (`super::answer_from_saved`).
//!
//! **Per connection, not per daemon** (the plan's u5): the store behind it is the daemon's one
//! (`crate::bar_cache::CachedHistoryStore`, or the datahub's handle when both cache budgets are 0), shared by every
//! connection, so the rule cannot live inside it. Which rule a connection takes is
//! `vike_datahub_client::data_rule::connection_rule` (a `backtester` device the box's `config.backtester_closed_data`,
//! every other role nothing), the same function the datahub's loop calls; the decision is `vike_model::DataRule::admits`.
//! An open rule wraps nothing ([`under`] hands the store back as it is).
//!
//! **What a read names** is the kind its verb reads (`load_bars` a `bar`, `scan_execution_fills_head` an `exec_fill`)
//! and the origin it names, the same kinds `vike_datahub_client::data_rule::judge` names for the datahub's verbs. A
//! write and a delete are forwarded as they are.
//!
//! **What a listing names is what the rule admits** (the owner's question of 2026-12-14: why see a closed source at
//! all): `list_series`, `inventory`, `inventory_of`, `coverage_report` and `execution_series` leave out a closed kind's and a closed
//! provider's series, by the same decision (`vike_datahub_client::data_rule`'s `lists` and `coverage_listed`, the
//! datahub's `backtester_view` too), so a run's data plan, a USDT pair found by itself and a child's or a study's
//! listing never name one. The kept lists (`kept_instruments*`) are forwarded as they are: a run reads them as its
//! reference rows, never as a listing, and leaving a closed venue's rows out would refuse its run as "no kept row"
//! before its read is refused by the rule's id.
//!
//! Every verb is forwarded (the trait's FRONTS rule, `crate::bar_cache`'s `forward.rs`): an inherited default would
//! answer for the store without asking it.

use std::sync::Arc;

use vike_data::option_trade_log::OptionTradeRow;
use vike_data::{
    BarDay, BarEdges, ChainRow, CohortRow, ExecFillRow, ExecForecastRow, ExecOrderRow,
    ExecutionHistoryFundingRow, ExecutionSeries, FinancialFactRow, HistoryStore, HistoryStoreError,
    InstitutionalHoldingRow, InstrumentCoverage, PlannedRead, SeriesCoverage, SeriesId,
    SharedColumns, TextRow, TextScoreRow, TimestampRange,
};
use vike_datahub_client::data_rule::{coverage_listed, lists};
use vike_marketdata::PerpMetric;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2BookUpdate, TickQuote, TickTrade};
use vike_model::{DataRule, EquitySample, Feed, SeriesOrigin, StoreKindId, SymbolProperties};

/// `store` as a connection under `rule` reads it: as it is when the rule closes nothing, else behind the rule.
pub(crate) fn under(
    store: Arc<dyn HistoryStore + Send + Sync>,
    rule: &DataRule,
) -> Arc<dyn HistoryStore + Send + Sync> {
    if rule.is_open() {
        return store;
    }
    Arc::new(RuledStore { inner: store, rule: rule.clone() })
}

/// A store read under a rule that closes something.
struct RuledStore<'s> {
    inner: Arc<dyn HistoryStore + Send + Sync + 's>,
    rule: DataRule,
}

impl RuledStore<'_> {
    /// Whether a read of `kind` kept under `origin` is admitted; a refusal is the store's typed `Rule` error, shown as
    /// the words a datahub's refusal of the same read is (`vike_datahub_client::remote`'s `Query`: id and text).
    fn admits(
        &self,
        kind: StoreKindId,
        origin: Option<SeriesOrigin>,
    ) -> Result<(), HistoryStoreError> {
        self.rule.admits(kind, origin).map_err(HistoryStoreError::Rule)
    }

    /// Whether a planned read is admitted: what [`HistoryStore::prefetch`] warms.
    fn admits_planned(&self, read: &PlannedRead) -> bool {
        let (kind, venue) = match read {
            PlannedRead::Bars { venue, .. } | PlannedRead::BarsSourcedCapped { venue, .. } => {
                (StoreKindId::Bar, *venue)
            }
            PlannedRead::Quotes { venue, .. } => (StoreKindId::Quote, *venue),
            PlannedRead::Trades { venue, .. } => (StoreKindId::Trade, *venue),
            PlannedRead::BookUpdates { venue, .. } => (StoreKindId::Book, *venue),
            PlannedRead::ListSeries => return true,
        };
        self.admits(kind, Some(venue)).is_ok()
    }
}

impl HistoryStore for RuledStore<'_> {
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.admits(StoreKindId::Bar, Some(venue))?;
        self.inner.load_bars(venue, symbol, interval, range)
    }
    fn scan_quotes(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        self.admits(StoreKindId::Quote, Some(venue))?;
        self.inner.scan_quotes(venue, symbol, range)
    }
    fn scan_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        self.admits(StoreKindId::Trade, Some(venue))?;
        self.inner.scan_trades(venue, symbol, range)
    }
    fn scan_book_updates(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.admits(StoreKindId::Book, Some(venue))?;
        self.inner.scan_book_updates(venue, symbol, range)
    }
    fn read_columns(
        &self,
        kind: StoreKindId,
        venue: SeriesOrigin,
        source: Option<&str>,
        symbol: &str,
        interval: Option<BarInterval>,
        range: TimestampRange,
    ) -> Option<Result<SharedColumns, HistoryStoreError>> {
        if let Err(refused) = self.admits(kind, Some(venue)) {
            return Some(Err(refused));
        }
        self.inner.read_columns(kind, venue, source, symbol, interval, range)
    }
    fn load_bars_sourced_capped(
        &self,
        venue: SeriesOrigin,
        source: &str,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.admits(StoreKindId::Bar, Some(venue))?;
        self.inner.load_bars_sourced_capped(venue, source, symbol, interval, range, budget)
    }
    fn bar_edges(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<BarEdges, HistoryStoreError> {
        self.admits(StoreKindId::Bar, Some(venue))?;
        self.inner.bar_edges(venue, symbol, interval, range)
    }
    fn load_bars_head(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        n: usize,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.admits(StoreKindId::Bar, Some(venue))?;
        self.inner.load_bars_head(venue, symbol, interval, range, n)
    }
    fn append_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        bars: &[Bar],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_bars(venue, symbol, interval, bars, commit_key)
    }
    fn append_quotes(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ticks: &[TickQuote],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_quotes(venue, symbol, ticks, commit_key)
    }
    fn append_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ticks: &[TickTrade],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_trades(venue, symbol, ticks, commit_key)
    }
    fn append_book_updates(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        updates: &[L2BookUpdate],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_book_updates(venue, symbol, updates, commit_key)
    }
    fn scan_quotes_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        self.admits(StoreKindId::Quote, Some(venue))?;
        self.inner.scan_quotes_capped(venue, symbol, range, budget)
    }
    fn scan_quotes_sourced_capped(
        &self,
        venue: SeriesOrigin,
        source: &str,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        self.admits(StoreKindId::Quote, Some(venue))?;
        self.inner.scan_quotes_sourced_capped(venue, source, symbol, range, budget)
    }
    fn series_days(
        &self,
        kind: StoreKindId,
        venue: SeriesOrigin,
        source: Option<&str>,
        symbol: &str,
        interval: Option<BarInterval>,
        range: TimestampRange,
    ) -> Result<Option<Vec<BarDay>>, HistoryStoreError> {
        self.admits(kind, Some(venue))?;
        self.inner.series_days(kind, venue, source, symbol, interval, range)
    }
    fn trade_ordinal(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        at: i64,
    ) -> Result<Option<i64>, HistoryStoreError> {
        self.admits(StoreKindId::Trade, Some(venue))?;
        self.inner.trade_ordinal(venue, symbol, at)
    }
    fn scan_trades_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        self.admits(StoreKindId::Trade, Some(venue))?;
        self.inner.scan_trades_capped(venue, symbol, range, budget)
    }
    fn scan_book_updates_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.admits(StoreKindId::Book, Some(venue))?;
        self.inner.scan_book_updates_capped(venue, symbol, range, budget)
    }
    fn scan_depth_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.admits(StoreKindId::Depth, Some(venue))?;
        self.inner.scan_depth_capped(venue, symbol, range, budget)
    }
    fn append_depth(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        updates: &[L2BookUpdate],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_depth(venue, symbol, updates, commit_key)
    }
    fn scan_depth(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.admits(StoreKindId::Depth, Some(venue))?;
        self.inner.scan_depth(venue, symbol, range)
    }
    fn append_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[(i64, SymbolProperties)],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_symbol_properties(venue, symbol, rows, commit_key)
    }
    fn scan_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, HistoryStoreError> {
        self.admits(StoreKindId::Properties, Some(venue))?;
        self.inner.scan_symbol_properties(venue, symbol, range)
    }
    fn properties_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ts: i64,
    ) -> Result<Option<SymbolProperties>, HistoryStoreError> {
        self.admits(StoreKindId::Properties, Some(venue))?;
        self.inner.properties_as_of(venue, symbol, ts)
    }
    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        let mut series = self.inner.list_series()?;
        series.retain(|id| lists(&self.rule, id));
        Ok(series)
    }
    fn in_market(
        &self,
        market: vike_model::Market,
    ) -> Result<Box<dyn HistoryStore + Send + Sync + '_>, HistoryStoreError> {
        // A provider's market is still the provider's data: its reads go through this rule too.
        let inner: Arc<dyn HistoryStore + Send + Sync + '_> =
            Arc::from(self.inner.in_market(market)?);
        Ok(Box::new(RuledStore { inner, rule: self.rule.clone() }))
    }
    fn prefetch(&self, reads: &[PlannedRead]) {
        // A hint: a read the rule refuses is never warmed (its read is refused when it comes).
        let admitted: Vec<PlannedRead> =
            reads.iter().filter(|read| self.admits_planned(read)).cloned().collect();
        self.inner.prefetch(&admitted);
    }
    fn inventory(&self) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        let mut rows = self.inner.inventory()?;
        rows.retain(|(id, _)| lists(&self.rule, id));
        Ok(rows)
    }
    fn inventory_of(
        &self,
        kinds: &[StoreKindId],
        venues: &[SeriesOrigin],
    ) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        let mut rows = self.inner.inventory_of(kinds, venues)?;
        rows.retain(|(id, _)| lists(&self.rule, id));
        Ok(rows)
    }
    fn execution_series(
        &self,
        venue: Option<SeriesOrigin>,
        symbol: Option<&str>,
        range: TimestampRange,
    ) -> Result<ExecutionSeries, HistoryStoreError> {
        // A listing of both execution kinds, of one venue or of every one (`None`: only the kinds are judged, and
        // a closed provider's series and venue are left out of the answer).
        self.admits(StoreKindId::ExecFill, venue)?;
        self.admits(StoreKindId::ExecOrder, venue)?;
        let mut answer = self.inner.execution_series(venue, symbol, range)?;
        answer.series.retain(|(id, _)| lists(&self.rule, id));
        let fill = StoreKindId::ExecFill;
        answer
            .venues
            .retain(|word, _| self.rule.admits(fill, SeriesOrigin::of_kind(fill, word)).is_ok());
        Ok(answer)
    }
    fn series_gaps(&self, id: &SeriesId) -> Result<Vec<(i64, i64)>, HistoryStoreError> {
        self.admits(id.kind, Some(id.venue))?;
        self.inner.series_gaps(id)
    }
    fn series_facts(
        &self,
        id: &SeriesId,
    ) -> Result<(SeriesCoverage, Vec<String>), HistoryStoreError> {
        self.admits(id.kind, Some(id.venue))?;
        self.inner.series_facts(id)
    }
    fn kept_instruments(&self) -> Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError> {
        self.inner.kept_instruments()
    }
    fn stock_splits(&self) -> Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError> {
        self.inner.stock_splits()
    }
    fn kept_instruments_and_splits(
        &self,
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.inner.kept_instruments_and_splits()
    }
    fn kept_instruments_and_splits_of(
        &self,
        venues: &[SeriesOrigin],
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.inner.kept_instruments_and_splits_of(venues)
    }
    fn kept_instruments_and_splits_encoded_of(
        &self,
        venues: &[SeriesOrigin],
    ) -> Option<Result<vike_data::EncodedKept, HistoryStoreError>> {
        self.inner.kept_instruments_and_splits_encoded_of(venues)
    }
    fn kept_instruments_and_splits_of_names(
        &self,
        venues: &[SeriesOrigin],
        names: &[vike_data::KeptNames],
    ) -> (
        Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
    ) {
        self.inner.kept_instruments_and_splits_of_names(venues, names)
    }
    fn kept_instruments_and_splits_encoded_of_names(
        &self,
        venues: &[SeriesOrigin],
        names: &[vike_data::KeptNames],
    ) -> Option<Result<vike_data::EncodedKept, HistoryStoreError>> {
        self.inner.kept_instruments_and_splits_encoded_of_names(venues, names)
    }
    fn coverage_report(&self) -> Result<Vec<InstrumentCoverage>, HistoryStoreError> {
        Ok(coverage_listed(&self.rule, self.inner.coverage_report()?))
    }
    fn series_commits(&self, id: &SeriesId) -> Result<Vec<String>, HistoryStoreError> {
        self.admits(id.kind, Some(id.venue))?;
        self.inner.series_commits(id)
    }
    fn delete_series_checked(
        &self,
        id: &SeriesId,
        require_produced_by: Option<&str>,
    ) -> Result<(), HistoryStoreError> {
        self.inner.delete_series_checked(id, require_produced_by)
    }
    fn append_equity(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[EquitySample],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_equity(venue, symbol, rows, commit_key)
    }
    fn scan_equity(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        self.admits(StoreKindId::Equity, Some(venue))?;
        self.inner.scan_equity(venue, symbol, range)
    }
    fn scan_equity_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        self.admits(StoreKindId::Equity, Some(venue))?;
        self.inner.scan_equity_capped(venue, symbol, range, budget)
    }
    fn append_exec_fills(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecFillRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_exec_fills(venue, symbol, rows, commit_key)
    }
    fn scan_exec_fills(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecFill, Some(venue))?;
        self.inner.scan_exec_fills(venue, symbol)
    }
    fn scan_execution_fills_head(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        n: usize,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecFill, Some(venue))?;
        self.inner.scan_execution_fills_head(venue, symbol, range, n)
    }
    fn append_exec_orders(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecOrderRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_exec_orders(venue, symbol, rows, commit_key)
    }
    fn scan_exec_orders(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecOrder, Some(venue))?;
        self.inner.scan_exec_orders(venue, symbol)
    }
    fn scan_execution_orders_head(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        n: usize,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecOrder, Some(venue))?;
        self.inner.scan_execution_orders_head(venue, symbol, range, n)
    }
    fn append_funding(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecutionHistoryFundingRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_funding(venue, symbol, rows, commit_key)
    }
    fn scan_funding(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<ExecutionHistoryFundingRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecFunding, Some(venue))?;
        self.inner.scan_funding(venue, symbol, range)
    }
    fn append_forecasts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecForecastRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_forecasts(venue, symbol, rows, commit_key)
    }
    fn scan_forecasts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<ExecForecastRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecForecast, Some(venue))?;
        self.inner.scan_forecasts(venue, symbol, range)
    }
    fn scan_forecasts_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<ExecForecastRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecForecast, Some(venue))?;
        self.inner.scan_forecasts_capped(venue, symbol, range, budget)
    }
    fn forecasts_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        decision_ms: i64,
        start_ms: Option<i64>,
    ) -> Result<Vec<ExecForecastRow>, HistoryStoreError> {
        self.admits(StoreKindId::ExecForecast, Some(venue))?;
        self.inner.forecasts_as_of(venue, symbol, decision_ms, start_ms)
    }
    fn append_chain_snapshot(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        rows: &[ChainRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_chain_snapshot(venue, underlying, rows, commit_key)
    }
    fn scan_chain(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        range: TimestampRange,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        self.admits(StoreKindId::Chain, Some(venue))?;
        self.inner.scan_chain(venue, underlying, range)
    }
    fn scan_chain_capped(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        self.admits(StoreKindId::Chain, Some(venue))?;
        self.inner.scan_chain_capped(venue, underlying, range, budget)
    }
    fn append_option_trades(
        &self,
        venue: SeriesOrigin,
        currency: &str,
        rows: &[OptionTradeRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_option_trades(venue, currency, rows, commit_key)
    }
    fn scan_option_trades(
        &self,
        venue: SeriesOrigin,
        currency: &str,
        range: TimestampRange,
    ) -> Result<Vec<OptionTradeRow>, HistoryStoreError> {
        self.admits(StoreKindId::OptionTrade, Some(venue))?;
        self.inner.scan_option_trades(venue, currency, range)
    }
    fn option_trade_edges(
        &self,
        venue: SeriesOrigin,
        currency: &str,
        range: TimestampRange,
    ) -> Result<BarEdges, HistoryStoreError> {
        self.admits(StoreKindId::OptionTrade, Some(venue))?;
        self.inner.option_trade_edges(venue, currency, range)
    }
    fn append_cohort(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        rows: &[CohortRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_cohort(venue, asset, rows, commit_key)
    }
    fn scan_cohort(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        range: TimestampRange,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        self.admits(StoreKindId::Cohort, Some(venue))?;
        self.inner.scan_cohort(venue, asset, range)
    }
    fn scan_cohort_capped(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        self.admits(StoreKindId::Cohort, Some(venue))?;
        self.inner.scan_cohort_capped(venue, asset, range, budget)
    }
    fn append_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[PerpMetric],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_perp_metrics(venue, symbol, rows, commit_key)
    }
    fn scan_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        self.admits(StoreKindId::PerpMetrics, Some(venue))?;
        self.inner.scan_perp_metrics(venue, symbol, range)
    }
    fn scan_perp_metrics_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        self.admits(StoreKindId::PerpMetrics, Some(venue))?;
        self.inner.scan_perp_metrics_capped(venue, symbol, range, budget)
    }
    fn append_texts(
        &self,
        feed: Feed,
        collector: &str,
        rows: &[TextRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_texts(feed, collector, rows, commit_key)
    }
    fn scan_texts(
        &self,
        feed: Feed,
        collector: &str,
        range: TimestampRange,
    ) -> Result<Vec<TextRow>, HistoryStoreError> {
        self.admits(StoreKindId::Text, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.scan_texts(feed, collector, range)
    }
    fn scan_texts_capped(
        &self,
        feed: Feed,
        collector: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<TextRow>, HistoryStoreError> {
        self.admits(StoreKindId::Text, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.scan_texts_capped(feed, collector, range, budget)
    }
    fn texts_as_of(
        &self,
        feed: Feed,
        collector: &str,
        decision_ms: i64,
        lookback_ms: i64,
    ) -> Result<Vec<TextRow>, HistoryStoreError> {
        self.admits(StoreKindId::Text, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.texts_as_of(feed, collector, decision_ms, lookback_ms)
    }
    fn append_financial_facts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[FinancialFactRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_financial_facts(venue, symbol, rows, commit_key)
    }
    fn scan_financial_facts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<FinancialFactRow>, HistoryStoreError> {
        self.admits(StoreKindId::FinancialFact, Some(venue))?;
        self.inner.scan_financial_facts(venue, symbol, range)
    }
    fn scan_financial_facts_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<FinancialFactRow>, HistoryStoreError> {
        self.admits(StoreKindId::FinancialFact, Some(venue))?;
        self.inner.scan_financial_facts_capped(venue, symbol, range, budget)
    }
    fn financial_facts_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        decision_ms: i64,
        lookback_ms: i64,
    ) -> Result<Vec<FinancialFactRow>, HistoryStoreError> {
        self.admits(StoreKindId::FinancialFact, Some(venue))?;
        self.inner.financial_facts_as_of(venue, symbol, decision_ms, lookback_ms)
    }
    fn append_institutional_holdings(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[InstitutionalHoldingRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_institutional_holdings(venue, symbol, rows, commit_key)
    }
    fn scan_institutional_holdings(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<InstitutionalHoldingRow>, HistoryStoreError> {
        self.admits(StoreKindId::InstitutionalHolding, Some(venue))?;
        self.inner.scan_institutional_holdings(venue, symbol, range)
    }
    fn scan_institutional_holdings_capped(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<InstitutionalHoldingRow>, HistoryStoreError> {
        self.admits(StoreKindId::InstitutionalHolding, Some(venue))?;
        self.inner.scan_institutional_holdings_capped(venue, symbol, range, budget)
    }
    fn institutional_holdings_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        decision_ms: i64,
        lookback_ms: i64,
    ) -> Result<Vec<InstitutionalHoldingRow>, HistoryStoreError> {
        self.admits(StoreKindId::InstitutionalHolding, Some(venue))?;
        self.inner.institutional_holdings_as_of(venue, symbol, decision_ms, lookback_ms)
    }
    fn append_text_scores(
        &self,
        feed: Feed,
        model_name: &str,
        rows: &[TextScoreRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.append_text_scores(feed, model_name, rows, commit_key)
    }
    fn scan_text_scores(
        &self,
        feed: Feed,
        model_name: &str,
        range: TimestampRange,
    ) -> Result<Vec<TextScoreRow>, HistoryStoreError> {
        self.admits(StoreKindId::TextScore, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.scan_text_scores(feed, model_name, range)
    }
    fn scan_text_scores_capped(
        &self,
        feed: Feed,
        model_name: &str,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<TextScoreRow>, HistoryStoreError> {
        self.admits(StoreKindId::TextScore, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.scan_text_scores_capped(feed, model_name, range, budget)
    }
    fn text_scores_as_of(
        &self,
        feed: Feed,
        model_name: &str,
        decision_ms: i64,
        lookback_ms: i64,
    ) -> Result<Vec<TextScoreRow>, HistoryStoreError> {
        self.admits(StoreKindId::TextScore, Some(SeriesOrigin::Feed(feed)))?;
        self.inner.text_scores_as_of(feed, model_name, decision_ms, lookback_ms)
    }
    fn chain_as_of(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        ts: i64,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        self.admits(StoreKindId::Chain, Some(venue))?;
        self.inner.chain_as_of(venue, underlying, ts)
    }
    fn chain_as_of_within(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        ts: i64,
        lookback_ms: i64,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        self.admits(StoreKindId::Chain, Some(venue))?;
        self.inner.chain_as_of_within(venue, underlying, ts, lookback_ms)
    }
    fn resample_quotes_to_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.resample_quotes_to_bars(venue, symbol, interval, range, commit_key)
    }
    fn resample_trades_to_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        self.inner.resample_trades_to_bars(venue, symbol, interval, range, commit_key)
    }
}

#[cfg(test)]
#[path = "ruled_store_tests.rs"]
mod ruled_store_tests;
