use super::*;
use crate::instrument::contract::{
    ContractFuture, ContractFutureFamily, ContractOption, ContractPerp,
};
use vike_marketdata::OptionKind;

fn perp(m: Margining) -> Contract {
    Contract::Perp(ContractPerp {
        margining: m,
        settle: crate::Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    })
}

fn future(m: Margining) -> Contract {
    Contract::Future(ContractFuture {
        margining: m,
        settle: crate::Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        expiry_ms: 1_793_000_000_000,
        tenor: None,
        delivery: crate::instrument::contract::ContractFutureDelivery::Cash,
        family: ContractFutureFamily::Crypto,
    })
}

fn option(m: Margining) -> Contract {
    Contract::Option(ContractOption {
        right: OptionKind::Call,
        strike: 60_000.0,
        expiry_ms: 1_793_000_000_000,
        style: crate::instrument::contract::ContractOptionExerciseStyle::European,
        margining: m,
        settle: crate::Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        underlying: None,
    })
}

/// THE defect: deribit's `BTC-PERPETUAL` order of 10 is worth 10, whatever the price.
#[test]
fn an_inverse_order_is_its_quote_size_and_the_price_never_enters() {
    let v = ContractValue::inverse(1.0);
    assert_eq!(v.order_notional(10.0, 65_700.0), 10.0);
    assert_eq!(v.order_notional(10.0, 100_000.0), 10.0);
    assert_eq!(v.order_notional(10.0, 0.0), 10.0);
    assert_eq!(v.order_notional(-10.0, 65_700.0), 10.0, "a magnitude, like the linear gate");
    assert_eq!(ContractValue::inverse(100.0).order_notional(3.0, 1.0), 300.0);
}

/// The linear USDC perpetual: 0.01 BTC at 65,700 is 657, no longer 0.0657.
#[test]
fn a_linear_order_is_quantity_times_price_times_unit() {
    let v = ContractValue::linear(1.0);
    assert!((v.order_notional(0.01, 65_700.0) - 657.0).abs() < 1e-9);
}

#[test]
fn linear_is_the_scalar_helpers_bit_for_bit() {
    let cases = [(2.0, 3.0, 1.0), (-2.0, -3.0, 10.0), (0.1, 0.2, 0.0001), (7.0, 65_700.0, 1.0)];
    for (a, b, m) in cases {
        let v = ContractValue::linear(m);
        assert_eq!(v.order_notional(a, b).to_bits(), crate::order_notional(a, b, m).to_bits());
        assert_eq!(v.signed_notional(a, b).to_bits(), crate::signed_notional(a, b, m).to_bits());
        assert_eq!(v.gross_notional(a, b).to_bits(), crate::gross_notional(a, b, m).to_bits());
        assert_eq!(
            v.initial_margin(b, a, 1.0, 0.5).to_bits(),
            crate::initial_margin(b, a, m, 1.0, 0.5).to_bits()
        );
        assert_eq!(
            v.maintenance_margin(b, a, 1.0, 0.5).to_bits(),
            crate::maintenance_margin(b, a, m, 1.0, 0.5).to_bits()
        );
        assert_eq!(
            v.unrealized_pnl(b, a, 3.0).to_bits(),
            ((a - b) * 3.0 * m).to_bits(),
            "the expression Account::unrealized_pnl always spelled"
        );
        assert_eq!(v.cash_leg(a, b).to_bits(), crate::signed_notional(a, b, m).to_bits());
        assert_eq!(v.in_settle(a, b).to_bits(), a.to_bits(), "a linear amount is its own");
        assert_eq!(
            v.unrealized_pnl(b, a, 3.0).to_bits(),
            (3.0 * (a - b) * m).to_bits(),
            "the simulator's `size * (px - avg) * mult`: two-operand products commute"
        );
    }
}

