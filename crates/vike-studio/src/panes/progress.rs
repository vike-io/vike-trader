//! The Progress and History tabs of the strategy page's right half (decision 0335): where the open
//! strategy stands, what to do next, what has been tried, and four checks to pass before trusting it.
//!
//! Nothing here computes or asks: every number is a field of the backtest server's runs list (decision
//! 0331), the page Home already holds (`crate::panes::home::StudioHomePane::runs`), cut to the runs of the
//! open file. A check the list cannot answer says "not run yet"; none carries a number the list did not.
//!
//! **A frame formats nothing.** [`progress_view`] words the file's runs once, when the list or the file
//! changes ([`StudioProgressPane`] keeps the answer under a stamp of what it read), and a frame draws those
//! words.

use std::hash::{Hash, Hasher};

use vike_backtesthub_client::study::{RunStateWire, WireListedRun, WireRunList};
use vike_runs::RunKind;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::steps::{ThemeStep, steps};
use vike_ui_theme::components::table::{ThemeTableCell, ThemeTableColumn, data_table_cells};
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card};
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

use crate::panes::home::{
    HOME_NEEDS_A_SERVER, heading, kind_word, minute, money_ink, percent, quiet, signed_percent,
};

/// How many of the file's runs "What has been tried" lists; the rest are under Backtests.
pub(crate) const TRIED_ROWS: usize = 6;

/// Fewer closed trades than this say little about a strategy: the first check's floor.
pub(crate) const ENOUGH_TRADES: u64 = 30;

/// A luck test passes when shuffled histories did as well no more often than this.
const LUCK_P_VALUE: f64 = 0.05;

/// A walk-forward passes when at least this share of its unseen parts made money.
const UNSEEN_SHARE: f64 = 0.5;

/// The History tab's button, and the line under a long "What has been tried".
pub(crate) const SHOW_THEM: &str = "Show them";

/// The History tab before any save of this visit.
pub(crate) const NOT_SAVED_THIS_VISIT: &str = "The file was not saved in this visit.";

/// The tabs over a strategy that has no run on the server.
pub(crate) const NO_RUNS_OF_IT: &str = "No saved runs of this strategy yet.";

/// The run setup a "What's next" button opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioProgressWay {
    Backtest,
    Walkforward,
    Luck,
}

impl StudioProgressWay {
    /// The button's words.
    pub(crate) fn words(self) -> &'static str {
        match self {
            StudioProgressWay::Backtest => "Set up a backtest",
            StudioProgressWay::Walkforward => "Set up a walk-forward",
            StudioProgressWay::Luck => "Set up a luck test",
        }
    }
}

/// What a click on either tab asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioProgressAction {
    /// Open the result page of the run at this index of the loaded list.
    OpenRun(usize),
    /// Open the run setup on this kind of run. Nothing starts.
    SetUp(StudioProgressWay),
    /// Open the Claude tab.
    OpenClaude,
    /// Open the Backtests list, filtered to this file.
    ShowRuns,
}

/// One of the four checks, worded.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StudioProgressCheck {
    pub title: &'static str,
    pub done: bool,
    /// What the runs list says of it, or that it was not run yet.
    pub says: String,
    /// The setup that runs it, while the list holds no run that answers it.
    pub way: Option<StudioProgressWay>,
}

/// The open file's runs, worded once.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StudioProgressView {
    /// How many of its runs the list holds.
    pub runs: usize,
    /// How many backtests, walk-forwards and luck tests, as text.
    pub counts: [String; 3],
    /// The newest [`TRIED_ROWS`]: the run's index in the list, its cells, and its return for the ink.
    pub tried: Vec<(usize, [String; 4], Option<f64>)>,
    pub checks: [StudioProgressCheck; 4],
    /// The History tab's sentence about the saved runs; empty with none.
    pub saved_runs: String,
}

/// Whether `run` is a walk-forward.
fn is_walk(run: &WireListedRun) -> bool {
    matches!(run.kind, RunKind::Walkforward | RunKind::CombinatorialWalkforward)
}

