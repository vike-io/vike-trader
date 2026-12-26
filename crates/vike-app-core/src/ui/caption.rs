//! The app's CAPTION: the frameless bar across the top of the main window — the Vike mark, the
//! File / Window / Help menus, the command palette, the tool launchers and the window controls.
//! (The GPU candle toggle and View → Timezone moved to the Settings window's Display section.)
//!
//! It moved down out of `vike-desktop`'s `draw_chrome` in step 7 of the design system
//! (`docs/superpowers/specs/2026-09-28-gui-design-system-design.md` §9) for the reason
//! `crate::ui::window::title_bar` did: every decision it makes is CPU work, and here the CI
//! roster runs its tests. The shell keeps what only it can hold — the launcher textures it loaded —
//! and applies the actions this returns.
//!
//! It paints from the INSTALLED appearance (`vike_ui_theme::appearance::current`), never from
//! `vike_ui_theme::palette`'s compile-time Graphite: the theme's background under the bar, its
//! surface under the palette field and its accent as the field's focus ring (spec §2), its hover
//! colour under a hovered launcher. On Midnight, Dusk and Carbon the bar used to stay Graphite's
//! `#0D1117`, a band above windows that had already changed.
//!
//! Its GEOMETRY is fixed on purpose: the caption is the app window's own title bar, not one of the
//! window headers spec §3.4 sizes by density, and its launchers are PNGs drawn at their 18 px design
//! size.

use egui::{Align, Button, CornerRadius, Layout, Sense, UiBuilder};
use vike_ui_theme::appearance;
use vike_ui_theme::icons::{self, ThemeIcon};
use vike_ui_theme::metrics::{RADIUS, space};
use vike_ui_theme::theme::ThemePalette;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::caption;

use crate::ui::menu_bar::{MenuBarActions, menu_bar};
use crate::ui::window::spawn::WindowSpawnTarget;

// The caption's measures (its height — the Python app's `TITLEBAR_H` —, a window control, a launcher's
// square, the command palette field's height and widest) are rows of `ui-theme.toml`, group
// `caption`: `caption::CAPTION_HEIGHT`, `caption::CONTROL_WIDTH`, `caption::LAUNCHER_BOX`,
// `caption::PALETTE_HEIGHT`, `caption::PALETTE_MAX_WIDTH`, and the room the palette leaves the clusters
// either side of it, `caption::PALETTE_LEFT_CLEAR` and `caption::PALETTE_RIGHT_CLEAR`. The palette
// field's height is fixed chrome: only content spacing follows density here (owner decision 4 of
// the step-7 plan), and the field takes the density's control height when it becomes the
// component kit's text input.

/// The command palette's hint, shown while the field is empty.
const PALETTE_HINT: &str = "Type symbol or command…  ( / )";
/// `/`: focus the command palette, as [`PALETTE_HINT`] says, while no widget has the keyboard (a
/// text field keeps its `/`). `caption_bar` consumes it and Help → Keyboard shortcuts lists it
/// (`crate::ui::help`). Until 2026-11-16 the hint promised it and nothing bound it.
pub(crate) const FOCUS_PALETTE: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Slash);

/// One tool launcher.
pub struct CaptionLauncher<'a> {
    /// Its accessible name and its hover text (followed by why, when it opens nothing).
    pub name: &'a str,
    /// The icon the shell loaded; `None` until it has.
    pub texture: Option<&'a egui::TextureHandle>,
    /// The window it opens; `None` for a launcher with no tool behind it yet.
    pub opens: Option<WindowSpawnTarget>,
}

/// What the caption draws from.
pub struct CaptionInputs<'a> {
    /// The saved layouts, for File → Load layout and Delete layout.
    pub layouts: &'a [String],
    /// Left to right, as the bar shows them.
    pub launchers: &'a [CaptionLauncher<'a>],
}

