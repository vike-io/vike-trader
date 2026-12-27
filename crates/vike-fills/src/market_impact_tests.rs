use super::*;

fn bar(ts: i64, close: f64, volume: f64) -> Bar {
    Bar { timestamp: ts, open: close, high: close, low: close, close, volume, symbol: None }
}

#[test]
fn window_stats_measures_sigma_and_mean_volume() {
    // closes 100, 110, 121 -> returns 0.1, 0.1 -> sigma 0 (constant growth), avg vol 200
    let bars: Vec<Bar> = vec![bar(0, 100.0, 100.0), bar(1, 110.0, 200.0), bar(2, 121.0, 300.0)];
    let s = window_stats(&bars, 10).unwrap();
    assert!(s.sigma.abs() < 1e-15, "constant returns => zero dispersion, got {}", s.sigma);
    assert!((s.average_volume - 200.0).abs() < 1e-12);
}

#[test]
fn window_stats_honors_the_window_and_needs_three_bars() {
    let bars: Vec<Bar> = (0..10).map(|i| bar(i, 100.0 + i as f64, 10.0 * (i + 1) as f64)).collect();
    // last 3 bars: volumes 80, 90, 100 -> mean 90
    let s = window_stats(&bars, 3).unwrap();
    assert!((s.average_volume - 90.0).abs() < 1e-12);
    assert!(s.sigma > 0.0);
    // whole series mean volume 55
    let all = window_stats(&bars, 100).unwrap();
    assert!((all.average_volume - 55.0).abs() < 1e-12);
    assert!(window_stats(&bars[..2], 10).is_none(), "two bars = one return, not enough");
    assert!(window_stats(&bars, 0).is_none());
}

#[test]
fn window_stats_rejects_a_degenerate_window() {
    let bad: Vec<Bar> = vec![bar(0, 100.0, 10.0), bar(1, 0.0, 10.0), bar(2, 100.0, 10.0)];
    assert!(window_stats(&bad, 10).is_none(), "a zero close has no meaningful return");
    let novol: Vec<Bar> = vec![bar(0, 100.0, 0.0), bar(1, 101.0, 0.0), bar(2, 102.0, 0.0)];
    assert!(window_stats(&novol, 10).is_none(), "zero volume cannot price impact");
}

/// The bar a `ts` falls INSIDE is left out, whether `ts` is its open or strictly inside it.
#[test]
fn window_stats_before_reads_only_the_bars_that_closed_before() {
    let bars: Vec<Bar> =
        (0..6).map(|i| bar(i * 10, 100.0 + i as f64, 10.0 * (i + 1) as f64)).collect();
    let closed = window_stats(&bars[..4], 3);
    assert_eq!(window_stats_before(&bars, 40, 3), closed, "ts at bar 4's open");
    assert_eq!(window_stats_before(&bars, 45, 3), closed, "ts inside bar 4");
    assert_eq!(window_stats_before(&bars, 20, 3), None, "only bars 0 and 1 closed before");
}

const CONTEXT: ImpactModelMarketStatistics =
    ImpactModelMarketStatistics { sigma: 0.02, average_volume: 1_000.0 };

/// Hand-computed: qty 10 of a 1000 mean volume at sigma 2% and unit horizon, so
/// `nu = 0.01` and both terms read off it.
#[test]
fn unit_impact_terms_match_a_hand_computed_value() {
    let (p, t) = unit_impact_terms(10.0, &CONTEXT, 1.0).unwrap();
    assert_eq!(p, 0.02 * libm::pow(0.01, 0.891));
    assert_eq!(t, 0.02 * libm::pow(0.01, 0.600));
    // At a horizon of 2 the temporary term sees half the rate and the permanent one does not move.
    let (p2, t2) = unit_impact_terms(10.0, &CONTEXT, 2.0).unwrap();
    assert!((p2 - p).abs() < 1e-18, "{p2} vs {p}");
    assert_eq!(t2, 0.02 * libm::pow(0.005, 0.600));
    assert_eq!(unit_impact_terms(0.0, &CONTEXT, 1.0), None);
    assert_eq!(unit_impact_terms(10.0, &CONTEXT, 0.0), None);
    let flat = ImpactModelMarketStatistics { sigma: 0.0, ..CONTEXT };
    assert_eq!(unit_impact_terms(10.0, &flat, 1.0), None);
}

/// A fill whose prices are exactly the model's at `(base, gamma, eta)`.
fn modelled(
    side: i32,
    quantity: f64,
    base: f64,
    gamma: f64,
    eta: f64,
    execution_time: f64,
) -> ImpactFill {
    let (p, t) = unit_impact_terms(quantity, &CONTEXT, execution_time).unwrap();
    let s = f64::from(side);
    let arrival_mid = 100.0;
    ImpactFill {
        side,
        quantity,
        price: arrival_mid * (1.0 + s * (base + gamma * p + eta * t)),
        arrival_mid,
        after_mid: arrival_mid * (1.0 + s * gamma * p),
        context: CONTEXT,
    }
}

