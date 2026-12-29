//! A run's result as the pages shell draws it (the run's own page and the strategy page's result tabs):
//! Performance, Trades, Analysis, Monte Carlo and the log, each a drawing of the summary the classic results
//! pane draws, through that pane's own functions (`super`'s strip, equity plot, trades table, metric grid and
//! validation rows). Nothing moved: the classic pane's tab row ([`super::results_ui`]) stays as it is.
//!
//! The page SCROLLS, so every plot is given a height here (the classic pane's plots fill a pane).
//!
//! What the tabs hold beside the summary is [`StudioResultExtras`], of ONE run at a time: its rendered cells,
//! what its closed trades came to (the Analysis and Monte Carlo tabs draw it; the owner fetches the trades
//! once and works them out once, `crate::studio::run_page`), what its strategy printed, and the Monte Carlo tab's state.

use vike_backtesthub_client::summary::{ParamscanSummaryWire, RunSummaryWire};
use vike_errors::HubKey;
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card};
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;

use super::analysis::StudioTradeAnalysis;
use super::montecarlo::StudioMonteCarloState;
use super::{StudioResultsAction, StudioResultsCells, StudioResultsTradesPager};
use crate::backend::backtesthub::saved_run::StudioRunLog;
use crate::panes::home::{heading, quiet};

/// The title of the block that says what the server said about the run beside its numbers.
pub(crate) const TRUST_TITLE: &str = "How far to trust this";

/// The log's title.
pub(crate) const LOG_TITLE: &str = "Log of this run";

/// The log over a run whose strategy printed nothing.
pub(crate) const LOG_PRINTED_NOTHING: &str = "The strategy printed nothing in this run.";

/// The log on a server that predates the home files.
pub(crate) const LOG_OLDER_SERVER: &str = "This backtest server is older and does not serve what a strategy \
     printed: update it to read it here.";

/// A tab of a run's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioResultTab {
    #[default]
    Performance,
    Trades,
    Analysis,
    MonteCarlo,
    Log,
}

/// What the result tabs hold of the one run on screen, beside its summary.
#[derive(Debug, Default)]
pub(crate) struct StudioResultExtras {
    /// The run these are of: another run on screen starts them again.
    pub(crate) run: String,
    pub(crate) cells: StudioResultsCells,
    /// What the closed trades came to, worked out once when they were read, or why they were not read;
    /// `None` until asked.
    pub(crate) closed: Option<Result<StudioTradeAnalysis, String>>,
    /// What the run's strategy printed; `None` until asked.
    pub(crate) log: Option<StudioRunLog>,
    pub(crate) montecarlo: StudioMonteCarloState,
}

/// The tab `tab` of `summary`. `pager` is the Trades tab's page, `sweep` the search the run is a point of,
/// when it is one. Answers what the owner must fetch (a page of trades).
pub(crate) fn result_tab_ui(
    ui: &mut egui::Ui,
    key: HubKey,
    tab: StudioResultTab,
    summary: &RunSummaryWire,
    pager: &StudioResultsTradesPager,
    extras: &mut StudioResultExtras,
    sweep: Option<&ParamscanSummaryWire>,
) -> Option<StudioResultsAction> {
    extras.cells.refresh(key, summary);
    match tab {
        StudioResultTab::Performance => {
            performance_ui(ui, key, summary, &extras.cells, sweep);
            None
        }
        StudioResultTab::Trades => super::trades_tab(ui, summary, pager),
        StudioResultTab::Analysis => {
            let closed = extras.closed.as_ref().map(|read| read.as_ref().map_err(String::as_str));
            super::analysis::analysis_tab(ui, key, summary, closed);
            None
        }
        StudioResultTab::MonteCarlo => {
            match (&extras.closed, summary.curve.first()) {
                (None, _) => quiet(ui, "Reading the trades…"),
                (Some(Err(why)), _) => quiet(ui, &format!("The trades were not read: {why}")),
                (Some(Ok(_)), None) => quiet(ui, "This run kept no equity curve to start from."),
                (Some(Ok(read)), Some(&(_, start))) => {
                    super::montecarlo::montecarlo_tab(
                        ui,
                        &mut extras.montecarlo,
                        &read.results,
                        start,
                        read.truncated,
                    );
                }
            }
            None
        }
        StudioResultTab::Log => {
            card::card(ui, |ui| {
                heading(ui, LOG_TITLE);
                log_ui(ui, key, summary, extras.log.as_ref());
            });
            None
        }
    }
}

