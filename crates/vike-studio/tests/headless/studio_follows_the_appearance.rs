//! The Studio follows the installed appearance (design system spec §2, §3.1–§3.3): the theme's
//! accent marks its shapes, the market-colour set paints its money, and none of the colours the
//! Studio used to keep for itself (`crates/vike-studio/src/theme.rs`, which this migration deletes)
//! is painted any more — the violet survives only as Dusk's own accent.
//!
//! The last frame is TESSELLATED and its vertex colours read. A vertex carries exactly the colour
//! its shape was painted in — a glyph's vertices carry its text colour — so "is this colour in the
//! set" means "did anything paint it". The frame schedule and viewport are
//! `crates/vike-studio/tests/headless/tessellation_goldens.rs`'s; the appearance is the app's WHOLE
//! appearance (`vike_ui_theme::appearance::install`), not only its type, because the colours are
//! the point.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::common::{RefusingCatalogStore, empty_store, page_state, seeded_store, state};
use egui::epaint::{ClippedShape, Primitive};
use vike_data::HistoryStore;
use vike_studio::{
    StudioChatApiKeys, StudioHomeFacts, StudioHomePane, StudioHomeServer, StudioPage,
    StudioRunsFace, StudioRunsFacts, StudioRunsPane, StudioSavedPane, StudioStrategySource,
    StudioTab, saved_compare_rows,
};
use vike_ui_theme::appearance::{self, ThemeAppearance};
use vike_ui_theme::market::{ThemeMarketColors, ThemeMarketColorsId};
use vike_ui_theme::theme::{ThemePalette, ThemePaletteId};
use vike_ui_theme::type_scale::ThemeTextSize;

/// The Studio's own accent. It is Dusk's accent too, which is the one theme allowed to paint it.
const VIOLET: [u8; 4] = [170, 130, 250, 255];

/// Colours the Studio painted for itself before this migration, as the committed goldens record
/// them (premultiplied RGBA). None of them may come back.
const RETIRED: [[u8; 4]; 8] = [
    VIOLET,
    [78, 201, 78, 255],       // its ok
    [224, 168, 48, 255],      // its warn
    [217, 78, 78, 255],       // its error
    [0x1f, 0x17, 0x2d, 0x2e], // the rail's selected fill: the violet at 0.18
    [0x4d, 0x3b, 0x71, 0x73], // the empty-state art: the violet at 0.45
    [0x0c, 0x1e, 0x0c, 0x26], // the compile chip's tint: its ok at 0.15
    [0x5a, 0x44, 0x9e, 255],  // its primary fill
];

/// Three frames of `draw` with `a` installed, on the goldens' viewport and clock. Returns the
/// context (the font atlas lives there) and the last frame's shapes and scale.
fn last_frame(
    a: ThemeAppearance,
    mut draw: impl FnMut(&mut egui::Ui),
) -> (egui::Context, Vec<ClippedShape>, f32) {
    let context = egui::Context::default();
    appearance::install(&context, &a);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 960.0));
    let mut last = (Vec::new(), 1.0);
    for f in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(f as f64 / 60.0),
            ..Default::default()
        };
        let mut out = context.run_ui(raw, |ui| draw(ui));
        // egui 0.36 panics on dropping texture deltas nobody applied.
        out.textures_delta.clear();
        last = (std::mem::take(&mut out.shapes), out.pixels_per_point);
    }
    (context, last.0, last.1)
}

/// Every colour a vertex of the last frame carries.
fn colours_of(a: ThemeAppearance, draw: impl FnMut(&mut egui::Ui)) -> BTreeSet<[u8; 4]> {
    let (context, shapes, ppp) = last_frame(a, draw);
    context
        .tessellate(shapes, ppp)
        .iter()
        .filter_map(|p| match &p.primitive {
            Primitive::Mesh(m) => Some(m),
            _ => None,
        })
        .flat_map(|m| m.vertices.iter().map(|v| v.color.to_array()))
        .collect()
}

/// The goldens' `sweep_seeded_store` (a store with data: the getting-started panel, `Run` armed)
/// or `sweep_refused_scan` (the refusal in the central panel), painted under `a`.
fn shell_colours(refused: bool, a: ThemeAppearance) -> BTreeSet<[u8; 4]> {
    let (dir, store): (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) = if refused {
        (tempfile::tempdir().expect("temp dir"), Arc::new(RefusingCatalogStore))
    } else {
        seeded_store()
    };
    let mut st = state(&store, &dir, StudioTab::Sweep, StudioChatApiKeys::default());
    colours_of(a, |ui| st.ui(ui))
}

