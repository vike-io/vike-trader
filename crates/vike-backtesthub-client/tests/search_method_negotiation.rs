//! The SEARCH-METHOD capability's negotiation, driven end-to-end against the fake peer — the shape
//! of `coverage_negotiation.rs` and `backfill_negotiation.rs`.
//!
//! What makes this one different from every sibling: the thing being prevented is not an
//! unanswerable verb, it is a SILENTLY DIFFERENT ANSWER. `Request` has no `deny_unknown_fields`, so
//! a daemon predating the `search` field decodes the frame, drops the field, runs the exhaustive
//! grid and replies with a perfectly well-formed `ParamscanReport`. Nothing downstream can tell a
//! Bayesian search from a grid by looking at one. So the assertion that carries the weight is not
//! "an error came back" — it is that NOTHING WAS SENT.
//!
//! Loopback only, no store, no server crate.

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{FEATURE_SEARCH_METHOD, SearchSelectionWire};
use vike_backtesthub_client::test_support::spawn_fake_peer;

/// The features a daemon predating this capability advertises — the real strings
/// `vike_backtesthub::backtesthub_server`'s `served_features` pushed before it grew one.
fn an_old_backtesthub() -> Vec<String> {
    ["backtest", "list_strategies", "run_paramscan_profile", "run_walkforward_profile"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[test]
fn a_method_an_old_daemon_would_drop_is_refused_client_side_without_sending() {
    let (addr, rx, handle) = spawn_fake_peer(an_old_backtesthub(), |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds — same version");

    let search = SearchSelectionWire {
        optimizer: Some("tpe".to_string()),
        ..SearchSelectionWire::default()
    };
    let err = client
        .run_paramscan_profile("[paramscan]\nfast = [5, 10]\n", None, Some(&search))
        .expect_err("a method an old daemon cannot honour must be refused client-side")
        .to_string();

    assert!(err.contains(FEATURE_SEARCH_METHOD), "the refusal names the capability: {err}");
    assert!(
        err.contains("nothing was sent"),
        "the refusal says it did not reach the server, so a reader knows the GRID did not run: \
         {err}"
    );
    drop(client); // EOF ends the fake peer's loop

    assert!(
        rx.recv().expect("count").is_empty(),
        "the client sent NOTHING after the refused negotiation"
    );
    handle.join().expect("fake server thread joins cleanly");
}

/// `--rank-by multi` needs the SAME capability and for a different reason: an old daemon resolves
/// `rank_by` through `RankMetric::from_str_ci`, whose four arms have no `multi`, so it answers a
/// server-side error naming a set this client advertises five of. That is not a downgrade, but it
/// is a worse message than "your daemon is older", and one refusal for one capability beats two.
#[test]
fn rank_by_multi_is_refused_against_a_daemon_without_the_capability() {
    let (addr, rx, handle) = spawn_fake_peer(an_old_backtesthub(), |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");

    let err = client
        .run_paramscan_profile("[paramscan]\nfast = [5, 10]\n", Some("multi"), None)
        .expect_err("multi must be refused against a daemon that cannot rank by it")
        .to_string();
    assert!(err.contains(FEATURE_SEARCH_METHOD), "{err}");
    drop(client);

    assert!(rx.recv().expect("count").is_empty(), "nothing was sent");
    handle.join().expect("join");
}

/// ⚠ THE OTHER DIRECTION, and the one a capability check gets wrong most easily. An ORDINARY grid
/// search — no selector, or an explicit `grid` — must still work against a daemon that advertises
/// nothing, because that is every deployment in the field today. The fake runs no search: what is
/// asserted is that the frame WAS SENT.
#[test]
fn an_ordinary_grid_search_is_still_sent_to_a_daemon_without_the_capability() {
    for (label, search) in [
        ("no selector at all", None),
        (
            "an explicit grid",
            Some(SearchSelectionWire {
                optimizer: Some("grid".to_string()),
                ..SearchSelectionWire::default()
            }),
        ),
    ] {
        let (addr, rx, handle) = spawn_fake_peer(an_old_backtesthub(), |_| None);
        let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
        // Fails on the fake's error ANSWER, which is the point: an answer proves the write.
        let _ =
            client.run_paramscan_profile("[paramscan]\nfast = [5, 10]\n", None, search.as_ref());
        drop(client);
        assert_eq!(rx.recv().expect("count").len(), 1, "{label} must be SENT, not refused");
        handle.join().expect("join");
    }
}

/// …and a daemon that DOES advertise it takes the selector. The capability check is the only thing
/// this test exercises — the fake runs no search — so it fails on the fake's error, after the write.
#[test]
fn a_daemon_that_advertises_the_capability_receives_the_selector() {
    let mut features = an_old_backtesthub();
    features.push(FEATURE_SEARCH_METHOD.to_string());
    let (addr, rx, handle) = spawn_fake_peer(features, |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");

    let search = SearchSelectionWire {
        optimizer: Some("genetic".to_string()),
        seed: Some("7".to_string()),
        ..SearchSelectionWire::default()
    };
    let _ = client.run_paramscan_profile("[paramscan]\nfast = [5, 10]\n", None, Some(&search));
    drop(client);

    assert_eq!(
        rx.recv().expect("count").len(),
        1,
        "an advertised capability must be used, not re-checked"
    );
    handle.join().expect("join");
}
