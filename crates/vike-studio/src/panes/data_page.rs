//! The Data page of the Studio's pages shell: every source the data store answered, in three tables that
//! never mix (the owner's rule of 2026-11-28): the VENUES, the DATA PROVIDERS that are no venue (`yahoo`,
//! `tardis`, `databento`, `sec`) and the FEEDS of text (`news`, the economic calendar, a prediction market's
//! rules). Under them, the picked source's markets with the first and last stored day of each bar size and
//! data kind, tick lanes included, and the Import CSV form (`crate::panes::csv_upload`) behind its button.
//!
//! The page draws [`StudioDataBrowserPane`]'s walk, the one the classic Data pane draws, so both shells
//! show one answer and the page keeps nothing of its own but which source is picked. Which table a source
//! stands in is its store word's vocabulary ([`StudioDataSourceGroup::of`], over `vike_model::SeriesOrigin`),
//! never a list written here.
//!
//! ⚠ **The page lists what it was answered and nothing else.** A source the store holds nothing of is not a
//! row, and there is no roster of "sources that exist": the series a connection may not see (the closed
//! providers and the account kinds) are cut by the datahub before its answer leaves
//! (`crates/vike-datahub/src/server/backtester_view.rs`'s `answer`), so a row drawn from a list of this
//! file's own would name to a non-admin exactly what the server hid.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::hash::Hash;

use vike_data_manager::{DataManagerInventorySeries, DataManagerInventoryVenue};
use vike_marketdata::interval::interval_ms;
use vike_model::time::epoch_ms_to_utc_date;
use vike_model::{DataProvider, SeriesOrigin, StoreKindId};
use vike_ui_theme::components::button::ThemeButtonAction;
use vike_ui_theme::components::input::{self, ThemeInputField};
use vike_ui_theme::components::state::{self, ThemeEmptyPane};
use vike_ui_theme::components::table::{ThemeTableColumn, ThemeTableResponse, data_table};
use vike_ui_theme::components::{ThemeTokens, card};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::space;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::studio;
use vike_utility::bytes::iec_bytes;

use super::data_browser::StudioDataBrowserPane;
use super::home::{heading, quiet};

/// The page's first line.
const DATA_PAGE_INTRO: &str = "Everything this Studio's data store holds, as the store answered it. A \
     backtest reads its bars and ticks from here.";

/// The page over a store that answered and holds nothing.
pub(crate) const DATA_PAGE_EMPTY: &str = "No historical data in this store yet. Backfill history (the Data \
     Manager's Backfill, or vike-backfill), then Refresh.";

/// The page over a store whose inventory could not be read, before the store's own reason.
pub(crate) const DATA_PAGE_SCAN_FAILED: &str = "Inventory scan failed";

/// What to do about a failed scan.
const DATA_PAGE_SCAN_ADVICE: &str =
    "Fix the store (a remote datahub: is the server up?), then Refresh.";

/// A table of a group the store holds nothing of.
const NOTHING_STORED: &str = "Nothing stored.";

/// A cell with nothing to say: the market holds no such series, or the series holds no row.
const NO_VALUE: &str = "–";

/// Which of the three vocabularies a source belongs to. They never share a word
/// (`crates/vike-model/src/data_sources/mod.rs`'s module doc), so a source stands in exactly one table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioDataSourceGroup {
    /// A venue: a place that trades, delivering its own data.
    Venue,
    /// A provider of market data that is no venue.
    Provider,
    /// A feed of text: neither market data nor a venue.
    Feed,
}

impl StudioDataSourceGroup {
    /// The tables, in the page's order.
    pub(crate) const ALL: [StudioDataSourceGroup; 3] = [
        StudioDataSourceGroup::Venue,
        StudioDataSourceGroup::Provider,
        StudioDataSourceGroup::Feed,
    ];

    /// The group of the store's `venue=` word `word`; `None` for a word of no vocabulary, which the walk
    /// never answers (its words are `SeriesOrigin`'s own, `vike_data_manager::build_inventory_tree`).
    /// Exhaustive over the providers: a new one is a decision here, never a venue by default.
    pub(crate) fn of(word: &str) -> Option<StudioDataSourceGroup> {
        Some(match SeriesOrigin::from_word(word)? {
            SeriesOrigin::Data(DataProvider::Venue(_)) => StudioDataSourceGroup::Venue,
            SeriesOrigin::Data(
                DataProvider::Yahoo
                | DataProvider::Tardis
                | DataProvider::Databento
                | DataProvider::Sec
                | DataProvider::Synthetic
                | DataProvider::Nse,
            ) => StudioDataSourceGroup::Provider,
            SeriesOrigin::Feed(_) => StudioDataSourceGroup::Feed,
        })
    }

