//! `check_rhai` and `strategy_catalog`'s negotiation and round trip, against the fake peer: refused client-side
//! with nothing sent, by its id, by a server that predates them, and SENT, with the answer read back typed, by one
//! that advertises `rhai_authoring`. The real server's answers are `crates/vike-mcp/src/tests/research_tools.rs`'s.

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{
    FEATURE_RHAI_AUTHORING, FEATURE_SDK_SOURCE, Request, Response, WireStrategyCatalog,
};
use vike_backtesthub_client::refusals::CheckRefused;
use vike_backtesthub_client::test_support::spawn_fake_peer;
use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};

#[test]
fn a_server_before_the_authoring_reads_is_refused_without_sending() {
    let (addr, rx, handle) = spawn_fake_peer(vec![FEATURE_SDK_SOURCE.to_string()], |_| None);
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
    let refusals = [
        client
            .check_rhai("fn on_bar() {}")
            .map(drop)
            .expect_err("the check needs rhai_authoring")
            .to_string(),
        client.strategy_catalog().map(drop).expect_err("so does the catalogue").to_string(),
    ];
    for refusal in refusals {
        assert!(
            refusal
                .starts_with("error [backtest.rhai_authoring.unserved]: the backtest server at "),
            "{refusal}"
        );
        assert!(refusal.ends_with("Nothing was sent."), "{refusal}");
    }
    drop(client);
    assert!(rx.recv().expect("count").is_empty(), "nothing after the handshake");
    handle.join().expect("join");
}

/// The row a script's syntax error answers beside its words.
fn syntax_row() -> SourceDiagnostic {
    SourceDiagnostic {
        file: None,
        line: Some(1),
        column: Some(12),
        severity: DiagnosticSeverity::Error,
        message: "Syntax error".to_string(),
        code: None,
    }
}

/// The check's two answers: the knobs, and the script's own error (`Ok(Err)`), apart from a refusal (`Err`).
#[test]
fn a_server_that_advertises_them_answers_the_check_and_the_catalogue() {
    let catalog = WireStrategyCatalog {
        templates: vec![("SMA cross".to_string(), "fn on_bar(strategy) {}\n".to_string())],
        held_back: vec![("zigzag".to_string(), "it repaints".to_string())],
        ..WireStrategyCatalog::default()
    };
    let served = catalog.clone();
    let (addr, rx, handle) =
        spawn_fake_peer(vec![FEATURE_RHAI_AUTHORING.to_string()], move |request| match request {
            Request::CheckRhai { script, .. } if script == "good" => Some(Response::RhaiChecked {
                params: vec![("fast".to_string(), 10.0)],
                error: None,
                diagnostics: Vec::new(),
            }),
            Request::CheckRhai { script, .. } if script == "bad" => Some(Response::RhaiChecked {
                params: Vec::new(),
                error: Some("Syntax error".to_string()),
                diagnostics: vec![syntax_row()],
            }),
            Request::CheckRhai { .. } => Some(Response::Error("refused".to_string())),
            Request::StrategyCatalog => Some(Response::StrategyCatalog(served.clone())),
            _ => None,
        });
    let mut client = BacktesthubClient::connect(addr).expect("handshake succeeds");
    let mut check = |script: &str| client.check_rhai(script).map_err(|e| e.to_string());
    assert_eq!(check("good"), Ok(Ok(vec![("fast".to_string(), 10.0)])));
    let refused =
        CheckRefused { text: "Syntax error".to_string(), diagnostics: vec![syntax_row()] };
    assert_eq!(check("bad"), Ok(Err(refused)), "the words and the row (u29)");
    assert_eq!(check("other"), Err("refused".to_string()));
    assert_eq!(client.strategy_catalog().map_err(|e| e.to_string()), Ok(catalog));
    drop(client);
    assert_eq!(rx.recv().expect("count").len(), 4, "every call was sent");
    handle.join().expect("join");
}
