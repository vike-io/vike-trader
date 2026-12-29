use super::*;

/// Build an equity curve whose per-bar returns equal `rets` exactly.
fn eq_from_returns(rets: &[f64]) -> Vec<f64> {
    crate::test_support::equity_from_returns(1.0, rets)
}

fn t(pnl: f64) -> Trade {
    Trade {
        entry_price: 1.0,
        exit_price: 1.0,
        size: 1.0,
        pnl,
        commissions: 0.0,
        entry_timestamp: 0,
        exit_timestamp: 0,
        symbol: String::new(),
        mae: 0.0,
        mfe: 0.0,
        is_long: false,
    }
}

// Reference values verified against an independent implementation of these statistics
// (2026-07-08) — same math, house 0.0-sentinel convention instead of NaN for
// degenerate inputs.

#[test]
fn risk_return_ratio_known_value() {
    let eq = eq_from_returns(&[0.1, -0.05, 0.2, -0.1, 0.15]);
    assert!((risk_return_ratio(&eq) - 0.463_600_445_571_753_45).abs() < 1e-9);
}

#[test]
fn risk_return_ratio_zero_std_is_zero() {
    assert_eq!(risk_return_ratio(&[100.0; 10]), 0.0);
}

#[test]
fn risk_return_ratio_empty_is_zero() {
    assert_eq!(risk_return_ratio(&[]), 0.0);
}

#[test]
fn returns_volatility_known_value() {
    let eq = eq_from_returns(&[0.01, -0.02, 0.03, -0.01, 0.02, 0.04, -0.03, 0.05, -0.04, 0.02]);
    assert!((returns_volatility(&eq, 252.0) - 0.485_262_815_389_763_96).abs() < 1e-9);
}

#[test]
fn returns_volatility_empty_is_zero() {
    assert_eq!(returns_volatility(&[], 252.0), 0.0);
}

#[test]
fn returns_skewness_known_value() {
    let eq = eq_from_returns(&[0.01, -0.02, 0.03, -0.01, 0.02, 0.04, -0.03, 0.05, -0.04, 0.02]);
    assert!((returns_skewness(&eq) - (-0.228_720_234_225_963_13)).abs() < 1e-9);
}

#[test]
fn returns_skewness_insufficient_data_is_zero() {
    assert_eq!(returns_skewness(&[100.0, 101.0, 99.0]), 0.0);
}

#[test]
fn returns_skewness_zero_dispersion_is_zero() {
    assert_eq!(returns_skewness(&[100.0; 5]), 0.0);
}

#[test]
fn returns_kurtosis_known_value() {
    let eq = eq_from_returns(&[0.01, -0.02, 0.03, -0.01, 0.02, 0.04, -0.03, 0.05, -0.04, 0.02]);
    assert!((returns_kurtosis(&eq) - (-1.262_244_325_199_502_8)).abs() < 1e-9);
}

#[test]
fn returns_kurtosis_insufficient_data_is_zero() {
    assert_eq!(returns_kurtosis(&[100.0, 101.0, 99.0, 102.0]), 0.0);
}

#[test]
fn tail_ratio_known_value() {
    let eq = eq_from_returns(&[0.01, -0.02, 0.03, -0.01, 0.02, 0.04, -0.03, 0.05, -0.04, 0.02]);
    assert!((tail_ratio(&eq) - 1.281_690_140_845_070_4).abs() < 1e-9);
}

#[test]
fn tail_ratio_symmetric_is_near_one() {
    let eq = eq_from_returns(&[-0.03, -0.02, -0.01, 0.0, 0.01, 0.02, 0.03]);
    assert!((tail_ratio(&eq) - 1.0).abs() < 1e-9);
}

#[test]
fn tail_ratio_insufficient_data_is_zero() {
    assert_eq!(tail_ratio(&[100.0, 101.0]), 0.0);
}

/// The equity curve of one ten-return series the VaR and ES tests read at several levels.
fn tail_curve() -> Vec<f64> {
    eq_from_returns(&[0.02, -0.05, 0.01, -0.08, 0.03, -0.02, 0.04, -0.10, 0.015, -0.03])
}

#[test]
fn value_at_risk_known_value() {
    assert!((value_at_risk(&tail_curve(), 0.95) - (-0.091)).abs() < 1e-9);
}

#[test]
fn value_at_risk_empty_is_zero() {
    assert_eq!(value_at_risk(&[], 0.95), 0.0);
}

