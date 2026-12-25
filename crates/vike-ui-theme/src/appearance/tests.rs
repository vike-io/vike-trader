//! Tests for `appearance`: the egui visuals, text styles and spacing each appearance installs.

use super::*;
use crate::color_math::contrast_ratio;
use crate::roles::ThemeColourRole;
use crate::theme::{ThemePalette, ThemePaletteId};
use egui::Color32;

/// Graphite, the default appearance's theme; `crate::theme`'s `graphite_is_todays_palette` pins
/// every one of its values to today's rgb.
fn graphite() -> &'static ThemePalette {
    ThemePalette::of(ThemePaletteId::Graphite)
}

/// Every colour the installed `Visuals` carries, by name.
///
/// ⚠ EXHAUSTIVE on purpose: every struct is destructured without `..`, so an egui upgrade that
/// adds a field — possibly a colour nobody set — fails to COMPILE here instead of passing
/// unchecked. A new non-colour field is named with `_`; a new colour joins the list below.
/// `deprecated` is allowed because egui 0.36 still carries `clip_rect_margin` (deprecated,
/// no effect), and naming it is what keeps the pattern exhaustive.
#[expect(deprecated)]
fn colour_slots(v: &Visuals) -> Vec<(String, Color32)> {
    use egui::style::{
        CodeVisuals, GridStyle, ImeComposition, Selection, TableStyle, TextCursorStyle,
        WidgetVisuals, Widgets,
    };
    let Visuals {
        dark_mode: _,
        text_options: _,
        override_text_color,
        weak_text_alpha: _,
        weak_text_color,
        widgets,
        selection,
        ime_composition,
        hyperlink_color,
        faint_bg_color,
        extreme_bg_color,
        text_edit_bg_color,
        code,
        warn_fg_color,
        error_fg_color,
        window_corner_radius: _,
        window_shadow,
        window_fill,
        window_stroke,
        window_highlight_topmost: _,
        menu_corner_radius: _,
        panel_fill,
        popup_shadow,
        resize_corner_size: _,
        text_cursor,
        clip_rect_margin: _,
        button_frame: _,
        collapsing_header_frame: _,
        indent_has_left_vline: _,
        striped: _,
        grid,
        table,
        slider_trailing_fill: _,
        handle_shape: _,
        interact_cursor: _,
        image_loading_spinners: _,
        numeric_color_space: _,
        disabled_alpha: _,
    } = v;
    let Selection { bg_fill: selection_bg, stroke: selection_stroke } = selection;
    let ImeComposition { active_underline_stroke, inactive_underline_stroke, legacy_visuals: _ } =
        ime_composition;
    let TextCursorStyle { stroke: cursor, preview: _, blink: _, on_duration: _, off_duration: _ } =
        text_cursor;
    let CodeVisuals {
        bg_color: code_bg_color,
        stroke: code_stroke,
        text_color: code_text_color,
        corner_radius: _,
        margin: _,
    } = code;
    let GridStyle { striped: _, stripe_fill: grid_stripe_fill } = grid;
    let TableStyle {
        striped: _,
        stripe_fill: table_stripe_fill,
        header_fill: table_header_fill,
        hovered_row_fill: table_hovered_row_fill,
        selected_row_fill: table_selected_row_fill,
        outer_stroke: table_outer_stroke,
        corner_radius: _,
        header_stroke: table_header_stroke,
        row_stroke: table_row_stroke,
        column_stroke: table_column_stroke,
        resize_stroke: table_resize_stroke,
        cell_margin: _,
    } = table;
    let stroke = |s: &egui::Stroke| {
        let egui::Stroke { width: _, color } = s;
        *color
    };
    let shadow = |s: &egui::Shadow| {
        let egui::Shadow { offset: _, blur: _, spread: _, color } = s;
        *color
    };
    let mut out: Vec<(String, Color32)> = [
        ("panel_fill", *panel_fill),
        ("window_fill", *window_fill),
        ("extreme_bg_color", *extreme_bg_color),
        ("faint_bg_color", *faint_bg_color),
        ("code.bg_color", *code_bg_color),
        ("code.stroke", stroke(code_stroke)),
        ("table.header_fill", *table_header_fill),
        ("table.outer_stroke", stroke(table_outer_stroke)),
        ("table.header_stroke", stroke(table_header_stroke)),
        ("table.row_stroke", stroke(table_row_stroke)),
        ("table.column_stroke", stroke(table_column_stroke)),
        ("hyperlink_color", *hyperlink_color),
        ("warn_fg_color", *warn_fg_color),
        ("error_fg_color", *error_fg_color),
        ("window_stroke", stroke(window_stroke)),
        ("selection.bg_fill", *selection_bg),
        ("selection.stroke", stroke(selection_stroke)),
        ("text_cursor", stroke(cursor)),
        ("ime.active", stroke(active_underline_stroke)),
        ("ime.inactive", stroke(inactive_underline_stroke)),
        ("window_shadow", shadow(window_shadow)),
        ("popup_shadow", shadow(popup_shadow)),
    ]
    .into_iter()
    .map(|(n, c)| (n.to_string(), c))
    .collect();
    let Widgets { noninteractive, inactive, hovered, active, open } = widgets;
    for (state, w) in [
        ("noninteractive", noninteractive),
        ("inactive", inactive),
        ("hovered", hovered),
        ("active", active),
        ("open", open),
    ] {
        let WidgetVisuals {
            bg_fill,
            weak_bg_fill,
            bg_stroke,
            corner_radius: _,
            fg_stroke,
            expansion: _,
        } = w;
        out.push((format!("{state}.bg_fill"), *bg_fill));
        out.push((format!("{state}.weak_bg_fill"), *weak_bg_fill));
        out.push((format!("{state}.bg_stroke"), stroke(bg_stroke)));
        out.push((format!("{state}.fg_stroke"), stroke(fg_stroke)));
    }
    for (name, c) in [
        ("override_text_color", override_text_color),
        ("text_edit_bg_color", text_edit_bg_color),
        ("weak_text_color", weak_text_color),
        ("code.text_color", code_text_color),
        ("grid.stripe_fill", grid_stripe_fill),
        ("table.stripe_fill", table_stripe_fill),
        ("table.hovered_row_fill", table_hovered_row_fill),
        ("table.selected_row_fill", table_selected_row_fill),
    ] {
        if let Some(c) = c {
            out.push((name.to_string(), *c));
        }
    }
    if let Some(s) = table_resize_stroke {
        out.push(("table.resize_stroke".to_string(), stroke(s)));
    }
    out
}

