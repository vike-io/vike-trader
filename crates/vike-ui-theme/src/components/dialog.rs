//! The dialog: a question the page waits on (the Studio's "Save as"). egui's modal draws the frame from the
//! installed visuals (the radius, the border, no shadow) and dims the page behind it; the kit adds the title
//! and says when the dialog was dismissed (Escape, or a click outside it).

use egui::{RichText, Ui};

use super::ThemeTokens;
use crate::type_scale::ThemeTextRole;

/// Draw the dialog `id` with `title` over `add`'s body. `true` in the second place: the user dismissed it,
/// which the caller answers by not drawing it next frame.
pub fn dialog<R>(
    context: &egui::Context,
    id: &str,
    title: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let t = ThemeTokens::of(context);
    let shown = egui::Modal::new(egui::Id::unique(id)).show(context, |ui| {
        ui.set_max_width(t.text.px(ThemeTextRole::Body) * 30.0);
        ui.label(RichText::new(title).font(t.font(ThemeTextRole::Title)).color(t.theme.text));
        ui.add_space(t.metrics.gap);
        add(ui)
    });
    let dismissed = shown.should_close();
    (shown.inner, dismissed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::ThemeAppearance;
    use crate::components::testing::{harness, named};
    use egui::accesskit::Role;

    #[test]
    fn a_dialog_draws_its_title_and_its_body() {
        let h = harness(ThemeAppearance::default(), |ui| {
            dialog(ui.ctx(), "save-as", "Save as", |ui| {
                ui.label("Name the file.");
            });
        });
        let labels = named(&h, Role::Label);
        assert!(labels.contains(&"Save as".to_string()), "{labels:?}");
        assert!(labels.contains(&"Name the file.".to_string()), "{labels:?}");
    }
}
