//! The shared `DataClientSink` doubles: `SinkCall`, `RecordingSink` and `NoopSink`.

use std::sync::Mutex;

use vike_marketdata::{Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, TickQuote, TickTrade};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord};

use crate::live::DataClientSink;

// ===================================================================================================
// Shared `DataClientSink` doubles (testing-arch Phase 4d).
// ===================================================================================================

/// One recorded [`DataClientSink`] call, with its full payload — what [`RecordingSink`] captures.
/// Structured (not pre-formatted) so a test can assert on exactly the fields it cares about via
/// the typed accessors, while [`RecordingSink::calls`] renders the canonical one-line form for
/// exact-sequence assertions.
#[derive(Debug, Clone)]
pub enum SinkCall {
    SeedBars {
        venue: String,
        symbol: String,
        interval: String,
        bars: Vec<Bar>,
    },
    CloseBar {
        venue: String,
        symbol: String,
        interval: String,
        bar: Bar,
    },
    FillBars {
        venue: String,
        symbol: String,
        interval: String,
        bars: Vec<Bar>,
    },
    FormingBar {
        venue: String,
        symbol: String,
        interval: String,
        bar: Bar,
    },
    MarkTick {
        venue: String,
        symbol: String,
        price: f64,
        timestamp: i64,
    },
    BarCloseTick {
        venue: String,
        symbol: String,
        price: f64,
        timestamp: i64,
    },
    L2Snapshot {
        venue: String,
        symbol: String,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        timestamp: i64,
    },
    Quote {
        venue: String,
        symbol: String,
        quote: TickQuote,
    },
    Trade {
        venue: String,
        symbol: String,
        trade: TickTrade,
    },
    Book {
        venue: String,
        symbol: String,
        book: L2Book,
    },
    BookUpdate {
        venue: String,
        symbol: String,
        update: L2BookUpdate,
    },
    StreamStatus {
        venue: String,
        symbol: String,
        stream: String,
        status: StreamStatus,
    },
    DataDelay {
        venue: String,
        symbol: String,
        stream: String,
        delay: StreamDelay,
    },
    Funding {
        venue: String,
        symbol: String,
        funding: FundingRate,
    },
}

impl std::fmt::Display for SinkCall {
    /// The canonical one-line form, the UNION of the formats the per-crate copies used (the
    /// bar-lane `verb(venue,symbol,…)` convention from `vike_data::live`'s original double, the
    /// tick-lane `verb:venue:symbol:…` convention at polymarket's richer field set) — so
    /// exact-sequence assertions read unchanged where they existed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SinkCall::SeedBars { venue, symbol, interval, bars } => {
                write!(f, "seed_bars({venue},{symbol},{interval},{})", bars.len())
            }
            SinkCall::CloseBar { venue, symbol, interval, bar } => {
                write!(f, "close_bar({venue},{symbol},{interval},{})", bar.close)
            }
            SinkCall::FillBars { venue, symbol, interval, bars } => {
                write!(f, "fill_bars({venue},{symbol},{interval},{})", bars.len())
            }
            SinkCall::FormingBar { venue, symbol, interval, bar } => {
                write!(f, "forming_bar({venue},{symbol},{interval},{})", bar.close)
            }
            SinkCall::MarkTick { venue, symbol, price: px, timestamp: ts } => {
                write!(f, "mark_tick({venue},{symbol},{px},{ts})")
            }
            SinkCall::BarCloseTick { venue, symbol, price: px, timestamp: ts } => {
                write!(f, "bar_close_tick({venue},{symbol},{px},{ts})")
            }
            SinkCall::L2Snapshot { venue, symbol, tick_size, bids, asks, timestamp: ts } => {
                write!(
                    f,
                    "l2_snapshot({venue},{symbol},{tick_size},{}b/{}a,{ts})",
                    bids.len(),
                    asks.len()
                )
            }
            SinkCall::Quote { venue, symbol, quote } => {
                write!(
                    f,
                    "quote:{venue}:{symbol}:{}/{}:{}x{}",
                    quote.bid, quote.ask, quote.bid_size, quote.ask_size
                )
            }
            SinkCall::Trade { venue, symbol, trade } => {
                write!(
                    f,
                    "trade:{venue}:{symbol}:{}/{}:maker={}",
                    trade.price, trade.size, trade.is_buyer_maker
                )
            }
            SinkCall::Book { venue, symbol, book } => {
                write!(f, "book:{venue}:{symbol}:{:?}", book.mid())
            }
            SinkCall::BookUpdate { venue, symbol, update } => {
                write!(
                    f,
                    "book_update:{venue}:{symbol}:{:?}:seq={}:bids={}:asks={}:local_ts_pos={}:tick={}",
                    update.kind,
                    update.sequence,
                    update.bids.len(),
                    update.asks.len(),
                    update.local_timestamp > 0,
                    update.tick_size,
                )
            }
            SinkCall::StreamStatus { venue, symbol, stream, status } => {
                write!(f, "stream_status:{venue}:{symbol}:{stream}:{status:?}")
            }
            SinkCall::DataDelay { venue, symbol, stream, delay } => {
                write!(f, "data_delay:{venue}:{symbol}:{stream}:{delay:?}")
            }
            SinkCall::Funding { venue, symbol, funding } => {
                write!(f, "funding:{venue}:{symbol}:{}:{:?}", funding.rate, funding.next_timestamp)
            }
        }
    }
}

