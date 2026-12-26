//! The Home page of the Studio's pages shell: the ask box (a question to Claude opens a new strategy with
//! it sent), the counts, "Continue where you stopped" and "Recent
//! activity", each a drawing of what the backtest server answered (one page of its runs list with numbers,
//! decision 0331, and its quota). Nothing here computes: a number on this page is a field of the server's row.
//!
//! The pane holds the answers and draws them; `StudioState` asks the server and hands the answers in
//! (`crate::studio::pages`), as for every pane. With no server connected the page says so and how to connect,
//! never an empty table; a server whose role or age gives no runs list says that in its place.
//!
//! "Start from an example" offers the first examples of the server's library, each the Library page's own
//! card (`crate::panes::library`), and the way to the rest.
//!
//! "Continue where you stopped" is ONE click target, the whole card (the owner's ruling): the kit's clickable
//! card (`vike_ui_theme::components::card::clickable`).

use vike_backtesthub_client::job::{QuotaPeriodWire, TariffLeftWire};
use vike_backtesthub_client::study::{RunStateWire, WireListedRun, WireRunList};
use vike_model::time::{epoch_ms_to_utc_date, epoch_ms_to_utc_timestamp};
use vike_runs::RunKind;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::state::{self, ThemeEmptyPane};
use vike_ui_theme::components::{ThemeTokens, card, section};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;

use crate::panes::library::{StudioExample, card_columns, example_card, example_run};

/// The link under Home's example cards.
pub(crate) const OPEN_THE_LIBRARY: &str = "Open the Library";

/// How many of the newest runs "Recent activity" lists.
const RECENT_ROWS: usize = 8;

/// The page with no server connected, before the why.
pub(crate) const HOME_NEEDS_A_SERVER: &str = "Connect a backtest server to see your strategies and runs here: \
     press Check above, or open the arrow beside it to set the server's address.";

/// "Recent activity" over a server that keeps no run yet.
pub(crate) const HOME_NO_RUNS: &str = "No runs yet: every backtest you run is kept here.";

/// The button that starts a new strategy, on Home and on the Strategies page.
pub(crate) const NEW_STRATEGY: &str = "New strategy";

/// The ask box's button.
pub(crate) const HOME_ASK: &str = "Ask";

/// The ask box's empty field.
pub(crate) const HOME_ASK_HINT: &str = "Describe a strategy to test…";

/// The ask box's three ready questions: a click fills the field.
pub(crate) const HOME_ASK_CHIPS: [&str; 3] = [
    "Write a breakout that can also go short on a perp",
    "Buy when RSI is below 30 in an uptrend, sell when it is above 55",
    "Write a moving average cross with a stop loss",
];

/// Under the ask box: whose key answers, and that Claude starts nothing.
pub(crate) const HOME_ASK_NOTE: &str = "Claude answers with your own API key, kept in this PC's key store. It \
     never starts a run: a run it proposes waits for your click.";

/// Why Ask waits over an empty field.
const HOME_ASK_EMPTY: &str = "Describe a strategy first.";

/// Whether the backtest server is connected, as the page words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioHomeServer<'a> {
    /// Not connected: why, in the check's own words.
    NotConnected(&'a str),
    /// The check is on its way.
    Checking,
    Connected,
}

/// What the shell knows that the page shows beside the server's answers.
#[derive(Debug, Clone, Copy)]
pub struct StudioHomeFacts<'a> {
    pub server: StudioHomeServer<'a>,
    /// Why this connection lists no runs (its role, or a server that predates the list); `None`: it does.
    pub runs_refused: Option<&'a str>,
    /// How many strategy files the server holds; `None`: not known yet.
    pub strategies: Option<usize>,
    /// The strategy file the Studio last had open, empty for none: what "Continue" offers before any run.
    pub open_file: &'a str,
    /// Why a new strategy cannot start right now (the editor holds unsaved changes); `None`: it can.
    pub new_blocked: Option<&'a str>,
    /// The examples of the server's library, `(path, text)`; empty while the server gave none.
    pub examples: &'a [(String, String)],
}

