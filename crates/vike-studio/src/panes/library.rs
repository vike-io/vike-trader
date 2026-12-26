//! The Library page of the Studio's pages shell: the example strategies of the backtest server's library,
//! one card each, and Home's "Start from an example" cards, which are the same card.
//!
//! **The examples are the server's strategy catalogue** (`WireStrategyCatalog::templates`: the library's
//! files marked `starter = true`, each with its text), so a card's description is read from text already
//! here and the page asks the server nothing of its own.
//!
//! **A card's numbers are the USER'S OWN last backtest of that example**, found in the loaded runs list by
//! the example file's path ([`example_run`]); an example the user has not run reads [`NOT_TESTED`]. The
//! server tests no library of its own yet (decision 0331's verdicts 4 and 5 are not built), and nothing here
//! reads a result from anywhere else. Nothing here computes: a number is a field of the server's row.
//!
//! The pane holds the search, the sort and the folder choice and draws the cards; `StudioState` hands the
//! answers in and acts on a click (`crate::studio::library_page`), as for every pane.
//!
//! shortcut: the cards are the catalogue's starters, not every file of the library: the server's file list
//! does not say which files are the library's. List them all once it answers an owner.
//!
//! shortcut: a card's run is looked for in the LOADED page of the runs list (the newest rows), so an example
//! last run long ago reads "Not tested yet" until "Load more" on the Backtests page. Ask the list filtered by
//! file when that matters.

use vike_backtesthub_client::study::{RunStateWire, WireListedRun, WireRunList};
use vike_runs::RunKind;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::segmented::{self, ThemeSegment};
use vike_ui_theme::components::state::{self, ThemeEmptyPane};
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card, chip};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;

use crate::panes::home::{figure, heading, percent, quiet, signed_percent};
use crate::panes::saved::equity_sparkline_sized;
use crate::panes::strategies::language_word;

/// What a card says of an example the user has not run.
pub(crate) const NOT_TESTED: &str = "Not tested yet";

/// The page's first line.
pub(crate) const LIBRARY_TITLE: &str = "Example strategies";

/// The sentence under it: what an example is and what a card's numbers are.
const LIBRARY_INTRO: &str = "Each one is a file of the server's strategy library. Open one to read its code \
     and run it; nothing is copied until you press Save to my strategies. The numbers on a card are your own \
     last backtest of that example.";

/// The page over a server whose library offers no example.
pub(crate) const LIBRARY_NONE: &str = "This backtest server's library offers no example strategy.";

/// The order of the cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioLibrarySort {
    #[default]
    BestReturn,
    SmallestDrawdown,
    MostTrades,
    Name,
}

/// What a click on the page asks of the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioLibraryAction {
    /// Open this example on the strategy page; `run` is the index, in the loaded runs list, of the user's
    /// last backtest of it, whose result the page then opens on.
    Open { file: String, run: Option<usize> },
}

/// What the shell knows that the page shows.
#[derive(Debug, Clone, Copy)]
pub struct StudioLibraryFacts<'a> {
    /// The server's examples, `(path under the library, text)`, or why there are none to show.
    pub examples: Result<&'a [(String, String)], &'a str>,
    /// The newest page of the server's runs, where it came.
    pub runs: Option<&'a WireRunList>,
}

/// One card: an example and the user's last backtest of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StudioExample<'a> {
    pub(crate) file: &'a str,
    pub(crate) code: &'a str,
    /// Its row of the runs list and that row's index.
    pub(crate) run: Option<(usize, &'a WireListedRun)>,
}

/// The Library page's own state.
#[derive(Debug, Default)]
pub struct StudioLibraryPane {
    /// The search text: a card is shown while its path or its description contains it, letter case aside.
    pub search: String,
    pub sort: StudioLibrarySort,
    /// The folder whose cards are shown; `None` shows every folder's.
    pub folder: Option<String>,
}

