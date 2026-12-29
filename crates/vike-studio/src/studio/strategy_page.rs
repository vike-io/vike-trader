//! The Strategies page's two faces, over the one `StudioState`: the LIST of strategies
//! (`crate::panes::strategies`, with "Compare on the same data" under it) and the STRATEGY PAGE of the one
//! that is open (decision 0335: the structure the Studio has on the site).
//!
//! The strategy page, top to bottom: the header's line (the way back to the list, the file's name, its
//! language, the Written / Backtested / Checked steps), the bar (the newest run's four numbers, Save, and Run
//! with its price), then two halves. The LEFT half is the tab row, with Code live and the result tabs greyed
//! with their reason until the result pages are drawn, the run setup ("Backtest again", "Find better
//! settings") when it is open, and the Code tab: today's editor with the verdict line, a Rust file's Build,
//! Migrate and SDK choice, and under it the parameters and the folded "Extra keys". The RIGHT half is the
//! Claude tab (`crate::studio::claude_tab`: Claude proposes, a click acts), Progress, Indicators and History
//! (`crate::studio::right_tabs`) and Info (what the file is, and the SDK source viewer).
//!
//! Nothing here is a second state: the editor buffer, the picker, the run workers and their answers are the
//! classic shell's (`crate::studio::shell`), so a switch between the shells loses nothing. What is the
//! page's own is [`StudioStrategyPage`], in memory only.
//!
//! **A run started from the page** is the classic dispatch ([`StudioState::start_run`],
//! `start_walkforward`, `start_sweep`), so its answer lands where it always did (`StudioState::last`,
//! `walkforward_last`, `sweep_last`); the page remembers only THAT it started one
//! ([`StudioStrategyPage::ran`]), which is what lets the numbers line read this session's answer.

use super::*;
use crate::backend::backtesthub::saved_run::StudioSavedRun;
use crate::backend::backtesthub::{spawn_backtesthub_compare, spawn_backtesthub_luck};
use crate::panes::home::{
    HOME_NEEDS_A_SERVER, NEW_STRATEGY, figure, heading, percent, quiet, signed_percent,
};
use crate::panes::progress::StudioProgressPane;
use crate::panes::results::page::{LOG_TITLE, StudioResultTab, log_ui, result_tab_ui};
use crate::panes::slice_picker::PICK_A_SLICE;
use crate::panes::strategies::{
    SAVE_TO_MINE, StudioStrategiesAction, StudioStrategiesFacts, language_word, newest_run_of,
};
use vike_backtesthub_client::proto::Request;
use vike_runs::{RunFigures, RunKind};
use vike_ui_theme::components::steps::{ThemeStep, steps};
use vike_ui_theme::components::tabs::{self, ThemeTab};
use vike_ui_theme::components::{button, card, dialog, overlay};
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

/// The capture-pose name of the strategy page (`VIKE_STUDIO_TAB`): no page of the menu, so no
/// `StudioPage::qa_name`.
pub const QA_STRATEGY_PAGE: &str = "workspace-code";

/// The page's primary action.
pub(crate) const RUN_BACKTEST: &str = "Run backtest";

/// The button that opens the run setup on a kind of run.
pub(crate) const BACKTEST_AGAIN: &str = "Backtest again";

/// The button that opens the run setup on the parameter search.
pub(crate) const FIND_BETTER: &str = "Find better settings";

/// The list's compare action.
pub(crate) const COMPARE_SAME_DATA: &str = "Compare on the same data";

/// The capture-pose name of the strategy page on its Performance tab, over a result.
pub const QA_STRATEGY_PERFORMANCE: &str = "workspace-performance";

/// Why a result tab does not open: no backtest answered in this window yet.
pub(crate) const RESULT_TABS_NEED_A_RUN: &str = "Run a backtest first: this tab draws its result. An earlier \
     run's result opens from the Backtests page.";

/// Why New strategy waits while the Rhai buffer holds unsaved changes.
const NEW_NEEDS_A_SAVED_BUFFER: &str =
    "The editor holds unsaved changes: save them first, so a new strategy does not replace them.";

/// Why Compare has nothing to run.
const COMPARE_NEEDS_TWO: &str = "Compare ranks two strategies or more: the list above shows fewer.";

/// Why the luck test's button waits.
const LUCK_RUNNING: &str = "A luck test is running.";

/// A tab of the strategy page's left half: the last backtest's result tabs, and Code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioStrategyTab {
    Performance,
    Trades,
    Analysis,
    MonteCarlo,
    #[default]
    Code,
}

impl StudioStrategyTab {
    /// The result tab this one draws; `None` for Code.
    pub(crate) fn result(self) -> Option<StudioResultTab> {
        match self {
            StudioStrategyTab::Performance => Some(StudioResultTab::Performance),
            StudioStrategyTab::Trades => Some(StudioResultTab::Trades),
            StudioStrategyTab::Analysis => Some(StudioResultTab::Analysis),
            StudioStrategyTab::MonteCarlo => Some(StudioResultTab::MonteCarlo),
            StudioStrategyTab::Code => None,
        }
    }
}

/// What the run setup is open on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioRunSetup {
    /// "Backtest again": one run of a kind.
    Again,
    /// "Find better settings": the parameter search.
    Find,
}

/// The kind of run "Backtest again" starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioRunKind {
    #[default]
    Backtest,
    Walkforward,
    /// The permutation test, in the page's words.
    Luck,
}

