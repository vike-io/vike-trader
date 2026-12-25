//! The binance family on the one market-data engine, against a LOOPBACK venue: a [`Loopback`] venue half wearing a
//! binance `UrlTable` (only a host replaced) and binance's real pieces (its kline volume column), the engine's REAL
//! dial and connections, and a listener that records each dial's request target and pushes the frames of the streams
//! that dial names, as the combined endpoint sends them (`{"stream":…,"data":…}`). What only this can say: the stream a
//! session lane holds is dialled on the path its class lives on, and its frames reach the sink under the lane's name.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use tungstenite::Message;
use tungstenite::handshake::server::{Request, Response};
use vike_binance::family::feed::bus::{FamilyBus, FamilyBusVenue};
use vike_binance::family::history::klines::VolumeColumn;
use vike_binance::family::{FamilySpec, UrlTable};
use vike_binance::feed::{BinanceTables, kline_volume};
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::{DataClientBusEngine, row_for_tests};
use vike_bridge_core::data_client::bus::seed::{DataClientBusSeedCost, DataClientBusSnapshot};
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketNotice;
use vike_data::{RecordingSink, SinkCall};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_urls::VenueUrls;

/// Binance's delta over a given table: lane names are the names asked for, no REST answers (an empty bar seed, a
/// failed book seed), the mark stream paired as binance's default pairs it.
pub(super) struct Loopback {
    pub(super) urls: UrlTable,
}

impl FamilyBusVenue for Loopback {
    const VENUE: vike_model::Venue = vike_binance::VENUE;
    const DISPLAY: &'static str = "Binance";
    const MARK_STREAMS_DEFAULT_ON: bool = true;
    const KEEPALIVE: Option<&'static str> = None;

    fn lane_name(&self, symbol: &str) -> Result<String, String> {
        Ok(symbol.to_string())
    }
    fn family(&self, _lane: &str) -> FamilySpec {
        FamilySpec {
            venue: vike_binance::VENUE,
            display: "Binance",
            urls: self.urls,
            market_keepalive: None,
        }
    }
    fn notice(&self, _route: &str) -> Option<WebsocketSessionMarketNotice> {
        None
    }
    fn depth_snapshot(&self, _lane: &str) -> Result<DataClientBusSnapshot, String> {
        Err("offline".to_string())
    }
    fn seed_cost(&self, _lane: &str) -> DataClientBusSeedCost {
        DataClientBusSeedCost { pool: "loopback", market: VenueRateLimitsMarket::Perp, weight: 20 }
    }
    fn bars_seed(&self, _lane: &str, _interval: BarInterval) -> Result<Vec<Bar>, String> {
        Ok(Vec::new())
    }
    fn kline_volume(&self, lane: &str) -> VolumeColumn {
        kline_volume(lane)
    }
}

/// Binance's spot and USDⓈ-M table over the release's `venue_url` seed: what production dials.
pub(super) fn binance_urls() -> UrlTable {
    BinanceTables::from_urls(&VenueUrls::seed("binance"))
        .expect("the seed holds every binance row")
        .linear
}

/// A loopback listener: each dial's request target goes to the receiver, and each connection is pushed the frames of
/// `frames` whose stream its target names, wrapped as the combined endpoint sends them, then held. Its address
/// (`ws://…`) is leaked on purpose: a `UrlTable` holds `&'static str`, and a test process is short-lived.
pub(super) fn venue(
    frames: &'static [(&'static str, &'static str)],
) -> (&'static str, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let host: &'static str =
        Box::leak(format!("ws://{}", listener.local_addr().expect("local addr")).into_boxed_str());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut target = String::new();
                let read_target = |req: &Request, response: Response| {
                    target = req.uri().to_string();
                    Ok(response)
                };
                let Ok(mut ws) = tungstenite::accept_hdr(stream, read_target) else { return };
                let _ = tx.send(target.clone());
                let named = target.split_once("streams=").map_or("", |(_, list)| list).to_string();
                for (stream, frame) in frames {
                    if named.split('/').any(|n| n == *stream) {
                        let wrapped = format!(r#"{{"stream":"{stream}","data":{frame}}}"#);
                        if ws.send(Message::Text(wrapped.into())).is_err() {
                            return;
                        }
                    }
                }
                while ws.read().is_ok() {}
            });
        }
    });
    (host, rx)
}

/// A session client of an engine over `urls` (the real dial), writing to a recording sink.
pub(super) fn client(
    urls: UrlTable,
) -> (DataClientBusClient<FamilyBus<Loopback>>, Arc<RecordingSink>) {
    let engine =
        DataClientBusEngine::new(FamilyBus(Loopback { urls }), row_for_tests("binance", 1))
            .expect("served");
    let sink = Arc::new(RecordingSink::default());
    let client = DataClientBusClient::new(
        Arc::new(engine),
        Arc::clone(&sink) as Arc<dyn vike_data::DataClientSink>,
        || {},
    );
    (client, sink)
}

/// Wait until `done` holds for what reached `sink` (15 s at most).
pub(super) fn until(sink: &RecordingSink, done: impl Fn(&[SinkCall]) -> bool) -> Vec<SinkCall> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done(&sink.recorded()) {
        assert!(Instant::now() < deadline, "the lane never delivered: {:?}", sink.calls());
        std::thread::sleep(Duration::from_millis(20));
    }
    sink.recorded()
}

/// The request targets `rx` received within a second, sorted.
pub(super) fn targets(rx: &Receiver<String>) -> Vec<String> {
    let mut out =
        vec![rx.recv_timeout(Duration::from_secs(5)).expect("a dial reached the loopback")];
    while let Ok(target) = rx.recv_timeout(Duration::from_secs(1)) {
        out.push(target);
    }
    out.sort();
    out
}
