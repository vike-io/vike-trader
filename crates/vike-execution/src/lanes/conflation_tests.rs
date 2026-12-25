//! Conflation of the market-data lane: real-mark, bar-close and top-of-book ticks keep separate slots.

use super::*;
use std::sync::atomic::Ordering;

fn tick(px: f64, ts: i64) -> MarketTick {
    MarketTick { key: InstrumentKey::new(Venue::Sim, "BTCUSDT"), price: px, timestamp: ts }
}

/// Mark-slot semantics: real-mark (`publish`) and candle-close (`publish_bar_close`)
/// ticks conflate INDEPENDENTLY — a 1s-cadence real-mark stream can never overwrite a kline
/// feed's bar-close tick for the same (venue, symbol), and only a SAME-lane overwrite counts
/// as a conflation drop.
#[test]
fn bar_close_and_mark_ticks_conflate_in_separate_slots() {
    let (_bars, market, _rx) = market_data_channel(8);
    market.publish(tick(101.0, 1));
    market.publish_bar_close(tick(100.0, 2));
    market.publish_bar_close(tick(99.0, 3)); // conflates the previous BAR-CLOSE tick only
    {
        let st = market.inner.state.lock().unwrap();
        assert_eq!(st.slots.len(), 1, "one real-mark slot");
        assert_eq!(st.slots[0].price, 101.0, "the real mark survives bar-close publishes");
        assert_eq!(st.bar_close_slots.len(), 1, "one bar-close slot");
        assert_eq!(st.bar_close_slots[0].price, 99.0, "bar-close latest-wins in its own slot");
    }
    assert_eq!(
        market.inner.drops.load(Ordering::Relaxed),
        1,
        "only the same-lane overwrite counts as a conflation drop"
    );
}

/// A TOP of book (`publish_top`) keeps a slot of its own: a real mark of the same symbol neither
/// conflates it away nor is conflated by it, and its latest bid and ask win together.
#[test]
fn a_top_of_book_conflates_in_its_own_slot_beside_the_real_mark() {
    let (_bars, market, mut rx) = market_data_channel(8);
    market.publish(tick(101.0, 1));
    let key = InstrumentKey::new(Venue::Sim, "BTCUSDT");
    market.publish_top(key, 100_000.0, 100_010.0, 2);
    market.publish_top(key, 100_001.0, 100_011.0, 3);
    {
        let st = market.inner.state.lock().unwrap();
        assert_eq!(st.slots[0].price, 101.0, "the real mark survives");
        assert_eq!(st.top_slots.len(), 1);
        assert_eq!(st.top_slots[0], (100_001.0, 100_011.0, 3), "latest-wins, both sides together");
    }
    assert_eq!(market.inner.drops.load(Ordering::Relaxed), 1, "one same-lane overwrite");
    assert!(matches!(rx.try_recv(), Ok(Ingest::Market)), "one marker for the lot");
}

/// "Marked" is honest: when the ingest queue is FULL the marker is not queued and `marker_in_flight`
/// stays false, the tick safe in its slot; the next publish queues the marker once there is room. A
/// producer never holds a marker "in flight" that the core was not handed (`MarketSender::arm_marker`
/// sets the flag only after `try_send` accepted it).
#[test]
fn a_full_ingest_queue_leaves_the_marker_unsent_and_the_next_publish_retries_it() {
    let (bars, market, mut rx) = market_data_channel(1);
    bars.ingest.try_send(Ingest::Watchdog).expect("the queue has room for one message");
    market.publish(tick(101.0, 1));
    {
        let st = market.inner.state.lock().unwrap();
        assert!(!st.marker_in_flight, "the marker was refused, so nothing is in flight");
        assert_eq!(st.slots[0].price, 101.0, "the tick waits in its slot");
    }
    assert!(matches!(rx.try_recv(), Ok(Ingest::Watchdog)));
    market.publish(tick(102.0, 2));
    assert!(market.inner.state.lock().unwrap().marker_in_flight, "queued once there is room");
    assert!(matches!(rx.try_recv(), Ok(Ingest::Market)));
}

/// The bar lane's series numbers (`BarSender::series_no`): every clone of one sender hands one number per key, dense
/// from 0 in the order the keys were first asked, and asked again the same; another channel's registry is its own.
#[test]
fn clones_of_one_bar_sender_number_each_series_once_densely() {
    let (bars, _market, _rx) = market_data_channel(1);
    let clone = bars.clone();
    let key = |symbol: &str, interval: &str| {
        SeriesKey::from_words("sim", symbol, interval).expect("a roster venue")
    };
    let numbers = [
        bars.series_no(key("BTCUSDT", "1m")),
        clone.series_no(key("ETHUSDT", "1m")),
        clone.series_no(key("BTCUSDT", "5m")),
        bars.series_no(key("ETHUSDT", "1m")),
        clone.series_no(key("BTCUSDT", "1m")),
    ];
    assert_eq!(numbers.map(SeriesLaneNo::index), [0, 1, 2, 1, 0]);
    let (other, _market, _rx) = market_data_channel(1);
    assert_eq!(other.series_no(key("BTCUSDT", "5m")).index(), 0, "another channel numbers its own");
    assert_eq!(SeriesLaneNo::default(), SeriesLaneNo::NONE);
}
