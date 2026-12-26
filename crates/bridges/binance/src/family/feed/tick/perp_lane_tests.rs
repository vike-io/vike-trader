use super::*;

/// Binance's spot and USDⓈ-M table on the release's rows: the hosts a fresh box dials.
fn binance_urls() -> UrlTable {
    crate::feed::seeded_tables().linear
}

/// Real frames, captured live 2026-08-02 from `wss://fstream.binance.com/ws/btcusdt@trade`.
const WEBSOCKET_RAW: &str = r#"{"e":"trade","E":1785701708157,"T":1785701708156,"s":"BTCUSDT","t":7947574407,"p":"63437.30","q":"0.003","X":"MARKET","m":false,"st":1}"#;
/// Real body, captured live from `GET /fapi/v1/trades?symbol=BTCUSDT&limit=2`.
const REST_RAW: &str = r#"[{"id":7947579848,"price":"63440.80","qty":"0.001","quoteQty":"63.44","time":1785702045391,"isBuyerMaker":true,"isRPITrade":false}]"#;

#[test]
fn the_raw_websocket_frame_decodes_with_its_trade_id() {
    let t = websocket_raw_trade("BTCUSDT.P", WEBSOCKET_RAW).expect("decodes");
    assert_eq!(t.id, 7_947_574_407, "`t`, the RAW trade id");
    assert_eq!(t.tick.timestamp, 1_785_701_708_156, "`T` (trade time), not `E` (event time)");
    assert_eq!(t.tick.price, 63437.30);
    assert_eq!(t.tick.size, 0.003);
    assert!(!t.tick.is_buyer_maker);
    assert_eq!(t.tick.symbol, "BTCUSDT.P", "the SERIES label, never the wire `s`");
}

/// The REST array uses entirely different field NAMES for the same five values — one struct
/// covers both only because every field carries an alias.
#[test]
fn the_raw_rest_body_decodes_with_the_same_id_space() {
    let v = rest_raw_trades("BTCUSDT.P", REST_RAW);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].id, 7_947_579_848);
    assert_eq!(v[0].tick.timestamp, 1_785_702_045_391);
    assert_eq!(v[0].tick.price, 63440.80);
    assert!(v[0].tick.is_buyer_maker);
}

/// Each decoder rejects the OTHER lane's frame, so a lane/decoder mismatch fails loudly at the
/// first frame instead of silently ignoring every one of them — which is exactly how the dead
/// `@aggTrade` subscription looked from the inside.
#[test]
fn the_two_decoders_do_not_accept_each_others_frames() {
    let agg = r#"{"e":"aggTrade","E":1,"s":"BTCUSDT","a":5,"p":"1.0","q":"2.0","T":3,"m":false}"#;
    assert!(websocket_raw_trade("S", agg).is_none(), "raw decoder must reject an aggTrade event");
    assert!(
        websocket_agg_trade("S", WEBSOCKET_RAW).is_none(),
        "agg decoder must reject a trade event"
    );
}

/// **One tick is one single fill on every Binance book** (the owner's ruling of 2026-12-02): the tape the
/// recorder stores IS the stream the strategy lane's tick pump holds (one engine stream, `@trade`), spot and
/// perp alike, on the PUBLIC class door. Aster's two books stay on `@aggTrade` (it records no tape).
#[test]
fn every_binance_book_rides_the_raw_trade_stream() {
    for perp in [false, true] {
        assert_eq!(trades_stream(&binance_urls(), perp), "@trade", "perp {perp}");
        assert_eq!(trades_route(&binance_urls(), perp), binance_urls().public_websocket(perp));
    }
    assert_eq!(trades_route(&binance_urls(), true), "wss://fstream.binance.com/public");
    assert_eq!(trades_route(&binance_urls(), false), "wss://stream.binance.com:9443");
}

