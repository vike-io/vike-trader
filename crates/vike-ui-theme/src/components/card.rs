//! Cards: the plain card, the clickable card and the count tile (the Studio's pages; the brand book's
//! `.card`).
//!
//! ⚠ **A card is the `surface` fill, never the theme's `card` role.** The role named `card` is the fill of a
//! CHOSEN segment and a pressed toggle; a card of this module is a block of the page, one step above the
//! background. Nobody should "fix" it to `theme.card`.
//!
//! Each of the three takes the width it is given (a column, an `allocate_ui`): a card sizes nothing itself.
//!
//! **A clickable card is ONE click target** (the owner's ruling: a "Continue" card is one target). Its
//! body is drawn first and the whole card senses the click on top of it, so a widget inside neither takes
//! the pointer nor makes a second target: draw labels and painter shapes in it, never a button. It reports
//! itself as one button named after what it opens, hovers as the kit's rows do (the hover fill) and draws
//! the focus ring.

use egui::{CornerRadius, InnerResponse, Response, RichText, Role, Sense, Stroke, Ui, WidgetInfo};

use super::ThemeTokens;
use crate::metrics::{RADIUS, stroke};
use crate::type_scale::ThemeTextRole;

/// The frame all three share: the surface fill, a hairline border, the one radius, the density's padding.
fn frame(t: &ThemeTokens) -> egui::Frame {
    egui::Frame::new()
        .fill(t.theme.surface)
        .stroke(Stroke::new(stroke::HAIRLINE, t.theme.border))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(egui::Margin::same(t.metrics.padding as i8))
}

/// A card over the available width, holding `add`.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let t = ThemeTokens::of(ui.ctx());
    frame(&t).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui)
    })
}

