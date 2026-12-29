// The spot-event descale (EURUSD, and the digits=3 USDJPY regression) is pinned once, by
// `crates/bridges/ctrader/tests/offline/data_mapper.rs`'s `spot_event_descales_to_price` and
// `spot_event_digits3_uses_fixed_1e5_scale_not_10_pow_digits`.
use super::*;
use crate::test_support::{eurusd_symbol_map, usdjpy_symbol_map};

#[test]
fn interval_period_roundtrip() {
    for interval in ["1m", "5m", "15m", "30m", "1h", "4h", "12h", "1d", "1w", "1M"] {
        let period = trendbar_period_for_interval(interval).expect("known interval");
        assert_eq!(interval_for_trendbar_period(period).to_string(), interval);
    }
    assert!(trendbar_period_for_interval("1s").is_none());
}

#[test]
fn trendbar_decodes_delta_encoded_ohlc() {
    let symbols = eurusd_symbol_map();
    let tb = ProtoOaTrendbar {
        volume: 42,
        period: Some(ProtoOaTrendbarPeriod::M1 as i32),
        low: Some(113900),
        delta_open: Some(5),
        delta_close: Some(12),
        delta_high: Some(20),
        utc_timestamp_in_minutes: Some(1000),
    };
    let event = ProtoOaSpotEvent { symbol_id: 1, trendbar: vec![tb], ..Default::default() };
    let bars = spot_to_bars(&event, &symbols);
    assert_eq!(bars.len(), 1);
    let (symbol, interval, bar) = &bars[0];
    assert_eq!(symbol, "EURUSD");
    assert_eq!(interval.to_string(), "1m");
    assert_eq!(bar.timestamp, 1000 * 60_000);
    assert!((bar.low - 1.139).abs() < 1e-9);
    assert!((bar.open - 1.13905).abs() < 1e-9);
    assert!((bar.close - 1.13912).abs() < 1e-9);
    assert!((bar.high - 1.1392).abs() < 1e-9);
    assert_eq!(bar.volume, 42.0);
}

/// Live-verified regression: trendbar OHLC (low + deltas) on a `digits=3` symbol (USDJPY)
/// also descales by the fixed 1e5 scale, not `10^digits`. Raw `low=16231200` -> `162.312`.
#[test]
fn trendbar_decodes_delta_encoded_ohlc_digits3_uses_fixed_scale() {
    let symbols = usdjpy_symbol_map();
    let tb = ProtoOaTrendbar {
        volume: 7,
        period: Some(ProtoOaTrendbarPeriod::M1 as i32),
        low: Some(16231200),
        delta_open: Some(500),
        delta_close: Some(1200),
        delta_high: Some(2000),
        utc_timestamp_in_minutes: Some(2000),
    };
    let event = ProtoOaSpotEvent { symbol_id: 4, trendbar: vec![tb], ..Default::default() };
    let bars = spot_to_bars(&event, &symbols);
    assert_eq!(bars.len(), 1);
    let (symbol, interval, bar) = &bars[0];
    assert_eq!(symbol, "USDJPY");
    assert_eq!(interval.to_string(), "1m");
    assert_eq!(bar.timestamp, 2000 * 60_000);
    assert!((bar.low - 162.312).abs() < 1e-6, "low={}", bar.low);
    assert!((bar.open - 162.317).abs() < 1e-6, "open={}", bar.open);
    assert!((bar.close - 162.324).abs() < 1e-6, "close={}", bar.close);
    assert!((bar.high - 162.332).abs() < 1e-6, "high={}", bar.high);
    assert_eq!(bar.volume, 7.0);
}

#[test]
fn trendbar_missing_field_is_skipped() {
    let symbols = eurusd_symbol_map();
    let tb = ProtoOaTrendbar {
        volume: 1,
        period: Some(ProtoOaTrendbarPeriod::M1 as i32),
        low: None, // missing — incomplete entry
        delta_open: Some(5),
        delta_close: Some(12),
        delta_high: Some(20),
        utc_timestamp_in_minutes: Some(1000),
    };
    let event = ProtoOaSpotEvent { symbol_id: 1, trendbar: vec![tb], ..Default::default() };
    assert!(spot_to_bars(&event, &symbols).is_empty());
}

#[test]
fn spot_to_bars_unknown_symbol_is_empty() {
    let symbols = eurusd_symbol_map();
    let event = ProtoOaSpotEvent { symbol_id: 999, ..Default::default() };
    assert!(spot_to_bars(&event, &symbols).is_empty());
}

#[test]
fn trendbar_period_ms_matches_known_durations() {
    assert_eq!(trendbar_period_ms(ProtoOaTrendbarPeriod::M1), 60_000);
    assert_eq!(trendbar_period_ms(ProtoOaTrendbarPeriod::M5), 5 * 60_000);
    assert_eq!(trendbar_period_ms(ProtoOaTrendbarPeriod::H1), 3_600_000);
    assert_eq!(trendbar_period_ms(ProtoOaTrendbarPeriod::D1), 86_400_000);
}

/// A modify floors the volume to the step below; a new order keeps the nearest step. The nearest step can be
/// ABOVE the quantity the pre-trade gate judged (1.6 steps -> 2 steps), which a modify must never carry.
#[test]
fn a_modified_volume_rounds_down_and_a_new_order_rounds_to_the_nearest_step() {
    let grid = VolumeGrid {
        lot_size: 10_000_000,
        min_volume: 100_000,
        step_volume: 100_000,
        max_volume: 0,
    };
    assert_eq!(round_volume(160_000, grid, false), Some(200_000), "a new order: nearest");
    assert_eq!(round_volume(160_000, grid, true), Some(100_000), "a modify: down");
    assert_eq!(round_volume(200_000, grid, true), Some(200_000), "on the grid: unchanged");
    assert_eq!(round_volume(99_999, grid, true), None, "down below the minimum is refused");
    let capped = VolumeGrid { max_volume: 300_000, ..grid };
    assert_eq!(round_volume(999_999, capped, true), Some(300_000), "the cap still applies");
}