/// No colour the app installs is one nobody chose: every slot is a token of the theme, a
/// status colour (`crate::status`) or transparent. This is what retires egui's own orange and
/// pure red, and it keeps a future slot from arriving with an egui default.
#[test]
fn every_colour_slot_is_a_token() {
    for id in ThemePaletteId::ALL {
        let t = ThemePalette::of(id);
        let allowed = [
            t.background,
            t.gradient_top,
            t.surface,
            t.card,
            t.hover,
            t.border,
            t.text,
            t.text_ui,
            t.text_secondary,
            t.text_tertiary,
            t.analysis_line,
            t.accent,
            crate::status::OK,
            crate::status::WARNING,
            crate::status::ERROR,
            crate::status::MUTED,
            crate::status::INFO,
            Color32::TRANSPARENT,
        ];
        let a = ThemeAppearance { theme: id, ..ThemeAppearance::default() };
        for (slot, c) in colour_slots(&visuals(&a)) {
            assert!(allowed.contains(&c), "{id:?}: `{slot}` is {c:?}, which is not a token");
        }
    }
}

/// The default appearance IS today's look: every value `install_visuals` set before this PR.
#[test]
fn the_default_visuals_are_todays() {
    let v = visuals(&ThemeAppearance::default());
    assert!(v.dark_mode);
    assert_eq!(v.panel_fill, graphite().background);
    assert_eq!(v.window_fill, graphite().background);
    assert_eq!(v.extreme_bg_color, graphite().background);
    assert_eq!(v.faint_bg_color, graphite().surface);
    assert_eq!(v.window_stroke, Stroke::new(stroke::HAIRLINE, graphite().border));
    assert_eq!(v.window_corner_radius, CornerRadius::same(4));
    assert_eq!(v.menu_corner_radius, CornerRadius::same(4));
    assert_eq!(v.selection.bg_fill, graphite().hover);
    assert_eq!(v.selection.stroke, Stroke::new(stroke::HAIRLINE, graphite().text_ui));
    assert_eq!(v.window_shadow, egui::epaint::Shadow::NONE);
    assert_eq!(v.popup_shadow, egui::epaint::Shadow::NONE);
    for w in [&v.widgets.noninteractive, &v.widgets.inactive] {
        assert_eq!((w.bg_fill, w.weak_bg_fill), (graphite().surface, graphite().surface));
        assert_eq!(w.fg_stroke, Stroke::new(stroke::HAIRLINE, graphite().text_secondary));
    }
    for w in [&v.widgets.hovered, &v.widgets.active, &v.widgets.open] {
        assert_eq!((w.bg_fill, w.weak_bg_fill), (graphite().hover, graphite().hover));
        assert_eq!(w.fg_stroke, Stroke::new(stroke::HAIRLINE, graphite().text_ui));
    }
    for w in [
        &v.widgets.noninteractive,
        &v.widgets.inactive,
        &v.widgets.hovered,
        &v.widgets.active,
        &v.widgets.open,
    ] {
        assert_eq!(w.corner_radius, CornerRadius::same(4));
        assert_eq!(w.bg_stroke, Stroke::new(stroke::HAIRLINE, graphite().border));
    }
}