#[test]
fn expected_shortfall_known_value() {
    assert!((expected_shortfall(&tail_curve(), 0.95) - (-0.10)).abs() < 1e-9);
}

#[test]
fn expected_shortfall_multi_element_tail() {
    assert!((expected_shortfall(&tail_curve(), 0.60) - (-0.065)).abs() < 1e-9);
}

#[test]
fn expected_shortfall_at_most_value_at_risk() {
    let eq = tail_curve();
    assert!(expected_shortfall(&eq, 0.90) <= value_at_risk(&eq, 0.90));
}

#[test]
fn expected_shortfall_empty_is_zero() {
    assert_eq!(expected_shortfall(&[], 0.95), 0.0);
}

#[test]
fn sqn_known_value() {
    let pnls = [10.0, -5.0, 20.0, -10.0, 15.0];
    let trades: Vec<Trade> = pnls.iter().map(|&p| t(p)).collect();
    let mean = pnls.iter().sum::<f64>() / pnls.len() as f64;
    let var = pnls.iter().map(|p| (p - mean).powf(2.0)).sum::<f64>() / (pnls.len() - 1) as f64;
    let expected = (pnls.len() as f64).sqrt() * mean / var.sqrt();
    assert!((sqn(&trades) - expected).abs() < 1e-9);
}

#[test]
fn sqn_no_trades_is_zero() {
    assert_eq!(sqn(&[]), 0.0);
}

#[test]
fn sqn_one_trade_is_zero() {
    assert_eq!(sqn(&[t(10.0)]), 0.0);
}

#[test]
fn sqn_zero_std_is_zero() {
    assert_eq!(sqn(&[t(10.0), t(10.0), t(10.0)]), 0.0);
}

#[test]
fn ulcer_performance_index_positive_for_curve_with_drawdown() {
    let eq = [10_000.0, 12_000.0, 9_000.0, 13_000.0];
    assert!(ulcer_performance_index(&eq, 252.0) > 0.0);
}

/// An account that lost everything grew by -100%, the answer `vike_trade_ledger`'s CAGR gives for the
/// same account: the ONE law is `vike_math::time_series::compound_annual_growth_rate`.
#[test]
fn cagr_of_a_total_loss_is_minus_one() {
    assert_eq!(cagr(&[100.0, 50.0, 0.0], 252.0), -1.0, "the account is gone");
    assert_eq!(cagr(&[100.0, -5.0], 252.0), -1.0, "a negative end is gone too");
    // A short intraday run trips the overflow guard for a GAIN, not for a total loss: -100% needs no
    // `growth^exponent`.
    assert_eq!(cagr(&[100.0, 0.0], 525_600.0), -1.0);
    assert_eq!(cagr(&[100.0, 120.0], 525_600.0), 0.0, "the guard still answers a gain with 0.0");
    assert_eq!(cagr(&[0.0, 100.0], 252.0), 0.0, "no start, no growth to measure");
}

/// The one law's "cannot annualise" answer, at the exponents the ledger's CAGR meets over a sub-day span
/// (`vike_trade_ledger`'s `growth_compounds_over_calendar_days` and `a_span_too_short_to_annualise_is_zero_never_infinity`).
#[test]
fn cagr_answers_zero_where_the_law_cannot_annualise() {
    assert_eq!(cagr(&[100.0, 100.01], 1_825.0), 0.0, "an exponent past 1000, a small gain");
    assert_eq!(cagr(&[1.0, 1_000_001.0], 730.0), 0.0, "the power overflows: not infinity");
}

/// Calmar is the CAGR over the maximum drawdown: a total loss is -100% over a 100% drawdown, where the inline
/// copy of the growth answered 0.0.
#[test]
fn calmar_of_a_total_loss_is_its_cagr_over_its_drawdown() {
    assert_eq!(calmar(&[100.0, 50.0, 0.0], 252.0), -1.0);
}

#[test]
fn ulcer_performance_index_zero_ulcer_and_positive_cagr_is_inf() {
    let eq: Vec<f64> = (0..252).map(|i| 10_000.0 + i as f64 * 50.0).collect();
    assert_eq!(ulcer_performance_index(&eq, 252.0), f64::INFINITY);
}

#[test]
fn ulcer_performance_index_flat_is_zero() {
    assert_eq!(ulcer_performance_index(&[100.0; 10], 252.0), 0.0);
}

fn tl(is_long: bool) -> Trade {
    Trade { is_long, ..t(0.0) }
}

#[test]
fn long_ratio_all_long() {
    assert_eq!(long_ratio(&[tl(true), tl(true), tl(true)]), 1.0);
}