/// The sizing law on a linear value at par is the law it replaced, `target / (price · u)` with `0.0` on a
/// non-positive denominator, bit for bit, degenerate inputs included.
#[test]
fn units_worth_on_a_linear_value_at_par_is_the_old_law_bit_for_bit() {
    let old = |target: f64, price: f64, u: f64| {
        let denominator = price * u;
        if denominator > 0.0 { target / denominator } else { 0.0 }
    };
    let prices = [50_000.0, 0.25, 1.25, 65_700.0, 0.0, -3.0, 1e-300];
    let units = [1.0, 50.0, 10_000.0, 0.0001, 0.0, -2.0];
    for p in prices {
        for u in units {
            for t in [1_000.0, -1_000.0, 0.0, 0.3 * 12_345.678] {
                let got = ContractValue::linear(u).units_worth(t, p, 1.0).expect("par");
                assert_eq!(got.to_bits(), old(t, p, u).to_bits(), "{t} at {p} x {u}");
            }
            let unit = ContractValue::linear(u).unit_value(p, 1.0).expect("par");
            assert_eq!(unit.to_bits(), (p * u).to_bits(), "unit {p} x {u}");
        }
    }
}

/// An inverse unit is its face whatever the price; the factor scales either kind; an unusable factor
/// sizes nothing rather than at par.
#[test]
fn units_worth_reads_the_kind_and_refuses_an_unusable_factor() {
    let perp = ContractValue::inverse(1.0);
    for p in [60_000.0, 100_000.0, 0.5] {
        assert_eq!(perp.unit_value(p, 1.0), Some(1.0));
        assert_eq!(perp.units_worth(1_000.0, p, 1.0), Some(1_000.0));
    }
    assert_eq!(ContractValue::inverse(100.0).units_worth(1_000.0, 60_000.0, 1.0), Some(10.0));
    // USDJPY in IG contracts of 10,000 on a USD account at 128: one contract is 10,000 dollars
    let jpy = ContractValue::linear(10_000.0);
    assert_eq!(jpy.unit_value(128.0, 1.0 / 128.0), Some(10_000.0));
    assert_eq!(jpy.units_worth(100_000.0, 128.0, 1.0 / 128.0), Some(10.0));
    for bad in [f64::NAN, 0.0, -1.0, f64::INFINITY] {
        assert_eq!(jpy.unit_value(128.0, bad), None, "rate {bad}");
        assert_eq!(perp.units_worth(1_000.0, 60_000.0, bad), None, "rate {bad}");
    }
}

/// The venues' coin law (the inverse research, Part 1.5): long `s` dollars from `e` to `p` is
/// `s·u·(1/e − 1/p)` coins, and the dollar figure at `p` is that coin figure times `p`.
#[test]
fn an_inverse_amount_in_its_settle_coin_is_the_dollars_over_the_price() {
    let v = ContractValue::inverse(1.0);
    // Bybit's own example: 1,000 contracts long from 5,000 to 5,500 = 0.01819 BTC.
    let coin = v.in_settle(v.unrealized_pnl(5_000.0, 5_500.0, 1_000.0), 5_500.0);
    assert!((coin - 1_000.0 * (1.0 / 5_000.0 - 1.0 / 5_500.0)).abs() < 1e-15, "{coin}");
    // The page prints 0.01819 for 0.0181818: its rounding, not a different law.
    assert!((coin - 0.01819).abs() < 1e-5, "{coin}");
    // Binance COIN-M's: 100 contracts of 100 USD short from 50,000, mark 45,500 = 0.0198 BTC.
    let b = ContractValue::inverse(100.0);
    let coin = b.in_settle(b.unrealized_pnl(50_000.0, 45_500.0, -100.0), 45_500.0);
    assert!((coin - 0.019_78).abs() < 1e-5, "{coin}");
    assert_eq!(v.in_settle(100.0, 0.0), 0.0, "no price, no coin value");
    assert_eq!(v.in_settle(100.0, -1.0), 0.0);
}

/// The cash leg of an inverse round trip is the coin PnL, and a basis moved to an intermediate mark
/// changes no equity (the property a variation-margin sweep needs, which the quote-PnL form lacks).
#[test]
fn an_inverse_cash_leg_is_the_coin_pnl_and_adds_across_marks() {
    let v = ContractValue::inverse(1.0);
    let (s, e, m, p) = (1_000.0, 60_000.0, 63_000.0, 66_000.0);
    assert_eq!(v.cash_leg(s, e), -(s / e), "long dollars is short coins");
    let round_trip = v.cash_leg(s, p) - v.cash_leg(s, e);
    let coin = s * (1.0 / e - 1.0 / p);
    assert!((round_trip - coin).abs() <= 1e-12 * coin, "{round_trip} vs {coin}");
    let two_legs = (v.cash_leg(s, m) - v.cash_leg(s, e)) + (v.cash_leg(s, p) - v.cash_leg(s, m));
    assert!((two_legs - coin).abs() <= 1e-12 * coin, "{two_legs} vs {coin}");
    // The quote-PnL form does not add: 10% then 4.76% is not 10% of the first price.
    let quote = v.unrealized_pnl(e, m, s) + v.unrealized_pnl(m, p, s);
    assert!((quote - v.unrealized_pnl(e, p, s)).abs() > 1.0, "{quote}");
    // ...and the coin value of a holding at the mark is the dollars over the mark.
    assert_eq!(v.cash_leg(-s, p), s / p);
    assert_eq!(v.cash_leg(s, 0.0), 0.0, "no price, no coin value");
}