#[test]
fn warn_and_error_are_the_status_colours() {
    let v = visuals(&ThemeAppearance::default());
    assert_eq!(v.warn_fg_color, crate::status::WARNING);
    assert_eq!(v.error_fg_color, crate::status::ERROR);
}

/// Warning and error colour TEXT, so they need the 4.5:1 text floor on every theme — not only on
/// the one theme anybody looked at.
#[test]
fn warn_and_error_text_read_on_every_theme() {
    for id in ThemePaletteId::ALL {
        let v = visuals(&ThemeAppearance { theme: id, ..ThemeAppearance::default() });
        let bg = ThemePalette::of(id).background;
        assert!(contrast_ratio(v.warn_fg_color, bg) >= 4.5, "{id:?} warning text");
        assert!(contrast_ratio(v.error_fg_color, bg) >= 4.5, "{id:?} error text");
    }
}

/// `visuals` as it was written before its colours moved into the `visuals` rows of
/// `ui-theme.toml`: every slot assigned from a theme field or a status constant, by name. It is
/// the expected value of the pin below — the rows, read through the new code, must give exactly
/// this on every theme — so it is what to update the day a row is changed on purpose.
fn visuals_before_the_rows(a: &ThemeAppearance) -> Visuals {
    let t = ThemePalette::of(a.theme);
    let cr = CornerRadius::same(RADIUS);

    let mut v = Visuals::dark();
    v.panel_fill = t.background;
    v.window_fill = t.background;
    v.extreme_bg_color = t.background;
    v.faint_bg_color = t.surface;
    v.code.bg_color = t.surface;
    v.window_stroke = Stroke::new(stroke::HAIRLINE, t.border);
    v.window_corner_radius = cr;
    v.menu_corner_radius = cr;
    v.selection.bg_fill = t.hover;
    v.selection.stroke = Stroke::new(stroke::HAIRLINE, t.text_ui);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.hyperlink_color = crate::status::INFO;
    v.warn_fg_color = crate::status::WARNING;
    v.error_fg_color = crate::status::ERROR;
    v.text_cursor.stroke.color = t.text_ui;
    v.ime_composition.active_underline_stroke.color = t.text_ui;
    v.ime_composition.inactive_underline_stroke.color = t.text_tertiary;

    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = cr;
        w.bg_stroke = Stroke::new(stroke::HAIRLINE, t.border);
    }
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive] {
        w.bg_fill = t.surface;
        w.weak_bg_fill = t.surface;
        w.fg_stroke = Stroke::new(stroke::HAIRLINE, t.text_secondary);
    }
    for w in [&mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_fill = t.hover;
        w.weak_bg_fill = t.hover;
        w.fg_stroke = Stroke::new(stroke::HAIRLINE, t.text_ui);
    }
    v
}

