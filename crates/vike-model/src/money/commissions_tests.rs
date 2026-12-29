use super::*;

#[test]
fn percent_maker_taker_distinguishes_sides() {
    let s = CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.5 };
    // maker: 2 bps of 1000 notional = 0.2; taker: 5.5 bps = 0.55
    assert_eq!(s.commission(true, 10.0, 100.0), 10.0 * 100.0 * (2.0 / 10_000.0));
    assert_eq!(s.commission(false, 10.0, 100.0), 10.0 * 100.0 * (5.5 / 10_000.0));
}

#[test]
fn commission_is_the_broker_sim_primitive_bit_for_bit() {
    // Guards the paper byte-path: commission == qty*px*(bps/1e4) in the SAME associativity as
    // `ContractValue::fee(size, px, rate)` at unit 1.0 (once `broker_sim::fee`), rate = bps/1e4.
    let s = CommissionSchedule::PercentMakerTaker { maker_bps: 7.0, taker_bps: 7.0 };
    let (q, p) = (0.375, 29550.1234);
    let rate = 7.0 / 10_000.0;
    assert_eq!(s.commission(false, q, p), q * p * rate);
    assert_eq!(
        s.commission(false, q, p).to_bits(),
        ContractValue::default().commission(q, p, rate).to_bits()
    );
}

#[test]
fn per_share_floor_and_cap() {
    let s =
        CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 0.005 };
    // tiny order: 10 shares * $0.005 = $0.05 -> floored to $1.00 min
    assert_eq!(s.commission(false, 10.0, 100.0), 1.0);
    // mid order: 1000 shares * $0.005 = $5.00, cap = 0.5% * 1000 * $50 = $250 -> $5.00
    assert_eq!(s.commission(false, 1000.0, 50.0), 5.0);
    // penny-stock huge order: 100000 * $0.005 = $500 raw, cap = 0.5% * 100000 * $0.20 = $100
    assert_eq!(s.commission(false, 100_000.0, 0.20), 100.0);
    // is_maker is ignored for the per-share shape
    assert_eq!(s.commission(true, 10.0, 100.0), s.commission(false, 10.0, 100.0));
}

/// IBKR's FX row: 0.2 bps of the trade value, never below 2.00 an order, maker == taker. The rate
/// term scales with the contract unit, the minimum does not, and neither the flat pair nor the
/// round-trip seams may read the floored shape as a plain rate.
#[test]
fn bps_with_floor_charges_the_rate_or_the_minimum_whichever_is_larger() {
    let fx = CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 };
    // 25,000 EUR at 1.08 = 27,000 USD of value: 0.2 bps is 0.54, so the 2.00 minimum binds.
    assert_eq!(fx.commission(false, 25_000.0, 1.08), 2.0);
    // 2,000,000 at 1.08: 0.2 bps of 2,160,000 = 43.2, above the minimum.
    assert_eq!(fx.commission(false, 2_000_000.0, 1.08), 2_000_000.0 * 1.08 * (0.2 / 10_000.0));
    assert_eq!(fx.commission(true, 2_000_000.0, 1.08), fx.commission(false, 2_000_000.0, 1.08));
    let m = ContractValue::linear(10.0);
    assert_eq!(fx.commission_on(false, 1.0, 1.0, m), 2.0, "the minimum is not scaled");
    assert_eq!(
        fx.commission_on(false, 1e6, 1.08, m),
        1e6 * 1.08 * (0.2 / 10_000.0) * 10.0,
        "the rate term is"
    );
    assert_eq!(fx.maker_taker_rates(), (0.2 / 10_000.0, 0.2 / 10_000.0));
    let flat = CommissionSchedule::PercentMakerTaker { maker_bps: 1.0, taker_bps: 1.0 };
    assert_eq!(commission_round_trip_maker(fx), None);
    assert_eq!(commission_round_trip_xemm(fx, flat, false), None);
    assert_eq!(commission_round_trip_xemm(flat, fx, false), None);
}

