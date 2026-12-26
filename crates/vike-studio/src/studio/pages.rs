//! The Studio's PAGES shell: the structure the Studio has on the site, in the desktop
//! (`docs/decisions/0335-the-studio-has-one-structure-on-the-site-and-in-the-desktop.md`). A left menu of
//! pages with the jobs box and the units block under it, a header with the server line, and the open page.
//!
//! It stands BESIDE the classic shell (`crate::studio::shell`) over the one `StudioState`: the same editor
//! buffer, picker, run workers, results and chat, so a switch loses nothing. Which shell draws is
//! [`StudioShell`], in memory only: every session opens on this one, on Home, and the classic one stays a
//! click away until it is deleted on the owner's word (neither is in the workspace file).
//!
//! The Strategies page has two faces, the list and the open strategy's page, both in
//! `crate::studio::strategy_page`; the open strategy's page fills the window under the header (no page
//! column), and the header's left end is then its line (the way back, the name, the steps).
//!
//! An example opened from the Library is that same strategy page under the Library's row of the menu
//! (`crate::studio::library_page`), and the Indicators page puts the selected indicator in a side panel.
//!
//! **Adding a page:** a [`StudioPage`] variant already exists for each of the nine and so does its
//! `studio_page` row of `ui-theme.toml` (label, glyph). Build its pane under `crate::panes`, add the variant
//! to [`StudioPage::BUILT`] (the menu, the capture poses and the routing test read that list) and give it
//! an arm in [`StudioState::page_body`].

use super::workers::{StudioWorkerDelivery, poll_worker};
use super::*;
use crate::backend::backtesthub::studies::{StudioHomeAnswer, spawn_backtesthub_home};
use crate::panes::backtests::StudioRunsFace;
use crate::panes::home::{StudioHomeAction, StudioHomeFacts, StudioHomeServer, credit_words};
use vike_backtesthub_client::proto::{FEATURE_QUOTA, FEATURE_RUN_FILES, Request};
use vike_backtesthub_client::study::RUNS_PAGE_SIZE_MAX;
use vike_ui_theme::components::button::ThemeButtonIcon;
use vike_ui_theme::components::card;
use vike_ui_theme::components::rail::{ThemeRailItem, navigation_rail};
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

/// The link in the classic toolbar that opens the pages shell.
pub(crate) const OPEN_PAGES_SHELL: &str = "New Studio";

/// The link in the pages shell's header that returns to the classic shell.
pub(crate) const OPEN_CLASSIC_SHELL: &str = "Back to the old Studio";

/// The Indicators page's header action.
pub(crate) const OPEN_A_STRATEGY: &str = "Open a strategy";

/// The jobs box with nothing in flight.
pub(crate) const NOTHING_RUNNING: &str = "Nothing is running.";

/// Why Home lists no runs on a server that predates the runs list.
const HOME_OLDER_SERVER: &str =
    "This backtest server is older and lists no saved runs: update it to see them here.";

/// Which of the Studio's two shells draws. In memory only, never persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioShell {
    /// The toolbar, editor, results and tool rail (`crate::studio::shell`).
    Classic,
    /// The left menu of pages (this module): the one a session opens on.
    #[default]
    Pages,
}

/// A heading of the left menu. The first pages stand under none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioPageGroup {
    Make,
    Connect,
}

impl StudioPageGroup {
    #[cfg(test)]
    pub(crate) const ALL: [StudioPageGroup; 2] = [StudioPageGroup::Make, StudioPageGroup::Connect];

    /// Its row of `ui-theme.toml`'s `studio_page_group` map, exhaustively.
    pub(crate) fn row(self) -> &'static ThemeMapRow {
        match self {
            StudioPageGroup::Make => &maps::studio_page_group::MAKE,
            StudioPageGroup::Connect => &maps::studio_page_group::CONNECT,
        }
    }
}

/// A page of the left menu, in the menu's order: the site's eight, and Research, which only the desktop has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StudioPage {
    #[default]
    Home,
    Library,
    Indicators,
    Strategies,
    Backtests,
    Walkforward,
    Research,
    Data,
    Agents,
}

impl StudioPage {
    /// Every page, in the menu's order.
    pub const ALL: [StudioPage; 9] = [
        StudioPage::Home,
        StudioPage::Library,
        StudioPage::Indicators,
        StudioPage::Strategies,
        StudioPage::Backtests,
        StudioPage::Walkforward,
        StudioPage::Research,
        StudioPage::Data,
        StudioPage::Agents,
    ];

