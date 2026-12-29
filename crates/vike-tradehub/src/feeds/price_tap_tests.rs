use super::*;
use vike_marketdata::L2BookLevel;
use vike_model::Venue;

/// A depth snapshot carries no price the tap records: every argument reaches the sink behind the
/// tap untouched, once.
#[test]
fn a_depth_snapshot_is_forwarded_unchanged() {
    let inner = Arc::new(vike_data::RecordingSink::default());
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::clone(&inner) as Arc<dyn DataClientSink>, tap);
    let (bids, asks) = (vec![L2BookLevel::new(99.0, 1.0)], vec![L2BookLevel::new(101.0, 2.0)]);
    sink.l2_snapshot("binance", "BTCUSDT", 0.5, bids.clone(), asks.clone(), 7);
    let want = ("binance".to_string(), "BTCUSDT".to_string(), 0.5, bids, asks, 7);
    assert_eq!(inner.l2_snapshots(), [want]);
    assert_eq!(inner.recorded().len(), 1, "one call, nothing else");
}

struct Null;
impl DataClientSink for Null {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

use crate::testutil::quote_of;

fn print_at(price: f64) -> TickTrade {
    TickTrade {
        timestamp: 1,
        local_timestamp: 0,
        price,
        size: 1.0,
        is_buyer_maker: false,
        symbol: Default::default(),
    }
}

const AAPL: &str = "AAPL.SMART.USD";

fn label(sink: &DataClientSinkPriceTap, delay: StreamDelay) {
    sink.data_delay("ibkr", AAPL, StreamWord::Lane(StreamLabel::Quotes), delay);
}

/// **A two-sided quote of a stream labelled REAL-TIME prices** on a labelled-quotes tap (ibkr): the mid,
/// read back through the door's `door_price`.
#[test]
fn a_real_time_two_sided_quote_prices_a_labelled_quotes_tap() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(None), "nothing yet");
    label(&sink, StreamDelay::RealTime);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.98, 150.02));
    let px = tap.door_price("ibkr", AAPL).expect("a real-time stream").expect("one arrived");
    assert!((px - 150.0).abs() < 1e-9, "{px}");
    assert_eq!(tap.door_price("ibkr", "TSLA.SMART.USD"), Ok(None), "another symbol has none");
}

/// **A stock with only DELAYED (or frozen) ticks is priced, not refused** (decision 0140: the label is
/// information, never a gate; this was "refused by name", and so was every new stock on an account with no
/// real-time entitlement), and a stream with no label at all is still "none yet": a quote is not a mark
/// until the venue has said what it is.
#[test]
fn a_delayed_or_frozen_quote_prices_and_an_unlabelled_one_does_not() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.0, 151.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(None), "no label yet: not a price");

    label(&sink, StreamDelay::DELAYED);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.0, 151.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(150.0)), "delayed prices");

    label(&sink, StreamDelay::Frozen);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(148.0, 152.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(150.0)), "frozen prices");
}

/// A one-sided, crossed or non-finite quote is ignored whatever the label, and a trade print or a folded
/// book never prices.
#[test]
fn a_labelled_quotes_tap_ignores_what_is_not_a_two_sided_quote() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    for delay in [StreamDelay::RealTime, StreamDelay::DELAYED] {
        label(&sink, delay);
        for (bid, ask) in
            [(0.0, 151.0), (149.0, 0.0), (151.0, 149.0), (f64::NAN, 151.0), (-1.0, -1.0)]
        {
            sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(bid, ask));
            assert_eq!(tap.door_price("ibkr", AAPL), Ok(None), "{delay:?} {bid}/{ask}");
        }
        sink.trade(InstrumentKey::new(Venue::Ibkr, AAPL), print_at(150.0));
        assert_eq!(tap.door_price("ibkr", AAPL), Ok(None), "a last trade is not a mark here");
    }
}

/// A price noted under one label is forgotten when the label changes: a delayed price must not be served
/// under a real-time label the moment the stream is relabelled (the order's record would call a quarter of
/// an hour old data real-time), nor the other way round. What the venue serves real-time is what prices.
#[test]
fn a_relabelled_stream_forgets_the_price_of_the_other_label() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    label(&sink, StreamDelay::DELAYED);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.0, 151.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(150.0)));
    label(&sink, StreamDelay::RealTime);
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(None), "the delayed price is gone");
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(150.0, 152.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(151.0)), "the real-time one prices");
    label(&sink, StreamDelay::DELAYED);
    assert_eq!(
        tap.door_price("ibkr", AAPL),
        Ok(None),
        "the real-time price is not the delayed one"
    );
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.0, 151.0));
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(150.0)));
    // A label of another lane (trades) says nothing about the quote stream: nothing changes, nothing is forgotten.
    sink.data_delay("ibkr", AAPL, StreamWord::Lane(StreamLabel::Trades), StreamDelay::RealTime);
    assert_eq!(tap.door_price("ibkr", AAPL), Ok(Some(150.0)));
}

/// An ordinary tap is untouched by labels and never refuses: it prices as it always did (a trade prices).
#[test]
fn an_ordinary_tap_ignores_labels_and_never_refuses() {
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    sink.data_delay(
        "bybit",
        "ETHUSDT",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamDelay::DELAYED,
    );
    sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote_of(0.0, 3001.0));
    assert_eq!(tap.door_price("bybit", "ETHUSDT"), Ok(Some(1500.5)), "its quote rule is unchanged");
    sink.trade(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), print_at(3002.0));
    assert_eq!(tap.door_price("bybit", "ETHUSDT"), Ok(Some(3002.0)));
}