    /// The table's heading.
    pub(crate) fn heading(self) -> &'static str {
        match self {
            StudioDataSourceGroup::Venue => "Venues",
            StudioDataSourceGroup::Provider => "Data providers",
            StudioDataSourceGroup::Feed => "Feeds",
        }
    }

    /// What the group is, under its heading.
    fn caption(self) -> &'static str {
        match self {
            StudioDataSourceGroup::Venue => "Where a strategy trades. Each keeps its own data.",
            StudioDataSourceGroup::Provider => {
                "Market data from a source that is not a venue. Data a provider adds to a venue's own \
                 series (data.vike.io for Hyperliquid and Polymarket) is listed with that venue."
            }
            StudioDataSourceGroup::Feed => {
                "Text, not market data: news, the economic calendar, a prediction market's rules, the \
                 text of SEC filings. A company's figures from its filings are the data provider sec."
            }
        }
    }

    /// What a source of the group holds, one and many: a venue's and a provider's markets, a feed's
    /// collectors (a feed has no market: its series are kept per collector, `rss`, `forexfactory`).
    fn held(self) -> (&'static str, &'static str) {
        match self {
            StudioDataSourceGroup::Venue | StudioDataSourceGroup::Provider => ("Market", "Markets"),
            StudioDataSourceGroup::Feed => ("Collector", "Collectors"),
        }
    }

    /// The first column's title: what one row is.
    fn column(self) -> &'static str {
        match self {
            StudioDataSourceGroup::Venue => "Venue",
            StudioDataSourceGroup::Provider => "Data provider",
            StudioDataSourceGroup::Feed => "Feed",
        }
    }
}

/// The sources of `tree` that stand in `group`'s table, in the walk's order.
pub(crate) fn sources_of(
    tree: &[DataManagerInventoryVenue],
    group: StudioDataSourceGroup,
) -> Vec<&DataManagerInventoryVenue> {
    tree.iter().filter(|s| StudioDataSourceGroup::of(&s.venue) == Some(group)).collect()
}

/// The source whose markets are listed: `picked` while the walk still answers it, else the first row of
/// the first table that has one.
fn chosen_source<'a>(
    tree: &'a [DataManagerInventoryVenue],
    picked: Option<&str>,
) -> Option<&'a DataManagerInventoryVenue> {
    let listed = |s: &&DataManagerInventoryVenue| StudioDataSourceGroup::of(&s.venue).is_some();
    tree.iter().filter(listed).find(|s| Some(s.venue.as_str()) == picked).or_else(|| {
        StudioDataSourceGroup::ALL
            .into_iter()
            .find_map(|group| sources_of(tree, group).into_iter().next())
    })
}

/// One column of the markets table, ordered as the table shows them: the bar sizes first, shortest first,
/// then the other kinds by their word. The fields: not bars, the bar step in ms, the kind, the interval
/// and the `source=` lane.
type CoverageColumn<'a> = (bool, i64, StoreKindId, Option<&'a str>, Option<&'a str>);

/// The column `series` is shown in.
fn coverage_column(series: &DataManagerInventorySeries) -> CoverageColumn<'_> {
    let interval = series.interval.as_deref();
    (
        series.kind != StoreKindId::Bar,
        interval.and_then(interval_ms).unwrap_or(i64::MAX),
        series.kind,
        interval,
        series.source.as_deref(),
    )
}

/// A column's title: `1h bars`, a kind's word (`quote`, `trade`), and the lane where one is recorded.
fn coverage_title(&(_, _, kind, interval, lane): &CoverageColumn<'_>) -> String {
    let words = match (kind, interval) {
        (StoreKindId::Bar, Some(interval)) => format!("{interval} bars"),
        (_, Some(interval)) => format!("{kind} {interval}"),
        (_, None) => kind.to_string(),
    };
    match lane {
        Some(lane) => format!("{words} ({lane})"),
        None => words,
    }
}

/// A UTC day of a subtree that holds `rows` rows; a dash for one that holds none.
///
/// A stamp of `0` is no stamp (rows a writer left unstamped, which the rollup's first stamp skips), so it
/// is a dash too, never 1970-01-01.
fn day(rows: u64, ms: i64) -> String {
    if rows == 0 || ms == 0 { NO_VALUE.to_string() } else { epoch_ms_to_utc_date(ms) }
}

