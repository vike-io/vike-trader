//! The Backtests page and the Walk-forward page of the Studio's pages shell: the backtest server's saved
//! runs as a table with their numbers, a gain or a loss in the market colour set's inks, filters above it and
//! heads that sort. A row opens the run's result page (`crate::studio::run_page`).
//!
//! Nothing here computes: every number is a field of the server's runs list (decision 0331), the page Home
//! already holds (`crate::panes::home::StudioHomePane::runs`). The filters and the order work over the rows
//! that are LOADED, as the site's do; the page says when the server holds more and offers to load them.
//!
//! The two pages are one pane with two faces ([`StudioRunsFace`]): Walk-forward lists the walk-forwards
//! with their own columns (the return on data the settings were not chosen on, the share of parts that made
//! money), Backtests lists every other run.

use vike_backtesthub_client::study::{RunStateWire, WireListedRun, WireRunList};
use vike_runs::RunKind;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::segmented::{self, ThemeSegment};
use vike_ui_theme::components::state::{self, ThemeEmptyPane};
use vike_ui_theme::components::table::{ThemeTableCell, ThemeTableColumn, data_table_cells};
use vike_ui_theme::components::{ThemeTokens, card};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

use crate::panes::home::{
    HOME_NEEDS_A_SERVER, StudioHomeServer, heading, kind_word, minute, money_ink, percent, quiet,
    signed_percent,
};

/// The Backtests page over a server that keeps no run of its kinds.
pub(crate) const BACKTESTS_NONE: &str =
    "No runs yet: every backtest, search and luck test you run is kept here.";

/// The Walk-forward page over a server that keeps no walk-forward.
pub(crate) const WALKFORWARDS_NONE: &str = "No walk-forwards yet: open a strategy and start one from its Run \
     button's menu. It tests the strategy on data its settings were not chosen on.";

/// Which of the two lists the pane draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioRunsFace {
    Backtests,
    Walkforward,
}

impl StudioRunsFace {
    /// Whether a run of `kind` is this face's.
    pub(crate) fn lists(self, kind: RunKind) -> bool {
        let walk = matches!(kind, RunKind::Walkforward | RunKind::CombinatorialWalkforward);
        walk == (self == StudioRunsFace::Walkforward)
    }

    /// The face's columns, in order.
    fn columns(self) -> &'static [ThemeTableColumn<'static>] {
        const fn column(
            title: &'static str,
            weight: f32,
            numeric: bool,
        ) -> ThemeTableColumn<'static> {
            // Half a count tile: narrower, a date or a percentage no longer reads.
            ThemeTableColumn { title, weight, min_w: studio::STAT_MIN_WIDTH / 2.0, numeric }
        }
        const BACKTESTS: [ThemeTableColumn<'static>; 8] = [
            column("Started (UTC)", 1.4, false),
            column("Strategy", 2.0, false),
            column("Type", 1.0, false),
            column("Market", 1.4, false),
            column("Return", 1.0, true),
            column("Drawdown", 1.0, true),
            column("Trades", 0.8, true),
            column("Win rate", 1.0, true),
        ];
        const WALKFORWARD: [ThemeTableColumn<'static>; 7] = [
            column("Started (UTC)", 1.4, false),
            column("Strategy", 2.0, false),
            column("Market", 1.4, false),
            column("Unseen return", 1.0, true),
            column("Made money", 1.0, true),
            column("Drawdown", 1.0, true),
            column("Trades", 0.8, true),
        ];
        match self {
            StudioRunsFace::Backtests => &BACKTESTS,
            StudioRunsFace::Walkforward => &WALKFORWARD,
        }
    }

    /// What column `column` of `run` holds: the number it sorts by (`None`: no number) and its text.
    fn value(self, column: usize, run: &WireListedRun) -> (Option<f64>, String) {
        let figures = &run.figures;
        let number = |value: Option<f64>, text: fn(f64) -> String| {
            (value, value.map_or_else(|| "–".to_string(), text))
        };
        let words = |text: String| (None, text);
        let title = self.columns()[column].title;
        match title {
            "Started (UTC)" => (
                run.started_ms.map(|ms| ms as f64),
                run.started_ms.map_or_else(|| "–".to_string(), minute),
            ),
            "Strategy" => words(run.strategy_file.clone().unwrap_or_else(|| "–".to_string())),
            "Type" => words(kind_word(run.kind, run.state).to_string()),
            "Market" => words(market_words(run)),
            "Return" | "Unseen return" => number(figures.total_return, signed_percent),
            "Made money" => number(figures.profitable_step_share, percent),
            "Drawdown" => number(figures.max_drawdown, percent),
            "Trades" => number(figures.n_trades.map(|n| n as f64), |n| format!("{n:.0}")),
            _ => number(figures.win_rate, percent),
        }
    }
}