#[test]
fn the_shell_paints_each_themes_accent_and_none_of_the_studios_own_colours() {
    for refused in [false, true] {
        let pose = if refused { "refused" } else { "seeded" };
        for id in ThemePaletteId::ALL {
            let c =
                shell_colours(refused, ThemeAppearance { theme: id, ..ThemeAppearance::default() });
            assert!(c.len() > 20, "{pose} {id:?}: only {} colours — nothing was painted", c.len());
            let accent = ThemePalette::of(id).accent.to_array();
            assert!(c.contains(&accent), "{pose} {id:?}: no shape carries the theme's accent");
            for r in RETIRED {
                let dusks_own = id == ThemePaletteId::Dusk && r == VIOLET;
                assert!(
                    dusks_own || !c.contains(&r),
                    "{pose} {id:?}: the Studio still paints {r:?}"
                );
            }
        }
    }
}

/// The pages shell on Home follows the theme as the classic shell does: the menu's selected row carries the
/// accent, and none of the Studio's own old colours is painted.
#[test]
fn the_pages_shell_paints_each_themes_accent_and_none_of_the_studios_own_colours() {
    for id in ThemePaletteId::ALL {
        let (dir, store) = empty_store();
        let mut st = page_state(&store, &dir, StudioPage::Home, StudioChatApiKeys::default());
        let a = ThemeAppearance { theme: id, ..ThemeAppearance::default() };
        let c = colours_of(a, |ui| st.ui(ui));
        let palette = ThemePalette::of(id);
        assert!(c.contains(&palette.accent.to_array()), "{id:?}: the menu's accent edge");
        assert!(c.contains(&palette.surface.to_array()), "{id:?}: a card is the surface fill");
        for r in RETIRED {
            let dusks_own = id == ThemePaletteId::Dusk && r == VIOLET;
            assert!(dusks_own || !c.contains(&r), "{id:?}: the pages shell paints {r:?}");
        }
    }
}

/// Home over two finished runs, one that gained and one that lost.
fn home_pane() -> StudioHomePane {
    let run = |id: &str, total_return: f64| {
        serde_json::json!({
            "run_id": id, "kind": 1, "state": "Finished", "has_report": true,
            "started_ms": 1_767_225_600_000_i64, "strategy_file": "trend/momentum.rs",
            "figures": { "total_return": total_return, "n_trades": 3 },
        })
    };
    let runs = serde_json::json!({
        "root": "runs.db", "total": 2, "page": 0, "page_size": 50,
        "runs": [run("winner", 0.1), run("loser", -0.1)],
    });
    StudioHomePane {
        runs: Some(Ok(serde_json::from_value(runs).expect("a runs list"))),
        tariff: None,
        ask: String::new(),
    }
}

/// A run's return on Home is money: the market colour set's up and down text, never a colour of its own.
#[test]
fn homes_returns_follow_the_market_colour_set() {
    let facts = StudioHomeFacts {
        server: StudioHomeServer::Connected,
        runs_refused: None,
        strategies: Some(1),
        open_file: "",
        new_blocked: None,
        examples: &[],
    };
    for m in ThemeMarketColorsId::ALL {
        let want = ThemeMarketColors::of(m);
        let mut pane = home_pane();
        let c = colours_of(ThemeAppearance { market: m, ..ThemeAppearance::default() }, |ui| {
            pane.ui(ui, facts);
        });
        assert!(c.contains(&want.up_text.to_array()), "{m:?}: a gain is not the up text");
        assert!(c.contains(&want.down_text.to_array()), "{m:?}: a loss is not the down text");
        for r in [RETIRED[1], RETIRED[3]] {
            assert!(!c.contains(&r), "{m:?}: money is still the Studio's own {r:?}");
        }
    }
}

/// A run's return on the Backtests list is money too: the market colour set's up and down text.
#[test]
fn the_runs_lists_returns_follow_the_market_colour_set() {
    let home = home_pane();
    for m in ThemeMarketColorsId::ALL {
        let want = ThemeMarketColors::of(m);
        let mut pane = StudioRunsPane::default();
        let c = colours_of(ThemeAppearance { market: m, ..ThemeAppearance::default() }, |ui| {
            let facts = StudioRunsFacts {
                server: StudioHomeServer::Connected,
                runs: home.runs.as_ref(),
                refused: None,
                all_asked: false,
            };
            pane.ui(ui, StudioRunsFace::Backtests, facts);
        });
        assert!(c.contains(&want.up_text.to_array()), "{m:?}: a gain is not the up text");
        assert!(c.contains(&want.down_text.to_array()), "{m:?}: a loss is not the down text");
    }
}