#[test]
fn percent_of_underlying_commission_degrades_to_bounded_premium_approx() {
    // The paper site (premium-only): min(bps × premium, cap × premium). bps ≪ cap, so the bps
    // term wins and the number matches the old PercentMakerTaker{3,3} paper figure bit-for-bit.
    let d = CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };
    let (qty, premium) = (2.0, 3000.0);
    assert_eq!(d.commission(false, qty, premium), qty * premium * (3.0 / 10_000.0));
    // identical to the schedule this replaced, at the paper site
    let old = CommissionSchedule::PercentMakerTaker { maker_bps: 3.0, taker_bps: 3.0 };
    assert_eq!(d.commission(false, qty, premium), old.commission(false, qty, premium));
    // maker == taker for the options shape
    assert_eq!(d.commission(true, qty, premium), d.commission(false, qty, premium));
}

#[test]
fn percent_of_underlying_accurate_uses_underlying_with_premium_cap() {
    let d = CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };
    // ATM: 0.03% of underlying (18) < 12.5% of premium (375) → underlying term wins.
    assert_eq!(d.commission_with_underlying(1.0, 3000.0, 60_000.0), 1.0 * 60_000.0 * 0.0003);
    // Cheap deep-OTM: 0.03% of underlying (18) > 12.5% of premium (12.5) → the premium CAP binds
    // (the buyer-protecting rule the flat approximation could never express).
    assert_eq!(d.commission_with_underlying(1.0, 100.0, 60_000.0), 1.0 * 100.0 * 0.125);
    // The accurate path exceeds the premium-only approximation whenever underlying > premium
    // (the honest correction the paper site cannot make without an index price).
    assert!(d.commission_with_underlying(1.0, 3000.0, 60_000.0) > d.commission(false, 1.0, 3000.0));
}

#[test]
fn commission_with_underlying_delegates_for_non_option_shapes() {
    // Non-PercentOfUnderlying shapes ignore the underlying — delegate to the premium commission.
    let p = CommissionSchedule::PercentMakerTaker { maker_bps: 10.0, taker_bps: 10.0 };
    assert_eq!(p.commission_with_underlying(2.0, 100.0, 9_999.0), p.commission(false, 2.0, 100.0));
    assert_eq!(CommissionSchedule::Free.commission_with_underlying(2.0, 100.0, 9_999.0), 0.0);
}

#[test]
fn percent_of_underlying_reports_maker_taker_fraction() {
    let d = CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };
    assert_eq!(d.maker_taker_rates(), (3.0 / 10_000.0, 3.0 / 10_000.0));
}

#[test]
fn free_is_zero() {
    assert_eq!(CommissionSchedule::Free.commission(true, 10.0, 100.0), 0.0);
    assert_eq!(CommissionSchedule::Free.commission(false, 10.0, 100.0), 0.0);
}

#[test]
fn maker_taker_rates_only_for_percent() {
    let s = CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.0 };
    assert_eq!(s.maker_taker_rates(), (2.0 / 10_000.0, 5.0 / 10_000.0));
    assert_eq!(CommissionSchedule::Free.maker_taker_rates(), (0.0, 0.0));
    assert_eq!(
        CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 0.005 }
            .maker_taker_rates(),
        (0.0, 0.0)
    );
}

#[test]
fn from_fractions_round_trips_to_commission() {
    let s = CommissionSchedule::from_fractions(0.001, 0.001); // 10 bps / 10 bps
    assert_eq!(s, CommissionSchedule::PercentMakerTaker { maker_bps: 10.0, taker_bps: 10.0 });
    assert_eq!(s.commission(false, 2.0, 100.0), 2.0 * 100.0 * (10.0 / 10_000.0));
    // from_binance_rates is the same construction
    assert_eq!(CommissionSchedule::from_binance_rates(0.001, 0.001), s);
}