impl StudioLibraryPane {
    /// The cards the search and the folder leave, in the sort's order. An example with a result stands
    /// before one without, under every order but Name; ties and the untested go by name.
    pub(crate) fn shown<'a>(
        &self,
        examples: &'a [(String, String)],
        runs: Option<&'a WireRunList>,
    ) -> Vec<StudioExample<'a>> {
        let needle = self.search.trim().to_lowercase();
        let mut cards: Vec<StudioExample<'a>> = examples
            .iter()
            .filter(|(file, _)| {
                self.folder.as_deref().is_none_or(|folder| folder == folder_of(file))
            })
            .filter(|(file, code)| {
                file.to_lowercase().contains(&needle)
                    || about_of(code).to_lowercase().contains(&needle)
            })
            .map(|(file, code)| StudioExample { file, code, run: example_run(runs, file) })
            .collect();
        // The number a card is ranked by, smaller first; `None` for an untested card and under Name.
        let rank = |card: &StudioExample<'_>| -> Option<f64> {
            let figures = &card.run?.1.figures;
            match self.sort {
                StudioLibrarySort::BestReturn => figures.total_return.map(|v| -v),
                StudioLibrarySort::SmallestDrawdown => figures.max_drawdown,
                StudioLibrarySort::MostTrades => figures.n_trades.map(|n| -(n as f64)),
                StudioLibrarySort::Name => None,
            }
        };
        cards.sort_by(|a, b| {
            let by_rank = match (rank(a), rank(b)) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            };
            by_rank.then_with(|| a.file.cmp(b.file))
        });
        cards
    }

    /// The page. Answers what a click asked for.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioLibraryFacts<'_>,
    ) -> Option<StudioLibraryAction> {
        heading(ui, LIBRARY_TITLE);
        quiet(ui, LIBRARY_INTRO);
        ui.add_space(space::SM);
        let examples = match facts.examples {
            Err(why) => {
                state::view(ui, ThemeEmptyPane::Unreachable(why));
                return None;
            }
            Ok([]) => {
                state::view(ui, ThemeEmptyPane::Empty(LIBRARY_NONE));
                return None;
            }
            Ok(examples) => examples,
        };
        ui.horizontal_wrapped(|ui| {
            let name = ui.label(icons::SEARCH.before(ui.style(), "Search")).id;
            let field = ThemeInputField {
                hint: "Name, for example breakout",
                ..ThemeInputField::default()
            };
            input::text(ui, &mut self.search, field).labelled_by(name);
            ui.label(egui::RichText::new("Sort by").weak());
            let segment = |value, label, why| ThemeSegment { value, label, why };
            segmented::segmented(
                ui,
                &mut self.sort,
                &[
                    segment(StudioLibrarySort::BestReturn, "Best return", "Your best result first"),
                    segment(
                        StudioLibrarySort::SmallestDrawdown,
                        "Smallest drawdown",
                        "Your shallowest fall first",
                    ),
                    segment(StudioLibrarySort::MostTrades, "Most trades", "Your busiest first"),
                    segment(StudioLibrarySort::Name, "Name", "By the file's path"),
                ],
            );
        });
        self.folders_ui(ui, examples);
        let shown = self.shown(examples, facts.runs);
        quiet(ui, &format!("{} of {} shown", shown.len(), examples.len()));
        ui.add_space(space::SM);
        let mut action = None;
        let columns = card_columns(ui, studio::STAT_MIN_WIDTH * 2.0);
        for row in shown.chunks(columns) {
            ui.columns(columns, |cells| {
                for (cell, example) in cells.iter_mut().zip(row) {
                    if example_card(cell, example) {
                        action = Some(StudioLibraryAction::Open {
                            file: example.file.to_string(),
                            run: example.run.map(|(index, _)| index),
                        });
                    }
                }
            });
            ui.add_space(space::SM);
        }
        action
    }

    /// The folder choice: All, then each folder of the examples with its count. A folder the examples no
    /// longer hold is dropped.
    fn folders_ui(&mut self, ui: &mut egui::Ui, examples: &[(String, String)]) {
        let mut folders: Vec<(&str, usize)> = Vec::new();
        for (file, _) in examples {
            let folder = folder_of(file);
            match folders.iter_mut().find(|(name, _)| *name == folder) {
                Some((_, n)) => *n += 1,
                None => folders.push((folder, 1)),
            }
        }
        if self.folder.as_deref().is_some_and(|picked| folders.iter().all(|(f, _)| *f != picked)) {
            self.folder = None;
        }
        if folders.len() < 2 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            // A pill that does not fit goes to the next row whole, never broken inside its own border.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let all = ThemeButtonAction::secondary(format!("All {}", examples.len()))
                .selected(self.folder.is_none());
            if ui.add(all).clicked() {
                self.folder = None;
            }
            for (folder, n) in folders {
                let on = self.folder.as_deref() == Some(folder);
                let pill = ThemeButtonAction::secondary(format!("{} {n}", folder_word(folder)))
                    .selected(on);
                if ui.add(pill).clicked() {
                    self.folder = (!on).then(|| folder.to_string());
                }
            }
        });
    }
}

/// How many cards of at least `min_width` fit a row of the width left, one at least.
pub(crate) fn card_columns(ui: &egui::Ui, min_width: f32) -> usize {
    let gap = ui.spacing().item_spacing.x;
    (((ui.available_width() + gap) / (min_width + gap)).floor() as usize).max(1)
}