/// Fills priced by the model are fitted back to its coefficients, on both sides.
#[test]
fn calibrate_impact_recovers_the_coefficients_that_priced_the_fills() {
    let (base, gamma, eta, execution_time) = (0.0002, 0.5, 0.25, 2.0);
    let fills: Vec<ImpactFill> = [(1, 5.0), (-1, 20.0), (1, 80.0), (-1, 160.0), (1, 400.0)]
        .iter()
        .map(|&(side, quantity)| modelled(side, quantity, base, gamma, eta, execution_time))
        .collect();
    let fit = calibrate_impact(&fills, execution_time).unwrap();
    assert_eq!(fit.fills, 5);
    let close = |got: f64, want: f64| (got - want).abs() <= 1e-9 * want.abs();
    assert!(close(fit.gamma, gamma), "gamma {}", fit.gamma);
    assert!(close(fit.eta, eta), "eta {}", fit.eta);
    assert!((fit.base - base).abs() < 1e-12, "base {}", fit.base);
}

/// Hand-computed least squares on two fills with no permanent move: `gamma` is 0, and `eta` and
/// `base` are the line through the two (temporary term, cost) points.
#[test]
fn calibrate_impact_is_the_line_through_two_points() {
    let fill = |quantity: f64, cost: f64| ImpactFill {
        side: 1,
        quantity,
        price: 100.0 * (1.0 + cost),
        arrival_mid: 100.0,
        after_mid: 100.0,
        context: CONTEXT,
    };
    let (t1, t2) = (
        unit_impact_terms(10.0, &CONTEXT, 1.0).unwrap().1,
        unit_impact_terms(40.0, &CONTEXT, 1.0).unwrap().1,
    );
    let fit = calibrate_impact(&[fill(10.0, 0.001), fill(40.0, 0.003)], 1.0).unwrap();
    assert_eq!(fit.gamma, 0.0);
    let (c1, c2) = ((100.0 * 1.001 - 100.0) / 100.0, (100.0 * 1.003 - 100.0) / 100.0);
    let eta = (c2 - c1) / (t2 - t1);
    assert!((fit.eta - eta).abs() <= 1e-9 * eta, "eta {} vs {eta}", fit.eta);
    assert!((fit.base - (c1 - eta * t1)).abs() < 1e-12, "base {}", fit.base);
}

/// Nothing to identify: one fill, fills of one size in one context, a side that is not `±1`.
#[test]
fn calibrate_impact_refuses_what_it_cannot_identify() {
    let one = modelled(1, 10.0, 0.0, 0.3, 0.1, 1.0);
    assert_eq!(calibrate_impact(&[one], 1.0), None);
    assert_eq!(calibrate_impact(&[one, one], 1.0), None, "the temporary term does not vary");
    let sideless = ImpactFill { side: 0, ..modelled(1, 40.0, 0.0, 0.3, 0.1, 1.0) };
    assert_eq!(calibrate_impact(&[one, sideless], 1.0), None, "a side of 0 is skipped");
}

// --- the tick-lane window, moved with it from the simulator's impact tests (2026-12-13) -------

/// The two windows are ONE measurement: an `ImpactModelTickWindow` fed the same (price, size) pairs a bar
/// series carries measures bit-identically. This is what stops the tick lane from growing a
/// second, subtly different definition of `sigma`.
#[test]
fn the_tick_window_measures_exactly_what_the_bar_window_measures() {
    let bars: Vec<Bar> = vec![
        bar(0, 100.0, 12.0),
        bar(1, 101.5, 9.0),
        bar(2, 100.75, 31.0),
        bar(3, 103.0, 4.0),
        bar(4, 102.25, 17.0),
    ];
    let mut w = ImpactModelTickWindow::with_capacity(bars.len());
    for b in &bars {
        w.push(b.close, b.volume);
    }
    let from_bars = window_stats(&bars, bars.len()).expect("measurable");
    let from_ticks = w.stats().expect("measurable");
    assert_eq!(from_ticks.sigma.to_bits(), from_bars.sigma.to_bits());
    assert_eq!(from_ticks.average_volume.to_bits(), from_bars.average_volume.to_bits());
}

/// The window is BOUNDED: it holds `cap` prints and evicts the oldest, so a long replay costs
/// a constant. Proven by measurement, not by reading `len` — the retained window must be the
/// one the last `cap` prints describe.
#[test]
fn the_tick_window_is_bounded_and_keeps_the_newest_prints() {
    let mut w = ImpactModelTickWindow::with_capacity(3);
    for (px, sz) in [(10.0, 1.0), (11.0, 1.0), (12.0, 5.0), (13.0, 9.0), (14.0, 10.0)] {
        w.push(px, sz);
    }
    assert_eq!(w.len(), 3, "the window grew past its capacity");
    let tail: Vec<Bar> = vec![bar(0, 12.0, 5.0), bar(1, 13.0, 9.0), bar(2, 14.0, 10.0)];
    let want = window_stats(&tail, 3).expect("measurable");
    let got = w.stats().expect("measurable");
    assert_eq!(got.average_volume.to_bits(), want.average_volume.to_bits(), "not the newest three");
    assert_eq!(got.sigma.to_bits(), want.sigma.to_bits());
}