/// What the caption decided this frame. The window controls and a drag act on the viewport
/// themselves, as they did before the move.
#[derive(Default)]
pub struct CaptionActions {
    pub menu: MenuBarActions,
    /// The launcher clicked this frame, as what it opens.
    pub opens: Option<WindowSpawnTarget>,
    /// Enter was pressed in the command palette.
    pub palette_submit: bool,
}

/// The caption as the main window's top panel.
pub fn caption_bar(
    ui: &mut egui::Ui,
    inputs: &CaptionInputs<'_>,
    palette_text: &mut String,
) -> CaptionActions {
    let mut out = CaptionActions::default();
    egui::Panel::top("caption").frame(egui::Frame::NONE).show_separator_line(false).show(
        ui,
        |ui| {
            let look = appearance::current(ui.ctx());
            let t = ThemePalette::of(look.theme);
            let (cap, cap_response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), caption::CAPTION_HEIGHT),
                Sense::click_and_drag(),
            );
            ui.painter().rect_filled(cap, 0.0, t.background);
            if cap_response.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if cap_response.double_clicked() {
                let m = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
            }
            // LEFT: the mark and the menus.
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(cap.shrink2(egui::vec2(space::LG, space::SM)))
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    // The Vike mark, orange on every theme (design system spec §6), in the old "V"
                    // tile's footprint, so nothing beside it moves.
                    let (br, _) = ui.allocate_exact_size(caption::MARK_SIZE, Sense::hover());
                    vike_ui_theme::brand::paint_mark(ui.painter(), br);
                    ui.add_space(space::XL);
                    // The menu bar is the LAST thing in this row, on purpose (issue #2320): egui's
                    // `MenuBar::ui` sets its min size to the whole rest of the row, so anything drawn
                    // after it lands past the caption's edge. A new item here goes BEFORE it.
                    out.menu = menu_bar(ui, &[], inputs.layouts);
                },
            );
            // RIGHT: the window controls, then the launchers.
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(cap.shrink2(egui::vec2(space::NONE, space::XS)))
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = space::NONE;
                    ui.visuals_mut().button_frame = false;
                    let icon_px = look.text_size.px(ThemeTextRole::Title);
                    let control = |ui: &mut egui::Ui, icon: ThemeIcon, tip: &str| -> bool {
                        let button = Button::new(icon.rich().size(icon_px));
                        icons::named(
                            ui.add_sized(
                                [caption::CONTROL_WIDTH, caption::CAPTION_HEIGHT - 2.0 * space::XS],
                                button,
                            ),
                            tip,
                        )
                        .clicked()
                    };
                    if control(ui, icons::CLOSE, "Close") {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let m = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                    if control(ui, if m { icons::RESTORE } else { icons::MAXIMIZE }, "Maximize") {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
                    }
                    if control(ui, icons::MINIMIZE, "Minimize") {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    ui.add_space(space::XL);
                    ui.spacing_mut().item_spacing.x = space::XS; // vike topbar QSS spacing:2px
                    for l in inputs.launchers.iter().rev() {
                        if launcher(ui, l).clicked()
                            && let Some(o) = l.opens
                        {
                            out.opens = Some(o);
                        }
                    }
                },
            );
            // CENTRE: the command palette, centred in the gap between the two clusters.
            let gap_left = cap.left() + caption::PALETTE_LEFT_CLEAR;
            let gap_right = cap.right() - caption::PALETTE_RIGHT_CLEAR;
            let pal_w = caption::PALETTE_MAX_WIDTH.min(
                (gap_right - gap_left - caption::PALETTE_SIDE_GAP).max(caption::PALETTE_MIN_WIDTH),
            );
            let pal = egui::Rect::from_center_size(
                egui::pos2((gap_left + gap_right) / 2.0, cap.center().y),
                egui::vec2(pal_w, caption::PALETTE_HEIGHT),
            );
            ui.scope_builder(
                UiBuilder::new().max_rect(pal).layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    let response = palette_field(ui, palette_text, pal_w);
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        out.palette_submit = true;
                    }
                    // The `/` the key also types is this frame's: the field takes focus for the next.
                    if !ui.ctx().egui_wants_keyboard_input()
                        && ui.input_mut(|i| i.consume_shortcut(&FOCUS_PALETTE))
                    {
                        response.request_focus();
                    }
                },
            );
        },
    );
    out
}

