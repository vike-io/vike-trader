//! `impl TradingResults`: composing a report from a run, and reading or rendering its metrics.

// `writeln!` into a `String` (every `writeln!` in this file is in the `render_metrics` builder, and
// each writes into its `out` string) needs the trait in scope; anonymous so it brings `Write` in
// for `String` without a nameable `Write` that could be mistaken for `fmt::Display`'s formatter.
use std::fmt::Write as _;

use vike_trade_ledger::{TradeClosedAccountStatistics, TradeClosedStatistics};

use super::{
    TradingRecord, TradingResults, TradingResultsExtendedMetrics, TradingResultsHonesty,
    TradingResultsRankedMetric, metrics,
};
use crate::metric_catalog::MetricId;

/// `r` against its benchmark ([`TradingResults::benchmark`]): `None` with no curve, a curve that does not pair with the
/// equity point for point, an equity that reached zero (no return of it means anything) or a figure that is not finite.
/// `alpha` takes no risk-free rate: the profile's `report.risk_free_rate` is the closed-trade block's.
fn benchmark_of(
    r: &TradingRecord,
    periods_per_year: f64,
) -> Option<super::TradingResultsBenchmark> {
    let (of, curve) = r.benchmark_curve.as_ref()?;
    if curve.len() != r.equity_curve.len() || r.equity_reached_zero_note().is_some() {
        return None;
    }
    let stats = crate::benchmark::benchmark_stats(&r.equity_curve, curve, periods_per_year, 0.0);
    let figures = [stats.beta, stats.alpha, stats.correlation, stats.r_squared];
    let more =
        [stats.tracking_error, stats.information_ratio, stats.up_capture, stats.down_capture];
    figures
        .iter()
        .chain(&more)
        .all(|v| v.is_finite())
        .then(|| super::TradingResultsBenchmark { of: of.clone(), stats })
}

impl TradingResults {
    /// Compose a report from a raw [`TradingRecord`]. `periods_per_year` is the annualization
    /// factor `metrics::sharpe` needs — the caller (the `backtesthub` bin) picks it from the
    /// profile's data kind/interval via `run::report::periods_per_year` (252 for daily bars; a
    /// documented default otherwise), since the result itself doesn't carry that information.
    ///
    /// A record whose curve is kept by TIME (`TradingRecord::sampling`, a tick run since 2026-11-20) does carry it:
    /// it is annualized at its own step (`TradingRecord::periods_per_year`) and `periods_per_year` is not read, and
    /// its maximum drawdown is the whole path's (`TradingRecord::max_drawdown`), not the closes'.
    pub fn from_record(name: Option<String>, r: &TradingRecord, periods_per_year: f64) -> Self {
        let periods_per_year = r.periods_per_year(periods_per_year);
        // The Sharpe and the drawdown come with the long-form block, off its one walk of the curve
        // (`metrics::CurveWalk`).
        let (sharpe, max_drawdown, extended) =
            TradingResultsExtendedMetrics::with_sharpe_and_max_drawdown(r, periods_per_year);
        TradingResults {
            // ⚠ ALWAYS `Some` from this door, unlike `zero_trade`. A conditional long-form block
            // would make "this run was clean" and "this run was recorded by an older binary"
            // the same bytes, and the second is the one a reader must refuse rather than render.
            extended: Some(extended),
            closed_trades: r.closed_trades.clone(),
            benchmark: benchmark_of(r, periods_per_year),
            ..Self::of_point_figures(name, r, sharpe, max_drawdown)
        }
    }

