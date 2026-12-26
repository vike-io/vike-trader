//! The strategy lane's STORED PERP-METRICS read (`Request::StrategyPerpMetrics`, decision 0328 verdict 4: a live
//! strategy mount's declared perp-metrics input) is negotiated by `FEATURE_PERP_METRICS` (decision 0112): a daemon
//! that does not advertise it is sent NOTHING (an older one could not decode the verb), and one that does is asked
//! the exact request; its rows are the answer, and its refusal is its own words. The peer is the crate's recording
//! fake, so "nothing was sent" is an empty frame list.

use vike_datahub_client::DatahubClient;
use vike_datahub_client::proto::{
    FEATURE_FUNDING_HISTORY, FEATURE_PERP_METRICS, FEATURE_STRATEGY_LANE, Request, Response,
};
use vike_datahub_client::test_support::spawn_fake_peer;
use vike_hub_protocol::call::HubCallError;
use vike_marketdata::PerpMetric;

fn row(ts: i64) -> PerpMetric {
    PerpMetric {
        ts,
        funding_rate: Some(0.0001),
        open_interest: Some(4_200.0),
        ..PerpMetric::default()
    }
}

/// **A daemon without the string gets nothing new**: the read is refused locally, naming the string, and the
/// peer received no frame (a strategy lane and its funding read do not stand in for it).
#[test]
fn a_daemon_without_the_string_is_sent_nothing() {
    let features = vec![FEATURE_STRATEGY_LANE.to_string(), FEATURE_FUNDING_HISTORY.to_string()];
    let (addr, received, peer) = spawn_fake_peer(features, |_| None);
    let mut client = DatahubClient::connect(addr).expect("connect");
    let err = client
        .strategy_perp_metrics("binance", "BTCUSDT.P", 0, 1)
        .expect_err("refused before anything is sent");
    assert!(
        matches!(&err, HubCallError::NotOffered { feature, .. } if feature == FEATURE_PERP_METRICS),
        "{err:?}"
    );
    let err = err.to_string();
    assert!(err.contains(FEATURE_PERP_METRICS) && err.contains("Nothing was sent"), "{err}");
    drop(client);
    assert!(received.recv().expect("the peer reports").is_empty(), "a frame reached the peer");
    peer.join().expect("the peer ends cleanly");
}

/// **A daemon with the string is asked the exact request**: its rows are the answer, unchanged, and its refusal
/// is its own words.
#[test]
fn a_daemon_with_the_string_is_asked_the_exact_request_and_answers_rows_or_words() {
    let (addr, received, peer) = spawn_fake_peer(vec![FEATURE_PERP_METRICS.to_string()], |r| {
        let Request::StrategyPerpMetrics { symbol, .. } = r else { return None };
        Some(if symbol == "BTCUSDT.P" {
            Response::PerpMetrics(vec![row(5), row(9)])
        } else {
            Response::Error("no perp metrics of `ETHUSDT.P`".into())
        })
    });
    let mut client = DatahubClient::connect(addr).expect("connect");
    assert_eq!(
        client.strategy_perp_metrics("binance", "BTCUSDT.P", 0, 10).expect("its rows"),
        vec![row(5), row(9)]
    );
    let refused =
        client.strategy_perp_metrics("binance", "ETHUSDT.P", 0, 10).expect_err("its words");
    assert_eq!(refused.to_string(), "no perp metrics of `ETHUSDT.P`");
    assert!(matches!(refused, HubCallError::Refused { id: None, .. }), "the datahub's answer");
    drop(client);
    let sent = received.recv().expect("the peer reports");
    let asked = Request::StrategyPerpMetrics {
        venue: "binance".into(),
        symbol: "BTCUSDT.P".into(),
        start: 0,
        end: 10,
    };
    assert_eq!(
        serde_json::to_string(&sent[0]).unwrap(),
        serde_json::to_string(&asked).unwrap(),
        "the exact request"
    );
    peer.join().expect("the peer ends cleanly");
}
