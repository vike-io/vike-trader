//! `vike_risk::drawdown` as a black box: the membership rules (exhaustive over their booleans), the curve's terms and
//! their fold order, and the latch's judgement, wallet waits, adoptions and peak moves, keyed by `Symbol` and read back
//! through `DrawdownLatch::groups`.

use vike_marketdata::Symbol;
use vike_math::summation::compensated_sum;
use vike_math::time_series::drawdown_fraction;
use vike_risk::drawdown::{
    ADOPT_WAIT_MS, DrawdownLatch, DrawdownTerms, GroupView, LatchEvent, Member, PeakMove,
    WalletFacts, adoptable_wallet, armed, group_has_real, in_curve, makes_real, nothing_to_judge,
    peak_on_join, seed_counts, terms,
};

fn usd() -> Symbol {
    Symbol::default()
}

fn eur() -> Symbol {
    Symbol::new("EUR")
}

fn gbp() -> Symbol {
    Symbol::new("GBP")
}

/// A running demo or live engine, priced, on its own network.
fn real(currency: Symbol, seed: f64, pnl: f64) -> Member {
    Member {
        currency,
        seed,
        pnl,
        priced: true,
        stated_paper: false,
        off_network: false,
        placeholder: false,
    }
}

/// A running engine that states `paper`.
fn paper(currency: Symbol, seed: f64, pnl: f64) -> Member {
    Member { stated_paper: true, ..real(currency, seed, pnl) }
}

/// A placeholder: an account that did not start.
fn placeholder(currency: Symbol) -> Member {
    Member { placeholder: true, ..real(currency, 0.0, 0.0) }
}

/// One engine's wallet row: demo or live, running, its balance folded from fills.
fn wallet(currency: Symbol, seed: f64) -> WalletFacts {
    WalletFacts {
        currency,
        seed,
        wallet: seed,
        authoritative: false,
        seed_paper: false,
        retired: false,
    }
}

/// One judgement at `now`, active, threshold 20%: the events it answered.
fn judge(
    latch: &mut DrawdownLatch,
    members: &[Member],
    wallets: &[WalletFacts],
    now: i64,
) -> Vec<LatchEvent> {
    let mut events = Vec::new();
    latch.judge(usd(), members, wallets, true, 0.2, now, &mut events);
    events
}

fn groups(latch: &DrawdownLatch) -> Vec<GroupView> {
    let mut out = Vec::new();
    latch.groups(&mut out);
    out
}

#[test]
fn armed_only_by_a_positive_threshold() {
    let rows = [
        (0.0, false),
        (-0.1, false),
        (f64::NAN, false),
        (f64::NEG_INFINITY, false),
        (1e-9, true),
        (0.2, true),
        (f64::INFINITY, true),
    ];
    for (threshold, want) in rows {
        assert_eq!(armed(threshold), want, "{threshold}");
    }
}

#[test]
fn nothing_to_judge_needs_no_engine_and_no_held_book_on_its_network() {
    let rows =
        [(false, false, false), (false, true, false), (true, false, false), (true, true, true)];
    for (all_placeholders, every_held_off_network, want) in rows {
        assert_eq!(nothing_to_judge(all_placeholders, every_held_off_network), want);
    }
}

#[test]
fn a_wallet_is_adopted_only_in_another_currency_from_the_venue_and_positive() {
    let rows = [
        // (currency, authoritative, wallet, adopted)
        (eur(), true, 50_000.0, Some(50_000.0)),
        (usd(), true, 50_000.0, None),
        (eur(), false, 50_000.0, None),
        (eur(), true, 0.0, None),
        (eur(), true, -1.0, None),
        (eur(), true, f64::NAN, None),
        (eur(), true, f64::INFINITY, None),
    ];
    for (currency, authoritative, w, want) in rows {
        assert_eq!(
            adoptable_wallet(currency, authoritative, w),
            want,
            "{currency} {authoritative} {w}"
        );
    }
}

