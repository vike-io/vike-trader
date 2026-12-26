//! The Data PAGE of the pages shell, rendered: the three tables that never mix (venues, data providers,
//! feeds), an answer the server cut for a non-admin, a refused scan against an empty store (the
//! `picker_disclosure` family's claim, on this surface), the picked source's markets and the Import CSV form.
//!
//! The page draws the store's inventory ANSWER, so each test hands it one
//! (`StudioDataBrowserPane::apply`, the fold the worker's answer goes through): no store on disk holds a
//! provider's or a feed's series more cheaply than the answer itself does.

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use vike_data::{HistoryStore, SeriesCoverage, SeriesId};
use vike_data_manager::build_inventory_tree;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{DataProvider, DataRule, Feed, SeriesOrigin, StoreKindId, Venue};
use vike_studio::{StudioChatApiKeys, StudioPage, StudioState};

use super::support::{all_text, button, harness_over, has_button, nodes, settle};
use crate::common::{RefusingCatalogStore, empty_store, page_state};

/// 2026-01-01 and the day after, UTC: every posed series' span.
const FIRST_MS: i64 = 1_767_225_600_000;
const LAST_MS: i64 = FIRST_MS + 86_400_000;
const SPAN: &str = "2026-01-01 to 2026-01-02";

/// One series of an inventory answer.
fn held(
    kind: StoreKindId,
    origin: SeriesOrigin,
    symbol: &str,
    interval: Option<BarInterval>,
) -> (SeriesId, SeriesCoverage) {
    let coverage = SeriesCoverage {
        first_timestamp: FIRST_MS,
        last_timestamp: LAST_MS,
        rows: 2,
        bytes: 2048,
        parts: 1,
        dates: 2,
    };
    (SeriesId::per_symbol(kind, origin, symbol, interval), coverage)
}

fn hourly() -> Option<BarInterval> {
    Some(BarInterval::Time { count: 1, unit: TimeUnit::Hour })
}

/// What an ADMIN's connection is answered: two venues (one of them on the cloud's closed list), three
/// providers that are no venue (two of them closed), a feed, and the operator's own fills.
fn admin_answer() -> Vec<(SeriesId, SeriesCoverage)> {
    let binance = SeriesOrigin::venue(Venue::Binance);
    vec![
        held(StoreKindId::Bar, binance, "BTCUSDT", hourly()),
        held(StoreKindId::Quote, binance, "BTCUSDT", None),
        held(StoreKindId::ExecFill, binance, "BTCUSDT", None),
        held(StoreKindId::Bar, SeriesOrigin::venue(Venue::Alpaca), "AAPL", hourly()),
        held(StoreKindId::Bar, SeriesOrigin::Data(DataProvider::Yahoo), "MSFT", hourly()),
        held(StoreKindId::Trade, SeriesOrigin::Data(DataProvider::Tardis), "ETHUSDT", None),
        held(StoreKindId::Bar, SeriesOrigin::Data(DataProvider::Databento), "ESZ6", hourly()),
        held(StoreKindId::Text, SeriesOrigin::Feed(Feed::News), "rss", None),
    ]
}

/// The Data page over the inventory answer `answer`. The folder comes back because the store under the
/// state reads it on every frame.
fn data_page_over(
    answer: Vec<(SeriesId, SeriesCoverage)>,
) -> (tempfile::TempDir, Harness<'static, StudioState>) {
    let (dir, store) = empty_store();
    let mut st = page_state(&store, &dir, StudioPage::Data, StudioChatApiKeys::default());
    st.data_browser.apply(Ok(build_inventory_tree(answer)));
    let mut h = harness_over(st);
    settle(&mut h);
    (dir, h)
}

/// Where in the rendered text, in tree order, the first piece `is` holds for stands.
fn place(text: &[String], what: &str, is: impl Fn(&str) -> bool) -> usize {
    text.iter()
        .position(|t| is(t))
        .unwrap_or_else(|| panic!("{what} is not on the page; rendered: {text:?}"))
}