/// The market a run read, short: its first series, and how many more.
fn market_words(run: &WireListedRun) -> String {
    match run.series.as_slice() {
        [] => "–".to_string(),
        [one] => format!("{} {}", one.venue, one.symbol),
        [first, rest @ ..] => format!("{} {} +{}", first.venue, first.symbol, rest.len()),
    }
}

/// The state filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioRunsState {
    #[default]
    All,
    Done,
    Running,
    Stopped,
}

impl StudioRunsState {
    fn holds(self, state: RunStateWire) -> bool {
        match self {
            StudioRunsState::All => true,
            StudioRunsState::Done => matches!(state, RunStateWire::Finished),
            StudioRunsState::Running => {
                matches!(
                    state,
                    RunStateWire::Queued | RunStateWire::Running | RunStateWire::Trading
                )
            }
            StudioRunsState::Stopped => matches!(state, RunStateWire::Stopped),
        }
    }
}

/// What the shell knows that the page shows.
#[derive(Debug, Clone, Copy)]
pub struct StudioRunsFacts<'a> {
    pub server: StudioHomeServer<'a>,
    /// The loaded page of the server's runs, or why it did not come; `None` until it answers.
    pub runs: Option<&'a Result<WireRunList, String>>,
    /// Why this connection lists no runs (its role, or a server that predates the list); `None`: it does.
    pub refused: Option<&'a str>,
    /// Whether the larger page was already asked for.
    pub all_asked: bool,
}

/// What a click on the page asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioRunsAction {
    /// Open the result page of the run at this index of the loaded list.
    Open(usize),
    /// Load the larger page of the list.
    LoadMore,
}

/// One list's own state: its filters and its order.
#[derive(Debug, Default)]
pub struct StudioRunsPane {
    /// A row is shown while its strategy file or its market contains this, letter case aside.
    pub search: String,
    pub state: StudioRunsState,
    /// The kind the Backtests face keeps; `None`: every kind.
    pub kind: Option<RunKind>,
    /// `(column, falling)` of the order on screen; `None`: the server's (newest first).
    pub sort: Option<(usize, bool)>,
}

