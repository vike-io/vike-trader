//! Which mounts a bar, a tick, a feed status, a params update, a mark and a reference quote reach.

use super::*;

/// A CLOSED bar reaches a mount's own symbol or a declared leg's, on the mount's venue, at the
/// mount's interval.
#[test]
fn a_bar_reaches_the_own_symbol_or_a_leg_at_the_mounts_interval() {
    let one_m = Audience::Bar { interval: bar_interval("1m") };
    let five_m = Audience::Bar { interval: bar_interval("5m") };
    pin(&[
        // the own symbol: every 1m mount on BTCUSDT (the 5m one is another series)
        ("sim", "BTCUSDT", one_m, &[0, 3, 4]),
        ("sim", "BTCUSDT", five_m, &[1]),
        // a declared same-venue leg: slots 0 and 4 hear ETHUSDT beside its own mount, slot 2
        ("sim", "ETHUSDT", one_m, &[0, 2, 4]),
        // the wrong interval: nobody trades ETHUSDT at 5m, and a leg is a leg at its mount's interval
        ("sim", "ETHUSDT", five_m, &[]),
        ("sim", "BTCUSDT", Audience::Bar { interval: bar_interval("15m") }, &[]),
        // the wrong venue: a leg declared on `okx` is not a bar of `okx`
        ("okx", "BTCUSDT", one_m, &[]),
        ("okx", "BTC-USDT-SWAP", one_m, &[]),
        // slot 5: its own symbol and its leg, both on its own venue
        ("sim", "ADAUSDT", one_m, &[5]),
        ("sim", "XRPUSDT", one_m, &[5]),
    ]);
}

/// A quote / trade / book reaches a mount's own symbol or a declared leg's SYMBOL, at any interval,
/// on the mount's own venue, and never a message of another venue.
#[test]
fn a_tick_reaches_the_own_symbol_or_a_leg_at_any_interval() {
    pin(&[
        // the own symbol, at either interval (a tick belongs to no interval): slot 1 is the 5m mount
        ("sim", "BTCUSDT", Audience::Tick, &[0, 1, 3, 4]),
        // a declared leg beside the plain mount on the same symbol
        ("sim", "ETHUSDT", Audience::Tick, &[0, 2, 4]),
        // the wrong venue: nobody trades on `okx`, so nothing on it is anyone's tick
        ("okx", "BTCUSDT", Audience::Tick, &[]),
        ("okx", "BTC-USDT-SWAP", Audience::Tick, &[]),
        ("sim", "SOLUSDT", Audience::Tick, &[]),
        // slot 5: its own symbol and its leg (a leg naming the mount's own venue)
        ("sim", "ADAUSDT", Audience::Tick, &[5]),
        ("sim", "XRPUSDT", Audience::Tick, &[5]),
    ]);
}

/// The tick rule matches a leg by SYMBOL and ignores the leg's venue: slots 3 and 4 declare
/// BTC-USDT-SWAP on `okx` and still hear the `sim` message of that symbol, on their own venue. The
/// message of `okx` itself never reaches them here (the venue test), it rides `Audience::Reference`.
/// This is current behaviour, pinned so that it is only ever changed on purpose.
#[test]
fn a_tick_ignores_the_venue_a_leg_names() {
    pin(&[
        ("sim", "BTC-USDT-SWAP", Audience::Tick, &[3, 4]),
        ("okx", "BTC-USDT-SWAP", Audience::Tick, &[]),
        ("okx", "BTC-USDT-SWAP", Audience::Reference, &[3, 4]),
    ]);
}

