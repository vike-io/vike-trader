//! Test support, never a door: **the ONE kept-row world of this crate's tests**.
//!
//! A symbol's commission is its KEPT row's (`crate::engine`'s `kept_commission_schedule`: no name is read), a
//! venue's kept list is process-wide (`vike_catalog::hold_kept_list` REPLACES it) and a plain `cargo test` runs tests
//! as threads, so every test of this crate that needs a row of a venue holds THIS list of it ([`hold`]): two tests
//! holding two lists of one venue would each see the other's. A test of "no kept row" names a symbol this world does
//! not carry.
//!
//! It names other crates' items only, so the `scripted` test binary compiles this very file (`tests/common/mod.rs`).

use std::sync::Once;

use vike_model::test_support::instruments::perp;
use vike_model::{Contract, ContractFx, Instrument, InstrumentNaming, Margining, Venue};

/// `row`, stored under the USER name `user`: what the datahub's write stores on a row, stated here so a fixture does
/// not depend on a venue's spelling rule (`vike_catalog::spelled` keeps a stated naming).
fn named(mut row: Instrument, user: &str) -> Instrument {
    row.naming = Some(InstrumentNaming::User(user.to_string()));
    row
}

/// A deribit call settled in `settle`, the class its OPTIONS schedule prices (no flat fraction of price).
fn option(margining: Margining, settle: &str) -> Contract {
    Contract::Option(vike_model::ContractOption {
        right: vike_marketdata::OptionKind::Call,
        strike: 80_000.0,
        expiry_ms: 0,
        style: vike_model::ContractOptionExerciseStyle::Unknown,
        margining,
        settle: vike_model::Asset::from_word(settle).expect("an asset code"),
        value_currency: None,
        underlying: None,
    })
}

/// **Hold ibkr's kept list in this test process**, as the operator keeps it (decision 0290's O-10): the dollar
/// stock `AAPL`, and the FX pair `USDJPY`, whose commission table row states its minimum in dollars
/// (`vike_venues::commission_currency_for_row`). Apart from [`hold`], which holds no ibkr list: every test that
/// holds ibkr's holds THESE rows (one list a process).
pub(crate) fn hold_ibkr() {
    let equity =
        vike_model::ContractEquity { exchange: None, currency: Some(vike_model::Asset::USD) };
    vike_catalog::hold_kept_list(
        "ibkr",
        vec![
            Instrument::new(Venue::Ibkr, "AAPL.SMART.USD", "AAPL", "USD", Contract::Equity(equity)),
            named(
                Instrument::new(
                    Venue::Ibkr,
                    "USD.JPY",
                    "USD",
                    "JPY",
                    Contract::Fx(ContractFx::default()),
                ),
                "USDJPY",
            ),
        ],
    );
}

/// **Hold this crate's kept lists in this test process**; a second call changes nothing.
///
/// - **binance**, **okx**: the recorded lists (`vike_catalog::recorded_kept_lists`: a coin-margined face is its row's
///   alone), and beside them binance's pair `BTCUSDT` and linear perpetual `BTCUSDT.P`, and okx's linear perpetual
///   under the listing name the cross-venue maker's tests still mount it by (`BTC-USDT-SWAP`).
/// - **bybit**: the pair `ETHUSDT`, the inverse perpetual `BTCUSD.P`, the linear perpetual `BTCUSDT.P`. No
///   `ETHUSDT.P` and no pair `BTCUSDT`, on purpose: `node_tests` reads both as "no row".
/// - **deribit**: the inverse perpetual `BTCUSD.P` (`BTC-PERPETUAL`), the coin-settled option
///   `BTC-27MAR26-80000-C` and the USDC-settled option `BTC_USDC-27NOV26-80000-C`. No `BTC_USDC-PERPETUAL`.
/// - **hyperliquid**: the perpetual `BTCUSDC.P`. **dukascopy**, **ctrader**: the pair `EURUSD`.
pub(crate) fn hold() {
    static HELD: Once = Once::new();
    HELD.call_once(|| {
        let linear = || perp(Margining::Linear, "USDT");
        let inverse = || perp(Margining::Inverse, "BTC");
        let fx = || Contract::Fx(ContractFx::default());
        for mut list in vike_catalog::recorded_kept_lists() {
            match list.venue.as_str() {
                "binance" => list.instruments.extend([
                    named(
                        Instrument::new(
                            Venue::Binance,
                            "BTCUSDT",
                            "BTC",
                            "USDT",
                            Contract::CryptoSpot,
                        ),
                        "BTCUSDT",
                    ),
                    named(
                        Instrument::new(Venue::Binance, "BTCUSDT.P", "BTC", "USDT", linear()),
                        "BTCUSDT.P",
                    ),
                ]),
                "okx" => list.instruments.push(named(
                    Instrument::new(Venue::Okx, "BTC-USDT-SWAP", "BTC", "USDT", linear()),
                    "BTC-USDT-SWAP",
                )),
                _ => {}
            }
            vike_catalog::hold_kept_list(&list.venue, list.instruments);
        }
        vike_catalog::hold_kept_list(
            "bybit",
            vec![
                Instrument::new(Venue::Bybit, "ETHUSDT", "ETH", "USDT", Contract::CryptoSpot),
                Instrument::new(Venue::Bybit, "BTCUSD.P", "BTC", "USD", inverse()),
                named(
                    Instrument::new(Venue::Bybit, "BTCUSDT.P", "BTC", "USDT", linear()),
                    "BTCUSDT.P",
                ),
            ],
        );
        vike_catalog::hold_kept_list(
            "deribit",
            vec![
                Instrument::new(Venue::Deribit, "BTC-PERPETUAL", "BTC", "USD", inverse()),
                named(
                    Instrument::new(
                        Venue::Deribit,
                        "BTC-27MAR26-80000-C",
                        "BTC",
                        "USD",
                        option(Margining::Inverse, "BTC"),
                    ),
                    "BTC-27MAR26-80000-C",
                ),
                named(
                    Instrument::new(
                        Venue::Deribit,
                        "BTC_USDC-27NOV26-80000-C",
                        "BTC",
                        "USDC",
                        option(Margining::Linear, "USDC"),
                    ),
                    "BTC_USDC-27NOV26-80000-C",
                ),
            ],
        );
        vike_catalog::hold_kept_list(
            "hyperliquid",
            vec![named(
                Instrument::new(
                    Venue::Hyperliquid,
                    "BTC",
                    "BTC",
                    "USDC",
                    perp(Margining::Linear, "USDC"),
                ),
                "BTCUSDC.P",
            )],
        );
        vike_catalog::hold_kept_list(
            "dukascopy",
            vec![named(Instrument::new(Venue::Dukascopy, "EUR/USD", "EUR", "USD", fx()), "EURUSD")],
        );
        vike_catalog::hold_kept_list(
            "ctrader",
            vec![named(Instrument::new(Venue::Ctrader, "EURUSD", "EUR", "USD", fx()), "EURUSD")],
        );
    });
}