/// One launcher: its icon at the PNGs' design size, the theme's hover fill under it while hovered,
/// its name as hover text and as its accessible name (`icons::named`).
///
/// A launcher that opens nothing yet (`CaptionLauncher::opens` is `None`) is not a button: its icon
/// is faded as egui fades a disabled widget, it takes no hover fill and no click, and its hover text
/// says why. Until 2026-12-23 it looked and hovered like the others and a click did nothing.
fn launcher(ui: &mut egui::Ui, l: &CaptionLauncher<'_>) -> egui::Response {
    let built = l.opens.is_some();
    let hover = ThemePalette::of(appearance::current(ui.ctx()).theme).hover;
    let (rect, response) = ui.allocate_exact_size(
        egui::Vec2::splat(caption::LAUNCHER_BOX),
        if built { Sense::click() } else { Sense::hover() },
    );
    if built && response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), hover);
    }
    if let Some(tex) = l.texture {
        let opacity = ui.opacity();
        if !built {
            ui.multiply_opacity(ui.visuals().disabled_alpha());
        }
        // egui's own untinted image — the pixels the old `painter.image(…, WHITE)` drew.
        egui::Image::from_texture(egui::load::SizedTexture::from_handle(tex))
            .paint_at(ui, rect.shrink(space::SM));
        ui.set_opacity(opacity);
    }
    if built {
        return icons::named(response, l.name);
    }
    // `icons::named` would make the bare name the hover text too; and egui gives a widget that
    // senses only hover no accessibility node of its own, so this one is described here.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, false, l.name));
    response.on_hover_text(format!("{}: not built yet", l.name))
}

/// The command palette's field: the kit's text input (the accent focus ring, the density's height,
/// the Body role), raised on the theme's surface.
fn palette_field(ui: &mut egui::Ui, text: &mut String, width: f32) -> egui::Response {
    let t = vike_ui_theme::components::ThemeTokens::of(ui.ctx());
    // The kit's input draws on egui's `extreme_bg_color`, the theme's background everywhere else.
    ui.visuals_mut().extreme_bg_color = t.theme.surface;
    ui.spacing_mut().text_edit_width = width;
    vike_ui_theme::components::input::text(
        ui,
        text,
        vike_ui_theme::components::input::ThemeInputField {
            hint: PALETTE_HINT,
            ..Default::default()
        },
    )
}

/// Shape-level test helpers for the chrome modules (`caption`, `crate::ui::status_bar`, and the
/// dialogs step 7b moves down) and vike-desktop's chart window (under `test-support`): the shapes one
/// pass paints (the context, `vike_ui_theme::painted`'s `context_with`, and the colours and sizes in the
/// shapes are read back there, shared with every GUI crate).
#[cfg(any(test, feature = "test-support"))]
pub mod test_shapes {
    use egui::Shape;

    /// A 1200 × 400 point screen: room for the caption's two clusters and its palette.
    pub fn raw() -> egui::RawInput {
        vike_ui_theme::painted::raw_sized(1200.0, 400.0)
    }

    /// Every shape one pass of `add` paints on `input`, `Shape::Vec`s flattened.
    pub fn pass(
        context: &egui::Context,
        input: egui::RawInput,
        mut add: impl FnMut(&mut egui::Ui),
    ) -> Vec<Shape> {
        let mut out = context.run_ui(input, |ui| add(ui));
        let mut stack: Vec<Shape> =
            std::mem::take(&mut out.shapes).into_iter().map(|c| c.shape).collect();
        out.drop_without_applying_deltas();
        let mut flat = Vec::new();
        while let Some(s) = stack.pop() {
            match s {
                Shape::Vec(v) => stack.extend(v),
                s => flat.push(s),
            }
        }
        flat
    }