    /// **A searched point's report** (the owner's ruling of 2026-12-29: «в переборе каждая точка считает только
    /// `rank_by` и эти 5 дешёвых чисел»; decision 0078's amendment of that day): [`Self::from_record`]'s scalars and
    /// nothing that needs a second look at the curve, so no long-form block, closed-trade block or benchmark. Its
    /// Sharpe and drawdown are their doors' (`metrics::sharpe`, `metrics::max_drawdown`), the bits that function's
    /// one walk answers (`crates/vike-analytics/src/results/tests/compose.rs`'s
    /// `extended_on_a_long_curve_is_every_door_bit_for_bit`), so a point run again as a profile answers its row's five
    /// numbers exactly. A point's whole report is that run.
    ///
    /// `ranked` is the metric the search ranks by. One the scalars do not hold (a long-form or closed-trade id, the
    /// owner's «rank_by принимает любую метрику из каталога» of the same day) is computed alone and carried in
    /// [`Self::ranked_metric`]: a long-form id off its own door (`TradingResultsExtendedMetrics::value_of_record`),
    /// a closed-trade id read off the run's closed-trade block, which the engine built.
    ///
    /// How often: once per searched point (`vike_backtest`'s sweep).
    pub fn from_record_search_point(
        name: Option<String>,
        r: &TradingRecord,
        periods_per_year: f64,
        ranked: Option<MetricId>,
    ) -> Self {
        let periods_per_year = r.periods_per_year(periods_per_year);
        let sharpe = metrics::sharpe(&r.equity_curve, periods_per_year);
        let max_drawdown = r.max_drawdown_walked(metrics::max_drawdown(&r.equity_curve));
        let ranked_metric = ranked.and_then(|metric| {
            let value = TradingResultsExtendedMetrics::value_of_record(metric, r, periods_per_year)
                .or_else(|| {
                    let closed = r.closed_trades.as_ref()?;
                    closed_column_value(&closed.all, metric)
                        .or_else(|| closed_account_value(&closed.account, metric))
                })?;
            Some(TradingResultsRankedMetric { metric, value })
        });
        Self { ranked_metric, ..Self::of_point_figures(name, r, sharpe, max_drawdown) }
    }

    /// The report both doors above share: every scalar of `r`, its `sharpe` and `max_drawdown` as the caller read
    /// them, and no block that needs another look at the curve.
    fn of_point_figures(
        name: Option<String>,
        r: &TradingRecord,
        sharpe: f64,
        max_drawdown: f64,
    ) -> Self {
        TradingResults {
            name,
            final_equity: r.final_equity,
            total_return: metrics::total_return(&r.equity_curve),
            n_trades: r.n_trades,
            win_rate: metrics::win_rate(&r.trades),
            sharpe,
            max_drawdown,
            profit_factor: metrics::profit_factor(&r.trades),
            funding_paid: r.funding_paid,
            per_symbol_pnl: r.per_symbol_pnl.clone(),
            // `None` for any run that traded or moved equity -> the report is byte-identical to
            // before this field existed; `Some` only diagnoses the all-zero / flat case.
            zero_trade: crate::zero_trade::ZeroTradeReport::analyze(r),
            invalid: r.equity_reached_zero(),
            extended: None,
            // A simulator's counters only: `None` for a live account or a walk-forward step.
            honesty: r.simulator().map(TradingResultsHonesty::from_simulator),
            // The stamp needs the profile, which this crate cannot name — see the field's doc.
            realism: None,
            data_warnings: r.data_warnings.clone(),
            in_dollars: r.settle_price.map(|price| super::TradingResultsInDollars {
                price,
                final_equity: r.final_equity * price,
            }),
            closed_trades: None,
            // The strategy file needs the profile, as the stamp does: `with_strategy`.
            strategy_file: String::new(),
            strategy_sha256: String::new(),
            strategy_sdk: None,
            trade_size: None,
            returns_interval_ms: r.sampling.map(|s| s.interval_ms),
            mounts: r.mounts.clone(),
            strategy_failures: r.strategy_failures.clone(),
            benchmark: None,
            ranked_metric: None,
            source: Some(r.source.clone()),
            period: r.period(),
        }
    }

    /// **The ONE typed read of a stored report** (`report.json`, the backtesthub's `Response::Report`
    /// text): the reader states what it knows of the source and the period, because neither is in the
    /// bytes ([`Self::source`]).
    ///
    /// # Errors
    /// The parse error, in words, when `text` is not a report.
    pub fn read_stored(
        text: &str,
        source: crate::record::TradingRecordSource,
        period: Option<crate::record::TradingPeriod>,
    ) -> Result<Self, String> {
        let mut results: Self =
            serde_json::from_str(text).map_err(|e| format!("not a stored report: {e}"))?;
        results.source = Some(source);
        results.period = period;
        Ok(results)
    }

    /// **The label of these results**: their source and period in the one wording
    /// ([`crate::record::TradingRecordSource::label`]), a backtest named by its strategy file (or by
    /// [`Self::name`] where none was recorded). `None` when the source is unknown ([`Self::source`]).
    #[must_use]
    pub fn source_label(&self) -> Option<String> {
        self.source_label_note().map(|note| note.to_string())
    }