/// Feed status and flow reach the mount's OWN pair only, at any interval; a declared leg is not
/// consulted.
#[test]
fn feed_status_and_flow_reach_the_own_pair_only() {
    pin(&[
        ("sim", "BTCUSDT", Audience::OwnPair, &[0, 1, 3, 4]),
        // ETHUSDT is slot 2's own pair and a LEG of slots 0 and 4: only the own pair hears
        ("sim", "ETHUSDT", Audience::OwnPair, &[2]),
        ("sim", "ADAUSDT", Audience::OwnPair, &[5]),
        // ...and slot 5's leg is nobody's own pair
        ("sim", "XRPUSDT", Audience::OwnPair, &[]),
        ("okx", "BTCUSDT", Audience::OwnPair, &[]),
        ("okx", "BTC-USDT-SWAP", Audience::OwnPair, &[]),
    ]);
}

/// A params update reaches the mount's own series exactly: venue, symbol AND interval, no leg.
#[test]
fn a_params_update_reaches_the_exact_series() {
    let one_m = Audience::OwnSeries { interval: bar_interval("1m") };
    pin(&[
        ("sim", "BTCUSDT", one_m, &[0, 3, 4]),
        ("sim", "BTCUSDT", Audience::OwnSeries { interval: bar_interval("5m") }, &[1]),
        // the wrong interval
        ("sim", "BTCUSDT", Audience::OwnSeries { interval: bar_interval("15m") }, &[]),
        // a leg is not a series: ETHUSDT 1m is slot 2's alone
        ("sim", "ETHUSDT", one_m, &[2]),
        // the wrong venue
        ("okx", "BTCUSDT", one_m, &[]),
    ]);
}

/// An underlying mark reaches the mounts whose `underlying_symbol` it is, on their venue — never the
/// mount that merely trades that symbol.
#[test]
fn an_underlying_mark_reaches_the_mounts_that_watch_it() {
    pin(&[
        ("sim", "SPOT", Audience::Underlying, &[1, 4]),
        // a mount's own symbol is not an underlying
        ("sim", "BTCUSDT", Audience::Underlying, &[]),
        // the wrong venue
        ("okx", "SPOT", Audience::Underlying, &[]),
    ]);
}

/// A foreign venue's quote reaches the mounts on ANOTHER venue that declared exactly that
/// `(symbol, venue)` as a leg, and is disjoint from the tick lane.
#[test]
fn a_reference_quote_reaches_the_mounts_that_declared_the_foreign_leg() {
    pin(&[
        ("okx", "BTC-USDT-SWAP", Audience::Reference, &[3, 4]),
        // the mounts' own venue is the tick lane's, not this one's
        ("sim", "BTC-USDT-SWAP", Audience::Reference, &[]),
        // a leg declared on `okx` is not a leg on `binance`
        ("binance", "BTC-USDT-SWAP", Audience::Reference, &[]),
        // a same-venue leg names no foreign venue: ETHUSDT on `okx` is nobody's reference
        ("okx", "ETHUSDT", Audience::Reference, &[]),
        // slot 5 declared XRPUSDT on `sim`, ITS OWN venue: `Tick` hears it (above), and `Reference`
        // must not, whatever the leg says: the venue guard is what keeps the lanes disjoint
        ("sim", "XRPUSDT", Audience::Reference, &[]),
    ]);
}

/// The reference lane and the tick lane never share an audience, so one message never reaches one
/// mount through both (`Audience::Reference`'s doc).
#[test]
fn no_mount_hears_one_message_on_both_the_tick_and_the_reference_lane() {
    let core = audience_core();
    for venue in [Venue::Sim, Venue::Okx, Venue::Binance] {
        for symbol in ["BTCUSDT", "ETHUSDT", "BTC-USDT-SWAP", "SPOT", "SOLUSDT", "XRPUSDT"] {
            let key = vike_model::InstrumentKey::new(venue, symbol);
            for index in 0..core.hot.mounts.len() {
                assert!(
                    !(core.mount_hears(index, key, Audience::Tick)
                        && core.mount_hears(index, key, Audience::Reference)),
                    "slot {index} hears ({venue}, {symbol}) on both the tick and the reference lane"
                );
            }
        }
    }
}