    /// The shapes of the SECOND of two passes: a popup, a tooltip or a window lays itself out on a
    /// sizing pass that paints nothing.
    pub fn second_pass(context: &egui::Context, mut add: impl FnMut(&mut egui::Ui)) -> Vec<Shape> {
        pass(context, raw(), &mut add);
        pass(context, raw(), &mut add)
    }
}

#[cfg(test)]
mod tests {
    use super::test_shapes::{pass, raw, second_pass};
    use super::*;
    use crate::ui::window::WindowKind;
    use egui::Shape;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::{Arc, Mutex};
    use vike_ui_theme::appearance::{ThemeAppearance, apply};
    use vike_ui_theme::metrics::{RADIUS, ThemeDensity};
    use vike_ui_theme::painted::{context_with, texts};
    use vike_ui_theme::theme::{ThemePalette, ThemePaletteId};
    use vike_ui_theme::type_scale::{ThemeTextRole, ThemeTextSize};

    const CHART: WindowSpawnTarget = WindowSpawnTarget::Window(WindowKind::Chart);
    const LAUNCHERS: [CaptionLauncher<'static>; 2] = [
        CaptionLauncher { name: "Chart", texture: None, opens: Some(CHART) },
        CaptionLauncher { name: "Screener", texture: None, opens: None },
    ];