    /// The pages that exist: the menu lists these and no other, so it never offers a page with no body.
    pub const BUILT: &'static [StudioPage] = &[
        StudioPage::Home,
        StudioPage::Library,
        StudioPage::Indicators,
        StudioPage::Strategies,
        StudioPage::Backtests,
        StudioPage::Walkforward,
        StudioPage::Research,
        StudioPage::Data,
        StudioPage::Agents,
    ];

    /// This page's row of `ui-theme.toml`'s `studio_page` map: its `word` is the menu's label and the
    /// header's, its `icon` the glyph. Exhaustive, and `every_page_has_its_own_row_and_every_row_its_page`
    /// holds the other direction.
    pub(crate) fn row(self) -> &'static ThemeMapRow {
        match self {
            StudioPage::Home => &maps::studio_page::HOME,
            StudioPage::Library => &maps::studio_page::LIBRARY,
            StudioPage::Indicators => &maps::studio_page::INDICATORS,
            StudioPage::Strategies => &maps::studio_page::STRATEGIES,
            StudioPage::Backtests => &maps::studio_page::BACKTESTS,
            StudioPage::Walkforward => &maps::studio_page::WALKFORWARD,
            StudioPage::Research => &maps::studio_page::RESEARCH,
            StudioPage::Data => &maps::studio_page::DATA,
            StudioPage::Agents => &maps::studio_page::AGENTS,
        }
    }

    /// The page's name in the menu and in the header.
    pub fn label(self) -> &'static str {
        // Every row carries a word (`every_page_has_its_own_row_and_every_row_its_page`).
        self.row().word.unwrap_or_default()
    }

    pub(crate) fn icon(self) -> ThemeIcon {
        self.row().icon().unwrap_or(icons::STUDIO)
    }

    /// The heading the page stands under in the menu, `None` for the first three.
    pub(crate) fn group(self) -> Option<StudioPageGroup> {
        match self {
            StudioPage::Home | StudioPage::Library | StudioPage::Indicators => None,
            StudioPage::Strategies
            | StudioPage::Backtests
            | StudioPage::Walkforward
            | StudioPage::Research => Some(StudioPageGroup::Make),
            StudioPage::Data | StudioPage::Agents => Some(StudioPageGroup::Connect),
        }
    }

    /// The page's capture-pose name (`VIKE_STUDIO_TAB`, beside [`StudioTab::from_qa_str`]'s). Three carry
    /// `-page`: the bare word is a tool tab's of the classic shell while that shell exists.
    pub fn qa_name(self) -> &'static str {
        match self {
            StudioPage::Home => "home",
            StudioPage::Library => "library",
            StudioPage::Indicators => "indicators-page",
            StudioPage::Strategies => "strategies",
            StudioPage::Backtests => "backtests",
            StudioPage::Walkforward => "walk-forward",
            StudioPage::Research => "research-page",
            StudioPage::Data => "data-page",
            StudioPage::Agents => "agents",
        }
    }

    /// Parse a capture-pose name into a BUILT page; `None` for anything else, a page not built yet included.
    pub fn from_qa_str(s: &str) -> Option<StudioPage> {
        Self::BUILT.iter().copied().find(|page| page.qa_name() == s)
    }
}

impl StudioState {
    /// One frame of the pages shell (`Self::ui` calls it in place of the classic panels).
    pub(super) fn pages_ui(&mut self, ui: &mut egui::Ui) {
        let tk = ThemeTokens::of(ui.ctx());
        // Under its floor the shell keeps its layout and the window's own scroll area moves it
        // (`vike-app-core`'s `WindowBodyBounds`): squeezed further, the menu's rows ran into the jobs
        // box and the strategy page's halves into each other.
        ui.set_min_size(studio::PAGES_MIN_SIZE);
        if self.home_rx.is_some()
            || self.strategy_files_rx.is_some()
            || self.run_page_waiting()
            || self.strategy_page.example_rx.is_some()
        {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
        egui::Panel::left("studio-pages-menu")
            .exact_size(studio::NAV_WIDTH)
            .resizable(false)
            .show(ui, |ui| self.pages_menu(ui, &tk));
        egui::Panel::top("studio-pages-header").show(ui, |ui| {
            ui.add_space(space::SM);
            self.pages_header(ui, &tk);
            if self.server_advanced {
                self.toolbar_backend_row(ui, &tk);
            }
            ui.add_space(space::SM);
        });
        self.maybe_persist_workspace(ui.ctx());
        // The strategy page fills the window with its own two halves: no page column, no page scroll.
        if self.strategy_page_in_front() {
            egui::CentralPanel::default().show(ui, |ui| self.strategy_page_ui(ui));
            return;
        }
        // The selected indicator's panel takes its room before the page does.
        if self.page == StudioPage::Indicators && self.indicators.selected_name.is_some() {
            egui::Panel::right("studio-indicator-detail")
                .default_size(studio::TOOLS_PANEL_WIDTH)
                .min_size(studio::TOOLS_PANEL_WIDTH)
                .show(ui, |ui| self.indicator_detail_ui(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(studio::PAGE_MAX_WIDTH.min(ui.available_width()));
                self.page_body(ui);
            });
        });
    }

