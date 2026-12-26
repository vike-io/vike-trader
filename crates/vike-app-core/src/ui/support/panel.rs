//! The support panel's body: the library's list, the two choices, the two actions and the line under them.

use egui::RichText;
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::segmented::{ThemeSegment, segmented};
use vike_ui_theme::components::toggle::checkbox;
use vike_ui_theme::components::{ThemeStatus, ThemeTokens};
use vike_ui_theme::type_scale::ThemeTextRole;

use super::{Busy, Clicked, DISCORD_INVITE, SupportPanel, Tone, WINDOWS};

/// The checkbox's words (decision 0306 item 6).
pub(super) const LEAVE_OUT: &str =
    "Leave out the journal and the agent transcript (they show your strategy)";

/// The note field's hint.
const NOTE_HINT: &str = "A note for support: what went wrong, in your own words";

/// The window choice's hover text.
const WINDOW_WHY: &str = "How far back the logs and the agent transcript reach";

pub(super) fn body(ui: &mut egui::Ui, panel: &mut SupportPanel) -> Clicked {
    let t = ThemeTokens::of(ui.ctx());
    let mut clicked = Clicked::default();
    if let Some(planned) = &panel.planned {
        // The library's own list, one line per row, unwrapped: the CLI door prints the same text.
        egui::ScrollArea::horizontal().id_salt("support-listing").show(ui, |ui| {
            for line in planned.listing.lines() {
                let words = RichText::new(line).font(t.mono(ThemeTextRole::Body));
                ui.add(egui::Label::new(words).extend());
            }
        });
    }
    if let Some(advice) = panel.over_cap_advice() {
        ui.label(RichText::new(advice).color(ThemeStatus::Warning.color()));
    }
    // A pack or a send packs what is on screen: the choices wait for it.
    let packing = matches!(panel.busy, Some(Busy::Packing | Busy::Sending));
    ui.add_enabled_ui(!packing, |ui| {
        let windows = WINDOWS.map(|(value, label)| ThemeSegment { value, label, why: WINDOW_WHY });
        clicked.replan = segmented(ui, &mut panel.since, &windows);
        clicked.replan |= checkbox(ui, &mut panel.without_journal, LEAVE_OUT).changed();
        let field = ThemeInputField { hint: NOTE_HINT, ..Default::default() };
        clicked.note = input::text(ui, &mut panel.note, field).changed();
    });
    let (send_block, save_block) = (panel.send_block(), panel.save_block());
    ui.horizontal(|ui| {
        let send = ThemeButtonAction::primary("Send to support");
        let send = match send_block {
            Some(why) => send.disabled_because(why),
            None => send,
        };
        clicked.send = ui.add(send).clicked();
        let save = ThemeButtonAction::secondary("Save file");
        let save = match save_block {
            Some(why) => save.disabled_because(why),
            None => save,
        };
        clicked.save = ui.add(save).clicked();
    });
    if let Some(busy) = panel.busy {
        ui.label(RichText::new(busy.words()).color(t.theme.text_secondary));
    } else if let Some((tone, words)) = &panel.said {
        let ink = if *tone == Tone::Trouble { ThemeStatus::Error.color() } else { t.theme.text };
        ui.label(RichText::new(words).color(ink));
        if *tone == Tone::Saved {
            ui.horizontal(|ui| {
                ui.label("Support's Discord, where your private channel is:");
                ui.hyperlink(DISCORD_INVITE);
            });
        }
    }
    clicked
}
