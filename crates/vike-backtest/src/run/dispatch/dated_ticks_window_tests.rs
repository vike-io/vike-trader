//! [`DatedTicksWindow`] and `dated_ticks` over it, on a real store: the window answers every UTC day as the per-day
//! read does (a tick that changes inside the run, a slot with no record, a record that starts mid-window, an ask
//! outside the window), and a run asks the store once a slot where the scan is served, day by day where it is not.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_model::{MS_PER_DAY, SeriesOrigin, SymbolProperties, Venue};
use vike_store::HistoryStoreDataFusion;

use super::super::dated_ticks;
use super::DatedTicksWindow;
use crate::run::profile::ProfileBacktest;

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);
/// A slot whose tick changes inside the window, once at a day's very start.
const CHANGES: &str = "BTCUSDT";
/// A slot with no record.
const NONE: &str = "ETHUSDT";
/// A slot whose only record starts mid-window.
const STARTS: &str = "SOLUSDT";
const SLOTS: [&str; 3] = [CHANGES, NONE, STARTS];
/// The run's last day: its profile's `to` is this day's start.
const LAST_DAY: i64 = 30;

fn record(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, ..Default::default() }
}

/// The three slots' tapes, each record its own commit (its own part).
fn tapes(dir: &std::path::Path) -> Arc<HistoryStoreDataFusion> {
    let store = HistoryStoreDataFusion::open(dir).unwrap();
    for row in [
        (MS_PER_DAY - 1, record(0.1)),
        (10 * MS_PER_DAY + 3_600_000, record(0.05)),
        (20 * MS_PER_DAY, record(0.01)),
    ] {
        store.append_symbol_properties(VENUE, CHANGES, &[row], None).unwrap();
    }
    store
        .append_symbol_properties(VENUE, STARTS, &[(15 * MS_PER_DAY + 1, record(0.5))], None)
        .unwrap();
    Arc::new(store)
}

/// `inner`'s properties reads, each counted; `served: false` refuses the scan as a datahub older than it does.
struct Asks {
    inner: Arc<HistoryStoreDataFusion>,
    served: bool,
    scans: AtomicUsize,
    as_of: AtomicUsize,
}

fn asks(inner: &Arc<HistoryStoreDataFusion>, served: bool) -> Arc<Asks> {
    let (scans, as_of) = (AtomicUsize::new(0), AtomicUsize::new(0));
    Arc::new(Asks { inner: Arc::clone(inner), served, scans, as_of })
}

impl Asks {
    fn counts(&self) -> (usize, usize) {
        (self.scans.load(Ordering::Relaxed), self.as_of.load(Ordering::Relaxed))
    }
}

impl HistoryStore for Asks {
    fn scan_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, HistoryStoreError> {
        self.scans.fetch_add(1, Ordering::Relaxed);
        if !self.served {
            let why = "scan_symbol_properties: this datahub predates the properties scan";
            return Err(HistoryStoreError::Unsupported(why.into()));
        }
        self.inner.scan_symbol_properties(venue, symbol, range)
    }
    fn properties_as_of(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ts: i64,
    ) -> Result<Option<SymbolProperties>, HistoryStoreError> {
        self.as_of.fetch_add(1, Ordering::Relaxed);
        self.inner.properties_as_of(venue, symbol, ts)
    }
    vike_data::hist_store_stubs!(inert: writes, load_bars, scan_quotes, scan_trades, scan_book_updates,
        scan_equity, scan_exec_fills, scan_exec_orders);
}

/// A run of the three slots from day 0 to [`LAST_DAY`] under `run.attach_dated_ticks` that does not snap.
fn profile() -> ProfileBacktest {
    let toml = format!(
        r#"
[data]
venue = "binance"
symbols = ["{CHANGES}", "{NONE}", "{STARTS}"]
kind = "bar"
interval = "1d"
from = "0"
to = "{}"

[account]
initial_capital = 1000.0

[exchange]

[run]
attach_dated_ticks = true

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{CHANGES}"
"#,
        LAST_DAY * MS_PER_DAY
    );
    ProfileBacktest::from_toml_str(&toml).unwrap()
}

/// `store` as the run's seam.
fn seam(store: &Arc<Asks>) -> Arc<dyn HistoryStore + Send + Sync> {
    Arc::clone(store) as Arc<dyn HistoryStore + Send + Sync>
}

