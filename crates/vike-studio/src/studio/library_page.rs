//! The Library and Indicators pages of the pages shell, over the one `StudioState` (decision 0335: the
//! structure the Studio has on the site).
//!
//! **Library** (`crate::panes::library`): the examples of the server's strategy catalogue as cards, each
//! with the user's own last backtest of it. A click opens the example on the strategy page
//! ([`StudioState::open_example_page`]): its file is READ, never copied, and where the user ran it before,
//! that run's saved result is read back (`crate::backend::backtesthub::saved_run`, as a run's result page
//! reads it) and the page opens on its Performance tab. Nothing is written to the server until "Save to my
//! strategies", the strategy page's own Save: the server puts the copy in the user's folder under the
//! example's name, where it hides the library's file.
//!
//! **An untouched example runs AS ITS FILE**, as every untouched Rhai file does
//! ([`StudioState::runs_as_its_file`]), so its saved run names the example's path and its card finds it; an
//! edited text is a draft.
//!
//! **Indicators** (`crate::panes::indicators`'s `page_ui`): the registry as cards, and a side panel for the
//! selected one with the preview over the user's own data, the classic pane's Compute.

use super::strategy_page::StudioStrategyTab;
use super::workers::{StudioWorkerDelivery, poll_worker};
use super::*;
use crate::backend::backtesthub::StudioRunView;
use crate::backend::backtesthub::saved_run::{StudioSavedRun, spawn_backtesthub_saved_run};
use crate::panes::home::HOME_NEEDS_A_SERVER;
use crate::panes::library::{StudioLibraryAction, StudioLibraryFacts};
use vike_runs::RunKind;
use vike_ui_theme::metrics::space;

/// What the side panel says of an indicator the server lets no strategy call, before the server's reason.
const INDICATOR_NOT_CALLABLE: &str = "A strategy cannot call this indicator on the backtest server";

impl StudioState {
    /// The Library page.
    pub(super) fn library_ui(&mut self, ui: &mut egui::Ui) {
        // Without a server the page says so and how to connect; a server with no catalogue says why.
        let unreachable = match (self.server_connection(), self.strategy_catalog()) {
            (Err(why), _) => Some(format!("{HOME_NEEDS_A_SERVER}\n\n{why}")),
            (Ok(()), Err(why)) => Some(why.to_string()),
            (Ok(()), Ok(_)) => None,
        };
        let served = self.catalog.as_ref().and_then(|catalog| catalog.as_ref().ok());
        let examples = match &unreachable {
            Some(why) => Err(why.as_str()),
            None => Ok(served.map_or(&[][..], |catalog| catalog.templates.as_slice())),
        };
        let facts = StudioLibraryFacts {
            examples,
            runs: self.home.runs.as_ref().and_then(|runs| runs.as_ref().ok()),
        };
        let action = self.library.ui(ui, facts);
        if let Some(why) = self.strategy_page.example_refused {
            ui.colored_label(ThemeStatus::Warning.color(), why);
        }
        if let Some(StudioLibraryAction::Open { file, run }) = action {
            self.open_example_page(file, run);
        }
    }

    /// Open the library example `file` on the strategy page, from the Library or from Home. Its text is read
    /// as any server file's ([`Self::open_strategy_page`]); `run` is the index, in the loaded runs list, of
    /// the user's last backtest of it, whose saved result is read back and shown when it arrives
    /// ([`Self::tick_example`]). While no file opens ([`Self::open_blocked_reason`]) nothing opens, and the
    /// Library says why.
    pub fn open_example_page(&mut self, file: String, run: Option<usize>) {
        if let Some(why) = self.open_blocked_reason() {
            self.page = StudioPage::Library;
            self.strategy_page.example_refused = Some(why);
            return;
        }
        let listed = self.home.runs.as_ref().and_then(|runs| runs.as_ref().ok());
        let run = run.and_then(|index| listed?.runs.get(index)).map(|row| row.run_id.clone());
        self.open_strategy_page(file.clone());
        // The example's page stands under the Library's row of the menu, where its way back leads.
        self.page = StudioPage::Library;
        self.strategy_page.example = true;
        // Another strategy is on screen: the last one's result is not its.
        if !self.running {
            self.last = None;
        }
        self.strategy_page.example_rx = run.map(|run| {
            spawn_backtesthub_saved_run(
                self.backend.address().to_string(),
                self.hub_keys.clone(),
                run,
                RunKind::Backtest,
                file,
            )
        });
    }

    /// Fold in the open example's last result on its way ([`Self::poll`] calls it every frame): it becomes
    /// the result the page's tabs draw, and the page turns to Performance. A run started since, or an open
    /// still waiting on its question over unsaved changes, keeps what is on screen.
    pub(super) fn tick_example(&mut self) {
        let read = match poll_worker(&mut self.strategy_page.example_rx) {
            StudioWorkerDelivery::Ready(read) => read,
            StudioWorkerDelivery::Failed => {
                let words = "the last result's worker ended without answering";
                self.strategy_page.example_error = Some(words.to_string());
                return;
            }
            StudioWorkerDelivery::Pending => return,
        };
        match read {
            Ok(StudioSavedRun::Backtest(summary))
                if !self.running && self.pending_open.is_none() =>
            {
                self.last = Some(Ok(StudioRunView { summary: *summary }));
                self.strategy_page.tab = StudioStrategyTab::Performance;
            }
            Ok(_) => {}
            Err(why) => self.strategy_page.example_error = Some(why),
        }
    }

    /// The Indicators page: the pane is taken out for the frame so it reads the server's catalogue beside
    /// its own state, as the classic shell's tool pane does.
    pub(super) fn indicators_page_ui(&mut self, ui: &mut egui::Ui) {
        let mut pane = std::mem::take(&mut self.indicators);
        pane.page_ui(ui, self.strategy_catalog().map(|_| &self.catalog_calls));
        self.indicators = pane;
    }

    /// The Indicators page's side panel, while an indicator is selected: Close, what the server says of
    /// calling it, the data the preview reads, then the pane's sliders, Compute and plot.
    pub(super) fn indicator_detail_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(space::SM);
        if ui.button((icons::CANCEL, "Close")).clicked() {
            self.indicators.selected_name = None;
            return;
        }
        let name = self.indicators.selected_name.unwrap_or_default();
        if let Ok(calls) = self.strategy_catalog().map(|_| &self.catalog_calls) {
            match calls.get(name) {
                Some((true, None)) => {}
                Some((true, Some(spellings))) => {
                    ui.add(egui::Label::new(egui::RichText::new(spellings).weak()).wrap());
                }
                Some((false, why)) => {
                    let why = why.as_deref().unwrap_or_default();
                    let words = format!("{INDICATOR_NOT_CALLABLE}. {why}");
                    ui.colored_label(ThemeStatus::Warning.color(), words);
                }
                None => {
                    ui.colored_label(ThemeStatus::Warning.color(), INDICATOR_NOT_CALLABLE);
                }
            }
        }
        ui.horizontal_wrapped(|ui| self.picker.ui(ui));
        ui.add_space(space::SM);
        egui::ScrollArea::vertical().id_salt("studio-indicator-detail-scroll").show(ui, |ui| {
            if self.indicators.detail_ui(ui) {
                self.compute_indicator_preview();
            }
        });
    }
}
