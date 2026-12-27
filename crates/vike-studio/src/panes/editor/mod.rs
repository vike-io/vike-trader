//! The code-editor pane: `egui_code_editor::CodeEditor` bound to the strategy source string.
//!
//! A line can be jumped to ([`StudioEditorPane::jump_to_line`], a click in the build-error list):
//! the next frame scrolls it into view and puts the cursor at its start. `egui_code_editor` 0.5.0
//! has no gutter-marker API (its line numbers are a non-interactive text field), so an error is
//! shown in the list under the editor, not beside its line.
//!
//! The buffer is read through [`StudioEditorPane::source`] and written through
//! [`StudioEditorPane::source_mut`] or by typing, and each write moves [`StudioEditorPane::revision`]: a value
//! derived from the text (the shell's rename fixes, fixed constants, SDK pin, workspace snapshot, the line count
//! here) is kept with the revision it read and derived again only once it moved, never re-read every frame.
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange};
use egui_code_editor::{CodeEditor, ColorTheme};
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

// Syntax highlighting for the Rhai editor: a child of this pane (`editor/syntax.rs`).
mod syntax;
use syntax::rhai_syntax;

pub struct StudioEditorPane {
    /// The buffer: private, so every write goes through [`Self::source_mut`] or the editor and moves
    /// [`Self::revision`].
    source: String,
    /// Moves on every change of [`Self::source`]: a value kept with the revision it read is the buffer's while
    /// the two match. Drawn from one process-wide count ([`next_revision`]), so a pane put in another's place
    /// never repeats a revision the shell kept a value for.
    revision: u64,
    /// The buffer's line count, with the revision it was counted at: the gutter's width.
    lines: (u64, usize),
    /// The line (1-based) a click asked for: the next frame scrolls to it and puts the cursor there.
    pub(crate) jump_to: Option<usize>,
    /// The last frame's laid-out text and where it was drawn: what a jump scrolls by, BEFORE the
    /// editor's scroll area closes (a target set after it is read by no one).
    laid_out: Option<(Arc<egui::Galley>, egui::Pos2)>,
    /// How wide the text was last frame, from the scroll content's left edge: the width the
    /// content is held at, so the editor's own inner scroll never has anything to scroll.
    content_width: f32,
    /// The cursor last frame: a move scrolls it into view.
    last_cursor: Option<CCursorRange>,
    /// The char index the cursor last stood at, kept after the code loses the focus: where
    /// [`Self::insert_at_cursor`] writes.
    caret: Option<usize>,
    /// The char index the next frame puts the cursor at.
    cursor_to: Option<usize>,
}

impl Default for StudioEditorPane {
    fn default() -> Self {
        let revision = next_revision();
        Self {
            source: DEFAULT_SCRIPT.to_string(),
            revision,
            lines: (revision, DEFAULT_SCRIPT.lines().count()),
            jump_to: None,
            laid_out: None,
            content_width: 0.0,
            last_cursor: None,
            caret: None,
            cursor_to: None,
        }
    }
}