/// The warmup URL must ride the SAME lane as the stream, or the warm-up's splice by id compares two
/// unrelated sequences and nothing ever dedups.
#[test]
fn the_warmup_url_follows_the_lane() {
    assert_eq!(
        trades_rest_url(&binance_urls(), "BTCUSDT", true, 1000),
        "https://fapi.binance.com/fapi/v1/trades?symbol=BTCUSDT&limit=1000"
    );
    assert_eq!(
        trades_rest_url(&binance_urls(), "BTCUSDT", false, 1000),
        "https://api.binance.com/api/v3/trades?symbol=BTCUSDT&limit=1000"
    );
    let aggregated = UrlTable { spot_trades_lane: TradesLane::Aggregated, ..binance_urls() };
    assert_eq!(
        trades_rest_url(&aggregated, "BTCUSDT", false, 1000),
        agg_trades_rest_url(&aggregated, "BTCUSDT", false, 1000, None),
        "an aggregate spot lane still goes through the aggTrades builder"
    );
}

/// Binance spot's `GET /api/v3/trades` element (its documented shape: `id`, `price`, `qty`, `quoteQty`,
/// `time`, `isBuyerMaker`, `isBestMatch`) decodes through the raw lane's one wire struct, in the `@trade`
/// id space.
#[test]
fn the_spot_raw_rest_body_decodes() {
    let body = r#"[{"id":28457,"price":"4.00000100","qty":"12.00000000","quoteQty":"48.000012","time":1499865549590,"isBuyerMaker":true,"isBestMatch":true}]"#;
    let v = rest_raw_trades("BTCUSDT", body);
    assert_eq!(v.len(), 1);
    assert_eq!((v[0].id, v[0].tick.timestamp), (28_457, 1_499_865_549_590));
    assert_eq!((v[0].tick.price, v[0].tick.size), (4.000_001, 12.0));
    assert!(v[0].tick.is_buyer_maker);
}

/// **The routed futures socket (decision 0251): a stream dials the path of its CLASS.** `@trade` is
/// public class and `@aggTrade` is market class, so a venue on the aggregate lane dials `/market`, not
/// the legacy path where that stream was measured silent (0 frames against 52 on `/market`, 2026-10-31).
#[test]
fn the_aggregate_lane_dials_the_market_class_the_raw_lane_the_public_one() {
    let aggregated = UrlTable {
        spot_trades_lane: TradesLane::Aggregated,
        perp_trades_lane: TradesLane::Aggregated,
        ..binance_urls()
    };
    assert_eq!(trades_route(&aggregated, true), "wss://fstream.binance.com/market");
    assert_eq!(trades_stream(&aggregated, true), "@aggTrade");
    assert_eq!(
        trades_route(&aggregated, false),
        "wss://stream.binance.com:9443",
        "spot has no classes"
    );
}

/// A venue that serves every stream on one path (aster, measured 2026-10-31: `/ws`, `/market` and
/// `/public` all answer every stream) leaves both class paths empty and so dials exactly what it
/// dialled before the layout existed, for every stream of the family.
#[test]
fn a_venue_without_classes_dials_one_path_for_every_stream() {
    let flat = UrlTable { perp_market_path: "", perp_public_path: "", ..binance_urls() };
    assert_eq!(flat.market_websocket(true), "wss://fstream.binance.com");
    assert_eq!(flat.public_websocket(true), "wss://fstream.binance.com");
    let aggregated = UrlTable { perp_trades_lane: TradesLane::Aggregated, ..flat };
    assert_eq!(trades_route(&aggregated, true), "wss://fstream.binance.com");
}

/// The class doors for Binance's own table: market and public on the futures host, one host for
/// spot. Klines and marks ride the market door, the book, the top and the raw tape the public one
/// (`crate::family::feed::bus`'s `FamilyBus::wire`, pinned per stream in `crate::feed`'s tests).
#[test]
fn binances_class_doors() {
    assert_eq!(binance_urls().market_websocket(true), "wss://fstream.binance.com/market");
    assert_eq!(binance_urls().public_websocket(true), "wss://fstream.binance.com/public");
    assert_eq!(binance_urls().market_websocket(false), "wss://stream.binance.com:9443");
    assert_eq!(binance_urls().public_websocket(false), "wss://stream.binance.com:9443");
}