/// The ring wraps many times and still measures the newest `cap` prints in arrival order: the same figures, bit for
/// bit, as a fresh window fed only those prints.
#[test]
fn the_tick_window_ring_keeps_arrival_order_across_wraps() {
    let prints: Vec<(f64, f64)> = (0..100)
        .map(|i| (100.0 + f64::from(i % 13) * 0.25 + f64::from(i) * 0.01, f64::from(1 + i % 7)))
        .collect();
    for cap in [1, 3, 7, 64] {
        let mut ring = ImpactModelTickWindow::with_capacity(cap);
        for &(px, sz) in &prints {
            ring.push(px, sz);
        }
        let mut fresh = ImpactModelTickWindow::with_capacity(cap);
        for &(px, sz) in &prints[prints.len() - cap..] {
            fresh.push(px, sz);
        }
        assert_eq!(ring.len(), cap);
        let (got, want) = (ring.stats(), fresh.stats());
        assert_eq!(got.is_some(), want.is_some(), "cap {cap}");
        if let (Some(got), Some(want)) = (got, want) {
            assert_eq!(got.sigma.to_bits(), want.sigma.to_bits(), "cap {cap}");
            assert_eq!(got.average_volume.to_bits(), want.average_volume.to_bits(), "cap {cap}");
        }
    }
}

/// Warmup and degenerate tapes measure NOTHING rather than guessing — the tick twin of
/// `window_stats_honors_the_window_and_needs_three_bars`.
#[test]
fn the_tick_window_refuses_to_measure_a_window_it_cannot_support() {
    let mut w = ImpactModelTickWindow::with_capacity(8);
    assert!(w.is_empty() && w.stats().is_none(), "an empty window measures nothing");
    w.push(10.0, 1.0);
    w.push(11.0, 1.0);
    assert!(w.stats().is_none(), "two prints are one return, not enough");
    w.push(12.0, 1.0);
    assert!(w.stats().is_some(), "three prints are measurable");
    // a zero-size tape cannot price participation at all
    let mut novol = ImpactModelTickWindow::with_capacity(8);
    for px in [10.0, 11.0, 12.0] {
        novol.push(px, 0.0);
    }
    assert!(novol.stats().is_none(), "zero traded size cannot price impact");
    // ...nor can a non-positive print
    let mut bad = ImpactModelTickWindow::with_capacity(8);
    for px in [10.0, 0.0, 12.0] {
        bad.push(px, 1.0);
    }
    assert!(bad.stats().is_none(), "a zero price has no meaningful return");
    // a zero-capacity window records nothing at all rather than growing without bound
    let mut nocap = ImpactModelTickWindow::with_capacity(0);
    for px in [10.0, 11.0, 12.0] {
        nocap.push(px, 1.0);
    }
    assert!(nocap.is_empty() && nocap.stats().is_none());
}

// --- the impact model, moved with it from the simulator's impact tests (2026-11-17) -----------

/// Hand-computed against the published constants. nu = 1000 / (1.0 * 100_000) = 0.01, and at
/// the unit horizon nu == X/V, so both terms read off the same number.
///   permanent = 0.314 * 0.02 * 0.01^0.891
///   temporary = 0.142 * 0.02 * 0.01^0.600
///
/// The expectations in this module spell `libm::pow`, matching `impact_fraction`. They assert at
/// `1e-15` ABSOLUTE on quantities of order `1e-3`, i.e. ~1e-12 relative, so a last-bit
/// disagreement between `libm` and a platform `powf` would never have reddened them — this is
/// hygiene, not a fix. It buys two things: the comparison becomes exact rather than merely
/// tolerant, and no reader can copy a `.powf` out of a test in this file into production.
#[test]
fn almgren_chriss_matches_a_hand_computed_value() {
    let m = ImpactModelAlmgrenChriss::default();
    let input = ImpactInputs { qty: 1000.0, average_volume: 100_000.0, sigma: 0.02 };
    let nu: f64 = 0.01;
    let expect = 0.314 * 0.02 * libm::pow(nu * 1.0, 0.891) + 0.142 * 0.02 * libm::pow(nu, 0.600);
    assert!(
        (m.impact_fraction(&input) - expect).abs() < 1e-15,
        "got {}",
        m.impact_fraction(&input)
    );
    // Sanity on the magnitude: 1% of daily volume at 2% daily vol costs a few bp.
    assert!(expect > 1e-4 && expect < 1e-2, "{expect}");
}