/// The runs of `file` in `runs` (newest first, as the list is), each with its index there. A strategy with
/// no file has none.
fn runs_of<'a>(
    runs: &'a [WireListedRun],
    file: &'a str,
) -> impl Iterator<Item = (usize, &'a WireListedRun)> + Clone {
    runs.iter()
        .enumerate()
        .filter(move |(_, run)| !file.is_empty() && run.strategy_file.as_deref() == Some(file))
}

/// The four checks over the FINISHED runs of the file, newest first.
fn checks(done: &[&WireListedRun]) -> [StudioProgressCheck; 4] {
    let backtests = || done.iter().filter(|run| run.kind == RunKind::Backtest);
    let trades = backtests().find_map(|run| run.figures.n_trades);
    let enough = match trades {
        None => StudioProgressCheck {
            title: "Enough trades to judge",
            done: false,
            says: "No backtest yet.".to_string(),
            way: Some(StudioProgressWay::Backtest),
        },
        Some(n) => {
            let done = n >= ENOUGH_TRADES;
            let short = format!(" Fewer than {ENOUGH_TRADES} say little.");
            StudioProgressCheck {
                title: "Enough trades to judge",
                done,
                says: format!(
                    "Last backtest: {n} trades.{}",
                    if done { "" } else { short.as_str() }
                ),
                way: None,
            }
        }
    };

    let mut places = Vec::new();
    for run in backtests() {
        let place = (run.series.as_slice(), run.from_ms, run.to_ms);
        if !places.contains(&place) {
            places.push(place);
        }
    }
    let elsewhere = StudioProgressCheck {
        title: "Tested on more than one market or period",
        done: places.len() > 1,
        says: match places.len() {
            0 => "No backtest yet.".to_string(),
            1 => "Every backtest so far read the same market and the same dates. Not run yet on \
                  another market or other dates."
                .to_string(),
            n => format!("Backtested on {n} different markets or periods."),
        },
        way: (places.len() < 2).then_some(StudioProgressWay::Backtest),
    };

    let unseen = match done.iter().find(|run| is_walk(run)) {
        None => StudioProgressCheck {
            title: "Holds on data it has not seen",
            done: false,
            says: "No walk-forward yet. It tests one unseen period after another.".to_string(),
            way: Some(StudioProgressWay::Walkforward),
        },
        Some(run) => match (run.figures.profitable_step_share, run.figures.total_return) {
            (Some(share), Some(total)) => {
                let done = total > 0.0 && share >= UNSEEN_SHARE;
                let rule = " It should make money in at least half of them and in all of them \
                            together.";
                StudioProgressCheck {
                    title: "Holds on data it has not seen",
                    done,
                    says: format!(
                        "{} of the unseen parts made money, {} joined.{}",
                        percent(share),
                        signed_percent(total),
                        if done { "" } else { rule }
                    ),
                    way: None,
                }
            }
            _ => StudioProgressCheck {
                title: "Holds on data it has not seen",
                done: false,
                says:
                    "A walk-forward was run, and the runs list carries no numbers of it. Open it \
                       under Walk-forward."
                        .to_string(),
                way: None,
            },
        },
    };

    let luck = match done.iter().find(|run| run.kind == RunKind::Permutation) {
        None => StudioProgressCheck {
            title: "It is not luck",
            done: false,
            says: "No luck test yet. It runs the strategy on shuffled price histories and shows \
                   whether the real result beats them."
                .to_string(),
            way: Some(StudioProgressWay::Luck),
        },
        Some(run) => match run.figures.p_value {
            Some(p) => {
                let done = p <= LUCK_P_VALUE;
                let rule = format!(" It should be {} or less.", percent(LUCK_P_VALUE));
                StudioProgressCheck {
                    title: "It is not luck",
                    done,
                    says: format!(
                        "Shuffled price histories did as well {} of the time.{}",
                        percent(p),
                        if done { "" } else { rule.as_str() }
                    ),
                    way: None,
                }
            }
            None => StudioProgressCheck {
                title: "It is not luck",
                done: false,
                says: "A luck test was run, and the runs list carries no verdict of it. Open it \
                       under Backtests."
                    .to_string(),
                way: None,
            },
        },
    };
    [enough, elsewhere, unseen, luck]
}