/// The ONE shared capturing [`DataClientSink`] (testing-arch Phase 4d): records EVERY sink call —
/// full payloads, in delivery order — into a `Mutex<Vec<SinkCall>>`. Replaces the ~13 per-crate
/// inline copies (vike-data's own, the crypto bridges' `market_feed` test modules and smoke
/// tests, polymarket's scripted-pump tests, ctrader's `tests/common`).
///
/// Two assertion styles, covering the union of what those copies asserted:
/// - [`RecordingSink::calls`] — the canonical formatted strings ([`SinkCall`]'s `Display`), for
///   exact-emission-sequence assertions;
/// - the typed accessors ([`RecordingSink::quotes`], [`RecordingSink::trades`], …) — full
///   payloads for field-level assertions (ts threading, per-fill deltas, counts on live smokes).
#[derive(Default)]
pub struct RecordingSink {
    calls: Mutex<Vec<SinkCall>>,
}

impl RecordingSink {
    fn push(&self, call: SinkCall) {
        self.calls.lock().unwrap().push(call);
    }

    /// Every recorded call, in delivery order.
    pub fn recorded(&self) -> Vec<SinkCall> {
        self.calls.lock().unwrap().clone()
    }

    /// Every recorded call in the canonical one-line form (see [`SinkCall`]'s `Display`).
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.to_string()).collect()
    }

    /// Recorded `quote` calls: `(venue, symbol, quote)`, in order.
    pub fn quotes(&self) -> Vec<(String, String, TickQuote)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::Quote { venue, symbol, quote } => {
                    Some((venue.clone(), symbol.clone(), quote.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `trade` calls: `(venue, symbol, trade)`, in order.
    pub fn trades(&self) -> Vec<(String, String, TickTrade)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::Trade { venue, symbol, trade } => {
                    Some((venue.clone(), symbol.clone(), trade.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `book` calls: `(venue, symbol, book)`, in order.
    pub fn books(&self) -> Vec<(String, String, L2Book)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::Book { venue, symbol, book } => {
                    Some((venue.clone(), symbol.clone(), book.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `book_update` calls: `(venue, symbol, update)`, in order.
    pub fn book_updates(&self) -> Vec<(String, String, L2BookUpdate)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::BookUpdate { venue, symbol, update } => {
                    Some((venue.clone(), symbol.clone(), update.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `seed_bars` calls: `(venue, symbol, interval, bars)`, in order.
    pub fn seeded_bars(&self) -> Vec<(String, String, String, Vec<Bar>)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::SeedBars { venue, symbol, interval, bars } => {
                    Some((venue.clone(), symbol.clone(), interval.clone(), bars.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `forming_bar` calls: `(venue, symbol, interval, bar)`, in order.
    pub fn forming_bars(&self) -> Vec<(String, String, String, Bar)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::FormingBar { venue, symbol, interval, bar } => {
                    Some((venue.clone(), symbol.clone(), interval.clone(), bar.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `close_bar` calls: `(venue, symbol, interval, bar)`, in order.
    pub fn closed_bars(&self) -> Vec<(String, String, String, Bar)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::CloseBar { venue, symbol, interval, bar } => {
                    Some((venue.clone(), symbol.clone(), interval.clone(), bar.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `stream_status` calls: `(venue, symbol, stream, status)`, in order.
    pub fn stream_statuses(&self) -> Vec<(String, String, String, StreamStatus)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::StreamStatus { venue, symbol, stream, status } => {
                    Some((venue.clone(), symbol.clone(), stream.clone(), *status))
                }
                _ => None,
            })
            .collect()
    }

    /// [`Self::stream_statuses`] without the venue: `(symbol, stream, status)`, in order — what a
    /// one-venue client's tests read (the datahub and gatewayhub clients' feed suites).
    pub fn stream_statuses_by_symbol(&self) -> Vec<(String, String, StreamStatus)> {
        self.stream_statuses()
            .into_iter()
            .map(|(_, symbol, stream, status)| (symbol, stream, status))
            .collect()
    }

    /// Recorded `data_delay` calls: `(venue, symbol, stream, delay)`, in order.
    pub fn data_delays(&self) -> Vec<(String, String, String, StreamDelay)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::DataDelay { venue, symbol, stream, delay } => {
                    Some((venue.clone(), symbol.clone(), stream.clone(), *delay))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `funding` calls: `(venue, symbol, funding)`, in order.
    pub fn fundings(&self) -> Vec<(String, String, FundingRate)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::Funding { venue, symbol, funding } => {
                    Some((venue.clone(), symbol.clone(), funding.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Recorded `l2_snapshot` calls: `(venue, symbol, tick_size, bids, asks, ts)`, in order.
    #[expect(clippy::type_complexity)] // the verb's own signature, tuple-captured
    pub fn l2_snapshots(
        &self,
    ) -> Vec<(String, String, f64, Vec<L2BookLevel>, Vec<L2BookLevel>, i64)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                SinkCall::L2Snapshot { venue, symbol, tick_size, bids, asks, timestamp: ts } => {
                    Some((
                        venue.clone(),
                        symbol.clone(),
                        *tick_size,
                        bids.clone(),
                        asks.clone(),
                        *ts,
                    ))
                }
                _ => None,
            })
            .collect()
    }
}

impl DataClientSink for RecordingSink {
    // A bar call is recorded in its series' words, so a test asserts on the text it always read.
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.push(SinkCall::SeedBars {
            venue: key.instrument.venue.word().into(),
            symbol: key.instrument.symbol.as_str().into(),
            interval: key.interval.to_string(),
            bars,
        });
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.push(SinkCall::CloseBar {
            venue: key.instrument.venue.word().into(),
            symbol: key.instrument.symbol.as_str().into(),
            interval: key.interval.to_string(),
            bar,
        });
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.push(SinkCall::FillBars {
            venue: key.instrument.venue.word().into(),
            symbol: key.instrument.symbol.as_str().into(),
            interval: key.interval.to_string(),
            bars,
        });
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.push(SinkCall::FormingBar {
            venue: key.instrument.venue.word().into(),
            symbol: key.instrument.symbol.as_str().into(),
            interval: key.interval.to_string(),
            bar,
        });
    }
    // A tick call is recorded in its instrument's words too.
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.push(SinkCall::MarkTick {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            price: px,
            timestamp: ts,
        });
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.push(SinkCall::BarCloseTick {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            price: px,
            timestamp: ts,
        });
    }
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        self.push(SinkCall::L2Snapshot {
            venue: venue.into(),
            symbol: symbol.into(),
            tick_size,
            bids,
            asks,
            timestamp: ts,
        });
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.push(SinkCall::Quote {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            quote,
        });
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.push(SinkCall::Trade {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            trade,
        });
    }
    fn book(&self, key: InstrumentKey, book: std::sync::Arc<L2Book>) {
        // `SinkCall::Book` keeps an OWNED book so every existing reader (`books()`, the `Display`
        // rendering) is untouched; this test-double clone is off any hot path.
        self.push(SinkCall::Book {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            book: (*book).clone(),
        });
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.push(SinkCall::BookUpdate {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            update,
        });
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.push(SinkCall::StreamStatus {
            venue: venue.into(),
            symbol: symbol.into(),
            stream: stream.to_string(),
            status,
        });
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.push(SinkCall::DataDelay {
            venue: venue.into(),
            symbol: symbol.into(),
            stream: stream.to_string(),
            delay,
        });
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        self.push(SinkCall::Funding {
            venue: key.venue.word().into(),
            symbol: key.symbol.as_str().into(),
            funding,
        });
    }
}

/// A [`DataClientSink`] that does nothing — for tests that need a warm body (a feed/client
/// constructor argument) but never assert on delivered data.
pub struct NoopSink;

impl DataClientSink for NoopSink {
    fn seed_bars(&self, _key: SeriesKey, _bars: Vec<Bar>) {}
    fn close_bar(&self, _key: SeriesKey, _bar: Bar) {}
    fn forming_bar(&self, _key: SeriesKey, _bar: Bar) {}
    fn mark_tick(&self, _key: InstrumentKey, _price: f64, _ts: i64) {}
    fn quote(&self, _key: InstrumentKey, _quote: TickQuote) {}
    fn trade(&self, _key: InstrumentKey, _trade: TickTrade) {}
    fn book(&self, _key: InstrumentKey, _book: std::sync::Arc<L2Book>) {}
}
