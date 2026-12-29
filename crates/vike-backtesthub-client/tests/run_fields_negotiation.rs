//! The REPLY fields of 2026-11-20 read from an OLDER backtesthub: the curve times and the window times need no word
//! (decision 0112, verdict 3): an older server's frame reads them as absent, and the client draws what it drew before.
//! (The two REQUEST fields of that day, the funding switch and a Rhai buffer's parameters, rode the Studio's retired
//! verbs and are profile keys now: the research-cloud plan's row 5.4.)
//!
//! Loopback only, no store, no server crate.

use vike_backtesthub_client::summary::{RunSummaryWire, WalkforwardSummaryWire};
use vike_backtesthub_client::wire_studio::WalkforwardResultsWire;

/// An OLDER server's reply frames, as it wrote them, read by this client: no curve times and no window times, each
/// read as absent, so the client draws step numbers as before.
#[test]
fn an_older_servers_replies_read_the_new_fields_as_absent() {
    let summary: RunSummaryWire = serde_json::from_str(
        r#"{"rows":[],"sharpe":null,"total_return":null,"final_equity":1.0,"n_trades":0,
            "probabilistic_sharpe":null,"curve":[[0,1.0],[1,2.0]],"curve_len":2,
            "returns_histogram":{"low":0.0,"width":0.0,"counts":[]}}"#,
    )
    .expect("an older summary decodes");
    assert!(summary.curve_timestamp.is_empty());

    let walk = WalkforwardResultsWire { equity_curve: vec![1.0, 2.0], ..empty_walk() };
    let json = serde_json::to_string(&walk).unwrap();
    assert!(!json.contains("equity_timestamp"), "an empty list is not written: {json}");
    let back: WalkforwardResultsWire = serde_json::from_str(&json).unwrap();
    assert!(WalkforwardSummaryWire::of(back).equity_curve_timestamp.is_empty());
}

/// A walk with no step and no curve, its overall results the default record's.
fn empty_walk() -> WalkforwardResultsWire {
    let record = vike_analytics::TradingRecord::default();
    WalkforwardResultsWire {
        steps: Vec::new(),
        overall: vike_analytics::results::TradingResults::from_record(None, &record, 252.0),
        equity_curve: Vec::new(),
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.0,
        account_currency: None,
        engine: Default::default(),
        cost_model: None,
    }
}