/// A table row's place: a row is named by its cells, the source's word first.
fn row(text: &[String], word: &str) -> usize {
    let opens = format!("{word} ");
    place(text, word, |t| t.starts_with(&opens))
}

/// **A data provider is never listed as a venue, and a feed as neither.** Each source's row stands under
/// its own table's heading: the venues, then the providers that are no venue, then the feeds.
#[test]
fn providers_are_listed_apart_from_venues_and_feeds_apart_from_both() {
    let (_dir, h) = data_page_over(admin_answer());
    let text = all_text(&h);
    let venues = place(&text, "the venues' heading", |t| t == "Venues");
    let providers = place(&text, "the providers' heading", |t| t == "Data providers");
    let feeds = place(&text, "the feeds' heading", |t| t == "Feeds");
    let markets = place(&text, "the markets' heading", |t| t.starts_with("Markets of "));
    assert!(venues < providers && providers < feeds && feeds < markets, "rendered: {text:?}");
    for venue in ["binance", "alpaca"] {
        let at = row(&text, venue);
        assert!(venues < at && at < providers, "{venue} is a venue; rendered: {text:?}");
    }
    for provider in ["yahoo", "tardis", "databento"] {
        let at = row(&text, provider);
        assert!(providers < at && at < feeds, "{provider} is no venue; rendered: {text:?}");
    }
    let news = row(&text, "news");
    assert!(feeds < news && news < markets, "news is a feed; rendered: {text:?}");
}

/// **A series stamped at epoch 0 is not a venue's first day.** the CI box, 2026-12-21: fxcm's fills of October
/// stand at `ts = 0`, and the venue's row read `From 1970-01-01`. The row's From is its earliest STATED
/// day, and a span end with no stamp is a dash.
#[test]
fn a_series_stamped_at_epoch_zero_is_not_drawn_as_1970() {
    let fxcm = SeriesOrigin::venue(Venue::Fxcm);
    let unstamped = |symbol: &str, last: i64| {
        let (id, coverage) = held(StoreKindId::ExecFill, fxcm, symbol, None);
        (id, SeriesCoverage { first_timestamp: 0, last_timestamp: last, ..coverage })
    };
    let (_dir, h) = data_page_over(vec![
        held(StoreKindId::Bar, fxcm, "EURUSD", hourly()),
        unstamped("EURUSD", LAST_MS),
        unstamped("EURCHF", 0),
    ]);
    let text = all_text(&h);
    assert!(!text.iter().any(|t| t.contains("1970")), "rendered: {text:?}");
    let venue = &text[row(&text, "fxcm")];
    assert!(venue.contains("2026-01-01") && venue.contains("2026-01-02"), "{venue:?}");
    let market = &text[row(&text, "EURUSD")];
    assert!(market.contains(SPAN) && market.contains("– to 2026-01-02"), "{market:?}");
}

/// **A non-admin answer never lists a closed source.** The datahub cuts the closed providers and the
/// account kinds out of a `backtester`'s answer by its `DataRule`; the page over that answer names none of
/// them anywhere, as a row or as an "admins only" placeholder, and still lists what stayed open. The same
/// rule cuts nothing from the admin's answer, whose page lists them.
#[test]
fn a_closed_source_is_absent_from_a_non_admin_answer_and_listed_for_an_admin() {
    let closed =
        DataRule::parse("exec_fill,tardis,databento,alpaca").expect("the cloud's closed row");
    let open: Vec<_> = admin_answer()
        .into_iter()
        .filter(|(id, _)| closed.admits(id.kind, Some(id.venue)).is_ok())
        .collect();
    assert_eq!(open.len(), 4, "binance bars and quotes, yahoo, news");

    let (_dir, mut h) = data_page_over(open);
    // The markets too: the open venue's market must not carry the closed kind's span.
    let text = all_text(&h);
    assert_eq!(text[row(&text, "BTCUSDT")].matches(SPAN).count(), 2, "bars and quotes only");
    pick(&mut h, "yahoo");
    let text = all_text(&h);
    for hidden in ["tardis", "databento", "alpaca", "exec_fill", "Admins"] {
        assert!(
            !text.iter().any(|t| t.contains(hidden)),
            "a non-admin's page names {hidden:?}; rendered: {text:?}"
        );
    }
    for shown in ["binance", "yahoo", "news"] {
        row(&text, shown);
    }

    let (_dir, h) = data_page_over(admin_answer());
    let text = all_text(&h);
    for shown in ["tardis", "databento", "alpaca"] {
        row(&text, shown);
    }
}

