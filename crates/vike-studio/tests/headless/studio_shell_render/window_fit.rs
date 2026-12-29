//! **The Studio's pages paint no text over another at the size its window opens at, nor at any smaller
//! one.** The pages shell is drawn the way the desktop's tool window draws its body: inside the scroll
//! area that bounds a window's body (`crates/vike-app-core/src/ui/window/state/chrome.rs`'s
//! `WindowBodyBounds`, spelled again here because this crate does not link `vike-app-core`), at a body
//! of a given size, and what the last frame PAINTED is read back: every text with the rect it is visible
//! in. Two texts sharing more than a point each way are one drawn over the other
//! (`crates/vike-ui-theme/src/painted.rs`'s `overlapping`, the one check every window's fit test asks,
//! proven able to fail by that file's own test).
//!
//! The sizes: the one the window opens at (`workspace::STUDIO_WINDOW_SIZE`), the shell's floor
//! (`studio::PAGES_MIN_SIZE`), and the smallest window a drag reaches (`workspace::MIN_WIDTH` x
//! `workspace::MIN_HEIGHT`), where the shell keeps its floor's layout and the window scrolls it.
//! `crates/vike-app-core/tests/screens/tool_window_fit.rs`'s
//! `the_studio_window_opens_no_smaller_than_its_pages_floor` holds the other half: the body the real
//! window offers at its opening size is no smaller than that floor.
//!
//! The opening size was the old Studio's until 2026-12-23 (560 x 440): the pages shell drew its header's
//! server line over the page's title, the menu's last row over the jobs box and the strategy page's two
//! halves over each other, and nothing drew the Studio at the size it opens at.

use egui::{Rect, Vec2, vec2};
use egui_kittest::Harness;
use vike_studio::{StudioChatApiKeys, StudioPage, StudioState, StudioStrategyRight};
use vike_ui_theme::painted::{overlapping, text_rects};
use vike_ui_theme::value::{studio, workspace};

use super::right_tabs::state_over_one_run;
use super::support::{run_until, settle};
use crate::common::{page_state, seeded_store};

/// The margin `egui_kittest` draws a harness's root inside, on every side.
const HARNESS_MARGIN: f32 = 8.0;

/// Where a frame leaves what it laid out: the body's viewport and the rect its content covers.
const LAID: &str = "studio-window-fit-laid";

/// The pages shell over `st` as a window's body of `body` points draws it.
fn window_body(st: StudioState, body: Vec2) -> Harness<'static, StudioState> {
    Harness::builder()
        .with_size(body + Vec2::splat(2.0 * HARNESS_MARGIN))
        .with_max_steps(64)
        .build_ui_state(
            |ui, st: &mut StudioState| {
                if vike_ui_theme::harness::type_ready(ui.ctx()) {
                    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                        let viewport = ui.max_rect();
                        st.ui(ui);
                        let laid = (viewport, ui.min_rect());
                        ui.data_mut(|d| d.insert_temp(egui::Id::unique(LAID), laid));
                    });
                }
            },
            st,
        )
}

/// The body's viewport and the rect its content covers, of the last frame.
fn laid(h: &Harness<'static, StudioState>) -> (Rect, Rect) {
    h.ctx.data(|d| d.get_temp(egui::Id::unique(LAID))).expect("a frame drew the body")
}

/// What is drawn: a built page with no server answering, or the strategy page of a file with one
/// finished backtest (its four numbers in the bar, the server connected), on its Claude tab.
#[derive(Debug, Clone, Copy)]
enum Body {
    Page(StudioPage),
    Strategy,
}

impl Body {
    fn all() -> Vec<Body> {
        StudioPage::BUILT.iter().map(|&page| Body::Page(page)).chain([Body::Strategy]).collect()
    }

    fn state(self) -> StudioState {
        match self {
            Body::Page(page) => {
                let (dir, store) = seeded_store();
                let st = page_state(&store, &dir, page, StudioChatApiKeys::default());
                // The state keeps every path it needs; the folder lives as long as the test's process.
                std::mem::forget(dir);
                st
            }
            Body::Strategy => state_over_one_run(StudioStrategyRight::Claude),
        }
    }
}

/// Draw every [`Body`] at a body of `size`, print what it laid out and return what is painted over
/// what, with the viewport and the content each laid out.
fn drawn_at(size: Vec2) -> Vec<(String, Vec<String>, Rect, Rect)> {
    Body::all()
        .into_iter()
        .map(|body| {
            let name = format!("{body:?}");
            let mut h = window_body(body.state(), size);
            match body {
                Body::Strategy => {
                    run_until(&mut h, |h| matches!(h.state().home.runs, Some(Ok(_))));
                }
                Body::Page(_) => settle(&mut h),
            }
            let (viewport, content) = laid(&h);
            println!(
                "STUDIO FIT {name} at {size:?}: viewport {:?}, content {:?}",
                viewport.size(),
                content.size()
            );
            (name, overlapping(&text_rects(&h.output().shapes)), viewport, content)
        })
        .collect()
}

/// **The Studio window opens with no text painted over another, and with nothing to scroll**: every
/// page, and the strategy page, at the opening size and at the shell's floor.
#[test]
fn the_studio_opens_with_no_text_over_another_and_nothing_to_scroll() {
    let mut failures = Vec::new();
    for size in [workspace::STUDIO_WINDOW_SIZE, studio::PAGES_MIN_SIZE] {
        for (name, over, viewport, content) in drawn_at(size) {
            failures.extend(over.into_iter().map(|pair| format!("{name} at {size:?}: {pair}")));
            let past = (content.max - viewport.max).max(Vec2::ZERO);
            if past.x > 0.5 || past.y > 0.5 {
                failures
                    .push(format!("{name} at {size:?}: the body runs {past:?} past the window"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// **Dragged under its floor, the shell keeps the floor's layout and the window scrolls it**: at the
/// smallest window a drag reaches the body is still laid out at `studio::PAGES_MIN_SIZE`, and what
/// shows of it has no text over another.
#[test]
fn under_its_floor_the_shell_keeps_its_layout_and_the_window_scrolls() {
    let smallest = vec2(workspace::MIN_WIDTH, workspace::MIN_HEIGHT);
    let mut failures = Vec::new();
    for (name, over, _, content) in drawn_at(smallest) {
        failures.extend(over.into_iter().map(|pair| format!("{name}: {pair}")));
        let short = (studio::PAGES_MIN_SIZE - content.size()).max(Vec2::ZERO);
        if short.x > 0.5 || short.y > 0.5 {
            failures.push(format!("{name}: laid out {short:?} under the floor"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