/// **A price the door can see was already handed to the core.** The inner sink (the core's lane) is asked
/// for the tap's price at the moment it receives each verb: it must still read NONE, i.e. the tap records
/// AFTER the forward. Reversed, the door could see a price, send its order, and have the order fold ahead
/// of the tick (the lane twin's own symbol, whose admission cannot carry a mark, would be judged with
/// none). Quote, trade and book each.
#[test]
fn the_tap_records_a_price_only_after_the_core_has_the_tick() {
    crate::testutil::note_the_binance_lane_twin();
    struct Probe {
        tap: Arc<PriceTap>,
        seen: Mutex<Vec<(&'static str, Option<f64>)>>,
    }
    impl DataClientSink for Probe {
        fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
        fn close_bar(&self, _: SeriesKey, _: Bar) {}
        fn forming_bar(&self, _: SeriesKey, _: Bar) {}
        fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
        fn quote(&self, key: InstrumentKey, _: TickQuote) {
            let (v, s) = (key.venue.word(), key.symbol.as_str());
            self.seen.lock().unwrap().push(("quote", self.tap.price(v, s)));
        }
        fn trade(&self, key: InstrumentKey, _: TickTrade) {
            let (v, s) = (key.venue.word(), key.symbol.as_str());
            self.seen.lock().unwrap().push(("trade", self.tap.price(v, s)));
        }
        fn book(&self, key: InstrumentKey, _: Arc<L2Book>) {
            let (v, s) = (key.venue.word(), key.symbol.as_str());
            self.seen.lock().unwrap().push(("book", self.tap.price(v, s)));
        }
    }
    let tap = Arc::new(PriceTap::default());
    let probe = Arc::new(Probe { tap: Arc::clone(&tap), seen: Mutex::default() });
    let sink = DataClientSinkPriceTap::new(
        Arc::clone(&probe) as Arc<dyn DataClientSink>,
        Arc::clone(&tap),
    );
    let mut book = L2Book::new(0.5);
    book.apply_snapshot(1, &[L2BookLevel::new(99.0, 1.0)], &[L2BookLevel::new(101.0, 1.0)]);

    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert_eq!(tap.price("binance", "BTCUSDT.P"), Some(101.0), "recorded after the forward");
    sink.trade(InstrumentKey::new(Venue::Binance, "ETHUSDT.P"), print_at(2500.0));
    assert_eq!(tap.price("binance", "ETHUSDT.P"), Some(2500.0));
    sink.book(InstrumentKey::new(Venue::Binance, "SOLUSDT.P"), Arc::new(book));
    assert_eq!(tap.price("binance", "SOLUSDT.P"), Some(100.0));

    let seen = probe.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        [("quote", None), ("trade", None), ("book", None)],
        "when the core got each tick the tap held no price for its symbol yet"
    );
}

#[test]
fn a_quote_prices_its_symbol_and_nothing_else() {
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    assert_eq!(tap.price("bybit", "ETHUSDT"), None);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 3000.0,
        ask: 3001.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote);
    assert_eq!(tap.price("bybit", "ETHUSDT"), Some(3000.5));
    assert_eq!(tap.price("bybit", "BTCUSDT"), None);
    assert_eq!(tap.price("binance", "ETHUSDT"), None);
}

/// **The door's price keeps the time it was MADE**: a price that arrived 20 s old (the venue's own stamp) is
/// said to be made 20 s ago, not at its arrival, and a price the door does not hold now has no time at all.
#[test]
fn the_door_price_is_dated_by_when_it_was_made() {
    let tap = PriceTap::default();
    let before = vike_model::now_ms();
    tap.note_aged(
        InstrumentKey::new(Venue::Bybit, "ETHUSDT"),
        3000.0,
        Duration::from_secs(20),
        None,
    );
    let made = tap.door_price_made_ms("bybit", "ETHUSDT", 3000.0).expect("the door's price");
    let after = vike_model::now_ms();
    assert!(
        (before - 20_001..=after - 19_999).contains(&made), // 1 ms of rounding either way
        "20 s before the arrival: {made} not in {before}..{after} less 20 s"
    );
    assert_eq!(tap.door_price_made_ms("bybit", "ETHUSDT", 3001.0), None, "another price");
    assert_eq!(tap.door_price_made_ms("bybit", "BTCUSDT", 3000.0), None, "no price");
}

/// A price older than [`MAX_PRICE_AGE`] is no price (a dead pump must not mark an order), a fresh one
/// replaces it, and a forgotten symbol starts from none.
#[test]
fn a_stale_price_is_no_price_and_a_forgotten_one_is_gone() {
    let tap = PriceTap::default();
    let now = Instant::now();
    let old = now.checked_sub(MAX_PRICE_AGE + Duration::from_secs(1)).expect("an old instant");
    let key = InstrumentKey::new(Venue::Bybit, "ETHUSDT");
    tap.note_at(key, 3000.0, old, None);
    assert_eq!(tap.price_at("bybit", "ETHUSDT", now), None, "older than the limit");
    let edge = now.checked_sub(MAX_PRICE_AGE).expect("an instant");
    tap.note_at(key, 3001.0, edge, None);
    assert_eq!(tap.price_at("bybit", "ETHUSDT", now), Some(3001.0), "exactly at the limit stands");
    tap.note(key, 3002.0);
    assert_eq!(tap.price("bybit", "ETHUSDT"), Some(3002.0));
    tap.forget("bybit", "ETHUSDT");
    assert_eq!(tap.price("bybit", "ETHUSDT"), None);
}

/// A tick the venue stamped `age_ms` before our receive time (a REST first price, say).
fn quote_aged(age_ms: i64) -> TickQuote {
    TickQuote {
        timestamp: 1_700_000_000_000 - age_ms,
        local_timestamp: 1_700_000_000_000,
        ..quote_of(1.09, 1.0902)
    }
}