#[test]
fn probability_scaled_taker_curve_peaks_at_half() {
    let s = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.0,
        maker_rebate_share: 0.0,
    };
    // p = 0.5 is the curve peak: commission = qty * rate * 0.25.
    assert_eq!(s.commission(false, 100.0, 0.5), 100.0 * 0.02 * (0.5 * (1.0 - 0.5)));
    assert_eq!(s.commission(false, 100.0, 0.5), 0.5);
    // symmetric: p and 1−p charge the same commission (analytically; f64 rounding differs by ulps —
    // 0.2·0.8 evaluates as 0.2·(1−0.2) vs 0.8·(1−0.8), which are not the same bit pattern)
    let (lo, hi) = (s.commission(false, 100.0, 0.2), s.commission(false, 100.0, 0.8));
    assert!((lo - hi).abs() < 1e-12, "curve symmetry: {lo} vs {hi}");
    // every off-peak price charges strictly less than the peak
    for p in [0.01, 0.1, 0.3, 0.49, 0.51, 0.9, 0.99] {
        assert!(s.commission(false, 100.0, p) < s.commission(false, 100.0, 0.5), "p={p}");
    }
}

#[test]
fn probability_scaled_commission_vanishes_at_certainty_bounds() {
    let s = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.01,
        maker_rebate_share: 0.5,
    };
    for is_maker in [false, true] {
        assert_eq!(s.commission(is_maker, 100.0, 0.0), 0.0);
        assert_eq!(s.commission(is_maker, 100.0, 1.0), 0.0);
        // out-of-domain prices clamp into [0,1] — never a negative curve
        assert_eq!(s.commission(is_maker, 100.0, -0.25), 0.0);
        assert_eq!(s.commission(is_maker, 100.0, 1.75), 0.0);
    }
    // p→0 / p→1: the commission tends to zero
    assert!(s.commission(false, 100.0, 1e-9) < 1e-8);
    assert!(s.commission(false, 100.0, 1.0 - 1e-9) < 1e-8);
}

#[test]
fn probability_scaled_maker_rebate_is_negative_commission() {
    // maker_rate 0 + a rebate share: the maker EARNS `share × taker fee` (negative commission,
    // the module's sign convention), while the taker side is unaffected.
    let s = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.0,
        maker_rebate_share: 0.25,
    };
    let taker = s.commission(false, 100.0, 0.5);
    assert_eq!(taker, 100.0 * 0.02 * (0.5 * (1.0 - 0.5)));
    let maker = s.commission(true, 100.0, 0.5);
    assert!(maker < 0.0, "maker commission must be a rebate, got {maker}");
    assert_eq!(maker, -(0.25 * taker));
    // with a nonzero maker_rate and no rebate the maker pays the (positive) maker curve
    let paying = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.01,
        maker_rebate_share: 0.0,
    };
    assert_eq!(paying.commission(true, 100.0, 0.5), 100.0 * 0.01 * (0.5 * (1.0 - 0.5)));
    // rebate nets against a nonzero maker curve: maker_commission − share × taker_commission
    let netted = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.01,
        maker_rebate_share: 0.5,
    };
    let curve = 0.5 * (1.0 - 0.5);
    assert_eq!(
        netted.commission(true, 100.0, 0.5),
        100.0 * 0.01 * curve - 0.5 * (100.0 * 0.02 * curve)
    );
}

#[test]
fn probability_scaled_has_no_flat_rate_and_delegates_underlying() {
    let s = CommissionSchedule::ProbabilityScaled {
        taker_rate: 0.02,
        maker_rate: 0.01,
        maker_rebate_share: 0.5,
    };
    // price-dependent — not expressible as a flat fraction
    assert_eq!(s.maker_taker_rates(), (0.0, 0.0));
    // no underlying concept: delegates to the plain (taker) commission
    assert_eq!(s.commission_with_underlying(100.0, 0.5, 9_999.0), s.commission(false, 100.0, 0.5));
}

