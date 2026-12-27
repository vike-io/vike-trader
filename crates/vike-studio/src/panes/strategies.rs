//! The Strategies page of the Studio's pages shell: the backtest server's strategy files, each with its
//! language, its state and its newest run's return, and under them the strategies an older version saved on
//! this PC, each with "Save to my strategies". Nothing here computes: a number on this page is a field of the
//! server's runs list (`crate::panes::home`'s answers).
//!
//! The pane holds the search text and draws the two lists; `StudioState` hands the answers in and acts on a
//! click (`crate::studio::strategy_page`), as for every pane. A strategy saved on this PC is never deleted
//! from here: saving it to the server writes a server file and leaves the local file as it is.
//!
//! shortcut: the list cannot tell the user's own files from the library's (the server's row carries no owner),
//! so it shows every file with its folder; split it when the list answers an owner.

use vike_backtesthub_client::proto::{StrategyFileBuildWire, WireStrategyFile};
use vike_backtesthub_client::study::{WireListedRun, WireRunList};
use vike_model::time::epoch_ms_to_utc_date;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::state::{self, ThemeEmptyPane};
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card, chip};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;

use crate::panes::home::{heading, money_ink, quiet, signed_percent};
use crate::panes::saved::{StudioSavedStrategy, StudioStrategySource};

/// The sentence under the list's title.
pub(crate) const STRATEGIES_INTRO: &str = "Each one is a file saved on the server. Open one to change its code, \
     run it and ask Claude about it.";

/// The list over a server that holds no strategy file.
pub(crate) const STRATEGIES_NONE: &str =
    "No strategy files on the server yet: press New strategy to write the first.";

/// The title of the rows an older version saved on this PC.
pub(crate) const LOCAL_TITLE: &str = "Saved on this PC by an older version";

/// The button that writes a local row to the server.
pub(crate) const SAVE_TO_MINE: &str = "Save to my strategies";

/// Why a local row that names a server file is not saved to the server.
const LOCAL_IS_A_FILE: &str = "It already is a file on the server: open it from the list above.";

/// Why a local Rust row is not saved to the server.
const LOCAL_RUST_HAS_NO_TEXT: &str = "A Rust row keeps a file name and a build on this PC, never the code: open its file from the list above.";

/// What a click on the page asks of the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioStrategiesAction {
    /// Open this strategy file of the server on the strategy page.
    Open(String),
    /// Load this row of the local saved list and open it on the strategy page.
    OpenLocal(usize),
    /// Write this row of the local saved list to the server as a file. The local file is not touched.
    SaveLocal(usize),
}

/// What the shell knows that the page shows.
#[derive(Debug, Clone, Copy)]
pub struct StudioStrategiesFacts<'a> {
    /// The server's strategy files, or why they did not come; `None` until it answers.
    pub files: Option<&'a Result<Vec<WireStrategyFile>, String>>,
    /// The newest page of the server's runs, where it came.
    pub runs: Option<&'a WireRunList>,
    /// The strategies saved on this PC.
    pub local: &'a [StudioSavedStrategy],
    /// Why no file opens right now (one is opening, or the editor holds Rust no file holds).
    pub open_blocked: Option<&'a str>,
    /// Why a local Rhai row is not loaded over the editor right now.
    pub rhai_writer_blocked: Option<&'a str>,
    /// Why this connection saves no file (its role, or a save in flight).
    pub save_blocked: Option<&'a str>,
}

/// The Strategies page's own state.
#[derive(Debug, Default)]
pub struct StudioStrategiesPane {
    /// The search text: a row is shown while its path contains it, letter case aside.
    pub search: String,
}

