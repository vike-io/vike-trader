//! The commission table's row of a KEPT instrument row (`commission_schedule_for_row`), pinned against the literal
//! figures, and the string readers beside it (the deribit expiry, a dated user name's delivery day). No test here
//! reads a commission off a symbol's NAME: nothing does (the owner's law of 2026-12-25). The suffix-classification
//! gate that reads the catalog's addressing table (`uses_perp_suffix`) is `vike-catalog`'s.

use super::*;

/// **deribit's `DDMMMYY`, read once** (moved here from vike-catalog's door, flag DER-4): one or two day digits, an
/// upper-case month, two year digits, and a day the calendar has. Every other shape is `None`, and so is a day its
/// month lacks.
#[test]
fn a_deribit_expiry_is_a_day_the_calendar_has() {
    for (expiry, date) in [
        ("27MAR26", Some((2026, 3, 27))),
        ("3NOV26", Some((2026, 11, 3))),
        ("03NOV26", Some((2026, 11, 3))),
        ("31DEC99", Some((2099, 12, 31))),
        ("29FEB28", Some((2028, 2, 29))),
        ("29FEB00", Some((2000, 2, 29))),
        ("29FEB26", None),
        ("31FEB26", None),
        ("31APR26", None),
        ("00JAN26", None),
        ("0JAN26", None),
        ("32JAN26", None),
        ("27mar26", None),
        ("27XXX26", None),
        ("127MAR26", None),
        ("7MAR6", None),
        ("27MAR2X", None),
        ("2XMAR26", None),
        ("27MÄR26", None),
        ("", None),
    ] {
        assert_eq!(deribit_expiry(expiry), date, "{expiry:?}");
    }
}

/// **DER-4: a dated USER name reads the ONE delivery-day rule** (its `_YYMMDD`, decision 0290): a day the calendar
/// lacks names no dated contract, a real day in any case does.
#[test]
fn a_dated_user_name_needs_a_day_the_calendar_has() {
    for symbol in ["ETHUSD_260231", "BTCUSD_260100", "BTCUSD_260229", "BTCUSD_261332"] {
        assert!(!is_dated(symbol), "{symbol}");
        assert!(!is_delivery_day(&symbol[symbol.len() - 6..]), "{symbol}");
    }
    for symbol in ["ETHUSD_260228", "BTCUSD_280229", "btcusd_261227", "BTCUSDC_261103"] {
        assert!(is_dated(symbol), "{symbol}");
    }
    for day in ["26122", "2612255", "26-225", ""] {
        assert!(!is_delivery_day(day), "{day:?}");
    }
}

// -----------------------------------------------------------------------------------------
// THE ROW LAW (the owner's law of 2026-12-25): a symbol's commission is its KEPT row's. `commission_schedule_for_row`
// reads the row's venue and class and nothing else, and `commission_table_charges` says which venues' tables charge.
// -----------------------------------------------------------------------------------------

