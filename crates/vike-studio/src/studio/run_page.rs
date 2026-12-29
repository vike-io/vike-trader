//! The Backtests and Walk-forward pages of the pages shell, and the RESULT PAGE of one saved run, over the
//! one `StudioState` (decision 0335: the structure the Studio has on the site).
//!
//! Each of the two pages has two faces, as Strategies has: the LIST (`crate::panes::backtests`, over the runs
//! list Home already holds) and, once a row is opened, that run's result page. Home's recent rows open the
//! same page ([`StudioState::open_run_page`]).
//!
//! **Opening a run runs nothing.** A finished run's saved parts are read back
//! (`crate::backend::backtesthub::saved_run`) and drawn by the results pane's own functions
//! (`crate::panes::results::page`): a backtest's tabs, a walk-forward's windows and curve, a luck test's
//! histogram, a search's heat map and table. A run that did not finish says so and can still be deleted.
//!
//! [`StudioRunPage`] also holds what the result TABS need beside a summary, for whichever result is on
//! screen, this page's or the strategy page's ([`StudioState::tick_result_extras`]): every closed trade's
//! result, read once for the Analysis and Monte Carlo tabs, and what the run's strategy printed. In memory
//! only.

use super::workers::{StudioWorkerDelivery, poll_worker};
use super::*;
use crate::backend::backtesthub::saved_run::{
    StudioRunLog, StudioSavedRun, StudioTradeResults, spawn_backtesthub_run_delete,
    spawn_backtesthub_run_log, spawn_backtesthub_saved_run, spawn_backtesthub_trade_results,
};
use crate::panes::backtests::{StudioRunsAction, StudioRunsFace, StudioRunsFacts, StudioRunsPane};
use crate::panes::home::{StudioHomeServer, kind_word, minute, quiet};
use crate::panes::results::page::{StudioResultExtras, StudioResultTab, result_tab_ui};
use vike_backtesthub_client::proto::FEATURE_HOME_FILES;
use vike_backtesthub_client::study::RunStateWire;
use vike_runs::RunKind;
use vike_ui_theme::components::tabs::{self, ThemeTab};
use vike_ui_theme::components::{card, dialog};
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

/// The button that asks to delete the open run, and the dialog's own.
pub(crate) const DELETE_RUN: &str = "Delete";
pub(crate) const DELETE_FOR_GOOD: &str = "Delete for good";

/// The delete dialog's title and its sentence.
pub(crate) const DELETE_TITLE: &str = "Delete this run?";
const DELETE_WORDS: &str = "Its result, its trades and its curve are removed from the server. This cannot be \
     undone. The strategy itself stays.";

/// The result page of a run that did not finish.
pub(crate) const RUN_NOT_FINISHED: &str = "This run did not finish, so it has no result to show.";

/// What the run setup says after a search was stopped from this window.
pub(crate) const SEARCH_STOPPED: &str = "This search was stopped before it finished: a stopped search has no \
     table. Run it again to see its results.";

/// Why the result tabs have no trades to read: nothing on the server holds the run.
const RUN_NOT_SAVED: &str = "the server keeps no saved copy of this run";

/// The run whose result page is open: its row of the runs list, as it was when opened.
#[derive(Debug, Clone)]
pub struct StudioOpenRun {
    pub run: String,
    pub kind: RunKind,
    pub state: RunStateWire,
    /// The strategy file it ran, empty when its row names none.
    pub file: String,
    pub started_ms: Option<i64>,
}

/// The two run lists, the open run's result page, and the result tabs' extras. In memory only.
#[derive(Debug, Default)]
pub struct StudioRunPage {
    pub backtests: StudioRunsPane,
    pub walkforwards: StudioRunsPane,
    /// The run whose result page is drawn in place of its list.
    pub open: Option<StudioOpenRun>,
    pub tab: StudioResultTab,
    /// The open run read back, or why it was not; `None` while it is on its way (and for a run that did not
    /// finish, always).
    pub(crate) shown: Option<Result<StudioSavedRun, String>>,
    shown_rx: Option<Receiver<Result<StudioSavedRun, String>>>,
    /// What the result tabs hold beside the summary on screen.
    pub(crate) extras: StudioResultExtras,
    closed_rx: Option<Receiver<Result<StudioTradeResults, String>>>,
    log_rx: Option<Receiver<StudioRunLog>>,
    /// Whether the delete dialog is open.
    pub(crate) delete_asked: bool,
    delete_rx: Option<Receiver<Result<String, String>>>,
    pub(crate) delete_error: Option<String>,
    /// Whether the larger page of the runs list was asked for ("Load more").
    pub(crate) more_asked: bool,
    /// Whether the last search started here was stopped before it answered.
    pub(crate) search_stopped: bool,
}