/// THE MIGRATION PIN: the installed look is byte-identical to what the function assigned before
/// its colours became rows — every colour, every stroke width, both radii, both shadows — on
/// every theme (and under every market set, which no slot reads). Changing a row changes this
/// test; it names the slot.
#[test]
fn the_visuals_are_the_assignments_they_were_before_the_rows() {
    for id in ThemePaletteId::ALL {
        for market in ThemeMarketColorsId::ALL {
            let a = ThemeAppearance { theme: id, market, ..ThemeAppearance::default() };
            let (now, was) = (visuals(&a), visuals_before_the_rows(&a));
            assert_eq!(colour_slots(&now), colour_slots(&was), "{id:?} {market:?}: a colour");
            assert_eq!(now, was, "{id:?} {market:?}");
        }
    }
}

/// Every colour slot a `visuals` row fills, with the key of that row: `(row key, the slot's
/// colour)`, in the order the rows are listed.
fn by_row(v: &Visuals) -> [(&'static str, Color32); 34] {
    let w = &v.widgets;
    [
        ("PANEL_FILL", v.panel_fill),
        ("WINDOW_FILL", v.window_fill),
        ("EXTREME_BG_COLOR", v.extreme_bg_color),
        ("FAINT_BG_COLOR", v.faint_bg_color),
        ("CODE_BG_COLOR", v.code.bg_color),
        ("WINDOW_STROKE", v.window_stroke.color),
        ("SELECTION_BG_FILL", v.selection.bg_fill),
        ("SELECTION_STROKE", v.selection.stroke.color),
        ("HYPERLINK_COLOR", v.hyperlink_color),
        ("WARN_FG_COLOR", v.warn_fg_color),
        ("ERROR_FG_COLOR", v.error_fg_color),
        ("TEXT_CURSOR_STROKE", v.text_cursor.stroke.color),
        (
            "IME_COMPOSITION_ACTIVE_UNDERLINE_STROKE",
            v.ime_composition.active_underline_stroke.color,
        ),
        (
            "IME_COMPOSITION_INACTIVE_UNDERLINE_STROKE",
            v.ime_composition.inactive_underline_stroke.color,
        ),
        ("NONINTERACTIVE_BG_FILL", w.noninteractive.bg_fill),
        ("NONINTERACTIVE_WEAK_BG_FILL", w.noninteractive.weak_bg_fill),
        ("NONINTERACTIVE_BG_STROKE", w.noninteractive.bg_stroke.color),
        ("NONINTERACTIVE_FG_STROKE", w.noninteractive.fg_stroke.color),
        ("INACTIVE_BG_FILL", w.inactive.bg_fill),
        ("INACTIVE_WEAK_BG_FILL", w.inactive.weak_bg_fill),
        ("INACTIVE_BG_STROKE", w.inactive.bg_stroke.color),
        ("INACTIVE_FG_STROKE", w.inactive.fg_stroke.color),
        ("HOVERED_BG_FILL", w.hovered.bg_fill),
        ("HOVERED_WEAK_BG_FILL", w.hovered.weak_bg_fill),
        ("HOVERED_BG_STROKE", w.hovered.bg_stroke.color),
        ("HOVERED_FG_STROKE", w.hovered.fg_stroke.color),
        ("ACTIVE_BG_FILL", w.active.bg_fill),
        ("ACTIVE_WEAK_BG_FILL", w.active.weak_bg_fill),
        ("ACTIVE_BG_STROKE", w.active.bg_stroke.color),
        ("ACTIVE_FG_STROKE", w.active.fg_stroke.color),
        ("OPEN_BG_FILL", w.open.bg_fill),
        ("OPEN_WEAK_BG_FILL", w.open.weak_bg_fill),
        ("OPEN_BG_STROKE", w.open.bg_stroke.color),
        ("OPEN_FG_STROKE", w.open.fg_stroke.color),
    ]
}

/// The colour slots no `visuals` row fills: the two shadows `visuals` turns off, and egui 0.38's
/// code stroke and table colours, which egui leaves off and nothing here draws (no code stroke,
/// no `egui_extras::Table`).
const ROWLESS_SLOTS: [&str; 8] = [
    "window_shadow",
    "popup_shadow",
    "code.stroke",
    "table.header_fill",
    "table.outer_stroke",
    "table.header_stroke",
    "table.row_stroke",
    "table.column_stroke",
];

/// A slot has its own row and a row its own slot, and each slot is exactly its row's role under
/// the appearance. Only [`ROWLESS_SLOTS`] are colour slots with no row, each of them off
/// (transparent), and `colour_slots` (exhaustive over `Visuals`) is what counts them. A row
/// carries `colour` alone.
#[test]
fn every_slot_has_its_own_visuals_row_and_every_row_its_slot() {
    let rows: Vec<&str> = maps::visuals::ALL.iter().map(|r| r.key).collect();
    for id in ThemePaletteId::ALL {
        let a = ThemeAppearance { theme: id, ..ThemeAppearance::default() };
        let (t, v) = (ThemeTokens::from_appearance(&a), visuals(&a));
        let slots = by_row(&v);
        let keys: Vec<&str> = slots.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, rows, "{id:?}: a slot without a row, or a row without a slot");
        let all = colour_slots(&v);
        assert_eq!(
            all.len(),
            slots.len() + ROWLESS_SLOTS.len(),
            "{id:?}: a colour slot with no row"
        );
        for name in ROWLESS_SLOTS {
            let colour = all.iter().find(|(n, _)| n == name).map(|(_, c)| *c);
            assert_eq!(colour, Some(Color32::TRANSPARENT), "{id:?}: `{name}` is not off");
        }
        for ((key, value), row) in slots.into_iter().zip(maps::visuals::ALL) {
            assert_eq!(value, row.colour.resolve(&t), "{id:?} {key}");
            assert_eq!(
                (row.fill, row.stroke, row.text),
                (ThemeColourRole::None, ThemeColourRole::None, ThemeColourRole::None),
                "{id:?} {key}: the visuals map uses `colour` alone"
            );
        }
    }
}