/// A cancel's `errorCode` is its cause where cTrader's code says one (K1b), else `VenueUnknown` (its words said at
/// WARN); no code is the venue's. Every word of the proto's two error enums is pinned: the mapped ones to their
/// cause, every other one to `VenueUnknown`.
#[test]
fn a_cancel_code_is_its_cause_or_unknown() {
    let order = OrderIdKey::EMPTY;
    let mapped = [
        ("NOT_ENOUGH_MONEY", CancelCause::Margin),
        ("MARKET_CLOSED", CancelCause::MarketHalted),
        ("SYMBOL_HAS_HOLIDAY", CancelCause::MarketHalted),
        ("NO_QUOTES", CancelCause::MarketHalted),
        ("RET_ACCOUNT_DISABLED", CancelCause::VenueAdmin),
        ("POSITION_NOT_FOUND", CancelCause::ReduceOnly),
        ("POSITION_NOT_OPEN", CancelCause::ReduceOnly),
    ];
    let open_api = (0..1000).filter_map(|n| ProtoOaErrorCode::try_from(n).ok());
    let common = (0..1000).filter_map(|n| ProtoErrorCode::try_from(n).ok());
    let words: Vec<&str> = open_api
        .map(|c| c.as_str_name())
        .chain(common.map(|c| c.as_str_name()))
        .chain(["SOME_BROKER_CODE", "not_enough_money"])
        .collect();
    for (word, _) in &mapped {
        assert!(words.contains(word), "{word} is a word of the proto");
    }
    for word in words {
        let want =
            mapped.iter().find(|(w, _)| *w == word).map_or(CancelCause::VenueUnknown, |m| m.1);
        assert_eq!(cancel_cause(word, order), want, "{word}");
    }
    assert_eq!(cancel_cause("", order), CancelCause::Venue);
}

/// The spot events [`quote_cost`] measures.
const COST_SPOTS: usize = 100_000;

/// Every measured spot event's quote key built the way the dispatch built it BEFORE the id was read by the number: the
/// id's broker name, then its user name through the process-wide memo (`SymbolMap::user_name_of`: a lock, a hash of the
/// text, a `String`), then interned again (`InstrumentKey::new`). Out of line so callgrind counts it by name.
#[inline(never)]
fn key_all_by_text(spots: &[ProtoOaSpotEvent], symbols: &SymbolMap) -> usize {
    (0..COST_SPOTS)
        .filter_map(|i| {
            let spot = &spots[i % spots.len()];
            let bid = spot.bid? as f64 / RELATIVE_PRICE_SCALE;
            let ask = spot.ask? as f64 / RELATIVE_PRICE_SCALE;
            let name = symbols.user_name_of(spot.symbol_id)?;
            let key = vike_model::InstrumentKey::new(VENUE, &name);
            Some(key.symbol.len() + usize::from(bid < ask))
        })
        .sum()
}

/// The same keys as the dispatch builds them now: [`spot_to_quote`], the id read by the number
/// (`SymbolMap::user_symbol_of`), and the handle copied into the key.
#[inline(never)]
fn key_all(spots: &[ProtoOaSpotEvent], symbols: &SymbolMap) -> usize {
    (0..COST_SPOTS)
        .filter_map(|i| spot_to_quote(&spots[i % spots.len()], symbols))
        .map(|(symbol, bid, ask)| {
            let key = vike_model::InstrumentKey { venue: VENUE, symbol };
            key.symbol.len() + usize::from(bid < ask)
        })
        .sum()
}

/// **What keying one spot event costs, by the name's text against by the venue's number** (print-only), over the six
/// instruments of the test broker, each already asked for (a subscription's `wire_name` remembered its pair). Per spot
/// event is `key_all_by_text`'s and `key_all`'s inclusive count over [`COST_SPOTS`], under callgrind on a lane
/// (release, one test per process):
///
/// ```text
/// cargo test -p vike-ctrader --release --lib --no-run
/// valgrind --tool=callgrind --callgrind-out-file=tmp/cg.quote <lib test binary> --ignored --exact \
///   feed::decode::decode_tests::quote_cost --test-threads=1
/// callgrind_annotate --inclusive=yes tmp/cg.quote | grep key_all
/// ```
#[test]
#[ignore = "a measurement, not a gate: run under callgrind on a lane (its doc)"]
fn quote_cost() {
    use crate::test_support::{KEPT_FOR_TESTS, kept_list_for_tests, listed};
    kept_list_for_tests();
    let symbols = SymbolMap::from_lists(&listed(&KEPT_FOR_TESTS));
    let spots: Vec<ProtoOaSpotEvent> = KEPT_FOR_TESTS
        .iter()
        .map(|&(symbol_id, wire, ..)| {
            let user = crate::instrument::names::user_name(wire).expect("a kept row");
            crate::instrument::names::wire_name(&user).expect("its broker name");
            ProtoOaSpotEvent {
                symbol_id,
                bid: Some(113_911),
                ask: Some(113_912),
                ..Default::default()
            }
        })
        .collect();
    let by_text = key_all_by_text(&spots, &symbols);
    let by_number = key_all(&spots, &symbols);
    assert_eq!(by_number, by_text, "both paths key every spot event alike");
    println!("QUOTE-COST {COST_SPOTS} spot events over {} instruments ({by_number})", spots.len());
}