/// The Performance tab: the label, the strip of numbers, the refused orders, the equity and drawdown plots,
/// every metric folded under them, and the trust block.
fn performance_ui(
    ui: &mut egui::Ui,
    key: HubKey,
    summary: &RunSummaryWire,
    cells: &StudioResultsCells,
    sweep: Option<&ParamscanSummaryWire>,
) {
    if let Some(label) = super::results_label(key, summary, sweep) {
        quiet(ui, &label);
    }
    // In a narrow half the strip scrolls sideways: a cell squeezed at the edge breaks its words by letter.
    egui::ScrollArea::horizontal().id_salt("result-strip").show(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        super::header::strip_ui(ui, key, summary, &cells.strip);
    });
    if let Some(line) = super::refused_line(key, summary) {
        ui.label(egui::RichText::new(line).color(ThemeStatus::Warning.color()));
    }
    ui.add_space(space::SM);
    card::card(ui, |ui| {
        let size = egui::vec2(ui.available_width(), studio::WALKFORWARD_PLOT_HEIGHT * 2.0);
        ui.allocate_ui(size, |ui| super::equity::equity_tab(ui, summary));
    });
    ui.add_space(space::SM);
    egui::CollapsingHeader::new("More metrics").id_salt("result-more-metrics").show(ui, |ui| {
        super::performance_grid(ui, "result-performance", &cells.performance);
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| trust_ui(ui, key, summary, cells, sweep));
}

/// "How far to trust this": what the run found wrong with its data, what its strategy's code failed with,
/// whether the answer is a saved run's, then the validation rows (the probability that the Sharpe is above
/// zero; over a search, its deflated Sharpe and its probability of backtest overfitting).
fn trust_ui(
    ui: &mut egui::Ui,
    key: HubKey,
    summary: &RunSummaryWire,
    cells: &StudioResultsCells,
    sweep: Option<&ParamscanSummaryWire>,
) {
    heading(ui, TRUST_TITLE);
    quiet(ui, "What the server said about this run, apart from the result itself.");
    let warning = ThemeStatus::Warning.color();
    for note in &summary.data_warnings {
        ui.label(egui::RichText::new(super::said(key, note)).color(warning));
    }
    if let Some(words) = failures_words(summary) {
        ui.label(egui::RichText::new(words).color(warning));
    }
    if !summary.answered_from_saved_run.is_empty() {
        quiet(
            ui,
            &format!(
                "Read back from the saved run {}: an identical request, not run again.",
                summary.answered_from_saved_run
            ),
        );
    }
    super::validation_tab(ui, summary, &cells.validation, sweep, None);
}

/// How many times the strategy's code failed over the run, in a sentence; `None` when it never did.
fn failures_words(summary: &RunSummaryWire) -> Option<String> {
    let failures = &summary.results.as_ref()?.strategy_failures;
    if failures.count == 0 {
        return None;
    }
    let errors = if failures.count == 1 { "script error" } else { "script errors" };
    let stopped = match failures.disabled {
        true => " The strategy stopped running after them and placed no order from then on.",
        false => "",
    };
    Some(format!("{} {errors} in the strategy's code.{stopped}", failures.count))
}

