//! The summary's refused lines (`render::refused_lines`): a group's sentence with its figures put back, never the
//! words' `#` holes.

use super::*;
use vike_analytics::zero_trade::{DenialDetail, DenialExample};
use vike_backtesthub_client::document::RunSummaryDocument;

/// `summary`'s refused lines, held to the same lines after it crossed the wire (backtesthub protocol 10: the rows
/// folded into one typed list, an older build's sentences carried) and came back as this edge's document.
fn refused_lines(summary: &RunSummaryDocument) -> Vec<String> {
    let local = vike_errors::HubKey::LOCAL;
    let lines = render::refused_lines(local, summary);
    let crossed = summary.to_wire().to_document(&|note| render::table_words(local, note));
    assert_eq!(render::refused_lines(local, &crossed), lines, "the same lines through the wire");
    lines
}

fn example(numbers: &[&str]) -> DenialDetail {
    let numbers = numbers.iter().map(|n| (*n).to_string()).collect();
    let first =
        DenialExample { symbol: "BTCUSDT".to_string(), numbers, ..DenialExample::default() };
    DenialDetail { examples: vec![first], ..DenialDetail::default() }
}

/// A spot sell's group prints its first order's figures, a group with no figure its words, and a literal `#` (`##`
/// in the words) stays one `#`.
#[test]
fn a_refused_group_prints_its_figures_never_a_hole() {
    let spot =
        "a spot account cannot sell more than it holds: it has #, this sells #; nothing was sent";
    let summary = RunSummaryDocument {
        refused: vec![
            (spot.to_string(), 3),
            ("market".to_string(), 105),
            (spot.to_string(), 1),
            ("order ## # refused".to_string(), 2),
        ],
        refused_detail: vec![
            example(&["0", "0.0629"]),
            example(&[]),
            example(&["1.5", "2"]),
            example(&["7"]),
        ],
        ..RunSummaryDocument::default()
    };
    assert_eq!(
        refused_lines(&summary),
        [
            "refused 3x, the first: a spot account cannot sell more than it holds: it has 0, this sells 0.0629; \
             nothing was sent",
            "refused 105x: market",
            "refused 1x: a spot account cannot sell more than it holds: it has 1.5, this sells 2; nothing was sent",
            "refused 2x, the first: order # 7 refused",
        ]
    );
}

/// A summary an older server wrote, with no example beside its groups, shows `…` where a figure was.
#[test]
fn an_older_summary_shows_an_ellipsis_in_each_hole() {
    let summary = RunSummaryDocument {
        refused: vec![("it has #, this sells #".to_string(), 2), ("market".to_string(), 1)],
        ..RunSummaryDocument::default()
    };
    assert_eq!(
        refused_lines(&summary),
        ["refused 2x: it has …, this sells …", "refused 1x: market"]
    );
}

/// **A new server's group says its refusal** (decision 0078's amendment of 2026-12-13): labelled by the id's number,
/// its first example carries the refusal itself, which the CLI words through the screens' table; a refusal with
/// figures is its first order's, one without is the group's.
#[test]
fn a_typed_group_prints_its_refusal_in_words() {
    let mut doc = serde_json::to_value(RunSummaryDocument::default()).expect("a summary writes");
    doc["refused"] = serde_json::json!([["2088331630822753342", 3], ["8450013700597768519", 2]]);
    doc["refused_detail"] = serde_json::json!([
        { "examples": [{ "symbol": "BTCUSDT", "size": 2.0, "numbers": [],
            "says": { "id": 2088331630822753342_u64, "params": [{ "float": 1.0 }, { "float": 2.0 }] } }] },
        { "examples": [{ "symbol": "BTCUSDT", "size": 1.0, "numbers": [],
            "says": { "id": 8450013700597768519_u64 } }] }
    ]);
    let summary: RunSummaryDocument = serde_json::from_value(doc).expect("the summary reads");
    assert_eq!(
        refused_lines(&summary),
        [
            "refused 3x, the first: a spot account cannot sell more than it holds: it has 1, this sells 2; nothing \
             was sent",
            "refused 2x: volume_cap",
        ]
    );
}

/// **The `--whole` report says its refused rows in words under its JSON** (decision 0078's amendment of 2026-12-13):
/// its honesty block's typed rows through the screens' table, an older server's rows as their template with the
/// first order's numbers put back, and a report with no honesty block (a search's) or no refusal says nothing.
#[test]
fn a_whole_reports_refused_rows_are_said_in_words() {
    let local = vike_errors::HubKey::LOCAL;
    let typed = serde_json::json!({ "honesty": {
        "denials": [["2088331630822753342", 3], ["8450013700597768519", 1]],
        "denial_details": [
            { "examples": [{ "symbol": "BTCUSDT", "size": 2.0, "numbers": [],
                "says": { "id": 2088331630822753342_u64, "params": [{ "float": 1.0 }, { "float": 2.0 }] } }] },
            { "examples": [{ "symbol": "BTCUSDT", "size": 1.0, "numbers": [],
                "says": { "id": 8450013700597768519_u64 } }] }
        ]
    } });
    let spot =
        "a spot account cannot sell more than it holds: it has 1, this sells 2; nothing was sent";
    assert_eq!(
        render::report_refused_lines(local, &typed),
        [format!("refused 3x, the first: {spot}"), "refused 1x: volume_cap".to_string()]
    );
    let older = serde_json::json!({ "honesty": {
        "denials": [["a spot account cannot sell more than it holds: it has #, this sells #; nothing was sent", 2]],
        "denial_details": [{ "examples": [{ "symbol": "BTCUSDT", "size": 2.0, "numbers": ["1", "2"] }] }]
    } });
    let older_lines = render::report_refused_lines(local, &older);
    assert_eq!(older_lines, [format!("refused 2x, the first: {spot}")]);
    assert!(render::report_refused_lines(local, &serde_json::json!({ "rows": [] })).is_empty());
    let warmup = serde_json::json!({ "honesty": { "warmup": 5 } });
    assert!(render::report_refused_lines(local, &warmup).is_empty());
}