#[test]
fn only_a_running_unpaper_member_on_its_network_makes_its_group_real() {
    for stated_paper in [false, true] {
        for off_network in [false, true] {
            for placeholder in [false, true] {
                let m = Member { stated_paper, off_network, placeholder, ..real(usd(), 1.0, 0.0) };
                let want = !stated_paper && !off_network && !placeholder;
                assert_eq!(makes_real(&m), want, "{stated_paper} {off_network} {placeholder}");
            }
        }
    }
}

#[test]
fn a_paper_seed_counts_only_in_a_paper_group() {
    let rows =
        [(false, false, true), (false, true, true), (true, false, true), (true, true, false)];
    for (stated_paper, group_real, want) in rows {
        assert_eq!(seed_counts(stated_paper, group_real), want, "{stated_paper} {group_real}");
    }
}

#[test]
fn in_curve_is_no_placeholder_priced_and_a_counting_seed() {
    let rows = [
        // (placeholder, priced, stated paper, group real, in curve)
        (false, false, false, false, false),
        (false, false, false, true, false),
        (false, false, true, false, false),
        (false, false, true, true, false),
        (false, true, false, false, true),
        (false, true, false, true, true),
        (false, true, true, false, true),
        (false, true, true, true, false),
        (true, false, false, false, false),
        (true, false, false, true, false),
        (true, false, true, false, false),
        (true, false, true, true, false),
        (true, true, false, false, false),
        (true, true, false, true, false),
        (true, true, true, false, false),
        (true, true, true, true, false),
    ];
    for (placeholder, priced, stated_paper, group_real, want) in rows {
        let m = Member { placeholder, priced, stated_paper, ..real(usd(), 1.0, 0.0) };
        assert_eq!(
            in_curve(&m, group_real),
            want,
            "{placeholder} {priced} {stated_paper} {group_real}"
        );
    }
}

#[test]
fn a_group_is_real_by_its_own_members_only() {
    let members = [
        paper(usd(), 100_000.0, 0.0),
        Member { off_network: true, ..real(eur(), 1_000.0, 0.0) },
        placeholder(gbp()),
        real(Symbol::new("JPY"), 1_000.0, 0.0),
    ];
    assert!(!group_has_real(&members, usd()), "paper alone");
    assert!(!group_has_real(&members, eur()), "off its network");
    assert!(!group_has_real(&members, gbp()), "a placeholder");
    assert!(group_has_real(&members, Symbol::new("JPY")));
    assert!(!group_has_real(&[], usd()));
}

#[test]
fn a_join_forgets_shifts_or_keeps_the_peak() {
    let rows = [
        // (new real, group real, move)
        (true, false, PeakMove::Forget),
        (true, true, PeakMove::Shift),
        (false, false, PeakMove::Shift),
        (false, true, PeakMove::Keep),
    ];
    for (new_real, group_real, want) in rows {
        assert_eq!(peak_on_join(new_real, group_real), want, "{new_real} {group_real}");
    }
}

/// One group: the seeds and the PnLs, `compensated_sum` in slice order, and no foreign list allocated.
#[test]
fn one_group_folds_its_members_in_slice_order() {
    let members = [real(usd(), 0.1, 1e16), real(usd(), 0.2, 1.0), real(usd(), 0.3, -1e16)];
    let t = terms(usd(), &members);
    assert_eq!(t.base.to_bits(), compensated_sum([0.1, 0.2, 0.3]).to_bits());
    assert_eq!(t.pnl.to_bits(), compensated_sum([1e16, 1.0, -1e16]).to_bits());
    assert!(t.foreign.is_empty());
    assert_eq!(t.foreign.capacity(), 0, "never allocated on a node of one currency");
}

/// A real group is judged on its real members; a paper group on its paper.
#[test]
fn a_paper_member_is_out_of_a_real_group_only() {
    let mixed = [paper(usd(), 100_000.0, -500.0), real(usd(), 1_000.0, -100.0)];
    assert_eq!(terms(usd(), &mixed), DrawdownTerms { base: 1_000.0, pnl: -100.0, foreign: vec![] });
    let paper_node = [paper(usd(), 100_000.0, -500.0), paper(usd(), 100_000.0, 0.0)];
    assert_eq!(
        (terms(usd(), &paper_node).base, terms(usd(), &paper_node).pnl),
        (200_000.0, -500.0)
    );
}

