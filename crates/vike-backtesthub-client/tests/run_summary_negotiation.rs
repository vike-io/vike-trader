//! The SUMMARIZED runs' negotiation (`FEATURE_RUN_SUMMARY`, decision 0078's amendment of 2026-11-16), driven against
//! the fake peer: a backtesthub older than the summary is refused in words by the desktop's trades read, before a
//! frame is written, because the desktop and the backtesthub ship together. A profile's summarized walk-forward is
//! sent as it is, an older backtesthub refusing it in words.
//!
//! Loopback only, no store, no server crate.

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{
    FEATURE_RUN_SUMMARY, FEATURE_WALKFORWARD_PROFILE_SUMMARY, Request, Response,
};
use vike_backtesthub_client::test_support::spawn_fake_peer;

/// A daemon that predates the summary.
fn an_old_backtesthub() -> Vec<String> {
    ["backtest", "run_paramscan_profile", "run_walkforward_profile"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// A held run's trades read against `features`: its outcome and how many frames went out.
fn read_trades(features: Vec<String>) -> (Result<(), String>, usize) {
    let (addr, rx, handle) = spawn_fake_peer(features, |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
    let out = client.read_trades("a-1", None, 0, 200).map(|_| ()).map_err(|e| e.to_string());
    drop(client);
    let sent = rx.recv().expect("count").len();
    handle.join().expect("fake server thread joins cleanly");
    (out, sent)
}

/// An old backtesthub: the trades read refused in words naming the capability and the cure, and nothing sent.
#[test]
fn an_old_backtesthub_is_refused_in_words_without_sending() {
    let (out, sent) = read_trades(an_old_backtesthub());
    let err = out.expect_err("refused client-side").to_string();
    assert!(
        err.contains(FEATURE_RUN_SUMMARY)
            && err.contains("nothing was sent")
            && err.contains("ship together"),
        "{err}"
    );
    assert_eq!(sent, 0, "the client sent NOTHING");
}

/// A backtesthub that advertises the summary is sent the read (the fake holds nothing, so it fails on its answer,
/// after the write).
#[test]
fn an_advertising_backtesthub_is_sent_the_read() {
    let mut features = an_old_backtesthub();
    features.push(FEATURE_RUN_SUMMARY.to_string());
    assert_eq!(read_trades(features).1, 1);
}

/// A PROFILE's summarized walk-forward (`FEATURE_WALKFORWARD_PROFILE_SUMMARY`, which every backtesthub that serves it
/// advertises): the client sends the ONE `Summarized(RunWalkforwardProfile)`, the profile as given, and an older
/// backtesthub's refusal comes back in its own words.
#[test]
fn a_profile_walk_summary_is_one_summarized_profile_walk() {
    const PROFILE: &str = "[walkforward]\nn_splits = 2\n";
    const OLDER: &str = "RunWalkforwardProfile has no summary";
    let (addr, rx, handle) =
        spawn_fake_peer(an_old_backtesthub(), |_| Some(Response::Error(OLDER.to_string())));
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
    assert!(!client.features().iter().any(|f| f == FEATURE_WALKFORWARD_PROFILE_SUMMARY));
    let refused =
        client.run_walkforward_profile_summary(PROFILE).expect_err("the far side's").to_string();
    drop(client);
    let sent = rx.recv().expect("what arrived");
    handle.join().expect("fake server thread joins cleanly");
    assert_eq!(refused, OLDER);
    let walk = |inner: &Request| match inner {
        Request::RunWalkforwardProfile { profile_toml } => profile_toml == PROFILE,
        _ => false,
    };
    assert!(matches!(sent.as_slice(), [Request::Summarized(inner)] if walk(inner)), "{sent:?}");
}