/// **A venue-clocked tap (oanda) ages a quote from its VENUE time**: a tick already 9 s old on
/// arrival is a door price for 51 s, not 60, so the door never admits on a price the core's price-only
/// sweep (which ages by the venue's `ts`) has already given up on; one past the bound on arrival is
/// no price and replaces nothing; a tick missing either stamp is aged from arrival; and an ORDINARY tap
/// keeps ageing the very same tick from arrival (a quiet stock's NBBO `ts` is its last CHANGE).
/// MUTATION PROOF: build the tap with `default()` and the 9 s tick is still a price at 52 s.
#[test]
fn a_venue_clocked_tap_ages_a_quote_from_its_venue_time() {
    let tap = Arc::new(PriceTap::venue_clocked());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    let before = Instant::now();
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote_aged(9_000));
    let after = Instant::now();
    let at = |t: Instant, secs| tap.price_at("oanda", "EURUSD", t + Duration::from_secs(secs));
    assert!(at(before, 50).is_some(), "9 s old on arrival: still a price at 50 s");
    assert!(at(after, 52).is_none(), "9 s old on arrival: gone by 51 s, not 60");

    // Past the bound on arrival: no price, and the younger one it meets is not replaced by it.
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote_aged(61_000));
    assert!(at(before, 50).is_some(), "the stale tick replaced nothing");
    sink.quote(InstrumentKey::new(Venue::Oanda, "GBPUSD"), quote_aged(61_000));
    assert_eq!(tap.price_at("oanda", "GBPUSD", Instant::now()), None, "and priced nothing");

    // No venue stamp or no receive stamp: aged from arrival, as ever.
    for (ts, local_ts) in [(0, 1_700_000_000_000), (1_699_999_991_000, 0)] {
        sink.quote(
            InstrumentKey::new(Venue::Oanda, "USDJPY"),
            TickQuote { timestamp: ts, local_timestamp: local_ts, ..quote_aged(0) },
        );
        let held = tap.price_at("oanda", "USDJPY", Instant::now() + Duration::from_secs(59));
        assert!(held.is_some(), "ts {ts} local_timestamp {local_ts}: aged from arrival");
    }

    // The control: an ordinary tap, the same 9 s tick, aged from arrival.
    let plain = Arc::new(PriceTap::default());
    let plain_sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&plain));
    let before = Instant::now();
    plain_sink.quote(InstrumentKey::new(Venue::Bybit, "EURUSD"), quote_aged(9_000));
    let held = plain.price_at("bybit", "EURUSD", before + Duration::from_secs(59));
    assert!(held.is_some(), "an ordinary tap ignores the venue's stamp");
}

/// The tap follows the VENUE source's window only: a venue `GapStart` opens it, a venue `Live` closes
/// it, and the strat link's own word, a `Stale` and another symbol touch nothing.
#[test]
fn the_tap_follows_the_venue_sources_gap_window_only() {
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    let gap = StreamStatus::GapStart { at_timestamp_ms: 1 };
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(1) };
    sink.stream_status("bybit", "ETHUSDT", StreamWord::StrategyLink, gap);
    assert!(!tap.gap_open("bybit", "ETHUSDT"), "the strat link is another source");
    sink.stream_status("bybit", "ETHUSDT", StreamWord::Lane(StreamLabel::Book), gap);
    assert!(tap.gap_open("bybit", "ETHUSDT"));
    assert!(!tap.gap_open("bybit", "BTCUSDT"));
    sink.stream_status(
        "bybit",
        "ETHUSDT",
        StreamWord::Lane(StreamLabel::Book),
        StreamStatus::Stale { newest_data_timestamp_ms: 1, now_ms: 2 },
    );
    assert!(tap.gap_open("bybit", "ETHUSDT"), "Stale moves nothing");
    sink.stream_status("bybit", "ETHUSDT", StreamWord::StrategyLink, live);
    assert!(tap.gap_open("bybit", "ETHUSDT"), "the strat link's Live closes no venue gap");
    sink.stream_status("bybit", "ETHUSDT", StreamWord::Lane(StreamLabel::Book), live);
    assert!(!tap.gap_open("bybit", "ETHUSDT"));
}

/// Records every `stream_status` the core is handed, as `(venue, symbol, stream, status)`.
#[derive(Default)]
struct Statuses(Mutex<Vec<(String, String, String, StreamStatus)>>);
impl DataClientSink for Statuses {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
    fn stream_status(&self, v: &str, s: &str, stream: StreamWord, status: StreamStatus) {
        self.0.lock().unwrap().push((v.into(), s.into(), stream.to_string(), status));
    }
}

/// **Ending a gap tells the core what the closed stream can no longer say** (A55): the core's link dead-man
/// keeps a window per `(venue, symbol, source)` from a venue `GapStart` until a venue `Live`, so a pump
/// closed under an open gap sends that `Live` itself, with the stream word and gap time the `GapStart`
/// carried, once; and a symbol with no gap open (or a tap with no sink bound) sends nothing.
#[test]
fn ending_a_gap_says_live_for_the_stream_that_opened_it() {
    let seen = Arc::new(Statuses::default());
    let tap = Arc::new(PriceTap::default());
    let sink =
        DataClientSinkPriceTap::new(Arc::clone(&seen) as Arc<dyn DataClientSink>, Arc::clone(&tap));

    sink.stream_status(
        "bybit",
        "ETHUSDT",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 7 },
    );
    // a repeat of the outage moves neither the word nor the time the core's window keeps
    sink.stream_status(
        "bybit",
        "ETHUSDT",
        StreamWord::Lane(StreamLabel::Trades),
        StreamStatus::GapStart { at_timestamp_ms: 9 },
    );
    sink.stream_status(
        "bybit",
        "SOLUSDT",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 8 },
    );
    seen.0.lock().unwrap().clear();

    tap.end_gap("bybit", "ETHUSDT");
    assert!(!tap.gap_open("bybit", "ETHUSDT"));
    assert!(tap.gap_open("bybit", "SOLUSDT"), "another symbol's window is left alone");
    assert_eq!(
        *seen.0.lock().unwrap(),
        [(
            "bybit".to_string(),
            "ETHUSDT".to_string(),
            "quotes".to_string(),
            StreamStatus::Live { gap_started_timestamp_ms: Some(7) }
        )],
        "one Live, on the stream and for the gap time the first GapStart gave"
    );

    tap.end_gap("bybit", "ETHUSDT");
    tap.end_gap("bybit", "XRPUSDT");
    assert_eq!(seen.0.lock().unwrap().len(), 1, "no gap, nothing to close");

    // A tap nobody wrapped has no sink: the gap is forgotten and nothing else happens.
    let bare = PriceTap::default();
    bare.note_status(
        "bybit",
        "ETHUSDT",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 1 },
    );
    bare.end_gap("bybit", "ETHUSDT");
    assert!(!bare.gap_open("bybit", "ETHUSDT"));
}

