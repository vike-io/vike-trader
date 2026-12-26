//! LIVE OKX candle-feed smoke (network, NO creds — public candle stream):
//!     cargo test -p vike-okx --test integration -- --ignored --nocapture okx_candle_feed_smoke::
//!
//! The candle stream of okx's market-data engine (`feed::bus::OkxBus`; `subscribe_bars`, the path every okx mount's `on_bar` rides) must
//! deliver a bar: the REST seed AND a live `candle<bar>` frame. It did not for as long as the lane dialled the
//! PUBLIC socket: OKX serves the candle channels on the business socket only and answers a candle subscribe on
//! the public one with a "wrong URL or channel" error, so the seed arrived and no live bar ever followed
//! (found by a live runtime mount whose `on_bar` never ran). A still-forming bar arrives within a second of the
//! subscribe, so the deadline needs no bar close. Keyless, like `okx_trades_feed_smoke`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_data::{DataClient, DataClientSink, RecordingSink};

/// The USER name of `BTC-USDT-SWAP` (decision 0290): the lane subscribes its kept row's instId.
const SYMBOL: &str = "BTCUSDT.P";
const INTERVAL: &str = "1m";

/// A session client of an okx engine on the release seed's rows, at today's numbers.
pub(crate) fn client(
    sink: Arc<dyn DataClientSink>,
) -> vike_bridge_core::data_client::bus::client::DataClientBusClient<vike_okx::feed::bus::OkxBus> {
    let bus = vike_okx::feed::bus::OkxBus::new(&vike_venues::venue_urls::VenueUrls::seed("okx"))
        .expect("the seed's okx data rows");
    let engine = vike_bridge_core::data_client::bus::engine::DataClientBusEngine::new(
        bus,
        vike_okx::feed::bus::row_for_tests(1),
    )
    .expect("served");
    vike_bridge_core::data_client::bus::client::DataClientBusClient::new(
        Arc::new(engine),
        sink,
        || {},
    )
}

#[test]
#[ignore = "network — public OKX candle stream, run manually (see module doc)"]
fn okx_candle_feed_delivers_live_bars() {
    vike_log::test_init();
    vike_okx::instrument::kept_list_for_tests();

    let sink = Arc::new(RecordingSink::default());
    let mut feeds = client(Arc::clone(&sink) as Arc<dyn DataClientSink>);
    let interval =
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval");
    let id = feeds
        .subscribe_bars(vike_marketdata::Symbol::new(SYMBOL), interval)
        .expect("subscribe_bars ok");

    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let live: Vec<_> = sink.forming_bars().into_iter().chain(sink.closed_bars()).collect();
        if let Some((venue, symbol, interval, bar)) = live.first()
            && !sink.seeded_bars().is_empty()
        {
            assert!(bar.close > 0.0 && bar.high >= bar.low, "a sane candle: {bar:?}");
            eprintln!(
                "okx live bar: {venue}/{symbol}@{interval} ts={} close={}",
                bar.timestamp, bar.close
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no live {INTERVAL} bar for {SYMBOL} after 25s (seed delivered: {}) — the kline lane dials a socket \
             OKX does not serve candles on, or the stream is down",
            !sink.seeded_bars().is_empty()
        );
        std::thread::sleep(Duration::from_millis(200));
    }

    feeds.unsubscribe(id);
    feeds.shutdown();
}