/// A placeholder opens no group and adds nothing; an unpriced member is out, its seed and its PnL together.
#[test]
fn a_placeholder_and_an_unpriced_member_are_out() {
    let members = [
        real(usd(), 1_000.0, -10.0),
        placeholder(eur()),
        Member { priced: false, ..real(usd(), 5_000.0, -4_000.0) },
    ];
    assert_eq!(
        terms(usd(), &members),
        DrawdownTerms { base: 1_000.0, pnl: -10.0, foreign: vec![] }
    );
}

/// Every other group in the order a member of it first appears, held books (after the engines) included.
#[test]
fn foreign_groups_come_in_first_seen_order() {
    let members = [
        real(usd(), 1_000.0, 0.0),
        real(gbp(), 2_000.0, -20.0),
        real(eur(), 3_000.0, -30.0),
        real(gbp(), 4_000.0, -40.0),
        real(Symbol::new("JPY"), 5_000.0, -50.0), // a held book, after the engines
    ];
    let t = terms(usd(), &members);
    assert_eq!((t.base, t.pnl), (1_000.0, 0.0));
    assert_eq!(
        t.foreign,
        vec![
            (gbp(), 6_000.0, -60.0),
            (eur(), 3_000.0, -30.0),
            (Symbol::new("JPY"), 5_000.0, -50.0),
        ]
    );
}

/// `first`'s group is the first slot even when its own member is a placeholder: it is unkeyed.
#[test]
fn the_first_group_is_firsts_even_with_no_member() {
    let members = [placeholder(eur()), real(usd(), 1_000.0, -5.0)];
    let t = terms(eur(), &members);
    assert_eq!((t.base, t.pnl), (0.0, 0.0));
    assert_eq!(t.foreign, vec![(usd(), 1_000.0, -5.0)]);
}

#[test]
fn a_new_latch_holds_nothing() {
    let latch = DrawdownLatch::new();
    assert!(!latch.publishes);
    assert!(!latch.has_state());
    assert_eq!(
        groups(&latch),
        vec![GroupView {
            currency: None,
            peak: None,
            curve: 0.0,
            base: 0.0,
            disarmed_noted: false
        }]
    );
    assert!(!latch.adopted(0));
    assert_eq!(latch.wait_of(0), None);
}

/// The first judgement seeds the peak at `max(base, curve)`: a restart resumes underwater without forgiving a loss.
#[test]
fn the_peak_is_seeded_at_the_larger_of_base_and_curve() {
    for (pnl, peak) in [(200.0, 1_200.0), (-150.0, 1_000.0)] {
        let mut latch = DrawdownLatch::new();
        assert!(judge(&mut latch, &[real(usd(), 1_000.0, pnl)], &[], 0).is_empty());
        assert!(latch.publishes);
        assert!(latch.has_state());
        assert_eq!(
            groups(&latch),
            vec![GroupView {
                currency: None,
                peak: Some(peak),
                curve: 1_000.0 + pnl,
                base: 1_000.0,
                disarmed_noted: false,
            }]
        );
    }
}

