use super::*;
use crate::ui::window;
use vike_chart::chart::state;

/// ⚠ A store read's failure note names the series at its head and the reason at its tail, and it runs to
/// two hundred characters: drawn on one line, a chart window cut it at both ends. It wraps inside the
/// pane, every word kept.
#[test]
fn a_long_note_under_the_hint_stays_inside_the_pane_with_every_word() {
    let note = "The history of bybit:BTCUSDT@1m could not be read from the backend's store (the \
                connection was reset), so this chart is empty because the read failed, not because \
                the store holds nothing.";
    let context = egui::Context::default();
    vike_ui_theme::appearance::install(
        &context,
        &vike_ui_theme::appearance::ThemeAppearance::default(),
    );
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 300.0))),
        ..Default::default()
    };
    let mut pane = egui::Rect::NOTHING;
    let out = context.run_ui(raw, |ui| {
        pane = ui.max_rect();
        paint_empty_hint(ui, ChartSeriesFollowBadge::Silent, Some(note));
    });
    let painted = out.shapes.iter().find_map(|c| match &c.shape {
        egui::Shape::Text(t) if t.galley.text() == note => Some(t.visual_bounding_rect()),
        _ => None,
    });
    out.drop_without_applying_deltas();
    let at = painted.expect("the whole note is painted, in one piece");
    assert!(pane.left() <= at.left() && at.right() <= pane.right(), "{at:?} is out of {pane:?}");
}

fn win(id: &str, venue: &str, symbol: &str, interval: &str) -> WindowState {
    let mut w = window::state::chart_window(symbol, interval);
    w.id = egui::Id::unique(id);
    w.venue = venue.to_string();
    w.retitle();
    w
}

fn charted(keys: &[&str]) -> HashMap<String, state::ChartState> {
    keys.iter()
        .map(|k| {
            let mut cs = state::ChartState::default();
            cs.bars.push(state::bar::ChartBar {
                t: 0.0,
                ot: 0,
                o: 1.0,
                h: 1.0,
                l: 1.0,
                c: 1.0,
                v: 0.0,
            });
            (k.to_string(), cs)
        })
        .collect()
}

/// THE MEASURED CASE, end to end over the real `WindowState`: the node publishes
/// `bybit:BTCUSDT@1m`, the startup chart is the default `binance` `BTCUSDT` `1m`, and the
/// chart moves onto the published series — title and ensure-spec included.
#[test]
fn the_default_chart_adopts_the_series_the_node_publishes() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "1m")];
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    let specs = follow_backend(&mut wins, &HashMap::new(), &pub_);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@1m");
    assert_eq!(wins[0].title, "BYBIT BTCUSDT · 1m");
    assert_eq!(specs.len(), 1, "the adopted series must be ensure-subscribed");
    assert_eq!((specs[0].venue.as_str(), specs[0].interval.as_str()), ("bybit", "1m"));
    assert!(specs[0].asset_class.is_none(), "a wire series carries no local asset class");
}

/// A chart the OPERATOR chose is never yanked, however wrong its venue is for this node.
#[test]
fn a_pinned_chart_is_never_retargeted() {
    let mut wins = vec![win("chart-0", "okx", "ETH-USDT", "5m")];
    wins[0].series_pinned = true;
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    assert!(follow_backend(&mut wins, &HashMap::new(), &pub_).is_empty());
    assert_eq!(wins[0].key(), "okx:ETH-USDT@5m");
}

/// ⚠ **THE INTERVAL PIN, both halves at once.** A window the operator switched to `5m`
/// (`interval_pinned`, `series_pinned` still false — the split) against a node publishing only
/// `bybit BTCUSDT 1m`: it MOVES onto bybit, and it KEEPS `5m`.
///
/// The old behaviour is the mutation this pins against: restore the interval menu's
/// unconditional `series_pinned = true` and the first assertion fails (the window never
/// moves); drop the flag entirely instead and the second fails (the window snaps back to
/// `1m`). Neither wrong answer can pass both.
#[test]
fn an_interval_pinned_chart_keeps_its_resolution_and_still_follows_the_node() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "5m")];
    wins[0].interval_pinned = true;
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    let specs = follow_backend(&mut wins, &HashMap::new(), &pub_);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@5m", "venue adopted, RESOLUTION preserved");
    assert_eq!(wins[0].title, "BYBIT BTCUSDT · 5m");
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].interval, "5m", "the ensure-spec carries the operator's interval");
    // …and it is STABLE: the venue+symbol now match a published row, so the next pass leaves
    // it alone rather than re-planning it every frame on an interval nobody publishes.
    assert!(follow_backend(&mut wins, &HashMap::new(), &pub_).is_empty());
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@5m");
}

/// The RANKING under an interval pin: the candidate's interval is discarded, so the choice is
/// made on the SYMBOL alone. A same-symbol row wins even when another row's interval happens
/// to equal the window's.
#[test]
fn an_interval_pinned_chart_ranks_on_symbol_because_the_interval_is_discarded() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "5m")];
    wins[0].interval_pinned = true;
    let pub_ = vec![
        PublishedSeries::new("aster", "SOLUSDT", "5m"), // interval matches, symbol does not
        PublishedSeries::new("bybit", "BTCUSDT", "1m"), // symbol matches
    ];
    follow_backend(&mut wins, &HashMap::new(), &pub_);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@5m");
}

