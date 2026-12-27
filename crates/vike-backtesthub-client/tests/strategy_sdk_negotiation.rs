//! The Studio's SDK pick on a Build (`Request::BuildStrategyFile`'s `sdk`; decision 0296) and its negotiation, driven
//! against the fake peer: `Request` has no `deny_unknown_fields`, so a daemon predating the field would decode the
//! frame, drop the SDK and build the file's own. So the assertion that carries the weight is that NOTHING WAS SENT. (A
//! run names its SDK in its profile's `[strategy] sdk`, which an older daemon's parser refuses rather than drops.)
//!
//! Loopback only, no store, no server crate.

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{FEATURE_BUILD_STRATEGY_FILE, FEATURE_STRATEGY_SDK};
use vike_backtesthub_client::test_support::spawn_fake_peer;

/// A daemon that serves the Build and predates the SDK pick.
fn an_old_backtesthub() -> Vec<String> {
    ["backtest", FEATURE_BUILD_STRATEGY_FILE].iter().map(|s| s.to_string()).collect()
}

/// The Build naming `sdk`'s outcome and how many frames the client wrote after the handshake.
fn frames_sent(features: Vec<String>, sdk: Option<u32>) -> (Result<(), String>, usize) {
    let (addr, rx, handle) = spawn_fake_peer(features, |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
    let build = client
        .build_strategy_file("trend/a.rs", "pub fn build() {}\n", sdk)
        .map_err(|e| e.to_string())
        .and_then(|built| built.map(|_| ()).map_err(String::from));
    drop(client);
    let sent = rx.recv().expect("count").len();
    handle.join().expect("fake server thread joins cleanly");
    (build, sent)
}

/// **The one that matters.** An SDK an old daemon would drop is refused before the write.
#[test]
fn an_sdk_an_old_daemon_would_drop_is_refused_without_sending() {
    let (build, sent) = frames_sent(an_old_backtesthub(), Some(4));
    let err = build.expect_err("build refused");
    assert!(err.contains(FEATURE_STRATEGY_SDK) && err.contains("nothing was sent"), "{err}");
    assert_eq!(sent, 0, "the client sent NOTHING");
}

/// The other direction: no SDK (an older client's bytes) goes to any peer, and an advertising daemon is sent the
/// pick. The fake builds nothing, so each fails on its error answer, after the write.
#[test]
fn no_sdk_and_an_advertising_daemon_are_sent() {
    assert_eq!(frames_sent(an_old_backtesthub(), None).1, 1, "no SDK is sent to any peer");
    let mut features = an_old_backtesthub();
    features.push(FEATURE_STRATEGY_SDK.to_string());
    assert_eq!(frames_sent(features, Some(4)).1, 1, "an advertised capability is used");
}