    /// [`Self::source_label`] as its note, with its catalog id: what a summary carries (backtesthub protocol 10).
    #[must_use]
    pub fn source_label_note(&self) -> Option<crate::record::NoteAnalyticsLabel> {
        let file =
            Some(self.strategy_file.as_str()).filter(|f| !f.is_empty()).or(self.name.as_deref());
        Some(self.source.as_ref()?.label_note(file, self.period))
    }

    /// Whether these results are one live account's ([`crate::record::TradingRecordSource::Live`]).
    #[must_use]
    pub fn is_live(&self) -> bool {
        matches!(self.source, Some(crate::record::TradingRecordSource::Live { .. }))
    }

    /// Whether these results are a LIVE record that measured nothing: it closed no trade and its curve never
    /// moved ([`Self::zero_trade`]'s condition), as a window with no fills in it. Its money and counts are
    /// facts; every return, ratio and probability over it is not recorded, and a comparison holds no
    /// difference against it.
    #[must_use]
    pub fn measured_nothing(&self) -> bool {
        self.is_live() && self.zero_trade.is_some()
    }

    /// Attach the strategy file this run ran, the sha256 of its text and the SDK its artifact was
    /// built against ([`Self::strategy_sdk`]): the producer's door, beside [`Self::with_realism`].
    #[must_use]
    pub fn with_strategy(mut self, file: &str, sha256: &str, sdk: Option<u32>) -> Self {
        self.strategy_file = file.to_string();
        self.strategy_sha256 = sha256.to_string();
        self.strategy_sdk = sdk;
        self
    }

    /// Attach the size an entry stating none took in this run, and where it came from ([`Self::trade_size`]): the
    /// producer's door, beside [`Self::with_strategy`].
    #[must_use]
    pub fn with_trade_size(mut self, size: Option<vike_model::TradeSizeChosen>) -> Self {
        self.trade_size = size;
        self
    }

    /// Attach the cost model this run ran under. The producer's door, called once beside
    /// [`Self::from_record`] — see [`Self::realism`] for why it is a second step rather than a
    /// parameter.
    #[must_use]
    pub fn with_realism(mut self, stamp: crate::realism::RealismStamp) -> Self {
        self.realism = Some(stamp);
        self
    }

    /// The engine LABEL alone ([`Self::engine_label`]), for results shared before the run's whole stamp is attached
    /// (a summarized run's summary and its saved report share one unstamped report): a stamp of `run.engine` and
    /// nothing else, which [`Self::with_realism`] replaces. An event run takes none, so its results do not move.
    #[must_use]
    pub fn with_engine_label(self, engine: vike_model::run_request::engine::RunEngine) -> Self {
        if engine.is_events() {
            return self;
        }
        let values = [(crate::realism::ENGINE_KEY.to_string(), engine.word().to_string())].into();
        let schema = crate::realism::REALISM_STAMP_SCHEMA;
        self.with_realism(crate::realism::RealismStamp { schema, values, ..Default::default() })
    }

    /// The value of one [`crate::metric_catalog::METRICS`] id, wherever it is stored.
    ///
    /// `Some(v)` is the number and `None` means the RUN never recorded it (no [`Self::extended`]
    /// block, no closed-trade block, or a live window that measured nothing); an id the catalog does
    /// not hold is not a [`MetricId`], so it cannot be asked. A caller that reads `None` as `0.0`
    /// renders a number for a run that has no answer.
    pub fn metric_value(&self, id: MetricId) -> Option<f64> {
        if self.measured_nothing()
            && !crate::results_table::shown_on_an_invalid_run(crate::metric_catalog::spec_for(id))
        {
            return None;
        }
        match id {
            MetricId::FinalEquity => Some(self.final_equity),
            MetricId::TotalReturn => Some(self.total_return),
            MetricId::NTrades => Some(self.n_trades as f64),
            MetricId::WinRate => Some(self.win_rate),
            MetricId::Sharpe => Some(self.sharpe),
            MetricId::MaxDrawdown => Some(self.max_drawdown),
            MetricId::ProfitFactor => Some(self.profit_factor),
            // A LIVE record is folded from the execution stream's fills, and the stream carries no funding
            // (`exec_funding` stays out of it), so its `0.0` would be a false number: not recorded.
            // shortcut: keyed on the source; the day funding joins the stream, record it and lift this.
            MetricId::FundingPaid if self.is_live() => None,
            MetricId::FundingPaid => Some(self.funding_paid),
            other => self
                .extended
                .as_ref()
                .and_then(|e| e.value_of(other))
                .or_else(|| {
                    let closed = self.closed_trades.as_ref()?;
                    closed_column_value(&closed.all, other)
                        .or_else(|| closed_account_value(&closed.account, other))
                })
                // A searched point's one ranked metric (`Self::ranked_metric`), held by no block.
                .or_else(|| self.ranked_metric.filter(|m| m.metric == other).map(|m| m.value)),
        }
    }