#[test]
fn long_ratio_all_short() {
    assert_eq!(long_ratio(&[tl(false), tl(false)]), 0.0);
}

#[test]
fn long_ratio_mixed() {
    let trades = [tl(true), tl(false), tl(true), tl(false)];
    assert_eq!(long_ratio(&trades), 0.5);
}

#[test]
fn long_ratio_no_trades_is_zero() {
    assert_eq!(long_ratio(&[]), 0.0);
}

/// A trade's return is its price move in its own direction: a long that rose and a short that fell both earned.
#[test]
fn trade_return_follows_the_trades_direction() {
    let trade = |is_long: bool| Trade { entry_price: 100.0, exit_price: 110.0, is_long, ..t(0.0) };
    assert!((trade_return(&trade(true)) - 0.1).abs() < 1e-12);
    assert!((trade_return(&trade(false)) + 0.1).abs() < 1e-12);
}

/// The walk's drop at each value is the underwater line, and its worst is still `max_drawdown`'s.
#[test]
fn the_drawdown_walk_answers_each_values_drop_below_the_peak() {
    let curve = [100.0, 120.0, 90.0, 130.0, 117.0];
    let mut walk = DrawdownWalk::default();
    let drops: Vec<f64> = curve.iter().map(|&v| walk.push(v)).collect();
    assert_eq!(drops, vec![0.0, 0.0, 0.25, 0.0, 0.1]);
    assert_eq!(walk.worst(), max_drawdown(&curve));
}

/// **The bits every curve statistic answers**, over `crate::test_support::pinned_curves`: recorded on
/// `origin/main` at `00b73ad58b` (2026-12-27), before the report's statistics came to share their passes and to
/// select where they sorted, so a change in HOW one is computed moves none of them (decision 0021: never
/// re-pin one to pass).
///
/// ⚠ Re-pinned ONCE, 2026-12-29, for the owner's ruling «Метрики считать за 1 обход плюс 1 выбор квантилей. Если
/// последние знаки сдвинутся, это принимается так же, как у индикаторов» (decision 0294's amendment of that day):
/// the variance and the higher moments come off one walk's power sums about the mean of the first returns, and
/// the K-ratio's fit off one walk's sums about the curve's chord, so these moved in their last bits (before ->
/// after): `sharpe` `ae6f704b7fd4b739` -> `44da7e19c5be3340`, `k_ratio` `2df933510ea73748` -> `055e8832df16ee2f`,
/// `risk_return_ratio` `f8617b87a0c0a249` -> `b30f6f91d398a2fa`, `returns_volatility` `7a5e4e05aefd49da` ->
/// `cd91195f2b5ae8e7`, `returns_skewness` `aa0cdfa7f7f1bb5e` -> `72152b7cc0792aed`, `returns_kurtosis`
/// `976f413e77be4b28` -> `5d2e379c1a29a3ac` and `sharpe_moments` `a29e4bfb9033165c` -> `f610f36da068fe76`. The
/// other thirteen held, the mean the Sharpe divides among them.
#[test]
fn every_curve_door_keeps_its_bits() {
    type Door = fn(&[f64]) -> Vec<f64>;
    const CONFIDENCES: [f64; 5] = [0.95, 0.99, 0.5, 0.0, 1.0];
    let doors: [(&str, Door, &str); 20] = [
        ("returns", returns, "60f603bc5dac4044"),
        ("total_return", |eq| vec![total_return(eq)], "11e7e12af691b602"),
        ("max_drawdown", |eq| vec![max_drawdown(eq)], "b1510a262a3c2865"),
        ("sharpe", |eq| vec![sharpe(eq, 252.0)], "44da7e19c5be3340"),
        ("sortino", |eq| vec![sortino(eq, 252.0)], "d8d13981b5da05a0"),
        ("calmar", |eq| vec![calmar(eq, 252.0)], "6e89ba238ea78d12"),
        ("cagr", |eq| vec![cagr(eq, 252.0)], "02f69b93a8a3b430"),
        ("recovery_factor", |eq| vec![recovery_factor(eq)], "480880e33ad10a3f"),
        ("ulcer_index", |eq| vec![ulcer_index(eq)], "2d46cfd20012930b"),
        (
            "ulcer_performance_index",
            |eq| vec![ulcer_performance_index(eq, 252.0)],
            "7914cc931947fad6",
        ),
        ("k_ratio", |eq| vec![k_ratio(eq)], "055e8832df16ee2f"),
        ("risk_return_ratio", |eq| vec![risk_return_ratio(eq)], "b30f6f91d398a2fa"),
        ("returns_volatility", |eq| vec![returns_volatility(eq, 252.0)], "cd91195f2b5ae8e7"),
        ("returns_skewness", |eq| vec![returns_skewness(eq)], "72152b7cc0792aed"),
        ("returns_kurtosis", |eq| vec![returns_kurtosis(eq)], "5d2e379c1a29a3ac"),
        ("tail_ratio", |eq| vec![tail_ratio(eq)], "e63f66151d50b50c"),
        (
            "omega",
            |eq| vec![omega(eq, 0.0), omega(eq, 0.001), omega(eq, -0.001)],
            "77cf637ffa602079",
        ),
        (
            "value_at_risk",
            |eq| CONFIDENCES.map(|c| value_at_risk(eq, c)).to_vec(),
            "68fb8a9d7fe94fa4",
        ),
        (
            "expected_shortfall",
            |eq| CONFIDENCES.map(|c| expected_shortfall(eq, c)).to_vec(),
            "efa64ba911d6080d",
        ),
        ("sharpe_moments", |eq| vec![crate::overfit::sharpe_moments(eq).psr()], "f610f36da068fe76"),
    ];
    let curves = crate::test_support::pinned_curves();
    let digest = |door: Door| {
        crate::test_support::bits_digest(curves.iter().flat_map(|eq| door(eq.as_slice())))
    };
    let got: Vec<(&str, String)> =
        doors.iter().map(|(name, door, _)| (*name, digest(*door))).collect();
    let pinned: Vec<(&str, String)> =
        doors.iter().map(|(name, _, pin)| (*name, (*pin).to_string())).collect();
    assert_eq!(got, pinned);
}

