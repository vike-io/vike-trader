//! **A run binds the indicator set of the user it works for** (`vike_rhai::UserIndicators`, the cloud plan's row 3.7):
//! an engine built inside one user's set calls that user's indicators and no other user's, an engine built outside
//! any set binds none (nothing in this binary installs the process-wide one), and a worker thread binds the set only
//! once the set is carried to it. Thread state only, so it shares the `integration` binary.

use vike_rhai::test_support::{OrderBrokerMock, Scratch, drive, sized_by};
use vike_rhai::{RhaiStrategy, UserIndicators};

/// The orders a fresh strategy sized by `tripler()` places over two bars, its engine built on this thread now.
fn tripled() -> Vec<(i32, f64)> {
    let mut s = RhaiStrategy::compile(&sized_by("tripler()")).unwrap();
    let mut b = OrderBrokerMock::default();
    drive(&mut s, &mut b, &[5.0, 6.0]);
    b.orders()
}

#[test]
fn each_users_run_binds_its_own_indicators_and_no_one_elses() {
    // Alice's home holds `tripler`; Bob's a file of another name.
    let alice = Scratch::new(&std::env::temp_dir(), "alice");
    alice.indicator("tripler", "fn on_bar(bar) { bar.close * 3.0 }");
    let bob = Scratch::new(&std::env::temp_dir(), "bob");
    bob.indicator("halver", "fn on_bar(bar) { bar.close / 2.0 }");
    let (alice_set, rejected) = UserIndicators::load(alice.path());
    assert!(rejected.is_empty(), "{rejected:?}");
    assert_eq!(alice_set.names(), vec!["tripler"]);
    let (bob_set, _) = UserIndicators::load(bob.path());
    assert_eq!(bob_set.names(), vec!["halver"]);

    // No set held, nothing installed: the name resolves nowhere (measured first, so the next line is not vacuous).
    assert!(tripled().is_empty(), "an unheld set must not resolve");
    assert_eq!(alice_set.capture(tripled), vec![(1, 15.0), (1, 18.0)], "alice's run calls her own");
    assert!(bob_set.capture(tripled).is_empty(), "bob's run must not call alice's indicator");
    assert!(UserIndicators::current().is_none(), "the capture ends with its run");

    // A worker thread holds nothing until the run's set is carried to it, as the search pool carries it.
    let carried = alice_set.capture(|| {
        let set = UserIndicators::current();
        std::thread::spawn(move || {
            let bare = tripled();
            UserIndicators::set_current(set);
            (bare, tripled())
        })
        .join()
        .unwrap()
    });
    assert!(carried.0.is_empty(), "a thread the set did not reach binds no user indicator");
    assert_eq!(carried.1, vec![(1, 15.0), (1, 18.0)]);

    // The catalog's rows are the set's own.
    let rows = alice_set.detail_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "tripler");
    assert_eq!(rows[0]["bare_call"], true);
}
