//! `vike_risk::basis` as a black box: the exemption, the network rule, the latch's curve price, and the skip episodes
//! with their hold-down. Each rule table is exhaustive over its inputs and written out row by row, so a row states the
//! answer instead of re-deriving it.

use vike_model::AccountTier;
use vike_risk::basis::{
    CurvePrice, PriceBasis, PriceOnlySkip, RECOVERY_SWEEPS, RiskPass, SkipEpisodes, curve_price,
    exempt, network_differs,
};

/// The risk clock's interval in these tests, and the hold-down it makes.
const TICK: i64 = 30_000;
const HOLD: i64 = TICK * RECOVERY_SWEEPS;

/// `exempt`: only an engine of a venue outside the price-only set, on a closed bar or stopped.
#[test]
fn exempt_is_a_mounted_venues_engine_on_a_bar_or_stopped() {
    let rows = [
        // (price-only venue, pass, retired, exempt)
        (false, RiskPass::Bar, false, true),
        (false, RiskPass::Bar, true, true),
        (false, RiskPass::Clock, false, false),
        (false, RiskPass::Clock, true, true),
        (true, RiskPass::Bar, false, false),
        (true, RiskPass::Bar, true, false),
        (true, RiskPass::Clock, false, false),
        (true, RiskPass::Clock, true, false),
    ];
    for (price_only, pass, retired, want) in rows {
        assert_eq!(exempt(price_only, pass, retired), want, "{price_only} {pass:?} {retired}");
    }
}

/// `network_differs`: a real tier against a feed that names another tier; paper never, no feed never.
#[test]
fn network_differs_is_a_real_tier_on_another_feed() {
    use AccountTier::{Demo, Live, Paper};
    let rows = [
        // (tier, feed, differs)
        (Paper, None, false),
        (Paper, Some(Paper), false),
        (Paper, Some(Demo), false),
        (Paper, Some(Live), false),
        (Demo, None, false),
        (Demo, Some(Paper), true),
        (Demo, Some(Demo), false),
        (Demo, Some(Live), true),
        (Live, None, false),
        (Live, Some(Paper), true),
        (Live, Some(Demo), true),
        (Live, Some(Live), false),
    ];
    for (tier, feed, want) in rows {
        assert_eq!(network_differs(tier, feed), want, "{tier:?} on {feed:?}");
    }
}

/// `curve_price`: a mounted engine on a bar is live, a stale or stopped one at its last known price, a bounded one
/// bounded, one on another network out.
#[test]
fn curve_price_maps_every_basis() {
    let rows = [
        // (basis, retired, price)
        (PriceBasis::Mounted, false, CurvePrice::Live),
        (PriceBasis::Mounted, true, CurvePrice::LastKnown),
        (PriceBasis::Bounded, false, CurvePrice::Bounded),
        (PriceBasis::Bounded, true, CurvePrice::Bounded),
        (PriceBasis::Skip(PriceOnlySkip::Stale), false, CurvePrice::LastKnown),
        (PriceBasis::Skip(PriceOnlySkip::Stale), true, CurvePrice::LastKnown),
        (PriceBasis::Skip(PriceOnlySkip::Network), false, CurvePrice::Unpriced),
        (PriceBasis::Skip(PriceOnlySkip::Network), true, CurvePrice::Unpriced),
    ];
    for (basis, retired, want) in rows {
        assert_eq!(curve_price(basis, retired), want, "{basis:?} retired={retired}");
    }
}

/// One engine's observation at `now` on its own network, running.
fn sweep(e: &mut SkipEpisodes, stale: bool, now: i64) -> (PriceBasis, bool) {
    e.observe(0, false, false, stale, now, TICK)
}

/// The reason precedes the staleness: the network first, then a stale mark, then fresh.
#[test]
fn observe_names_the_network_before_the_staleness() {
    let rows = [
        // (off network, stale, basis, said)
        (false, false, PriceBasis::Bounded, false),
        (false, true, PriceBasis::Skip(PriceOnlySkip::Stale), true),
        (true, false, PriceBasis::Skip(PriceOnlySkip::Network), true),
        (true, true, PriceBasis::Skip(PriceOnlySkip::Network), true),
    ];
    for (off_network, stale, basis, said) in rows {
        let mut e = SkipEpisodes::new();
        assert_eq!(e.observe(3, false, off_network, stale, 0, TICK), (basis, said));
        assert_eq!(e.skipped(3), if said { Some(basis_reason(basis)) } else { None });
        assert_eq!(e.recovering(3), None);
    }
}

fn basis_reason(basis: PriceBasis) -> PriceOnlySkip {
    match basis {
        PriceBasis::Skip(reason) => reason,
        other => panic!("not a skip: {other:?}"),
    }
}

