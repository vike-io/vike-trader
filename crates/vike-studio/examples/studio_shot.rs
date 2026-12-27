//! Headless Studio → PNG capture harness — the vike-studio twin of vike-chart's
//! `examples/export_png.rs`, and a lighter alternative to the `VIKE_SHOT` flow (which needs a full
//! `vike-desktop` build: eframe + winit — and every bridge crate too, until the desktop's `fat`
//! build was deleted on 2026-09-09).
//!
//! Renders the REAL `StudioState::ui` off-screen — no window, no eframe — into `studio-<tab>.png`:
//!
//!   1. seed a temp `HistoryStoreDataFusion` with a bar series AND a tick series so the picker has both
//!      row families, build a `StudioState` over it, and drive `ui()` through
//!      `egui::Context::run_ui` for a few frames (egui needs a second frame for combo/panel layout
//!      to settle);
//!   2. `context.tessellate(...)` → `Vec<ClippedPrimitive>`;
//!   3. paint those with the SAME production renderer eframe uses — `egui_wgpu::Renderer` — into an
//!      off-screen `Rgba8UnormSrgb` texture on a headless wgpu device (WARP/DX12 on Windows);
//!   4. copy the texture back and save it as a PNG via `image`;
//!   5. gate the readback with the shared non-golden pixel-liveness floors
//!      (`vike_ui_theme::pixel_liveness`), so a run that saved a blank frame reddens the
//!      `png-export` lane instead of exiting 0.
//!
//! Everything here is dev-only (the `png-export` feature); the library stays GPU-free.
//!
//! ```sh
//! cargo run -p vike-studio --features png-export --example studio_shot            # every tab
//! cargo run -p vike-studio --features png-export --example studio_shot -- strategy
//! ```

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_backtesthub_client::proto::WireStrategyFile;
use vike_data::{HistoryStore, TimestampRange};
use vike_marketdata::{Bar, TickQuote, TickTrade};
use vike_model::params::ParamValue;
use vike_store::HistoryStoreDataFusion;
use vike_studio::{
    StudioAutorun, StudioChatApiKeys, StudioPage, StudioResultsTab, StudioSavedStrategy,
    StudioShell, StudioState, StudioStrategySource, StudioTab,
};
use vike_studio_core::{DataSlice, StrategySpec};

use vike_ui_theme::offscreen::{ThemeFrameCheckTextureDelta, rasterize};
use vike_utility::cli::Program;

// width*4 must be a 256-multiple to skip row padding on readback; 1600 is.
const PPP: f32 = 1.5;
const W_PX: u32 = 1600;
const H_PX: u32 = 1000;

/// A capture's size: the Data page is a column of four cards whose last is a table of many columns, so its
/// picture is wider and taller than the others' one screen (1920 * 4 is a 256-multiple too).
fn size_px(name: &str) -> [u32; 2] {
    if name == "data-page" { [1920, 1400] } else { [W_PX, H_PX] }
}

/// Liveness floors for the three Studio poses. The mechanism and the rebaseline-free argument
/// live in `vike_ui_theme::pixel_liveness`; the numbers are facts about THESE scenes, so they
/// live beside them, and every margin is chosen to hold on both rasterizers that run this harness
/// (lavapipe in CI, DX12/WARP or a real driver on the dev box).
///
/// - `min_distinct_colors: 64` — every pose carries the two-row toolbar, the expanded left
///   editor full of syntax-highlighted Rhai (the default template), the tool rail's icons and a
///   POSED tools pane (native strategy form / sweep grid / two saved entries), so a healthy
///   frame's anti-aliased text alone measures distinct colours in the hundreds-to-thousands on
///   either rasterizer; 64 keeps over an order of magnitude of margin while a collapsed frame
///   measures 1.
/// - `max_dominant_share: 0.98` — bounds the one-colour-ate-the-frame class without any claim
///   about layout: even in the worst legitimate case where every panel shares one background
///   fill, the editor's glyph coverage plus toolbar/rail/tools chrome keeps any single colour
///   around 90% of a healthy frame, against 100.00% for a dead one.
/// - `min_quadrant_distinct: None`, DELIBERATELY (the chart harness argues the opposite for its
///   scene): the central panel is a mostly-flat getting-started block by design — no run result
///   exists in a capture — panel fills may legitimately share one colour, and which side of a
///   quadrant boundary a panel seam lands on is a LAYOUT accident that a resize or a default
///   panel-width change would flip. A quadrant floor here would gate on that accident, i.e. a
///   false-fire generator rather than a liveness signal.
const LIVENESS: vike_ui_theme::pixel_liveness::ThemeFrameCheckLivenessSpec =
    vike_ui_theme::pixel_liveness::ThemeFrameCheckLivenessSpec {
        min_distinct_colors: 64,
        max_dominant_share: 0.98,
        min_quadrant_distinct: None,
    };

