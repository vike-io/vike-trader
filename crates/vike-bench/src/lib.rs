//! **The measurements' shared pieces.** `compare/` (the Performance page's test of vike against other backtest
//! engines, its `README.md`) reads the bars of a data set's CSV, the fills hash every engine prints so that
//! `compare/check.py` can hold each to the same trades, and the switch a run under `perf stat --control` turns its
//! counting on and off with at its timers; the engine's benches (`benches/`) mount their strategy through
//! [`mount_of`]. Nothing here is a law of the product: a bench calls the product's own functions, never a copy of one.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};

use sha2::{Digest, Sha256};
use vike_core::{LiveBroker, Mount};
use vike_data::csv_bars::{CsvBarsColumns, CsvBarsFormat, decode_bars};
use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, Strategy, Venue};

/// One fill as every engine of `compare/` lists it: the bar it filled on (its index in the data set), `+1` a buy or
/// `-1` a sell, its size and its price.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub bar: usize,
    pub side: i8,
    pub size: f64,
    pub price: f64,
}

/// The first 8 hex digits of the sha256 over every fill's `(bar, side, size, price)` packed as Python's
/// `struct.pack("<qbdd", …)` packs it (`compare/common/bench.py`'s `fills_hash`): equal hashes are equal fills, to
/// the last bit of every price.
pub fn fills_hash(fills: &[Fill]) -> String {
    let mut sha = Sha256::new();
    for f in fills {
        sha.update((f.bar as i64).to_le_bytes());
        sha.update(f.side.to_le_bytes());
        sha.update(f.size.to_le_bytes());
        sha.update(f.price.to_le_bytes());
    }
    sha.finalize()[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// `fills` in the order Python sorts its tuples (bar, side, size, price), a reversal as ONE fill: a close and an open
/// on the same bar, side and price merged into one of their summed size, as every engine of `compare/` lists it
/// (`compare/common/bench.py`'s `merge_reversals`).
pub fn merge_reversals(mut fills: Vec<Fill>) -> Vec<Fill> {
    fills.sort_by(|a, b| {
        (a.bar, a.side)
            .cmp(&(b.bar, b.side))
            .then(a.size.total_cmp(&b.size))
            .then(a.price.total_cmp(&b.price))
    });
    let mut merged: Vec<Fill> = Vec::with_capacity(fills.len());
    for f in fills {
        match merged.last_mut() {
            Some(m)
                if (m.bar, m.side) == (f.bar, f.side) && m.price.to_bits() == f.price.to_bits() =>
            {
                m.size += f.size
            }
            _ => merged.push(f),
        }
    }
    merged
}

/// `strategy` mounted on the `venue`/`symbol`/`interval` bar series as a bench mounts it: the venue's default account,
/// no extra legs, no controller id (the mount id is the derived `{venue}__{symbol}__{interval}`) and no underlying.
/// The shape `vike_core::testkit`'s `mount_of` builds for the suites, spelled here from `Mount`'s public fields because
/// that kit is behind `test-support`, which this crate never turns on.
pub fn mount_of(
    venue: Venue,
    symbol: &str,
    interval: &str,
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue,
        symbol: symbol.into(),
        interval: interval.into(),
        strategy: strategy.into(),
    }
}

/// The bars of a data set's CSV (`vike-trader data history export --format csv`), through the product's ONE CSV bar
/// decoder (`vike_data::csv_bars`, what a profile's `data.file` reads), in file order. The error is the read's or the
/// decoder's own; the bench that calls it names the file.
pub fn csv_bars(path: &str) -> Result<Vec<Bar>, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(path)?;
    Ok(decode_bars(&text, &CsvBarsColumns::Header, &CsvBarsFormat::default())?.bars)
}

/// The data set's ONE series in memory under the user's venue (`Venue::User`: a venue the core carries, with no
/// commission table and no instrument grid), what `vike_direct` hands `run_backtest`, so its bars are read before any
/// timer as every Python engine reads its CSV. Another series is empty; every other read is empty and every write
/// `Ok(0)` (`vike_data::hist_store_stubs!`'s `inert`). Not a product store, because none serves here:
/// `HistoryStoreSynthetic` holds the synthetic provider alone, which the core refuses as a venue, and
/// `HistoryStoreMemory` is behind `test-support`, which this crate never turns on.
pub struct HistoryStoreOneSeries {
    symbol: String,
    interval: BarInterval,
    bars: Vec<Bar>,
}