/// A drop past the threshold trips, at it does not, a fresh high moves the peak, and an inactive node trips nothing.
#[test]
fn a_drop_past_the_threshold_trips_once_active() {
    let mut latch = DrawdownLatch::new();
    judge(&mut latch, &[real(usd(), 1_000.0, 0.0)], &[], 0);
    assert!(
        judge(&mut latch, &[real(usd(), 1_000.0, -200.0)], &[], 1).is_empty(),
        "20% is not past 20%"
    );
    assert_eq!(
        judge(&mut latch, &[real(usd(), 1_000.0, -250.0)], &[], 2),
        vec![LatchEvent::Tripped {
            group: None,
            peak: 1_000.0,
            curve: 750.0,
            base: 1_000.0,
            pnl: -250.0,
            drawdown: drawdown_fraction(1_000.0, 750.0).expect("a positive peak"),
        }]
    );
    let mut events = Vec::new();
    latch.judge(usd(), &[real(usd(), 1_000.0, -500.0)], &[], false, 0.2, 3, &mut events);
    assert!(events.is_empty(), "not active: nothing trips");
    assert!(judge(&mut latch, &[real(usd(), 1_000.0, 100.0)], &[], 4).is_empty());
    assert_eq!(groups(&latch)[0].peak, Some(1_100.0), "a fresh high");
}

/// A non-positive peak can express no fraction: DISARMED once per group, and only while active.
#[test]
fn a_non_positive_base_is_disarmed_once() {
    let mut latch = DrawdownLatch::new();
    let mut events = Vec::new();
    latch.judge(usd(), &[real(usd(), 0.0, 0.0)], &[], false, 0.2, 0, &mut events);
    assert!(events.is_empty(), "not active: not said");
    assert_eq!(
        judge(&mut latch, &[real(usd(), 0.0, 0.0)], &[], 1),
        vec![LatchEvent::Disarmed { group: None, base: 0.0 }]
    );
    assert!(judge(&mut latch, &[real(usd(), 0.0, 0.0)], &[], 2).is_empty(), "said once");
    assert!(groups(&latch)[0].disarmed_noted);
}

/// Every group is judged on its own: a node of several names the group in each event, in group order.
#[test]
fn every_group_is_judged_alone_and_named_on_a_mixed_node() {
    let mut latch = DrawdownLatch::new();
    let start = [real(usd(), 1_000.0, 0.0), real(eur(), 1_000.0, 0.0)];
    assert!(judge(&mut latch, &start, &[], 0).is_empty());
    let both_down = [real(usd(), 1_000.0, -300.0), real(eur(), 1_000.0, -400.0)];
    let events = judge(&mut latch, &both_down, &[], 1);
    let named: Vec<_> = events
        .iter()
        .map(|e| match e {
            LatchEvent::Tripped { group, curve, .. } => (*group, *curve),
            other => panic!("not a trip: {other:?}"),
        })
        .collect();
    assert_eq!(named, vec![(Some(usd()), 700.0), (Some(eur()), 600.0)]);
    let g = groups(&latch);
    assert_eq!(g.iter().map(|g| g.currency).collect::<Vec<_>>(), vec![None, Some(eur())]);
    assert_eq!((g[1].base, g[1].curve, g[1].peak), (1_000.0, 600.0, Some(1_000.0)));
}

/// ⚠ A non-dollar group is not judged while a demo or live engine of it waits for its wallet, for at most
/// `ADOPT_WAIT_MS`; the start and the end of the wait are said once each, and its base and curve are still stored.
#[test]
fn a_non_dollar_group_waits_for_its_wallet_at_most_the_bound() {
    let mut latch = DrawdownLatch::new();
    let members = [real(usd(), 1_000.0, 0.0), real(eur(), 1_000.0, -250.0)];
    let wallets = [wallet(usd(), 1_000.0), wallet(eur(), 1_000.0)];
    assert_eq!(
        judge(&mut latch, &members, &wallets, 0),
        vec![LatchEvent::WalletWaits { group: eur(), engine: 1 }],
        "the dollar group never waits"
    );
    let g = groups(&latch);
    assert_eq!((g[1].base, g[1].curve, g[1].peak), (1_000.0, 750.0, None), "stored, not judged");
    assert_eq!(latch.wait_of(1), Some((0, false)));
    assert_eq!(latch.wait_of(0), None);

    assert!(judge(&mut latch, &members, &wallets, ADOPT_WAIT_MS - 1).is_empty(), "still waiting");
    assert_eq!(
        judge(&mut latch, &members, &wallets, ADOPT_WAIT_MS),
        vec![
            LatchEvent::WalletWaitOver { group: eur(), engine: 1 },
            LatchEvent::Tripped {
                group: Some(eur()),
                peak: 1_000.0,
                curve: 750.0,
                base: 1_000.0,
                pnl: -250.0,
                drawdown: drawdown_fraction(1_000.0, 750.0).expect("a positive peak"),
            },
        ],
        "judged on its seed from now on"
    );
    assert_eq!(latch.wait_of(1), Some((0, true)));
    assert_eq!(
        judge(&mut latch, &members, &wallets, 2 * ADOPT_WAIT_MS),
        vec![LatchEvent::Tripped {
            group: Some(eur()),
            peak: 1_000.0,
            curve: 750.0,
            base: 1_000.0,
            pnl: -250.0,
            drawdown: drawdown_fraction(1_000.0, 750.0).expect("a positive peak"),
        }],
        "the end of the wait is said once"
    );
}

