//! The steps line (the Studio's strategy page: Written, Backtested, Checked): each step is a mark and its
//! word, joined by a short hairline. A step that is done wears the check in the status green and the text
//! colour; one that is not wears an open ring and the tertiary colour. Colour is never the only sign: the
//! mark differs in shape, and a screen reader hears "done" or "not yet".

use egui::{Align2, Response, Role, Sense, Stroke, Ui, WidgetInfo};

use super::{ThemeStatus, ThemeTokens};
use crate::icons;
use crate::metrics::stroke;
use crate::type_scale::ThemeTextRole;

/// One step.
#[derive(Clone, Copy, Debug)]
pub struct ThemeStep<'a> {
    pub label: &'a str,
    pub done: bool,
}

/// The steps in a row, in the order given.
pub fn steps(ui: &mut Ui, steps: &[ThemeStep<'_>]) {
    let t = ThemeTokens::of(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.metrics.gap;
        for (i, step) in steps.iter().enumerate() {
            if i > 0 {
                let size = egui::vec2(t.metrics.padding, t.metrics.control_height);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let line = Stroke::new(stroke::HAIRLINE, t.theme.border);
                ui.painter().hline(rect.x_range(), rect.center().y, line);
            }
            cell(ui, &t, step);
        }
    });
}

fn cell(ui: &mut Ui, t: &ThemeTokens, step: &ThemeStep<'_>) -> Response {
    let ink = if step.done { t.theme.text } else { t.theme.text_tertiary };
    let words =
        ui.painter().layout_no_wrap(step.label.to_string(), t.font(ThemeTextRole::Body), ink);
    let mark = t.text.px(ThemeTextRole::Body);
    let size = egui::vec2(mark + t.metrics.gap + words.size().x, t.metrics.control_height);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    let centre = egui::pos2(rect.left() + mark / 2.0, rect.center().y);
    if step.done {
        let font = egui::FontId::new(mark, icons::family());
        icons::CHECK.paint(p, centre, Align2::CENTER_CENTER, font, ThemeStatus::Ok.color());
    } else {
        p.circle_stroke(centre, mark / 3.0, Stroke::new(stroke::HAIRLINE, t.theme.text_tertiary));
    }
    let at = egui::pos2(rect.left() + mark + t.metrics.gap, rect.center().y - words.size().y / 2.0);
    p.galley(at, words, ink);
    let spoken = format!("{}, {}", step.label, if step.done { "done" } else { "not yet" });
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::ThemeAppearance;
    use crate::components::testing::{harness, named};
    use egui::accesskit::Role;

    /// A step says in words whether it is done: the colour and the mark are not the only signs.
    #[test]
    fn a_step_says_whether_it_is_done() {
        let h = harness(ThemeAppearance::default(), |ui| {
            steps(
                ui,
                &[
                    ThemeStep { label: "Written", done: true },
                    ThemeStep { label: "Backtested", done: false },
                ],
            );
        });
        let labels = named(&h, Role::Label);
        assert!(labels.contains(&"Written, done".to_string()), "{labels:?}");
        assert!(labels.contains(&"Backtested, not yet".to_string()), "{labels:?}");
    }
}