/// **The window answers every day as the per-day read does**, bit for bit, for each slot: asked from day 2 (the
/// window's start) to the profile's last day, then past it and before the window, which the store answers.
#[test]
fn the_scan_answers_every_day_as_the_day_by_day_read_does() {
    let dir = tempfile::tempdir().unwrap();
    let tapes = tapes(dir.path());
    let (scanned, daily) = (asks(&tapes, true), asks(&tapes, false));
    let (profile, error) = (profile(), Arc::default());
    let series = profile.data.resolved_series();
    let by_scan = dated_ticks(&profile, &seam(&scanned), &series, &error).expect("does not snap");
    let by_day = dated_ticks(&profile, &seam(&daily), &series, &error).expect("does not snap");
    let bits = |tick: Option<f64>| tick.map(f64::to_bits);
    let days: Vec<i64> = (2..=LAST_DAY).chain([LAST_DAY + 1, 0, 1]).collect();
    for slot in SLOTS {
        for &day in &days {
            let ts = day * MS_PER_DAY;
            let want = tapes.properties_as_of(VENUE, slot, ts).unwrap().map(|p| p.tick_size);
            assert_eq!(bits(by_scan(slot, ts)), bits(want), "{slot} on day {day}, by the scan");
            assert_eq!(bits(by_day(slot, ts)), bits(want), "{slot} on day {day}, day by day");
        }
    }
    assert!(error.get().is_none(), "{error:?}");
    // The answers are the tapes' (not a vacuous none), and the scan made them: one a slot.
    let tick = |slot, day| by_scan(slot, day * MS_PER_DAY);
    assert_eq!(
        [tick(CHANGES, 10), tick(CHANGES, 11), tick(CHANGES, 20)],
        [Some(0.1), Some(0.05), Some(0.01)]
    );
    assert_eq!([tick(STARTS, 15), tick(STARTS, 16), tick(NONE, 16)], [None, Some(0.5), None]);
    // A scan and the record at the window's start a slot, then one store read each for the three days outside the
    // window (31, past the profile's end; 0 and 1, before the first ask).
    assert_eq!(scanned.counts(), (3, 3 + 3 * 3));
}

/// **A run asks the store once a slot**: one scan and one record a slot where the scan is served, every day's
/// record (today's count) and one refused scan a slot where it is not.
#[test]
fn a_run_asks_once_a_slot_where_the_scan_is_served_and_day_by_day_where_not() {
    let dir = tempfile::tempdir().unwrap();
    let tapes = tapes(dir.path());
    let days = (LAST_DAY + 1) as usize;
    let profile = profile();
    let series = profile.data.resolved_series();
    for (served, want) in [(true, (3, 3)), (false, (3, 3 * days))] {
        let store = asks(&tapes, served);
        let error = Arc::default();
        let dated = dated_ticks(&profile, &seam(&store), &series, &error).expect("does not snap");
        for day in 0..=LAST_DAY {
            for slot in SLOTS {
                dated(slot, day * MS_PER_DAY);
            }
        }
        assert_eq!(store.counts(), want, "served: {served}");
        assert!(error.get().is_none(), "{error:?}");
    }
}

/// An open end reads to the series' end; an ask before the window's start is not the window's to answer.
#[test]
fn an_open_window_answers_past_its_last_record_and_nothing_before_its_start() {
    let dir = tempfile::tempdir().unwrap();
    let tapes = tapes(dir.path());
    let window = DatedTicksWindow::read(&*tapes, VENUE, CHANGES, 5 * MS_PER_DAY, None).unwrap();
    let window = window.expect("the store serves the scan");
    assert_eq!(window.tick_at(5 * MS_PER_DAY), Some(Some(0.1)), "the record in force at the start");
    assert_eq!(window.tick_at(20 * MS_PER_DAY - 1), Some(Some(0.05)));
    assert_eq!(
        window.tick_at(20 * MS_PER_DAY),
        Some(Some(0.01)),
        "a record at the very ms is in force"
    );
    assert_eq!(window.tick_at(i64::MAX), Some(Some(0.01)));
    assert_eq!(
        window.tick_at(5 * MS_PER_DAY - 1),
        None,
        "before the window: the store's to answer"
    );
}