/// A revision no buffer of this process has had.
fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The char index (what egui's cursor counts) where 1-based `line` of `source` starts; past the
/// last line, the end.
pub(crate) fn line_start_char(source: &str, line: usize) -> usize {
    source.split_inclusive('\n').take(line.saturating_sub(1)).map(|l| l.chars().count()).sum()
}

/// The template a fresh editor holds. LONG-ONLY, so it trades on every spot pair: a Studio run
/// states no margin mode, and the spot law refuses a short on a pair whose name says spot.
///
/// ⚠ **Its size is a share of the account, never a fixed coin quantity**: one whole coin of a pair priced
/// above the run's starting cash (BTC) had every order refused, so a new user's first run closed no trade.
/// An order's size is in coins, so the script divides the cash by the close, as the library's examples do.
const DEFAULT_SCRIPT: &str = r#"const FAST = 5;
const SLOW = 20;
// One entry buys this share of the account, in percent.
const EQUITY_PERCENT = 50.0;

// SMA crossover, long-only: buy above, sell the long
// below. Never short, so it trades on a spot pair
// (which cannot sell what it does not hold) too.
fn on_bar(strategy) {
    let f = sma(FAST);
    let s = sma(SLOW);
    if s.is_nan() { return; }            // warm-up
    if f > s {
        // An order's size is in coins: the account's
        // share at this close, whatever the price.
        let cash = strategy.equity() * EQUITY_PERCENT / 100.0;
        strategy.entry(Long).size(cash / close());
    } else if strategy.position() > 0.0 {
        strategy.close(Long);
    }
}
"#;

/// The strategy the SWEEP capture hook loads ([`crate::StudioAutorun::Sweep`]) — [`DEFAULT_SCRIPT`]'s
/// exact logic with its two lookbacks exposed as `param()`s instead of `const`s.
///
/// ⚠ **It exists because the shipped default is not sweepable, and that is a real property of the
/// default rather than an oversight of this hook.** A sweep varies the values the backtest server's
/// check reads off the script (`StudioState::rhai_params`), that check reports what `param()` declared, and
/// `DEFAULT_SCRIPT` declares its lookbacks with `const`. So ▶ "Seed grid from params" produces an
/// EMPTY grid over it, `StudioState::start_sweep` returns early on an empty grid, and a capture
/// pointed at the Sweep tab renders the empty form — the exact frame
/// `.trader/shots/manifest.json`'s `grid-studio-sweep.png` exists to avoid.
///
/// It is the same strategy, and that is the point: the capture shows a REAL sweep of the app's own
/// example over real bars, not a strategy invented for a screenshot. `param()` with the same
/// defaults means the mid rung of every swept ladder reproduces `DEFAULT_SCRIPT`'s own behaviour.
///
/// ⚠ Loading it MUTATES `editor.source`, which a workspace persists — see the
/// `qa_workspace_readonly` derivation in `crates/vike-studio/src/studio/mod.rs`'s `new_with_qa`, which
/// arms the read-only guard for this autorun for that reason.
pub(crate) const SWEEP_CAPTURE_SCRIPT: &str = r#"let fast = param("fast", 5.0);
let slow = param("slow", 20.0);
// One entry buys this share of the account, in percent.
const EQUITY_PERCENT = 50.0;

// SMA crossover, long-only: buy above, sell the long
// below. The default template, with its two lookbacks
// declared as sweepable params.
fn on_bar(strategy) {
    let f = sma(fast);
    let s = sma(slow);
    if s.is_nan() { return; }            // warm-up
    if f > s {
        // An order's size is in coins: the account's
        // share at this close, whatever the price.
        let cash = strategy.equity() * EQUITY_PERCENT / 100.0;
        strategy.entry(Long).size(cash / close());
    } else if strategy.position() > 0.0 {
        strategy.close(Long);
    }
}
"#;

/// [`SWEEP_CAPTURE_SCRIPT`]'s `param()` knobs, `(name, default)` in declaration order: what the backtest server
/// reads off it (`crates/vike-studio/src/studio/tests/tabs_and_qa.rs`'s
/// `the_sweep_capture_script_declares_params_and_the_shipped_default_does_not` holds the two equal), so the sweep
/// capture seeds its grid without waiting for the server's check.
pub(crate) const SWEEP_CAPTURE_PARAMS: [(&str, f64); 2] = [("fast", 5.0), ("slow", 20.0)];

// ⚠ `compile_status` and `format_compile_error` stood here until 2026-11-25: the editor's verdict compiled the
// buffer with this process's own Rhai engine. The owner's ruling of that day made the desktop a thin client of
// every strategy question, so the verdict is the backtest server's (`StudioState::rhai_verdict`, asked by
// `crate::backend::backtesthub::authoring`), from the engine and the version that will run the script. Its words
// cross as the server engine's text, which carries no typed line.

/// How many editor rows fit in `avail_height` pixels at `font_size` — the pure core of the
/// fill-the-panel sizing in [`StudioEditorPane::ui_sized`] (the old fixed `with_rows(20)` left a dead
/// gap under the editor in any panel taller than ~420px). egui_code_editor 0.3.7's real row
/// pitch is ≈ `font_size * 1.16` (measured from a VIKE_SHOT capture: 45 rows over ~680 logical
/// px at font 13 — the first-guess 1.5 factor left a ~22%-of-panel dead gap). A slight overshoot
/// is harmless (the widget's own scroll region just reaches the panel bottom); the result is
/// clamped to `8..=400` so a degenerate available height never yields a zero-row editor.
pub(crate) fn rows_for_height(avail_height: f32, font_size: f32) -> usize {
    let row_h = font_size * 1.16;
    ((avail_height / row_h) as usize).clamp(8, 400)
}

impl StudioEditorPane {
    /// The buffer's text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The buffer to write: the call itself counts as a change and moves [`Self::revision`].
    pub fn source_mut(&mut self) -> &mut String {
        self.revision = next_revision();
        &mut self.source
    }

    /// Which change the buffer is at: equal revisions are the same text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Ask the next frame to scroll to 1-based `line` and put the cursor at its start.
    pub(crate) fn jump_to_line(&mut self, line: usize) {
        self.jump_to = Some(line);
    }

    /// Write `text` where the cursor last stood in the code (at the end, before any click there), and ask
    /// the next frame to put the cursor after it.
    pub(crate) fn insert_at_cursor(&mut self, text: &str) {
        let chars = self.source.chars().count();
        let at = self.caret.map_or(chars, |caret| caret.min(chars));
        let byte = self.source.char_indices().nth(at).map_or(self.source.len(), |(byte, _)| byte);
        self.source.insert_str(byte, text);
        self.revision = next_revision();
        let after = at + text.chars().count();
        self.caret = Some(after);
        self.cursor_to = Some(after);
    }

    /// Render the editor sized to fill `avail_height` pixels (the Studio's editor panel passes
    /// its remaining panel height so the code area reaches the bottom instead of stopping at a
    /// fixed 20 rows). Returns the code field's response, for the caller to name it.
    ///
    /// ⚠ **One scroll area for both axes, ours, with bars that show.** `egui_code_editor` puts the
    /// text in a horizontal scroll area of its own INSIDE its vertical one, so a long line's bar sat
    /// at the bottom of the whole text (below the panel on any file taller than it) and egui's
    /// floating style drew it only under a hovering pointer: long lines read as cut off at the
    /// panel's edge. Here the editor's own vertical scroll is off, the content is widened to the
    /// text's last measured width so its inner area never scrolls, and this area scrolls both axes
    /// with solid bars at the panel's bottom and right. The line numbers are painted by
    /// [`Self::code_ui`], not the editor, at the area's visible left edge, so they stay put while the
    /// text scrolls sideways under them. The cursor is followed here too, since the inner area
    /// swallows the text edit's own follow.
    pub(crate) fn ui_sized(&mut self, ui: &mut egui::Ui, avail_height: f32) -> egui::Response {
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::both()
            .id_salt("vike-studio-editor-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| self.code_ui(ui, avail_height))
            .inner
    }

    /// The code field inside [`Self::ui_sized`]'s scroll area: no wrap, as wide as the text was last
    /// frame, the asked line jumped to, the cursor kept in view.
    fn code_ui(&mut self, ui: &mut egui::Ui, avail_height: f32) -> egui::Response {
        ui.set_min_width(self.content_width);
        let jump = self.jump_to.take().map(|line| line_start_char(&self.source, line));
        let jump = jump.or(self.cursor_to.take());
        if let (Some(at), Some((galley, origin))) = (jump, &self.laid_out) {
            let rect = cursor_rect(galley, *origin, CCursor::new(at));
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
        // The gutter the line numbers are painted in: room for the last line's digits, then an inner
        // margin, so text scrolled sideways under it never touches a number (the owner's pass of
        // 2026-11-21).
        if self.lines.0 != self.revision {
            self.lines = (self.revision, self.source.lines().count());
        }
        let digits = self.lines.1.max(1).to_string().len().max(2) as f32;
        let numbers_width = digits * studio::EDITOR_FONT_SIZE * 0.6 + space::MD;
        let gutter_width = numbers_width + space::MD;
        // NOTE: egui_code_editor 0.3.7's `show` signature is `(ui, text, syntax)` — text before
        // syntax. The crate's own top-of-lib.rs doc example (`.show(ui, &self.syntax,
        // &mut self.code)`) is stale for this version and does NOT match the compiled API.
        let mut output = ui
            .horizontal_top(|ui| {
                ui.add_space(gutter_width);
                CodeEditor::default()
                    .id_source("vike-studio-editor")
                    // One row short of the panel: the estimate overshoots a little, and over the
                    // solid bars an overshoot is a vertical bar on a text that fits.
                    .with_rows(rows_for_height(avail_height, studio::EDITOR_FONT_SIZE) - 1)
                    .with_fontsize(studio::EDITOR_FONT_SIZE)
                    .with_theme(&ColorTheme::GRUVBOX.into())
                    .with_numlines(false)
                    .vscroll(false)
                    .show(ui, &mut self.source, &rhai_syntax())
                    .0
            })
            .inner;
        // The line numbers, at the scroll area's visible left edge (its clip), over the code: they
        // stay put while the text scrolls sideways under them.
        let clip = ui.clip_rect();
        let gutter =
            egui::Rect::from_x_y_ranges(clip.left()..=clip.left() + gutter_width, clip.y_range());
        let theme = ColorTheme::GRUVBOX;
        ui.painter().rect_filled(gutter, 0.0, theme.bg());
        let font = egui::FontId::monospace(studio::EDITOR_FONT_SIZE);
        let number = theme.type_color(egui_code_editor::TokenType::Comment(true));
        for (i, row) in output.galley.rows.iter().enumerate() {
            let y = output.galley_pos.y + row.rect().min.y;
            if y <= clip.bottom() && y + row.rect().height() >= clip.top() {
                let at = egui::pos2(gutter.left() + numbers_width - space::SM, y);
                let words = (i + 1).to_string();
                ui.painter().text(at, egui::Align2::RIGHT_TOP, words, font.clone(), number);
            }
        }
        let response = output.response.response.clone();
        if response.changed() {
            self.revision = next_revision();
        }
        if let Some(at) = jump {
            output.state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(at))));
            output.state.store(ui.ctx(), response.id);
            response.request_focus();
        }
        let cursor = output.cursor_range;
        if response.has_focus()
            && cursor != self.last_cursor
            && let Some(at) = cursor
        {
            ui.scroll_to_rect(cursor_rect(&output.galley, output.galley_pos, at.primary), None);
        }
        self.last_cursor = cursor;
        if let Some(at) = cursor {
            self.caret = Some(at.primary.index.into());
        }
        // The galley's right edge from the content's left, plus room for the cursor past the end.
        self.content_width =
            output.galley_pos.x - ui.min_rect().left() + output.galley.size().x + space::LG;
        self.laid_out = Some((output.galley, output.galley_pos));
        response
    }
}

