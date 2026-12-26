//! The strategy page's right-half tabs beside Claude and Info, over the one `StudioState` (decision 0335):
//! **Progress** and **History** (`crate::panes::progress`: the open file's runs of the list Home holds) and
//! **Indicators** (`crate::panes::indicators`'s `tab_ui`, the Indicators page's own pane and state, with
//! Insert).
//!
//! No tab starts anything. A Progress button opens the place to act (the run setup, a run's result page,
//! the Backtests list, the Claude tab); the run itself waits for the Run button there, which carries its
//! price. Insert writes one Rhai call into the editor's buffer at the cursor and saves nothing.

use super::strategy_page::{StudioRunKind, StudioRunSetup, StudioStrategyRight, StudioStrategyTab};
use super::*;
use crate::panes::backtests::StudioRunsPane;
use crate::panes::home::quiet;
use crate::panes::indicators::{CARD_NOT_CALLABLE, insert_call};
use crate::panes::progress::{StudioProgressAction, StudioProgressFacts, StudioProgressWay};
use vike_ui_theme::metrics::space;

/// The Indicators tab's button.
pub(crate) const INSERT: &str = "Insert";

/// Why Insert waits over a Rust file.
pub(crate) const INSERT_NEEDS_RHAI: &str = "Insert writes a Rhai call. A Rust file keeps an indicator as a \
     value it builds once and feeds every bar, so there is no single call to insert. Its type is in the SDK \
     source, under Info.";

impl StudioState {
    /// Whether the open strategy is saved to a file, backtested, and checked: the steps of the bar and of
    /// the Progress tab.
    pub(super) fn strategy_steps(&self) -> [bool; 3] {
        [
            !self.save_target().trim().is_empty(),
            self.strategy_page_figures().is_some(),
            self.strategy_page_checked(),
        ]
    }

    /// The Progress tab, or with `history` the History tab: the pane is taken out for the frame so it
    /// reads the runs list beside its own kept words.
    pub(super) fn progress_tab_ui(&mut self, ui: &mut egui::Ui, history: bool) {
        let mut pane = std::mem::take(&mut self.strategy_page.progress);
        let facts = StudioProgressFacts {
            file: self.save_target(),
            unreachable: self.server_connection().err(),
            runs: self.home.runs.as_ref(),
            refused: self.home_runs_refused(),
            steps: self.strategy_steps(),
            saves: &self.strategy_page.saves,
        };
        let action = match history {
            true => pane.history_ui(ui, facts),
            false => pane.progress_ui(ui, facts),
        };
        self.strategy_page.progress = pane;
        match action {
            Some(StudioProgressAction::OpenRun(index)) => self.open_run_page(index),
            Some(StudioProgressAction::SetUp(way)) => {
                self.strategy_page.tab = StudioStrategyTab::Code;
                self.strategy_page.setup = Some(StudioRunSetup::Again);
                self.strategy_page.kind = match way {
                    StudioProgressWay::Backtest => StudioRunKind::Backtest,
                    StudioProgressWay::Walkforward => StudioRunKind::Walkforward,
                    StudioProgressWay::Luck => StudioRunKind::Luck,
                };
            }
            Some(StudioProgressAction::OpenClaude) => {
                self.strategy_page.right = StudioStrategyRight::Claude;
            }
            Some(StudioProgressAction::ShowRuns) => {
                // The Backtests list with its search on this file; the strategy stays open under its row.
                let search = self.save_target().to_string();
                self.run_page.open = None;
                self.run_page.backtests = StudioRunsPane { search, ..StudioRunsPane::default() };
                self.page = StudioPage::Backtests;
            }
            None => {}
        }
    }

    /// The Indicators tab: the pane's list, then the selected indicator's sliders, Compute with Insert
    /// beside it, and the preview. Insert writes the call a Rhai script types, at the sliders' values.
    pub(super) fn indicators_tab_ui(&mut self, ui: &mut egui::Ui) {
        let mut pane = std::mem::take(&mut self.indicators);
        let calls = self.strategy_catalog().map(|_| &self.catalog_calls);
        pane.tab_ui(ui, calls);
        ui.add_space(space::SM);
        let mut insert = None;
        let rust = self.buffer_is_rust;
        let compute = pane.detail_with(ui, |ui, meta, params| {
            let callable = match calls {
                Ok(calls) => calls.get(meta.name).is_some_and(|(callable, _)| *callable),
                Err(_) => true,
            };
            let why = match (rust, callable) {
                (true, _) => Some(INSERT_NEEDS_RHAI),
                (false, false) => Some(CARD_NOT_CALLABLE),
                (false, true) => None,
            };
            let mut button = ThemeButtonAction::secondary(INSERT);
            if let Some(why) = why {
                button = button.disabled_because(why);
            }
            let tip = "Write its call into the code at the cursor, with the values above";
            if ui.add(button).on_hover_text(tip).clicked() {
                insert = insert_call(meta, params, calls);
            }
        });
        // Said on the page, not only on hover: the button is off for the whole file.
        if rust && pane.selected_name.is_some() {
            ui.add_space(space::SM);
            quiet(ui, INSERT_NEEDS_RHAI);
        }
        self.indicators = pane;
        if let Some(call) = insert {
            self.editor.insert_at_cursor(&call);
            self.strategy_page.tab = StudioStrategyTab::Code;
        }
        if compute {
            self.compute_indicator_preview();
        }
    }
}