#[test]
fn an_inverse_position_is_valued_in_quote_units_with_its_sign() {
    let v = ContractValue::inverse(1.0);
    assert_eq!(v.signed_notional(-30.0, 65_700.0), -30.0);
    assert_eq!(v.gross_notional(-30.0, 65_700.0), 30.0);
    assert_eq!(v.initial_margin(65_700.0, 30.0, 1.0, 0.5), 15.0);
    assert_eq!(v.initial_margin(1.0, -30.0, 1.0, 0.5), -15.0);
    assert_eq!(v.maintenance_margin(65_700.0, -30.0, 1.0, 0.5), 15.0);
}

/// The coin identity: quote PnL at the exit equals `s·u·(1/e − 1/p)·p`. It equates two
/// different expressions, so it is the one assertion here that is not bit-for-bit.
#[test]
fn inverse_pnl_is_the_coin_pnl_times_the_exit_price() {
    let v = ContractValue::inverse(1.0);
    let (s, e, p) = (30.0, 60_000.0, 66_000.0);
    let coin = s * (1.0 / e - 1.0 / p);
    let want = coin * p;
    let got = v.unrealized_pnl(e, p, s);
    assert!((got - want).abs() <= 1e-12 * want.abs().max(1.0), "{got} vs {want}");
    assert_eq!(v.unrealized_pnl(e, e, s), 0.0);
    assert_eq!(v.unrealized_pnl(0.0, p, s), 0.0, "no entry, no inverse PnL");
    assert_eq!(v.unrealized_pnl(e, p, -s), -got, "short is the exact negative");
}

#[test]
fn of_derives_the_kind_from_the_contract() {
    assert_eq!(
        ContractValue::of(&perp(Margining::Inverse), 1.0),
        Some(ContractValue::inverse(1.0))
    );
    assert_eq!(
        ContractValue::of(&future(Margining::Inverse), 1.0),
        Some(ContractValue::inverse(1.0))
    );
    assert_eq!(ContractValue::of(&perp(Margining::Linear), 1.0), Some(ContractValue::linear(1.0)));
    assert_eq!(
        ContractValue::of(&future(Margining::Linear), 2.0),
        Some(ContractValue::linear(2.0))
    );
    // an option is priced qty · premium whichever currency it settles in
    assert_eq!(
        ContractValue::of(&option(Margining::Inverse), 1.0),
        Some(ContractValue::linear(1.0))
    );
    assert_eq!(ContractValue::of(&Contract::CryptoSpot, 1.0), Some(ContractValue::linear(1.0)));
    // a quanto contract yields no value
    assert_eq!(ContractValue::of(&perp(Margining::Quanto), 1.0), None);
    assert_eq!(ContractValue::of(&option(Margining::Quanto), 1.0), None);
}

#[test]
fn of_folds_a_degenerate_unit_to_one() {
    for bad in [0.0, -3.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            ContractValue::of(&perp(Margining::Linear), bad),
            Some(ContractValue::linear(1.0))
        );
        assert_eq!(
            ContractValue::of(&perp(Margining::Inverse), bad),
            Some(ContractValue::inverse(1.0))
        );
    }
}

#[test]
fn folded_replaces_a_degenerate_unit_with_one_and_keeps_the_kind() {
    for bad in [0.0, -0.0, -3.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(ContractValue::linear(bad).folded(), ContractValue::linear(1.0), "{bad}");
        assert_eq!(ContractValue::inverse(bad).folded(), ContractValue::inverse(1.0), "{bad}");
    }
    for ok in [1.0, 0.0001, 50.0] {
        assert_eq!(ContractValue::linear(ok).folded(), ContractValue::linear(ok));
    }
}

