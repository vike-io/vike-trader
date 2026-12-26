//! The data table (spec §4.1 "table", §4.2 "data table"):
//! - a header that stays put while the rows scroll;
//! - columns that share the width by weight and never go under their minimum;
//! - cells that truncate and show their whole text on hover;
//! - zebra rows and the hover fill;
//! - the selected row's accent edge — the same selected-row marker as the rail;
//! - a cell in an ink of its own (a gain or a loss) and heads that sort ([`data_table_cells`]): the table
//!   reports the click and draws the arrow, the caller orders its rows.

use std::fmt::Debug;
use std::hash::Hash;

use egui::{
    Align, Align2, Color32, Layout, Rect, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, UiBuilder, WidgetInfo,
};

use super::ThemeTokens;
use crate::metrics::stroke;
use crate::type_scale::ThemeTextRole;

/// One column.
#[derive(Clone, Copy, Debug)]
pub struct ThemeTableColumn<'a> {
    pub title: &'a str,
    /// Its share of the width, against the other columns'.
    pub weight: f32,
    /// It never gets narrower; a table whose minimums exceed its pane is wider than the pane.
    pub min_w: f32,
    /// A number: monospace and right-aligned (spec §3.3).
    pub numeric: bool,
}

/// A cell: its text, and an ink other than the text colour (a gain's or a loss's) when it has one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeTableCell {
    pub text: String,
    pub ink: Option<Color32>,
}

impl From<String> for ThemeTableCell {
    fn from(text: String) -> Self {
        Self { text, ink: None }
    }
}

/// What the table saw this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeTableResponse {
    pub clicked: Option<usize>,
    pub hovered: Option<usize>,
    /// `(row, rect)` of every row drawn this frame — where an editor that opens under its row goes
    /// (spec §4.2's "flows").
    pub rows: Vec<(usize, Rect)>,
}