/// **A refused scan is disclosed, never rendered as an empty store**, and the control: a store that
/// answered and holds nothing keeps its own words and says nothing of a failure.
#[test]
fn a_refused_inventory_scan_is_disclosed_on_the_page_not_rendered_as_an_empty_store() {
    let dir = tempfile::tempdir().expect("temp dir");
    let refusing: Arc<dyn HistoryStore + Send + Sync> = Arc::new(RefusingCatalogStore);
    let st = page_state(&refusing, &dir, StudioPage::Data, StudioChatApiKeys::default());
    let mut h = harness_over(st);
    settle(&mut h);
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t.contains("Inventory scan failed")),
        "a refused scan must say so; rendered: {text:?}"
    );
    assert!(
        !text.iter().any(|t| t.contains("No historical data in this store")),
        "a refused scan must not wear the empty-store costume; rendered: {text:?}"
    );
    assert!(has_button(&h, "Import CSV…"), "the import stays reachable over a failed scan");

    let (dir, store) = empty_store();
    let mut h =
        harness_over(page_state(&store, &dir, StudioPage::Data, StudioChatApiKeys::default()));
    settle(&mut h);
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t.contains("No historical data in this store")),
        "an empty store keeps its own words; rendered: {text:?}"
    );
    assert!(
        !text.iter().any(|t| t.contains("scan failed")),
        "nothing failed here; rendered: {text:?}"
    );
}

/// **Coverage per bar size and kind, tick lanes included**: the first venue's markets are listed when the
/// page opens, a market's row carrying the span of its bars AND of its quote ticks; a click on a
/// provider's row lists that provider's markets in their place.
#[test]
fn a_sources_markets_show_each_series_span_and_a_click_picks_another_source() {
    let (_dir, mut h) = data_page_over(admin_answer());
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Markets of alpaca"), "the first venue's; rendered: {text:?}");

    pick(&mut h, "binance");
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Markets of binance"), "rendered: {text:?}");
    // The account kind is the store's too, and an admin's answer carries it: three series, three spans.
    let market = &text[row(&text, "BTCUSDT")];
    assert_eq!(market.matches(SPAN).count(), 3, "bars, quotes, fills: {market:?}");

    pick(&mut h, "yahoo");
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Markets of yahoo"), "rendered: {text:?}");
    assert!(text[row(&text, "MSFT")].contains(SPAN), "rendered: {text:?}");

    // A feed holds collectors: its card never says "Markets".
    pick(&mut h, "news");
    let text = all_text(&h);
    assert!(text.iter().any(|t| t == "Collectors of news"), "rendered: {text:?}");
    assert!(!text.iter().any(|t| t.starts_with("Markets of ")), "rendered: {text:?}");
}

/// Click the row of the source `word` in its table.
fn pick(h: &mut Harness<'static, StudioState>, word: &str) {
    {
        let opens = format!("{word} ");
        let rows = nodes(h, |n| n.accesskit_node().label().is_some_and(|l| l.starts_with(&opens)));
        assert_eq!(rows.len(), 1, "{word}'s row");
        rows[0].click();
    }
    settle(h);
}

/// **The CSV import is reachable from the page**: its button opens the form in place.
#[test]
fn the_import_csv_form_opens_on_the_page() {
    let (_dir, mut h) = data_page_over(admin_answer());
    assert!(!all_text(&h).iter().any(|t| t.contains("Preview to read the file's columns")));
    button(&h, "Import CSV…").click();
    settle(&mut h);
    let text = all_text(&h);
    assert!(
        text.iter().any(|t| t.contains("Preview to read the file's columns")),
        "the form; rendered: {text:?}"
    );
}