/// A series' first and last stored UTC day; an end it holds no stamp of is a dash ([`day`]).
fn span_words(series: &DataManagerInventorySeries) -> String {
    let coverage = &series.coverage;
    if coverage.rows == 0 || (coverage.first_timestamp, coverage.last_timestamp) == (0, 0) {
        return NO_VALUE.to_string();
    }
    format!(
        "{} to {}",
        day(coverage.rows, coverage.first_timestamp),
        day(coverage.rows, coverage.last_timestamp)
    )
}

/// A column of words: a row's name.
fn name_column(title: &str) -> ThemeTableColumn<'_> {
    ThemeTableColumn {
        title,
        weight: studio::DATA_PAGE_NAME_WEIGHT,
        min_w: studio::DATA_PAGE_NAME_MIN_WIDTH,
        numeric: false,
    }
}

/// A column of one figure: a count, a size, a day.
fn figure_column(title: &str) -> ThemeTableColumn<'_> {
    ThemeTableColumn {
        title,
        weight: studio::DATA_PAGE_FIGURE_WEIGHT,
        min_w: studio::DATA_PAGE_FIGURE_MIN_WIDTH,
        numeric: true,
    }
}

/// A column of two days: a series' span.
fn span_column(title: &str) -> ThemeTableColumn<'_> {
    ThemeTableColumn {
        title,
        weight: studio::DATA_PAGE_NAME_WEIGHT,
        min_w: studio::DATA_PAGE_SPAN_MIN_WIDTH,
        numeric: true,
    }
}

/// The kit's table inside the page: it scrolls sideways once its columns' minimums exceed the card, and is
/// never taller than the page's own viewport, so a store of thousands of markets lays out the rows in view.
fn page_table(
    ui: &mut egui::Ui,
    id: impl Hash + Debug,
    columns: &[ThemeTableColumn<'_>],
    rows: usize,
    selected: Option<usize>,
    cell: impl FnMut(usize, usize) -> String,
) -> ThemeTableResponse {
    let narrowest: f32 = columns.iter().map(|column| column.min_w).sum();
    let width = ui.available_width().max(narrowest);
    let tallest = ui.clip_rect().height();
    egui::ScrollArea::horizontal()
        .id_salt(("studio-data-page-wide", &id))
        .show(ui, |ui| {
            ui.set_max_width(width);
            ui.set_max_height(tallest);
            data_table(ui, &id, columns, rows, selected, cell)
        })
        .inner
}

/// One table of sources: a row per source with its markets, series, size and stored span. Answers the row
/// clicked.
fn sources_table(
    ui: &mut egui::Ui,
    group: StudioDataSourceGroup,
    sources: &[&DataManagerInventoryVenue],
    chosen: Option<&str>,
) -> Option<usize> {
    let columns = [
        name_column(group.column()),
        figure_column(group.held().1),
        figure_column("Series"),
        figure_column("Size"),
        figure_column("From"),
        figure_column("To"),
    ];
    let selected = sources.iter().position(|s| Some(s.venue.as_str()) == chosen);
    let id = ("studio-data-sources", group.heading());
    page_table(ui, id, &columns, sources.len(), selected, |row, column| {
        let source = sources[row];
        let total = &source.total;
        match column {
            0 => source.venue.clone(),
            1 => source.symbols.len().to_string(),
            2 => total.series.to_string(),
            3 => iec_bytes(total.bytes),
            4 => day(total.rows, total.first_timestamp),
            _ => day(total.rows, total.last_timestamp),
        }
    })
    .clicked
}

/// The picked source's markets: a row per market, a column per bar size and data kind it holds anywhere
/// (each cell that series' first and last stored day), the market's size last.
fn markets_table(ui: &mut egui::Ui, source: &DataManagerInventoryVenue, search: &mut String) {
    let tk = ThemeTokens::of(ui.ctx());
    // A feed holds collectors, never markets; the picked source is always one of a table.
    let group = StudioDataSourceGroup::of(&source.venue).unwrap_or(StudioDataSourceGroup::Venue);
    let (one, many) = group.held();
    heading(ui, &format!("{many} of {}", source.venue));
    quiet(ui, "The first and the last stored day (UTC) of each bar size and data kind.");
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Search")
                .font(tk.font(ThemeTextRole::Caption))
                .color(tk.theme.text_tertiary),
        );
        input::text(ui, search, ThemeInputField { hint: "name", ..ThemeInputField::default() });
    });
    let kinds: BTreeSet<CoverageColumn<'_>> =
        source.symbols.iter().flat_map(|market| &market.series).map(coverage_column).collect();
    let kinds: Vec<CoverageColumn<'_>> = kinds.into_iter().collect();
    let titles: Vec<String> = kinds.iter().map(coverage_title).collect();
    let mut columns = vec![name_column(one)];
    columns.extend(titles.iter().map(|title| span_column(title)));
    columns.push(figure_column("Size"));
    let query = search.trim().to_lowercase();
    let markets: Vec<_> = source
        .symbols
        .iter()
        .filter(|market| query.is_empty() || market.symbol.to_lowercase().contains(&query))
        .collect();
    if markets.is_empty() {
        quiet(ui, "Nothing matches the search.");
        return;
    }
    let size = columns.len() - 1;
    page_table(ui, "studio-data-markets", &columns, markets.len(), None, |row, column| {
        let market = markets[row];
        if column == 0 {
            return market.symbol.clone();
        }
        if column == size {
            return iec_bytes(market.total.bytes);
        }
        market
            .series
            .iter()
            .find(|series| coverage_column(series) == kinds[column - 1])
            .map_or_else(|| NO_VALUE.to_string(), span_words)
    });
}