/// A second hand-computed point at a NON-UNIT horizon, written in the PAPER's own variables
/// (`X/V` for permanent, `nu = X/(V*T)` for temporary) rather than in the code's algebra — so
/// it catches a permanent term that has picked up a spurious `T` factor. This is the exact
/// deviation an earlier revision carried: `gamma*sigma*T*nu^alpha`, which equals the paper
/// only at `T = 1` and inflates by `T^(1-alpha)` elsewhere.
#[test]
fn execution_time_scales_only_the_temporary_term() {
    let t: f64 = 2.0;
    let m = ImpactModelAlmgrenChriss::with_execution_time(t);
    let (qty, vol, sigma) = (4000.0f64, 100_000.0f64, 0.03f64);
    let input = ImpactInputs { qty, average_volume: vol, sigma };
    let fraction_of_volume = qty / vol; // X/V = 0.04 — the permanent term's argument
    let nu = qty / t / vol; // 0.02 — the participation RATE
    let expect =
        0.314 * sigma * libm::pow(fraction_of_volume, 0.891) + 0.142 * sigma * libm::pow(nu, 0.600);
    assert!((m.impact_fraction(&input) - expect).abs() < 1e-15);
}

/// The horizon-independence of the permanent term, stated directly: hold `qty`/`average_volume`
/// fixed, vary `exec_time`, and the ONLY thing that may move is the temporary term. Pinned by
/// reconstructing the permanent term once and subtracting it at each horizon.
#[test]
fn permanent_impact_does_not_move_with_the_horizon() {
    let (qty, vol, sigma) = (10_000.0f64, 200_000.0f64, 0.025f64);
    let permanent = AC_GAMMA * sigma * libm::pow(qty / vol, AC_ALPHA);
    let mut previous_temporary = f64::INFINITY;
    for t in [0.25f64, 1.0, 4.0, 10.0] {
        let m = ImpactModelAlmgrenChriss::with_execution_time(t);
        let total = m.impact_fraction(&ImpactInputs { qty, average_volume: vol, sigma });
        let temporary = total - permanent;
        let expect_temporary = AC_ETA * sigma * libm::pow(qty / t / vol, AC_BETA);
        assert!(
            (temporary - expect_temporary).abs() < 1e-15,
            "permanent term drifted at exec_time={t}: residual {temporary} != {expect_temporary}"
        );
        assert!(temporary < previous_temporary, "a slower horizon must cost less temporarily");
        previous_temporary = temporary;
    }
}

#[test]
fn impact_is_strictly_monotone_in_size() {
    let m = ImpactModelAlmgrenChriss::default();
    let f = |qty| m.impact_fraction(&ImpactInputs { qty, average_volume: 50_000.0, sigma: 0.02 });
    let mut previous = f(1.0);
    for qty in [10.0, 100.0, 500.0, 1_000.0, 5_000.0, 25_000.0, 100_000.0] {
        let current = f(qty);
        assert!(current > previous, "not increasing at qty={qty}: {current} <= {previous}");
        previous = current;
    }
}

/// Concavity: doubling size less than doubles the cost (both exponents are < 1). This is the
/// economically load-bearing shape — a linear model would make large orders uninvestable.
#[test]
fn impact_is_concave_in_size() {
    let m = ImpactModelAlmgrenChriss::default();
    let f = |qty| m.impact_fraction(&ImpactInputs { qty, average_volume: 50_000.0, sigma: 0.02 });
    for qty in [100.0, 1_000.0, 10_000.0] {
        assert!(f(2.0 * qty) < 2.0 * f(qty), "not concave at {qty}");
    }
}

#[test]
fn impact_scales_linearly_in_sigma_and_falls_with_liquidity() {
    let m = ImpactModelAlmgrenChriss::default();
    let a = m.impact_fraction(&ImpactInputs { qty: 500.0, average_volume: 50_000.0, sigma: 0.01 });
    let b = m.impact_fraction(&ImpactInputs { qty: 500.0, average_volume: 50_000.0, sigma: 0.02 });
    assert!((b - 2.0 * a).abs() < 1e-15, "sigma must enter linearly");
    let deep =
        m.impact_fraction(&ImpactInputs { qty: 500.0, average_volume: 500_000.0, sigma: 0.01 });
    assert!(deep < a, "a deeper book must cost less");
}

#[test]
fn degenerate_inputs_charge_nothing_rather_than_nan() {
    let m = ImpactModelAlmgrenChriss::default();
    for input in [
        ImpactInputs { qty: 0.0, average_volume: 1000.0, sigma: 0.02 },
        ImpactInputs { qty: -5.0, average_volume: 1000.0, sigma: 0.02 },
        ImpactInputs { qty: 100.0, average_volume: 0.0, sigma: 0.02 },
        ImpactInputs { qty: 100.0, average_volume: 1000.0, sigma: 0.0 },
        ImpactInputs { qty: 100.0, average_volume: 1000.0, sigma: f64::NAN },
        ImpactInputs { qty: f64::INFINITY, average_volume: 1000.0, sigma: 0.02 },
    ] {
        assert_eq!(m.impact_fraction(&input), 0.0, "{input:?}");
    }
    assert_eq!(
        ImpactModelAlmgrenChriss::with_execution_time(0.0).impact_fraction(&ImpactInputs {
            qty: 100.0,
            average_volume: 1000.0,
            sigma: 0.02
        }),
        0.0
    );
}