impl StudioStrategiesPane {
    /// The server files `search` leaves, in the server's order.
    pub(crate) fn shown<'a>(&self, files: &'a [WireStrategyFile]) -> Vec<&'a WireStrategyFile> {
        let needle = self.search.trim().to_lowercase();
        files.iter().filter(|f| f.file.to_lowercase().contains(&needle)).collect()
    }

    /// The page. Answers what a click asked for.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioStrategiesFacts<'_>,
    ) -> Option<StudioStrategiesAction> {
        let mut action = None;
        card::card(ui, |ui| {
            heading(ui, "Your strategies");
            quiet(ui, STRATEGIES_INTRO);
            ui.add_space(space::SM);
            match facts.files {
                None => {
                    state::view(ui, ThemeEmptyPane::Loading("Reading the strategy files…"));
                }
                Some(Err(why)) => {
                    state::view(ui, ThemeEmptyPane::Unreachable(why));
                }
                Some(Ok(files)) if files.is_empty() => quiet(ui, STRATEGIES_NONE),
                Some(Ok(files)) => {
                    if let Some(open) = self.files_ui(ui, files, facts) {
                        action = Some(StudioStrategiesAction::Open(open));
                    }
                }
            }
        });
        if !facts.local.is_empty() {
            ui.add_space(space::LG);
            card::card(ui, |ui| {
                if let Some(asked) = local_ui(ui, facts) {
                    action = Some(asked);
                }
            });
        }
        action
    }

    /// The search field, the count and the table of files. Answers the file whose Open was clicked.
    fn files_ui(
        &mut self,
        ui: &mut egui::Ui,
        files: &[WireStrategyFile],
        facts: StudioStrategiesFacts<'_>,
    ) -> Option<String> {
        let tk = ThemeTokens::of(ui.ctx());
        ui.horizontal(|ui| {
            let name = ui.label(icons::SEARCH.before(ui.style(), "Search")).id;
            let field = ThemeInputField {
                hint: "Name, for example breakout",
                ..ThemeInputField::default()
            };
            input::text(ui, &mut self.search, field).labelled_by(name);
        });
        let shown = self.shown(files);
        quiet(ui, &format!("{} of {}", shown.len(), files.len()));
        ui.add_space(space::SM);
        let mut open = None;
        egui::Grid::new("studio-strategies-files").striped(true).num_columns(6).show(ui, |ui| {
            for title in ["Strategy", "Folder", "Code", "State", "Last backtest", ""] {
                ui.label(
                    egui::RichText::new(title)
                        .font(tk.font(ThemeTextRole::Caption))
                        .color(tk.theme.text_tertiary),
                );
            }
            ui.end_row();
            for file in shown {
                let (folder, name) = file.file.rsplit_once('/').unwrap_or(("", &file.file));
                ui.label(egui::RichText::new(name).font(tk.mono(ThemeTextRole::Strong)));
                ui.label(egui::RichText::new(if folder.is_empty() { "–" } else { folder }).weak());
                chip::badge(ui, language_word(&file.file), ThemeStatus::Muted);
                state_cell(ui, file);
                last_backtest_cell(ui, &tk, newest_run_of(facts.runs, &file.file));
                let button = ui
                    .add_enabled(facts.open_blocked.is_none(), egui::Button::new("Open"))
                    .on_disabled_hover_text(facts.open_blocked.unwrap_or_default());
                if icons::named(button, &format!("Open {}", file.file)).clicked() {
                    open = Some(file.file.clone());
                }
                ui.end_row();
            }
        });
        open
    }
}