/// If Normal moved these by a pixel, every screen in the app would shift.
#[test]
fn normal_density_installs_todays_spacing() {
    let context = egui::Context::default();
    install(&context, &ThemeAppearance::default());
    let s = context.global_style();
    assert_eq!(s.spacing.button_padding, egui::vec2(8.0, 4.0));
    assert_eq!(s.spacing.item_spacing, egui::vec2(6.0, 4.0));
    assert_eq!(s.spacing.menu_margin, Margin::same(4));
    assert_eq!(s.spacing.window_margin, Margin::same(0));
}

/// The look must not depend on the OS theme. egui keeps one style for dark mode and one for
/// light, and by default follows the system's setting from the first frame on. A look written
/// into the dark style alone would vanish on a machine in light mode: egui's own light style,
/// every default this module exists to replace, takes over. The design system has no light
/// theme (spec §10), so the app stays dark whatever the OS says.
#[test]
fn a_light_mode_system_does_not_bring_egui_defaults_back() {
    let context = egui::Context::default();
    install(&context, &ThemeAppearance::default());
    let input = egui::RawInput { system_theme: Some(egui::Theme::Light), ..Default::default() };
    context.run_ui(input, |_| {}).drop_without_applying_deltas();
    let v = &context.global_style().visuals;
    assert!(v.dark_mode, "a light-mode OS switched the app to egui's light style");
    assert_eq!(v.panel_fill, graphite().background);
    assert_eq!(v.warn_fg_color, crate::status::WARNING);
}

