//! What one egui pass PAINTED, read back from its flattened shapes: the texts with their size and
//! resolved colour, the rectangle fills and the line-segment strokes. ONE copy for this crate's
//! component tests and every GUI crate above it (vike-app-core's chrome tests, vike-desktop's chart
//! window, vike-order-entry's trade tokens each carried their own until 2026-10-31). Compiled for this
//! crate's unit tests and under `test-support`, for the reason `frame_sanity` is.
//!
//! The pass itself, too: [`raw`] (the 800 × 600 screen, or [`raw_sized`]), [`context_with`] (a context
//! whose appearance is live) and [`flatten`] (a pass's shapes, `Shape::Vec`s opened), which the kit's
//! tests, vike-order-entry's cockpit, vike-app-core's window screens and chrome tests and vike-desktop's
//! chart window each spelled until 2026-11-01.
//!
//! And the one "is a text painted over another" check, [`text_rects`] read by [`overlapping`]: every
//! window's fit test asks it (vike-app-core's `tool_window_fit` and Trade rig, vike-studio's
//! `window_fit`, vike-chart's `chart_sizes`), so a window's body is judged by one rule in every crate.

use egui::epaint::ClippedShape;
use egui::{Color32, Shape};

/// An 800 × 600 point screen.
pub fn raw() -> egui::RawInput {
    raw_sized(800.0, 600.0)
}

/// A `w` × `h` point screen, for a surface that needs more room than [`raw`]'s (vike-app-core's
/// caption, vike-desktop's chart title bar).
pub fn raw_sized(w: f32, h: f32) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
        ..Default::default()
    }
}

/// A context with `a` installed and one empty pass run, so egui's first-pass work (the fonts
/// built, the style applied) is behind the pass under test (`set_fonts` takes effect on the next
/// pass).
pub fn context_with(a: &crate::appearance::ThemeAppearance) -> egui::Context {
    let context = egui::Context::default();
    crate::appearance::install(&context, a);
    context.run_ui(raw(), |_| {}).drop_without_applying_deltas();
    context
}

/// Every shape of one pass, in paint order, `Shape::Vec`s flattened: what [`texts`], [`fills`] and
/// [`lines`] read (vike-data-manager's and vike-studio's appearance tests carried the walk too).
pub fn flatten(clipped: impl IntoIterator<Item = ClippedShape>) -> Vec<Shape> {
    fn walk(shape: Shape, out: &mut Vec<Shape>) {
        match shape {
            Shape::Vec(v) => v.into_iter().for_each(|s| walk(s, out)),
            s => out.push(s),
        }
    }
    let mut flat = Vec::new();
    clipped.into_iter().for_each(|c| walk(c.shape, &mut flat));
    flat
}

/// `(text, size, colour)` of every text painted, a placeholder colour resolved as the painter
/// resolves it.
pub fn texts(shapes: &[Shape]) -> Vec<(String, f32, Color32)> {
    shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Text(t) => {
                let f = &t.galley.job.sections.first()?.format;
                let c = if f.color == Color32::PLACEHOLDER { t.fallback_color } else { f.color };
                Some((
                    t.galley.text().to_string(),
                    f.font_id.size,
                    t.override_text_color.unwrap_or(c),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The fill colour of every rectangle painted.
pub fn fills(shapes: &[Shape]) -> Vec<Color32> {
    shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) => Some(r.fill),
            _ => None,
        })
        .collect()
}

/// The stroke colour of every line segment painted.
pub fn lines(shapes: &[Shape]) -> Vec<Color32> {
    shapes
        .iter()
        .filter_map(|s| match s {
            Shape::LineSegment { stroke, .. } => Some(stroke.color),
            _ => None,
        })
        .collect()
}

/// Every text one pass painted, with the rect it is VISIBLE in: its glyphs' bounds cut by the clip it
/// was painted under, so a row scrolled out of sight is not there. Blank texts are left out.
pub fn text_rects(clipped: &[ClippedShape]) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, clip, out)),
            Shape::Text(t) => {
                let seen = t.visual_bounding_rect().intersect(clip);
                let words = t.galley.text().to_string();
                if seen.is_positive() && !words.trim().is_empty() {
                    out.push((words, seen));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    clipped.iter().for_each(|c| walk(&c.shape, c.clip_rect, &mut out));
    out
}

/// The pairs of `texts` painted one over the other: sharing more than a point each way.
pub fn overlapping(texts: &[(String, egui::Rect)]) -> Vec<String> {
    let short = |words: &str| words.chars().take(48).collect::<String>();
    let mut out = Vec::new();
    for (i, (a, ra)) in texts.iter().enumerate() {
        for (b, rb) in &texts[i + 1..] {
            let both = ra.intersect(*rb);
            if both.width() > 1.0 && both.height() > 1.0 {
                out.push(format!("{:?} {ra:?} is over {:?} {rb:?}", short(a), short(b)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The overlap check can fail**: a label painted over another is seen through a real pass's
    /// shapes, and two labels one under the other are not.
    #[test]
    fn a_text_painted_over_another_is_seen_and_two_apart_are_not() {
        let context = context_with(&crate::appearance::ThemeAppearance::default());
        let painted = |second: egui::Pos2| {
            let out = context.run_ui(raw(), |ui| {
                for (at, words) in [(egui::pos2(20.0, 20.0), "first label"), (second, "second one")]
                {
                    ui.painter().text(
                        at,
                        egui::Align2::LEFT_TOP,
                        words,
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                }
            });
            let texts = text_rects(&out.shapes);
            out.drop_without_applying_deltas();
            texts
        };
        let over = painted(egui::pos2(40.0, 24.0));
        assert_eq!(over.len(), 2, "both labels were read: {over:?}");
        assert_eq!(overlapping(&over).len(), 1, "{over:?}");
        assert!(overlapping(&painted(egui::pos2(20.0, 60.0))).is_empty());
    }
}