/// The command line, read by `clap` through `vike_utility::cli::Program` (decision 0155): the captures
/// to take, none meaning every one. A name that is no capture is skipped, and `main` refuses a line
/// that names none at all.
#[derive(clap::Parser, Debug, PartialEq, Eq)]
#[command(name = "studio_shot", about = "Headless Studio to PNG capture harness")]
struct Cli {
    /// A capture: strategy, sweep, saved, data, indicators, performance, validation, home, strategies,
    /// workspace-code, workspace-claude, workspace-progress, workspace-indicators, workspace-history,
    /// backtests, walk-forward, workspace-performance, library, indicators-page, data-page, research-page
    /// or agents (default: all).
    #[arg(value_name = "TAB")]
    tabs: Vec<String>,
}

/// One capture: its file name, the pose's name (what `new_with_qa` arms its workspace guard with), the
/// tool tab that name poses (`None`: the name is a PAGE of the pages shell), and — for the two RESULT
/// poses — the results tab the central panel shows over real hub runs (`hub_results`).
type Capture = (&'static str, &'static str, Option<StudioTab>, Option<StudioResultsTab>);

fn main() {
    let Cli { tabs: want } =
        Program::new("studio_shot", concat!("studio_shot ", env!("CARGO_PKG_VERSION"))).parse();
    let captures: Vec<Capture> = [
        ("strategy", "strategy", Some(StudioTab::Strategy), None),
        ("sweep", "sweep", Some(StudioTab::Sweep), None),
        ("saved", "saved", Some(StudioTab::Saved), None),
        // Added for the Data Manager migration's render check (GUI design system step 7): the
        // Data pane was a real, wired `StudioTab` variant (`from_qa_str` already mapped "data" to
        // it) that this harness had simply never listed as a nameable capture, so `studio-data.png`
        // could not be produced by either build. Posing it costs nothing the other three tabs did
        // not already pay.
        ("data", "data", Some(StudioTab::Data), None),
        // The Data pane's Import CSV form (decision 0272), open over a preview the datahub answered:
        // the file's header offered as the column choices and its first rows as read.
        ("data-import", "data", Some(StudioTab::Data), None),
        // The catalog work's four panes (the Studio audit's PR 2): the Indicators list with what a
        // script cannot call; the Performance tab beside the Saved pane's compare table; the
        // Validation tab beside the Sweep pane's walk-forward controls. The two result poses run
        // real backtests through an in-process backtesthub first — a capture of an empty panel
        // would show none of the tables they exist to show.
        ("indicators", "indicators", Some(StudioTab::Indicators), None),
        ("performance", "saved", Some(StudioTab::Saved), Some(StudioResultsTab::Performance)),
        ("validation", "sweep", Some(StudioTab::Sweep), Some(StudioResultsTab::Validation)),
        // The pages shell's Home (decision 0335) over a loopback hub that holds three runs, with a tariff
        // posed so the units block and tile show.
        ("home", "home", None, None),
        // The Research page over the same loopback hub: the server's studies and the runs it kept.
        ("research-page", "research-page", None, None),
        // The Agents page: words only, nothing is dialled.
        ("agents", "agents", None, None),
        // The Strategies page's list over the same hub (its runs give each file its last backtest), and
        // the strategy page of one of its files, on the Code tab.
        ("strategies", "strategies", None, None),
        ("workspace-code", vike_studio::QA_STRATEGY_PAGE, None, None),
        // The same page on its Claude tab, over a posed conversation: a proposed change and a proposed run
        // with its price (`StudioState::pose_claude_tab`).
        ("workspace-claude", vike_studio::QA_STRATEGY_PAGE, None, None),
        // The same page on its Progress, Indicators and History tabs: the hub's runs of the open file (a
        // backtest and a walk-forward), one indicator picked, and two posed saves.
        ("workspace-progress", vike_studio::QA_STRATEGY_PAGE, None, None),
        ("workspace-indicators", vike_studio::QA_STRATEGY_PAGE, None, None),
        ("workspace-history", vike_studio::QA_STRATEGY_PAGE, None, None),
        // The Backtests and Walk-forward lists over the same hub, and the strategy page on its
        // Performance tab over a run a keyed hub answered.
        ("backtests", "backtests", None, None),
        ("walk-forward", "walk-forward", None, None),
        ("workspace-performance", vike_studio::QA_STRATEGY_PERFORMANCE, None, None),
        // The Library over the same hub, which serves this checkout's library (one example has a run, the
        // others read "Not tested yet"), and the Indicators page with one indicator in its side panel.
        ("library", "library", None, None),
        ("indicators-page", "indicators-page", None, None),
        // The pages shell's Data page over the seeded store's own inventory, with a few more sources posed
        // into the answer so each of the three tables (venues, data providers, feeds) has rows.
        ("data-page", "data-page", None, None),
    ]
    .into_iter()
    .filter(|(n, ..)| want.is_empty() || want.iter().any(|w| w == n))
    .collect();
    assert!(
        !captures.is_empty(),
        "no known capture in {want:?} \
         (strategy|sweep|saved|data|data-import|indicators|performance|validation|home|strategies|\
         workspace-code|workspace-claude|workspace-progress|workspace-indicators|workspace-history|\
         backtests|walk-forward|workspace-performance|library|indicators-page|data-page|research-page|\
         agents)"
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(seeded_store(dir.path()));

    for (name, qa_tab, tab, results) in captures {
        // The pairing above is the compile-time half — it pins that each capture's pose still
        // refers to a live `StudioTab` variant. `render_frames` takes the NAME rather than the
        // variant because the name is what arms `new_with_qa`'s workspace guard; this asserts the
        // two halves still agree before a frame is painted.
        assert_eq!(StudioTab::from_qa_str(qa_tab), tab, "capture name/variant pairing drifted");
        assert!(
            tab.is_some()
                || StudioPage::from_qa_str(qa_tab).is_some()
                || qa_tab == vike_studio::QA_STRATEGY_PAGE
                || qa_tab == vike_studio::QA_STRATEGY_PERFORMANCE,
            "{qa_tab:?} poses neither a tab nor a built page"
        );
        let (context, tex_deltas, out) = render_frames(&store, dir.path(), name, qa_tab, results);
        let [w_px, h_px] = size_px(name);
        let image = rasterize(&context, tex_deltas, out, [w_px, h_px], PPP, "studio_shot");
        let path = format!("studio-{name}.png");
        image.save(&path).expect("write PNG");
        // Liveness AFTER the save, so a red run leaves its PNG on disk as the diagnostic; the
        // lane fails on the panic's exit code either way. Same treatment as `export_png.rs`.
        let report = vike_ui_theme::pixel_liveness::pixel_report(
            image.as_raw(),
            image.width(),
            image.height(),
        );
        println!("pixel liveness [{name}]: {report}");
        vike_ui_theme::pixel_liveness::assert_pixels_live(&report, &LIVENESS);
        println!("wrote {path} ({w_px}x{h_px})");
    }
}

/// The server file the strategy page's poses open.
const POSED_FILE: &str = "mean/reversion.rhai";

/// A store with BOTH families the picker now lists: 400 `binance/BTCUSDT 1m` bars (so the Rhai
/// default script and `buy_hold` both have something to trade) and a `polymarket/TKN` quote+trade
/// tick series (so the tick picker row is visible and pickable).
fn seeded_store(root: &std::path::Path) -> HistoryStoreDataFusion {
    let store = HistoryStoreDataFusion::open(root).expect("open hist store");
    let base: i64 = 1_767_225_600_000;
    let bars: Vec<Bar> = (0..400)
        .map(|i| {
            let t = i as f64;
            let close = 60_000.0 + 2.0 * t + 400.0 * (t / 14.3).sin();
            let open = 60_000.0 + 2.0 * (t - 1.0) + 400.0 * ((t - 1.0) / 14.3).sin();
            Bar {
                timestamp: base + 60_000 * i,
                open,
                high: open.max(close) + 25.0,
                low: open.min(close) - 25.0,
                close,
                volume: 10.0 + (t / 5.0).cos().abs() * 90.0,
                symbol: Some("BTCUSDT".into()),
            }
        })
        .collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .expect("append bars");

    let quotes: Vec<TickQuote> = (0..300)
        .map(|i| TickQuote {
            timestamp: base + 1_000 * i,
            local_timestamp: base + 1_000 * i,
            bid: 0.30 + (i % 11) as f64 * 0.001,
            ask: 0.31 + (i % 11) as f64 * 0.001,
            bid_size: 100.0,
            ask_size: 100.0,
            symbol: "TKN".into(),
        })
        .collect();
    let trades: Vec<TickTrade> = (0..300)
        .map(|i| TickTrade {
            timestamp: base + 1_000 * i,
            local_timestamp: base + 1_000 * i,
            price: 0.305 + (i % 11) as f64 * 0.001,
            size: 5.0,
            is_buyer_maker: i % 2 == 0,
            symbol: "TKN".into(),
        })
        .collect();
    store
        .append_quotes(SeriesOrigin::venue(Venue::Polymarket), "TKN", &quotes, None)
        .expect("append quotes");
    store
        .append_trades(SeriesOrigin::venue(Venue::Polymarket), "TKN", &trades, None)
        .expect("append trades");
    store
}

/// Build a `StudioState` posed for the tab named `qa_tab` and run a few `ui()` frames, keeping the
/// last frame's `FullOutput` plus every frame's texture deltas.
///
/// ⚠ The pose is set THROUGH `crates/vike-studio/src/studio/mod.rs`'s `new_with_qa`, never by assigning
/// `right_tab`/`tools_collapsed` afterwards, and that is a correctness rule rather than a style
/// one. `new_with_qa` derives `qa_workspace_readonly` from the tab argument alone
/// (`qa_tab.is_some()`), and that flag is the ONLY thing standing between a capture run and the
/// operator's real Studio workspace: `maybe_persist_workspace` runs at the end of every `ui()`
/// frame and writes the current pose to `<project>/settings/state` once it has drifted from what
/// was loaded (and held still for the save's quiet period). Posing by field assignment leaves the
/// flag FALSE, so the frames below would persist the FORCED tab and expanded state over the user's
/// own file — and `scripts/qa_shots.sh`
/// cannot prevent it from outside, because it isolates `VIKE_SETTINGS_DIR` while
/// `vike_paths::state_path::project_state_dir` resolves by walking up from the working directory
/// instead. Pass the name and let the constructor arm the guard.
fn render_frames(
    store: &Arc<HistoryStoreDataFusion>,
    state_dir: &std::path::Path,
    name: &str,
    qa_tab: &str,
    results: Option<StudioResultsTab>,
) -> (egui::Context, Vec<ThemeFrameCheckTextureDelta>, egui::FullOutput) {
    let context = egui::Context::default();
    bind_named_font_families(&context);
    context.set_pixels_per_point(PPP);

    // state_dir = the store's root, the same pairing vike-desktop passes for a local store.
    // No provider keys: a capture harness must never open the credential store (`just qa-shots`
    // runs against a throwaway credential-free settings root for exactly that reason).
    // `StudioAutorun::Off` — the capture poses the shell, it never kicks off a run.
    // The Claude tab's pose alone holds a key, a POSED one no store gave: its composer then shows the
    // provider's pick, as a keyed desktop does. Nothing sends: the capture clicks nothing.
    let keys = match name {
        "workspace-claude" => {
            StudioChatApiKeys { anthropic: Some("posed-for-the-capture".into()), cerebras: None }
        }
        _ => StudioChatApiKeys::default(),
    };
    let mut st = StudioState::new_with_qa(
        store.clone(),
        state_dir.to_path_buf(),
        keys,
        Some(qa_tab),
        StudioAutorun::Off,
    );
    let adopted = match StudioTab::from_qa_str(qa_tab) {
        Some(tab) => st.right_tab == tab && st.shell == StudioShell::Classic,
        None if qa_tab == vike_studio::QA_STRATEGY_PAGE => st.strategy_page.open,
        None if qa_tab == vike_studio::QA_STRATEGY_PERFORMANCE => st.strategy_page.open,
        None => st.shell == StudioShell::Pages && Some(st.page) == StudioPage::from_qa_str(qa_tab),
    };
    assert!(
        adopted,
        "`new_with_qa` did not adopt the posed tab or page — the readonly guard keys off the same \
         argument, so a silent miss here is a capture run writing over the user's workspace",
    );
    // Pose the new surfaces so the capture actually SHOWS them rather than an empty default.
    st.strategy_source = StudioStrategySource::File;
    // The served list, POSED (nothing is dialled): one file in each state the scan reports.
    st.strategy_files = Some(Ok(posed_strategy_files()));
    st.picked_file = "trend/buy_hold.rs".to_string();
    st.file_params = vec![("size".into(), "2".into()), ("symbol".into(), "BTCUSDT".into())];
    // The rows are the picked file's: put away the Rhai buffer's first (`StudioState::poll`).
    st.poll();
    st.grid = vec![vike_studio::StudioParamRow::scanned("size", "1, 2, 3")];
    st.saved.strategies = vec![
        StudioSavedStrategy::rhai("sma-cross", vike_studio::StudioEditorPane::default().source()),
        StudioSavedStrategy::file("hold-2", "trend/buy_hold.rs", st.file_params.clone()),
    ];
    if let Some(tab) = results {
        hub_results(&mut st, store);
        st.tab = tab;
    }
    if qa_tab == "indicators" {
        // A search that lists an indicator a script cannot call, so the capture shows that row.
        st.indicators.search = "zig".to_string();
    }
    if name == "data-import" {
        pose_csv_import(&mut st);
    }
    if name == "data-page" {
        pose_data_page(&mut st, store);
    }
    let strategy_page = [
        "workspace-code",
        "workspace-claude",
        "workspace-progress",
        "workspace-indicators",
        "workspace-history",
        "workspace-performance",
    ]
    .contains(&name);
    let page = [
        "home",
        "strategies",
        "backtests",
        "walk-forward",
        "library",
        "indicators-page",
        "research-page",
    ]
    .contains(&name);
    if strategy_page || page {
        pose_home(&mut st, store);
    }
    if name == "indicators-page" {
        st.indicators.select("rsi");
    }
    if ["strategies", "workspace-code"].contains(&name) {
        // The price beside Run and beside Compare, which the debounced ask would not bring in three frames.
        st.pose_run_price(12);
    }
    if strategy_page {
        // A file the hub holds a run of, so the page's numbers line and steps show.
        let code = vike_studio::StudioEditorPane::default();
        st.pose_strategy_page(POSED_FILE, code.source());
    }
    if name == "workspace-claude" {
        st.pose_claude_tab();
    }
    match name {
        "workspace-progress" => st.strategy_page.right = vike_studio::StudioStrategyRight::Progress,
        "workspace-indicators" => {
            st.strategy_page.right = vike_studio::StudioStrategyRight::Indicators;
            st.indicators.select("sma");
        }
        "workspace-history" => {
            st.strategy_page.right = vike_studio::StudioStrategyRight::History;
            // Two saves, worded as the Save path words them.
            st.strategy_page.saves = vec![
                "Save 1: mean/reversion.rhai, fingerprint 9f2c41ab".to_string(),
                "Save 2: mean/reversion.rhai, fingerprint 03be77d0".to_string(),
            ];
        }
        _ => {}
    }
    if name == "workspace-performance" {
        // A run of the page's own text (the shipped script) that a keyed hub answered, on the page's
        // Performance tab, and the file's row of the server's list made THAT run's, as the list holds it
        // once the run is saved: the bar's four numbers and the result under them are one run's.
        hub_results(&mut st, store);
        st.strategy_page.tab = vike_studio::StudioStrategyTab::Performance;
        let results = st.last.as_ref().and_then(|run| run.as_ref().ok());
        let results =
            results.and_then(|view| view.summary.results.as_ref()).expect("the run answered");
        assert!(
            results.n_trades > 0,
            "the posed run closes trades, or the picture shows an empty result"
        );
        let figures = vike_runs::RunFigures {
            total_return: Some(results.total_return),
            max_drawdown: Some(results.max_drawdown),
            win_rate: results.closed_trades.as_ref().map(|closed| closed.all.percent_profitable),
            n_trades: u64::try_from(results.n_trades).ok(),
            ..vike_runs::RunFigures::default()
        };
        let listed =
            st.home.runs.as_mut().and_then(|runs| runs.as_mut().ok()).expect("the posed list");
        for run in
            listed.runs.iter_mut().filter(|run| run.strategy_file.as_deref() == Some(POSED_FILE))
        {
            run.figures = figures.clone();
        }
    }

    let [w_px, h_px] = size_px(name);
    let screen = egui::Rect::from_min_size(
        egui::pos2(0.0, 0.0),
        egui::vec2(w_px as f32 / PPP, h_px as f32 / PPP),
    );

    // The font atlas texture is emitted only in the FIRST frame's `textures_delta.set` and never
    // resent, so accumulate every frame's deltas IN ORDER and apply them all before rendering the
    // last frame (same reasoning as vike-chart's harness).
    let mut tex_deltas: Vec<ThemeFrameCheckTextureDelta> = Vec::new();
    let mut last = None;
    for f in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(f as f64 / 60.0),
            ..Default::default()
        };
        let mut out = context.run_ui(raw, |ui| st.ui(ui));
        // egui 0.36 turned `textures_delta.set` from a `Vec<(TextureId, ImageDelta)>` into a map
        // whose value is a SmallVec — one texture id can carry several deltas in a frame. Flatten
        // back into the (id, delta) pairs `update_texture` takes. Mirrors `export_png.rs`.
        tex_deltas.extend(
            out.textures_delta
                .set
                .iter()
                .flat_map(|(id, deltas)| deltas.iter().map(move |d| (*id, d.clone()))),
        );
        // Harvested above into `tex_deltas`, so this frame's own list is handled and must be
        // cleared: egui 0.36 panics on a dropped `TexturesDelta` that still holds entries, and
        // every frame but the last IS dropped here. Same as `export_png.rs`.
        out.textures_delta.clear();
        last = Some(out);
        // The Research page asks for its lists in its first frame: wait for both before the next.
        for _ in 0..500 {
            if name != "research-page" || st.research.listed() {
                break;
            }
            st.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    (context.clone(), tex_deltas, last.expect("rendered at least one frame"))
}

/// **Home over a server that answers**: a loopback hub (key-less: Home only reads) over a runs database of
/// this capture's own holding three finished backtests, checked and asked as the Studio does it, then a
/// tariff posed (an own server has none) so the units block and tile are in the picture.
fn pose_home(st: &mut StudioState, store: &Arc<HistoryStoreDataFusion>) {
    use vike_runs::{RunConfig, RunExtras, RunFigures, RunListing, RunManifest};
    let runs = tempfile::tempdir().expect("a runs folder").keep();
    let runs_root = runs.join("runs").join("runs.db");
    // The fourth is a walk-forward (its manifest's `detail.protocol`), the Walk-forward page's row.
    for (id, at, file, total_return, protocol) in [
        ("1766000000-1-0", "2025-12-17T19:33:20Z", "trend/buy_hold.rs", 0.184, None),
        ("1765990000-1-0", "2025-12-17T16:46:40Z", "trend/momentum.rs", -0.032, None),
        ("1765900000-1-0", "2025-12-16T15:46:40Z", POSED_FILE, 0.057, None),
        // Its walk-forward: the strategy page's Progress tab then has a check that passed.
        ("1765850000-1-0", "2025-12-16T01:53:20Z", POSED_FILE, 0.031, Some("walkforward")),
        ("1765800000-1-0", "2025-12-15T12:00:00Z", "trend/buy_hold.rs", 0.041, Some("walkforward")),
        // A run of a library example, so one Library card carries numbers and a curve.
        ("1765700000-1-0", "2025-12-14T08:00:00Z", "trend/sma_cross.rhai", 0.093, None),
    ] {
        let mut detail = serde_json::json!({ "strategy_file": file });
        if let Some(protocol) = protocol {
            detail["protocol"] = protocol.into();
        }
        let manifest = RunManifest {
            schema: 1,
            run_id: id.to_string(),
            kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
            produced_by: "vike-backend".to_string(),
            started_at: at.to_string(),
            finished_at: at.to_string(),
            git_sha: None,
            strategy_sdk: None,
            fingerprint: None,
            config: RunConfig { path: None, name: None },
            detail,
            kept_rows: Vec::new(),
            cost: None,
        };
        let listing = RunListing {
            series: vec![vike_runs::RunDataSeries {
                venue: "binance".to_string(),
                symbol: "BTCUSDT".to_string(),
            }],
            from_ms: Some(1_735_689_600_000),
            to_ms: Some(1_764_547_200_000),
            figures: RunFigures {
                total_return: Some(total_return),
                max_drawdown: Some(0.071),
                win_rate: Some(0.54),
                n_trades: Some(37),
                profitable_step_share: protocol.map(|_| 0.75),
                curve: (0..40_u8)
                    .map(|i| {
                        let x = f32::from(i);
                        1.0 + total_return as f32 * x / 39.0 + (x * 0.7).sin() * 0.01
                    })
                    .collect(),
                ..RunFigures::default()
            },
            ..RunListing::default()
        };
        let extras = RunExtras { listing: Some(&listing), ..RunExtras::default() };
        vike_runs::write_run_with(&runs_root.join(id), &manifest, &serde_json::json!({}), &extras)
            .expect("the run's documents");
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = listener.local_addr().expect("local addr").to_string();
    let served: Arc<dyn HistoryStore + Send + Sync> = store.clone();
    std::thread::spawn(move || {
        let study = vike_backtesthub::backtesthub_server::StudyDirs {
            runs_root,
            // This checkout's strategy library behind an empty folder of the user's: the catalogue's
            // examples (the Library's cards, Home's "Start from an example") are its starter files.
            strategies: vike_backtesthub::studio_run::StrategyFiles::hub(
                vike_strategy::file::scan::StrategyRoots {
                    mine: runs.join("strategies"),
                    library: Some(
                        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies"),
                    ),
                },
            ),
            ..vike_backtesthub::backtesthub_server::StudyDirs::working_directory()
        };
        let _ = vike_backtesthub::backtesthub_server::serve_authed(
            listener,
            served,
            study,
            None,
            vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT,
        );
    });
    st.backend = vike_studio::StudioRunBackend::Source { address };
    st.check_server();
    for _ in 0..500 {
        st.poll();
        if st.home.runs.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(matches!(st.home.runs, Some(Ok(_))), "the hub's runs list: {:?}", st.home.runs);
    // The listing the pose set is the capture's; the hub's own answer must not replace it mid-frame.
    st.strategy_files = Some(Ok(posed_strategy_files()));
    st.home.tariff = Some(vike_backtesthub_client::job::TariffLeftWire {
        name: "free".to_string(),
        units_left: 1840,
        units_per_credit: 2000,
        next_credit_ms: 0,
        period: vike_backtesthub_client::job::QuotaPeriodWire::Day,
        at_once: 2,
        cap: 600,
        units_in_use: 0,
    });
}

/// **The Data page over an answer with every kind of source**: the seeded store's own inventory (binance
/// bars, polymarket ticks) and, POSED into the answer, more bar sizes and venues, two data providers that
/// are no venue and two feeds, so the three tables and the markets table each have rows to show.
fn pose_data_page(st: &mut StudioState, store: &Arc<HistoryStoreDataFusion>) {
    use vike_data::{SeriesCoverage, SeriesId};
    use vike_model::{DataProvider, Feed, StoreKindId};
    let day = vike_model::MS_PER_DAY;
    let end = 20_440 * day; // 2025-12-18
    let bars = |count, unit| Some(BarInterval::Time { count, unit });
    let held = |kind, origin, symbol: &str, interval, days: i64, bytes: u64| {
        let coverage = SeriesCoverage {
            first_timestamp: end - days * day,
            last_timestamp: end,
            rows: days as u64 * 1_440,
            bytes,
            parts: days as usize,
            dates: days as usize,
        };
        (SeriesId::per_symbol(kind, origin, symbol, interval), coverage)
    };
    let venue = SeriesOrigin::venue;
    let mut answer = store.inventory().expect("the seeded store's inventory");
    answer.extend([
        held(
            StoreKindId::Bar,
            venue(Venue::Binance),
            "BTCUSDT",
            bars(1, TimeUnit::Hour),
            2_100,
            9 << 20,
        ),
        held(
            StoreKindId::Bar,
            venue(Venue::Binance),
            "BTCUSDT",
            bars(1, TimeUnit::Day),
            2_100,
            1 << 19,
        ),
        held(
            StoreKindId::Bar,
            venue(Venue::Binance),
            "ETHUSDT",
            bars(1, TimeUnit::Hour),
            1_900,
            8 << 20,
        ),
        held(StoreKindId::Trade, venue(Venue::Binance), "ETHUSDT", None, 30, 3 << 30),
        held(
            StoreKindId::Bar,
            venue(Venue::Hyperliquid),
            "BTC",
            bars(1, TimeUnit::Hour),
            900,
            4 << 20,
        ),
        held(StoreKindId::Quote, venue(Venue::Dukascopy), "EURUSD", None, 3_600, 21 << 30),
        held(
            StoreKindId::Bar,
            venue(Venue::Dukascopy),
            "EURUSD",
            bars(1, TimeUnit::Minute),
            3_600,
            2 << 30,
        ),
        held(
            StoreKindId::Bar,
            SeriesOrigin::Data(DataProvider::Yahoo),
            "AAPL",
            bars(1, TimeUnit::Day),
            7_300,
            1 << 18,
        ),
        held(
            StoreKindId::Bar,
            SeriesOrigin::Data(DataProvider::Yahoo),
            "SPY",
            bars(1, TimeUnit::Day),
            7_300,
            1 << 18,
        ),
        held(
            StoreKindId::FinancialFact,
            SeriesOrigin::Data(DataProvider::Sec),
            "AAPL",
            None,
            5_400,
            6 << 20,
        ),
        held(StoreKindId::Text, SeriesOrigin::Feed(Feed::News), "rss", None, 400, 40 << 20),
        held(
            StoreKindId::Text,
            SeriesOrigin::Feed(Feed::EconomicCalendar),
            "forexfactory",
            None,
            700,
            2 << 20,
        ),
    ]);
    st.data_browser.apply(Ok(vike_data_manager::build_inventory_tree(answer)));
}

/// A served strategy-file list with one file in each state: built, not built, a long build failure,
/// cannot run here, edited, a Rhai file, and a broken header.
fn posed_strategy_files() -> Vec<WireStrategyFile> {
    use vike_backtesthub_client::proto::StrategyFileBuildWire;
    let file = |file: &str, build: Option<StrategyFileBuildWire>, broken: &str, edited: bool| {
        WireStrategyFile { file: file.to_string(), build, broken: broken.to_string(), edited }
    };
    let failed = "error[E0425]: cannot find value `rungz` in this scope\n --> src/strategy.rs:41:9";
    vec![
        file(
            "trend/buy_hold.rs",
            Some(StrategyFileBuildWire::Built { sha256: "3f9a1c0e".into() }),
            "",
            false,
        ),
        file("trend/momentum.rs", Some(StrategyFileBuildWire::NotBuilt), "", true),
        file(
            "grid_dca/a_rather_long_strategy_file_name_that_must_truncate.rs",
            Some(StrategyFileBuildWire::BuildFailed { message: failed.into() }),
            "",
            false,
        ),
        file(
            "market_making/spread_maker.rs",
            Some(StrategyFileBuildWire::CannotRunHere { why: "no sandbox on this box".into() }),
            "",
            false,
        ),
        file("trend/sma_cross.rhai", None, "", false),
        file(
            "other/notes.rhai",
            None,
            "no header: a strategy file opens with comment lines",
            false,
        ),
    ]
}

/// The Import CSV form open over a preview the datahub answered (the answer is POSED: nothing is
/// sent): a daily rate file with its own column names, mapped from the header the preview returned.
/// The dial is set so the buttons are live, and is never dialled — no button is pressed.
fn pose_csv_import(st: &mut StudioState) {
    use vike_datahub_client::archive::ImportPlanPreviewRow;
    use vike_datahub_client::upload::CsvUploadDone;
    st.datahub_upload = Some(vike_studio::StudioCsvUploadDial {
        address: "127.0.0.1:7878".to_string(),
        keys: None,
    });
    let day = 16_436 * vike_model::MS_PER_DAY; // 2015-01-01
    let row = |d: i64, close: &str| ImportPlanPreviewRow {
        timestamp: day + d * vike_model::MS_PER_DAY,
        open: close.to_string(),
        high: close.to_string(),
        low: close.to_string(),
        close: close.to_string(),
        volume: "0".to_string(),
    };
    let form = &mut st.data_browser.import;
    form.open = true;
    form.path = r"C:\Users\me\Downloads\USDT-USD.csv".to_string();
    form.label = "coinbase".to_string();
    form.symbol = "USDT-USD".to_string();
    form.interval = "1d".to_string();
    form.finish(
        true,
        Ok(CsvUploadDone {
            header: vec!["timestamp_ms".to_string(), "rate".to_string()],
            preview: vec![row(0, "1.0012"), row(1, "1.0008"), row(2, "0.9997")],
            bars: 3650,
            days: 3650,
            first_day: Some(day),
            last_day: Some(day + 3649 * vike_model::MS_PER_DAY),
            ..CsvUploadDone::default()
        }),
    );
    form.map_columns = true;
    form.picks = [1, 0, 0, 0, 2, 0];
}

/// Fill the result surfaces the way a session fills them — every number from the BACKTESTHUB, none
/// simulated here: a Run of the editor's SMA-cross script, a sweep and a walk-forward of the posed
/// native strategy, and "Compare all" over the saved list (one Run per row, as `StudioState`'s own
/// Compare all sends them), all over a loopback hub serving the seeded store — the hermetic server the
/// crate's own tests dial: KEYED, listing a device made here, since a Run of a Rhai buffer saves its
/// draft first and a key-less hub refuses every strategy-file save, and over its own strategies folder,
/// so the draft never lands in the checkout.
fn hub_results(st: &mut StudioState, store: &Arc<HistoryStoreDataFusion>) {
    use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::HubKeys;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = listener.local_addr().expect("local addr").to_string();
    let address = vike_client::resolved::hub_dial(&address, None);
    let served: Arc<dyn HistoryStore + Send + Sync> = store.clone();
    let (device, _) = DeviceKey::generate().expect("a device key");
    let keys = Some(HubKeys::of_device(device.clone()));
    let (key_id, public_key) = (device.key_id(), device.public_key().to_vec());
    let list = AccessList::new(move |asked| {
        (asked == key_id).then(|| AccessEntry {
            person: "owner".into(),
            device: "pc".into(),
            role: "admin".into(),
            public_key: public_key.clone(),
            revoked: false,
        })
    });
    let hub = HubKeys::new(Vec::new(), Vec::new()).with_access(list);
    let strategies = tempfile::tempdir().expect("a strategies folder");
    std::thread::spawn(move || {
        let study = vike_backtesthub::backtesthub_server::StudyDirs {
            strategies: vike_backtesthub::studio_run::StrategyFiles {
                roots: vike_strategy::file::scan::StrategyRoots::mine_only(
                    strategies.path().to_path_buf(),
                ),
                ..vike_backtesthub::studio_run::StrategyFiles::stand_in(vike_strategy_lab::stand_in)
            },
            ..vike_backtesthub::backtesthub_server::StudyDirs::working_directory()
        };
        let _ = vike_backtesthub::backtesthub_server::serve_authed(
            listener,
            served,
            study,
            Some(hub),
            vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT,
        );
    });
    let slice = DataSlice::bars("binance", "BTCUSDT", "1m", TimestampRange::all());
    fn wait<T>(rx: std::sync::mpsc::Receiver<T>) -> T {
        rx.recv().expect("the hub answers")
    }

    let cross = StrategySpec::rhai(vike_studio::StudioEditorPane::default().source());
    st.last = Some(wait(vike_studio::spawn_backtesthub_run(
        address.clone(),
        keys.clone(),
        cross,
        slice.clone(),
        vike_studio::StudioRunSettings::default(),
        false,
        std::sync::mpsc::channel().0,
    )));
    let native = st.current_spec();
    let grid = vec![(
        "size".to_string(),
        vec![ParamValue::Int(1), ParamValue::Int(2), ParamValue::Int(3)],
    )];
    st.sweep_last = Some(wait(vike_studio::spawn_backtesthub_sweep(
        address.clone(),
        keys.clone(),
        native.clone(),
        slice.clone(),
        grid,
        vike_studio::StudioRunSettings::default(),
        false,
        std::sync::mpsc::channel().0,
    )));
    st.walkforward_last = Some(wait(vike_studio::spawn_backtesthub_walkforward(
        address.clone(),
        keys.clone(),
        native,
        slice.clone(),
        st.walkforward_splits,
        Vec::new(),
        vike_studio::StudioRunSettings::default(),
        false,
        std::sync::mpsc::channel().0,
    )));
    // Compare all ranks each row by its SUMMARY: each row a Run of its own profile, as a Run of it sends
    // (`crate::backend::backtesthub`'s `run_backtesthub_slice_summary`).
    let compared: Vec<(String, Result<vike_backtesthub_client::summary::RunSummaryWire, String>)> =
        st.saved
            .strategies
            .iter()
            .map(|s| {
                let run = vike_studio::spawn_backtesthub_run(
                    address.clone(),
                    keys.clone(),
                    s.spec(),
                    slice.clone(),
                    vike_studio::StudioRunSettings::default(),
                    false,
                    std::sync::mpsc::channel().0,
                );
                (s.name.clone(), wait(run).map(|view| view.summary).map_err(|e| e.to_string()))
            })
            .collect();
    let sources: Vec<(String, StudioStrategySource)> =
        st.saved.strategies.iter().map(|s| (s.name.clone(), s.source)).collect();
    st.saved.compare_rows = Some(vike_studio::saved_compare_rows(&compared, |name| {
        sources.iter().find(|(n, _)| n == name).map_or(StudioStrategySource::Rhai, |(_, s)| *s)
    }));
}

/// Installs the app's type (faces AND sizes), so the picture's text is the app's.
fn bind_named_font_families(context: &egui::Context) {
    vike_ui_theme::appearance::install_type(
        context,
        vike_ui_theme::type_scale::ThemeTextSize::Small,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &[&str]) -> Result<Cli, vike_utility::cli::CliExit> {
        Program::new("studio_shot", "studio_shot 0").try_parse_from(line.iter().copied())
    }

    /// POSITIVE argv pins (decision 0155): `justfile`'s and `scripts/ci_feature_suite.sh`'s bare
    /// `studio_shot` (every tab) and `scripts/qa_shots.sh`'s one tab name.
    #[test]
    fn the_documented_lines_are_accepted_with_their_meaning() {
        assert_eq!(parse(&[]).unwrap().tabs, Vec::<String>::new());
        assert_eq!(parse(&["strategy"]).unwrap().tabs, ["strategy"]);
        assert_eq!(parse(&["sweep", "saved", "data"]).unwrap().tabs, ["sweep", "saved", "data"]);
    }

    #[test]
    fn an_unknown_flag_is_a_usage_error() {
        let exit = parse(&["--nope"]).unwrap_err();
        assert_eq!((exit.code, exit.to_stdout), (2, false));
    }
}