/// On a contract of 50 (an ES future at 5,000, 2 contracts) the per-contract commission and the per-order
/// minimum are not scaled (2 × 0.85 = 1.70, so the 2.00 minimum), the notional cap and the percent are
/// charged on the 500,000 the order is worth; at the default unit it is `commission`, bit for bit.
#[test]
fn commission_on_scales_the_rate_terms_and_not_the_currency_terms() {
    let es = ContractValue::linear(50.0);
    let floor =
        CommissionSchedule::PerShareWithFloor { per_share: 0.85, min: 2.0, max_percent: 0.0 };
    assert_eq!(floor.commission_on(false, 2.0, 5_000.0, es), 2.0);
    let capped =
        CommissionSchedule::PerShareWithFloor { per_share: 0.85, min: 2.0, max_percent: 1e-6 };
    assert_eq!(capped.commission_on(false, 2.0, 5_000.0, es), 1e-6 * 2.0 * 5_000.0 * 50.0);
    let pct = CommissionSchedule::PercentMakerTaker { maker_bps: 1.0, taker_bps: 1.0 };
    assert_eq!(pct.commission_on(false, 2.0, 5_000.0, es), 2.0 * 5_000.0 * (1.0 / 10_000.0) * 50.0);
    for s in [floor, capped, pct, CommissionSchedule::Free] {
        let unit = s.commission_on(true, 3.0, 7.0, ContractValue::default());
        assert_eq!(unit.to_bits(), s.commission(true, 3.0, 7.0).to_bits());
    }
}

/// The wire's shape (the gatewayhub lease's `CommissionRates` reply carries the type as it is) round-trips every
/// variant bit for bit, a rate with no short decimal form included.
#[test]
fn every_commission_schedule_round_trips_through_json_bit_for_bit() {
    let all = [
        CommissionSchedule::PercentMakerTaker { maker_bps: 1.0 / 3.0, taker_bps: 2.5 },
        CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 0.5 },
        CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 12.5 },
        CommissionSchedule::ProbabilityScaled {
            taker_rate: 0.07,
            maker_rate: 0.0,
            maker_rebate_share: 0.2,
        },
        CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 },
        CommissionSchedule::Free,
    ];
    for commission in all {
        let json = serde_json::to_string(&commission).expect("encodes");
        let back: CommissionSchedule = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, commission, "{json}");
    }
}

/// The owner's word of 2026-12-27: a schedule whose money amounts are the ACCOUNT's is written in quote money at
/// the rate, so the unchanged fill law and the unchanged booking (`× rate`) land the minimum on the stated amount.
#[test]
fn in_quote_divides_the_money_amounts_by_the_rate_and_leaves_the_rate_terms() {
    let r = 1.0 / 150.0;
    let fx = CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 };
    let quoted = fx.in_quote(r).expect("a usable rate");
    assert_eq!(quoted, CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 / r });
    // 10,000 USD of USDJPY at 150: 0.2 bps is 30 yen, the minimum is 300 yen, booked times the rate is 2 dollars.
    let booked = quoted.commission(false, 10_000.0, 150.0) * r;
    assert!((booked - 2.0).abs() < 1e-12, "{booked}");
    // From 100,000 USD up the rate term is the larger and the minimum plays no part.
    assert_eq!(
        quoted.commission(false, 1e6, 150.0).to_bits(),
        fx.commission(false, 1e6, 150.0).to_bits()
    );
    let shares =
        CommissionSchedule::PerShareWithFloor { per_share: 0.85, min: 1.0, max_percent: 0.01 };
    assert_eq!(
        shares.in_quote(r),
        Some(CommissionSchedule::PerShareWithFloor {
            per_share: 0.85 / r,
            min: 1.0 / r,
            max_percent: 0.01
        })
    );
    // A schedule of rates alone has no amount to move, and a rate of one moves nothing: the same bits.
    let percent = CommissionSchedule::PercentMakerTaker { maker_bps: 1.0, taker_bps: 5.0 };
    assert_eq!(percent.in_quote(r), Some(percent));
    assert_eq!(fx.in_quote(1.0), Some(fx));
    // No usable rate, or an amount that stops being finite: nothing, never the schedule at par.
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MIN_POSITIVE / 4.0] {
        assert_eq!(fx.in_quote(bad), None, "{bad}");
    }
}