/// A symbol quoted in the account's own currency is what it was: `r == 1.0` is the value itself.
#[test]
fn in_account_at_one_is_the_value_bit_for_bit() {
    for v in [
        ContractValue::linear(1.0),
        ContractValue::linear(10.0),
        ContractValue::inverse(1.0),
        ContractValue::inverse(100.0),
        // even a value no admission would let in is returned untouched at par: the method scales,
        // it does not validate the base (the caller folds the base first)
        ContractValue::linear(0.0),
    ] {
        let out = v.in_account(1.0).expect("par is always representable");
        assert_eq!(out.kind, v.kind);
        assert_eq!(out.per_unit.to_bits(), v.per_unit.to_bits());
    }
}

#[test]
fn in_account_scales_the_unit_and_keeps_the_kind() {
    let lin = ContractValue::linear(10.0).in_account(0.5).unwrap();
    assert_eq!(lin, ContractValue::linear(5.0));
    let inverse = ContractValue::inverse(100.0).in_account(1.35).unwrap();
    assert_eq!(inverse.kind, NotionalKind::Inverse);
    assert_eq!(inverse.per_unit, 100.0 * 1.35);
}

/// FAIL CLOSED: a rate that is not finite and positive is `None`, never `1.0`, and `folded` (which
/// WOULD turn the degenerate product into 1.0) is never reached by this method.
#[test]
fn in_account_refuses_a_degenerate_rate_instead_of_valuing_at_par() {
    for bad in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(ContractValue::linear(1.0).in_account(bad), None, "rate {bad}");
        assert_eq!(ContractValue::inverse(1.0).in_account(bad), None, "rate {bad}");
    }
    // a finite positive rate whose product leaves the representable range is refused as well
    assert_eq!(ContractValue::linear(1e300).in_account(1e300), None, "overflow");
    assert_eq!(ContractValue::linear(1e-300).in_account(1e-300), None, "underflow to zero");
    // ...and so is a base that is not itself a positive factor, once the rate is not par
    assert_eq!(ContractValue::linear(0.0).in_account(0.5), None);
    assert_eq!(ContractValue::linear(-3.0).in_account(0.5), None);
}

/// The headline numbers of the design (section 1), as GOLDENS: a USD account, USDJPY at 150,
/// 100,000 units. Without the conversion the engine books JPY as if it were USD.
#[test]
fn usdjpy_on_a_usd_account_is_booked_in_dollars_not_yen() {
    use crate::money::fill::compute_fill_value;
    let raw = ContractValue::linear(1.0);
    assert_eq!(raw.order_notional(100_000.0, 150.0), 15_000_000.0, "the old 150x-high figure");

    // r = USD per JPY = 1 / 150, NEVER 150 (the flipped pair is a 22,500x error)
    let at_open = ContractValue::linear(1.0).in_account(1.0 / 150.0).unwrap();
    let notional = at_open.order_notional(100_000.0, 150.0);
    assert!((notional - 100_000.0).abs() < 1e-8, "{notional}");

    // Close the long at 150.10: the rate in force at the close is 1 / 150.10 (the margin form)
    let at_close = ContractValue::linear(1.0).in_account(1.0 / 150.10).unwrap();
    let out = compute_fill_value(100_000.0, 150.0, -1, 100_000.0, 150.10, at_close);
    let want = 10_000.0 / 150.10; // 66.6222...
    assert!((out.realized_pnl - want).abs() < 1e-9, "{} vs {want}", out.realized_pnl);
    let unconverted = compute_fill_value(100_000.0, 150.0, -1, 100_000.0, 150.10, raw);
    assert!(
        (unconverted.realized_pnl - 10_000.0).abs() < 1e-2,
        "the same fill without the conversion books 10,000 \"USD\" (150x high): {}",
        unconverted.realized_pnl
    );
    assert!(out.realized_pnl < 100.0 && unconverted.realized_pnl > 9_000.0);
}

/// EURGBP on a USD account: GBP-quoted, so the raw figure is 1.35x LOW.
#[test]
fn eurgbp_on_a_usd_account_is_booked_in_dollars_not_pounds() {
    let raw = ContractValue::linear(1.0);
    assert!((raw.order_notional(100_000.0, 0.85) - 85_000.0).abs() < 1e-9);
    let usd = ContractValue::linear(1.0).in_account(1.35).unwrap();
    let notional = usd.order_notional(100_000.0, 0.85);
    assert!((notional - 114_750.0).abs() < 1e-8, "{notional}");
}

