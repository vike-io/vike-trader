//! The edit flow's panel, rendered beneath the row it edits.

use vike_tradehub_client::wire::SettingsShowRowWire;
use vike_ui_theme::components::{ThemeTokens, role_px};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::{space, stroke};
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::backend_settings;

use super::edit::{
    BackendSettingsEditState, BackendSettingsWriteRequest, SAVED_RESTART_NOTE, take_save,
};
use super::rows::write_target;

/// The edit flow's own panel, rendered beneath the row it edits, inside the table's scroll area,
/// whenever that row is being edited (or a write is in flight / just finished). Renders
/// [`BackendSettingsEditState`]; every decision (may this save? what does the outcome mean?) is a pure
/// function above. Returns the panel's response so the section can scroll it into view.
pub(super) fn settings_edit_panel(
    ui: &mut egui::Ui,
    edit: &mut BackendSettingsEditState,
    write: &mut Option<BackendSettingsWriteRequest>,
    row: &SettingsShowRowWire,
    settings_dir: Option<&str>,
    control_armed: bool,
) -> egui::Response {
    let t = ThemeTokens::of(ui.ctx());
    // Clicks are staged and applied AFTER the match: inside an arm the state is mutably borrowed
    // for its live text buffers, so the transitions ([`take_save`], the reset to `Idle`) run once
    // that borrow ends — the same deferred-mutation shape the section's own out-slots use.
    let mut do_save = false;
    let mut dismiss = false;
    let target = write_target(settings_dir);
    let panel = egui::Frame::new()
        .fill(t.theme.card)
        .stroke(egui::Stroke::new(stroke::HAIRLINE, t.theme.border))
        .inner_margin(egui::Margin::symmetric(space::LG as i8, space::MD as i8))
        .show(ui, |ui| match edit {
            BackendSettingsEditState::Idle => {}
            BackendSettingsEditState::Editing { file: _, key, value } => {
                // EFFECTIVE NOW, with its origin — the value this row actually resolves to today
                // and the layer that set it. Rendered before the control, because "what am I
                // changing from" is the first thing the operator needs and the table row it
                // expanded under scrolls.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = space::SM;
                    ui.label(
                        egui::RichText::new("Effective now")
                            .monospace()
                            .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                            .color(t.theme.text_tertiary),
                    );
                    ui.label(
                        egui::RichText::new(if row.value.is_empty() {
                            "-"
                        } else {
                            row.value.as_str()
                        })
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Body))
                        .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!("from {}", row.origin))
                            .monospace()
                            .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                            .weak(),
                    );
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::SM;
                    let name = ui
                        .label(
                            egui::RichText::new("New value")
                                .monospace()
                                .size(role_px(ui.ctx(), ThemeTextRole::Caption)),
                        )
                        .id;
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .desired_width(backend_settings::EDIT_FIELD_WIDTH),
                    )
                    .labelled_by(name);
                });
                // ⚠ No confirm line, for any key — the policy ceilings included (0086 point 7; the
                // tombstone above `BackendSettingsWriteRequest` names what stood here).

                // ⚠ A write is a CONTROL action. This desktop's one trading switch (the PC's
                // `flags.tradehub_control`, which `registry::control_signer` enforces) is knowable
                // BEFORE the click, so a switch that is off says so here rather than answering with a
                // refusal. ⚠ It is not the only gate: the node must accept control too (its own
                // `flags.tradehub_control`), and a settings write needs this PC's device to hold the
                // admin role on the server's access list (decision 0288's 1A amendment) — and this
                // side can see neither, so the sentence names both rather than claiming the switch is
                // sufficient.
                if !control_armed {
                    ui.add_space(space::SM);
                    let words = egui::RichText::new(
                        "this desktop's write channel is NOT armed — a settings write is a \
                             CONTROL action, and trading is switched off here \
                             (flags.tradehub_control is off in this PC's settings). The node \
                             must ALSO accept control (its own flags.tradehub_control), and this \
                             PC's device hold the admin role on its access list, which this side \
                             cannot see from here.",
                    )
                    .monospace()
                    .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                    .color(ui.visuals().warn_fg_color);
                    ui.label(icons::WARNING.before(ui.style(), words));
                }

                // What will be written, and where — exactly, before the click.
                ui.add_space(space::SM);
                match &target {
                    Some(path) => ui.label(
                        egui::RichText::new(format!(
                            "writes {} = {} as one row of {path} on the backend · takes effect \
                             on restart",
                            key,
                            if value.is_empty() { "\"\"" } else { value.as_str() }
                        ))
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                        .weak(),
                    ),
                    // The read half reported no settings directory, which is the same condition
                    // the write half refuses with "this node resolved no settings directory at
                    // boot". Say it before the click rather than after it.
                    None => ui.label(
                        egui::RichText::new(
                            "this node resolved NO settings directory at boot — there is no \
                             settings database to write and the daemon will refuse this write \
                             outright",
                        )
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                        .color(ui.visuals().warn_fg_color),
                    ),
                };

                ui.add_space(space::SM);
                ui.horizontal(|ui| {
                    // Always ENABLED — no key demands a typed confirm. It read "Save to file" until
                    // 0086, and "Save anyway" for a row the environment set until decision 0111.
                    if ui.button("Save").clicked() {
                        do_save = true;
                    }
                    if ui.small_button("Cancel").clicked() {
                        dismiss = true;
                    }
                });
            }
            BackendSettingsEditState::Saving { key } => {
                ui.label(
                    egui::RichText::new(format!("saving {key}…"))
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                        .weak(),
                );
            }
            BackendSettingsEditState::Saved { key, restart_required } => {
                let note = if *restart_required {
                    format!("{key}: {SAVED_RESTART_NOTE}")
                } else {
                    format!("{key}: saved and applied — no restart needed")
                };
                ui.label(
                    egui::RichText::new(note)
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                        .color(ui.visuals().strong_text_color()),
                );
                if ui.small_button("OK").clicked() {
                    dismiss = true;
                }
            }
            BackendSettingsEditState::Failed { key, error } => {
                // ⚠ WRAPPED. The daemon's refusals arrive as its own sentences — the loader's
                // message, verbatim — not as codes. One unwrapped line is one unread line.
                ui.label(
                    egui::RichText::new(format!("{key}: write refused — {error}"))
                        .monospace()
                        .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                        .color(ui.visuals().warn_fg_color),
                );
                if ui.small_button("Dismiss").clicked() {
                    dismiss = true;
                }
            }
            BackendSettingsEditState::Unanswered { key, unanswered } => {
                // Neither saved nor refused: the table above is read again (`should_refetch_after_write`).
                ui.label(
                    egui::RichText::new(format!(
                        "{key}: {unanswered} The table is read again: the row shows the value the node holds."
                    ))
                    .monospace()
                    .size(role_px(ui.ctx(), ThemeTextRole::Caption))
                    .color(ui.visuals().warn_fg_color),
                );
                if ui.small_button("Dismiss").clicked() {
                    dismiss = true;
                }
            }
        });
    if do_save {
        // `take_save` re-checks the gate and transitions to `Saving`; the binary drains the
        // request after the frame.
        if let Some(req) = take_save(edit) {
            *write = Some(req);
        }
    } else if dismiss {
        *edit = BackendSettingsEditState::Idle;
    }
    panel.response
}