/// What a click on the page asks of the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioHomeAction {
    /// Open this strategy file of the server.
    OpenStrategy(String),
    /// Start a new strategy: an empty file on the strategy page.
    NewStrategy,
    /// Start a new strategy and send this question to Claude on its page.
    Ask(String),
    /// Open the result page of the run at this index of the loaded list.
    OpenRun(usize),
    /// Open this example of the library; `run` is the index of the user's last backtest of it.
    OpenExample { file: String, run: Option<usize> },
    /// Open the Library page.
    OpenLibrary,
}

/// The Home page's answers.
#[derive(Debug, Default)]
pub struct StudioHomePane {
    /// The newest page of the server's runs, or why it did not come; `None` until it answers.
    pub runs: Option<Result<WireRunList, String>>,
    /// The connection's tariff and what is left of it; `None` on a server with no tariff (an own install),
    /// where the units block is not drawn.
    pub tariff: Option<TariffLeftWire>,
    /// The ask box's text.
    pub ask: String,
}

impl StudioHomePane {
    /// The page. Answers what a click asked for.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioHomeFacts<'_>,
    ) -> Option<StudioHomeAction> {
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
        let mut action = self.ask_box(ui, facts);
        ui.add_space(space::LG);
        let listed = self.runs.as_ref().and_then(|runs| runs.as_ref().ok());
        self.counts(ui, facts, listed);
        ui.add_space(space::LG);
        let mut new = ThemeButtonAction::primary((icons::STRATEGIES, NEW_STRATEGY));
        if let Some(why) = facts.new_blocked {
            new = new.disabled_because(why);
        }
        if ui.add(new).on_hover_text("Write a new strategy: its code opens, ready to run").clicked()
        {
            action = Some(StudioHomeAction::NewStrategy);
        }
        ui.add_space(space::LG);
        if let Some(open) = self.continue_card(ui, facts, listed) {
            action = Some(StudioHomeAction::OpenStrategy(open));
        }
        if let Some(asked) = examples(ui, facts, listed) {
            action = Some(asked);
        }
        ui.add_space(space::LG);
        card::card(ui, |ui| {
            heading(ui, "Recent activity");
            match (&self.runs, facts.runs_refused) {
                (_, Some(why)) => quiet(ui, why),
                (None, None) => {
                    state::view(ui, ThemeEmptyPane::Loading("Reading the runs…"));
                }
                (Some(Err(why)), None) => {
                    state::view(ui, ThemeEmptyPane::Unreachable(why));
                }
                (Some(Ok(runs)), None) if runs.runs.is_empty() => quiet(ui, HOME_NO_RUNS),
                (Some(Ok(runs)), None) => {
                    if let Some(run) = recent_rows(ui, runs) {
                        action = Some(StudioHomeAction::OpenRun(run));
                    }
                }
            }
        });
        action
    }

    /// The count tiles, as many a row as fit: Strategies, Runs, Running now, and Units left under a tariff.
    /// The ask box: the question, Ask, three ready questions and the key's sentence. Ask opens a new
    /// strategy, so it waits while a new strategy does (`StudioHomeFacts::new_blocked`).
    fn ask_box(
        &mut self,
        ui: &mut egui::Ui,
        facts: StudioHomeFacts<'_>,
    ) -> Option<StudioHomeAction> {
        let mut asked = false;
        card::card(ui, |ui| {
            // A row's height first: a bare right-to-left layout centres in all the room below it.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let why = match self.ask.trim().is_empty() {
                        true => Some(HOME_ASK_EMPTY),
                        false => facts.new_blocked,
                    };
                    let mut ask = ThemeButtonAction::primary(HOME_ASK);
                    if let Some(why) = why {
                        ask = ask.disabled_because(why);
                    }
                    asked = ui.add(ask).clicked();
                    // The field takes the rest of the row.
                    ui.spacing_mut().text_edit_width = ui.available_width();
                    let field =
                        ThemeInputField { hint: HOME_ASK_HINT, ..ThemeInputField::default() };
                    let typed = input::text(ui, &mut self.ask, field).accessible_name("Ask Claude");
                    let entered =
                        typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    asked |= entered && why.is_none();
                });
            });
            ui.add_space(space::SM);
            ui.horizontal_wrapped(|ui| {
                // A chip that does not fit goes to the next row whole, never broken inside its own border.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for chip in HOME_ASK_CHIPS {
                    wrap_before_pill(ui, chip);
                    if ui.add(ThemeButtonAction::secondary(chip)).clicked() {
                        self.ask = chip.to_string();
                    }
                }
            });
            ui.add_space(space::SM);
            quiet(ui, HOME_ASK_NOTE);
        });
        asked.then(|| StudioHomeAction::Ask(std::mem::take(&mut self.ask)))
    }

    fn counts(&self, ui: &mut egui::Ui, facts: StudioHomeFacts<'_>, listed: Option<&WireRunList>) {
        let unknown = || "…".to_string();
        let newest = listed.and_then(|runs| runs.runs.first()).and_then(|run| run.started_ms);
        let active = |state: RunStateWire| {
            listed.map(|runs| runs.runs.iter().filter(|run| run.state == state).count())
        };
        let waiting = active(RunStateWire::Queued).unwrap_or_default();
        let mut tiles = vec![
            (
                facts.strategies.map_or_else(unknown, |n| n.to_string()),
                "Strategies",
                "Files on the server".to_string(),
            ),
            (
                listed.map_or_else(unknown, |runs| runs.total.to_string()),
                "Runs",
                match newest {
                    Some(ms) => format!("The newest is from {} UTC", minute(ms)),
                    None => "Every result is kept here".to_string(),
                },
            ),
            (
                active(RunStateWire::Running).map_or_else(unknown, |n| n.to_string()),
                "Running now",
                match (waiting, &self.tariff) {
                    (0, Some(tariff)) => format!("{} at a time", tariff.at_once),
                    (0, None) => "On the server".to_string(),
                    (n, _) => format!("{n} more waiting"),
                },
            ),
        ];
        if let Some(tariff) = &self.tariff {
            tiles.push((tariff.units_left.to_string(), "Units left", credit_words(tariff)));
        }
        let tiles: Vec<_> = tiles
            .iter()
            .map(|(number, label, sub)| (number.as_str(), *label, sub.as_str()))
            .collect();
        card::stat_row(ui, studio::STAT_MIN_WIDTH, &tiles);
    }

    /// "Continue where you stopped": the newest run's strategy with its numbers, else the file the Studio
    /// last had open; nothing with neither. Answers the file to open when the card is clicked.
    fn continue_card(
        &self,
        ui: &mut egui::Ui,
        facts: StudioHomeFacts<'_>,
        listed: Option<&WireRunList>,
    ) -> Option<String> {
        let run = listed.and_then(|runs| runs.runs.iter().find(|run| run.strategy_file.is_some()));
        let file = match run.and_then(|run| run.strategy_file.as_deref()) {
            Some(file) => file,
            None if !facts.open_file.is_empty() => facts.open_file,
            None => return None,
        };
        let tk = ThemeTokens::of(ui.ctx());
        let clicked = card::clickable(ui, &format!("Continue where you stopped: {file}"), |ui| {
            heading(ui, "Continue where you stopped");
            ui.label(egui::RichText::new(file).font(tk.mono(ThemeTextRole::Strong)));
            let Some(run) = run else {
                quiet(ui, "Not tested yet");
                return;
            };
            quiet(ui, &market_line(run));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = space::XL;
                let figures = &run.figures;
                figure(
                    ui,
                    &tk,
                    "Return",
                    figures.total_return.map(signed_percent),
                    figures.total_return,
                );
                figure(ui, &tk, "Max drawdown", figures.max_drawdown.map(percent), None);
                figure(ui, &tk, "Win rate", figures.win_rate.map(percent), None);
                figure(ui, &tk, "Trades", figures.n_trades.map(|n| n.to_string()), None);
            });
        })
        .clicked();
        clicked.then(|| file.to_string())
    }
}

