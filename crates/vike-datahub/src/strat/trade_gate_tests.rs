//! The gate's switch rules with no socket: one source of a pair's trades at a time, nothing handed twice across a
//! switch, and a pair that never switches handed on untouched.

use vike_data::RecordingSink;
use vike_model::Venue;

use super::*;

fn trade(ts: i64, price: f64) -> TickTrade {
    TickTrade {
        timestamp: ts,
        local_timestamp: 0,
        price,
        size: 1.0,
        is_buyer_maker: false,
        symbol: Default::default(),
    }
}

fn key(symbol: &str) -> InstrumentKey {
    InstrumentKey::new(Venue::Bybit, symbol)
}

/// What the wire was handed: `(symbol, time, price)`, in order.
fn handed(wire: &RecordingSink) -> Vec<(String, i64, f64)> {
    wire.trades().into_iter().map(|(_, s, t)| (s, t.timestamp, t.price)).collect()
}

/// **One source at a time, nothing twice.** The feed's trades pass until the pair is switched to its fold; then only
/// the fold's, from the first one newer than the last handed (a trade of that millisecond may be one the feed already
/// handed), and every one after it, the same millisecond's included. Switched back, the feed's, on the same rule. A
/// pair never switched is handed on untouched throughout.
#[test]
fn a_pair_hears_one_source_and_a_switch_hands_nothing_twice() {
    let wire = Arc::new(RecordingSink::default());
    let gate = DataClientSinkTradeGate::new(Arc::clone(&wire) as Arc<dyn DataClientSink>);
    let (a, b) = (key("A"), key("B"));
    gate.trade(a, trade(10, 1.0));
    gate.trade(a, trade(11, 1.1));
    gate.hear_from_fold(a.symbol, true);
    gate.trade(a, trade(12, 1.2)); // the feed's: dropped from the switch on
    gate.fold_trade(a, &trade(11, 1.1)); // no newer than the last handed: maybe the feed's own
    gate.fold_trade(a, &trade(12, 1.2));
    gate.fold_trade(a, &trade(12, 1.25)); // the same millisecond, after the switch's first: handed
    gate.trade(b, trade(12, 9.0)); // another pair: untouched
    gate.hear_from_fold(a.symbol, false);
    gate.fold_trade(a, &trade(13, 1.3)); // the fold's: dropped from the switch back on
    gate.trade(a, trade(12, 1.25));
    gate.trade(a, trade(14, 1.4));
    let want: Vec<(String, i64, f64)> = vec![
        ("A".into(), 10, 1.0),
        ("A".into(), 11, 1.1),
        ("A".into(), 12, 1.2),
        ("A".into(), 12, 1.25),
        ("B".into(), 12, 9.0),
        ("A".into(), 14, 1.4),
    ];
    assert_eq!(handed(&wire), want);
}

/// A pair switched before any trade of it was handed (a count key subscribed before the trades, the tradehub's order)
/// loses nothing: the fold's first trade passes whatever its time. Saying the same source again is no switch.
#[test]
fn a_switch_before_the_first_trade_loses_nothing() {
    let wire = Arc::new(RecordingSink::default());
    let gate = DataClientSinkTradeGate::new(Arc::clone(&wire) as Arc<dyn DataClientSink>);
    let a = key("A");
    gate.hear_from_fold(a.symbol, true);
    gate.fold_trade(a, &trade(5, 1.0));
    gate.hear_from_fold(a.symbol, true);
    gate.fold_trade(a, &trade(5, 1.1));
    let want: Vec<(String, i64, f64)> = vec![("A".into(), 5, 1.0), ("A".into(), 5, 1.1)];
    assert_eq!(handed(&wire), want);
}