/// A stopped engine on its own network is `Mounted`, said nothing, and its episode is forgotten; a stopped one on
/// another network stays out.
#[test]
fn a_stopped_engine_is_mounted_unless_it_is_off_its_network() {
    let mut e = SkipEpisodes::new();
    assert_eq!(e.observe(1, true, false, true, 0, TICK), (PriceBasis::Mounted, false));
    assert_eq!(e.skipped(1), None, "nothing to forget, nothing made");

    assert!(e.observe(1, false, false, true, 0, TICK).1, "skipped while it ran");
    assert_eq!(e.observe(1, false, false, false, TICK, TICK).0, PriceBasis::Bounded);
    assert_eq!(e.recovering(1), Some(TICK), "PREMISE: recovering");
    assert_eq!(e.observe(1, true, false, false, 2 * TICK, TICK), (PriceBasis::Mounted, false));
    assert_eq!((e.skipped(1), e.recovering(1)), (None, None), "the stop forgets the episode");

    assert_eq!(
        e.observe(1, true, true, false, 3 * TICK, TICK),
        (PriceBasis::Skip(PriceOnlySkip::Network), true),
        "a stopped engine off its network stays out"
    );
}

/// A skip is said ONCE per episode, and again when its reason changes.
#[test]
fn a_skip_is_said_once_and_again_when_the_reason_changes() {
    let mut e = SkipEpisodes::new();
    assert_eq!(sweep(&mut e, true, 0), (PriceBasis::Skip(PriceOnlySkip::Stale), true));
    assert_eq!(sweep(&mut e, true, TICK), (PriceBasis::Skip(PriceOnlySkip::Stale), false));
    assert_eq!(
        e.observe(0, false, true, true, 2 * TICK, TICK),
        (PriceBasis::Skip(PriceOnlySkip::Network), true),
        "a new reason is said"
    );
    assert_eq!(e.skipped(0), Some(PriceOnlySkip::Network));
}

/// A feed that flips at the bound is ONE episode: it ends only after `RECOVERY_SWEEPS` fresh intervals, a stale sweep
/// starts the hold-down over, and only the SAYING waits (a fresh engine is `Bounded` at once).
#[test]
fn an_episode_ends_only_after_the_hold_down() {
    let mut e = SkipEpisodes::new();
    assert!(sweep(&mut e, true, 0).1);
    assert_eq!(sweep(&mut e, false, TICK), (PriceBasis::Bounded, false), "priced at once");
    assert_eq!(e.recovering(0), Some(TICK));
    assert_eq!(sweep(&mut e, true, 2 * TICK), (PriceBasis::Skip(PriceOnlySkip::Stale), false));
    assert_eq!(e.recovering(0), None, "stale again: the hold-down starts over");

    let fresh_from = 3 * TICK;
    for k in 0..RECOVERY_SWEEPS {
        assert_eq!(sweep(&mut e, false, fresh_from + k * TICK), (PriceBasis::Bounded, false));
        assert_eq!(e.skipped(0), Some(PriceOnlySkip::Stale), "sweep {k}: still the one episode");
        assert_eq!(e.recovering(0), Some(fresh_from));
    }
    assert_eq!(sweep(&mut e, false, fresh_from + HOLD), (PriceBasis::Bounded, false));
    assert_eq!((e.skipped(0), e.recovering(0)), (None, None), "the hold-down is over");
    assert!(sweep(&mut e, true, fresh_from + HOLD + TICK).1, "a NEW outage is said");
}

/// The hold-down is judged on both sides: a quiet spell with no sweep between a fresh observation and a stale one
/// counts by the time that passed, so the stale one opens a new episode and is said.
#[test]
fn a_quiet_spell_counts_by_the_time_that_passed() {
    let mut e = SkipEpisodes::new();
    assert!(sweep(&mut e, true, 0).1);
    assert_eq!(sweep(&mut e, false, TICK).0, PriceBasis::Bounded);
    assert_eq!(
        sweep(&mut e, true, TICK + HOLD),
        (PriceBasis::Skip(PriceOnlySkip::Stale), true),
        "the episode ended in the quiet: this is a new one"
    );
    assert_eq!(e.recovering(0), None);
}

/// With no clock interval the hold-down is zero: the first fresh sweep ends the episode.
#[test]
fn no_interval_means_no_hold_down() {
    let mut e = SkipEpisodes::new();
    assert!(e.observe(0, false, false, true, 0, 0).1);
    assert_eq!(e.observe(0, false, false, false, 5, 0), (PriceBasis::Bounded, false));
    assert_eq!((e.skipped(0), e.recovering(0)), (None, None));
}

/// Engines keep episodes of their own.
#[test]
fn engines_are_independent() {
    let mut e = SkipEpisodes::new();
    assert!(e.observe(0, false, false, true, 0, TICK).1);
    assert!(e.observe(2, false, true, false, 0, TICK).1);
    assert_eq!(e.observe(1, false, false, false, 0, TICK), (PriceBasis::Bounded, false));
    assert_eq!(e.skipped(0), Some(PriceOnlySkip::Stale));
    assert_eq!(e.skipped(1), None);
    assert_eq!(e.skipped(2), Some(PriceOnlySkip::Network));
    assert_eq!(e.observe(0, false, false, false, TICK, TICK).0, PriceBasis::Bounded);
    assert_eq!((e.recovering(0), e.recovering(2)), (Some(TICK), None));
}