/// "Start from an example": the first examples of the server's library as the Library's cards, one row of
/// at most three, and the link to the rest. Nothing while the server gave no example.
fn examples(
    ui: &mut egui::Ui,
    facts: StudioHomeFacts<'_>,
    listed: Option<&WireRunList>,
) -> Option<StudioHomeAction> {
    let columns = card_columns(ui, studio::STAT_MIN_WIDTH * 2.0).min(3);
    let cards: Vec<StudioExample<'_>> = facts
        .examples
        .iter()
        .take(columns)
        .map(|(file, code)| StudioExample { file, code, run: example_run(listed, file) })
        .collect();
    if cards.is_empty() {
        return None;
    }
    let mut action = None;
    ui.add_space(space::LG);
    heading(ui, "Start from an example");
    ui.add_space(space::SM);
    ui.columns(cards.len(), |cells| {
        for (cell, example) in cells.iter_mut().zip(&cards) {
            if example_card(cell, example) {
                action = Some(StudioHomeAction::OpenExample {
                    file: example.file.to_string(),
                    run: example.run.map(|(index, _)| index),
                });
            }
        }
    });
    if ui.link(OPEN_THE_LIBRARY).on_hover_text("Every example of the server's library").clicked() {
        action = Some(StudioHomeAction::OpenLibrary);
    }
    action
}