/// One hand-over to the core's mark lane: `(symbol, bid, ask, the tap's price at that moment)`.
type Handed = (String, f64, f64, Option<f64>);

/// Records what the core's mark lane is handed: a top of book as its two sides, a venue's own mark passed
/// through as the one price twice.
struct Marks {
    tap: Arc<PriceTap>,
    seen: Mutex<Vec<Handed>>,
}
impl DataClientSink for Marks {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, key: InstrumentKey, px: f64, _: i64) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.seen.lock().unwrap().push((s.to_string(), px, px, self.tap.price(v, s)));
    }
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, _: i64) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.seen.lock().unwrap().push((s.to_string(), bid, ask, self.tap.price(v, s)));
    }
    fn quote(&self, _: InstrumentKey, _: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

fn marking() -> (Arc<PriceTap>, Arc<Marks>, DataClientSinkPriceTap) {
    let tap = Arc::new(PriceTap::default());
    let marks = Arc::new(Marks { tap: Arc::clone(&tap), seen: Mutex::default() });
    let sink = DataClientSinkPriceTap::new(
        Arc::clone(&marks) as Arc<dyn DataClientSink>,
        Arc::clone(&tap),
    );
    (tap, marks, sink)
}

/// **The lane twin's own symbol is priced in the core by its BID and ASK; no other symbol is.** The core
/// gives a venue's quote, trade and book to the venue's default engine only, so the twin engine's own symbol
/// is priced there by the throttled top of book (the lane the core mirrors to every engine of the venue). A
/// quote and a book carry one, never as a mid (owner, 2026-11-15); a trade print carries none; and the core
/// has it BEFORE the tap records its own price (a price the door reads is behind it).
#[test]
fn the_lane_twins_own_symbol_is_marked_in_the_core_and_no_other_symbol_is() {
    crate::testutil::note_the_binance_lane_twin();
    let mut book = L2Book::new(0.5);
    book.apply_snapshot(1, &[L2BookLevel::new(99.0, 1.0)], &[L2BookLevel::new(101.0, 1.0)]);
    let book = Arc::new(book);
    for (verb, expected, price) in [
        ("quote", Some((100.0, 102.0)), 101.0),
        ("trade", None, 2500.0),
        ("book", Some((99.0, 101.0)), 100.0),
    ] {
        let (tap, marks, sink) = marking();
        let tick = |symbol: &str| match verb {
            "quote" => {
                sink.quote(InstrumentKey::new(Venue::Binance, symbol), quote_of(100.0, 102.0))
            }
            "trade" => sink.trade(InstrumentKey::new(Venue::Binance, symbol), print_at(2500.0)),
            _ => sink.book(InstrumentKey::new(Venue::Binance, symbol), Arc::clone(&book)),
        };
        tick("ETHUSDT.P");
        tick("BTCUSDT");
        tick("BTCUSDT.P");
        let want: Vec<_> = expected
            .map(|(bid, ask)| ("BTCUSDT.P".to_string(), bid, ask, None))
            .into_iter()
            .collect();
        assert_eq!(
            *marks.seen.lock().unwrap(),
            want,
            "{verb}: at most one top, for the twin's symbol only, ahead of the tap's own price"
        );
        assert_eq!(tap.price("binance", "BTCUSDT.P"), Some(price), "{verb}");
    }
    // Another venue's symbol of the same spelling is not a twin's: aster has no lane twin.
    let (_, marks, sink) = marking();
    sink.quote(InstrumentKey::new(Venue::Aster, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert!(marks.seen.lock().unwrap().is_empty());
}

/// **A labelled engine's own symbol is marked in the core exactly while its lane is held** (decision 0198):
/// the same mark lane as the lane twin's (the core mirrors a venue's mark to every engine of the venue), for
/// the `(venue, symbol)` the registry switched on and for nothing else: not before it, not another symbol or
/// venue, and not after it is switched off. The door's price is the plain one (only the twin's symbol waits
/// for its mark), and a twin's symbol stays marked by the table whatever this switch says.
#[test]
fn a_labelled_engines_held_symbol_is_marked_in_the_core_only_while_it_is_held() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, marks, sink) = marking();
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "BTC"), quote_of(100.0, 102.0));
    assert!(marks.seen.lock().unwrap().is_empty(), "nobody holds it: not marked");

    tap.set_labelled_mark("hyperliquid", "BTC", true);
    tap.forget("hyperliquid", "BTC");
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "BTC"), quote_of(100.0, 102.0));
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "ETH"), quote_of(100.0, 102.0));
    sink.quote(InstrumentKey::new(Venue::Bybit, "BTC"), quote_of(100.0, 102.0));
    assert_eq!(
        *marks.seen.lock().unwrap(),
        [("BTC".to_string(), 100.0, 102.0, None)],
        "one mark, for the held symbol of that venue only, ahead of the tap's own price"
    );
    assert_eq!(
        tap.door_price("hyperliquid", "BTC"),
        Ok(Some(101.0)),
        "the door reads the plain price"
    );

    tap.set_labelled_mark("hyperliquid", "BTC", false);
    tap.forget("hyperliquid", "BTC");
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "BTC"), quote_of(100.0, 102.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 1, "switched off: no more marks");

    tap.set_labelled_mark("binance", "BTCUSDT.P", false);
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 2, "a twin's symbol is marked by the table");
}