/// **The fit inverts THIS model**: fills priced by `ImpactModelAlmgrenChriss` at a known
/// `(gamma, eta)` plus a flat `base` (the permanent mid move from `PermanentOnly`, the fill from
/// `Both`), handed to `vike_fills::market_impact::calibrate_impact`, come back as that triple. This
/// is what stops the calibration's regressors from drifting off the engine's formula.
#[test]
fn the_calibration_recovers_the_coefficients_this_model_charged() {
    let (base, gamma, eta, exec_time) = (0.0003, 0.9, 0.05, 3.0);
    let model = ImpactModelAlmgrenChriss::with_coefficients(gamma, eta, exec_time);
    let contexts = [(0.01, 500.0), (0.03, 2_000.0), (0.02, 900.0)];
    let mut fills = Vec::new();
    for (i, qty) in [3.0, 40.0, 120.0, 700.0, 15.0, 260.0].into_iter().enumerate() {
        let (sigma, average_volume) = contexts[i % contexts.len()];
        let side = if i % 2 == 0 { 1 } else { -1 };
        let s = f64::from(side);
        let input = ImpactInputs { qty, average_volume, sigma };
        let arrival_mid = 250.0;
        fills.push(ImpactFill {
            side,
            quantity: qty,
            price: arrival_mid * (1.0 + s * (base + model.impact_fraction(&input))),
            arrival_mid,
            after_mid: arrival_mid
                * (1.0 + s * model.impact_fraction_for(&input, ImpactTerms::PermanentOnly)),
            context: ImpactModelMarketStatistics { sigma, average_volume },
        });
    }
    let fit = calibrate_impact(&fills, exec_time).expect("identifiable");
    assert_eq!(fit.fills, fills.len());
    assert!((fit.gamma - gamma).abs() <= 1e-9 * gamma, "gamma {}", fit.gamma);
    assert!((fit.eta - eta).abs() <= 1e-9 * eta, "eta {}", fit.eta);
    assert!((fit.base - base).abs() < 1e-12, "base {}", fit.base);
}

// --- the lane split: which TERMS a fill law has not already paid ---------------------------

/// `PermanentOnly` is EXACTLY the permanent term — reconstructed from the published constants
/// rather than by subtracting, so a bug that moved a factor from one term to the other cannot
/// hide behind an identity that holds by construction.
#[test]
fn permanent_only_is_exactly_the_permanent_term() {
    for t in [0.5f64, 1.0, 7.0] {
        let m = ImpactModelAlmgrenChriss::with_execution_time(t);
        let input = ImpactInputs { qty: 3_000.0, average_volume: 80_000.0, sigma: 0.018 };
        let want = AC_GAMMA * input.sigma * libm::pow(input.qty / input.average_volume, AC_ALPHA);
        let got = m.impact_fraction_for(&input, ImpactTerms::PermanentOnly);
        assert!((got - want).abs() < 1e-15, "exec_time={t}: {got} vs {want}");
    }
}

/// The double-count claim, as arithmetic: a lane that already walked a real book pays strictly
/// LESS here than one that priced its fill off a single quote — and the gap it does not pay is
/// precisely the temporary term, the thing the walk supplied.
#[test]
fn a_walked_book_is_charged_strictly_less_than_a_top_of_book_quote() {
    let m = ImpactModelAlmgrenChriss::default();
    let input = ImpactInputs { qty: 2_500.0, average_volume: 60_000.0, sigma: 0.02 };
    let both = m.impact_fraction_for(&input, ImpactTerms::Both);
    let permanent = m.impact_fraction_for(&input, ImpactTerms::PermanentOnly);
    assert!(permanent > 0.0, "the footprint a replayed book cannot show is still a real cost");
    assert!(permanent < both, "{permanent} is not strictly less than {both}");
    let nu = input.qty / input.average_volume;
    let temporary = AC_ETA * input.sigma * libm::pow(nu, AC_BETA);
    assert!((both - permanent - temporary).abs() < 1e-15, "the gap is not the temporary term");
}