/// The commission and the funding are the simulator's frozen products, bit for bit (the `fixtures/r1/`
/// broker_sim bytes pin the linear ones): `vike_fills::broker_sim::fee(q, p, rate, m)` was
/// `q·p·rate·m` and the inverse commission `fee(|q|·|u|, 1.0, rate, 1.0)`; `funding_charge` was
/// `s·p·rate·u` and, inverse, the dollars `s·u` times the rate over the mark.
#[test]
fn commission_and_funding_keep_the_frozen_factor_order() {
    let cases = [
        (3.0, 7.0, 0.002, 5.0),
        (-2.5, 65_700.0, 0.0001, 1.0),
        (0.1, 0.2, 0.000_7, 0.0001),
        (1e-3, 46_842.6, 0.000_55, 10.0),
    ];
    for (q, p, r, m) in cases {
        let v = ContractValue::linear(m);
        assert_eq!(
            v.commission(q, p, r).to_bits(),
            (q * p * r * m).to_bits(),
            "commission {q} {p} {r} {m}"
        );
        assert_eq!(v.funding(q, p, r).to_bits(), (q * p * r * m).to_bits());
        let inverse = ContractValue::inverse(m);
        assert_eq!(
            inverse.commission(q, p, r).to_bits(),
            (q.abs() * m.abs() * 1.0 * r * 1.0).to_bits()
        );
        assert_eq!(inverse.funding(q, p, r).to_bits(), (q * m * r / p).to_bits());
    }
    let inverse = ContractValue::inverse(1.0);
    assert_eq!(inverse.funding(10_000.0, 0.0, 0.0001), 0.0, "no mark, no coin value");
    assert_eq!(
        inverse.commission(-1_000.0, 1.0, 0.000_35),
        inverse.commission(1_000.0, 60_000.0, 0.000_35)
    );
}

/// Inverse funding is the rate on the position's dollars in coin at the mark (bybit: position value
/// = quantity ÷ mark), and a long pays a positive rate while a short receives it.
#[test]
fn an_inverse_funding_charge_is_paid_in_coin_on_the_position_value_at_the_mark() {
    let v = ContractValue::inverse(1.0);
    let long = v.funding(10_000.0, 50_000.0, 0.000_1);
    assert!((long - 10_000.0 / 50_000.0 * 0.000_1).abs() < 1e-17, "{long}");
    assert!(long > 0.0, "a long pays a positive rate");
    assert_eq!(v.funding(-10_000.0, 50_000.0, 0.000_1), -long, "a short receives");
    assert_eq!(v.funding(10_000.0, 0.0, 0.000_1), 0.0, "no mark, no coin value");
}

/// The reverse of `in_settle`, and the bare product the coin conversions spelled.
#[test]
fn in_quote_is_the_settle_amount_at_the_price() {
    assert_eq!(ContractValue::linear(5.0).in_quote(3.0, 60_000.0), 3.0);
    let inverse = ContractValue::inverse(1.0);
    assert_eq!(inverse.in_quote(0.5, 60_000.0).to_bits(), (0.5f64 * 60_000.0).to_bits());
    let back = inverse.in_quote(inverse.in_settle(1_000.0, 66_000.0), 66_000.0);
    assert!((back - 1_000.0).abs() < 1e-9, "{back}");
}

#[test]
fn a_linear_charge_scales_by_the_unit_and_an_inverse_has_none() {
    let es = ContractValue::linear(50.0);
    assert_eq!(es.linear_charge(0.85).map(f64::to_bits), Some((0.85f64 * 50.0).to_bits()));
    assert_eq!(ContractValue::inverse(1.0).linear_charge(0.85), None);
}