/// The runs of `file` in `runs`, worded: the counts, the newest rows, the four checks and History's
/// sentence. Every number is the list's own; an absent one reads as a dash.
pub(crate) fn progress_view(runs: &[WireListedRun], file: &str) -> StudioProgressView {
    let mine = runs_of(runs, file);
    let count = |holds: fn(&WireListedRun) -> bool| {
        mine.clone().filter(|(_, run)| holds(run)).count().to_string()
    };
    let dash = || "–".to_string();
    let tried = mine
        .clone()
        .take(TRIED_ROWS)
        .map(|(index, run)| {
            let figures = &run.figures;
            // The day alone: with the minute the cell is cut in the half-width panel.
            let mut started = run.started_ms.map_or_else(dash, minute);
            started.truncate(10);
            let cells = [
                format!("{}, {started}", kind_word(run.kind, run.state)),
                figures.total_return.map_or_else(dash, signed_percent),
                figures.max_drawdown.map_or_else(dash, percent),
                figures.n_trades.map_or_else(dash, |n| n.to_string()),
            ];
            (index, cells, figures.total_return)
        })
        .collect();
    let finished: Vec<&WireListedRun> = mine
        .clone()
        .map(|(_, run)| run)
        .filter(|run| matches!(run.state, RunStateWire::Finished))
        .collect();
    let n = mine.clone().count();
    let newest = mine.clone().find_map(|(_, run)| run.started_ms);
    let saved_runs = match (n, newest) {
        (0, _) => String::new(),
        (1, Some(ms)) => format!("1 saved run, from {} UTC.", minute(ms)),
        (n, Some(ms)) => format!("{n} saved runs, the newest from {} UTC.", minute(ms)),
        (1, None) => "1 saved run.".to_string(),
        (n, None) => format!("{n} saved runs."),
    };
    StudioProgressView {
        runs: n,
        counts: [
            count(|run| run.kind == RunKind::Backtest),
            count(is_walk),
            count(|run| run.kind == RunKind::Permutation),
        ],
        tried,
        checks: checks(&finished),
        saved_runs,
    }
}