impl StudioDataBrowserPane {
    /// The Data page. `upload_to` is the datahub the Import CSV form sends to (`None`: the Studio reads
    /// none) and `scanning` whether a walk of the store is on its way. Answers whether Refresh was pressed;
    /// the form's request is taken by the shell, as in the classic pane ([`Self::ui`]).
    pub(crate) fn page_ui(
        &mut self,
        ui: &mut egui::Ui,
        upload_to: Option<&str>,
        scanning: bool,
    ) -> bool {
        quiet(ui, DATA_PAGE_INTRO);
        ui.add_space(space::SM);
        let mut refresh = false;
        ui.horizontal(|ui| {
            let words = if scanning { "Scanning…" } else { "Refresh" };
            let mut button = ThemeButtonAction::secondary((icons::REFRESH, words));
            if scanning {
                button = button.disabled_because(
                    "Reading the store's catalog… (a remote store answers over the network)",
                );
            }
            refresh = ui.add(button).on_hover_text("Read the store's catalog again").clicked();
            self.import.toggle_ui(ui);
        });
        if self.import.open {
            ui.add_space(space::SM);
            card::card(ui, |ui| {
                // The form is laid out for the tools panel: at the page's width its fields would run on.
                ui.vertical(|ui| {
                    ui.set_max_width(studio::TOOLS_PANEL_WIDTH);
                    self.import.form_ui(ui, upload_to);
                });
            });
        }
        ui.add_space(space::LG);
        // A failed scan never wears the empty store's words: over a remote store it is "the server went
        // away", which a backfill does not fix.
        if let Some(why) = &self.error {
            let words = format!("{DATA_PAGE_SCAN_FAILED}: {why}\n\n{DATA_PAGE_SCAN_ADVICE}");
            state::view(ui, ThemeEmptyPane::Unreachable(&words));
            return refresh;
        }
        if self.tree.is_empty() {
            state::view(ui, ThemeEmptyPane::Empty(DATA_PAGE_EMPTY));
            return refresh;
        }
        let Self { tree, search, page_source, .. } = self;
        let tree: &[DataManagerInventoryVenue] = tree;
        let chosen = chosen_source(tree, page_source.as_deref());
        for group in StudioDataSourceGroup::ALL {
            let sources = sources_of(tree, group);
            card::card(ui, |ui| {
                heading(ui, group.heading());
                quiet(ui, group.caption());
                if sources.is_empty() {
                    quiet(ui, NOTHING_STORED);
                    return;
                }
                let chosen = chosen.map(|source| source.venue.as_str());
                if let Some(row) = sources_table(ui, group, &sources, chosen) {
                    *page_source = Some(sources[row].venue.clone());
                }
            });
            ui.add_space(space::LG);
        }
        if let Some(source) = chosen {
            card::card(ui, |ui| markets_table(ui, source, search));
        }
        refresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_data::{SeriesCoverage, SeriesId};
    use vike_data_manager::build_inventory_tree;
    use vike_marketdata::interval::{BarInterval, TimeUnit};
    use vike_model::{Feed, Venue};

    fn series(
        kind: StoreKindId,
        origin: SeriesOrigin,
        symbol: &str,
        interval: Option<BarInterval>,
    ) -> (SeriesId, SeriesCoverage) {
        let coverage = SeriesCoverage { rows: 1, ..SeriesCoverage::default() };
        (SeriesId::per_symbol(kind, origin, symbol, interval), coverage)
    }

    fn bars(count: u32, unit: TimeUnit) -> Option<BarInterval> {
        Some(BarInterval::Time { count, unit })
    }

    /// **A data provider is never a venue, and a feed is neither**, for every word of the three rosters:
    /// the venues', the providers that are no venue, the feeds'. A word of no roster stands in no table.
    #[test]
    fn every_word_of_the_three_vocabularies_stands_in_its_own_table() {
        for venue in Venue::ALL {
            let group = StudioDataSourceGroup::of(venue.word());
            assert_eq!(group, Some(StudioDataSourceGroup::Venue), "{}", venue.word());
        }
        for provider in DataProvider::OTHERS {
            let group = StudioDataSourceGroup::of(provider.word());
            assert_eq!(group, Some(StudioDataSourceGroup::Provider), "{}", provider.word());
        }
        for feed in Feed::ALL {
            let group = StudioDataSourceGroup::of(feed.word());
            assert_eq!(group, Some(StudioDataSourceGroup::Feed), "{}", feed.word());
        }
        assert_eq!(StudioDataSourceGroup::of("nowhere"), None);
    }

    /// The tables split one walk: each source is in exactly one, and the markets listed first are the
    /// first venue's until another source is picked; a pick the next walk no longer answers falls back.
    #[test]
    fn one_walk_splits_into_the_three_tables_and_the_first_venue_is_listed() {
        let tree = build_inventory_tree(vec![
            series(
                StoreKindId::Bar,
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                bars(1, TimeUnit::Hour),
            ),
            series(
                StoreKindId::Bar,
                SeriesOrigin::Data(DataProvider::Yahoo),
                "AAPL",
                bars(1, TimeUnit::Day),
            ),
            series(StoreKindId::Trade, SeriesOrigin::Data(DataProvider::Tardis), "BTCUSDT", None),
            series(StoreKindId::Text, SeriesOrigin::Feed(Feed::News), "rss", None),
        ]);
        let words = |group| -> Vec<&str> {
            sources_of(&tree, group).into_iter().map(|s| s.venue.as_str()).collect()
        };
        assert_eq!(words(StudioDataSourceGroup::Venue), ["binance"]);
        assert_eq!(words(StudioDataSourceGroup::Provider), ["tardis", "yahoo"]);
        assert_eq!(words(StudioDataSourceGroup::Feed), ["news"]);
        let chosen = |picked| chosen_source(&tree, picked).map(|s| s.venue.as_str());
        assert_eq!(chosen(None), Some("binance"));
        assert_eq!(chosen(Some("yahoo")), Some("yahoo"));
        assert_eq!(chosen(Some("databento")), Some("binance"), "a source no longer answered");
        assert_eq!(chosen_source(&[], None), None);
    }

    /// The markets table's columns: bar sizes by their length (not by their spelling, where `15m` sorts
    /// before `1m`), then the tick lanes, each titled in the store's words.
    #[test]
    fn coverage_columns_run_from_the_shortest_bar_to_the_tick_lanes() {
        let venue = SeriesOrigin::venue(Venue::Binance);
        let tree = build_inventory_tree(vec![
            series(StoreKindId::Trade, venue, "BTCUSDT", None),
            series(StoreKindId::Bar, venue, "BTCUSDT", bars(1, TimeUnit::Day)),
            series(StoreKindId::Bar, venue, "BTCUSDT", bars(15, TimeUnit::Minute)),
            series(StoreKindId::Bar, venue, "ETHUSDT", bars(1, TimeUnit::Minute)),
            series(StoreKindId::Quote, venue, "ETHUSDT", None),
        ]);
        let kinds: BTreeSet<CoverageColumn<'_>> =
            tree[0].symbols.iter().flat_map(|m| &m.series).map(coverage_column).collect();
        let titles: Vec<String> = kinds.iter().map(coverage_title).collect();
        assert_eq!(titles, ["1m bars", "15m bars", "1d bars", "quote", "trade"]);
    }

    /// A series' span reads as its two UTC days, and one with no row as a dash, never as 1970.
    #[test]
    fn a_span_is_two_utc_days_and_an_empty_series_a_dash() {
        let (_, mut coverage) =
            series(StoreKindId::Trade, SeriesOrigin::venue(Venue::Binance), "X", None);
        coverage.first_timestamp = 1_767_225_600_000;
        coverage.last_timestamp = 1_767_312_000_000;
        let mut held = DataManagerInventorySeries {
            kind: StoreKindId::Trade,
            interval: None,
            source: None,
            coverage,
        };
        assert_eq!(span_words(&held), "2026-01-01 to 2026-01-02");
        held.coverage.rows = 0;
        assert_eq!(span_words(&held), NO_VALUE);
    }
}