/// A card's heading: the Title role in the text colour.
pub(crate) fn heading(ui: &mut egui::Ui, words: &str) {
    let tk = ThemeTokens::of(ui.ctx());
    ui.label(egui::RichText::new(words).font(tk.font(ThemeTextRole::Title)).color(tk.theme.text));
}

/// A sentence in the secondary ink.
pub(crate) fn quiet(ui: &mut egui::Ui, words: &str) {
    let tk = ThemeTokens::of(ui.ctx());
    ui.label(egui::RichText::new(words).color(tk.theme.text_secondary));
}

/// In a wrapping row, ends the line when a kit button reading `words` would not fit what is left of it.
/// The kit's button draws inside a scope, which a wrapping row places WITHOUT wrapping: left alone, a row
/// of pills runs off the page (and stretches everything under it) or breaks a pill's words inside its
/// border. The width is the words in the button's font plus the kit's padding either side.
pub(crate) fn wrap_before_pill(ui: &mut egui::Ui, words: &str) {
    let tk = ThemeTokens::of(ui.ctx());
    let font = tk.font(ThemeTextRole::Strong);
    let galley = ui.painter().layout_no_wrap(words.to_string(), font, egui::Color32::PLACEHOLDER);
    if galley.size().x + 2.0 * tk.metrics.padding > ui.available_size_before_wrap().x {
        ui.end_row();
    }
}

/// One figure of the Continue card: its caption over its value, mono. `signed` colours the value as money
/// (the market colour set's up or down text); an absent value reads as a dash, never as 0.
pub(crate) fn figure(
    ui: &mut egui::Ui,
    tk: &ThemeTokens,
    label: &str,
    value: Option<String>,
    signed: Option<f64>,
) {
    ui.vertical(|ui| {
        ui.label(
            egui::RichText::new(label)
                .font(tk.font(ThemeTextRole::Caption))
                .color(tk.theme.text_tertiary),
        );
        let ink = signed.map_or(tk.theme.text, |v| money_ink(tk, v));
        let value = value.unwrap_or_else(|| "–".to_string());
        ui.label(egui::RichText::new(value).font(tk.mono(ThemeTextRole::Strong)).color(ink));
    });
}

/// A gain's or a loss's text colour, of the installed market colour set; zero is plain text.
pub(crate) fn money_ink(tk: &ThemeTokens, value: f64) -> egui::Color32 {
    if value > 0.0 {
        tk.market.up_text
    } else if value < 0.0 {
        tk.market.down_text
    } else {
        tk.theme.text
    }
}

