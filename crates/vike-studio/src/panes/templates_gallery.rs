//! Templates gallery: a browsable view of the starter Rhai strategies the BACKTEST SERVER ships (its strategy
//! catalogue, read by the toolbar's server check), each with a code preview + a "Load" button that
//! drops it into the editor. Richer than the one-line dropdown in the Sweep panel (which loads
//! blind) — you see the script before loading it. `template_preview` is pure/unit-tested; the egui
//! render (`gallery_ui`) follows SP2 headless discipline (not unit-tested).

use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

/// First `max_lines` lines of `code`, with a trailing `…` marker when the script is longer — the
/// card preview shown per template in the gallery. Pure.
pub(crate) fn template_preview(code: &str, max_lines: usize) -> String {
    let trimmed = code.trim();
    let mut out: String = trimmed.lines().take(max_lines).collect::<Vec<_>>().join("\n");
    if trimmed.lines().count() > max_lines {
        out.push_str("\n…");
    }
    out
}

/// Render the gallery: one card per template of `templates`, the server's `(name, code)` (name + code preview +
/// Load), or `load_blocked` in their place while there are none. Thin over `template_preview`. Returns the picked
/// template's full code the frame its Load button is clicked, and `None` otherwise.
///
/// ⚠ **It REPORTS the pick and writes nothing.** It used to take `&mut` the editor buffer and
/// overwrite it itself, which made it a Rhai writer the Studio's guard could not reach — the shell
/// refuses Rhai writers over a Strategy file's Rust buffer (`StudioState::rhai_writer_blocked_reason`), and
/// a widget holding the buffer outright bypassed that for every card. The caller now does the write
/// (`StudioState::load_template`), through the same check as every other writer.
///
/// `load_blocked` is that refusal's reason: `Some` renders every card's Load disabled with it as the
/// hover text, so the gallery still previews what a switch to Rhai would let the author load.
pub(crate) fn gallery_ui(
    ui: &mut egui::Ui,
    templates: &[(String, String)],
    load_blocked: Option<&str>,
) -> Option<String> {
    let mut picked = None;
    if templates.is_empty() {
        ui.add(
            egui::Label::new(egui::RichText::new(load_blocked.unwrap_or_default()).weak()).wrap(),
        );
    }
    egui::ScrollArea::vertical()
        .id_salt("template-gallery")
        .max_height(studio::TEMPLATE_GALLERY_MAX_HEIGHT)
        .show(ui, |ui| {
            for (name, code) in templates {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.strong(name);
                        // Load hugs the right edge so every card's action lines up.
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    load_blocked.is_none(),
                                    egui::Button::new("Load").small(),
                                )
                                .on_disabled_hover_text(load_blocked.unwrap_or_default())
                                .clicked()
                            {
                                picked = Some(code.clone());
                            }
                        });
                    });
                    ui.label(egui::RichText::new(template_preview(code, 8)).monospace().weak());
                });
                ui.add_space(space::XS);
            }
        });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_truncates_long_scripts_with_a_marker() {
        let code = "l1\nl2\nl3\nl4\nl5";
        let p = template_preview(code, 3);
        assert_eq!(p, "l1\nl2\nl3\n…");
    }

    #[test]
    fn preview_keeps_short_scripts_verbatim_without_a_marker() {
        let code = r#"  fn on_bar(strategy) { strategy.order(Long).size(1.0); }  "#;
        let p = template_preview(code, 8);
        assert_eq!(p, r#"fn on_bar(strategy) { strategy.order(Long).size(1.0); }"#);
        assert!(!p.contains('…'));
    }
}