/// The rows saved on this PC: each with its kind, its name, Open and "Save to my strategies".
fn local_ui(ui: &mut egui::Ui, facts: StudioStrategiesFacts<'_>) -> Option<StudioStrategiesAction> {
    let mut action = None;
    heading(ui, LOCAL_TITLE);
    let n = facts.local.len();
    let these = if n == 1 { "This strategy is" } else { "These strategies are" };
    quiet(
        ui,
        &format!(
            "{these} in a file on this PC, where only this PC sees {}. Save one to the server to keep it \
             with the others; the file on this PC stays as it is.",
            if n == 1 { "it" } else { "them" }
        ),
    );
    ui.add_space(space::SM);
    for (i, row) in facts.local.iter().enumerate() {
        ui.horizontal(|ui| {
            chip::badge(ui, row.source.label(), ThemeStatus::Muted);
            ui.label(&row.name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save_why = match row.source {
                    StudioStrategySource::Rhai => facts.save_blocked,
                    StudioStrategySource::File => Some(LOCAL_IS_A_FILE),
                    StudioStrategySource::Rust => Some(LOCAL_RUST_HAS_NO_TEXT),
                };
                let save = ui
                    .add_enabled(save_why.is_none(), egui::Button::new((icons::SAVE, SAVE_TO_MINE)))
                    .on_hover_text("Write it to the server as a file. The file on this PC stays.")
                    .on_disabled_hover_text(save_why.unwrap_or_default());
                if icons::named(save, &format!("{SAVE_TO_MINE}: {}", row.name)).clicked() {
                    action = Some(StudioStrategiesAction::SaveLocal(i));
                }
                let open_why = match row.source {
                    StudioStrategySource::Rhai => facts.rhai_writer_blocked,
                    StudioStrategySource::File | StudioStrategySource::Rust => None,
                };
                let open = ui
                    .add_enabled(open_why.is_none(), egui::Button::new("Open"))
                    .on_disabled_hover_text(open_why.unwrap_or_default());
                if icons::named(open, &format!("Open saved {}", row.name)).clicked() {
                    action = Some(StudioStrategiesAction::OpenLocal(i));
                }
            });
        });
    }
    action
}

/// A strategy file's language, by its extension, as the page words it.
pub(crate) fn language_word(file: &str) -> &'static str {
    if file.to_ascii_lowercase().ends_with(".rs") { "Rust" } else { "Rhai" }
}

/// The newest listed run of `file` that carries a return (the list is newest first).
pub(crate) fn newest_run_of<'a>(
    runs: Option<&'a WireRunList>,
    file: &str,
) -> Option<&'a WireListedRun> {
    runs?.runs.iter().find(|run| {
        run.strategy_file.as_deref() == Some(file) && run.figures.total_return.is_some()
    })
}

/// A file's state in a word: broken (why on hover), else a Rust file's build state; nothing for a Rhai
/// file that reads.
fn state_cell(ui: &mut egui::Ui, file: &WireStrategyFile) {
    if !file.broken.is_empty() {
        chip::badge(ui, "Broken", ThemeStatus::Error).on_hover_text(file.broken.as_str());
        return;
    }
    let Some(build) = &file.build else {
        ui.label("");
        return;
    };
    let (word, status) = match build {
        StrategyFileBuildWire::Built { .. } => ("Built", ThemeStatus::Ok),
        StrategyFileBuildWire::BuildFailed { .. } => ("Build failed", ThemeStatus::Error),
        StrategyFileBuildWire::CannotRunHere { .. } => ("Cannot run here", ThemeStatus::Warning),
        StrategyFileBuildWire::NotBuilt => ("Not built", ThemeStatus::Muted),
    };
    chip::badge(ui, word, status).on_hover_text(build.to_string());
}

/// A file's newest run: its return in the money colour and its day, or that it was not tested.
fn last_backtest_cell(ui: &mut egui::Ui, tk: &ThemeTokens, run: Option<&WireListedRun>) {
    let Some((run, total)) = run.and_then(|run| Some((run, run.figures.total_return?))) else {
        ui.label(egui::RichText::new("Not tested yet").weak());
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(signed_percent(total))
                .font(tk.mono(ThemeTextRole::Body))
                .color(money_ink(tk, total)),
        );
        if let Some(ms) = run.started_ms {
            ui.label(egui::RichText::new(epoch_ms_to_utc_date(ms)).weak());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> WireStrategyFile {
        WireStrategyFile {
            file: path.to_string(),
            build: None,
            broken: String::new(),
            edited: false,
        }
    }

    /// The search keeps the rows whose path holds the text, letter case aside; blank keeps every row.
    #[test]
    fn the_search_filters_by_path_and_ignores_case() {
        let files = [file("trend/Breakout.rhai"), file("mean/revert.rs")];
        let mut pane = StudioStrategiesPane::default();
        assert_eq!(pane.shown(&files).len(), 2);
        pane.search = " BREAK ".to_string();
        let shown = pane.shown(&files);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].file, "trend/Breakout.rhai");
        assert_eq!(language_word("mean/revert.rs"), "Rust");
        assert_eq!(language_word("trend/Breakout.rhai"), "Rhai");
    }
}