/// **A kept row's venue and class pick its table row, on every venue**, pinned against the literal figures: a moved
/// table row or a moved class arm is loud here. The row's own name is never read (every row below carries one name,
/// of no class's shape).
#[test]
fn a_kept_rows_venue_and_class_pick_its_table_row() {
    use vike_model::{
        Asset, CommissionSchedule, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
        ContractCfdUnderlying, ContractCombo, ContractComboKind, ContractEquity, ContractFuture,
        ContractFutureDelivery, ContractFutureFamily, ContractFx, ContractOption,
        ContractOptionExerciseStyle, ContractPerp, Instrument, Margining, Venue,
    };
    let pmt = |maker_bps, taker_bps| CommissionSchedule::PercentMakerTaker { maker_bps, taker_bps };
    let perp = || {
        Contract::Perp(ContractPerp {
            margining: Margining::Linear,
            settle: Asset::USDT,
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        })
    };
    let future = || {
        Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: Asset::USD,
            value_currency: Some(Asset::USD),
            expiry_ms: 1_797_552_000_000,
            tenor: None,
            delivery: ContractFutureDelivery::Unknown,
            family: ContractFutureFamily::Traditional,
        })
    };
    let cfd = |underlying_kind| {
        Contract::Cfd(ContractCfd {
            underlying_kind,
            underlying: None,
            product: ContractCfdProduct::Cfd,
            expiry: ContractCfdExpiry::Rolling,
            margin_rate: None,
            swap_long: None,
            swap_short: None,
        })
    };
    let option = Contract::Option(ContractOption {
        right: vike_marketdata::OptionKind::Call,
        strike: 80_000.0,
        expiry_ms: 1_797_552_000_000,
        style: ContractOptionExerciseStyle::European,
        margining: Margining::Inverse,
        settle: Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        underlying: None,
    });
    let spread = Contract::Combo(ContractCombo {
        kind: ContractComboKind::FutureSpread,
        legs: Vec::new(),
        expiry_ms: None,
        settle: None,
    });
    let stock = || Contract::Equity(ContractEquity { exchange: None, currency: Some(Asset::USD) });
    let fx = || Contract::Fx(ContractFx::default());
    let spot = || Contract::CryptoSpot;
    let ibkr_stock =
        CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 0.01 };
    let ibkr_future =
        CommissionSchedule::PerShareWithFloor { per_share: 0.85, min: 0.0, max_percent: 0.0 };
    let deribit_option =
        CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };
    for (venue, quote, contract, charged) in [
        (Venue::Binance, "USDT", spot(), pmt(10.0, 10.0)),
        (Venue::Binance, "USDT", perp(), pmt(2.0, 5.0)),
        (Venue::Binance, "USDT", future(), pmt(2.0, 5.0)),
        (Venue::Bybit, "USDT", spot(), pmt(10.0, 10.0)),
        (Venue::Bybit, "USDT", perp(), pmt(2.0, 5.5)),
        (Venue::Bybit, "USDT", future(), pmt(2.0, 5.5)),
        (Venue::Okx, "USDT", spot(), pmt(8.0, 10.0)),
        (Venue::Okx, "USDT", perp(), pmt(2.0, 5.0)),
        (Venue::Hyperliquid, "USDC", spot(), pmt(4.0, 7.0)),
        (Venue::Hyperliquid, "USDC", perp(), pmt(1.5, 4.5)),
        (Venue::Deribit, "USD", perp(), pmt(0.0, 5.0)),
        (Venue::Deribit, "USD", future(), pmt(0.0, 5.0)),
        (Venue::Deribit, "USD", spread, pmt(0.0, 5.0)),
        (Venue::Deribit, "USDC", spot(), pmt(0.0, 5.0)),
        (Venue::Deribit, "USD", option, deribit_option),
        (Venue::Aster, "USDT", spot(), pmt(0.5, 4.0)),
        (Venue::Aster, "USDT", perp(), pmt(0.0, 4.0)),
        (Venue::Aster, "USD1", perp(), pmt(0.0, 0.5)),
        // USD1 as a SPOT pair's quote stays the spot row: the USD1 row is a perpetual's.
        (Venue::Aster, "USD1", spot(), pmt(0.5, 4.0)),
        (Venue::Ibkr, "USD", stock(), ibkr_stock),
        (Venue::Ibkr, "JPY", fx(), CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 }),
        (Venue::Ibkr, "USD", future(), ibkr_future),
        (Venue::Ctrader, "USD", fx(), pmt(0.3, 0.3)),
        (Venue::Ctrader, "USD", cfd(ContractCfdUnderlying::Metal), pmt(0.3, 0.3)),
        (Venue::Ctrader, "USD", cfd(ContractCfdUnderlying::Index), CommissionSchedule::Free),
        (Venue::Ctrader, "USD", cfd(ContractCfdUnderlying::Crypto), CommissionSchedule::Free),
        (Venue::Dukascopy, "USD", fx(), pmt(0.3, 0.3)),
        (Venue::Oanda, "USD", fx(), CommissionSchedule::Free),
        (Venue::Ig, "USD", cfd(ContractCfdUnderlying::Index), CommissionSchedule::Free),
        (Venue::Fxcm, "USD", fx(), CommissionSchedule::Free),
        (Venue::Alpaca, "USD", stock(), CommissionSchedule::Free),
    ] {
        let row = Instrument::new(venue, "ANY-NAME", "BASE", quote, contract);
        assert_eq!(
            commission_schedule_for_row(&row),
            charged,
            "{venue} {quote} {:?}",
            row.contract
        );
        // The owner's word of 2026-12-27: ibkr's FX row alone names the currency of its money amount, dollars,
        // whatever the pair is quoted in. Every other row names none and keeps the quote's money.
        let dollars = venue == Venue::Ibkr && matches!(row.contract, Contract::Fx(_));
        assert_eq!(
            commission_currency_for_row(&row),
            dollars.then_some(Asset::USD),
            "{venue} {quote} {:?}",
            row.contract
        );
    }
}