/// The simulator gate's `|s|·(p·u)` is not `gross_notional`'s `(|s|·p)·u` in the last bit, which
/// is why it is a method of its own.
#[test]
fn gross_by_unit_takes_the_unit_first() {
    let v = ContractValue::linear(0.7);
    assert_eq!(v.gross_by_unit(-3.0, 0.1).to_bits(), (3.0 * (0.1 * 0.7f64)).to_bits());
    assert_ne!(v.gross_by_unit(-3.0, 0.1).to_bits(), v.gross_notional(-3.0, 0.1).to_bits());
    let inverse = ContractValue::inverse(10.0);
    assert_eq!(inverse.gross_by_unit(-3.0, 65_700.0), 30.0, "the price never enters");
    assert_eq!(inverse.gross_by_unit(1.0, 65_700.0), inverse.order_notional(1.0, 65_700.0));
}

/// The risk sizers' price-move arithmetic, moved here bit for bit.
#[test]
fn the_move_risks_are_the_sizers_products() {
    for (b, t, u) in [(100.0, 97.5, 1.0), (5_000.0, 4_987.25, 50.0), (0.25, 0.3, 10_000.0)] {
        let v = ContractValue::linear(u);
        assert_eq!(v.move_risk(b, t).to_bits(), ((b - t).abs() * u).to_bits());
        assert_eq!(v.move_risk_against(b, 1, 2.5).map(f64::to_bits), Some((2.5 * u).to_bits()));
        assert_eq!(v.stop_risk(-3.0, b, t).to_bits(), ((b - t).abs() * 3.0 * u).to_bits());
    }
    let inverse = ContractValue::inverse(1.0);
    let want = (inverse.in_settle(inverse.unrealized_pnl(60_000.0, 57_000.0, 1.0), 57_000.0)
        * 60_000.0)
        .abs();
    assert_eq!(inverse.move_risk(60_000.0, 57_000.0).to_bits(), want.to_bits());
    assert_eq!(inverse.move_risk_against(60_000.0, 1, 3_000.0), Some(want));
    assert_eq!(inverse.move_risk_against(60_000.0, 1, 60_000.0), None, "to zero: no coin risk");
    assert_eq!(
        inverse.stop_risk(-2_000.0, 60_000.0, 57_000.0).to_bits(),
        (2_000.0 * want).to_bits()
    );
}

// --- the liquidation badges (moved from the pool law's module, `vike_risk::liquidation`, unchanged) ---

fn cross(equity: f64, size: f64, mark: f64, u: f64, others: f64, rate: f64) -> f64 {
    ContractValue::linear(u).cross_liquidation_price(equity, size, mark, others, rate)
}

#[test]
fn cross_est_single_long_below_mark() {
    // long 1 @ mark 100, equity 60, rate 0.05, no others:
    // P = (0 - 60 + 100) / (1·(1 - 0.05)) = 40/0.95 ≈ 42.105 — below the mark
    let p = cross(60.0, 1.0, 100.0, 1.0, 0.0, 0.05);
    assert!((p - 40.0 / 0.95).abs() < 1e-9);
    assert!(p < 100.0);
    // sanity: at P the law's condition-2 binds: equity(P) == rate·notional(P)
    let eq_at = 60.0 + (p - 100.0) * 1.0;
    assert!((eq_at - 0.05 * p).abs() < 1e-9);
}

#[test]
fn cross_est_single_short_above_mark() {
    // short 1 @ mark 100, equity 60: P = (−60 − 100)/(1·(−1 − 0.05)) = 160/1.05 ≈ 152.4
    let p = cross(60.0, -1.0, 100.0, 1.0, 0.0, 0.05);
    assert!(p > 100.0);
    let eq_at = 60.0 + (100.0 - p) * 1.0;
    assert!((eq_at - 0.05 * p).abs() < 1e-9);
}

#[test]
fn cross_est_other_positions_pull_the_line_closer() {
    let alone = cross(60.0, 1.0, 100.0, 1.0, 0.0, 0.05);
    let crowded = cross(60.0, 1.0, 100.0, 1.0, 500.0, 0.05);
    assert!(crowded > alone); // others' maintenance consumes shared equity → earlier liq
}

#[test]
fn cross_est_healthy_long_clamps_to_zero() {
    // equity so large the solution is negative → 0.0 = "no liquidation by price"
    assert_eq!(cross(1_000.0, 1.0, 100.0, 1.0, 0.0, 0.05), 0.0);
}