/// Each column's width for `available`: shares by weight, never under a column's minimum. A column
/// that would fall under its minimum is held at it, and the others re-share what is left.
pub fn column_widths(available: f32, columns: &[ThemeTableColumn<'_>]) -> Vec<f32> {
    let mut pinned = vec![false; columns.len()];
    for _ in 0..=columns.len() {
        let held: f32 =
            columns.iter().zip(&pinned).filter(|(_, p)| **p).map(|(c, _)| c.min_w).sum();
        let weight: f32 =
            columns.iter().zip(&pinned).filter(|(_, p)| !**p).map(|(c, _)| c.weight).sum();
        let widths: Vec<f32> =
            columns
                .iter()
                .zip(&pinned)
                .map(|(c, p)| {
                    if *p || weight <= 0.0 {
                        c.min_w
                    } else {
                        (available - held) * c.weight / weight
                    }
                })
                .collect();
        let under: Vec<usize> =
            (0..columns.len()).filter(|&i| !pinned[i] && widths[i] < columns[i].min_w).collect();
        if under.is_empty() {
            return widths;
        }
        for i in under {
            pinned[i] = true;
        }
    }
    columns.iter().map(|c| c.min_w).collect()
}

/// A data table of `rows` rows; `cell(row, column)` is a cell's text. The header is drawn OUTSIDE
/// the scroll area, which is what keeps it in place; `id` keys the scroll position.
pub fn data_table(
    ui: &mut Ui,
    id: impl Hash + Debug,
    columns: &[ThemeTableColumn<'_>],
    rows: usize,
    selected: Option<usize>,
    mut cell: impl FnMut(usize, usize) -> String,
) -> ThemeTableResponse {
    data_table_cells(ui, id, columns, rows, selected, None, |row, column| cell(row, column).into())
}

/// [`data_table`] whose cells may carry an ink ([`ThemeTableCell`]) and whose heads sort when `sort` is
/// given: `(column, falling)` of the order on screen, `None` for the caller's own. A click on a head sets it
/// (the same head again reverses it) and the head shows the arrow; the caller orders its rows by it.
pub fn data_table_cells(
    ui: &mut Ui,
    id: impl Hash + Debug,
    columns: &[ThemeTableColumn<'_>],
    rows: usize,
    selected: Option<usize>,
    mut sort: Option<&mut Option<(usize, bool)>>,
    mut cell: impl FnMut(usize, usize) -> ThemeTableCell,
) -> ThemeTableResponse {
    let t = ThemeTokens::of(ui.ctx());
    let widths = column_widths(ui.available_width(), columns);
    let full: f32 = widths.iter().sum();
    let (head, _) = ui.allocate_exact_size(egui::vec2(full, t.metrics.row_height), Sense::hover());
    {
        let mut x = head.left();
        for (column, (c, w)) in columns.iter().zip(&widths).enumerate() {
            let r = Rect::from_min_size(egui::pos2(x, head.top()), egui::vec2(*w, head.height()));
            x += w;
            let Some(sort) = sort.as_deref_mut() else {
                let (screen_position, anchor) = anchor(r, c.numeric, t.metrics.padding);
                ui.painter().with_clip_rect(r).text(
                    screen_position,
                    anchor,
                    c.title,
                    t.font(ThemeTextRole::Caption),
                    t.theme.text_tertiary,
                );
                continue;
            };
            // A sorting head is a button: the arrow of the order on screen before its title.
            let (on, falling) = match *sort {
                Some((at, falling)) if at == column => (true, falling),
                _ => (false, false),
            };
            let layout = if c.numeric {
                Layout::right_to_left(Align::Center)
            } else {
                Layout::left_to_right(Align::Center)
            };
            let inner = r.shrink2(egui::vec2(t.metrics.padding, 0.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(layout));
            let ink = if on { t.theme.text } else { t.theme.text_tertiary };
            let title = RichText::new(c.title).font(t.font(ThemeTextRole::Caption)).color(ink);
            let words: egui::WidgetText = match (on, falling) {
                (true, true) => crate::icons::SORT_DESCENDING.before(child.style(), title).into(),
                (true, false) => crate::icons::SORT_ASCENDING.before(child.style(), title).into(),
                (false, _) => title.into(),
            };
            let button = child.add(egui::Button::new(words).frame(false));
            if button.on_hover_text("Sort by this column; again to reverse").clicked() {
                // A number's best is on top first; words rise first.
                *sort = Some((column, if on { !falling } else { c.numeric }));
            }
        }
        let rule = Stroke::new(stroke::HAIRLINE, t.theme.border);
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, rule);
    }
    let mut out = ThemeTableResponse::default();
    ScrollArea::vertical().id_salt(id).auto_shrink([false, true]).show_rows(
        ui,
        t.metrics.row_height,
        rows,
        |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for i in range {
                let on = selected == Some(i);
                // The selected row is a LABEL, as the rail's is: it senses no click, so it cannot
                // be picked again, and the tree reports it by role (spec §4.2).
                let sense = if on { Sense::hover() } else { Sense::click() };
                let (row, response) =
                    ui.allocate_exact_size(egui::vec2(full, t.metrics.row_height), sense);
                let hovered = ui.rect_contains_pointer(row);
                let fill = if on || hovered {
                    t.theme.hover
                } else if i % 2 == 1 {
                    t.theme.surface
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(row, 0.0, fill);
                if on {
                    let edge = Rect::from_min_size(row.min, egui::vec2(2.0, row.height()));
                    ui.painter().rect_filled(edge, 0.0, t.theme.accent);
                }
                let mut x = row.left();
                let mut spoken = Vec::with_capacity(columns.len());
                for (col, (c, w)) in columns.iter().zip(&widths).enumerate() {
                    let r =
                        Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(*w, row.height()));
                    let layout = if c.numeric {
                        Layout::right_to_left(Align::Center)
                    } else {
                        Layout::left_to_right(Align::Center)
                    };
                    let inner = r.shrink2(egui::vec2(t.metrics.padding, 0.0));
                    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(layout));
                    let font = if c.numeric {
                        t.mono(ThemeTextRole::Body)
                    } else {
                        t.font(ThemeTextRole::Body)
                    };
                    let ThemeTableCell { text: words, ink } = cell(i, col);
                    let ink = ink.unwrap_or(t.theme.text);
                    let text = RichText::new(words.as_str()).font(font).color(ink);
                    child.add(egui::Label::new(text).truncate().selectable(false));
                    spoken.push(words);
                    x += w;
                }
                // Focus rings a row from INSIDE: the next row paints over anything outside it.
                if response.has_focus() {
                    let ring = Stroke::new(stroke::HAIRLINE, t.theme.accent);
                    ui.painter().rect_stroke(row, 0.0, ring, StrokeKind::Inside);
                }
                // Named by its cells, whole — a truncated cell's text included.
                let name = spoken.join(" ");
                let typ = if on { Role::Label } else { Role::Button };
                response.widget_info(|| WidgetInfo::labeled(typ, true, &name));
                if hovered {
                    out.hovered = Some(i);
                }
                if response.clicked() {
                    out.clicked = Some(i);
                }
                out.rows.push((i, row));
            }
        },
    );
    out
}

/// Where a header's text sits: left for words, right for numbers, inside the padding.
fn anchor(r: Rect, numeric: bool, pad: f32) -> (egui::Pos2, Align2) {
    if numeric {
        (egui::pos2(r.right() - pad, r.center().y), Align2::RIGHT_CENTER)
    } else {
        (egui::pos2(r.left() + pad, r.center().y), Align2::LEFT_CENTER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::ThemeAppearance;
    use crate::components::ThemeTokens;
    use crate::components::testing::{harness, named, paint};
    use crate::painted::context_with;
    use crate::painted::fills;
    use crate::theme::ThemePaletteId;
    use egui::accesskit::Role;

    fn cols() -> [ThemeTableColumn<'static>; 3] {
        [
            ThemeTableColumn { title: "Symbol", weight: 2.0, min_w: 60.0, numeric: false },
            ThemeTableColumn { title: "Venue", weight: 1.0, min_w: 40.0, numeric: false },
            ThemeTableColumn { title: "Bars", weight: 1.0, min_w: 120.0, numeric: true },
        ]
    }

    #[test]
    fn widths_share_by_weight_and_hold_a_minimum() {
        let even = [ThemeTableColumn { title: "a", weight: 1.0, min_w: 0.0, numeric: false }; 3];
        assert_eq!(column_widths(300.0, &even), [100.0, 100.0, 100.0]);
        // "Bars" would get a quarter of 400 = 100, holds its 120, and the other two share 280 2:1.
        let w = column_widths(400.0, &cols());
        assert_eq!(w[2], 120.0);
        assert!(
            (w[0] - 280.0 * 2.0 / 3.0).abs() < 1e-3 && (w[1] - 280.0 / 3.0).abs() < 1e-3,
            "{w:?}"
        );
        // Minimums wider than the pane are kept: the table grows past its pane, never squeezed.
        assert_eq!(column_widths(100.0, &cols()), [60.0, 40.0, 120.0]);
    }

    /// Zebra rows, and the selected row filled with the accent edge — in EACH theme's accent, the
    /// check a compile-time colour fails on three themes of four.
    #[test]
    fn zebra_rows_and_the_selected_rows_accent_edge() {
        for id in ThemePaletteId::ALL {
            let context =
                context_with(&ThemeAppearance { theme: id, ..ThemeAppearance::default() });
            let t = ThemeTokens::of(&context);
            let shapes = paint(&context, |ui| {
                data_table(ui, "t", &cols(), 4, Some(2), |r, c| format!("{r}:{c}"));
            });
            let f = fills(&shapes);
            assert!(f.contains(&t.theme.surface), "{id:?}: odd rows are zebra: {f:?}");
            assert!(f.contains(&t.theme.hover), "{id:?}: the selected row is filled");
            assert!(f.contains(&t.theme.accent), "{id:?}: the selected row's accent edge");
        }
    }

    /// The selected row is a LABEL and every other row a button, each named by its cells: the
    /// accessibility tree answers "which row" by role, as it does for the rail (spec §4.2), and the
    /// selected row cannot be picked again.
    #[test]
    fn the_selected_row_is_a_label_and_the_others_are_buttons() {
        let h = harness(ThemeAppearance::default(), |ui| {
            data_table(ui, "t", &cols(), 3, Some(1), |r, c| format!("r{r}c{c}"));
        });
        let labels = named(&h, Role::Label);
        let buttons = named(&h, Role::Button);
        assert!(labels.contains(&"r1c0 r1c1 r1c2".to_string()), "{labels:?}");
        for other in ["r0c0 r0c1 r0c2", "r2c0 r2c1 r2c2"] {
            assert!(buttons.contains(&other.to_string()), "{other}: {buttons:?}");
        }
        assert!(!buttons.iter().any(|b| b.starts_with("r1")), "{buttons:?}");
    }

    /// A cell's own ink is painted, the others stay in the text colour.
    #[test]
    fn a_cell_paints_its_own_ink() {
        let context = context_with(&ThemeAppearance::default());
        let t = ThemeTokens::of(&context);
        let gain = t.market.up_text;
        let shapes = paint(&context, |ui| {
            data_table_cells(ui, "t", &cols(), 2, None, None, |r, c| ThemeTableCell {
                text: format!("{r}:{c}"),
                ink: (c == 2).then_some(gain),
            });
        });
        let inks = crate::components::testing::texts(&shapes);
        assert!(inks.iter().any(|(text, ink)| text == "0:2" && *ink == gain), "{inks:?}");
        assert!(inks.iter().any(|(text, ink)| text == "0:0" && *ink == t.theme.text), "{inks:?}");
    }

    /// A click on a sorting head sets the order: a number's column falls first, the same head again
    /// reverses it, and words rise first.
    #[test]
    fn a_head_click_sets_the_order_and_again_reverses_it() {
        use egui_kittest::kittest::NodeT;
        use std::cell::Cell;
        use std::rc::Rc;
        fn click(h: &mut egui_kittest::Harness<'_>, title: &str) {
            h.root()
                .children_recursive()
                .find(|n| n.accesskit_node().label().is_some_and(|l| l.contains(title)))
                .expect("the head is a button")
                .click();
            h.run();
        }
        let order = Rc::new(Cell::new(None));
        let o = order.clone();
        let mut h = harness(ThemeAppearance::default(), move |ui| {
            let mut sort = o.get();
            data_table_cells(ui, "t", &cols(), 2, None, Some(&mut sort), |r, c| {
                format!("{r}:{c}").into()
            });
            o.set(sort);
        });
        click(&mut h, "Bars");
        assert_eq!(order.get(), Some((2, true)), "a number's column falls first");
        click(&mut h, "Bars");
        assert_eq!(order.get(), Some((2, false)), "the same head again reverses it");
        click(&mut h, "Symbol");
        assert_eq!(order.get(), Some((0, false)), "words rise first");
    }

    /// A truncated cell keeps its WHOLE text for the hover and for the accessibility tree.
    #[test]
    fn a_truncated_cell_keeps_its_whole_text() {
        let long = "a symbol name far too long for its column";
        let h = harness(ThemeAppearance::default(), move |ui| {
            ui.set_width(300.0);
            data_table(ui, "t", &cols(), 1, None, |_, c| {
                if c == 0 { long.to_string() } else { "x".into() }
            });
        });
        let labels = named(&h, Role::Label);
        assert!(labels.iter().any(|l| l == long), "{labels:?}");
    }
}