/// A SERIES pin still beats everything, interval pin or not — the symbol picker's act is
/// unchanged by the split.
#[test]
fn a_series_pin_still_refuses_adoption_even_with_an_interval_pin() {
    let mut wins = vec![win("chart-0", "okx", "ETH-USDT", "15m")];
    wins[0].series_pinned = true;
    wins[0].interval_pinned = true;
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    assert!(follow_backend(&mut wins, &HashMap::new(), &pub_).is_empty());
    assert_eq!(wins[0].key(), "okx:ETH-USDT@15m");
}

/// A chart that is RENDERING something is never yanked either, even unpinned.
#[test]
fn a_chart_with_bars_is_never_retargeted() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "1m")];
    let charts = charted(&["binance:BTCUSDT@1m"]);
    let pub_ = vec![PublishedSeries::new("bybit", "ETHUSDT", "1m")];
    assert!(follow_backend(&mut wins, &charts, &pub_).is_empty());
    assert_eq!(wins[0].key(), "binance:BTCUSDT@1m");
}

/// A node publishing NOTHING invents nothing: no adoption, and the badge says so.
#[test]
fn a_silent_node_leaves_every_chart_where_it_was() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "1m")];
    assert!(follow_backend(&mut wins, &HashMap::new(), &[]).is_empty());
    assert_eq!(wins[0].key(), "binance:BTCUSDT@1m");
    assert_eq!(
        chart_feed(false, &[], "BTCUSDT", "binance:BTCUSDT@1m"),
        ChartSeriesFollowBadge::Silent
    );
}

/// Already pointed at a published series ⇒ nothing to adopt; the bars are in flight.
#[test]
fn a_chart_already_on_a_published_series_does_not_move() {
    let mut wins = vec![win("chart-0", "bybit", "BTCUSDT", "1m")];
    let pub_ = vec![
        PublishedSeries::new("bybit", "BTCUSDT", "1m"),
        PublishedSeries::new("okx", "BTC-USDT", "1m"),
    ];
    assert!(follow_backend(&mut wins, &HashMap::new(), &pub_).is_empty());
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@1m");
    assert_eq!(
        chart_feed(false, &pub_, "BTCUSDT", "bybit:BTCUSDT@1m"),
        ChartSeriesFollowBadge::Waiting
    );
}

/// The RANKING: the same symbol+interval on another venue beats a better-sorted stranger.
/// `aster` sorts before `bybit`, so a first-in-sorted-order pick would take the wrong row.
#[test]
fn the_same_symbol_and_interval_on_another_venue_wins_the_rank() {
    let mut wins = vec![win("chart-0", "binance", "BTCUSDT", "1m")];
    let pub_ = vec![
        PublishedSeries::new("aster", "SOLUSDT", "5m"),
        PublishedSeries::new("bybit", "BTCUSDT", "1m"),
    ];
    follow_backend(&mut wins, &HashMap::new(), &pub_);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@1m");
}

/// Two blank charts against a two-series node land on DIFFERENT series.
#[test]
fn two_blank_charts_spread_across_two_published_series() {
    let mut wins = vec![
        win("chart-0", "binance", "BTCUSDT", "1m"),
        win("chart-1", "binance", "BTCUSDT", "1m"),
    ];
    let pub_ = vec![
        PublishedSeries::new("bybit", "BTCUSDT", "1m"),
        PublishedSeries::new("bybit", "ETHUSDT", "1m"),
    ];
    follow_backend(&mut wins, &HashMap::new(), &pub_);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@1m");
    assert_eq!(wins[1].key(), "bybit:ETHUSDT@1m");
}

/// ...but a single published series is shown TWICE rather than leaving a chart blank.
#[test]
fn one_series_and_two_blank_charts_shows_it_twice() {
    let mut wins = vec![
        win("chart-0", "binance", "BTCUSDT", "1m"),
        win("chart-1", "binance", "BTCUSDT", "1m"),
    ];
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    assert_eq!(follow_backend(&mut wins, &HashMap::new(), &pub_).len(), 2);
    assert_eq!(wins[0].key(), "bybit:BTCUSDT@1m");
    assert_eq!(wins[1].key(), "bybit:BTCUSDT@1m");
}

/// Tool windows carry no series and must never appear in a plan.
#[test]
fn a_tool_window_is_not_a_chart_target() {
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.0, 10.0));
    let wins = vec![WindowState::tool("tool-trade", WindowKind::Trade, r)];
    assert!(chart_targets(&wins, &HashMap::new()).is_empty());
}