/// One example's card, the whole of it one click target: its folder and language, its name, the first line
/// of its description, then the user's last backtest of it (the curve and three numbers) or [`NOT_TESTED`].
/// Every card is the same height, tested or not. Answers whether it was clicked.
pub(crate) fn example_card(ui: &mut egui::Ui, example: &StudioExample<'_>) -> bool {
    let tk = ThemeTokens::of(ui.ctx());
    let file = example.file;
    let name = file.rsplit_once('/').map_or(file, |(_, name)| name);
    card::clickable(ui, &format!("Open the example {file}"), |ui| {
        ui.horizontal(|ui| {
            chip::badge(ui, folder_word(folder_of(file)), ThemeStatus::Muted);
            ui.label(egui::RichText::new(language_word(file)).weak());
        });
        ui.label(egui::RichText::new(name).font(tk.mono(ThemeTextRole::Strong)));
        let about = match about_of(example.code) {
            about if about.is_empty() => "The file has no description.".to_string(),
            about => about,
        };
        ui.add(
            egui::Label::new(egui::RichText::new(about).color(tk.theme.text_secondary)).truncate(),
        );
        let size = egui::vec2(ui.available_width(), studio::SPARKLINE_SIZE.y * 2.0);
        let figures = example.run.map(|(_, run)| &run.figures);
        match figures {
            Some(figures) => {
                let curve: Vec<f64> = figures.curve.iter().map(|&v| f64::from(v)).collect();
                equity_sparkline_sized(ui, &curve, size);
            }
            None => {
                ui.allocate_ui(size, |ui| {
                    ui.set_min_size(size);
                    quiet(ui, NOT_TESTED);
                });
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XL;
            let total = figures.and_then(|f| f.total_return);
            figure(ui, &tk, "Return", total.map(signed_percent), total);
            let drawdown = figures.and_then(|f| f.max_drawdown);
            figure(ui, &tk, "Max drawdown", drawdown.map(percent), None);
            let trades = figures.and_then(|f| f.n_trades);
            figure(ui, &tk, "Trades", trades.map(|n| n.to_string()), None);
        });
    })
    .clicked()
}

/// The user's last finished backtest of the example `file` that carries a return, with its index in the list
/// (the list is newest first). A run of an EDITED example is a draft's, of another path, and is not this.
pub(crate) fn example_run<'a>(
    runs: Option<&'a WireRunList>,
    file: &str,
) -> Option<(usize, &'a WireListedRun)> {
    runs?.runs.iter().enumerate().find(|(_, run)| {
        run.strategy_file.as_deref() == Some(file)
            && run.kind == RunKind::Backtest
            && run.state == RunStateWire::Finished
            && run.figures.total_return.is_some()
    })
}