/// **A mount on a labelled account is marked in the core, except while its venue states a mark of its own**
/// (decision 0245). The core gives a venue's quote to the DEFAULT engine only, so a mount on a labelled
/// account had a price board written at its bar closes and nothing between them. The switch is per
/// `(venue, symbol)`; the quote's mid stands aside for [`NATIVE_MARK_FRESH`] after the venue's own mark and
/// takes over again when that mark goes quiet; switched off, nothing is marked.
#[test]
fn a_mount_on_a_labelled_account_is_marked_until_the_venue_states_its_own_mark() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, marks, sink) = marking();
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote_of(100.0, 102.0));
    assert!(marks.seen.lock().unwrap().is_empty(), "no mount on a labelled account: not marked");

    tap.set_mount_mark("oanda", "EURUSD", true);
    tap.forget("oanda", "EURUSD");
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote_of(100.0, 102.0));
    sink.quote(InstrumentKey::new(Venue::Oanda, "GBPUSD"), quote_of(100.0, 102.0));
    sink.quote(InstrumentKey::new(Venue::Ig, "EURUSD"), quote_of(100.0, 102.0));
    assert_eq!(
        *marks.seen.lock().unwrap(),
        [("EURUSD".to_string(), 100.0, 102.0, None)],
        "one mark, for the mounted symbol of that venue only, ahead of the tap's own price"
    );

    // The venue states its own mark: the top stands aside, the venue's mark passes through untouched.
    tap.set_mount_mark("bybit", "BTCUSDT.P", true);
    sink.mark_tick(InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"), 99.5, 1);
    sink.quote(InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert_eq!(
        *marks.seen.lock().unwrap(),
        [("EURUSD".to_string(), 100.0, 102.0, None), ("BTCUSDT.P".to_string(), 99.5, 99.5, None)],
        "only the venue's own mark reached the core while it is fresh"
    );

    // …and the top takes over again once that mark has been quiet for longer than the bound.
    let stale = Instant::now().checked_sub(NATIVE_MARK_FRESH + Duration::from_secs(1)).unwrap();
    tap.native.lock().unwrap().insert(InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"), stale);
    sink.quote(InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 3, "a quiet venue mark: the mid marks it");

    tap.set_mount_mark("oanda", "EURUSD", false);
    tap.forget("oanda", "EURUSD");
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote_of(100.0, 102.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 3, "switched off: no more marks");
}

/// The mark is throttled: a pump that ticks hundreds of times a second hands the core a mark every
/// [`TWIN_MARK_EVERY`], and a forgotten symbol (its pump closed) is marked again at once.
#[test]
fn the_twins_mark_is_throttled_and_a_closed_pump_starts_again() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, marks, sink) = marking();
    for _ in 0..50 {
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(100.0, 102.0));
    }
    assert_eq!(marks.seen.lock().unwrap().len(), 1, "fifty ticks, one mark");
    std::thread::sleep(TWIN_MARK_EVERY + Duration::from_millis(50));
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(110.0, 112.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 2, "the next interval marks again");
    tap.forget("binance", "BTCUSDT.P");
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(110.0, 112.0));
    assert_eq!(marks.seen.lock().unwrap().len(), 3, "a re-subscribed symbol starts from none");
}

/// **Only a usable price is ever handed to the core as the twin's mark, and a bad frame spends nothing**
/// (re-review): a one-sided quote (half a price), a zero, a negative and a NaN, in a quote, a trade print or a
/// book, reach neither the core's mark lane, nor the tap's price, nor the throttle; the next good frame is marked
/// at once. Another symbol's one-sided quote is recorded as it always was.
#[test]
fn a_bad_frame_is_never_the_twins_mark_and_spends_no_throttle() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, marks, sink) = marking();
    for (bid, ask) in [
        (0.0, 102.0),
        (100.0, 0.0),
        (-1.0, -2.0),
        (102.0, 100.0),
        (f64::NAN, 102.0),
        (100.0, f64::INFINITY),
    ] {
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(bid, ask));
    }
    for price in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), print_at(price));
    }
    assert!(marks.seen.lock().unwrap().is_empty(), "no bad frame reached the core's mark lane");
    assert_eq!(tap.price("binance", "BTCUSDT.P"), None, "…nor the tap's price");
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(None));

    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(100.0, 102.0));
    assert_eq!(
        *marks.seen.lock().unwrap(),
        [("BTCUSDT.P".to_string(), 100.0, 102.0, None)],
        "the next good frame is marked at once: a bad one spent no throttle"
    );
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(Some(101.0)));

    // Any other symbol records a one-sided quote as before.
    sink.quote(InstrumentKey::new(Venue::Binance, "ETHUSDT.P"), quote_of(0.0, 2000.0));
    assert_eq!(tap.price("binance", "ETHUSDT.P"), Some(1000.0), "unchanged for a non-twin symbol");
}