/// `gamma` is the L2 lane's ONLY lever, and this is that claim as arithmetic rather than as
/// prose. Two pins, and the second is the one that matters: a `PermanentOnly` charge scales
/// LINEARLY with `gamma`, and it does not move AT ALL with `exec_time` — so an operator told
/// to answer a unit mismatch with the horizon knob would be turning a dial wired to nothing.
///
/// This is the positive twin of `permanent_impact_does_not_move_with_the_horizon` above:
/// that one proves the inertness inside the whole model, this one proves it survives the
/// `PermanentOnly` selection the L2 lane actually asks for, AND that something else works.
#[test]
fn gamma_moves_a_permanent_only_charge_and_the_horizon_does_not() {
    let input = ImpactInputs { qty: 3_000.0, average_volume: 80_000.0, sigma: 0.018 };
    let published =
        ImpactModelAlmgrenChriss::default().impact_fraction_for(&input, ImpactTerms::PermanentOnly);
    assert!(published > 0.0, "the fixture must produce a real charge");

    // The horizon knob: inert on this selection, at every horizon. Compared at `1e-15`
    // ABSOLUTE on a quantity of order `1e-4` (~1e-11 relative) rather than bit-for-bit,
    // because the code reconstructs `X/V` as `(qty / exec_time / average_volume) * exec_time`, and
    // that round trip is exact in the paper's algebra but not in binary. The tolerance is
    // still orders tighter than the thing it watches for: an `exec_time` that had leaked into
    // the permanent term would move this by a FACTOR, not by a last bit.
    for t in [0.1f64, 1.0, 1_000.0] {
        let got = ImpactModelAlmgrenChriss::with_execution_time(t)
            .impact_fraction_for(&input, ImpactTerms::PermanentOnly);
        assert!(
            (got - published).abs() < 1e-15,
            "exec_time={t} moved a PermanentOnly charge ({got} vs {published}) — the L2 \
                 lane's knob is not the horizon"
        );
    }
    // the coefficient knob: strictly linear, and it reaches this selection
    for scale in [0.02f64, 0.5, 3.0] {
        let m = ImpactModelAlmgrenChriss::with_coefficients(AC_GAMMA * scale, AC_ETA, 1.0);
        let got = m.impact_fraction_for(&input, ImpactTerms::PermanentOnly);
        assert!(
            (got - published * scale).abs() < 1e-15,
            "gamma must scale a PermanentOnly charge linearly: {got} != {published} * {scale}"
        );
    }
}

/// ...and `eta` reaches the OTHER half, leaving the permanent term where it was — so the two
/// coefficients are independent levers rather than one knob spelt twice.
#[test]
fn eta_moves_only_the_temporary_half() {
    let input = ImpactInputs { qty: 3_000.0, average_volume: 80_000.0, sigma: 0.018 };
    let base = ImpactModelAlmgrenChriss::default();
    let permanent = base.impact_fraction_for(&input, ImpactTerms::PermanentOnly);
    let m = ImpactModelAlmgrenChriss::with_coefficients(AC_GAMMA, AC_ETA * 4.0, 1.0);
    assert_eq!(
        m.impact_fraction_for(&input, ImpactTerms::PermanentOnly).to_bits(),
        permanent.to_bits(),
        "eta leaked into the permanent term"
    );
    let want_temporary = 4.0 * (base.impact_fraction_for(&input, ImpactTerms::Both) - permanent);
    let got_temporary = m.impact_fraction_for(&input, ImpactTerms::Both) - permanent;
    assert!(
        (got_temporary - want_temporary).abs() < 1e-15,
        "eta must scale the temporary term linearly: {got_temporary} != {want_temporary}"
    );
}

/// The trait's monotonicity contract binds EACH `terms` value on its own — the L2 lane must
/// not be the one place where a bigger order can cost less.
#[test]
fn each_terms_selection_is_monotone_and_concave_in_size() {
    let m = ImpactModelAlmgrenChriss::default();
    for terms in [ImpactTerms::Both, ImpactTerms::PermanentOnly] {
        let f = |qty| {
            m.impact_fraction_for(
                &ImpactInputs { qty, average_volume: 50_000.0, sigma: 0.02 },
                terms,
            )
        };
        let mut previous = f(1.0);
        for qty in [10.0, 100.0, 1_000.0, 25_000.0] {
            let current = f(qty);
            assert!(
                current > previous,
                "{terms:?} not increasing at qty={qty}: {current} <= {previous}"
            );
            assert!(f(2.0 * qty) < 2.0 * current, "{terms:?} not concave at {qty}");
            previous = current;
        }
    }
}

/// The provided method is the `Both` spelling, bit for bit — every pre-split call site keeps
/// its number.
#[test]
fn impact_fraction_is_the_both_spelling_bit_for_bit() {
    let m = ImpactModelAlmgrenChriss::default();
    for qty in [1.0f64, 750.0, 90_000.0] {
        let input = ImpactInputs { qty, average_volume: 40_000.0, sigma: 0.03 };
        assert_eq!(
            m.impact_fraction(&input).to_bits(),
            m.impact_fraction_for(&input, ImpactTerms::Both).to_bits()
        );
    }
}

/// Degenerate inputs charge nothing under EITHER selection — the `PermanentOnly` arm shares
/// the guards rather than reaching them by a second route.
#[test]
fn degenerate_inputs_charge_nothing_under_either_terms_selection() {
    let m = ImpactModelAlmgrenChriss::default();
    for input in [
        ImpactInputs { qty: 0.0, average_volume: 1000.0, sigma: 0.02 },
        ImpactInputs { qty: 100.0, average_volume: 0.0, sigma: 0.02 },
        ImpactInputs { qty: 100.0, average_volume: 1000.0, sigma: f64::NAN },
    ] {
        assert_eq!(m.impact_fraction_for(&input, ImpactTerms::PermanentOnly), 0.0, "{input:?}");
    }
}