/// A stamp of everything [`progress_view`] reads of `file`'s runs: equal stamps are the same words.
fn stamp(runs: &[WireListedRun], file: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut hasher);
    for (index, run) in runs_of(runs, file) {
        let figures = &run.figures;
        index.hash(&mut hasher);
        run.run_id.hash(&mut hasher);
        std::mem::discriminant(&run.kind).hash(&mut hasher);
        std::mem::discriminant(&run.state).hash(&mut hasher);
        (run.started_ms, run.from_ms, run.to_ms, figures.n_trades).hash(&mut hasher);
        for series in &run.series {
            (&series.venue, &series.symbol).hash(&mut hasher);
        }
        for number in [
            figures.total_return,
            figures.max_drawdown,
            figures.profitable_step_share,
            figures.p_value,
        ] {
            number.map(f64::to_bits).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// What the shell knows that the two tabs show.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StudioProgressFacts<'a> {
    /// The open strategy's file on the server; empty while it has none.
    pub file: &'a str,
    /// Why the backtest server is not connected; `None`: it is.
    pub unreachable: Option<&'a str>,
    /// The loaded page of the server's runs, or why it did not come; `None` until it answers.
    pub runs: Option<&'a Result<WireRunList, String>>,
    /// Why this connection lists no runs; `None`: it does.
    pub refused: Option<&'a str>,
    /// Whether the open strategy is saved, backtested and checked: the header's steps.
    pub steps: [bool; 3],
    /// The saves of this visit, oldest first, each as the server answered it.
    pub saves: &'a [String],
}

/// The two tabs' kept words.
#[derive(Debug, Default)]
pub(crate) struct StudioProgressPane {
    /// [`progress_view`]'s answer with the [`stamp`] it was made under.
    view: Option<(u64, StudioProgressView)>,
}

impl StudioProgressPane {
    /// The words of `file`'s runs in `list`: made again only when what they read moved.
    pub(crate) fn view(&mut self, list: &[WireListedRun], file: &str) -> &StudioProgressView {
        let now = stamp(list, file);
        if !matches!(&self.view, Some((held, _)) if *held == now) {
            self.view = None;
        }
        &self.view.get_or_insert_with(|| (now, progress_view(list, file))).1
    }

    /// The runs list's words where it is to hand; else the reason is drawn in its place and `None` answers.
    fn listed(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioProgressFacts<'_>,
    ) -> Option<&StudioProgressView> {
        match (facts.unreachable, facts.refused, facts.runs) {
            (Some(why), _, _) => quiet(ui, &format!("{HOME_NEEDS_A_SERVER}\n\n{why}")),
            (None, Some(why), _) => quiet(ui, why),
            (None, None, None) => quiet(ui, "Reading your runs…"),
            (None, None, Some(Err(why))) => {
                let words = format!("Your runs did not load: {why}");
                ui.colored_label(ThemeStatus::Warning.color(), words);
            }
            (None, None, Some(Ok(list))) => return Some(self.view(&list.runs, facts.file)),
        }
        None
    }

    /// **The Progress tab**: the stage, what's next (one sentence, one button that only opens the place to
    /// act), what has been tried (a row opens its result) and the four checks.
    pub(crate) fn progress_ui(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioProgressFacts<'_>,
    ) -> Option<StudioProgressAction> {
        let tk = ThemeTokens::of(ui.ctx());
        let [written, backtested, checked] = facts.steps;
        let stage = match (written, backtested, checked) {
            (_, _, true) => "Checked",
            (_, true, false) => "Backtested",
            (true, false, false) => "Written",
            (false, false, false) => "Not saved yet",
        };
        card::card(ui, |ui| {
            heading(ui, stage);
            steps(
                ui,
                &[
                    ThemeStep { label: "Written", done: written },
                    ThemeStep { label: "Backtested", done: backtested },
                    ThemeStep { label: "Checked", done: checked },
                ],
            );
        });
        ui.add_space(space::SM);
        let view = self.listed(ui, facts)?;
        let mut action = None;
        let [backtests, walks, lucks] = &view.counts;
        card::stat_row(
            ui,
            studio::STAT_MIN_WIDTH / 2.0,
            &[
                (backtests.as_str(), "Backtests", ""),
                (walks.as_str(), "Walk-forwards", ""),
                (lucks.as_str(), "Luck tests", ""),
            ],
        );

        ui.add_space(space::LG);
        heading(ui, "What's next");
        let next = view.checks.iter().find(|check| check.way.is_some());
        let passed = view.checks.iter().all(|check| check.done);
        card::card(ui, |ui| {
            let (title, says, button) = match (backtested, next) {
                (false, _) => (
                    "Run a first backtest",
                    "One run with costs. It shows whether the rules trade at all.",
                    Some(StudioProgressAction::SetUp(StudioProgressWay::Backtest)),
                ),
                (true, Some(check)) => {
                    (check.title, check.says.as_str(), check.way.map(StudioProgressAction::SetUp))
                }
                (true, None) if passed => {
                    ("Every check is done", "All four checks below passed.", None)
                }
                (true, None) => (
                    "Change something and test again",
                    "Every check has been run, and not all of them passed. Claude can read the \
                     numbers with you.",
                    Some(StudioProgressAction::OpenClaude),
                ),
            };
            ui.strong(title);
            quiet(ui, says);
            let words = match button {
                Some(StudioProgressAction::SetUp(way)) => way.words(),
                _ => "Open Claude",
            };
            if let Some(asked) = button
                && ui
                    .add(ThemeButtonAction::secondary(words))
                    .on_hover_text(
                        "Opens the place to act. Nothing runs until you press Run there.",
                    )
                    .clicked()
            {
                action = Some(asked);
            }
        });

        if !view.tried.is_empty() {
            ui.add_space(space::LG);
            heading(ui, "What has been tried");
            if let Some(row) = tried_table(ui, &tk, view) {
                action = Some(StudioProgressAction::OpenRun(row));
            }
            if view.runs > TRIED_ROWS {
                ui.horizontal_wrapped(|ui| {
                    quiet(ui, &view.saved_runs);
                    if ui.link(SHOW_THEM).on_hover_text("All of them, under Backtests").clicked() {
                        action = Some(StudioProgressAction::ShowRuns);
                    }
                });
            }
        }

        ui.add_space(space::LG);
        heading(ui, "Before you trust it");
        for check in &view.checks {
            card::card(ui, |ui| {
                steps(ui, &[ThemeStep { label: check.title, done: check.done }]);
                quiet(ui, &check.says);
            });
        }
        action
    }

    /// **The History tab**: the saves of this visit, then the file's saved runs and the way to their list.
    pub(crate) fn history_ui(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioProgressFacts<'_>,
    ) -> Option<StudioProgressAction> {
        heading(ui, "Saved in this visit");
        card::card(ui, |ui| {
            if facts.saves.is_empty() {
                quiet(ui, NOT_SAVED_THIS_VISIT);
            }
            // The newest save first.
            for save in facts.saves.iter().rev() {
                ui.label(save);
            }
        });
        ui.add_space(space::LG);
        heading(ui, "Saved runs");
        let mut action = None;
        if let Some(view) = self.listed(ui, facts) {
            card::card(ui, |ui| {
                if view.runs == 0 {
                    quiet(ui, NO_RUNS_OF_IT);
                    return;
                }
                ui.label(&view.saved_runs);
                quiet(ui, "Each is kept on the server with its numbers.");
                if ui
                    .add(ThemeButtonAction::secondary(SHOW_THEM))
                    .on_hover_text("The Backtests list, cut to this strategy")
                    .clicked()
                {
                    action = Some(StudioProgressAction::ShowRuns);
                }
            });
        }
        action
    }
}

/// "What has been tried": the newest runs of the file as a table. Answers the list index of a clicked row.
fn tried_table(ui: &mut egui::Ui, tk: &ThemeTokens, view: &StudioProgressView) -> Option<usize> {
    const fn column(title: &'static str, weight: f32, numeric: bool) -> ThemeTableColumn<'static> {
        // A quarter of a count tile: the weights share the panel, this floor only holds a column open.
        ThemeTableColumn { title, weight, min_w: studio::STAT_MIN_WIDTH / 4.0, numeric }
    }
    const COLUMNS: [ThemeTableColumn<'static>; 4] = [
        column("Run, day (UTC)", 2.6, false),
        column("Return", 1.0, true),
        column("Drawdown", 1.0, true),
        column("Trades", 0.8, true),
    ];
    let clicked = data_table_cells(
        ui,
        "studio-progress-tried",
        &COLUMNS,
        view.tried.len(),
        None,
        None,
        |row, column| {
            let (_, cells, total) = &view.tried[row];
            // Money: the return, in the market colour set's gain or loss ink.
            let ink = total.filter(|_| column == 1).map(|total| money_ink(tk, total));
            ThemeTableCell { text: cells[column].clone(), ink }
        },
    )
    .clicked;
    clicked.and_then(|row| view.tried.get(row)).map(|(index, ..)| *index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_runs::{RunDataSeries, RunFigures};

    fn run(kind: RunKind, file: &str, figures: RunFigures) -> WireListedRun {
        WireListedRun {
            run_id: format!("run-{file}-{kind:?}"),
            kind,
            produced_by: None,
            state: RunStateWire::Finished,
            started_ms: Some(1_767_225_600_000),
            duration_ms: None,
            strategy_file: Some(file.to_string()),
            series: vec![RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT".into() }],
            interval_ms: None,
            from_ms: Some(1),
            to_ms: Some(2),
            units: None,
            figures,
            tags: Vec::new(),
            baseline: false,
            has_report: true,
            has_source: false,
            manifest: None,
            documents: 0,
        }
    }

    fn backtest(file: &str, trades: u64) -> WireListedRun {
        let figures = RunFigures {
            total_return: Some(0.1),
            max_drawdown: Some(0.05),
            n_trades: Some(trades),
            ..RunFigures::default()
        };
        run(RunKind::Backtest, file, figures)
    }

    /// A file with no run: nothing tried, every check says it was not run yet and offers its setup, and no
    /// other file's run is counted.
    #[test]
    fn a_file_with_no_run_reads_not_run_yet_on_every_check() {
        let runs = [backtest("other.rhai", 99)];
        let view = progress_view(&runs, "mine.rhai");
        assert_eq!((view.runs, view.tried.len()), (0, 0));
        assert_eq!(view.counts, ["0", "0", "0"]);
        assert!(view.saved_runs.is_empty());
        for check in &view.checks {
            assert!(!check.done && check.way.is_some(), "{check:?}");
            assert!(check.says.starts_with("No "), "{}", check.says);
        }
        // A strategy that names no file owns no run, not even one whose row names none.
        let mut nameless = backtest("", 99);
        nameless.strategy_file = None;
        assert_eq!(progress_view(&[nameless], "").runs, 0);
    }

    /// Each check reads its own run of the list: the trade floor, a second market or period, the
    /// walk-forward's share and return, the luck test's p-value. A number the list lacks is never made up.
    #[test]
    fn each_check_is_done_only_when_the_list_says_so() {
        let file = "mine.rhai";
        let few = backtest(file, ENOUGH_TRADES - 1);
        let view = progress_view(std::slice::from_ref(&few), file);
        let [enough, elsewhere, unseen, luck] = &view.checks;
        assert!(!enough.done && enough.way.is_none(), "it ran, and closed too few: {enough:?}");
        assert!(enough.says.contains("29 trades"), "{}", enough.says);
        assert!(!elsewhere.done && elsewhere.says.contains("Not run yet"), "{elsewhere:?}");
        assert!(!unseen.done && !luck.done);
        assert_eq!(view.tried[0].1, ["Backtest, 2026-01-01", "+10.00%", "5.00%", "29"]);

        let mut other_dates = backtest(file, ENOUGH_TRADES);
        other_dates.to_ms = Some(3);
        let walk = |share, total| {
            let figures = RunFigures {
                total_return: Some(total),
                profitable_step_share: Some(share),
                ..RunFigures::default()
            };
            run(RunKind::Walkforward, file, figures)
        };
        let lucky =
            |p| run(RunKind::Permutation, file, RunFigures { p_value: p, ..RunFigures::default() });
        let runs = [other_dates.clone(), few.clone(), walk(0.75, 0.04), lucky(Some(0.03))];
        let view = progress_view(&runs, file);
        assert!(view.checks.iter().all(|check| check.done && check.way.is_none()), "{view:?}");
        assert_eq!(view.counts, ["2", "1", "1"]);
        assert!(view.saved_runs.starts_with("4 saved runs"), "{}", view.saved_runs);

        let runs = [other_dates, walk(0.25, 0.04), lucky(None)];
        let [_, _, unseen, luck] = progress_view(&runs, file).checks;
        assert!(!unseen.done && unseen.says.contains("25.00%"), "{unseen:?}");
        assert!(!luck.done && luck.says.contains("no verdict"), "no p-value, no verdict: {luck:?}");
        let [.., luck] = progress_view(&[lucky(Some(0.4))], file).checks;
        assert!(!luck.done && luck.says.contains("40.00%"), "{luck:?}");

        // A run that did not finish answers no check.
        let mut stopped = backtest(file, 500);
        stopped.state = RunStateWire::Stopped;
        let [enough, ..] = progress_view(&[stopped], file).checks;
        assert!(!enough.done && enough.way.is_some(), "{enough:?}");
    }

    /// The words are made once per list: the same list keeps them, a moved number or another file remakes
    /// them.
    #[test]
    fn the_words_are_made_again_only_when_the_runs_move() {
        let file = "mine.rhai";
        let mut runs = vec![backtest(file, 40)];
        let mut pane = StudioProgressPane::default();
        assert_eq!(pane.view(&runs, file).tried[0].1[3], "40");
        // A mark on the kept words: it stays while they are kept and goes when they are made again.
        pane.view.as_mut().expect("made").1.runs = 77;
        assert_eq!(pane.view(&runs, file).runs, 77, "the same list keeps its words");
        runs[0].figures.n_trades = Some(41);
        let view = pane.view(&runs, file);
        assert_eq!((view.runs, view.tried[0].1[3].as_str()), (1, "41"));
        assert_eq!(pane.view(&runs, "other.rhai").runs, 0);
    }
}