/// **The door's price for the twin's own symbol is "none yet" until the core was handed its mark.** A price
/// the tap holds with no mark behind it (a tap that predates the rule, a mark the pump never delivered) is
/// not one the twin engine can be judged at, and every other symbol keeps pricing as it always did.
#[test]
fn the_door_prices_the_twins_own_symbol_only_once_the_core_has_its_mark() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, _marks, sink) = marking();
    tap.note(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), 74_300.0);
    tap.note(InstrumentKey::new(Venue::Binance, "ETHUSDT.P"), 2_500.0);
    assert_eq!(tap.price("binance", "BTCUSDT.P"), Some(74_300.0), "the tap holds a price");
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(None), "but the engine has no mark");
    assert_eq!(tap.door_price("binance", "ETHUSDT.P"), Ok(Some(2_500.0)), "any other symbol");
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(74_299.0, 74_301.0));
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(Some(74_300.0)));
    tap.forget("binance", "BTCUSDT.P");
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(None));
}

/// **A twin whose feed died is "none yet" at the door, whatever mark the engine still holds** (decision 0208).
/// The engine's mark floor asks whether a mark was EVER seen; the door is what notices a dead feed: its price
/// for the twin's own symbol needs BOTH a tap price and a handed-over mark no older than [`MAX_PRICE_AGE`], so
/// an opening order through the door is held for a fresh price (and then not sent) once either has aged out.
#[test]
fn the_door_reads_none_yet_for_the_twins_symbol_once_its_feed_is_older_than_the_bound() {
    crate::testutil::note_the_binance_lane_twin();
    let key = || InstrumentKey::new(Venue::Binance, "BTCUSDT.P");
    let old =
        Instant::now().checked_sub(MAX_PRICE_AGE + Duration::from_secs(1)).expect("an old instant");
    let (tap, _marks, sink) = marking();
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote_of(74_299.0, 74_301.0));
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(Some(74_300.0)), "a live feed");

    // The mark is old, the tap's price is fresh: the core's mark is not one the engine can be judged at.
    tap.marked.lock().unwrap().insert(key(), old);
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(None), "an old mark");

    // The price is old, the mark is fresh: no price, whatever was handed over a moment ago.
    tap.marked.lock().unwrap().insert(key(), Instant::now());
    tap.last.lock().unwrap().insert(key(), (74_300.0, old, None));
    assert_eq!(tap.door_price("binance", "BTCUSDT.P"), Ok(None), "an old price");
}

/// Files each top of book on a real [`PriceBoard`], the way the core's `drain_market` files the tap's top.
#[derive(Default)]
struct Board(Mutex<vike_execution::price_board::PriceBoard>);
impl DataClientSink for Board {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, instrument: InstrumentKey, px: f64, ts: i64) {
        let (v, s) = (instrument.venue.word(), instrument.symbol.as_str());
        let key =
            vike_model::InstrumentKey::new(vike_model::Venue::from_word(v).expect("a venue"), s);
        self.0.lock().unwrap().set_mark(key, px, ts);
    }
    fn top_of_book_tick(&self, instrument: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        let (v, s) = (instrument.venue.word(), instrument.symbol.as_str());
        let key =
            vike_model::InstrumentKey::new(vike_model::Venue::from_word(v).expect("a venue"), s);
        self.0.lock().unwrap().set_quote(key, bid, ask, ts);
    }
    fn quote(&self, _: InstrumentKey, _: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

/// **The twin's top of book is fresh to the price-only sweep when the venue gave its quote no time.**
/// Binance's raw `@bookTicker` frame carries no event time (`decode_book_ticker`: `ts: 0`), and the mark lane
/// used to hand that 0 to the core as the price's time: the board filed a price stamped 1970, the core's
/// price-only sweep (`price_only_basis`: every rung capped at [`MAX_PRICE_AGE`], aged by the stamp) read the
/// live price of a held position as stale for good and skipped the engine (and, node-wide, the drawdown
/// latch), while the door, which ages by arrival, called the same price fresh. A top with no venue time is
/// stamped at its arrival; one WITH a venue time keeps it. It lands in the QUOTE slots: a long reads the bid.
#[test]
fn a_twin_mark_from_a_quote_the_venue_did_not_time_is_fresh_to_the_price_only_sweep() {
    crate::testutil::note_the_binance_lane_twin();
    use vike_execution::price_board::{MarkStatus, PriceBoardConfig, PriceSource};
    let board = Arc::new(Board::default());
    let sink = DataClientSinkPriceTap::new(
        Arc::clone(&board) as Arc<dyn DataClientSink>,
        Arc::new(PriceTap::default()),
    );
    sink.quote(
        InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        TickQuote { timestamp: 0, ..quote_of(100.0, 102.0) },
    );
    let cap = Some(i64::try_from(MAX_PRICE_AGE.as_millis()).unwrap());
    let config = PriceBoardConfig {
        use_mark: true,
        mark_max_age_ms: cap,
        quote_max_age_ms: cap,
        trade_max_age_ms: cap,
        bar_max_age_ms: cap,
        stale_fallback: false,
        last_known_by_recency: false,
    };
    let status = board.0.lock().unwrap().classify(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT.P"),
        true,
        vike_model::now_ms(),
        &config,
    );
    assert!(
        matches!(status, MarkStatus::Fresh { price: px, source: PriceSource::Bid, .. } if px == 100.0),
        "a live quote with no venue time must be a fresh bid, got {status:?}"
    );

    // A venue time is kept, not replaced by the arrival time; no mark slot is written.
    let board = Arc::new(Board::default());
    let sink = DataClientSinkPriceTap::new(
        Arc::clone(&board) as Arc<dyn DataClientSink>,
        Arc::new(PriceTap::default()),
    );
    sink.quote(
        InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        TickQuote { timestamp: 1_700_000_000_000, ..quote_of(100.0, 102.0) },
    );
    let cell = *board
        .0
        .lock()
        .unwrap()
        .cell(vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT.P"))
        .expect("one top");
    assert_eq!(cell.bid, Some((100.0, 1_700_000_000_000)));
    assert_eq!(cell.ask, Some((102.0, 1_700_000_000_000)));
    assert_eq!(cell.mark, None, "the tap's top is never a mark");
}

/// **The tap keeps the last trade PRINT apart from its price** (a `Price` alert's fallback, `crate::alerts`): a
/// quote moves the price and leaves the print, a labelled-quotes tap (which never prices from a print) keeps it
/// too, a bad print is not kept, and forgetting the symbol drops it.
#[test]
fn the_tap_keeps_the_last_trade_print_apart_from_its_price() {
    for tap in [PriceTap::default(), PriceTap::labelled_quotes()] {
        let tap = Arc::new(tap);
        let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
        assert_eq!(tap.last_trade("bybit", "ETHUSDT"), None);
        sink.trade(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), print_at(3000.0));
        sink.trade(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), print_at(f64::NAN));
        sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote_of(3100.0, 3102.0));
        assert_eq!(tap.last_trade("bybit", "ETHUSDT"), Some(3000.0), "the print, not the quote");
        tap.forget("bybit", "ETHUSDT");
        assert_eq!(tap.last_trade("bybit", "ETHUSDT"), None);
    }
}