/// The log: the strategy's failures and the refused orders, from the summary on screen, then what the
/// strategy printed (`log`; `None` while it is on its way).
pub(crate) fn log_ui(
    ui: &mut egui::Ui,
    key: HubKey,
    summary: &RunSummaryWire,
    log: Option<&StudioRunLog>,
) {
    let tk = ThemeTokens::of(ui.ctx());
    let refused: u64 = summary.refused.iter().map(|row| row.count).sum();
    match failures_words(summary) {
        Some(words) => {
            ui.label(egui::RichText::new(words).color(ThemeStatus::Warning.color()));
            let failures = summary.results.as_ref().map(|results| &results.strategy_failures);
            for message in failures.into_iter().flat_map(|failures| &failures.messages) {
                ui.label(egui::RichText::new(message).font(tk.mono(ThemeTextRole::Body)));
            }
        }
        None if refused == 0 => {
            quiet(ui, "The script ran on every bar without an error, and no order was refused.");
        }
        None => quiet(ui, "The script ran on every bar without an error."),
    }
    if let Some(line) = super::refused_line(key, summary) {
        ui.label(egui::RichText::new(line).color(ThemeStatus::Warning.color()));
    }
    ui.add_space(space::SM);
    ui.label(
        egui::RichText::new("What the strategy printed")
            .font(tk.font(ThemeTextRole::Caption))
            .color(tk.theme.text_tertiary),
    );
    match log {
        None => quiet(ui, "Reading what the strategy printed…"),
        Some(StudioRunLog::Nothing) => quiet(ui, LOG_PRINTED_NOTHING),
        Some(StudioRunLog::OlderServer) => quiet(ui, LOG_OLDER_SERVER),
        Some(StudioRunLog::Refused(why)) => {
            quiet(ui, &format!("What the strategy printed was not read: {why}"));
        }
        Some(StudioRunLog::Printed(text)) => {
            egui::ScrollArea::both()
                .id_salt("result-log-printed")
                .max_height(studio::COMPARE_SCROLL_MAX_HEIGHT)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(text).font(tk.mono(ThemeTextRole::Body)),
                        )
                        .extend(),
                    );
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::backtesthub::saved_run::StudioTradeResults;
    use vike_analytics::TradingRecord;
    use vike_analytics::results::periods_per_year_for_interval;
    use vike_backtesthub_client::summary::summarize;
    use vike_backtesthub_client::wire_record::to_wire_record;

    /// A four-point run with two closed trades, as the backtesthub answers it.
    fn summary() -> RunSummaryWire {
        let record = TradingRecord {
            equity_curve: vec![10_000.0, 10_100.0, 10_050.0, 10_200.0],
            equity_timestamp: vec![0, 60_000, 120_000, 180_000],
            final_equity: 10_200.0,
            n_trades: 2,
            ..Default::default()
        };
        let words =
            |note: &vike_errors::KeptError| Some(vike_errors_table::words_of(HubKey::LOCAL, note));
        summarize(to_wire_record(record), periods_per_year_for_interval("1m"), &words).0.to_wire()
    }

    /// One frame of `tab` over `summary` and `extras`: every text it painted, and what it asked for.
    fn painted(
        tab: StudioResultTab,
        summary: &RunSummaryWire,
        extras: &mut StudioResultExtras,
    ) -> (Vec<String>, Option<StudioResultsAction>) {
        let context = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            ..Default::default()
        };
        let pager = StudioResultsTradesPager::default();
        let mut asked = None;
        let mut out = context.run_ui(raw, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                asked = result_tab_ui(ui, HubKey::LOCAL, tab, summary, &pager, extras, None);
            });
        });
        out.textures_delta.clear();
        vike_ui_theme::frame_sanity::assert_frame_sane(&out);
        let texts = out
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                _ => None,
            })
            .collect();
        (texts, asked)
    }

    /// **The strip is wired to the body on the new tab row too**: the Performance tab paints every cell of
    /// the summary's strip, the results' label, and the trust block with the validation's PSR row.
    #[test]
    fn the_performance_tab_paints_the_strip_the_label_and_the_trust_block() {
        let summary = summary();
        let (texts, asked) =
            painted(StudioResultTab::Performance, &summary, &mut StudioResultExtras::default());
        assert_eq!(asked, None);
        let cells = super::super::header::strip_cells(&summary);
        assert!(!cells.is_empty(), "premise: this summary has a strip");
        for (words, value) in cells {
            assert!(texts.contains(&words), "the strip's {words:?}; painted: {texts:?}");
            assert!(texts.contains(&value), "{words:?} reads {value:?}; painted: {texts:?}");
        }
        let said = |note| super::super::said(HubKey::LOCAL, note);
        let label = summary.source_label.as_ref().map(said).expect("a label");
        assert!(texts.contains(&label), "the results' label; painted: {texts:?}");
        for words in [TRUST_TITLE, super::super::PSR_LABEL] {
            assert!(texts.iter().any(|t| t == words), "{words:?}; painted: {texts:?}");
        }
    }

    /// **Each tab draws its own body.** Trades asks for its first page; Analysis and Monte Carlo wait for
    /// the trades, then draw from them; none draws another's.
    #[test]
    fn each_result_tab_draws_its_own_body() {
        let summary = summary();
        let mut extras = StudioResultExtras::default();
        let (texts, asked) = painted(StudioResultTab::Trades, &summary, &mut extras);
        assert_eq!(asked, Some(StudioResultsAction::ShowTradesPage(0)));
        assert!(texts.iter().any(|t| t == "Loading trades…"), "painted: {texts:?}");
        assert!(!texts.iter().any(|t| t == TRUST_TITLE), "the trust block is Performance's");

        for tab in [StudioResultTab::Analysis, StudioResultTab::MonteCarlo] {
            let (texts, _) = painted(tab, &summary, &mut extras);
            assert!(texts.iter().any(|t| t == "Reading the trades…"), "{tab:?}: {texts:?}");
        }
        let read = StudioTradeResults {
            closed: vec![(60_000, 120.0), (180_000, -40.0), (180_000, 75.0)],
            truncated: false,
        };
        extras.closed = Some(Ok(read.into()));
        let (texts, _) = painted(StudioResultTab::Analysis, &summary, &mut extras);
        for words in ["Closed trades by month", "Distribution of trades", "Worst drawdowns"] {
            assert!(texts.iter().any(|t| t == words), "{words:?}; painted: {texts:?}");
        }
        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        assert!(texts.iter().any(|t| t == super::super::montecarlo::SHUFFLING), "{texts:?}");
        extras.montecarlo.wait();
        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        for words in ["Final result", "Worst drawdown", "Chance of a large loss"] {
            assert!(texts.iter().any(|t| t == words), "{words:?}; painted: {texts:?}");
        }
        assert!(texts.iter().any(|t| t == super::super::montecarlo::WORKED_OUT_HERE));

        let read = StudioTradeResults { closed: vec![(0, 5.0)], truncated: false };
        extras.closed = Some(Ok(read.into()));
        extras.montecarlo = Default::default();
        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        assert!(
            texts.iter().any(|t| t == super::super::montecarlo::NOTHING_TO_SHUFFLE),
            "one trade is nothing to shuffle; painted: {texts:?}"
        );

        // A cut list says so on the Analysis tab, as on Monte Carlo: the months and the distribution are of
        // a part of the run, and a whole list says nothing of the kind.
        let cut = super::super::analysis::cut_words(1);
        let (texts, _) = painted(StudioResultTab::Analysis, &summary, &mut extras);
        assert!(!texts.contains(&cut), "a whole list is not called cut: {texts:?}");
        let read = StudioTradeResults { closed: vec![(60_000, 5.0)], truncated: true };
        extras.closed = Some(Ok(read.into()));
        let (texts, _) = painted(StudioResultTab::Analysis, &summary, &mut extras);
        let said = texts.iter().filter(|t| **t == cut).count();
        assert_eq!(said, 2, "the months and the distribution each name the cut: {texts:?}");
    }

    /// **The trades are worked out once and a frame only draws them.** The tabs are handed what the trades
    /// came to, built once from the list, and two frames over it paint the same numbers: the ones the
    /// direct computation over the list gives (the months' sums, the lost and gained counts, the ends of
    /// the histogram, the drawdown in the order the trades really came).
    #[test]
    fn the_trades_are_worked_out_once_and_every_frame_draws_those_numbers() {
        use super::super::analysis::{monthly, trade_bins};
        use vike_analytics::metric_catalog::MetricUnit;
        // 2026-01-15 and 2026-03-01, UTC.
        let closed = vec![
            (1_768_435_200_000, 120.0),
            (1_768_435_200_000, -40.5),
            (1_772_323_200_000, -75.25),
            (1_772_323_200_000, 30.0),
        ];
        let results: Vec<f64> = closed.iter().map(|&(_, result)| result).collect();
        let summary = summary();
        let start = summary.curve[0].1;
        let money = |v: f64| MetricUnit::Money.render(v);
        let years = monthly(&closed);
        let (january, march) = (years[0].1[0].expect("January"), years[0].1[2].expect("March"));
        assert!(trade_bins(&results).is_some(), "premise: the histogram draws");
        let real = super::super::montecarlo::real_drawdown(&results, start);

        let built: StudioTradeAnalysis =
            StudioTradeResults { closed: closed.clone(), truncated: false }.into();
        assert_eq!(built.results, results);
        let mut extras =
            StudioResultExtras { closed: Some(Ok(built.clone())), ..Default::default() };
        painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        extras.montecarlo.wait();
        for frame in 0..2 {
            let (texts, _) = painted(StudioResultTab::Analysis, &summary, &mut extras);
            for words in [
                money(january),
                money(march),
                money(january + march),
                "Closed trades after commission, by the month they closed (UTC). 1 of 2 months with \
                 trades lost money."
                    .to_string(),
                format!("2 trades lost and 2 gained, from {} to {}.", money(-75.25), money(120.0)),
            ] {
                assert!(texts.contains(&words), "frame {frame}: {words:?}; painted: {texts:?}");
            }
            let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
            let came = format!("came it was {}.", super::super::percent(real));
            assert!(texts.iter().any(|t| t.ends_with(&came)), "frame {frame}: {came:?}; {texts:?}");
            assert_eq!(extras.closed, Some(Ok(built.clone())), "a frame changes nothing of it");
        }
    }

    /// **Monte Carlo is shuffled on a worker, once a seed.** The tab asks a worker in its first frame and
    /// says it is shuffling; frames while it works ask no second one; the answer is drawn, and it is the
    /// picture the direct computation gives. Another seed is one more ask, and an answer that arrives for
    /// a seed no longer on screen is dropped.
    #[test]
    fn monte_carlo_asks_a_worker_once_a_seed_and_draws_its_answer() {
        use super::super::montecarlo::{SHUFFLING, shuffled};
        use vike_analytics::metric_catalog::MetricUnit;
        let closed: Vec<(i64, f64)> =
            (0..40).map(|i| (0, if i % 3 == 0 { -120.0 } else { 90.0 + f64::from(i) })).collect();
        let results: Vec<f64> = closed.iter().map(|&(_, result)| result).collect();
        let summary = summary();
        let start = summary.curve[0].1;
        let read = StudioTradeResults { closed, truncated: false };
        let mut extras = StudioResultExtras { closed: Some(Ok(read.into())), ..Default::default() };
        let shuffling = |texts: &[String]| texts.iter().any(|t| t == SHUFFLING);
        let final_result = |seed: u32| {
            let picture = shuffled(&results, start, seed).expect("forty trades");
            let money = |v: f64| MetricUnit::Money.render(v);
            format!("{} to {}", money(picture.final_low), money(picture.final_high))
        };

        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        assert!(shuffling(&texts), "the first frame only asks: {texts:?}");
        painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        extras.montecarlo.wait();
        for _ in 0..2 {
            let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
            assert!(!shuffling(&texts), "the answer is drawn: {texts:?}");
            assert!(texts.contains(&final_result(1)), "seed 1's picture: {texts:?}");
        }
        assert_eq!(extras.montecarlo.asked, 1, "one ask for the seed, however many frames");

        // "Shuffle again" twice before the first of the two answers: that answer is stale and dropped.
        extras.montecarlo.seed = 2;
        painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        extras.montecarlo.seed = 3;
        extras.montecarlo.wait();
        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        assert!(shuffling(&texts), "seed 2's answer is not seed 3's picture: {texts:?}");
        extras.montecarlo.wait();
        let (texts, _) = painted(StudioResultTab::MonteCarlo, &summary, &mut extras);
        assert!(texts.contains(&final_result(3)), "seed 3's picture: {texts:?}");
        assert_eq!(extras.montecarlo.asked, 3, "one ask a seed");
    }

    /// **The log says each of its states in words**: on its way, printed, nothing printed, an older server,
    /// and a refusal (a log too large for one read) in the server's words, never a crash.
    #[test]
    fn the_log_says_each_of_its_states() {
        let summary = summary();
        let refusal = "the file is too big to read whole";
        for (log, words) in [
            (None, "Reading what the strategy printed…".to_string()),
            (
                Some(StudioRunLog::Printed("fast above slow: buy".into())),
                "fast above slow: buy".to_string(),
            ),
            (Some(StudioRunLog::Nothing), LOG_PRINTED_NOTHING.to_string()),
            (Some(StudioRunLog::OlderServer), LOG_OLDER_SERVER.to_string()),
            (
                Some(StudioRunLog::Refused(refusal.into())),
                format!("What the strategy printed was not read: {refusal}"),
            ),
        ] {
            let mut extras = StudioResultExtras { log, ..Default::default() };
            let (texts, _) = painted(StudioResultTab::Log, &summary, &mut extras);
            assert!(texts.iter().any(|t| t == LOG_TITLE), "painted: {texts:?}");
            assert!(texts.contains(&words), "{words:?}; painted: {texts:?}");
            assert!(
                texts.iter().any(|t| t.starts_with("The script ran on every bar without an error")),
                "a clean run says so; painted: {texts:?}"
            );
        }
    }
}