/// The newest runs, a UTC day heading over each day's rows: the time, the kind, the strategy file, the
/// return in the money colour and the trade count. A row's kind is the link to its result page: answers the
/// index of the run whose link was clicked.
fn recent_rows(ui: &mut egui::Ui, runs: &WireRunList) -> Option<usize> {
    let tk = ThemeTokens::of(ui.ctx());
    let mut day = String::new();
    let mut open = None;
    for (index, run) in runs.runs.iter().enumerate().take(RECENT_ROWS) {
        let started = run.started_ms.map(epoch_ms_to_utc_date).unwrap_or_default();
        if started != day {
            day = started;
            ui.add_space(space::SM);
            let words = if day.is_empty() { "Undated" } else { day.as_str() };
            ui.label(
                egui::RichText::new(words)
                    .font(tk.font(ThemeTextRole::Caption))
                    .color(tk.theme.text_tertiary),
            );
        }
        ui.horizontal(|ui| {
            if let Some(ms) = run.started_ms {
                let clock = &minute(ms)[11..];
                ui.label(egui::RichText::new(clock).font(tk.mono(ThemeTextRole::Body)).weak());
            }
            let kind = kind_word(run.kind, run.state);
            if ui.link(kind).on_hover_text("Open this run's result").clicked() {
                open = Some(index);
            }
            let file = run.strategy_file.as_deref().unwrap_or("");
            ui.add(
                egui::Label::new(egui::RichText::new(file).color(tk.theme.text_secondary))
                    .truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(n) = run.figures.n_trades {
                    let trades = if n == 1 { "trade" } else { "trades" };
                    ui.label(egui::RichText::new(format!("{n} {trades}")).weak());
                }
                if let Some(total) = run.figures.total_return {
                    ui.label(
                        egui::RichText::new(signed_percent(total))
                            .font(tk.mono(ThemeTextRole::Body))
                            .color(money_ink(&tk, total)),
                    );
                }
            });
        });
    }
    if runs.total > RECENT_ROWS {
        section::strip_rule(ui);
        quiet(ui, &format!("{} runs in all", runs.total));
    }
    open
}

/// A run's kind in the menu's words, or where it is while it is not finished.
pub(crate) fn kind_word(kind: RunKind, state: RunStateWire) -> &'static str {
    match state {
        RunStateWire::Queued => return "Waiting",
        RunStateWire::Running => return "Running",
        RunStateWire::Stopped => return "Stopped",
        RunStateWire::Finished | RunStateWire::Trading => {}
    }
    match kind {
        RunKind::Backtest => "Backtest",
        RunKind::Walkforward | RunKind::CombinatorialWalkforward => "Walk-forward",
        RunKind::Paramscan => "Search",
        RunKind::Permutation => "Luck test",
        RunKind::Study => "Study",
        RunKind::Forward => "Forward test",
        RunKind::Other => "Run",
    }
}

/// `YYYY-MM-DD HH:MM` of an epoch-ms instant, UTC.
pub(crate) fn minute(ms: i64) -> String {
    epoch_ms_to_utc_timestamp(ms)[..16].replace('T', " ")
}

/// The market a run read and its window: `binance BTCUSDT, 2026-01-01 to 2026-03-01`.
fn market_line(run: &WireListedRun) -> String {
    let series: Vec<String> =
        run.series.iter().map(|s| format!("{} {}", s.venue, s.symbol)).collect();
    let window = match (run.from_ms, run.to_ms) {
        (Some(from), Some(to)) => {
            format!("{} to {}", epoch_ms_to_utc_date(from), epoch_ms_to_utc_date(to))
        }
        _ => String::new(),
    };
    [series.join(", "), window]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A fraction as a percentage at two decimals (the owner's rule of 2026-11-20), signed.
pub(crate) fn signed_percent(fraction: f64) -> String {
    format!("{:+.2}%", fraction * 100.0)
}

/// A fraction as a percentage at two decimals.
pub(crate) fn percent(fraction: f64) -> String {
    format!("{:.2}%", fraction * 100.0)
}

/// When a tariff's next units come, in the site's words.
pub(crate) fn credit_words(tariff: &TariffLeftWire) -> String {
    match tariff.period {
        QuotaPeriodWire::Day => {
            format!("{} new units every day at 00:00 UTC", tariff.units_per_credit)
        }
        QuotaPeriodWire::Month => format!(
            "{} more on {}, unused units carry over",
            tariff.units_per_credit,
            epoch_ms_to_utc_date(tariff.next_credit_ms)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fraction_reads_as_a_percentage_at_two_decimals() {
        assert_eq!(signed_percent(0.12345), "+12.35%");
        assert_eq!(signed_percent(-0.05), "-5.00%");
        assert_eq!(percent(0.5), "50.00%");
    }

    #[test]
    fn an_instant_reads_to_the_minute_in_utc() {
        assert_eq!(minute(1_767_225_600_000), "2026-01-01 00:00");
    }

    /// An unfinished run is worded by where it is, a finished one by its kind.
    #[test]
    fn a_run_is_worded_by_its_state_until_it_finishes() {
        assert_eq!(kind_word(RunKind::Backtest, RunStateWire::Running), "Running");
        assert_eq!(kind_word(RunKind::Permutation, RunStateWire::Finished), "Luck test");
    }
}