/// **The top of book the tap hands the door is the venue's own best bid and best ask, never a mid** (the door's
/// post-only check): a two-sided quote and a two-sided book state one, a trade print or a one-sided quote
/// states none, a print moves the price and leaves the top, and forgetting the symbol drops both.
#[test]
fn the_tap_keeps_the_venues_best_bid_and_ask_and_never_turns_a_mid_into_one() {
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    let top = |s: &str| tap.door_top("bybit", s);
    assert_eq!(top("ETHUSDT"), None, "nothing seen");

    sink.trade(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), print_at(3000.0));
    assert_eq!(tap.door_price("bybit", "ETHUSDT"), Ok(Some(3000.0)), "a last price is held");
    assert_eq!(top("ETHUSDT"), None, "a last price is no book");

    sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote_of(0.0, 3002.0));
    assert_eq!(top("ETHUSDT"), None, "a one-sided quote states no top, whatever its mid is");

    sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote_of(2999.5, 3000.5));
    assert_eq!(top("ETHUSDT"), Some((2999.5, 3000.5)));
    assert_eq!(tap.price("bybit", "ETHUSDT"), Some(3000.0), "the price is still the mid");

    sink.trade(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), print_at(3010.0));
    assert_eq!(tap.price("bybit", "ETHUSDT"), Some(3010.0));
    assert_eq!(top("ETHUSDT"), Some((2999.5, 3000.5)), "a print moves the price, not the top");

    let mut book = L2Book::new(0.5);
    book.apply_snapshot(1, &[L2BookLevel::new(99.0, 1.0)], &[L2BookLevel::new(101.0, 1.0)]);
    sink.book(InstrumentKey::new(Venue::Bybit, "SOLUSDT"), Arc::new(book));
    assert_eq!(top("SOLUSDT"), Some((99.0, 101.0)), "a two-sided book states its best bid and ask");

    tap.forget("bybit", "ETHUSDT");
    assert_eq!(top("ETHUSDT"), None, "a forgotten symbol holds neither");
}

/// **A top older than the price bound is no top**, and a stream the venue has not labelled real-time is not a
/// book an order meets (ibkr: a delayed or frozen quote is information, never a bid and ask to cross).
#[test]
fn an_old_top_and_a_delayed_one_are_no_top() {
    let old =
        Instant::now().checked_sub(MAX_PRICE_AGE + Duration::from_secs(1)).expect("an old instant");
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    sink.quote(InstrumentKey::new(Venue::Bybit, "ETHUSDT"), quote_of(2999.5, 3000.5));
    assert_eq!(tap.door_top("bybit", "ETHUSDT"), Some((2999.5, 3000.5)));
    let key = InstrumentKey::new(Venue::Bybit, "ETHUSDT");
    tap.last.lock().unwrap().get_mut(&key).expect("one entry").2 = Some((2999.5, 3000.5, old));
    assert_eq!(tap.door_top("bybit", "ETHUSDT"), None, "an old top");

    let tap = Arc::new(PriceTap::labelled_quotes());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.98, 150.02));
    assert_eq!(tap.door_top("ibkr", AAPL), None, "a stream that stated no label");
    label(&sink, StreamDelay::DELAYED);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.98, 150.02));
    assert_eq!(tap.door_top("ibkr", AAPL), None, "a delayed stream");
    label(&sink, StreamDelay::RealTime);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote_of(149.98, 150.02));
    assert_eq!(tap.door_top("ibkr", AAPL), Some((149.98, 150.02)), "a real-time stream");
}

/// **A symbol that becomes a lane twin's is one at once, whatever the tap cached for it**: the tap asks the shared set
/// once per key, and again for every key after the set grew (the rows are read again at every change).
#[test]
fn a_symbol_the_rows_make_a_lane_twin_is_one_at_once_whatever_the_tap_cached() {
    // a venue that has a twin already, so the tap asks the set and caches its answer (a venue with none is answered
    // with no set asked: `LANE_TWIN_VENUES`)
    crate::testutil::note_the_binance_lane_twin();
    let key = InstrumentKey::new(Venue::Binance, "CACHED-TWIN-TEST");
    let tap = PriceTap::default();
    assert!(!tap.is_lane_twin(key), "no twin yet, and cached so");
    learn_lane_twins(vec![key]);
    assert!(tap.is_lane_twin(key), "the set grew: the cached answer is asked again");
}