/// The five egui text styles' sizes, in `Small, Body, Monospace, Button, Heading` order.
fn style_px(context: &egui::Context) -> Vec<f32> {
    let s = context.global_style();
    [
        egui::TextStyle::Small,
        egui::TextStyle::Body,
        egui::TextStyle::Monospace,
        egui::TextStyle::Button,
        egui::TextStyle::Heading,
    ]
    .iter()
    .map(|t| s.text_styles[t].size)
    .collect()
}

/// Standard, the default: Caption 11, Body 12 (words and mono), Strong 13, Heading 19 (spec §3.3).
#[test]
fn the_standard_text_styles_are_the_role_sizes() {
    let context = egui::Context::default();
    install(&context, &ThemeAppearance::default());
    assert_eq!(style_px(&context), [11.0, 12.0, 12.0, 13.0, 19.0]);
    let mono = &context.global_style().text_styles[&egui::TextStyle::Monospace];
    assert_eq!(mono.family, egui::FontFamily::Monospace);
}

/// Each text size moves every style to its own scale: the three tables, spelled out.
#[test]
fn each_text_size_moves_every_style_to_its_scale() {
    for (size, want) in [
        (ThemeTextSize::Small, [10.0, 11.0, 11.0, 12.0, 18.0]),
        (ThemeTextSize::Standard, [11.0, 12.0, 12.0, 13.0, 19.0]),
        (ThemeTextSize::Large, [13.0, 14.0, 14.0, 15.0, 22.0]),
    ] {
        let context = egui::Context::default();
        install(&context, &ThemeAppearance { text_size: size, ..ThemeAppearance::default() });
        assert_eq!(style_px(&context), want, "{size:?}");
    }
}

/// `install_type` records the size it installs, so the kit's role sizes (`ThemeTokens::of`) and egui's
/// text styles cannot disagree in a harness that installed only the type.
#[test]
fn install_type_records_the_size_for_the_tokens() {
    for size in ThemeTextSize::ALL {
        let context = egui::Context::default();
        install_type(&context, size);
        assert_eq!(current(&context).text_size, size, "{size:?}");
        assert_eq!(
            crate::components::ThemeTokens::of(&context)
                .font(crate::type_scale::ThemeTextRole::Body)
                .size,
            size.px(crate::type_scale::ThemeTextRole::Body),
            "{size:?}"
        );
    }
}

/// A harness gets the app's whole type from one call: the bundled faces AND the role sizes.
#[test]
fn install_type_sets_the_faces_and_the_role_sizes() {
    let context = egui::Context::default();
    install_type(&context, ThemeTextSize::Small);
    assert_eq!(style_px(&context), [10.0, 11.0, 11.0, 12.0, 18.0]);
    assert_mono_semibold_draws(&context);
}

/// After one frame `mono-semibold` (a face ONLY the bundled set has) lays out a `W` of real width.
fn assert_mono_semibold_draws(context: &egui::Context) {
    context.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    let family = egui::FontFamily::Name(crate::fonts::MONO_SEMIBOLD.into());
    let w = context.fonts_mut(|f| f.glyph_width(&egui::FontId::new(12.0, family), 'W'));
    assert!(w > 0.0);
}

/// `install` hands egui the bundled fonts. `mono-semibold` exists ONLY in the bundled set, so
/// after one frame it draws — and before `install` sets the fonts, epaint panics on it
/// ("not bound to any fonts"), which is this test's red.
#[test]
fn install_sets_the_bundled_fonts() {
    let context = egui::Context::default();
    install(&context, &ThemeAppearance::default());
    assert_mono_semibold_draws(&context);
}