/// Where egui's own text edit draws `cursor` of `galley` drawn at `origin`: the galley's rect, moved
/// to its origin.
fn cursor_rect(galley: &egui::Galley, origin: egui::Pos2, cursor: CCursor) -> egui::Rect {
    galley.pos_from_cursor(cursor).translate(origin.to_vec2() - egui::vec2(galley.rect.left(), 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_for_height_scales_with_available_height_and_clamps() {
        // 780px at 13px font ≈ 51 rows (measured pitch ≈ 15.08px) — the fill-the-panel case.
        assert_eq!(rows_for_height(780.0, 13.0), 51);
        // Degenerate heights clamp to the floor instead of yielding a zero-row editor.
        assert_eq!(rows_for_height(0.0, 13.0), 8);
        assert_eq!(rows_for_height(-50.0, 13.0), 8);
        // Absurd heights clamp to the ceiling.
        assert_eq!(rows_for_height(1.0e6, 13.0), 400);
    }

    #[test]
    fn default_source_is_a_runnable_sma_cross() {
        let e = StudioEditorPane::default();
        assert!(e.source.contains("fn on_bar"));
        assert!(e.source.contains("sma(FAST)"));
    }

    /// Both templates are LONG-ONLY: a short on a spot pair is refused whole by the spot law, so a
    /// template that ever goes short closes nothing there. The run that proves it trades on a spot
    /// pair is `crates/vike-studio/src/studio/tests/worker_polling.rs`'s
    /// `the_default_template_trades_on_a_spot_pair`.
    #[test]
    fn both_templates_never_go_short() {
        for src in [DEFAULT_SCRIPT, SWEEP_CAPTURE_SCRIPT] {
            assert!(
                src.contains("strategy.equity() * EQUITY_PERCENT / 100.0"),
                "a template's size is no share of the account:\n{src}"
            );
            assert!(!src.contains("Short"), "a template goes short:\n{src}");
            assert!(
                src.contains("strategy.close(Long)"),
                "a template never sells its long:\n{src}"
            );
        }
    }
    /// A line's start counts CHARS, as egui's cursor does: a multi-byte letter above moves it by one.
    #[test]
    fn a_line_starts_at_its_char_index_and_past_the_end_is_the_end() {
        let source = "é\nab\nc";
        assert_eq!(line_start_char(source, 1), 0);
        assert_eq!(line_start_char(source, 2), 2);
        assert_eq!(line_start_char(source, 3), 5);
        assert_eq!(line_start_char(source, 9), 6);
        assert_eq!(line_start_char(source, 0), 0);
    }

    /// An insert lands where the cursor last stood, char-wise, and before any click at the end; the cursor
    /// is asked to stand after it, and the buffer counts as changed.
    #[test]
    fn an_insert_lands_at_the_last_cursor_or_at_the_end() {
        let mut editor = StudioEditorPane::default();
        *editor.source_mut() = "é = ;".to_string();
        let before = editor.revision();
        editor.insert_at_cursor(" // end");
        assert_eq!(editor.source(), "é = ; // end");
        assert_ne!(editor.revision(), before, "an insert is a change");
        editor.caret = Some(4);
        editor.insert_at_cursor("sma(20)");
        assert_eq!(editor.source(), "é = sma(20); // end");
        assert_eq!(editor.cursor_to, Some(11), "the cursor goes after the inserted call");
        // A cursor past a text that shrank since writes at the end.
        editor.caret = Some(10_000);
        editor.insert_at_cursor("!");
        assert!(editor.source().ends_with("// end!"));
    }

    #[test]
    fn rhai_syntax_is_defined() {
        let _ = syntax::rhai_syntax(); // constructs without panic
    }
}