    /// Whether the open strategy's page is drawn in place of a page's body: under Strategies, or under the
    /// Library for an example opened from it.
    fn strategy_page_in_front(&self) -> bool {
        self.strategy_page.open && matches!(self.page, StudioPage::Strategies | StudioPage::Library)
    }

    /// The open page's body.
    fn page_body(&mut self, ui: &mut egui::Ui) {
        // Every page is built and has its arm.
        match self.page {
            StudioPage::Home => {
                // The pane is taken out for the frame: its facts borrow the rest of the shell.
                let mut home = std::mem::take(&mut self.home);
                let action = home.ui(ui, self.home_facts());
                self.home = home;
                match action {
                    Some(StudioHomeAction::OpenStrategy(file)) => self.open_strategy_page(file),
                    Some(StudioHomeAction::NewStrategy) => self.new_strategy_page(None),
                    Some(StudioHomeAction::Ask(question)) => self.ask_claude(question),
                    Some(StudioHomeAction::OpenRun(index)) => self.open_run_page(index),
                    Some(StudioHomeAction::OpenExample { file, run }) => {
                        self.open_example_page(file, run);
                    }
                    Some(StudioHomeAction::OpenLibrary) => self.page = StudioPage::Library,
                    None => {}
                }
            }
            StudioPage::Library => self.library_ui(ui),
            StudioPage::Indicators => self.indicators_page_ui(ui),
            StudioPage::Strategies => self.strategies_list_ui(ui),
            StudioPage::Backtests | StudioPage::Walkforward if self.run_page.open.is_some() => {
                self.run_page_ui(ui);
            }
            StudioPage::Backtests => self.runs_list_ui(ui, StudioRunsFace::Backtests),
            StudioPage::Walkforward => self.runs_list_ui(ui, StudioRunsFace::Walkforward),
            StudioPage::Data => {
                let upload_to = self.datahub_upload.as_ref().map(|d| d.address.as_str());
                let scanning = self.catalog_loading();
                if self.data_browser.page_ui(ui, upload_to, scanning) {
                    self.start_catalog_load(ui.ctx());
                }
                if let Some(ask) = self.data_browser.import.take_ask() {
                    self.start_csv_upload(ask, ui.ctx());
                }
            }
            // The classic Research tool's two surfaces side by side: the server's studies and runs,
            // and the study result its Run answers (`Self::study_center`, the classic centre's).
            StudioPage::Research => ui.columns(2, |columns| {
                // A `columns` cell is JUSTIFIED, which spreads a wrapped caption's words across the line;
                // each surface is laid out left-aligned, as its classic panel lays it out.
                let left = egui::Layout::top_down(egui::Align::Min);
                card::card(&mut columns[0], |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.with_layout(left, |ui| self.research_pane_ui(ui, false));
                });
                card::card(&mut columns[1], |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.with_layout(left, |ui| self.study_center(ui));
                });
            }),
            StudioPage::Agents => crate::panes::agents::agents_page_ui(ui),
        }
    }

    /// The left menu: the brand, the built pages, and at the bottom the jobs box and the units block.
    fn pages_menu(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        // The foot first: a panel carves its room before what fills the rest.
        egui::Panel::bottom("studio-pages-menu-foot").show_separator_line(false).show(ui, |ui| {
            ui.add_space(space::SM);
            self.jobs_box(ui, tk);
            if let Some(tariff) = &self.home.tariff {
                ui.add_space(space::SM);
                card::card(ui, |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} units left", tariff.units_left))
                            .font(tk.mono(ThemeTextRole::Strong)),
                    );
                    ui.label(
                        egui::RichText::new(credit_words(tariff))
                            .font(tk.font(ThemeTextRole::Caption))
                            .color(tk.theme.text_tertiary),
                    );
                });
            }
            ui.add_space(space::LG);
        });
        ui.add_space(space::LG);
        let title_px = tk.text.px(ThemeTextRole::Title);
        ui.horizontal(|ui| {
            ui.add_space(tk.metrics.padding);
            ui.label(icons::STUDIO.rich().size(title_px).color(tk.theme.text_secondary));
            ui.label(egui::RichText::new("Studio").strong().size(title_px));
        });
        let items: Vec<ThemeRailItem<'_, StudioPage>> = StudioPage::BUILT
            .iter()
            .map(|&page| ThemeRailItem {
                value: page,
                group: page.group().and_then(|group| group.row().word).unwrap_or(""),
                icon: page.icon(),
                label: page.label(),
                count: None,
            })
            .collect();
        // A click in the menu opens the page's list, never the run a list had open.
        if navigation_rail(ui, &mut self.page, &items) {
            self.run_page.open = None;
            // The Library's row opens the Library, never a strategy left open under Strategies.
            if self.page == StudioPage::Library {
                self.strategy_page.open = false;
            }
        }
    }

    /// The jobs box: what this Studio has in flight, with Cancel, or that nothing is.
    fn jobs_box(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        card::card(ui, |ui| {
            ui.label(
                egui::RichText::new("Jobs")
                    .font(tk.font(ThemeTextRole::Caption))
                    .color(tk.theme.text_tertiary),
            );
            match self.running_words() {
                Some(words) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(words);
                    });
                    let cancel = ui.button((icons::CANCEL, "Cancel"));
                    if cancel.on_hover_text("Abandon in-flight runs").clicked() {
                        self.cancel();
                    }
                }
                None => {
                    ui.label(egui::RichText::new(NOTHING_RUNNING).weak());
                }
            }
        });
    }

    /// The header: the open page's name on the left; on the right the way back to the classic shell, the
    /// server line with Check, and the small arrow that opens the server's address under it. The right
    /// group takes a line of its own where the two do not fit one ([`Self::wrapped_row`]).
    fn pages_header(&mut self, ui: &mut egui::Ui, tk: &ThemeTokens) {
        let strategy_open = self.strategy_page_in_front();
        let run_open = matches!(self.page, StudioPage::Backtests | StudioPage::Walkforward)
            && self.run_page.open.is_some();
        self.wrapped_row(
            ui,
            "studio-pages-header-row",
            |st, ui| {
                if strategy_open {
                    st.strategy_title_ui(ui, tk);
                } else if run_open {
                    st.run_title_ui(ui, tk);
                } else {
                    ui.label(
                        egui::RichText::new(st.page.label())
                            .font(tk.font(ThemeTextRole::Title))
                            .color(tk.theme.text),
                    );
                }
            },
            |st, ui| {
                let lists = matches!(st.page, StudioPage::Strategies | StudioPage::Library);
                if lists && !strategy_open {
                    st.new_strategy_button(ui);
                }
                if st.page == StudioPage::Indicators
                    && ui
                        .button(OPEN_A_STRATEGY)
                        .on_hover_text("The list of your strategies")
                        .clicked()
                {
                    st.page = StudioPage::Strategies;
                }
                if ui
                    .button(OPEN_CLASSIC_SHELL)
                    .on_hover_text("The editor, the results and the tools, as they were")
                    .clicked()
                {
                    st.shell = StudioShell::Classic;
                }
                let arrow = match st.server_advanced {
                    true => icons::DISCLOSE_OPEN,
                    false => icons::DISCLOSE_CLOSED,
                };
                let address = ThemeButtonIcon::new(arrow, "The backtest server's address")
                    .selected(st.server_advanced);
                if ui.add(address).clicked() {
                    st.server_advanced = !st.server_advanced;
                }
                st.server_status_ui(ui);
            },
        );
    }

    /// What the shell knows that Home shows beside the server's answers.
    fn home_facts(&self) -> StudioHomeFacts<'_> {
        let server = match (self.server_connection(), self.server_check_rx.is_some()) {
            (_, true) => StudioHomeServer::Checking,
            (Ok(()), false) => StudioHomeServer::Connected,
            (Err(why), false) => StudioHomeServer::NotConnected(why),
        };
        let open_file = [&self.picked_file, &self.rust_file, &self.rhai_file]
            .into_iter()
            .find(|file| !file.is_empty())
            .map_or("", String::as_str);
        StudioHomeFacts {
            server,
            runs_refused: self.home_runs_refused(),
            strategies: self.strategy_files.as_ref().and_then(|r| r.as_ref().ok()).map(Vec::len),
            open_file,
            new_blocked: self.new_strategy_blocked_reason(),
            examples: self.templates(),
        }
    }

    /// Why this connection lists no runs, or `None`: a server that predates the runs list, or a role the
    /// command table does not open it to.
    pub(super) fn home_runs_refused(&self) -> Option<&'static str> {
        if self.server_serves(FEATURE_RUN_FILES) == Some(false) {
            return Some(HOME_OLDER_SERVER);
        }
        self.role_blocked_reason(&Request::ListRuns {
            page: 0,
            page_size: 0,
            whole: false,
            filter: Default::default(),
            sort: Default::default(),
        })
    }

    /// **Home's answers**: fold in the one on its way, then ask once per connection while the pages shell is
    /// open and the server connected (the runs list where this connection has one, the quota where the server
    /// has one, the strategy files if nobody listed them). A server check that answers and a run that answers
    /// ask again ([`Self::home_stale`]). [`Self::poll`] calls it every frame.
    pub(super) fn tick_home(&mut self) {
        match poll_worker(&mut self.home_rx) {
            StudioWorkerDelivery::Ready(StudioHomeAnswer { runs, tariff }) => {
                self.home.runs = runs;
                self.home.tariff = tariff;
            }
            StudioWorkerDelivery::Failed => {
                // not-a-refusal: a worker thread of this process ended; no person caused it or can fix it
                self.home.runs = Some(Err("the runs list's worker ended without answering".into()));
            }
            StudioWorkerDelivery::Pending => {}
        }
        if self.shell != StudioShell::Pages
            || self.home_asked
            || self.home_rx.is_some()
            || self.server_connection().is_err()
        {
            return;
        }
        self.home_asked = true;
        if self.strategy_files.is_none() {
            self.start_strategy_files_fetch();
        }
        self.home_rx = Some(spawn_backtesthub_home(
            self.backend.address().to_string(),
            self.hub_keys.clone(),
            self.home_runs_refused().is_none(),
            // The larger page once a list's "Load more" asked for it; the server's own page until then.
            if self.run_page.more_asked { RUNS_PAGE_SIZE_MAX } else { 0 },
            self.server_serves(FEATURE_QUOTA) == Some(true),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The map is the Studio's own: every page reads the row of its own name, no two share one, no row of
    /// the `studio_page` map is left without a page, and every row carries a label and a glyph. The same
    /// for the menu's headings, which carry a word.
    #[test]
    fn every_page_has_its_own_row_and_every_row_its_page() {
        for page in StudioPage::ALL {
            assert_eq!(page.row().key, format!("{page:?}").to_uppercase(), "{page:?}");
            assert_eq!(StudioPage::ALL.iter().filter(|o| o.row() == page.row()).count(), 1);
        }
        for row in maps::studio_page::ALL {
            assert!(StudioPage::ALL.iter().any(|p| p.row() == *row), "{} is no page", row.key);
            assert!(row.word.is_some_and(|w| !w.is_empty()), "{}: no label", row.key);
            assert!(row.icon().is_some(), "{}: no glyph of the registry", row.key);
        }
        for row in maps::studio_page_group::ALL {
            assert!(
                StudioPageGroup::ALL.iter().any(|g| g.row() == *row),
                "{} is no heading",
                row.key
            );
            assert!(row.word.is_some_and(|w| !w.is_empty()), "{}: no word", row.key);
        }
    }

    /// A pose name is a tab's or a page's, never both, and only a built page parses.
    #[test]
    fn a_pose_name_is_a_page_or_a_tab_never_both() {
        for page in StudioPage::ALL {
            assert_eq!(StudioTab::from_qa_str(page.qa_name()), None, "{page:?}");
            let built = StudioPage::BUILT.contains(&page);
            assert_eq!(StudioPage::from_qa_str(page.qa_name()), built.then_some(page));
        }
        assert_eq!(StudioPage::from_qa_str("Home"), None, "exact lowercase only");
        assert_eq!(StudioPage::from_qa_str("nonsense"), None);
    }

    /// Home's glyph is its own: the `house` glyph already means "reset the view".
    #[test]
    fn homes_glyph_is_not_the_reset_views() {
        assert_ne!(StudioPage::Home.icon().name(), "house");
    }
}