    /// Every catalog metric as `(id, text)`, in [`crate::metric_catalog::METRICS`] order — the
    /// twin of [`crate::results_table::TradingResultsTable::rendered_rows`] for a report a GUI holds, and the
    /// SAME rendering: it reads the report through [`crate::results_table::TradingResultsTable::from_report`],
    /// so a cell is that unit's `MetricUnit::render` and an unrecorded metric is
    /// [`crate::results_table::NOT_RECORDED`], never a number. The Studio's Performance, Validation and
    /// Saved-compare tables render it instead of choosing rows and precisions of their own.
    ///
    /// An INVALID run ([`Self::invalid`]) opens with an [`crate::INVALID_LABEL`] row of its words and keeps
    /// only the money and count rows ([`crate::results_table::TradingResultsTable::rendered_rows`]).
    ///
    /// ⚠ A run of the vectorized kernel ([`Self::engine_label`]) carries an [`crate::ENGINE_LABEL`] row before its
    /// metrics (after the INVALID row), so every view that prints these rows (the CLI's summary, the Studio's
    /// Performance tab, a `--json` and an MCP document) shows the label without a spelling of its own. An event
    /// run's rows are what they were.
    #[must_use]
    pub fn rendered_rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = crate::results_table::TradingResultsTable::from_report(self).rendered_rows();
        if let Some(engine) = self.engine_label() {
            rows.insert(
                usize::from(self.invalid.is_some()),
                (crate::ENGINE_LABEL, engine.to_string()),
            );
        }
        rows
    }

    /// **The engine these results are LABELLED with**: `Some` for a run of the vectorized kernel (its stamp's
    /// `run.engine`, [`crate::realism::RealismStamp::engine`]), `None` for an event run and for results with no
    /// stamp, which no view labels.
    #[must_use]
    pub fn engine_label(&self) -> Option<vike_model::run_request::engine::RunEngine> {
        self.realism.as_ref().and_then(crate::realism::RealismStamp::engine_label)
    }

    /// [`Self::engine_label`] as the words a caption says it in (`engine: vector`): an HTML tearsheet's caption
    /// and a comparison's side, which print no row of their own for it. `None` for an event run.
    #[must_use]
    pub fn engine_caption(&self) -> Option<String> {
        self.engine_label().map(|engine| format!("{}: {engine}", crate::ENGINE_LABEL))
    }

    /// Render what an operator selected.
    ///
    /// [`crate::metric_catalog::MetricSelection::Compact`] delegates to this type's `Display`
    /// rather than re-rendering the same eight rows: the compact table is a published human format
    /// with a zero-trade branch and two conditional rows in it, and a second spelling of it would
    /// be two formats that drift. Every other selection renders one aligned row per id.
    ///
    /// A selection this report cannot answer produces a row saying so BY NAME rather than a zero or
    /// a silent omission — the run is what is missing, not the metric.
    ///
    /// ⚠ **This function owns the LAYOUT and nothing else.** How a number reads — the percent
    /// scaling, the decimal count — belongs to
    /// [`crate::metric_catalog::MetricUnit::render`], because it used to be spelled here AND in
    /// three other renderers, and the ones that spelled it differently published a fraction as a
    /// percent. Do not re-derive a cell here; widen the unit.
    ///
    /// # Nothing but tests calls it, so four of the five selections have no spelling
    ///
    /// ⚠ MEASURED (`git grep -n render_metrics`): no production code calls `render_metrics` — the
    /// other hits are doc links and prose in `metric_catalog`, `tearsheet` and `vike-app-core`'s
    /// tearsheet view — and every call site is a test under
    /// `crates/vike-analytics/src/results/tests/` (`catalog.rs`, `honesty.rs`). The only production use of the selection type anywhere is
    /// `crates/vike-trader/src/cmd/backtest/read/show.rs`'s `report_key_order`, which asks
    /// [`crate::metric_catalog::MetricSelection::Compact`] for its ids in order to order JSON KEYS
    /// and never renders a cell. `--metrics` is still `value: Value::None` in
    /// `crates/vike-trader/src/surface.rs`'s `FLAGS`, so `Full`, `Named`, `Honesty` and `Realism` have
    /// no spelling an operator can type — the door
    /// [`crate::metric_catalog::parse_metric_selection`] was written for, whose own doc carries
    /// what wiring it owes.
    ///
    /// ⚠ **What that does NOT mean, and the stronger claim is the tempting one: it does NOT mean
    /// the honesty counters and the realism stamp go unprinted.** Two shipped surfaces print them
    /// today. This type's own `Display` prints the honesty block whenever
    /// [`TradingResultsHonesty::is_noteworthy`] and a one-line `costs:` row (what the run was charged, in
    /// words) on every stamped report — argued at those two sites. And
    /// `crates/vike-trader/src/cmd/backtest/read/show.rs`'s `show_text` prints every `report.json` key its
    /// `report_key_order` does not name, alphabetically, which is `extended`, `honesty` and
    /// `realism` as their raw JSON. So what has no door is this RENDERER and the selection plane
    /// around it: the aligned per-id table, the two keywords that render those blocks instead of
    /// their JSON, and the run-aware "not recorded" sentences below — which are the half that
    /// distinguishes "nothing happened" from "nobody looked", and the reason wiring the door is
    /// worth doing rather than merely tidy.
    pub fn render_metrics(&self, selection: &crate::metric_catalog::MetricSelection) -> String {
        use crate::metric_catalog::{MetricHome, MetricSelection, spec_for};

        match selection {
            MetricSelection::Compact => return self.to_string(),
            MetricSelection::Honesty => {
                return match &self.honesty {
                    Some(h) => h.to_string(),
                    None => "honesty counters: not recorded — this run predates the block, so \
                             \"nothing happened\" and \"nobody looked\" are not distinguishable \
                             for it. Re-run the profile.\n"
                        .to_string(),
                };
            }
            MetricSelection::Realism => {
                return match &self.realism {
                    Some(r) => r.to_string(),
                    None => "realism stamp: not recorded — nobody stamped this run, so what it \
                             was charged is unknown, which must not be read as \"no commissions\". \
                             Re-run the profile.\n"
                        .to_string(),
                };
            }
            MetricSelection::Full | MetricSelection::Named(_) => {}
        }

        let closed = |id: MetricId| spec_for(id).home == MetricHome::ClosedTrades;
        // A closed-trade row appears only where the run armed it; one named by id still says why it is absent.
        let unarmed = matches!(selection, MetricSelection::Full) && self.closed_trades.is_none();
        let ids: Vec<MetricId> =
            selection.ids().into_iter().filter(|id| !(unarmed && closed(*id))).collect();
        let width = ids.iter().map(|i| i.word().len()).max().unwrap_or(0);
        let mut out = String::with_capacity(64 * ids.len() + 128);
        // The label column is `width` wide for every row INCLUDING this one, so a reader's eye and
        // a `cut -c` both find the values in one place.
        let _ = writeln!(out, "{:width$}  {}", "name", self.name.as_deref().unwrap_or("(unnamed)"));
        for metric in ids {
            let id = metric.word();
            match self.metric_value(metric) {
                Some(v) => {
                    // ⚠ The scaling and the precision are the UNIT's, not this renderer's — see
                    // [`crate::metric_catalog::MetricUnit::render`]. This was a private `match`
                    // here, the second of four spellings of one rule, and the doors that spelled it
                    // differently published a percent row a hundred times too small.
                    let rendered = spec_for(metric).unit.render(v);
                    let _ = writeln!(out, "{id:width$}  {rendered}");
                }
                None if closed(metric) => {
                    let _ = writeln!(
                        out,
                        "{id:width$}  not recorded (this run did not arm `report.closed_trades_statistics`)"
                    );
                }
                None => {
                    let _ = writeln!(
                        out,
                        "{id:width$}  not recorded (this run has no `extended` block)"
                    );
                }
            }
        }
        out
    }
}