/// The trait object shape the engine stores carries the same `Send + Sync` bound as the
/// `properties` `Arc` beside it. NOT because anything moves it across a thread today —
/// `crates/vike-backtest/src/search/optimize/evaluator.rs`'s `SearchEvaluatorStore` maps `run_backtest`
/// sequentially, and `OrderBrokerSimulator` holds `Vec<Rc<Vec<Bar>>>` so it is not `Send` at all — but so
/// that this field is never the thing that blocks a future parallel sweep. Relaxing the bound later
/// is a breaking change; keeping it costs nothing.
#[test]
fn model_is_a_send_sync_trait_object() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ImpactModel>();
    let _boxed: std::sync::Arc<dyn ImpactModel> =
        std::sync::Arc::new(ImpactModelAlmgrenChriss::default());
}

/// A context the default model charges hundreds of bp on: a 900-lot against a mean of 50.
const LOUD: ImpactModelMarketStatistics =
    ImpactModelMarketStatistics { sigma: 0.02, average_volume: 50.0 };

/// A market buy of 900 at a raw 102 on `lane`.
fn charge(lane: ImpactLane) -> ImpactCharge {
    ImpactCharge {
        lane,
        is_maker: false,
        side: 1,
        size: 900.0,
        price: 102.0,
        coin: None,
        limit: None,
    }
}

/// The law's lane answers: a bar-lane maker pays the flat fraction alone and measures nothing, a
/// quote fill (a maker's too) pays both terms, a book walk the permanent term alone; an unmeasurable
/// context charges the flat fraction and says so.
#[test]
fn fill_slippage_charges_by_the_lane() {
    let m = ImpactModelAlmgrenChriss::default();
    let flat = 0.0002;
    let input = ImpactInputs { qty: 900.0, average_volume: 50.0, sigma: 0.02 };
    let both = flat + m.impact_fraction_for(&input, ImpactTerms::Both);
    let maker = ImpactCharge { is_maker: true, ..charge(ImpactLane::Bar) };
    let unmeasured =
        || -> Option<ImpactModelMarketStatistics> { panic!("an exempt maker measured") };
    assert_eq!(fill_slippage(flat, &m, &maker, unmeasured), (flat, false));
    for lane in [ImpactLane::Bar, ImpactLane::Quote] {
        let got = fill_slippage(flat, &m, &charge(lane), || Some(LOUD));
        assert_eq!((got.0.to_bits(), got.1), (both.to_bits(), false), "{lane:?}");
    }
    let quote_maker = ImpactCharge { is_maker: true, ..charge(ImpactLane::Quote) };
    assert_eq!(fill_slippage(flat, &m, &quote_maker, || Some(LOUD)).0.to_bits(), both.to_bits());
    let walk = fill_slippage(flat, &m, &charge(ImpactLane::BookWalk), || Some(LOUD)).0;
    let permanent = flat + m.impact_fraction_for(&input, ImpactTerms::PermanentOnly);
    assert_eq!(walk.to_bits(), permanent.to_bits());
    assert_eq!(fill_slippage(flat, &m, &charge(ImpactLane::Quote), || None), (flat, true));
}

/// A series counting the settle coin compares the order's coin worth at the raw price
/// (`settle_coin_quantity`): an inverse order of 900 one-dollar contracts at 102 is 900/102 coin.
#[test]
fn fill_slippage_compares_a_coin_counted_series_in_the_coin() {
    let m = ImpactModelAlmgrenChriss::default();
    let value = ContractValue::inverse(1.0);
    let fill = ImpactCharge { coin: Some(value), ..charge(ImpactLane::Bar) };
    let coin = settle_coin_quantity(value, 900.0, 102.0);
    assert_eq!(coin.to_bits(), (900.0_f64 / 102.0).to_bits());
    let input = ImpactInputs { qty: coin, average_volume: 50.0, sigma: 0.02 };
    let want = m.impact_fraction_for(&input, ImpactTerms::Both);
    assert_eq!(fill_slippage(0.0, &m, &fill, || Some(LOUD)).0.to_bits(), want.to_bits());
}