/// The folder of a library path: everything before its last `/`, empty for a file at the top.
pub(crate) fn folder_of(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// A folder as a chip words it: the top of the library has no name of its own.
fn folder_word(folder: &str) -> &str {
    if folder.is_empty() { "library" } else { folder }
}

/// An example's description: the first paragraph of its leading comment block, on one line, without the
/// `name — ` it may open with. Empty when the file opens with no comment.
pub(crate) fn about_of(code: &str) -> String {
    let words: Vec<&str> = code
        .lines()
        .map_while(|line| line.trim_start().strip_prefix("//"))
        .map(str::trim)
        .take_while(|line| !line.is_empty() && !line.starts_with("```"))
        .collect();
    let about = words.join(" ");
    match about.split_once(" — ") {
        Some((name, rest)) if !name.contains(' ') => rest.to_string(),
        _ => about,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_runs::RunFigures;

    fn run(file: &str, total_return: f64, max_drawdown: f64, n_trades: u64) -> WireListedRun {
        WireListedRun {
            run_id: format!("run-of-{file}"),
            kind: RunKind::Backtest,
            produced_by: None,
            state: RunStateWire::Finished,
            started_ms: None,
            duration_ms: None,
            strategy_file: Some(file.to_string()),
            series: Vec::new(),
            interval_ms: None,
            from_ms: None,
            to_ms: None,
            units: None,
            figures: RunFigures {
                total_return: Some(total_return),
                max_drawdown: Some(max_drawdown),
                n_trades: Some(n_trades),
                ..RunFigures::default()
            },
            tags: Vec::new(),
            baseline: false,
            has_report: true,
            has_source: false,
            manifest: None,
            documents: 0,
        }
    }

    fn examples() -> Vec<(String, String)> {
        ["trend/a.rhai", "trend/b.rhai", "breakout/c.rhai", "d.rhai"]
            .into_iter()
            .map(|file| {
                (file.to_string(), format!("// {file} — an example\n//\n// more\nlet x = 1;"))
            })
            .collect()
    }

    fn files(cards: &[StudioExample<'_>]) -> Vec<String> {
        cards.iter().map(|card| card.file.to_string()).collect()
    }

    /// **A card finds the user's own run by the example's path**: the newest finished backtest of that
    /// file, with its index; a walk-forward of it, an unfinished run and another file's run are not it.
    #[test]
    fn a_card_finds_the_newest_finished_backtest_of_its_file() {
        let mut walk = run("trend/a.rhai", 0.9, 0.1, 1);
        walk.kind = RunKind::Walkforward;
        let mut running = run("trend/a.rhai", 0.8, 0.1, 1);
        running.state = RunStateWire::Running;
        let list = WireRunList {
            runs: vec![
                walk,
                running,
                run("trend/b.rhai", 0.5, 0.1, 1),
                run("trend/a.rhai", 0.2, 0.1, 3),
                run("trend/a.rhai", 0.1, 0.1, 4),
            ],
            ..WireRunList::default()
        };
        let (index, found) = example_run(Some(&list), "trend/a.rhai").expect("its run");
        assert_eq!((index, found.figures.n_trades), (3, Some(3)));
        assert!(example_run(Some(&list), "breakout/c.rhai").is_none(), "never run: no result");
        assert!(example_run(None, "trend/a.rhai").is_none(), "no list: no result");
    }

    /// **The sort order**: under each number the tested cards come first in that number's order and the
    /// untested follow by name; Name orders every card by its path.
    #[test]
    fn the_sort_puts_tested_cards_first_in_its_order_and_the_rest_by_name() {
        let examples = examples();
        let list = WireRunList {
            runs: vec![
                run("trend/a.rhai", 0.10, 0.30, 5),
                run("trend/b.rhai", 0.40, 0.20, 9),
                run("d.rhai", -0.05, 0.02, 7),
            ],
            ..WireRunList::default()
        };
        let mut pane = StudioLibraryPane::default();
        let order = |pane: &StudioLibraryPane| files(&pane.shown(&examples, Some(&list)));
        assert_eq!(pane.sort, StudioLibrarySort::BestReturn);
        assert_eq!(order(&pane), ["trend/b.rhai", "trend/a.rhai", "d.rhai", "breakout/c.rhai"]);
        pane.sort = StudioLibrarySort::SmallestDrawdown;
        assert_eq!(order(&pane), ["d.rhai", "trend/b.rhai", "trend/a.rhai", "breakout/c.rhai"]);
        pane.sort = StudioLibrarySort::MostTrades;
        assert_eq!(order(&pane), ["trend/b.rhai", "d.rhai", "trend/a.rhai", "breakout/c.rhai"]);
        pane.sort = StudioLibrarySort::Name;
        assert_eq!(order(&pane), ["breakout/c.rhai", "d.rhai", "trend/a.rhai", "trend/b.rhai"]);
        // With no runs list every card is untested: the order is the name's under every sort.
        pane.sort = StudioLibrarySort::BestReturn;
        assert_eq!(files(&pane.shown(&examples, None)), order_by_name(&examples));
    }

    fn order_by_name(examples: &[(String, String)]) -> Vec<String> {
        let mut names: Vec<String> = examples.iter().map(|(file, _)| file.clone()).collect();
        names.sort();
        names
    }

    /// The search reads the path and the description, letter case aside; the folder choice keeps one folder.
    #[test]
    fn the_search_and_the_folder_narrow_the_cards() {
        let mut examples = examples();
        examples[2].1 = "// c — buys the Donchian channel\nlet x = 1;".to_string();
        let mut pane = StudioLibraryPane { search: " DONCHIAN ".to_string(), ..Default::default() };
        assert_eq!(files(&pane.shown(&examples, None)), ["breakout/c.rhai"]);
        pane.search.clear();
        pane.folder = Some("trend".to_string());
        assert_eq!(files(&pane.shown(&examples, None)), ["trend/a.rhai", "trend/b.rhai"]);
        pane.folder = Some(String::new());
        assert_eq!(files(&pane.shown(&examples, None)), ["d.rhai"], "the top of the library");
    }

    /// A description is the first paragraph of the leading comment, without the file's own name in front
    /// and without the header's fenced block.
    #[test]
    fn a_description_is_the_first_comment_paragraph() {
        let code =
            "// sma_cross — the classic crossover,\n// long or flat.\n//\n// More.\nlet a = 1;";
        assert_eq!(about_of(code), "the classic crossover, long or flat.");
        assert_eq!(about_of("// Buys a breakout.\n// ```toml\n// [strategy]"), "Buys a breakout.");
        assert_eq!(about_of("let a = 1;"), "");
    }
}