#[test]
fn cross_est_degenerate_inputs_zero() {
    assert_eq!(cross(60.0, 0.0, 100.0, 1.0, 0.0, 0.05), 0.0);
    assert_eq!(cross(60.0, 1.0, 0.0, 1.0, 0.0, 0.05), 0.0);
    assert_eq!(cross(60.0, 1.0, 100.0, 0.0, 0.0, 0.05), 0.0);
    assert_eq!(cross(60.0, 1.0, 100.0, 1.0, 0.0, 0.0), 0.0);
    assert_eq!(cross(f64::NAN, 1.0, 100.0, 1.0, 0.0, 0.05), 0.0);
}

/// The badge's own-position term is `(s·u)·mark`, the order it always had, and an inverse
/// contract has no badge.
#[test]
fn cross_est_keeps_its_factor_order_and_withholds_an_inverse_badge() {
    let (eq, s, mark, u, others, rate): (f64, f64, f64, f64, f64, f64) =
        (0.1, 3.0, 0.1, 0.7, 1.2, 0.05);
    let denominator = u * (s - rate * s.abs());
    let was = (rate * others - eq + s * u * mark) / denominator;
    assert!(was.is_finite() && was > 0.0, "{was}");
    assert_eq!(cross(eq, s, mark, u, others, rate).to_bits(), was.to_bits());
    assert_eq!(
        ContractValue::inverse(1.0).cross_liquidation_price(60.0, 1.0, 100.0, 0.0, 0.05),
        0.0
    );
}

#[test]
fn the_isolated_badge_is_the_linear_closed_form_and_none_on_inverse() {
    let lin = ContractValue::linear(50.0).isolated_liquidation_price(64_000.0, 1, 0.1, 0.005);
    assert_eq!(lin.to_bits(), crate::liquidation_price(64_000.0, 1, 0.1, 0.005).to_bits());
    assert_eq!(
        ContractValue::inverse(1.0).isolated_liquidation_price(64_000.0, 1, 0.1, 0.005),
        0.0
    );
}

/// THE averaging law: two 1,000-USD buys at 50,000 and 60,000 average 54,545.45 on an inverse
/// contract (the coin outlay `Σq/p`), 55,000 on a linear one; the linear arm is the expression an
/// order's VWAP and the cost-basis add always spelled, bit for bit, an empty holding included.
#[test]
fn the_averaging_law_is_arithmetic_linear_and_harmonic_inverse() {
    let inverse = ContractValue::inverse(1.0);
    let avg = inverse.average_price(1_000.0, 50_000.0, 1_000.0, 60_000.0);
    assert!((avg - 600_000_000.0 / 11_000.0).abs() < 1e-9, "{avg}");
    assert!((avg - 54_545.454_545).abs() < 1e-6, "{avg}");
    let lin = ContractValue::linear(1.0);
    assert_eq!(lin.average_price(1_000.0, 50_000.0, 1_000.0, 60_000.0), 55_000.0);
    for (held, held_price, q, px) in
        [(0.0, 0.0, 0.3, 65_700.1), (0.7, 1.1, 0.2, 1.3), (3.0, 100.0, 1.0, 130.0)]
    {
        for v in [ContractValue::linear(1.0), ContractValue::linear(50.0)] {
            let old = (held_price * held + px * q) / (held + q);
            assert_eq!(v.average_price(held, held_price, q, px).to_bits(), old.to_bits());
        }
    }
    // an empty holding is its first price exactly; a price with no reciprocal stays arithmetic
    assert_eq!(inverse.average_price(0.0, 0.0, 7.0, 65_700.3).to_bits(), 65_700.3f64.to_bits());
    assert_eq!(inverse.average_price(10.0, 0.0, 10.0, 200.0), 100.0, "no entry: arithmetic");
    // the unit does not average: the law is the same at any face
    let face = ContractValue::inverse(100.0).average_price(10.0, 50_000.0, 10.0, 60_000.0);
    assert_eq!(face.to_bits(), inverse.average_price(10.0, 50_000.0, 10.0, 60_000.0).to_bits());
}