impl HistoryStoreOneSeries {
    /// `bars`, ts-ascending, as the user's venue's `symbol` at `interval`.
    pub fn new(symbol: &str, interval: BarInterval, bars: Vec<Bar>) -> Self {
        HistoryStoreOneSeries { symbol: symbol.to_string(), interval, bars }
    }
}

impl HistoryStore for HistoryStoreOneSeries {
    /// The series' bars in `range` (both ends included), ts-ascending.
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        if venue != SeriesOrigin::venue(Venue::User)
            || symbol != self.symbol
            || interval != self.interval
        {
            return Ok(Vec::new());
        }
        let within =
            |t: i64| range.start.is_none_or(|s| t >= s) && range.end.is_none_or(|e| t <= e);
        Ok(self.bars.iter().filter(|b| within(b.timestamp)).cloned().collect())
    }

    vike_data::hist_store_stubs!(inert: writes, scan_trades, scan_quotes, scan_book_updates,
        scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders);
}

/// The switch of a run under `perf stat -D -1 --control fifo:CTL,ACK` (`compare/common/run.py` starts one so): its
/// counter is off until [`Counter::on`] and [`Counter::off`] stops it, each answered by perf's `ack`. Opened with no
/// fifos it is a run nobody counts, and both are nothing.
pub struct Counter {
    fifos: Option<(File, BufReader<File>)>,
}

impl Counter {
    /// The switch on the fifos `(ctl, ack)` `perf stat --control` was started with; `None`: nothing counts.
    pub fn open(fifos: Option<(&str, &str)>) -> io::Result<Counter> {
        let fifos = match fifos {
            Some((ctl, ack)) => {
                Some((OpenOptions::new().write(true).open(ctl)?, BufReader::new(File::open(ack)?)))
            }
            None => None,
        };
        Ok(Counter { fifos })
    }

    /// Counting on, from here.
    pub fn on(&mut self) -> io::Result<()> {
        self.say("enable")
    }

    /// Counting off, from here.
    pub fn off(&mut self) -> io::Result<()> {
        self.say("disable")
    }

    /// `command` to perf, and its answer read: `InvalidData` when it is not `ack`.
    fn say(&mut self, command: &str) -> io::Result<()> {
        let Some((ctl, ack)) = self.fifos.as_mut() else { return Ok(()) };
        writeln!(ctl, "{command}")?;
        let mut answer = String::new();
        ack.read_line(&mut answer)?;
        if answer.trim_end() == "ack" { Ok(()) } else { Err(io::ErrorKind::InvalidData.into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(bar: usize, side: i8, size: f64, price: f64) -> Fill {
        Fill { bar, side, size, price }
    }

    #[test]
    fn the_fills_hash_is_pythons() {
        // python: struct.pack("<qbdd", ...) of these three, sha256, first 8 hex digits
        let fills = [fill(0, 1, 1.0, 100.0), fill(5, -1, 2.0, 101.5), fill(9, 1, 1.0, 99.25)];
        assert_eq!(fills_hash(&fills), "f010eae6");
    }

    #[test]
    fn a_reversal_is_one_fill() {
        let fills = vec![
            fill(9, 1, 1.0, 99.0),
            fill(5, -1, 1.0, 101.5),
            fill(0, 1, 1.0, 100.0),
            fill(5, -1, 1.0, 101.5),
        ];
        let merged = merge_reversals(fills);
        assert_eq!(
            merged,
            [fill(0, 1, 1.0, 100.0), fill(5, -1, 2.0, 101.5), fill(9, 1, 1.0, 99.0)]
        );
    }

    #[test]
    fn the_one_series_answers_its_range_with_both_ends() {
        use vike_marketdata::interval::TimeUnit;
        let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
        let bars = (0..4).map(|i| Bar::ohlcv(i * 60_000, 1.0, 1.0, 1.0, 1.0, 1.0)).collect();
        let store = HistoryStoreOneSeries::new("BTCUSDT", minute, bars);
        let user = SeriesOrigin::venue(Venue::User);
        let read = |venue, symbol| {
            store.load_bars(venue, symbol, minute, TimestampRange::of(60_000, 120_000))
        };
        let got: Vec<i64> = read(user, "BTCUSDT").unwrap().iter().map(|b| b.timestamp).collect();
        assert_eq!(got, [60_000, 120_000]);
        assert!(read(user, "ETHUSDT").unwrap().is_empty());
        assert!(read(SeriesOrigin::venue(Venue::Binance), "BTCUSDT").unwrap().is_empty());
    }
}