/// The returns written by a walk that knows its length are the walk that checked each step, and the K-ratio's
/// log equity taken inside the one walk is the fit of those logs written out first: on a curve with no gap and
/// on curves with a zero of each sign, a NaN or a negative point, and on the shortest, every bit is the index
/// loop's, the written-out fit's (the logs off their chord, summed in the walk's lanes) and the filtered fit's.
#[test]
fn the_returns_and_the_k_ratio_with_or_without_a_gap_are_the_checked_walks() {
    let returns_checked = |eq: &[f64]| -> Vec<f64> {
        (1..eq.len()).filter(|&i| eq[i - 1] != 0.0).map(|i| eq[i] / eq[i - 1] - 1.0).collect()
    };
    let k_ratio_filtered = |eq: &[f64]| {
        if eq.len() < 2 {
            return 0.0;
        }
        let logs: Vec<f64> = eq.iter().filter(|&&v| v > 0.0).map(|&v| libm::log(v)).collect();
        if logs.len() == eq.len() {
            let n = logs.len();
            let slope = (logs[n - 1] - logs[0]) / (n - 1) as f64;
            let mean_x = (n - 1) as f64 / 2.0;
            let off: Vec<f64> =
                logs.iter().enumerate().map(|(i, &y)| (y - logs[0]) - slope * i as f64).collect();
            let [y, xy, yy] =
                vike_math::summation::compensated_sums_sixteen_lanes(&off[1..], |j, y| {
                    let x = (j + 1) as f64;
                    [y, (x - mean_x) * y, vike_math::powers::square(y)]
                });
            return vike_math::regression::slope_t_value_on_index_of_sums(n, slope, y, xy, yy);
        }
        let positive = eq.iter().enumerate().filter(|&(_, &v)| v > 0.0);
        let xs: Vec<f64> = positive.map(|(i, _)| i as f64).collect();
        vike_math::regression::slope_t_value(&xs, &logs)
    };
    let smooth: Vec<f64> = (0..300).map(|i| 100.0 + f64::from(i * 7 % 19) * 0.37).collect();
    let with = |at: usize, v: f64| {
        let mut eq = smooth.clone();
        eq[at] = v;
        eq
    };
    let curves = [
        smooth.clone(),
        with(17, 0.0),
        with(40, -0.0),
        with(80, f64::NAN),
        with(120, -3.0),
        with(299, 0.0),
        Vec::new(),
        vec![5.0],
        vec![0.0, 1.0],
    ];
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    for (i, eq) in curves.iter().enumerate() {
        assert_eq!(bits(&returns(eq)), bits(&returns_checked(eq)), "curve {i}: returns");
        assert_eq!(k_ratio(eq).to_bits(), k_ratio_filtered(eq).to_bits(), "curve {i}: k-ratio");
    }
}