/// One contract's units as another's: 10 Deribit dollars are 10/65,000 BTC, not 10 BTC; one BTC
/// is 650 contracts of 100 dollars; the same value is the quantity itself, bit for bit.
#[test]
fn units_as_converts_by_value_at_one_price_and_keeps_the_sign() {
    let deribit = ContractValue::inverse(1.0);
    let btc = ContractValue::linear(1.0);
    assert_eq!(deribit.units_as(10.0, 65_000.0, btc), 10.0 / 65_000.0);
    assert_eq!(deribit.units_as(-10.0, 65_000.0, btc), -10.0 / 65_000.0, "the sign is kept");
    assert_eq!(btc.units_as(1.0, 65_000.0, ContractValue::inverse(100.0)), 650.0);
    assert_eq!(
        ContractValue::linear(50.0).units_as(2.0, 5_000.0, ContractValue::linear(5.0)),
        20.0
    );
    for q in [0.1, -3.7, 1e-9] {
        for v in [btc, deribit, ContractValue::linear(0.7)] {
            assert_eq!(v.units_as(q, 123.456, v).to_bits(), q.to_bits(), "{v:?}");
        }
    }
    assert_eq!(deribit.units_as(10.0, f64::NAN, btc), 0.0, "no price, no conversion");
    assert_eq!(deribit.units_as(10.0, 0.0, btc), 0.0);
}

/// The book walk's taker price on an inverse book is the harmonic average of the walked levels;
/// on a linear one it is the walk's own VWAP, bit for bit, refusals included.
#[test]
fn the_taker_price_of_an_inverse_book_is_harmonic() {
    use vike_marketdata::{L2Book, L2BookLevel, book_taker_price};
    let mut b = L2Book::new(0.5);
    b.apply_snapshot(
        1,
        &[L2BookLevel::new(49_000.0, 1_000.0)],
        &[L2BookLevel::new(50_000.0, 1_000.0), L2BookLevel::new(60_000.0, 1_000.0)],
    );
    let inverse = ContractValue::inverse(1.0);
    let got = inverse.taker_price(&b, 1, 2_000.0, None).expect("covered");
    assert!((got - 54_545.454_545).abs() < 1e-6, "{got}");
    let lin = ContractValue::linear(1.0).taker_price(&b, 1, 2_000.0, None);
    assert_eq!(lin, Some(55_000.0));
    for (side, qty, limit) in [(1, 1_500.0, None), (1, 2_000.0, Some(55_000.0)), (-1, 10.0, None)] {
        assert_eq!(
            ContractValue::linear(10.0).taker_price(&b, side, qty, limit),
            book_taker_price(&b, side, qty, limit)
        );
    }
    assert_eq!(inverse.taker_price(&b, 1, 5_000.0, None), None, "beyond the displayed depth");
    assert_eq!(inverse.taker_price(&b, 1, 2_000.0, Some(55_000.0)), None, "past the limit");
    assert_eq!(inverse.taker_price(&b, 1, 500.0, None), Some(50_000.0), "one level: its price");
}

/// The running `qty × average` is the `Σ qty × px` it always was on a linear contract, bit for
/// bit, and on an inverse one divides back to the harmonic average.
#[test]
fn the_running_quantity_price_reads_back_the_averaging_law() {
    for v in [ContractValue::linear(1.0), ContractValue::linear(50.0)] {
        for (held, sum, q, px) in [(0.0, 0.0, 0.3, 65_700.1), (0.7, 0.77, 0.2, 1.3)] {
            assert_eq!(v.add_quantity_price(held, sum, q, px).to_bits(), (sum + q * px).to_bits());
        }
    }
    let inverse = ContractValue::inverse(1.0);
    let first = inverse.add_quantity_price(0.0, 0.0, 1_000.0, 50_000.0);
    assert_eq!(first, 50_000_000.0, "a first fill is its own price times its size");
    let both = inverse.add_quantity_price(1_000.0, first, 1_000.0, 60_000.0);
    assert!((both / 2_000.0 - 54_545.454_545).abs() < 1e-6, "{}", both / 2_000.0);
}

#[test]
fn the_default_is_linear_one_and_only_it_is_default() {
    assert!(ContractValue::default().is_default());
    assert!(ContractValue::linear(1.0).is_default());
    assert!(!ContractValue::linear(10.0).is_default());
    assert!(!ContractValue::inverse(1.0).is_default());
}

#[test]
fn the_serde_shape_names_its_kind_and_round_trips() {
    for v in [ContractValue::linear(1.0), ContractValue::inverse(1.0), ContractValue::linear(0.5)] {
        let s = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<ContractValue>(&s).unwrap(), v);
    }
    assert_eq!(
        serde_json::to_string(&ContractValue::inverse(1.0)).unwrap(),
        r#"{"kind":"inverse","per_unit":1.0}"#
    );
}