/// **ASTER-2: an aster stock perpetual is priced by its KEPT row's `underlyingSubType`** (0 / 0.9 bps, against the
/// crypto perpetual's 0 / 4): `STOCK`, `ETF`, `Commodities` and a blend; a crypto tag or none keeps the crypto row,
/// and a USD1 quote keeps its own.
#[test]
fn an_aster_stock_perpetual_takes_the_stock_lane_by_its_row() {
    use vike_model::{CommissionSchedule, Contract, ContractPerp, Instrument, Margining};
    let taker = |taker_bps| CommissionSchedule::PercentMakerTaker { maker_bps: 0.0, taker_bps };
    let row = |name: &str, quote: &str, tags: &[&str]| {
        let mut row = Instrument::new(
            vike_model::Venue::Aster,
            name,
            "",
            quote,
            Contract::Perp(ContractPerp {
                margining: Margining::Linear,
                settle: vike_model::Asset::from_word(quote).expect("an asset code"),
                value_currency: None,
                funding_interval_ms: None,
                settling_ms: None,
            }),
        );
        row.underlying_sub_type = tags.iter().map(|t| t.to_string()).collect();
        row
    };
    for (name, tags) in [
        ("AAPLUSDT.P", &["STOCK"][..]),
        ("NVDAUSDT.P", &["STOCK+Semiconductor"][..]),
        ("SPYUSDT.P", &["ETF"][..]),
        ("XAUUSDT.P", &["Commodities"][..]),
        ("QQQUSDT.P", &["Top", "etf"][..]),
    ] {
        assert_eq!(commission_schedule_for_row(&row(name, "USDT", tags)), taker(0.9), "{name}");
    }
    for (name, tags) in
        [("BTCUSDT.P", &["Top"][..]), ("1000PEPEUSDT.P", &["Meme"][..]), ("TONUSDT.P", &[][..])]
    {
        assert_eq!(commission_schedule_for_row(&row(name, "USDT", tags)), taker(4.0), "{name}");
    }
    assert_eq!(commission_schedule_for_row(&row("BTCUSD1.P", "USD1", &[])), taker(0.5));
}

/// **USD1 as an aster perpetual's BASE is not its settlement**: the row's QUOTE decides (`USD1USDT.P` settles in
/// USDT and keeps the crypto row), so the cheaper row cannot flatter a run by a substring.
#[test]
fn an_aster_usd1_row_is_its_quote_never_its_base() {
    use vike_model::{CommissionSchedule, Contract, ContractPerp, Instrument, Margining};
    let perp = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: vike_model::Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    let row = Instrument::new(vike_model::Venue::Aster, "USD1USDT", "USD1", "USDT", perp);
    assert_eq!(
        commission_schedule_for_row(&row),
        CommissionSchedule::PercentMakerTaker { maker_bps: 0.0, taker_bps: 4.0 }
    );
}

/// **Which venues' tables charge**: every roster venue but the five whose bare row is free (a symbol with no kept
/// row loses nothing there, so nothing is said about it); a word that names no venue charges nothing.
#[test]
fn a_venues_table_charges_unless_its_bare_row_is_free() {
    const FREE: [&str; 5] = ["oanda", "ig", "fxcm", "alpaca", "polymarket"];
    for venue in vike_model::VENUES {
        assert_eq!(commission_table_charges(venue), !FREE.contains(venue), "{venue}");
    }
    assert!(!commission_table_charges("no-such-venue"));
}