/// **DEMO on the Agents page is the info blue, never a market colour.** The chip is painted in the status
/// blue under every market colour set, and the page paints the same colours under each of them: nothing on
/// it follows the set, so no tier can be wearing a gain's or a loss's colour.
#[test]
fn the_agents_pages_demo_chip_is_the_info_blue_under_every_market_colour_set() {
    let colours = |m: ThemeMarketColorsId| {
        colours_of(ThemeAppearance { market: m, ..ThemeAppearance::default() }, |ui| {
            vike_studio::agents_page_ui(ui);
        })
    };
    let first = colours(ThemeMarketColorsId::ALL[0]);
    assert!(first.len() > 5, "only {} colours: the page was not painted", first.len());
    for m in ThemeMarketColorsId::ALL {
        let c = colours(m);
        assert!(
            c.contains(&vike_ui_theme::status::INFO.to_array()),
            "{m:?}: DEMO is not the info blue"
        );
        assert_eq!(c, first, "{m:?}: something on the Agents page follows the market colour set");
    }
}

/// Two compare rows, one up and one down (its fall is a drawdown), so every money colour has
/// something to paint — built the way the pane builds them, from two runs' summaries (what the
/// backtesthub answers a Compare-all row since decision 0078's amendment of 2026-11-18).
fn compare_pane() -> StudioSavedPane {
    let run = |equity_curve: Vec<f64>| {
        let whole = vike_analytics::TradingRecord {
            final_equity: equity_curve[equity_curve.len() - 1],
            equity_curve,
            n_trades: 3,
            ..Default::default()
        };
        let wire = vike_backtesthub_client::wire_record::to_wire_record(whole);
        let words = |note: &vike_errors::KeptError| {
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code()))
        };
        let summary = vike_backtesthub_client::summary::summarize(wire, 252.0, &words).0;
        Ok::<_, String>(summary.to_wire())
    };
    let results = [
        ("winner".to_string(), run(vec![100.0, 104.0, 110.0])),
        ("loser".to_string(), run(vec![100.0, 97.0, 90.0])),
    ];
    StudioSavedPane {
        compare_rows: Some(saved_compare_rows(&results, |_| StudioStrategySource::Rhai)),
        ..StudioSavedPane::default()
    }
}

#[test]
fn money_follows_the_market_colour_set() {
    for m in ThemeMarketColorsId::ALL {
        let want = ThemeMarketColors::of(m);
        let mut pane = compare_pane();
        let c = colours_of(ThemeAppearance { market: m, ..ThemeAppearance::default() }, |ui| {
            pane.ui(ui, vike_errors::HubKey::LOCAL, None);
        });
        for (what, colour) in [
            ("a positive Sharpe", want.up_text),
            ("a negative Sharpe and a drawdown", want.down_text),
            ("a rising sparkline", want.up),
            ("a falling sparkline", want.down),
        ] {
            assert!(c.contains(&colour.to_array()), "{m:?}: {what} is not painted {colour:?}");
        }
        for r in [RETIRED[1], RETIRED[3]] {
            assert!(!c.contains(&r), "{m:?}: money is still the Studio's own {r:?}");
        }
    }
}

/// Every text shape of the last frame of `draw` under `a`, with the size its first section is
/// laid out at.
fn text_sizes(a: ThemeAppearance, draw: impl FnMut(&mut egui::Ui)) -> Vec<(String, f32)> {
    let (_context, shapes, _ppp) = last_frame(a, draw);
    vike_ui_theme::painted::flatten(shapes)
        .into_iter()
        .filter_map(|s| match s {
            egui::Shape::Text(t) => {
                let size = t.galley.job.sections.first()?.format.font_id.size;
                Some((t.galley.text().to_string(), size))
            }
            _ => None,
        })
        .collect()
}

/// Text follows the text-size setting (spec §3.3, §5) — headings and a caption on the Sweep pose:
/// the toolbar's "Studio" and the Sweep pane's own title are Titles, the Sweep pane's "Template"
/// is Body. Each must be painted exactly once, at its role's size on each scale.
#[test]
fn text_follows_the_text_size_setting() {
    for (text, small, standard, large) in [
        ("Studio", 14.0, 15.0, 17.0),
        ("Template", 11.0, 12.0, 14.0),
        ("Param scan & Validate", 14.0, 15.0, 17.0),
    ] {
        for (size, want) in [
            (ThemeTextSize::Small, small),
            (ThemeTextSize::Standard, standard),
            (ThemeTextSize::Large, large),
        ] {
            let (dir, store) = seeded_store();
            let mut st = state(&store, &dir, StudioTab::Sweep, StudioChatApiKeys::default());
            let a = ThemeAppearance { text_size: size, ..ThemeAppearance::default() };
            let got: Vec<f32> = text_sizes(a, |ui| st.ui(ui))
                .into_iter()
                .filter(|(t, _)| t == text)
                .map(|(_, px)| px)
                .collect();
            assert_eq!(got, [want], "{text:?} at {size:?}");
        }
    }
}
