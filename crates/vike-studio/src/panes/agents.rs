//! The Agents page of the Studio's pages shell: how an AI app reaches this desktop, where the copilot's key
//! comes from, how this PC gets onto a server's access list, and what paper, demo and live mean.
//!
//! **Words only.** Every control the page talks about lives in another window (Settings, the Data Manager,
//! the Account window), and the Studio has no signal to open one: so a control is NAMED, as a badge that is
//! a label, never drawn as a button or a link that would pretend to open it
//! (`crates/vike-studio/tests/headless/studio_shell_render/agents.rs`'s
//! `agents_names_other_windows_controls_and_offers_no_control_of_its_own`). The names are the other
//! windows' own labels, and the same test reads them back from those windows' source.
//!
//! The page holds no state, asks no server and reads no key: it creates none and shows no key's value.

use vike_model::AccountTier;
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, card, chip};
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;

/// Settings → AI's button (`crates/vike-app-core/src/ui/windows/settings.rs`'s `CONNECT_CLAUDE`).
const AGENTS_CONNECT_CLAUDE: &str = "Connect Claude";

/// Data Manager → Backend → Server's buttons, in the window's order
/// (`crates/vike-app-core/src/ui/windows/backend/mod.rs`'s `server_section`).
const AGENTS_SERVER_CONTROLS: [&str; 3] =
    ["Connect over ssh", "Connect the server on this computer", "Join"];

/// Data Manager → Backend → Access's buttons, in the window's order (the same file's `access_section`).
const AGENTS_ACCESS_CONTROLS: [&str; 4] = ["List", "Invite", "Set role", "Revoke"];

/// What each tier is, beside its chip.
const TIERS: [(AccountTier, &str); 3] = [
    (AccountTier::Paper, "the simulator: no order leaves the server."),
    (AccountTier::Demo, "a real venue's demo account: real order handling, play money."),
    (AccountTier::Live, "a real venue, real money."),
];

/// The Agents page.
pub fn agents_page_ui(ui: &mut egui::Ui) {
    card::card(ui, |ui| {
        head(ui, "Claude Desktop", "Settings → AI");
        said(
            ui,
            "Let Claude Desktop use vike's tools. Claude starts this app on this computer: no port is \
             opened and no web address is made.",
        );
        named(ui, "To connect it, open Settings, and under AI press", &[AGENTS_CONNECT_CLAUDE]);
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        head(ui, "AI Copilot", "Studio → AI chat");
        said(
            ui,
            "Describe a strategy in the Studio's AI chat: the copilot only proposes. A change to the code \
             is yours to apply, and a backtest starts only when you click it, with its price shown first.",
        );
        said(
            ui,
            "It runs a model on your own AI key, read from this PC's key store: ANTHROPIC_API_KEY or \
             CEREBRAS_API_KEY. Without one the chat says how to set it.",
        );
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        head(ui, "This PC and the server", "Data Manager → Backend");
        said(
            ui,
            "Every server this desktop reaches knows it by this PC's own device key. Nothing secret \
             leaves this PC.",
        );
        ui.add_space(space::SM);
        ui.label(egui::RichText::new("Server").strong());
        named(
            ui,
            "Paste the address line the server printed, or the one invitation its owner sent you:",
            &AGENTS_SERVER_CONTROLS,
        );
        ui.add_space(space::SM);
        ui.label(egui::RichText::new("Access").strong());
        said(
            ui,
            "Who may reach the server, each person's devices with a role: reader watches, backtester \
             runs backtests, trader also trades, admin also manages accounts.",
        );
        named(ui, "The server's owner decides:", &AGENTS_ACCESS_CONTROLS);
        ui.add_space(space::SM);
        said(
            ui,
            "When a server refuses this PC's device key, the Studio says so and names this place.",
        );
    });
    ui.add_space(space::LG);
    card::card(ui, |ui| {
        head(ui, "Paper, demo and live", "Account window");
        said(
            ui,
            "A strategy trades on an account, and the account decides where: it runs at its own tier, \
             and only while it is active. Nothing trades on paper in a live account's place.",
        );
        for (tier, what) in TIERS {
            ui.horizontal_wrapped(|ui| {
                chip::tier(ui, tier);
                ui.label(what);
            });
        }
        said(
            ui,
            "The Studio has no Paper, Demo or Live switch. An admin starts a strategy on an account \
             from the Studio's AI chat; the Account window lists it under Strategies with its \
             account's tier, and says why when it is not running.",
        );
    });
}

/// A card's heading (the Title role) with the place it is about beside it, as a caption.
fn head(ui: &mut egui::Ui, title: &str, place: &str) {
    let tk = ThemeTokens::of(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(title).font(tk.font(ThemeTextRole::Title)).color(tk.theme.text),
        );
        ui.label(
            egui::RichText::new(place)
                .font(tk.font(ThemeTextRole::Caption))
                .color(tk.theme.text_tertiary),
        );
    });
}

/// A sentence in the secondary ink.
fn said(ui: &mut egui::Ui, words: &str) {
    let tk = ThemeTokens::of(ui.ctx());
    ui.label(egui::RichText::new(words).color(tk.theme.text_secondary));
}

/// `lead`, then another window's controls by their own labels: badges, which are labels and take no click.
fn named(ui: &mut egui::Ui, lead: &str, controls: &[&str]) {
    ui.horizontal_wrapped(|ui| {
        said(ui, lead);
        for control in controls {
            chip::badge(ui, control, ThemeStatus::Muted);
        }
    });
}