/// **A switch's "nothing held" word never hides a held key** (`PriceTap::labelled_any`, `PriceTap::mounted_any`, and
/// `LANE_TWIN_VENUES` for a venue with no twin): a set emptied and filled again marks at once, and a venue with no
/// twin is answered without the set while a venue with one still asks it.
#[test]
fn a_switch_emptied_and_set_again_marks_at_once() {
    crate::testutil::note_the_binance_lane_twin();
    let (tap, marks, sink) = marking();
    let key = InstrumentKey::new(Venue::Deribit, "BTC-PERPETUAL");
    let seen = || marks.seen.lock().unwrap().len();

    tap.set_labelled_mark("deribit", "BTC-PERPETUAL", true);
    tap.set_labelled_mark("deribit", "BTC-PERPETUAL", false);
    sink.quote(key, quote_of(100.0, 102.0));
    assert_eq!(seen(), 0, "the labelled set emptied: not marked");
    tap.set_labelled_mark("deribit", "BTC-PERPETUAL", true);
    sink.quote(key, quote_of(100.0, 102.0));
    assert_eq!(seen(), 1, "set again: marked at once");
    tap.set_labelled_mark("deribit", "BTC-PERPETUAL", false);

    tap.set_mount_mark("deribit", "BTC-PERPETUAL", true);
    tap.set_mount_mark("deribit", "BTC-PERPETUAL", false);
    tap.forget("deribit", "BTC-PERPETUAL");
    sink.quote(key, quote_of(100.0, 102.0));
    assert_eq!(seen(), 1, "the mounted set emptied: not marked");
    tap.set_mount_mark("deribit", "BTC-PERPETUAL", true);
    sink.quote(key, quote_of(100.0, 102.0));
    assert_eq!(seen(), 2, "set again: marked at once");

    assert!(!tap.is_lane_twin(key), "a venue with no twin: none");
    assert!(
        tap.is_lane_twin(InstrumentKey::new(Venue::Binance, "BTCUSDT.P")),
        "the twin's venue asks"
    );
}

/// One message of [`price_tap_cost_per_message`]'s mix, as a feed hands it to the tap.
enum TapMessage {
    Quote(TickQuote),
    Trade(TickTrade),
    Book(Arc<L2Book>),
}

/// Every message through the tap, in order: the call a feed's thread makes per message and nothing else.
#[inline(never)]
fn drive(sink: &DataClientSinkPriceTap, messages: &[(InstrumentKey, TapMessage)]) {
    for (key, message) in messages {
        match message {
            TapMessage::Quote(quote) => sink.quote(*key, quote.clone()),
            TapMessage::Trade(trade) => sink.trade(*key, trade.clone()),
            TapMessage::Book(book) => sink.book(*key, Arc::clone(book)),
        }
    }
}

/// **What one message costs the tap on a feed's thread**, in instructions: the harness of a callgrind A/B (base
/// against head). A live mix: eight symbols over four venues, one of them the binance lane twin's own symbol, each
/// symbol in turn handed six two-sided quotes, three trade prints and one folded book in ten. Per message is
/// `drive`'s inclusive count over `MESSAGES`, on a lane (release, this one test in the process):
///
/// ```text
/// cargo test -p vike-tradehub --release --lib --no-run
/// valgrind --tool=callgrind --callgrind-out-file=tmp/cg.tap <lib test binary> --ignored --exact \
///     feeds::price_tap::price_tap_tests::price_tap_cost_per_message --test-threads=1
/// callgrind_annotate --inclusive=yes tmp/cg.tap | grep drive
/// ```
#[test]
#[ignore = "a callgrind harness: run on a lane under valgrind, --release"]
fn price_tap_cost_per_message() {
    const MESSAGES: usize = 200_000;
    crate::testutil::note_the_binance_lane_twin();
    let keys = [
        (Venue::Binance, "BTCUSDT.P"),
        (Venue::Binance, "ETHUSDT.P"),
        (Venue::Binance, "SOLUSDT.P"),
        (Venue::Bybit, "BTCUSDT"),
        (Venue::Bybit, "ETHUSDT"),
        (Venue::Okx, "BTC-USDT-SWAP"),
        (Venue::Hyperliquid, "BTC"),
        (Venue::Hyperliquid, "ETH"),
    ]
    .map(|(venue, symbol)| InstrumentKey::new(venue, symbol));
    let messages: Vec<(InstrumentKey, TapMessage)> = (0..MESSAGES)
        .map(|i| {
            let key = keys[i % keys.len()];
            let bid = 100.0 + (i % 97) as f64 * 0.5;
            let timestamp = 1_765_670_400_000 + i64::try_from(i).expect("a small index");
            let message = match (i / keys.len()) % 10 {
                0..=5 => TapMessage::Quote(TickQuote {
                    timestamp,
                    local_timestamp: timestamp + 3,
                    bid,
                    ask: bid + 0.5,
                    bid_size: 1.25,
                    ask_size: 0.75,
                    symbol: key.symbol,
                }),
                6..=8 => TapMessage::Trade(TickTrade {
                    timestamp,
                    local_timestamp: timestamp + 3,
                    price: bid + 0.25,
                    size: 0.012,
                    is_buyer_maker: i % 2 == 0,
                    symbol: key.symbol,
                }),
                _ => {
                    let mut book = L2Book::new(0.5);
                    book.apply_snapshot(
                        1,
                        &[L2BookLevel::new(bid, 1.0)],
                        &[L2BookLevel::new(bid + 0.5, 1.0)],
                    );
                    TapMessage::Book(Arc::new(book))
                }
            };
            (key, message)
        })
        .collect();
    let tap = Arc::new(PriceTap::default());
    let sink = DataClientSinkPriceTap::new(Arc::new(Null), Arc::clone(&tap));
    drive(&sink, std::hint::black_box(&messages));
    for key in keys {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        assert!(tap.price(venue, symbol).is_some(), "{venue} {symbol} priced");
        assert!(tap.last_trade(venue, symbol).is_some(), "{venue} {symbol} printed");
    }
    println!("{MESSAGES} messages through the tap");
}
