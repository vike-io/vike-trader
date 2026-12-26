//! Pure IBKR market-data mapper fixtures — the no-network CI gate.
#![cfg(feature = "ibkr-socket")]

use ibapi::contracts::tick_types::TickType;
use ibapi::market_data::TickLast;
use ibapi::market_data::realtime::{Bar as RtBar, TickAttribute, TickPrice, TickSize, TickTypes};
use vike_data::RecordingSink;
use vike_ibkr::feed::socket::map::{
    QuoteAccumulator, bar_from_realtime, forward_quote_tick, trade_from,
};
use vike_model::{InstrumentKey, StreamDelay, Venue};

#[test]
fn quote_accumulator_folds_bid_ask_price_and_size() {
    let mut q = QuoteAccumulator::default();
    // First a bid price, then ask price, then sizes — TickQuote emits once both sides have a price.
    assert!(
        q.apply(&TickTypes::Price(TickPrice {
            tick_type: TickType::Bid,
            price: 190.0,
            attributes: attr()
        }))
        .is_none()
    );
    let out = q.apply(&TickTypes::Price(TickPrice {
        tick_type: TickType::Ask,
        price: 190.5,
        attributes: attr(),
    }));
    let t = out.expect("emits once both bid and ask present");
    assert_eq!(t.bid, 190.0);
    assert_eq!(t.ask, 190.5);
    // A size tick updates the running quote and re-emits.
    let out2 = q.apply(&TickTypes::Size(TickSize { tick_type: TickType::BidSize, size: 300.0 }));
    assert_eq!(out2.expect("size re-emits").bid_size, 300.0);
    // Delayed tick types map the same as their realtime counterparts.
    let out3 = q.apply(&TickTypes::Price(TickPrice {
        tick_type: TickType::DelayedBid,
        price: 189.0,
        attributes: attr(),
    }));
    assert_eq!(out3.expect("delayed bid").bid, 189.0);
}

#[test]
fn trade_maps_price_size_and_maker_flag() {
    let tr = TickLast {
        time: time::OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
        price: 191.25,
        size: 10.0,
        exchange: "SMART".into(),
        ..TickLast::default()
    };
    let t = trade_from(&tr);
    assert_eq!(t.price, 191.25);
    assert_eq!(t.size, 10.0);
    assert_eq!(t.timestamp, 1_700_000_000_000); // seconds → ms
}

#[test]
fn realtime_bar_maps_ohlcv_and_ts_ms() {
    let b = RtBar {
        date: time::OffsetDateTime::from_unix_timestamp(1_700_000_005).unwrap(),
        open: 1.0,
        high: 2.0,
        low: 0.5,
        close: 1.5,
        volume: Some(100.0),
        wap: Some(1.2),
        count: Some(7),
    };
    let vb = bar_from_realtime(&b);
    assert_eq!(
        (vb.timestamp, vb.open, vb.high, vb.low, vb.close, vb.volume),
        (1_700_000_005_000, 1.0, 2.0, 0.5, 1.5, 100.0)
    );
    // ibapi 6's "no trade data" (`None`) is no volume, never a `-1` the minute aggregation would sum.
    let quiet = RtBar { volume: None, wap: None, count: None, ..b };
    assert_eq!(bar_from_realtime(&quiet).volume, 0.0);
}

/// A historical bar of a type with no trades (MIDPOINT, BID, ASK: TWS sends `-1`, ibapi 6 reads `None`) keeps IB's
/// `-1` volume, as ibapi 5 passed it through; a TRADES bar keeps its volume.
#[test]
fn a_historical_bar_with_no_trade_data_keeps_ibs_minus_one() {
    use ibapi::market_data::historical::{Bar as HistBar, BarTimestamp};
    use vike_ibkr::feed::socket::map::bar_from_historical;
    let b = HistBar {
        date: BarTimestamp::DateTime(
            time::OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
        ),
        open: 1.0,
        high: 2.0,
        low: 0.5,
        close: 1.5,
        volume: Some(42.0),
        wap: Some(1.2),
        count: Some(3),
    };
    assert_eq!(bar_from_historical(&b).volume, 42.0);
    let midpoint = HistBar { volume: None, wap: None, count: None, ..b };
    assert_eq!(bar_from_historical(&midpoint).volume, -1.0);
}

fn attr() -> TickAttribute {
    TickAttribute { can_auto_execute: false, past_limit: false, pre_open: false }
}

// ---- the delay label (decision 0140): read off each tick, kept beside the quote ----

fn price(tick_type: TickType, price: f64) -> TickTypes {
    TickTypes::Price(TickPrice { tick_type, price, attributes: attr() })
}

/// The instrument every pump below runs under.
fn aapl() -> InstrumentKey {
    InstrumentKey::new(Venue::Ibkr, "AAPL.SMART.USD")
}

/// Drive `ticks` through the quotes pump's one per-tick step into a recording sink.
fn pump(ticks: &[TickTypes]) -> RecordingSink {
    let sink = RecordingSink::default();
    let mut accumulator = QuoteAccumulator::default();
    for t in ticks {
        forward_quote_tick(&mut accumulator, t, aapl(), &sink);
    }
    sink
}

fn labels(sink: &RecordingSink) -> Vec<(String, StreamDelay)> {
    sink.data_delays().into_iter().map(|(_, _, stream, d)| (stream, d)).collect()
}