/// A paper engine, a stopped one and an adopted one never wait.
#[test]
fn a_paper_a_stopped_or_an_adopted_engine_never_waits() {
    let members = [real(usd(), 1_000.0, 0.0), real(eur(), 1_000.0, 0.0)];
    for (name, row) in [
        ("paper", WalletFacts { seed_paper: true, ..wallet(eur(), 1_000.0) }),
        ("stopped", WalletFacts { retired: true, ..wallet(eur(), 1_000.0) }),
    ] {
        let mut latch = DrawdownLatch::new();
        assert!(
            judge(&mut latch, &members, &[wallet(usd(), 1_000.0), row], 0).is_empty(),
            "{name}"
        );
        assert_eq!(groups(&latch)[1].peak, Some(1_000.0), "{name}: judged at once");
        assert_eq!(latch.wait_of(1), None, "{name}");
    }
    let mut latch = DrawdownLatch::new();
    let adopted = WalletFacts { wallet: 50_000.0, authoritative: true, ..wallet(eur(), 1_000.0) };
    let wallets = [wallet(usd(), 1_000.0), adopted];
    let mut out = Vec::new();
    latch.adopt(usd(), &wallets, &mut out);
    assert_eq!(out, vec![(1, 50_000.0)]);
    let members = [real(usd(), 1_000.0, 0.0), real(eur(), 50_000.0, 0.0)];
    assert!(judge(&mut latch, &members, &wallets, 0).is_empty(), "adopted: no wait");
    assert_eq!(groups(&latch)[1].peak, Some(50_000.0), "judged now, on the wallet");
}

/// The wallets adopted: a NON-dollar engine's positive wallet from the venue, once, never a stopped one's; its group's
/// peak moves by `wallet − seed`.
#[test]
fn a_wallet_is_adopted_once_and_moves_its_groups_peak() {
    let mut latch = DrawdownLatch::new();
    // The EUR group has a peak to move: it was judged on its seed first (a paper row waits for nothing).
    let members = [real(usd(), 1_000.0, 0.0), real(eur(), 1_000.0, 300.0)];
    let no_wait =
        [wallet(usd(), 1_000.0), WalletFacts { seed_paper: true, ..wallet(eur(), 1_000.0) }];
    judge(&mut latch, &members, &no_wait, 0);
    assert_eq!(groups(&latch)[1].peak, Some(1_300.0), "PREMISE: on the seed, 300 up");

    let wallets = [
        WalletFacts { wallet: 53_647.0, authoritative: true, ..wallet(usd(), 1_000.0) },
        WalletFacts { wallet: 50_000.0, authoritative: true, ..wallet(eur(), 1_000.0) },
        WalletFacts { wallet: 9_000.0, ..wallet(gbp(), 1_000.0) },
        WalletFacts {
            wallet: 7_000.0,
            authoritative: true,
            retired: true,
            ..wallet(eur(), 1_000.0)
        },
        WalletFacts { wallet: f64::NAN, authoritative: true, ..wallet(eur(), 1_000.0) },
    ];
    let mut out = vec![(9, 9.0)];
    latch.adopt(usd(), &wallets, &mut out);
    assert_eq!(out, vec![(1, 50_000.0)], "cleared first, then the one adoption");
    assert_eq!(groups(&latch)[1].peak, Some(50_300.0), "1300 + (50000 - 1000)");
    assert_eq!(groups(&latch)[0].peak, Some(1_000.0), "the dollar group is untouched");
    assert_eq!(
        (0..5).map(|i| latch.adopted(i)).collect::<Vec<_>>(),
        [false, true, false, false, false]
    );

    latch.adopt(usd(), &wallets, &mut out);
    assert!(out.is_empty(), "once per engine: a later deposit moves nothing");
    assert_eq!(groups(&latch)[1].peak, Some(50_300.0));
}