/// `id`'s value in one column of the closed-trade block (`all`, `long` or `short`), or `None` for an id that is no
/// column statistic (an account figure, or another home). The `match` is the seam between the catalog's
/// [`MetricHome::ClosedTrades`](crate::metric_catalog::MetricHome::ClosedTrades) rows and the ledger's fields, as
/// [`TradingResultsExtendedMetrics::value_of`] is for the extended block; `crate::html` renders each column
/// through it.
pub(crate) fn closed_column_value(col: &TradeClosedStatistics, id: MetricId) -> Option<f64> {
    Some(match id {
        MetricId::ClosedTrades => col.trades as f64,
        MetricId::ClosedWinners => col.winners as f64,
        MetricId::ClosedLosers => col.losers as f64,
        MetricId::ClosedEven => col.even as f64,
        MetricId::ClosedPercentProfitable => col.percent_profitable,
        MetricId::ClosedNetProfit => col.net_profit,
        MetricId::ClosedGrossProfit => col.gross_profit,
        MetricId::ClosedGrossLoss => col.gross_loss,
        MetricId::ClosedProfitFactor => col.profit_factor,
        MetricId::ClosedExpectedPayoff => col.expected_payoff,
        MetricId::ClosedAverageWin => col.average_win,
        MetricId::ClosedAverageLoss => col.average_loss,
        MetricId::ClosedWinLossRatio => col.win_loss_ratio,
        MetricId::ClosedLargestWin => col.largest_win,
        MetricId::ClosedLargestLoss => col.largest_loss,
        MetricId::ClosedLargestWinPercent => col.largest_win_percent,
        MetricId::ClosedLargestLossPercent => col.largest_loss_percent,
        MetricId::ClosedAverageBars => col.average_bars,
        MetricId::ClosedAverageBarsWin => col.average_bars_win,
        MetricId::ClosedAverageBarsLoss => col.average_bars_loss,
        MetricId::ClosedMaxHeld => col.max_held,
        MetricId::ClosedCommission => col.commission,
        MetricId::ClosedOpenTrades => col.open_trades as f64,
        MetricId::ClosedOpenPnl => col.open_pnl,
        MetricId::ClosedExpectancyPercent => col.expectancy_percent,
        MetricId::ClosedOutliers => col.outliers as f64,
        MetricId::ClosedOutliersPnl => col.outliers_pnl,
        MetricId::ClosedOutliersPnlPercent => col.outliers_pnl_percent,
        MetricId::ClosedAverageWinPercent => col.average_win_percent,
        MetricId::ClosedAverageLossPercent => col.average_loss_percent,
        MetricId::ClosedWinStreak => col.win_streak as f64,
        MetricId::ClosedLossStreak => col.loss_streak as f64,
        MetricId::ClosedAverageWinStreak => col.average_win_streak,
        MetricId::ClosedAverageLossStreak => col.average_loss_streak,
        _ => return None,
    })
}