/// **The limit holds**: a buy limit at 103 filled at a raw 102 (the tick lane's ask, an L2 walk)
/// lands at or under 103 however large the estimate, a sell limit mirrors it, and the flat fraction
/// is never refunded. A fill the estimate leaves inside its limit, and one no limit bounds, pay the
/// sum, bit for bit.
#[test]
fn fill_slippage_never_carries_a_limit_fill_past_its_limit() {
    let m = ImpactModelAlmgrenChriss::default();
    for lane in [ImpactLane::Quote, ImpactLane::BookWalk] {
        let free =
            adverse_fill_price(102.0, 1, fill_slippage(0.0, &m, &charge(lane), || Some(LOUD)).0);
        assert!(free > 103.0, "{lane:?}: the fixture must reach past 103, got {free}");
        let buy = ImpactCharge { is_maker: true, limit: Some(103.0), ..charge(lane) };
        let held = fill_slippage(0.0, &m, &buy, || Some(LOUD)).0;
        let px = adverse_fill_price(102.0, 1, held);
        assert_eq!(px.to_bits(), 103.0_f64.to_bits(), "{lane:?}: a buy limit 103 fills AT it");
        assert!(held > 0.0, "{lane:?}");
        println!("{lane:?}: a market buy of 900 at {free}, a buy limit 103 at {px}");
        let sell = ImpactCharge { side: -1, limit: Some(101.0), ..buy };
        let held = fill_slippage(0.0, &m, &sell, || Some(LOUD)).0;
        let px = adverse_fill_price(102.0, -1, held);
        assert!(px >= 101.0 && held > 0.0, "{lane:?}: a sell limit 101 filled at {px}");
    }
    // the flat fraction alone already past the limit: it stays, impact adds nothing
    let tight = ImpactCharge { limit: Some(102.05), ..charge(ImpactLane::Quote) };
    assert_eq!(fill_slippage(0.001, &m, &tight, || Some(LOUD)).0.to_bits(), 0.001_f64.to_bits());
    // room enough under the limit, and no limit: the sum itself
    let quiet = ImpactModelMarketStatistics { sigma: 0.0001, average_volume: 1e9 };
    let roomy = ImpactCharge { limit: Some(103.0), ..charge(ImpactLane::Quote) };
    let sum = fill_slippage(0.0002, &m, &charge(ImpactLane::Quote), || Some(quiet)).0;
    assert!(sum > 0.0002 && adverse_fill_price(102.0, 1, sum) < 103.0);
    assert_eq!(fill_slippage(0.0002, &m, &roomy, || Some(quiet)).0.to_bits(), sum.to_bits());
}

/// The limit hold as first written: the fraction stepped down one ulp at a time until its price does not pass
/// the limit. The oracle `held_at_limit`'s halving must match to the bit.
fn held_by_steps(flat: f64, total: f64, fill: &ImpactCharge) -> f64 {
    let Some(limit) = fill.limit else { return total };
    let side = f64::from(fill.side);
    let past = |slip: f64| side * (adverse_fill_price(fill.price, fill.side, slip) - limit) > 0.0;
    if fill.price <= 0.0 || !past(total) {
        return total;
    }
    if past(flat) {
        return flat;
    }
    let mut held = (side * (limit / fill.price - 1.0)).max(flat).min(total);
    while held > flat && past(held) {
        held = held.next_down();
    }
    held
}

/// A one-tick gap at a large price (a BTC buy at 95000.4 with its limit at 95000.5, where stepping took
/// 524,288 steps, and the sell beside it), a gap of zero, a future's tick, a stock's cent and the fixture's
/// 102/103: the halving lands on the very fraction the stepping found, and its price never passes the
/// limit unless the flat fraction alone already did.
#[test]
fn the_limit_hold_halves_to_the_stepped_fraction_at_any_gap() {
    let at = |side, price, limit| ImpactCharge {
        side,
        price,
        limit: Some(limit),
        ..charge(ImpactLane::Quote)
    };
    let cases = [
        (0.0, 0.01, at(1, 95_000.4, 95_000.5)),
        (0.0002, 0.01, at(1, 95_000.4, 95_000.5)),
        (0.0, 0.01, at(-1, 95_000.5, 95_000.4)),
        (0.0, 0.01, at(1, 95_000.4, 95_000.4)), // no gap: nothing above the flat fraction fits
        (0.0002, 0.01, at(1, 95_000.4, 95_000.4)), // the flat fraction alone passes: it stays
        (0.0, 0.01, at(-1, 95_000.4, 95_000.4)),
        (0.0, 0.01, at(1, 5_000.25, 5_000.5)),
        (0.0, 0.01, at(1, 187.43, 187.44)),
        (0.0, 0.05, at(1, 102.0, 103.0)),
        (0.0, 0.05, at(-1, 102.0, 101.0)),
    ];
    for (flat, total, fill) in cases {
        let held = held_at_limit(flat, total, &fill);
        let stepped = held_by_steps(flat, total, &fill);
        assert_eq!(
            held.to_bits(),
            stepped.to_bits(),
            "{fill:?} flat {flat}: {held} against {stepped}"
        );
        let (limit, side) = (fill.limit.expect("a limit"), f64::from(fill.side));
        let px = adverse_fill_price(fill.price, fill.side, held);
        assert!(side * (px - limit) <= 0.0 || held == flat, "{fill:?}: filled at {px}");
    }
    let no_gap = held_at_limit(0.0, 0.01, &at(1, 95_000.4, 95_000.4));
    assert_eq!(no_gap.to_bits(), 0.0_f64.to_bits(), "no gap: no impact");
}