/// A tab of the strategy page's right half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioStrategyRight {
    #[default]
    Claude,
    /// Where the strategy stands and what to do next (`crate::studio::right_tabs`).
    Progress,
    Indicators,
    /// The saves of this visit and the file's saved runs.
    History,
    Info,
}

/// The strategy page's own state. In memory only.
#[derive(Debug)]
pub struct StudioStrategyPage {
    /// Whether the strategy page is drawn in place of the list.
    pub open: bool,
    pub tab: StudioStrategyTab,
    /// The run setup, while it is open.
    pub setup: Option<StudioRunSetup>,
    pub kind: StudioRunKind,
    pub right: StudioStrategyRight,
    /// The Save dialog's file name, while the dialog is open.
    pub save_as: Option<String>,
    /// How many shuffled histories a luck test runs.
    pub luck_permutations: usize,
    /// "Extra keys": key = value rows sent with every run of the buffer beside its declared parameters.
    /// shortcut: in memory only and dropped when another strategy opens; keep them with the file once the
    /// server stores a strategy's params.
    pub extra_keys: Vec<(String, String)>,
    /// Whether a backtest was started from this page since it opened: the numbers line then reads this
    /// session's answer ([`StudioState::last`]).
    pub(crate) ran: bool,
    /// Whether a walk-forward or a luck test was started from this page since it opened.
    pub(crate) ran_check: bool,
    /// Whether the open strategy is an example opened from the Library and not saved since
    /// (`crate::studio::library_page`): the way back is the Library, and Save reads "Save to my strategies".
    pub example: bool,
    /// The example's last result, the user's own run of it, on its way.
    pub(crate) example_rx: Option<Receiver<Result<StudioSavedRun, String>>>,
    /// Why that result did not load.
    pub(crate) example_error: Option<String>,
    /// Why the last click on an example opened nothing; the Library says it.
    pub(crate) example_refused: Option<&'static str>,
    /// The saves of the open file since the page opened, oldest first, each as the server answered it: the
    /// History tab's first list.
    pub saves: Vec<String>,
    /// The Progress and History tabs' kept words.
    pub(crate) progress: StudioProgressPane,
}

impl Default for StudioStrategyPage {
    fn default() -> Self {
        Self {
            open: false,
            tab: StudioStrategyTab::default(),
            setup: None,
            kind: StudioRunKind::default(),
            right: StudioStrategyRight::default(),
            save_as: None,
            luck_permutations: 200,
            extra_keys: Vec::new(),
            ran: false,
            ran_check: false,
            example: false,
            example_rx: None,
            example_error: None,
            example_refused: None,
            saves: Vec::new(),
            progress: StudioProgressPane::default(),
        }
    }
}

impl StudioState {
    /// Put the strategy page in front, over what the editor holds.
    pub(super) fn show_strategy_page(&mut self) {
        self.shell = StudioShell::Pages;
        self.page = StudioPage::Strategies;
        self.strategy_page = StudioStrategyPage { open: true, ..StudioStrategyPage::default() };
        self.luck_last = None;
        // The page edits the buffer: a file picked by name in the old Studio's Strategy pane has none here.
        if self.strategy_source == StudioStrategySource::File {
            self.switch_source(match self.buffer_is_rust {
                true => StudioStrategySource::Rust,
                false => StudioStrategySource::Rhai,
            });
        }
    }

    /// Open the server's strategy file `file` on the strategy page: its text arrives on a worker
    /// ([`Self::start_open_strategy_file`]), and over unsaved changes the Code tab asks first.
    pub fn open_strategy_page(&mut self, file: String) {
        self.show_strategy_page();
        self.start_open_strategy_file(file);
    }

    /// The strategy page over `text` as the server file `file`, with nothing asked of a server: a capture
    /// pose's and a test's way in.
    pub fn pose_strategy_page(&mut self, file: &str, text: &str) {
        self.show_strategy_page();
        self.write_open(file, text.to_string());
    }