/// A node of dollar engines adopts nothing, and an adoption before any judgement moves no peak.
#[test]
fn an_adoption_before_a_judgement_moves_no_peak() {
    let mut latch = DrawdownLatch::new();
    let mut out = Vec::new();
    latch.adopt(
        usd(),
        &[WalletFacts { wallet: 53_647.0, authoritative: true, ..wallet(usd(), 1.0) }],
        &mut out,
    );
    assert!(out.is_empty());
    assert!(!latch.has_state(), "a node of dollar engines makes no state");
    let eur_wallet =
        WalletFacts { wallet: 50_000.0, authoritative: true, ..wallet(eur(), 1_000.0) };
    latch.adopt(usd(), &[wallet(usd(), 1.0), eur_wallet], &mut out);
    assert_eq!(out, vec![(1, 50_000.0)]);
    assert!(latch.has_state());
    assert!(!latch.publishes);
    assert_eq!(groups(&latch).iter().map(|g| g.peak).collect::<Vec<_>>(), vec![None]);
}

/// `shift_peak` moves only a peak that exists and never changes `publishes`; `forget_peak` drops it and the next
/// judgement takes it again.
#[test]
fn a_peak_shifts_and_is_forgotten() {
    let mut latch = DrawdownLatch::new();
    latch.shift_peak(usd(), usd(), 500.0);
    latch.forget_peak(usd(), usd());
    assert_eq!(groups(&latch)[0].peak, None, "no state: nothing to move");

    let members = [real(usd(), 1_000.0, 0.0), real(eur(), 1_000.0, 0.0)];
    judge(&mut latch, &members, &[], 0);
    latch.shift_peak(usd(), eur(), 250.0);
    latch.shift_peak(usd(), usd(), -100.0);
    latch.shift_peak(usd(), Symbol::new("JPY"), 5.0); // a group the latch has not seen: nothing to move
    let g = groups(&latch);
    assert_eq!((g[0].peak, g[1].peak), (Some(900.0), Some(1_250.0)));
    assert_eq!(g.len(), 2, "no group made by a shift");
    assert!(latch.publishes);

    latch.forget_peak(usd(), eur());
    assert!(latch.publishes, "another group's peak is no publish gate");
    latch.forget_peak(usd(), usd());
    assert!(!latch.publishes);
    assert_eq!(groups(&latch).iter().map(|g| g.peak).collect::<Vec<_>>(), vec![None, None]);
    judge(&mut latch, &[real(usd(), 1_000.0, -50.0), real(eur(), 2_000.0, 0.0)], &[], 1);
    let g = groups(&latch);
    assert_eq!((g[0].peak, g[1].peak), (Some(1_000.0), Some(2_000.0)), "taken again");
    assert!(latch.publishes);
}

/// The test door: a latch that already swept.
#[test]
fn set_first_peak_arranges_the_first_slot() {
    let mut latch = DrawdownLatch::new();
    latch.set_first_peak(Some(10_500.0));
    assert!(latch.publishes);
    assert_eq!(groups(&latch)[0].peak, Some(10_500.0));
    latch.shift_peak(usd(), usd(), -500.0);
    assert_eq!(groups(&latch)[0].peak, Some(10_000.0));
    latch.set_first_peak(None);
    assert!(!latch.publishes);
}