/// A card that is one button named `name`: `add` draws its body, the whole card takes the click (the module
/// doc). Under the pointer it wears the hover fill and a tertiary-ink border.
pub fn clickable(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let t = ThemeTokens::of(ui.ctx());
    let mut prepared = frame(&t).begin(ui);
    let body = &mut prepared.content_ui;
    body.set_min_width(body.available_width());
    // A selectable label senses the pointer for its text cursor: inside one target nothing does.
    body.style_mut().interaction.selectable_labels = false;
    add(body);
    // Allocated with the click sense at once: a hover-only allocation first would hand the keyboard focus
    // back every pass (egui drops the focus of a widget it sees as not focusable).
    let outer = prepared.frame.outer_rect(prepared.content_ui.min_rect());
    let response = ui.allocate_rect(outer, Sense::click());
    if response.hovered() {
        prepared.frame.fill = t.theme.hover;
        prepared.frame.stroke.color = t.theme.text_tertiary;
    }
    prepared.paint(ui);
    super::focus_ring(ui, &t, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A count tile: `number` alone in the mono Display role (a number that stands alone is mono, spec §3.3)
/// over its `label`, then `sub` when it says something, both captions.
pub fn stat(ui: &mut Ui, number: &str, label: &str, sub: &str) -> Response {
    let t = ThemeTokens::of(ui.ctx());
    card(ui, |ui| stat_body(ui, &t, (number, label, sub))).response
}

/// Count tiles `(number, label, sub)` side by side, as many a row as are at least `min_width` wide, every
/// tile of a row as tall as its tallest (a caption that wraps in one must not leave the others short).
pub fn stat_row(ui: &mut Ui, min_width: f32, tiles: &[(&str, &str, &str)]) {
    let t = ThemeTokens::of(ui.ctx());
    let fit = (ui.available_width() / min_width).floor() as usize;
    for row in tiles.chunks(fit.clamp(1, tiles.len().max(1))) {
        ui.columns(row.len(), |columns| {
            // Every body first, each frame closed only once the row's tallest body is known.
            let open: Vec<_> = columns
                .iter_mut()
                .zip(row)
                .map(|(column, tile)| {
                    let mut prepared = frame(&t).begin(column);
                    prepared.content_ui.set_min_width(prepared.content_ui.available_width());
                    stat_body(&mut prepared.content_ui, &t, *tile);
                    prepared
                })
                .collect();
            let tallest = open.iter().map(|p| p.content_ui.min_rect().height()).fold(0.0, f32::max);
            for (column, mut prepared) in columns.iter_mut().zip(open) {
                // Not `set_min_height`: that one reserves the height BELOW what is already drawn.
                let mut body = prepared.content_ui.min_rect();
                body.set_height(tallest);
                prepared.content_ui.expand_to_include_rect(body);
                prepared.end(column);
            }
        });
    }
}

/// A tile's words, left-aligned whatever layout the tile sits in: a `columns` cell is JUSTIFIED, and a
/// justified label spreads the words of a wrapped caption across the line.
fn stat_body(ui: &mut Ui, t: &ThemeTokens, (number, label, sub): (&str, &str, &str)) {
    let caption = |words: &str| {
        RichText::new(words).font(t.font(ThemeTextRole::Caption)).color(t.theme.text_tertiary)
    };
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.label(RichText::new(number).font(t.mono(ThemeTextRole::Display)).color(t.theme.text));
        ui.label(caption(label));
        if !sub.is_empty() {
            ui.label(caption(sub));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::ThemeAppearance;
    use crate::components::testing::{harness, named, paint, paint_at, strokes, texts};
    use crate::painted::{context_with, fills};
    use egui_kittest::kittest::NodeT;
    use std::cell::Cell;
    use std::rc::Rc;

    /// A card is the SURFACE with a border, and never the `card` role (the chosen-segment fill).
    #[test]
    fn a_card_is_the_surface_fill_with_a_border_never_the_card_role() {
        let context = context_with(&ThemeAppearance::default());
        let t = ThemeTokens::of(&context);
        assert_ne!(
            t.theme.surface, t.theme.card,
            "the two fills must differ or this proves nothing"
        );
        let shapes = paint(&context, |ui| {
            card(ui, |ui| ui.label("Recent activity"));
        });
        assert!(fills(&shapes).contains(&t.theme.surface));
        assert!(!fills(&shapes).contains(&t.theme.card));
        assert!(strokes(&shapes).contains(&t.theme.border));
    }

    /// The tile's number is the text colour in mono Display, its two captions the tertiary ink.
    #[test]
    fn a_count_tile_is_a_number_over_its_captions() {
        let context = context_with(&ThemeAppearance::default());
        let t = ThemeTokens::of(&context);
        let shapes = paint(&context, |ui| {
            stat(ui, "412", "Runs", "Every result is kept here");
        });
        let tx = texts(&shapes);
        assert!(tx.contains(&("412".to_string(), t.theme.text)), "{tx:?}");
        assert!(tx.contains(&("Runs".to_string(), t.theme.text_tertiary)), "{tx:?}");
        assert!(tx.contains(&("Every result is kept here".to_string(), t.theme.text_tertiary)));
        let sizes = crate::painted::texts(&shapes);
        let number = sizes.iter().find(|(text, _, _)| text == "412").expect("the number");
        assert_eq!(number.1, t.text.px(ThemeTextRole::Display));
    }

    /// A row's tiles are one height, the tallest's, and a caption that wraps is left-aligned: never
    /// justified, which is what the row's columns would make of it.
    #[test]
    fn a_row_of_count_tiles_is_one_height_and_no_caption_is_justified() {
        let context = context_with(&ThemeAppearance::default());
        let t = ThemeTokens::of(&context);
        let shapes = paint(&context, |ui| {
            ui.set_max_width(320.0);
            let wraps = "The newest is from 2025-12-17 19:33 UTC";
            stat_row(ui, 100.0, &[("7", "Strategies", ""), ("412", "Runs", wraps)]);
        });
        let heights: Vec<f32> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r) if r.fill == t.theme.surface => Some(r.rect.height()),
                _ => None,
            })
            .collect();
        assert_eq!(heights.len(), 2, "{heights:?}");
        assert_eq!(heights[0], heights[1], "one row, one height");
        let galleys: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Text(text) => Some(text.galley.clone()),
                _ => None,
            })
            .collect();
        assert!(
            galleys.iter().any(|g| g.rows.len() > 1),
            "a caption must wrap or this proves nothing"
        );
        assert!(galleys.iter().all(|g| !g.job.justify), "a justified caption spreads its words");
    }

    /// **One click target.** The card is ONE button named after what it opens, whatever its body holds,
    /// and a click anywhere on it, its body's text included, is the card's.
    #[test]
    fn a_clickable_card_is_one_button_and_its_body_takes_no_click() {
        let clicks = Rc::new(Cell::new(0u32));
        let c = clicks.clone();
        let mut h = harness(ThemeAppearance::default(), move |ui| {
            let card = clickable(ui, "Open momentum.rhai", |ui| {
                ui.label("momentum.rhai");
                ui.label("BTCUSDT, 1h");
            });
            if card.clicked() {
                c.set(c.get() + 1);
            }
        });
        assert_eq!(named(&h, egui::accesskit::Role::Button), ["Open momentum.rhai"]);
        h.root()
            .children_recursive()
            .find(|n| n.accesskit_node().value().as_deref() == Some("BTCUSDT, 1h"))
            .expect("the body's label is in the tree")
            .click();
        h.run();
        assert_eq!(clicks.get(), 1, "a click on the body's text is the card's click");
    }

    /// Under the pointer the card wears the hover fill; away from it, the surface.
    #[test]
    fn a_clickable_card_wears_the_hover_fill_under_the_pointer() {
        let context = context_with(&ThemeAppearance::default());
        let t = ThemeTokens::of(&context);
        let add = |ui: &mut egui::Ui| {
            clickable(ui, "Open", |ui| {
                ui.label("momentum.rhai");
            });
        };
        let idle = paint(&context, add);
        assert!(fills(&idle).contains(&t.theme.surface) && !fills(&idle).contains(&t.theme.hover));
        let label = idle
            .iter()
            .find_map(|s| match s {
                egui::Shape::Text(text) => Some(text.pos),
                _ => None,
            })
            .expect("the body is painted");
        let at = egui::pos2(label.x + 4.0, label.y + 4.0);
        // egui styles from the previous pass, so settle: move there, then look.
        paint_at(&context, at, add);
        let hovered = paint_at(&context, at, add);
        assert!(fills(&hovered).contains(&t.theme.hover), "{:?}", fills(&hovered));
    }
}
