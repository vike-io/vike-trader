use std::time::{Duration, Instant};

use super::*;

fn block() -> DaemonStatus {
    DaemonStatus {
        daemon: "datahub".to_string(),
        build: "git 0123abcd clean".to_string(),
        started_ms: 1_000,
        uptime_ms: 2_000,
        ready: true,
        log_lines: Some(LogLineTotals { errors: 1, warnings: 2, latest_error_ms: 1_500 }),
        facts: vec![DaemonFact::new(FACT_CONNECTIONS, 3_usize)],
    }
}

#[test]
fn a_block_round_trips_and_names_its_facts() {
    let b = block();
    let text = serde_json::to_string(&b).expect("json");
    assert_eq!(serde_json::from_str::<DaemonStatus>(&text).expect("decode"), b);
    let named: DaemonStatus =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&b).expect("msgpack")).expect("decode");
    assert_eq!(named, b);
    // Positional too (the strategy builder's wire), an empty `log_lines` before a non-empty `facts` included.
    let sparse = DaemonStatus { log_lines: None, ..b.clone() };
    let positional: DaemonStatus =
        rmp_serde::from_slice(&rmp_serde::to_vec(&sparse).expect("msgpack")).expect("decode");
    assert_eq!(positional, sparse);
    assert_eq!(b.fact(FACT_CONNECTIONS), Some(3));
    assert_eq!(b.fact(FACT_EPOCH), None);
}

#[test]
fn the_additive_fields_read_back_as_said_nothing() {
    let bare: DaemonStatus = serde_json::from_value(serde_json::json!({
        "daemon": "gatewayhub", "build": "", "started_ms": 1, "uptime_ms": 2, "ready": true, "newer": 7,
    }))
    .expect("an older block, and a newer field, decode");
    assert_eq!(bare.log_lines, None, "not counted, never zero lines");
    assert!(bare.facts.is_empty());
}

#[test]
fn the_uptime_counts_from_since_and_the_start_is_now_minus_it() {
    let since =
        Instant::now().checked_sub(Duration::from_secs(5)).expect("the clock is past five seconds");
    let b = DaemonStatus::read_now("tradehub", String::new(), false, Some(since), None, Vec::new());
    assert!(b.uptime_ms >= 5_000, "{}", b.uptime_ms);
    let now_ms =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis())
            .expect("ms");
    assert!((now_ms - b.started_ms - 5_000).abs() < 1_000, "{} vs {now_ms}", b.started_ms);
    let uncounted = DaemonStatus::read_now("tradehub", String::new(), true, None, None, Vec::new());
    assert_eq!(uncounted.uptime_ms, 0);
}

/// **The daemon's word and a fact's name cross msgpack as their pinned codes** (a code is for good: append only) and
/// JSON as their words; a word no list holds (a newer daemon's) crosses as its text.
#[test]
fn the_daemon_and_its_facts_cross_msgpack_as_their_codes() {
    assert_eq!(DAEMONS, ["tradehub", "datahub", "gatewayhub", "backtesthub", "strategy-builder"]);
    assert_eq!(FACTS, ["connections", "epoch", "stream_sessions", "fetches_running"]);
    let b = DaemonStatus {
        facts: vec![DaemonFact::new(FACT_FETCHES_RUNNING, 1_u32), DaemonFact::new("newer", 2_u32)],
        ..block()
    };
    let tree: serde_json::Value =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&b).expect("msgpack")).expect("a tree");
    assert_eq!(tree["daemon"], 1, "{tree}");
    assert_eq!(tree["facts"][0]["name"], 3, "{tree}");
    assert_eq!(tree["facts"][1]["name"], "newer", "{tree}");
    let json = serde_json::to_value(&b).expect("json");
    assert_eq!(
        (json["daemon"].as_str(), json["facts"][0]["name"].as_str()),
        (Some("datahub"), Some("fetches_running"))
    );
    let back: DaemonStatus =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&b).expect("msgpack")).expect("decode");
    assert_eq!(back, b);
}