    fn inputs() -> CaptionInputs<'static> {
        CaptionInputs { layouts: &[], launchers: &LAUNCHERS }
    }

    fn draw(ui: &mut egui::Ui) -> CaptionActions {
        caption_bar(ui, &inputs(), &mut String::new())
    }

    /// The fill of the caption's own rectangle.
    fn caption_fill(shapes: &[Shape]) -> Option<egui::Color32> {
        shapes.iter().find_map(|s| match s {
            Shape::Rect(r) if r.rect.top() == 0.0 && r.rect.height() == caption::CAPTION_HEIGHT => {
                Some(r.fill)
            }
            _ => None,
        })
    }

    /// THE MEASURED DEFECT. The caption was `palette::BG` — Graphite's background — on every theme:
    /// a band of `#0D1117` above windows that had already turned Midnight, Dusk or Carbon.
    #[test]
    fn the_caption_is_painted_in_each_themes_background() {
        for id in ThemePaletteId::ALL {
            let context =
                context_with(&ThemeAppearance { theme: id, ..ThemeAppearance::default() });
            let shapes = pass(&context, raw(), |ui| {
                draw(ui);
            });
            assert_eq!(caption_fill(&shapes), Some(ThemePalette::of(id).background), "{id:?}");
        }
    }

    /// A choice in the Settings window reaches the caption on the next frame: the painter reads
    /// the context every frame, and nothing is cached at start.
    #[test]
    fn a_live_theme_change_repaints_the_caption_on_the_next_frame() {
        let context = context_with(&ThemeAppearance::default());
        let fill = |context: &egui::Context| {
            caption_fill(&pass(context, raw(), |ui| {
                draw(ui);
            }))
        };
        assert_eq!(fill(&context), Some(ThemePalette::of(ThemePaletteId::Graphite).background));
        apply(
            &context,
            &ThemeAppearance { theme: ThemePaletteId::Midnight, ..ThemeAppearance::default() },
        );
        assert_eq!(fill(&context), Some(ThemePalette::of(ThemePaletteId::Midnight).background));
    }

    /// The palette field sits on the theme's surface and, focused, is ringed in the theme's accent
    /// (spec §2) — through the kit's input now, focused as a person focuses it.
    #[test]
    fn the_palette_field_is_raised_on_the_surface_and_ringed_in_the_accent() {
        for id in ThemePaletteId::ALL {
            let a = ThemeAppearance { theme: id, ..ThemeAppearance::default() };
            let installed = egui::Id::unique("caption-test-installed");
            let mut h =
                Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(move |ui| {
                    // The first frame installs the theme and draws nothing: the bundled faces land on
                    // the next frame (`vike_ui_theme::harness`'s module doc).
                    if !ui.ctx().data(|d| d.get_temp::<bool>(installed)).unwrap_or(false) {
                        vike_ui_theme::appearance::install(ui.ctx(), &a);
                        ui.ctx().data_mut(|d| d.insert_temp(installed, true));
                        ui.ctx().request_repaint();
                        return;
                    }
                    draw(ui);
                });
            h.run();
            h.get_by_role(egui::accesskit::Role::TextInput).focus();
            h.run();
            let t = ThemePalette::of(id);
            let frame = h.output().shapes.iter().find_map(|c| match &c.shape {
                Shape::Rect(r) if r.fill == t.surface && r.rect.width() > 100.0 => {
                    Some(r.stroke.color)
                }
                _ => None,
            });
            assert_eq!(frame, Some(t.accent), "{id:?}: the focused field's frame");
        }
    }

    /// The field is the density's control height (spec §3.4); the kit's input sets it.
    #[test]
    fn the_palette_field_is_the_densitys_control_height() {
        for d in ThemeDensity::ALL {
            let context =
                context_with(&ThemeAppearance { density: d, ..ThemeAppearance::default() });
            let shapes = pass(&context, raw(), |ui| {
                draw(ui);
            });
            let surface = ThemePalette::of(ThemePaletteId::Graphite).surface;
            let height = shapes.iter().find_map(|s| match s {
                Shape::Rect(r) if r.fill == surface && r.rect.width() > 100.0 => {
                    Some(r.rect.height())
                }
                _ => None,
            });
            assert_eq!(height, Some(d.metrics().control_height), "{d:?}");
        }
    }

    /// A hovered launcher takes the theme's hover fill at the 4 px radius. It was a fixed `#1E242C`
    /// at 5 px on every theme.
    #[test]
    fn a_hovered_launcher_takes_the_themes_hover_fill() {
        for id in ThemePaletteId::ALL {
            let context =
                context_with(&ThemeAppearance { theme: id, ..ThemeAppearance::default() });
            let mut at = egui::Rect::NOTHING;
            pass(&context, raw(), |ui| at = launcher(ui, &LAUNCHERS[0]).rect);
            let hover =
                egui::RawInput { events: vec![egui::Event::PointerMoved(at.center())], ..raw() };
            let shapes = pass(&context, hover, |ui| {
                launcher(ui, &LAUNCHERS[0]);
            });
            let hovered = shapes.iter().find_map(|s| match s {
                Shape::Rect(r) if r.fill == ThemePalette::of(id).hover => Some(r.corner_radius),
                _ => None,
            });
            assert_eq!(hovered, Some(egui::CornerRadius::same(RADIUS)), "{id:?}");
        }
    }

    /// A launcher with no tool behind it is no button: a click on it opens nothing and its hover
    /// text says why, under its own name; the one beside it still opens its window.
    #[test]
    fn a_launcher_with_no_tool_behind_it_opens_nothing_and_says_so() {
        let opened = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&opened);
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(move |ui| {
            if !vike_ui_theme::harness::type_ready(ui.ctx()) {
                return;
            }
            if let Some(o) = draw(ui).opens {
                *sink.lock().unwrap() = Some(o);
            }
        });
        h.run();
        h.get_by_label("Screener").click();
        h.run();
        assert_eq!(*opened.lock().unwrap(), None, "a launcher with no tool opened one");
        h.get_by_label("Chart").click();
        h.run();
        assert_eq!(*opened.lock().unwrap(), Some(CHART));

        let context = context_with(&ThemeAppearance::default());
        context.memory_mut(|m| m.set_everything_is_visible(true));
        let shapes = second_pass(&context, |ui| {
            launcher(ui, &LAUNCHERS[1]);
        });
        let words: Vec<String> = texts(&shapes).into_iter().map(|(s, _, _)| s).collect();
        assert!(words.iter().any(|w| w == "Screener: not built yet"), "{words:?}");
    }

    /// A launcher is named, for a screen reader, by its own `name`: the render check of 2026-10-03
    /// found every launcher icon with an empty accessible name, four of them the same chart glyph.
    #[test]
    fn a_launcher_is_named_for_a_screen_reader_by_its_name() {
        let mut h = Harness::builder().build_ui(|ui| {
            launcher(ui, &LAUNCHERS[0]);
        });
        h.run();
        assert!(h.query_by_label(LAUNCHERS[0].name).is_some(), "the launcher has no name");
    }

    /// The caption keeps only the mark and the menus on its left: the GPU candle toggle and View →
    /// Timezone moved to the Settings window's Display section, and View, left empty, went with
    /// them. `everything_is_visible` draws every tooltip at once, so a hover text left behind shows.
    #[test]
    fn the_caption_has_no_gpu_widget_and_no_view_menu() {
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(|ui| {
            if vike_ui_theme::harness::type_ready(ui.ctx()) {
                draw(ui);
            }
        });
        h.run();
        h.get_by_label("File");
        assert!(h.query_by_label("GPU").is_none(), "the GPU toggle left the caption");
        assert!(h.query_by_label("View").is_none(), "View held only Timezone");
        let context = context_with(&ThemeAppearance::default());
        context.memory_mut(|m| m.set_everything_is_visible(true));
        let shapes = second_pass(&context, |ui| {
            draw(ui);
        });
        let words: Vec<String> = texts(&shapes).into_iter().map(|(s, _, _)| s).collect();
        assert!(!words.iter().any(|w| w.contains("GPU")), "{words:?}");
    }

    /// ISSUE #2320. egui's `MenuBar::ui` claims the rest of the row, so anything drawn after it is
    /// laid out past the caption's right edge: never visible, never clickable. The menus are the
    /// row's last item, and each one is inside the caption and clear of the palette field.
    #[test]
    fn the_menus_are_laid_out_inside_the_caption() {
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(|ui| {
            if vike_ui_theme::harness::type_ready(ui.ctx()) {
                draw(ui);
            }
        });
        h.run();
        let palette = h.get_by_role(egui::accesskit::Role::TextInput).rect();
        // The caption's own rectangle as painted: the harness's ui sits inside a margin, so the
        // caption does not start at the origin (a zero-based rectangle failed the first run).
        let cap = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                Shape::Rect(r)
                    if r.rect.height() == caption::CAPTION_HEIGHT && r.rect.width() > 1000.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .expect("the caption paints its own rectangle");
        for name in ["File", "Window", "Help"] {
            let menu = h.get_by_label(name).rect();
            assert!(cap.contains_rect(menu), "{name}: {menu:?} is outside {cap:?}");
            assert!(menu.right() <= palette.left(), "{name}: {menu:?} runs into {palette:?}");
        }
    }

    /// Every caption text is ITS OWN role's size, at both text sizes: the menu's words the Strong
    /// role, what is typed into the palette and its hint the Body role, the
    /// window controls the Title role. The palette is drawn both empty (its hint shows) and holding
    /// a symbol, because only the typed text is laid out in the field's own font — egui draws the
    /// hint in its Body style whatever that font is.
    ///
    /// Checked per text, never against a SET of roles: a literal 12 is the Strong role at Standard
    /// and the Body role at Large, so "is it some role's size" admits it at both text sizes. Every
    /// text must be classified here, so a new one cannot slip past unchecked.
    #[test]
    fn every_caption_text_is_its_own_roles_size() {
        const TYPED: &str = "ETHUSDT";
        let controls: Vec<String> = [icons::CLOSE, icons::MAXIMIZE, icons::MINIMIZE]
            .iter()
            .map(|i| i.rich().text().to_string())
            .collect();
        let role_of = |text: &str| match text {
            "File" | "Window" | "Help" => Some(ThemeTextRole::Strong),
            TYPED | PALETTE_HINT => Some(ThemeTextRole::Body),
            t if controls.iter().any(|c| c == t) => Some(ThemeTextRole::Title),
            _ => None,
        };
        for size in ThemeTextSize::ALL {
            let context =
                context_with(&ThemeAppearance { text_size: size, ..ThemeAppearance::default() });
            for (typed, field_text) in [("", PALETTE_HINT), (TYPED, TYPED)] {
                let shapes = pass(&context, raw(), |ui| {
                    caption_bar(ui, &inputs(), &mut typed.to_string());
                });
                let drawn = texts(&shapes);
                for want in ["File", "Window", "Help", field_text] {
                    assert!(drawn.iter().any(|(t, _, _)| t == want), "{size:?}: {want:?} is drawn");
                }
                // An empty field lays out its (empty) text too; a galley with no text paints nothing.
                for (text, px, _) in drawn.into_iter().filter(|(t, _, _)| !t.is_empty()) {
                    let role = role_of(&text)
                        .unwrap_or_else(|| panic!("{size:?}: {text:?} has no role in this test"));
                    assert_eq!(px, size.px(role), "{size:?}: {text:?} is {role:?}");
                }
            }
        }
    }

    /// The move keeps what the caption does: its three window controls are named for a screen
    /// reader, and Enter in the palette submits what was typed.
    #[test]
    fn the_move_keeps_the_window_controls_and_the_palette_submit() {
        let typed = Arc::new(Mutex::new(String::new()));
        let submitted = Arc::new(Mutex::new(false));
        let (text, sink) = (Arc::clone(&typed), Arc::clone(&submitted));
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(move |ui| {
            if !vike_ui_theme::harness::type_ready(ui.ctx()) {
                return;
            }
            let out = caption_bar(ui, &inputs(), &mut text.lock().unwrap());
            if out.palette_submit {
                *sink.lock().unwrap() = true;
            }
        });
        h.run();
        for name in ["Close", "Maximize", "Minimize"] {
            h.get_by_label(name);
        }
        h.get_by_role(egui::accesskit::Role::TextInput).focus();
        h.run();
        h.get_by_role(egui::accesskit::Role::TextInput).type_text("ETHUSDT");
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(*typed.lock().unwrap(), "ETHUSDT");
        assert!(*submitted.lock().unwrap(), "Enter submits");
    }

    /// `/` focuses the palette, as its hint says (`FOCUS_PALETTE`): the text typed after it lands in
    /// the field, which nothing else focused (`type_text` sends text and focuses nothing).
    #[test]
    fn slash_focuses_the_palette_as_its_hint_says() {
        let typed = Arc::new(Mutex::new(String::new()));
        let text = Arc::clone(&typed);
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 200.0)).build_ui(move |ui| {
            if !vike_ui_theme::harness::type_ready(ui.ctx()) {
                return;
            }
            caption_bar(ui, &inputs(), &mut text.lock().unwrap());
        });
        h.run();
        assert!(!h.get_by_role(egui::accesskit::Role::TextInput).is_focused());
        h.key_press(FOCUS_PALETTE.logical_key);
        h.run();
        assert!(h.get_by_role(egui::accesskit::Role::TextInput).is_focused());
        h.get_by_role(egui::accesskit::Role::TextInput).type_text("BTCUSDT");
        h.run();
        assert_eq!(*typed.lock().unwrap(), "BTCUSDT");
    }
}