impl StudioRunsPane {
    /// The rows of `runs` the face and the filters leave, in the order on screen, each with its index in
    /// `runs`.
    pub(crate) fn shown<'a>(
        &self,
        face: StudioRunsFace,
        runs: &'a [WireListedRun],
    ) -> Vec<(usize, &'a WireListedRun)> {
        let needle = self.search.trim().to_lowercase();
        let mut rows: Vec<(usize, &WireListedRun)> = runs
            .iter()
            .enumerate()
            .filter(|(_, run)| face.lists(run.kind) && self.state.holds(run.state))
            .filter(|(_, run)| self.kind.is_none_or(|kind| kind == run.kind))
            .filter(|(_, run)| {
                let file = run.strategy_file.as_deref().unwrap_or_default().to_lowercase();
                file.contains(&needle) || market_words(run).to_lowercase().contains(&needle)
            })
            .collect();
        if let Some((column, falling)) =
            self.sort.filter(|(column, _)| *column < face.columns().len())
        {
            rows.sort_by(|(_, a), (_, b)| {
                let (a, b) = (face.value(column, a), face.value(column, b));
                // A row with no number stands last whichever way the numbers run.
                match (a.0, b.0) {
                    (Some(x), Some(y)) if falling => y.total_cmp(&x),
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) if falling => b.1.cmp(&a.1),
                    (None, None) => a.1.cmp(&b.1),
                }
            });
        }
        rows
    }

    /// The page. Answers what a click asked for.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        face: StudioRunsFace,
        facts: StudioRunsFacts<'_>,
    ) -> Option<StudioRunsAction> {
        match facts.server {
            StudioHomeServer::NotConnected(why) => {
                state::view(
                    ui,
                    ThemeEmptyPane::Unreachable(&format!("{HOME_NEEDS_A_SERVER}\n\n{why}")),
                );
                return None;
            }
            StudioHomeServer::Checking => {
                state::view(ui, ThemeEmptyPane::Loading("Asking the backtest server…"));
                return None;
            }
            StudioHomeServer::Connected => {}
        }
        let (title, none) = match face {
            StudioRunsFace::Backtests => ("Your runs", BACKTESTS_NONE),
            StudioRunsFace::Walkforward => ("Your walk-forwards", WALKFORWARDS_NONE),
        };
        let mut action = None;
        card::card(ui, |ui| {
            heading(ui, title);
            match (facts.runs, facts.refused) {
                // A role that lists no runs reads why, in the place of the table.
                (_, Some(why)) => {
                    state::view(ui, ThemeEmptyPane::Empty(why));
                }
                (None, None) => {
                    state::view(ui, ThemeEmptyPane::Loading("Reading the runs…"));
                }
                (Some(Err(why)), None) => {
                    state::view(ui, ThemeEmptyPane::Unreachable(why));
                }
                (Some(Ok(list)), None) => {
                    if !list.runs.iter().any(|run| face.lists(run.kind)) {
                        quiet(ui, none);
                    } else {
                        action = self.table_ui(ui, face, list);
                    }
                    if list.total > list.runs.len() {
                        ui.add_space(space::SM);
                        quiet(
                            ui,
                            &format!(
                                "The newest {} of the server's {} runs are loaded.",
                                list.runs.len(),
                                list.total
                            ),
                        );
                        let more = ThemeButtonAction::secondary("Load more");
                        if !facts.all_asked && ui.add(more).clicked() {
                            action = Some(StudioRunsAction::LoadMore);
                        }
                    }
                }
            }
        });
        action
    }

    /// The filters, the count and the table. Answers the run whose row was clicked.
    fn table_ui(
        &mut self,
        ui: &mut egui::Ui,
        face: StudioRunsFace,
        list: &WireRunList,
    ) -> Option<StudioRunsAction> {
        let tk = ThemeTokens::of(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            let name = ui.label(icons::SEARCH.before(ui.style(), "Search")).id;
            let field =
                ThemeInputField { hint: "Strategy or market", ..ThemeInputField::default() };
            input::text(ui, &mut self.search, field).labelled_by(name);
            let state = |value, label, why| ThemeSegment { value, label, why };
            segmented::segmented(
                ui,
                &mut self.state,
                &[
                    state(StudioRunsState::All, "All", "Every run"),
                    state(StudioRunsState::Done, "Done", "Runs that finished"),
                    state(StudioRunsState::Running, "Running", "Runs waiting or running now"),
                    state(StudioRunsState::Stopped, "Stopped", "Runs that did not finish"),
                ],
            );
            if face == StudioRunsFace::Backtests {
                let kind = |value, label, why| ThemeSegment { value, label, why };
                segmented::segmented(
                    ui,
                    &mut self.kind,
                    &[
                        kind(None, "Every type", "Backtests, searches and luck tests"),
                        kind(Some(RunKind::Backtest), "Backtest", "One run over the data"),
                        kind(Some(RunKind::Paramscan), "Search", "Find better settings"),
                        kind(Some(RunKind::Permutation), "Luck test", "Was the result luck?"),
                    ],
                );
            }
        });
        let shown = self.shown(face, &list.runs);
        let of = list.runs.iter().filter(|run| face.lists(run.kind)).count();
        quiet(ui, &format!("{} of {of}", shown.len()));
        ui.add_space(space::SM);
        let id = match face {
            StudioRunsFace::Backtests => "studio-runs-backtests",
            StudioRunsFace::Walkforward => "studio-runs-walkforward",
        };
        let columns = face.columns();
        let clicked = data_table_cells(
            ui,
            id,
            columns,
            shown.len(),
            None,
            Some(&mut self.sort),
            |row, column| {
                let run = shown[row].1;
                let (_, text) = face.value(column, run);
                // Money: the return, in the market colour set's gain or loss ink.
                let ink = match columns[column].title {
                    "Return" | "Unseen return" => {
                        run.figures.total_return.map(|total| money_ink(&tk, total))
                    }
                    _ => None,
                };
                ThemeTableCell { text, ink }
            },
        )
        .clicked;
        clicked.and_then(|row| shown.get(row)).map(|(index, _)| StudioRunsAction::Open(*index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_runs::{RunDataSeries, RunFigures};

    fn run(kind: RunKind, file: &str, total: Option<f64>) -> WireListedRun {
        WireListedRun {
            run_id: format!("run-{file}"),
            kind,
            produced_by: None,
            state: RunStateWire::Finished,
            started_ms: Some(1_767_225_600_000),
            duration_ms: None,
            strategy_file: Some(file.to_string()),
            series: vec![RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT".into() }],
            interval_ms: None,
            from_ms: None,
            to_ms: None,
            units: None,
            figures: RunFigures { total_return: total, ..RunFigures::default() },
            tags: Vec::new(),
            baseline: false,
            has_report: true,
            has_source: false,
            manifest: None,
            documents: 0,
        }
    }

    fn files(rows: &[(usize, &WireListedRun)]) -> Vec<String> {
        rows.iter().map(|(_, run)| run.strategy_file.clone().unwrap_or_default()).collect()
    }

    /// A walk-forward is the Walk-forward face's and no other's; the search and the type filter cut the
    /// loaded rows.
    #[test]
    fn a_face_lists_its_own_kinds_and_the_filters_cut_the_loaded_rows() {
        let runs = [
            run(RunKind::Backtest, "trend.rhai", Some(0.1)),
            run(RunKind::Walkforward, "trend.rhai", Some(0.02)),
            run(RunKind::Paramscan, "mean.rs", None),
        ];
        let mut pane = StudioRunsPane::default();
        assert_eq!(pane.shown(StudioRunsFace::Backtests, &runs).len(), 2);
        let walks = pane.shown(StudioRunsFace::Walkforward, &runs);
        assert_eq!(walks.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [1]);
        pane.kind = Some(RunKind::Paramscan);
        assert_eq!(files(&pane.shown(StudioRunsFace::Backtests, &runs)), ["mean.rs"]);
        pane.kind = None;
        pane.search = " TREND ".to_string();
        assert_eq!(files(&pane.shown(StudioRunsFace::Backtests, &runs)), ["trend.rhai"]);
        pane.search.clear();
        pane.state = StudioRunsState::Running;
        assert!(pane.shown(StudioRunsFace::Backtests, &runs).is_empty());
    }

    /// A numeric head orders by the number, either way, and a run with no number stands last both ways.
    #[test]
    fn a_number_orders_the_rows_and_a_row_without_one_stands_last() {
        let runs = [
            run(RunKind::Backtest, "a", Some(-0.05)),
            run(RunKind::Backtest, "b", None),
            run(RunKind::Backtest, "c", Some(0.3)),
        ];
        let returns = 4;
        assert_eq!(StudioRunsFace::Backtests.columns()[returns].title, "Return");
        let mut pane = StudioRunsPane { sort: Some((returns, true)), ..StudioRunsPane::default() };
        assert_eq!(files(&pane.shown(StudioRunsFace::Backtests, &runs)), ["c", "a", "b"]);
        pane.sort = Some((returns, false));
        assert_eq!(files(&pane.shown(StudioRunsFace::Backtests, &runs)), ["a", "c", "b"]);
        pane.sort = None;
        assert_eq!(files(&pane.shown(StudioRunsFace::Backtests, &runs)), ["a", "b", "c"]);
    }
}