    /// Why New strategy is refused right now, or `None`: the Rhai buffer holds changes no file holds.
    pub(crate) fn new_strategy_blocked_reason(&self) -> Option<&'static str> {
        let dirty = match self.buffer_is_rust {
            false => self.editor.source() != self.saved_source,
            true => self.other_buffer.as_ref().is_some_and(|(source, saved)| source != saved),
        };
        dirty.then_some(NEW_NEEDS_A_SAVED_BUFFER)
    }

    /// A new Rhai strategy on the strategy page: `code` (a starter's), or the shipped script, as a buffer
    /// that names NO file, so its first Save asks for a name and can overwrite nothing. Refused while
    /// [`Self::new_strategy_blocked_reason`] says so.
    pub fn new_strategy_page(&mut self, code: Option<&str>) {
        if self.new_strategy_blocked_reason().is_some() {
            return;
        }
        self.show_strategy_page();
        self.switch_source(StudioStrategySource::Rhai);
        self.rhai_file.clear();
        let shipped = StudioEditorPane::default();
        self.write_template(code.unwrap_or(shipped.source()));
    }

    // ------------------------------------------------------------------------------------------------
    // The list
    // ------------------------------------------------------------------------------------------------

    /// The Strategies page with no strategy open: the two lists, a Save's answer, and Compare.
    pub(super) fn strategies_list_ui(&mut self, ui: &mut egui::Ui) {
        // Without a server the list says so in the place of its rows; the local rows are still shown.
        let unreachable: Option<Result<Vec<WireStrategyFile>, String>> =
            self.server_connection().err().map(|why| {
                let words = format!("{HOME_NEEDS_A_SERVER}\n\n{why}");
                Err(words)
            });
        let save = Request::SaveStrategyFile {
            file: String::new(),
            text: String::new(),
            confirm_live: false,
        };
        let save_blocked = match self.save_file_rx.is_some() {
            true => Some("A save is running."),
            false => self.role_blocked_reason(&save),
        };
        let facts = StudioStrategiesFacts {
            files: unreachable.as_ref().or(self.strategy_files.as_ref()),
            runs: self.home.runs.as_ref().and_then(|runs| runs.as_ref().ok()),
            local: &self.saved.strategies,
            open_blocked: self.open_blocked_reason(),
            rhai_writer_blocked: self.rhai_writer_blocked_reason(),
            save_blocked,
        };
        let action = self.strategies.ui(ui, facts);
        self.save_answer_ui(ui);
        match action {
            Some(StudioStrategiesAction::Open(file)) => self.open_strategy_page(file),
            Some(StudioStrategiesAction::OpenLocal(i)) => self.open_local_row(i),
            Some(StudioStrategiesAction::SaveLocal(i)) => {
                if let Some(row) = self.saved.strategies.get(i) {
                    let named = row.name.trim().to_lowercase().ends_with(".rhai");
                    let file = match named {
                        true => row.name.trim().to_string(),
                        false => format!("{}.rhai", row.name.trim()),
                    };
                    // The server's file is written; the row and its file on this PC stay as they are.
                    self.send_save(file, row.code.clone(), false);
                }
            }
            None => {}
        }
        ui.add_space(space::LG);
        self.compare_card_ui(ui);
    }

    /// Open row `i` of the local saved list on the strategy page: a row that names a server file opens
    /// that file; a Rhai or a Rust row is loaded as the Saved pane's Load loads it.
    fn open_local_row(&mut self, i: usize) {
        let Some(row) = self.saved.strategies.get(i) else { return };
        if row.source == StudioStrategySource::File {
            let file = row.file.clone();
            return self.open_strategy_page(file);
        }
        self.handle_saved_action(StudioSavedAction::Load(i));
        self.show_strategy_page();
    }

    /// What Compare would run: every server file the search leaves, as the server holds it, then every
    /// strategy saved on this PC as its own row.
    pub(crate) fn compare_rows(&self) -> Vec<(String, StrategySpec)> {
        let files = self.strategy_files.as_ref().and_then(|files| files.as_ref().ok());
        let shown = files.map(|files| self.strategies.shown(files)).unwrap_or_default();
        let served = shown.into_iter().filter(|file| file.broken.is_empty()).map(|file| {
            let spec = StrategySpec::File {
                file: file.file.clone(),
                params: Default::default(),
                sdk: None,
            };
            (file.file.clone(), spec)
        });
        let local = self.saved.strategies.iter().map(|row| (row.name.clone(), row.spec()));
        served.chain(local).collect()
    }

    /// "Compare on the same data": the data, what it would run and its price in words BEFORE the run, the
    /// question, and the last compare's table.
    fn compare_card_ui(&mut self, ui: &mut egui::Ui) {
        card::card(ui, |ui| {
            heading(ui, COMPARE_SAME_DATA);
            quiet(
                ui,
                "One backtest of every strategy in the lists above, over the same data, ranked side by side.",
            );
            ui.add_space(space::SM);
            self.run_data_ui(ui);
            let rows = self.compare_rows();
            let n = rows.len();
            let why = if self.compare_rx.is_some() {
                Some(RUN_BUSY)
            } else if n < 2 {
                Some(COMPARE_NEEDS_TWO)
            } else {
                self.run_disabled_reason_without_strategy()
            };
            ui.add_space(space::SM);
            ui.horizontal_wrapped(|ui| {
                let mut compare = ThemeButtonAction::primary(COMPARE_SAME_DATA);
                if let Some(why) = why {
                    compare = compare.disabled_because(why);
                }
                if ui.add(compare).clicked() {
                    self.start_compare(rows);
                }
                // The price before the click, beside the button it prices.
                if n >= 2 {
                    quiet(ui, &self.compare_price_words(n));
                }
            });
            if self.compare_rx.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Comparing…");
                });
            }
            self.saved.compare_table_ui(ui, self.backend.catalog_key());
        });
    }

    /// Why a run over the picked data is refused whatever strategy it runs, or `None`: no server, a role
    /// that runs nothing, or no data picked.
    fn run_disabled_reason_without_strategy(&self) -> Option<&'static str> {
        if self.server_connection().is_err() {
            return Some("Connect a backtest server first: press Check above.");
        }
        if let Some(why) = self.role_blocked_reason(&Request::RunBacktest(String::new())) {
            return Some(why);
        }
        self.picker.selected().is_none().then_some(PICK_A_SLICE)
    }

    /// What a compare of `n` strategies costs, in words, before it runs: `n` backtests, and where the
    /// server priced one Run over the picked data (the editor's strategy), that estimate times `n`.
    // shortcut: one run's estimate times n, not a quote of each strategy; ask the server per file when
    // a compare's real cost is seen to stray from it.
    pub(crate) fn compare_price_words(&self, n: usize) -> String {
        match self.run_quote.shown() {
            StudioRunQuoteShown::Priced(price) => {
                let all = price.units.saturating_mul(u64::try_from(n).unwrap_or(u64::MAX));
                format!("{n} backtests, about {all} units (about {} each)", price.units)
            }
            StudioRunQuoteShown::Asking | StudioRunQuoteShown::Nothing => {
                format!("{n} backtests, each priced as one Run")
            }
        }
    }

    /// Pose the server's estimate of one Run as `units` (the reference rate), held whatever the run is: a
    /// capture's and a test's price, which the debounced ask would not have brought by the frame drawn.
    pub fn pose_run_price(&mut self, units: u64) {
        self.run_quote.pose(units);
    }

    /// Send the compare of `rows` over the picked data on a worker (`spawn_backtesthub_compare`, the Saved
    /// pane's Compare all); its answer is the Saved pane's table (`Self::poll`).
    fn start_compare(&mut self, rows: Vec<(String, StrategySpec)>) {
        if self.compare_rx.is_some() {
            return;
        }
        self.saved.compare_error = None;
        self.saved.compare_rows = None;
        let Some(slice) = self.picker.selected() else {
            self.saved.compare_error = Some(PICK_A_SLICE.to_string());
            return;
        };
        self.compare_rx = Some(spawn_backtesthub_compare(
            self.backend_dial(),
            self.hub_keys.clone(),
            rows,
            slice,
            self.run_engine(),
        ));
    }

    /// The list's header action: New strategy, with the server's starters under its caret.
    pub(super) fn new_strategy_button(&mut self, ui: &mut egui::Ui) {
        let mut main = ThemeButtonAction::primary((icons::STRATEGIES, NEW_STRATEGY));
        let why = self.new_strategy_blocked_reason();
        if let Some(why) = why {
            main = main.disabled_because(why);
        }
        let mut picked: Option<Option<String>> = None;
        let starters = self.templates();
        let clicked = button::split(ui, main, "Start from a starter", |ui| {
            if overlay::menu_item(ui, None, "The shipped example", None).clicked() {
                picked = Some(None);
            }
            for (name, code) in starters {
                if overlay::menu_item(ui, None, name, None).clicked() {
                    picked = Some(Some(code.clone()));
                }
            }
        })
        .clicked();
        if clicked {
            picked = Some(None);
        }
        if let Some(code) = picked {
            self.new_strategy_page(code.as_deref());
        }
    }

    // ------------------------------------------------------------------------------------------------
    // The strategy page
    // ------------------------------------------------------------------------------------------------

    /// The open strategy's name: its server file, or that it has none yet.
    pub(crate) fn strategy_page_name(&self) -> &str {
        match self.save_target().trim() {
            "" => "New strategy",
            file => file,
        }
    }

    /// The numbers the page shows of the open strategy: this session's answer when a backtest was started
    /// here (the server's row of that run where its list holds it, for all four numbers), else the newest
    /// listed run of the file. `None`: not backtested.
    pub(crate) fn strategy_page_figures(&self) -> Option<RunFigures> {
        let listed = self.home.runs.as_ref().and_then(|runs| runs.as_ref().ok());
        if self.strategy_page.ran && !self.running {
            let summary = &self.last.as_ref()?.as_ref().ok()?.summary;
            let row = listed.and_then(|list| {
                list.runs
                    .iter()
                    .find(|run| run.run_id == summary.saved_run || run.run_id == summary.run)
            });
            return Some(match row {
                Some(run) => run.figures.clone(),
                // shortcut: a run the list does not hold yet shows the two numbers its summary carries.
                None => RunFigures {
                    total_return: summary.total_return,
                    n_trades: u64::try_from(summary.n_trades).ok(),
                    ..RunFigures::default()
                },
            });
        }
        newest_run_of(listed, self.save_target()).map(|run| run.figures.clone())
    }

    /// Whether the open strategy was checked: a walk-forward or a luck test started here answered, or the
    /// server lists one of its file.
    pub(super) fn strategy_page_checked(&self) -> bool {
        let here = self.strategy_page.ran_check
            && self.walkforward_rx.is_none()
            && self.luck_rx.is_none()
            && (matches!(self.walkforward_last, Some(Ok(_)))
                || matches!(self.luck_last, Some(Ok(_))));
        let file = self.save_target();
        let listed = self.home.runs.as_ref().and_then(|runs| runs.as_ref().ok());
        here || listed.is_some_and(|list| {
            list.runs.iter().any(|run| {
                run.strategy_file.as_deref() == Some(file)
                    && matches!(
                        run.kind,
                        RunKind::Walkforward
                            | RunKind::CombinatorialWalkforward
                            | RunKind::Permutation
                    )
            })
        })
    }

    /// The header's line of the strategy page: the way back to the list, the name, the language and the
    /// steps.
    pub(super) fn strategy_title_ui(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        // An example goes back to the Library it was opened from; its page stands under that menu row.
        let (back, tip) = match self.page {
            StudioPage::Library => ("Library", "Back to the Library"),
            _ => ("Strategies", "Back to the list of strategies"),
        };
        if ui.button(back).on_hover_text(tip).clicked() {
            self.strategy_page.open = false;
        }
        ui.label(icons::DISCLOSE_CLOSED.rich().color(tk.theme.text_tertiary));
        ui.label(
            egui::RichText::new(self.strategy_page_name())
                .font(tk.mono(ThemeTextRole::Title))
                .color(tk.theme.text),
        );
        let language = if self.buffer_is_rust { "Rust" } else { language_word(self.save_target()) };
        chip::badge(ui, language, ThemeStatus::Muted);
    }

    /// The strategy page under the shell's header.
    pub(super) fn strategy_page_ui(&mut self, ui: &mut egui::Ui) {
        let tk = ThemeTokens::of(ui.ctx());
        self.save_dialog_ui(ui.ctx());
        egui::Panel::top("studio-strategy-bar").show(ui, |ui| {
            ui.add_space(space::SM);
            self.strategy_bar_ui(ui, &tk);
            ui.add_space(space::SM);
        });
        egui::Panel::right("studio-strategy-right")
            .default_size(ui.available_width() / 2.0)
            .min_size(studio::TOOLS_PANEL_WIDTH)
            // The left half keeps the width its tab row needs, however far the splitter is dragged.
            .max_size(ui.available_width() - studio::RESULTS_MIN_WIDTH)
            .show(ui, |ui| self.strategy_right_ui(ui));
        egui::CentralPanel::default().show(ui, |ui| self.strategy_left_ui(ui));
    }

    /// The bar: the four numbers on the left; on the right Run with its price, and Save, on a line of their
    /// own where the two groups do not fit one ([`Self::wrapped_row`]).
    fn strategy_bar_ui(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        self.wrapped_row(
            ui,
            "studio-strategy-bar-row",
            |st, ui| {
                ui.spacing_mut().item_spacing.x = space::XL;
                match st.strategy_page_figures() {
                    Some(figures) => {
                        let total = figures.total_return;
                        figure(ui, tk, "Return", total.map(signed_percent), total);
                        figure(ui, tk, "Drawdown", figures.max_drawdown.map(percent), None);
                        figure(ui, tk, "Trades", figures.n_trades.map(|n| n.to_string()), None);
                        figure(ui, tk, "Win rate", figures.win_rate.map(percent), None);
                    }
                    None => quiet(ui, "Not backtested yet: Run backtest gives its numbers."),
                }
                // The steps sit here, not in the header: a long file name there would run under the server.
                let [written, backtested, checked] = st.strategy_steps();
                steps(
                    ui,
                    &[
                        ThemeStep { label: "Written", done: written },
                        ThemeStep { label: "Backtested", done: backtested },
                        ThemeStep { label: "Checked", done: checked },
                    ],
                );
            },
            |st, ui| {
                ui.spacing_mut().item_spacing.x = space::SM;
                st.page_run_button(ui);
                st.page_save_button(ui);
                if st.save_file_rx.is_some() || st.any_running() {
                    ui.spinner();
                }
            },
        );
        self.save_answer_ui(ui);
    }

    /// Run, the page's primary action: one backtest, its price in its words where the server gave one; the
    /// caret opens the run setup on another kind.
    fn page_run_button(&mut self, ui: &mut egui::Ui) {
        let label = format!("{RUN_BACKTEST}{}", self.run_price_suffix());
        let mut main = ThemeButtonAction::primary((icons::RUN, label.as_str()));
        if let Some(why) = self.run_disabled_reason() {
            main = main.disabled_because(why);
        }
        let mut setup = None;
        let run = button::split(ui, main, "Other runs", |ui| {
            for (words, open) in [
                (BACKTEST_AGAIN, (StudioRunSetup::Again, StudioRunKind::Backtest)),
                ("Walk-forward", (StudioRunSetup::Again, StudioRunKind::Walkforward)),
                ("Luck test", (StudioRunSetup::Again, StudioRunKind::Luck)),
                (FIND_BETTER, (StudioRunSetup::Find, StudioRunKind::Backtest)),
            ] {
                if overlay::menu_item(ui, None, words, None).clicked() {
                    setup = Some(open);
                }
            }
        });
        if let Some(words) = self.run_price_words() {
            run.clone().on_hover_text(words);
        }
        if run.clicked() {
            self.page_start_run(false);
        }
        if let Some((setup, kind)) = setup {
            self.strategy_page.setup = Some(setup);
            self.strategy_page.kind = kind;
        }
    }

    /// The price a Run button says after its words (", about 4 units"), or nothing where the server gave
    /// none. On a server with no tariff the estimate reads as what it is: an estimate in CPU units.
    pub(super) fn run_price_suffix(&self) -> String {
        match self.run_quote.shown() {
            StudioRunQuoteShown::Priced(price) => {
                let unit = if price.units == 1 { "unit" } else { "units" };
                format!(", about {} {unit}", price.units)
            }
            StudioRunQuoteShown::Asking | StudioRunQuoteShown::Nothing => String::new(),
        }
    }

    /// One backtest from the page; `again` runs it even where the server kept an identical run ("Backtest
    /// again" is a recompute).
    pub(super) fn page_start_run(&mut self, again: bool) {
        let recompute = self.recompute;
        self.recompute = recompute || again;
        self.start_run();
        self.recompute = recompute;
        self.strategy_page.ran = true;
    }

    /// Save: the buffer to its server file, or, while it names none, the dialog that asks for the name.
    fn page_save_button(&mut self, ui: &mut egui::Ui) {
        let unnamed = self.save_target().trim().is_empty();
        let why = match unnamed {
            true => None,
            false => self.save_blocked_reason(),
        };
        // An example is the library's until this click: the server writes the copy into the user's folder.
        let (words, tip) = match self.strategy_page.example {
            true => {
                (SAVE_TO_MINE, "Copy this example into your own strategies on the backtest server")
            }
            false => ("Save", "Write the code to its file on the backtest server"),
        };
        let mut save = ThemeButtonAction::secondary((icons::SAVE, words));
        if let Some(why) = why {
            save = save.disabled_because(why);
        }
        if ui.add(save).on_hover_text(tip).clicked() {
            match unnamed {
                true => self.strategy_page.save_as = Some(String::new()),
                false => self.start_save_strategy_file(),
            }
        }
    }

    /// The Save dialog, while it is open: the file's name, then Save or Cancel. The name takes the
    /// language's extension when it has none; the server judges the path.
    fn save_dialog_ui(&mut self, context: &egui::Context) {
        let Some(mut name) = self.strategy_page.save_as.take() else { return };
        let extension = if self.buffer_is_rust { ".rs" } else { ".rhai" };
        let mut save = false;
        let mut cancel = false;
        let ((), dismissed) = dialog::dialog(context, "studio-save-as", "Save as", |ui| {
            let label = ui.label("The file's name in your strategies on the server.").id;
            let field = ThemeInputField { hint: "my/strategy", ..ThemeInputField::default() };
            input::text(ui, &mut name, field).labelled_by(label);
            quiet(ui, &format!("It is saved as a {extension} file."));
            ui.add_space(space::SM);
            ui.horizontal(|ui| {
                let mut go = ThemeButtonAction::primary((icons::SAVE, "Save"));
                if name.trim().is_empty() {
                    go = go.disabled_because("Name the file first.");
                }
                save = ui.add(go).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if save {
            let typed = name.trim();
            let file = match typed.to_lowercase().ends_with(extension) {
                true => typed.to_string(),
                false => format!("{typed}{extension}"),
            };
            match self.buffer_is_rust {
                true => self.rust_file = file,
                false => self.rhai_file = file,
            }
            // A refusal (the role, a path the server refuses) is said on the bar, under Save.
            self.start_save_strategy_file();
        } else if !cancel && !dismissed {
            self.strategy_page.save_as = Some(name);
        }
    }

    /// The left half: the tab row with the setup's two buttons, then the open tab: a result tab of the last
    /// backtest, or Code with the run setup when open.
    fn strategy_left_ui(&mut self, ui: &mut egui::Ui) {
        let result = self.last.as_ref().and_then(|last| last.as_ref().ok());
        let trades = result.and_then(|view| u64::try_from(view.summary.n_trades).ok());
        let has_result = result.is_some();
        ui.horizontal(|ui| {
            let row = [
                ThemeTab {
                    value: StudioStrategyTab::Performance,
                    label: "Performance",
                    count: None,
                },
                ThemeTab { value: StudioStrategyTab::Trades, label: "Trades", count: trades },
                ThemeTab { value: StudioStrategyTab::Analysis, label: "Analysis", count: None },
                ThemeTab {
                    value: StudioStrategyTab::MonteCarlo,
                    label: "Monte Carlo",
                    count: None,
                },
                ThemeTab { value: StudioStrategyTab::Code, label: "Code", count: None },
            ];
            tabs::underline_gated(ui, &mut self.strategy_page.tab, &row, |tab| {
                (tab != StudioStrategyTab::Code && !has_result).then_some(RESULT_TABS_NEED_A_RUN)
            });
        });
        if let Some(tab) = self.strategy_page.tab.result() {
            self.strategy_result_ui(ui, tab);
            return;
        }
        // A row of their own: beside the five tabs they do not fit the half.
        ui.horizontal(|ui| {
            for (words, setup) in
                [(BACKTEST_AGAIN, StudioRunSetup::Again), (FIND_BETTER, StudioRunSetup::Find)]
            {
                let open = self.strategy_page.setup == Some(setup);
                if ui.add(ThemeButtonAction::secondary(words).selected(open)).clicked() {
                    self.strategy_page.setup = (!open).then_some(setup);
                }
            }
        });
        // The parameters and the extra keys are carved from the bottom before the editor takes the rest.
        let third = ui.available_height() / 3.0;
        egui::Panel::bottom("studio-strategy-params").resizable(false).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("studio-strategy-params-scroll")
                .min_scrolled_height(third)
                .max_height(third)
                .show(ui, |ui| {
                    self.strategy_parameters_ui(ui);
                    self.extra_keys_ui(ui);
                    self.strategy_log_ui(ui);
                });
        });
        if self.strategy_page.setup.is_some() {
            // The setup takes most of the half while it is open; the code keeps the rest.
            let most = ui.available_height() * 0.6;
            egui::Panel::top("studio-strategy-setup").resizable(false).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("studio-strategy-setup-scroll")
                    .min_scrolled_height(most)
                    .max_height(most)
                    .show(ui, |ui| self.run_setup_ui(ui));
            });
        }
        self.code_tab_ui(ui);
    }

    /// A result tab of the last backtest this window ran, scrolled: the tabs a saved run's page draws
    /// (`crate::panes::results::page`). With no result (a run failed since) the page returns to Code.
    fn strategy_result_ui(&mut self, ui: &mut egui::Ui, tab: StudioResultTab) {
        let Some(Ok(run)) =
            self.last.as_ref().map(|last| last.as_ref().map(|v| v.summary.run.clone()))
        else {
            self.strategy_page.tab = StudioStrategyTab::Code;
            return;
        };
        self.tick_result_extras(&run, tab);
        let Some(Ok(view)) = &self.last else { return };
        let key = self.backend.catalog_key();
        let asked = egui::ScrollArea::vertical()
            .id_salt("studio-strategy-result")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let extras = &mut self.run_page.extras;
                result_tab_ui(ui, key, tab, &view.summary, &self.trades, extras, None)
            })
            .inner;
        if let Some(action) = asked {
            self.on_results_action(action, (run, None));
        }
    }

    /// "Log of this run", folded under the code: the last backtest's script errors and refused orders, and
    /// what its strategy printed, read when the fold opens.
    fn strategy_log_ui(&mut self, ui: &mut egui::Ui) {
        let Some(Ok(view)) = &self.last else { return };
        let extras = &self.run_page.extras;
        let log = extras.log.as_ref().filter(|_| extras.run == view.summary.run);
        let open = egui::CollapsingHeader::new(LOG_TITLE)
            .id_salt("studio-strategy-log")
            .show(ui, |ui| log_ui(ui, self.backend.catalog_key(), &view.summary, log))
            .body_returned
            .is_some();
        if open {
            let run = view.summary.run.clone();
            self.tick_result_extras(&run, StudioResultTab::Log);
        }
    }

    /// The Code tab: the head (the file, the verdict line, a Rust file's Build, Migrate and SDK choice), a
    /// question an Open or a starter waits on, then today's editor.
    fn code_tab_ui(&mut self, ui: &mut egui::Ui) {
        let tk = ThemeTokens::of(ui.ctx());
        let title = ui
            .horizontal_wrapped(|ui| {
                let title = ui
                    .label(
                        egui::RichText::new(self.strategy_page_name())
                            .font(tk.mono(ThemeTextRole::Strong)),
                    )
                    .id;
                self.verdict_chips(ui);
                if self.buffer_is_rust {
                    let build_why = self.build_blocked_reason();
                    self.rust_build_button(ui, build_why);
                    self.toolbar_sdk_pick(ui);
                }
                title
            })
            .inner;
        if self.buffer_is_rust {
            self.rust_build_result_ui(ui);
            self.migrate_ui(ui, self.build_blocked_reason());
        }
        if self.open_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Opening the file…");
            });
        }
        if let Some(why) = &self.open_last {
            ui.colored_label(ThemeStatus::Error.color(), why);
        }
        if let Some(why) = &self.strategy_page.example_error {
            let words = format!("Your last result of this example did not load: {why}");
            ui.colored_label(ThemeStatus::Warning.color(), words);
        }
        self.template_confirm_row(ui);
        self.open_confirm_row(ui);
        self.editor_body(ui, title);
    }

    /// "Extra keys", folded: the free key = value rows a run sends beside the declared parameters (a key
    /// the file reads that it does not declare).
    fn extra_keys_ui(&mut self, ui: &mut egui::Ui) {
        let n = self.strategy_page.extra_keys.len();
        let title = if n == 0 { "Extra keys".to_string() } else { format!("Extra keys ({n})") };
        egui::CollapsingHeader::new(title).id_salt("studio-extra-keys").show(ui, |ui| {
            quiet(
                ui,
                "Keys the file reads that it does not declare, sent as written with every run.",
            );
            let mut remove = None;
            for (i, (key, value)) in self.strategy_page.extra_keys.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if icons::named(ui.small_button(icons::REMOVE), "Remove").clicked() {
                        remove = Some(i);
                    }
                    let size = [studio::PARAM_KEY_WIDTH, studio::PARAM_FIELD_HEIGHT];
                    ui.add_sized(size, egui::TextEdit::singleline(key).hint_text("key"))
                        .accessible_name(format!("Extra key {}", i + 1));
                    ui.add_sized(size, egui::TextEdit::singleline(value).hint_text("value"))
                        .accessible_name(format!("Extra key {}'s value", i + 1));
                });
            }
            if let Some(i) = remove {
                self.strategy_page.extra_keys.remove(i);
            }
            if ui.small_button("+ row").on_hover_text("Add a key = value row").clicked() {
                self.strategy_page.extra_keys.push((String::new(), String::new()));
            }
        });
    }

    /// The data a run from this page reads: the series, then its window (From, To, the presets), the classic
    /// toolbar's controls over the same picker, so the window a run reads is always the one on screen.
    fn run_data_ui(&mut self, ui: &mut egui::Ui) {
        let data_browser = &mut self.data_browser;
        let coverage = self.picker.selected_row().and_then(|row| {
            data_browser.coverage_of(&row.venue, &row.symbol, row.interval.as_deref())
        });
        ui.horizontal_wrapped(|ui| {
            self.picker.ui(ui);
            self.picker.range_ui(ui, coverage);
        });
    }

    /// The run setup. "Backtest again": the data, the kind of run and its own knobs, the test conditions
    /// and Start. "Find better settings": the scan and the walk-forward over the ticked ranges, and the last
    /// scan's results.
    fn run_setup_ui(&mut self, ui: &mut egui::Ui) {
        self.run_data_ui(ui);
        if self.strategy_page.setup == Some(StudioRunSetup::Find) {
            self.scan_and_validate_ui(ui);
            self.last_scan_ui(ui);
            return;
        }
        segmented::segmented(
            ui,
            &mut self.strategy_page.kind,
            &[
                ThemeSegment {
                    value: StudioRunKind::Backtest,
                    label: "Backtest",
                    why: "One run over the data, computed again",
                },
                ThemeSegment {
                    value: StudioRunKind::Walkforward,
                    label: "Walk-forward",
                    why: "The data cut into parts, each tested on data it was not chosen on",
                },
                ThemeSegment {
                    value: StudioRunKind::Luck,
                    label: "Luck test",
                    why: "The strategy on shuffled copies of the history: was the result luck?",
                },
            ],
        );
        ui.add_space(space::SM);
        match self.strategy_page.kind {
            StudioRunKind::Backtest => {
                self.run_conditions_ui(ui);
                let mut start = ThemeButtonAction::primary((icons::RUN, BACKTEST_AGAIN));
                if let Some(why) = self.run_disabled_reason() {
                    start = start.disabled_because(why);
                }
                if ui.add(start).clicked() {
                    self.page_start_run(true);
                }
            }
            StudioRunKind::Walkforward => {
                ui.horizontal(|ui| {
                    let label = ui.label("Parts tested").id;
                    let windows = egui::DragValue::new(&mut self.walkforward_splits)
                        .range(WALKFORWARD_SPLITS_RANGE);
                    ui.add(windows).labelled_by(label);
                });
                let mut start = ThemeButtonAction::primary((icons::RUN, "Run walk-forward"));
                if let Some(why) = self.walkforward_disabled_reason() {
                    start = start.disabled_because(why);
                }
                if ui.add(start).clicked() {
                    self.start_walkforward();
                    self.strategy_page.ran_check = true;
                }
                match &self.walkforward_last {
                    Some(Ok(walk)) if self.walkforward_rx.is_none() => {
                        // The windows' table, then the curve at its own height: the setup scrolls.
                        let size =
                            egui::vec2(ui.available_width(), studio::WALKFORWARD_PLOT_HEIGHT * 2.0);
                        let set = self.walkforward_origin.values();
                        ui.allocate_ui(size, |ui| walkforward_view(ui, walk, set));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ThemeStatus::Error.color(), e.to_string());
                    }
                    _ => {}
                }
            }
            StudioRunKind::Luck => self.luck_setup_ui(ui),
        }
    }

    /// The luck test's knob, Start, and its answer: the shuffled histories' scores with the real one marked.
    fn luck_setup_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = ui.label("Shuffled histories").id;
            let shuffles =
                egui::DragValue::new(&mut self.strategy_page.luck_permutations).range(1..=10_000);
            ui.add(shuffles).labelled_by(label);
        });
        let why = match self.luck_rx.is_some() {
            true => Some(LUCK_RUNNING),
            false => self.run_disabled_reason(),
        };
        let mut start = ThemeButtonAction::primary((icons::RUN, "Run luck test"));
        if let Some(why) = why {
            start = start.disabled_because(why);
        }
        if ui.add(start).clicked() {
            self.start_luck();
        }
        match &self.luck_last {
            Some(Ok(luck)) => crate::panes::results::luck::luck_ui(ui, luck),
            Some(Err(e)) => {
                ui.colored_label(ThemeStatus::Error.color(), e.to_string());
            }
            None => {}
        }
    }

    /// Kick off a luck test on a worker (`spawn_backtesthub_luck`): no-op while one runs, with no data
    /// picked, or while [`Self::run_blocked_reason`] refuses a run.
    pub(crate) fn start_luck(&mut self) {
        if self.luck_rx.is_some() {
            return;
        }
        let Some(slice) = self.picker.selected() else { return };
        if let Some(reason) = self.run_blocked_reason() {
            self.luck_last = Some(Err(RunError::Data(reason.to_string())));
            return;
        }
        self.luck_last = None;
        self.luck_rx = Some(spawn_backtesthub_luck(
            self.backend_dial(),
            self.hub_keys.clone(),
            self.current_spec(),
            slice,
            self.strategy_page.luck_permutations,
            self.run_engine(),
            self.price_channel(),
        ));
        self.strategy_page.ran_check = true;
    }

    /// The right half: Claude (`crate::studio::claude_tab`), Progress, Indicators and History
    /// (`crate::studio::right_tabs`), and Info.
    fn strategy_right_ui(&mut self, ui: &mut egui::Ui) {
        if self.strategy_page.right == StudioStrategyRight::Claude {
            self.claude_foot_ui(ui);
        }
        let tab = |value, label| ThemeTab { value, label, count: None };
        let row = [
            tab(StudioStrategyRight::Claude, "Claude"),
            tab(StudioStrategyRight::Progress, "Progress"),
            tab(StudioStrategyRight::Indicators, "Indicators"),
            tab(StudioStrategyRight::History, "History"),
            tab(StudioStrategyRight::Info, "Info"),
        ];
        tabs::underline(ui, &mut self.strategy_page.right, &row);
        ui.add_space(space::SM);
        let right = self.strategy_page.right;
        if right == StudioStrategyRight::Claude {
            return self.claude_tab_ui(ui);
        }
        egui::ScrollArea::vertical()
            .id_salt(("studio-strategy-right", right as u8))
            .auto_shrink([false, false])
            .show(ui, |ui| match right {
                StudioStrategyRight::Claude => {}
                StudioStrategyRight::Progress => self.progress_tab_ui(ui, false),
                StudioStrategyRight::Indicators => self.indicators_tab_ui(ui),
                StudioStrategyRight::History => self.progress_tab_ui(ui, true),
                StudioStrategyRight::Info => self.strategy_info_ui(ui),
            });
    }

    /// Info: what the open strategy is, then the SDK source viewer (the tree, and the file it opened).
    fn strategy_info_ui(&mut self, ui: &mut egui::Ui) {
        let file = self.save_target().trim().to_string();
        let language = if self.buffer_is_rust { "Rust" } else { "Rhai" };
        let sdk = self.strategy_sdk_pin().map_or_else(|| "–".to_string(), |pin| pin.to_string());
        let build = self.editor_built_sha().map_or_else(|| "–".to_string(), str::to_string);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::XL;
            section::meta_cell(
                ui,
                "File",
                if file.is_empty() { "Not saved yet" } else { &file },
                true,
            );
            section::meta_cell(ui, "Language", language, false);
            if self.buffer_is_rust {
                section::meta_cell(ui, "SDK", &sdk, true);
                section::meta_cell(ui, "Build", build.get(..8).unwrap_or(&build), true);
            }
        });
        ui.add_space(space::LG);
        self.sdk_source_ui(ui);
        if self.center == StudioCenterView::SdkFile {
            ui.add_space(space::SM);
            if self.sdk_source.file_ui(ui, self.sdk_file_rx.is_some()) {
                self.center = StudioCenterView::Backtest;
            }
        }
    }
}