/// `WindowState::new` leaves a chart ADOPTABLE — the startup default and a fresh `New chart
/// window` are both series nobody named.
#[test]
fn a_fresh_window_is_unpinned_and_a_restored_one_is_pinned() {
    let fresh = win("chart-0", "binance", "BTCUSDT", "1m");
    assert!(!fresh.series_pinned);
    assert!(!fresh.interval_pinned, "…and its interval is a placeholder too");
    // Round-trip that same window through the real capture/restore pair rather than
    // hand-building a `WindowSnapshot`: the claim is about what `workspace::apply` produces.
    let ws = crate::ui::window::workspace::capture(std::slice::from_ref(&fresh));
    let restored = crate::ui::window::workspace::apply(&ws);
    assert!(restored[0].series_pinned, "a saved layout is a choice; it may not be yanked");
    assert!(restored[0].interval_pinned, "…and it chose the resolution as deliberately");

    // An EMPTY chart saved before anything was picked chose nothing: restored, it still adopts.
    let empty = win("chart-1", "", "", "1m");
    let ws = crate::ui::window::workspace::capture(std::slice::from_ref(&empty));
    let restored = crate::ui::window::workspace::apply(&ws);
    assert!(!restored[0].series_pinned && !restored[0].interval_pinned);
    let pub_ = vec![PublishedSeries::new("bybit", "ETHUSDT", "5m")];
    let mut restored = restored;
    assert_eq!(follow_backend(&mut restored, &HashMap::new(), &pub_).len(), 1);
    assert_eq!(restored[0].key(), "bybit:ETHUSDT@5m");
}

/// The badge is a FUNCTION of the data, in all five states.
#[test]
fn the_badge_only_says_live_when_bars_exist() {
    let pub_ = vec![PublishedSeries::new("bybit", "BTCUSDT", "1m")];
    assert_eq!(chart_feed(true, &[], "BTCUSDT", "bybit:BTCUSDT@1m").badge(), "● LIVE");
    assert_eq!(chart_feed(false, &pub_, "BTCUSDT", "bybit:BTCUSDT@1m").badge(), "○ WAITING");
    assert_eq!(chart_feed(false, &pub_, "BTCUSDT", "binance:BTCUSDT@1m").badge(), "○ NO FEED");
    assert_eq!(chart_feed(false, &[], "BTCUSDT", "binance:BTCUSDT@1m").badge(), "○ NO DATA");
    assert!(!chart_feed(false, &[], "BTCUSDT", "binance:BTCUSDT@1m").is_live());
    // A chart that names no symbol says so, whatever the node publishes.
    assert_eq!(chart_feed(false, &pub_, "", ":@1m"), ChartSeriesFollowBadge::NoSymbol);
    assert_eq!(chart_feed(false, &[], "", ":@1m").badge(), "○ NO SYMBOL");
    // Every state says something — `hint` is a TOOLTIP as well as the empty-plot overlay, and
    // an empty one renders as a blank box under the pointer.
    for f in [
        ChartSeriesFollowBadge::Live,
        ChartSeriesFollowBadge::Waiting,
        ChartSeriesFollowBadge::Elsewhere,
        ChartSeriesFollowBadge::Silent,
        ChartSeriesFollowBadge::NoSymbol,
    ] {
        assert!(!f.hint().is_empty(), "{f:?} has no hint");
    }
}

/// The picker row always spells the venue, Binance included — see [`PublishedSeries::label`].
#[test]
fn a_picker_row_always_names_its_venue() {
    assert_eq!(PublishedSeries::new("bybit", "BTCUSDT", "1m").label(), "BYBIT:BTCUSDT · 1m");
    assert_eq!(PublishedSeries::new("binance", "BTCUSDT", "1m").label(), "BINANCE:BTCUSDT · 1m");
    // ...as the KEY does, one shape for every venue.
    assert_eq!(PublishedSeries::new("binance", "BTCUSDT", "1m").key(), "binance:BTCUSDT@1m");
}

/// The series a GUI states to the node are the ones its charts would paint: wanted by a chart (the key in `spawned`) and
/// not hidden by the Data manager. A published series no chart wants, a trade tape's key and a hidden one are not.
#[test]
fn the_shown_series_are_the_ones_a_chart_wants_and_nothing_hides() {
    let published = [
        PublishedSeries::new("binance", "BTCUSDT", "1m"),
        PublishedSeries::new("bybit", "ETHUSDT", "5m"),
        PublishedSeries::new("bybit", "SOLUSDT", "1m"),
    ];
    let spawned: std::collections::HashSet<String> =
        [published[0].key(), published[2].key(), "binance:BTCUSDT@trades".to_string()]
            .into_iter()
            .collect();
    let hidden: std::collections::HashSet<String> = [published[2].key()].into_iter().collect();
    let shown = shown_series(&published, &spawned, &hidden);
    assert_eq!(
        shown,
        [vike_tradehub_client::proto::SeriesKeyWire {
            venue: vike_model::Named::Known(vike_model::Venue::Binance),
            symbol: "BTCUSDT".into(),
            interval: vike_model::Named::Known(
                vike_marketdata::interval::BarInterval::from_word("1m").expect("a bar interval"),
            ),
        }]
    );
}