/// `id`'s value among the closed-trade block's account-wide figures (`closed_trades.account`), or `None` for an id
/// that is none of them.
fn closed_account_value(col: &TradeClosedAccountStatistics, id: MetricId) -> Option<f64> {
    Some(match id {
        MetricId::ClosedTotalPnl => col.total_pnl,
        MetricId::ClosedTotalReturn => col.total_return,
        MetricId::ClosedNetProfitPercent => col.net_profit_percent,
        MetricId::ClosedDrawdown => col.drawdown,
        MetricId::ClosedDrawdownPercent => col.drawdown_percent,
        MetricId::ClosedDrawdownInitPercent => col.drawdown_init_percent,
        MetricId::ClosedRunup => col.runup,
        MetricId::ClosedRunupPercent => col.runup_percent,
        MetricId::ClosedRunupInitPercent => col.runup_init_percent,
        MetricId::ClosedDrawdownClose => col.drawdown_close,
        MetricId::ClosedDrawdownClosePercent => col.drawdown_close_percent,
        MetricId::ClosedRunupClose => col.runup_close,
        MetricId::ClosedRunupClosePercent => col.runup_close_percent,
        MetricId::ClosedAverageDrawdownPercent => col.average_drawdown_percent,
        MetricId::ClosedAverageDrawdownDays => col.average_drawdown_days,
        MetricId::ClosedAverageRunupPercent => col.average_runup_percent,
        MetricId::ClosedAverageRunupDays => col.average_runup_days,
        MetricId::ClosedRunupNowPercent => col.runup_now_percent,
        MetricId::ClosedSharpe => col.sharpe,
        MetricId::ClosedSortino => col.sortino,
        MetricId::ClosedCagr => col.cagr,
        MetricId::ClosedBuyHold => col.buy_hold,
        MetricId::ClosedBuyHoldPercent => col.buy_hold_percent,
        MetricId::ClosedBuyHoldChart => col.buy_hold_chart,
        MetricId::ClosedOutperformance => col.outperformance,
        MetricId::ClosedMarginCalls => col.margin_calls as f64,
        MetricId::ClosedAverageMargin => col.average_margin,
        MetricId::ClosedMarginEff => col.margin_eff,
        _ => return None,
    })
}