#[test]
fn compact_density_tightens_padding_and_gap() {
    let context = egui::Context::default();
    install(
        &context,
        &ThemeAppearance { density: ThemeDensity::Compact, ..ThemeAppearance::default() },
    );
    let s = context.global_style();
    assert_eq!(s.spacing.button_padding, egui::vec2(6.0, 4.0));
    assert_eq!(s.spacing.item_spacing, egui::vec2(4.0, 4.0));
}

#[test]
fn the_default_appearance_is_the_ruled_one() {
    let a = ThemeAppearance::default();
    assert_eq!(a.theme, ThemePaletteId::Graphite);
    assert_eq!(a.market, ThemeMarketColorsId::Classic);
    assert!(!a.header_gradient);
    assert_eq!(a.density, ThemeDensity::Normal);
    assert_eq!(a.text_size, ThemeTextSize::Standard);
}

/// Every value a change switches, on a context that is already running.
#[test]
fn apply_changes_the_look_of_a_running_context() {
    let context = egui::Context::default();
    install(&context, &ThemeAppearance::default());
    let a = ThemeAppearance {
        theme: ThemePaletteId::Midnight,
        density: ThemeDensity::Comfortable,
        text_size: ThemeTextSize::Large,
        ..ThemeAppearance::default()
    };
    apply(&context, &a);
    let s = context.global_style();
    assert_eq!(s.visuals.panel_fill, ThemePalette::of(ThemePaletteId::Midnight).background);
    assert_eq!(s.spacing.button_padding, egui::vec2(10.0, 4.0));
    assert_eq!(s.spacing.item_spacing, egui::vec2(8.0, 4.0));
    assert_eq!(style_px(&context), [13.0, 14.0, 14.0, 15.0, 22.0]);
}

/// `apply` is the per-change path and never hands egui fonts: `set_fonts` compares the whole
/// set on every call. A context never given fonts runs egui's own set, which has no
/// `mono-semibold` family, so after `apply` and a frame that family must still be unbound.
#[test]
fn apply_leaves_the_fonts_alone() {
    let context = egui::Context::default();
    let a = ThemeAppearance {
        theme: ThemePaletteId::Dusk,
        text_size: ThemeTextSize::Large,
        ..ThemeAppearance::default()
    };
    apply(&context, &a);
    context.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    let bundled = egui::FontFamily::Name(crate::fonts::MONO_SEMIBOLD.into());
    assert!(!context.fonts(|f| f.families()).contains(&bundled), "apply installed the fonts");
}

/// Painters read the appearance back: the market set and the header gradient are not in
/// egui's style.
#[test]
fn apply_keeps_the_appearance_for_painters() {
    let context = egui::Context::default();
    assert_eq!(current(&context), ThemeAppearance::default(), "nothing applied: today's look");
    let a = ThemeAppearance {
        theme: ThemePaletteId::Carbon,
        market: ThemeMarketColorsId::ColourBlind,
        header_gradient: true,
        density: ThemeDensity::Compact,
        text_size: ThemeTextSize::Large,
    };
    apply(&context, &a);
    assert_eq!(current(&context), a);
}

/// A change usually lands at the end of the frame that took the click; an idle, reactive app
/// would keep the old look until the next input unless `apply` asks for a repaint. egui's
/// style and data setters ask for none of their own, so this fails without the request.
///
/// ⚠ A NEW context is not idle: egui schedules its own first frames (`ViewportRepaintInfo`'s
/// default carries one outstanding repaint), so `has_requested_repaint` answers `true` before
/// anything asked. The context is run empty until it settles, which is what makes the request
/// seen afterwards `apply`'s own.
#[test]
fn apply_asks_for_a_repaint() {
    let context = egui::Context::default();
    for _ in 0..5 {
        if !context.has_requested_repaint() {
            break;
        }
        context.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    }
    assert!(!context.has_requested_repaint(), "precondition: a settled context asks for nothing");
    apply(&context, &ThemeAppearance::default());
    assert!(context.has_requested_repaint());
}