/// A `DelayedBid`/`DelayedAsk` sequence yields a quote whose stream reports `Delayed`, sent ONCE,
/// BEFORE the first quote, and not again while the label holds (a size tick re-emits the quote, not
/// the label).
#[test]
fn a_delayed_tick_sequence_reports_a_delayed_stream() {
    let sink = pump(&[
        price(TickType::DelayedBid, 189.0),
        price(TickType::DelayedAsk, 189.5),
        TickTypes::Size(TickSize { tick_type: TickType::DelayedBidSize, size: 300.0 }),
    ]);
    assert_eq!(labels(&sink), vec![("quotes".to_string(), StreamDelay::DELAYED)]);
    let calls = sink.calls();
    assert!(
        calls[0].starts_with("data_delay:ibkr:AAPL.SMART.USD:quotes:"),
        "label first: {calls:?}"
    );
    assert_eq!(sink.quotes().len(), 2, "both quote emissions still delivered: {calls:?}");
    assert_eq!((sink.quotes()[0].2.bid, sink.quotes()[0].2.ask), (189.0, 189.5));
}

/// The real-time twin of the sequence above reports `RealTime`, also once.
#[test]
fn a_real_time_tick_sequence_reports_a_real_time_stream() {
    let sink = pump(&[
        price(TickType::Bid, 1.0850),
        price(TickType::Ask, 1.0851),
        price(TickType::Bid, 1.0849),
    ]);
    assert_eq!(labels(&sink), vec![("quotes".to_string(), StreamDelay::RealTime)]);
    assert_eq!(sink.quotes().len(), 2);
}

/// The label follows the TICKS, not the request: a stream that turns real-time mid-way (or back)
/// reports each change once; a quote is only as fresh as its staler side; IB's frozen
/// `marketDataType` message relabels the next quote `Frozen`, and a later real-time one clears it.
#[test]
fn the_label_changes_with_the_ticks_and_each_change_is_reported_once() {
    use ibapi::market_data::MarketDataType;
    let sink = pump(&[
        price(TickType::DelayedBid, 10.0),
        price(TickType::Ask, 10.1), // one side delayed -> the quote is delayed
        price(TickType::Bid, 10.0), // both real-time now
        TickTypes::MarketDataType(MarketDataType::DelayedFrozen),
        price(TickType::Bid, 10.0),
        TickTypes::MarketDataType(MarketDataType::Realtime),
        price(TickType::Ask, 10.2),
    ]);
    assert_eq!(
        labels(&sink).into_iter().map(|(_, d)| d).collect::<Vec<_>>(),
        vec![
            StreamDelay::DELAYED,
            StreamDelay::RealTime,
            StreamDelay::Frozen,
            StreamDelay::RealTime
        ]
    );
}

/// Nothing is labelled before there is a quote to label.
#[test]
fn no_label_before_both_sides_are_priced() {
    let mut accumulator = QuoteAccumulator::default();
    assert_eq!(accumulator.delay(), None);
    assert!(accumulator.apply(&price(TickType::DelayedBid, 5.0)).is_none());
    assert_eq!(accumulator.take_delay_change(), None);
    assert!(accumulator.apply(&price(TickType::DelayedAsk, 5.1)).is_some());
    assert_eq!(accumulator.take_delay_change(), Some(StreamDelay::DELAYED));
    assert_eq!(accumulator.take_delay_change(), None, "reported once");
}

/// IB's `marketDataType` message relabels the stream AT ONCE: the label is sent from that tick,
/// which yields no quote, not held back until the next price moves.
#[test]
fn a_market_data_type_relabel_is_sent_from_its_own_tick() {
    use ibapi::market_data::MarketDataType;
    let sink = RecordingSink::default();
    let mut accumulator = QuoteAccumulator::default();
    let mut step = |t: TickTypes| forward_quote_tick(&mut accumulator, &t, aapl(), &sink);
    step(price(TickType::DelayedBid, 10.0));
    step(price(TickType::DelayedAsk, 10.1));
    let quotes_before = sink.quotes().len();
    step(TickTypes::MarketDataType(MarketDataType::DelayedFrozen));
    assert_eq!(sink.quotes().len(), quotes_before, "a relabel moves no price");
    assert_eq!(
        labels(&sink).into_iter().map(|(_, d)| d).collect::<Vec<_>>(),
        vec![StreamDelay::DELAYED, StreamDelay::Frozen],
        "the frozen label left with its own tick"
    );
    assert!(sink.calls().last().unwrap().starts_with("data_delay:"), "{:?}", sink.calls());
}

// ---- the price a facts ask reads a market-rule BAND off (decision 0220) ----

/// A bid, an ask, a last and a closing price, real-time or delayed, tell the band; sizes, volumes, a non-price tick, a
/// zero or negative or unset price (IB sends -1) and the market-data-type message do not.
#[test]
fn only_a_real_price_tick_tells_the_band_of_a_stock() {
    use ibapi::market_data::MarketDataType;
    use vike_ibkr::feed::socket::map::reference_price_of;
    for kind in [
        TickType::Bid,
        TickType::Ask,
        TickType::Last,
        TickType::Close,
        TickType::DelayedBid,
        TickType::DelayedAsk,
        TickType::DelayedLast,
        TickType::DelayedClose,
    ] {
        let label = format!("{kind:?}");
        assert_eq!(reference_price_of(&price(kind, 213.4)), Some(213.4), "{label}");
    }
    assert_eq!(
        reference_price_of(&price(TickType::High, 214.0)),
        None,
        "a session high is not a price of now"
    );
    assert_eq!(
        reference_price_of(&price(TickType::Bid, -1.0)),
        None,
        "IB's -1: no price on that side"
    );
    assert_eq!(reference_price_of(&price(TickType::Last, 0.0)), None);
    assert_eq!(reference_price_of(&price(TickType::Last, f64::NAN)), None);
    assert_eq!(reference_price_of(&TickTypes::MarketDataType(MarketDataType::Delayed)), None);
    assert_eq!(
        reference_price_of(&TickTypes::Size(TickSize {
            tick_type: TickType::BidSize,
            size: 300.0
        })),
        None
    );
}