impl StudioState {
    /// Open the result page of the run at `index` of the loaded runs list: the pages shell on its list's
    /// page, and for a finished run its saved parts on their way.
    pub fn open_run_page(&mut self, index: usize) {
        let Some(Ok(list)) = &self.home.runs else { return };
        let Some(row) = list.runs.get(index) else { return };
        let open = StudioOpenRun {
            run: row.run_id.clone(),
            kind: row.kind,
            state: row.state,
            file: row.strategy_file.clone().unwrap_or_default(),
            started_ms: row.started_ms,
        };
        self.shell = StudioShell::Pages;
        self.page = match StudioRunsFace::Walkforward.lists(open.kind) {
            true => StudioPage::Walkforward,
            false => StudioPage::Backtests,
        };
        let page = &mut self.run_page;
        page.tab = StudioResultTab::default();
        page.shown = None;
        page.delete_asked = false;
        page.delete_error = None;
        page.shown_rx = matches!(open.state, RunStateWire::Finished).then(|| {
            spawn_backtesthub_saved_run(
                vike_client::resolved::hub_dial(self.backend.address(), self.hub_proxy),
                self.hub_keys.clone(),
                open.run.clone(),
                open.kind,
                open.file.clone(),
            )
        });
        page.open = Some(open);
    }

    /// The Backtests or the Walk-forward page with no run open: its list.
    pub(super) fn runs_list_ui(&mut self, ui: &mut egui::Ui, face: StudioRunsFace) {
        let checking = self.server_check_rx.is_some();
        let unreachable = self.server_connection().err().map(str::to_string);
        let server = match (&unreachable, checking) {
            (_, true) => StudioHomeServer::Checking,
            (None, false) => StudioHomeServer::Connected,
            (Some(why), false) => StudioHomeServer::NotConnected(why),
        };
        let facts = StudioRunsFacts {
            server,
            runs: self.home.runs.as_ref(),
            refused: self.home_runs_refused(),
            all_asked: self.run_page.more_asked,
        };
        let pane = match face {
            StudioRunsFace::Backtests => &mut self.run_page.backtests,
            StudioRunsFace::Walkforward => &mut self.run_page.walkforwards,
        };
        match pane.ui(ui, face, facts) {
            Some(StudioRunsAction::Open(index)) => self.open_run_page(index),
            Some(StudioRunsAction::LoadMore) => {
                self.run_page.more_asked = true;
                self.home_asked = false;
            }
            None => {}
        }
    }

    /// The header's line of a run's result page: the way back to its list, what the run is and when.
    pub(super) fn run_title_ui(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        let back = self.page.label();
        if ui.button(back).on_hover_text("Back to the list").clicked() {
            self.run_page.open = None;
            return;
        }
        let Some(open) = &self.run_page.open else { return };
        ui.label(icons::DISCLOSE_CLOSED.rich().color(tk.theme.text_tertiary));
        let name = match open.file.as_str() {
            "" => open.run.as_str(),
            file => file,
        };
        ui.label(
            egui::RichText::new(name).font(tk.mono(ThemeTextRole::Title)).color(tk.theme.text),
        );
        chip::badge(ui, kind_word(open.kind, open.state), ThemeStatus::Muted);
        if let Some(ms) = open.started_ms {
            ui.label(egui::RichText::new(format!("{} UTC", minute(ms))).weak());
        }
    }

    /// The open run's result page.
    pub(super) fn run_page_ui(&mut self, ui: &mut egui::Ui) {
        self.delete_dialog_ui(ui.ctx());
        let Some(open) = self.run_page.open.clone() else { return };
        ui.horizontal(|ui| {
            quiet(ui, &format!("Run {}", open.run));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut delete = ThemeButtonAction::danger((icons::REMOVE, DELETE_RUN));
                let why = match self.run_page.delete_rx.is_some() {
                    true => Some("This run is being deleted."),
                    false => self.role_blocked_reason(&delete_request(&open.run)),
                };
                if let Some(why) = why {
                    delete = delete.disabled_because(why);
                }
                if ui.add(delete).on_hover_text("Remove this run from the server").clicked() {
                    self.run_page.delete_asked = true;
                    self.run_page.delete_error = None;
                }
                if !open.file.is_empty() && ui.button("Open the strategy").clicked() {
                    self.open_strategy_page(open.file.clone());
                }
            });
        });
        ui.add_space(space::SM);
        if !matches!(open.state, RunStateWire::Finished) {
            state::view(ui, ThemeEmptyPane::Empty(RUN_NOT_FINISHED));
            return;
        }
        // The tabs' extras are asked for before the result is borrowed to draw it.
        if matches!(self.run_page.shown, Some(Ok(StudioSavedRun::Backtest(_)))) {
            self.tick_result_extras(&open.run, self.run_page.tab);
        }
        let asked = match &self.run_page.shown {
            None => {
                state::view(ui, ThemeEmptyPane::Loading("Reading the saved run…"));
                None
            }
            Some(Err(why)) => {
                state::view(ui, ThemeEmptyPane::Unreachable(why));
                None
            }
            Some(Ok(StudioSavedRun::Backtest(summary))) => {
                let row = result_tab_row(summary.n_trades, true);
                tabs::underline(ui, &mut self.run_page.tab, &row);
                ui.add_space(space::SM);
                result_tab_ui(
                    ui,
                    self.backend.catalog_key(),
                    self.run_page.tab,
                    summary,
                    &self.trades,
                    &mut self.run_page.extras,
                    None,
                )
            }
            Some(Ok(StudioSavedRun::Walkforward(walk))) => {
                card::card(ui, |ui| {
                    // The windows' table, then the curve at its own height: the page scrolls.
                    let size =
                        egui::vec2(ui.available_width(), studio::WALKFORWARD_PLOT_HEIGHT * 2.0);
                    ui.allocate_ui(size, |ui| walkforward_view(ui, walk, &[]));
                });
                None
            }
            Some(Ok(StudioSavedRun::Luck(luck))) => {
                crate::panes::results::luck::luck_ui(ui, luck);
                None
            }
            Some(Ok(StudioSavedRun::Search(sweep))) => {
                card::card(ui, |ui| {
                    quiet(ui, "Every combination the search tried; the best is marked.");
                    // A saved search's profile is not read, so a point of it is not opened from here.
                    crate::panes::param_scan::scan_results_ui(ui, sweep, None);
                });
                None
            }
        };
        if let Some(action) = asked {
            self.on_results_action(action, (open.run, None));
        }
    }

    /// The delete dialog, while it is open: the sentence, then "Delete for good" or Cancel; a refusal is
    /// said in it.
    fn delete_dialog_ui(&mut self, context: &egui::Context) {
        if !self.run_page.delete_asked {
            return;
        }
        let Some(run) = self.run_page.open.as_ref().map(|open| open.run.clone()) else { return };
        let deleting = self.run_page.delete_rx.is_some();
        let (mut delete, mut cancel) = (false, false);
        let ((), dismissed) = dialog::dialog(context, "studio-delete-run", DELETE_TITLE, |ui| {
            ui.label(DELETE_WORDS);
            if let Some(why) = &self.run_page.delete_error {
                ui.colored_label(ThemeStatus::Error.color(), format!("Not deleted: {why}"));
            }
            ui.add_space(space::SM);
            ui.horizontal(|ui| {
                let mut go = ThemeButtonAction::danger((icons::REMOVE, DELETE_FOR_GOOD));
                if deleting {
                    go = go.disabled_because("This run is being deleted.");
                }
                delete = ui.add(go).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if delete {
            self.run_page.delete_error = None;
            self.run_page.delete_rx =
                Some(spawn_backtesthub_run_delete(self.backend_dial(), self.hub_keys.clone(), run));
        } else if cancel || dismissed {
            self.run_page.delete_asked = false;
        }
    }

    /// **Ask for what the result tab `tab` of the run `run` needs beside its summary**, once: every closed
    /// trade's result for Analysis and Monte Carlo, what the strategy printed for the log. Another run on
    /// screen starts them again. A run nothing saved (`run` empty) has neither.
    pub(super) fn tick_result_extras(&mut self, run: &str, tab: StudioResultTab) {
        let page = &mut self.run_page;
        if page.extras.run != run {
            page.extras = StudioResultExtras { run: run.to_string(), ..Default::default() };
            page.closed_rx = None;
            page.log_rx = None;
        }
        let saved = !run.is_empty();
        let (address, proxy, keys) = (self.backend.address(), self.hub_proxy, &self.hub_keys);
        let wants_trades = matches!(tab, StudioResultTab::Analysis | StudioResultTab::MonteCarlo);
        if wants_trades && page.extras.closed.is_none() && page.closed_rx.is_none() {
            match saved {
                true => {
                    page.closed_rx = Some(spawn_backtesthub_trade_results(
                        vike_client::resolved::hub_dial(address, proxy),
                        keys.clone(),
                        run.to_string(),
                    ));
                }
                false => page.extras.closed = Some(Err(RUN_NOT_SAVED.to_string())),
            }
        }
        if tab == StudioResultTab::Log && page.extras.log.is_none() && page.log_rx.is_none() {
            let older = self
                .server_check
                .as_ref()
                .and_then(|check| check.as_ref().ok())
                .is_some_and(|features| !features.iter().any(|f| f == FEATURE_HOME_FILES));
            match (older, saved) {
                (true, _) => page.extras.log = Some(StudioRunLog::OlderServer),
                (false, false) => page.extras.log = Some(StudioRunLog::Nothing),
                (false, true) => {
                    page.log_rx = Some(spawn_backtesthub_run_log(
                        vike_client::resolved::hub_dial(address, proxy),
                        keys.clone(),
                        run.to_string(),
                    ));
                }
            }
        }
    }

    /// Fold in the run page's answers on their way ([`Self::poll`] calls it every frame): the open run, the
    /// tabs' trades and log, a delete.
    pub(super) fn tick_run_page(&mut self) {
        let page = &mut self.run_page;
        match poll_worker(&mut page.shown_rx) {
            StudioWorkerDelivery::Ready(read) => page.shown = Some(read),
            StudioWorkerDelivery::Failed => page.shown = Some(Err(worker_ended())),
            StudioWorkerDelivery::Pending => {}
        }
        match poll_worker(&mut page.closed_rx) {
            // Worked out here, once: the tabs draw it every frame (`StudioTradeAnalysis`).
            StudioWorkerDelivery::Ready(read) => page.extras.closed = Some(read.map(Into::into)),
            StudioWorkerDelivery::Failed => page.extras.closed = Some(Err(worker_ended())),
            StudioWorkerDelivery::Pending => {}
        }
        match poll_worker(&mut page.log_rx) {
            StudioWorkerDelivery::Ready(log) => page.extras.log = Some(log),
            StudioWorkerDelivery::Failed => {
                page.extras.log = Some(StudioRunLog::Refused(worker_ended()));
            }
            StudioWorkerDelivery::Pending => {}
        }
        match poll_worker(&mut page.delete_rx) {
            StudioWorkerDelivery::Ready(Ok(run)) => {
                // The run is gone: its page closes and the list is asked again.
                if page.open.as_ref().is_some_and(|open| open.run == run) {
                    page.open = None;
                    page.shown = None;
                }
                page.delete_asked = false;
                self.home_asked = false;
            }
            StudioWorkerDelivery::Ready(Err(why)) => page.delete_error = Some(why),
            StudioWorkerDelivery::Failed => page.delete_error = Some(worker_ended()),
            StudioWorkerDelivery::Pending => {}
        }
    }

    /// Whether a read of the run page is on its way (the shell repaints while one is).
    pub(super) fn run_page_waiting(&self) -> bool {
        let page = &self.run_page;
        page.shown_rx.is_some()
            || page.closed_rx.is_some()
            || page.log_rx.is_some()
            || page.delete_rx.is_some()
    }
}

/// The request a delete of the saved run `run` sends: what the role is judged by.
fn delete_request(run: &str) -> vike_backtesthub_client::proto::Request {
    vike_backtesthub_client::proto::Request::HomeFile(
        vike_backtesthub_client::home_files::HomeFileRequest::Delete {
            path: format!("runs/{run}"),
            confirm_live: false,
        },
    )
}

/// What a read says when its worker thread ended without answering.
fn worker_ended() -> String {
    // not-a-refusal: a worker thread of this process ended; no person caused it or can fix it
    "the read's worker ended without answering".to_string()
}

/// The result tab row: `trades` is the Trades tab's count; `log` adds the log's tab (the strategy page
/// shows its log under the code instead).
pub(crate) fn result_tab_row(trades: usize, log: bool) -> Vec<ThemeTab<'static, StudioResultTab>> {
    let tab = |value, label| ThemeTab { value, label, count: None };
    let mut row = vec![
        tab(StudioResultTab::Performance, "Performance"),
        ThemeTab {
            value: StudioResultTab::Trades,
            label: "Trades",
            count: u64::try_from(trades).ok(),
        },
        tab(StudioResultTab::Analysis, "Analysis"),
        tab(StudioResultTab::MonteCarlo, "Monte Carlo"),
    ];
    if log {
        row.push(tab(StudioResultTab::Log, "Log"));
    }
    row
}
