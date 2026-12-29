//! The two conversions (`super`'s module doc, protocol 10): a document saved before the ids opens through them with its
//! own words, a new run's document reads in an older build, and the document an edge prints is the one the
//! backtesthub kept, its ids aside.

use super::*;
use crate::summary::summarize;
use crate::wire_studio::TradingRecordWire;

/// An edge's renderer: the screens' table.
fn table(note: &KeptError) -> Option<String> {
    Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code()))
}

/// No renderer at all: a carrier still says its words, any other id its number.
fn none(_: &KeptError) -> Option<String> {
    None
}

/// A summary as protocol 9 wrote it and every saved run's document holds it: `fixtures/datahub_wire/
/// v7_backtest_plane_responses.jsonl`'s `RunSummary` line before protocol 10 (line 25 at `7bb91b8a06`), its refused row
/// labelled by its words with no detail.
const V9_SUMMARY: &str = r#"{"run":"18f2a3-1","rows":[["final_equity","1010.25"]],"sharpe":1.25,"total_return":0.01025,"final_equity":1010.25,"n_trades":1,"probabilistic_sharpe":null,"curve":[[0,1000.0],[1,1010.25]],"curve_len":2,"returns_histogram":{"low":0.01025,"width":1e-9,"counts":[1,0]},"refused":[["cash gate",3]],"data_warnings":["BTCUSDT: a gap"],"cost_model":{"source":"derived","lane":"binance-perp","variant":"PercentMakerTaker","maker_rate":0.0002,"taker_rate":0.0005,"reason":"why","maker_fills":5,"taker_fills":6,"fees_paid":-1.5,"rank_metric":"sharpe","not_modelled":["funding"]},"strategy_file":"trend/momentum.rs","strategy_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","source_label":"backtest trend/momentum.rs 1970-01-01 00:00 – 1970-01-01 00:00 UTC"}"#;

/// The same line with a typed refused row and its detail (line 75 at `7bb91b8a06`).
const V9_TYPED_REFUSALS: &str = r#"{"run":"18f2a3-1","rows":[["final_equity","1010.25"]],"sharpe":1.25,"total_return":0.01025,"final_equity":1010.25,"n_trades":1,"probabilistic_sharpe":null,"curve":[[0,1000.0],[1,1010.25]],"curve_len":2,"returns_histogram":{"low":0.01025,"width":1e-9,"counts":[1,0]},"refused":[["2088331630822753342",3]],"refused_detail":[{"first_ms":60000,"last_ms":120000,"examples":[{"symbol":"BTCUSDT","size":2.0,"numbers":[],"says":{"id":2088331630822753342,"params":[{"float":1.0},{"float":2.0}]},"at_ms":60000}]}],"data_warnings":["BTCUSDT: a gap"],"cost_model":{"source":"derived","lane":"binance-perp","variant":"PercentMakerTaker","maker_rate":0.0002,"taker_rate":0.0005,"reason":"why","maker_fills":5,"taker_fills":6,"fees_paid":-1.5,"rank_metric":"sharpe","not_modelled":["funding"]},"strategy_file":"trend/momentum.rs","strategy_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","source_label":"backtest trend/momentum.rs 1970-01-01 00:00 – 1970-01-01 00:00 UTC"}"#;

const V9_LABEL: &str = "backtest trend/momentum.rs 1970-01-01 00:00 – 1970-01-01 00:00 UTC";

/// **A protocol-9 summary IS the document, byte for byte** (decision 3: a saved run keeps today's form): each line
/// decodes as a [`RunSummaryDocument`] and encodes back to itself, JSON and named msgpack alike, so every summary and
/// kept answer on disk reads. Its cost stamp's `fees_paid` (the key before the commission rename) reads as
/// `commissions_paid` and is written in that word, the line's one other byte.
#[test]
fn a_protocol_nine_summary_reads_as_its_document_byte_for_byte() {
    for line in [V9_SUMMARY, V9_TYPED_REFUSALS] {
        let document: RunSummaryDocument = serde_json::from_str(line).expect("the old line reads");
        assert_eq!(document.cost_model.as_ref().map(|stamp| stamp.commissions_paid), Some(-1.5));
        let today = line.replace(r#""fees_paid":"#, r#""commissions_paid":"#);
        assert_eq!(serde_json::to_string(&document).unwrap(), today);
        // A saved run's points are this line as named msgpack (`vike_runs::POINTS_SECTION`).
        let old: serde_json::Value = serde_json::from_str(line).unwrap();
        let saved: RunSummaryDocument =
            rmp_serde::from_slice(&rmp_serde::to_vec_named(&old).unwrap())
                .expect("saved, it reads");
        assert_eq!(saved, document);
        let packed = rmp_serde::to_vec_named(&document).unwrap();
        let back: RunSummaryDocument = rmp_serde::from_slice(&packed).unwrap();
        assert_eq!(back, document);
    }
}

/// **An old document's words cross carried and come back as they were** (never an id read off them): its label,
/// warnings and stamp notes are carriers on the wire, which an edge, and a screen with no table, puts back in the very
/// words; its refused row's sentence is the one a screen showed for it, and a typed row keeps its id and its label.
#[test]
fn an_old_documents_words_cross_carried_and_come_back_as_they_were() {
    let old: RunSummaryDocument = serde_json::from_str(V9_SUMMARY).unwrap();
    let wire = old.to_wire();
    let carried = |note: &KeptError| RefusalBacktesthubLegacy::words_of(note).map(str::to_string);
    assert_eq!(wire.source_label.as_ref().and_then(carried).as_deref(), Some(V9_LABEL));
    assert_eq!(
        wire.data_warnings.iter().filter_map(carried).collect::<Vec<_>>(),
        ["BTCUSDT: a gap"]
    );
    let stamp = wire.cost_model.as_ref().expect("the stamp");
    assert_eq!(stamp.not_modelled.iter().filter_map(carried).collect::<Vec<_>>(), ["funding"]);
    let [row] = wire.refused.as_slice() else { panic!("one row") };
    assert_eq!(row.count, 3);
    let said = denial_row_sentence("", Some(&row.detail), table);
    assert_eq!(said, "cash gate", "the sentence the row's screen showed");
    for edge in [wire.to_document(&table), wire.to_document(&none)] {
        assert_eq!(edge.source_label.as_deref(), Some(V9_LABEL));
        assert_eq!(edge.data_warnings, old.data_warnings);
        assert_eq!(edge.cost_model.map(|stamp| stamp.not_modelled), Some(vec!["funding".into()]));
        assert_eq!(edge.invalid, None);
    }

    let typed: RunSummaryDocument = serde_json::from_str(V9_TYPED_REFUSALS).unwrap();
    let edge = typed.to_wire().to_document(&table);
    assert_eq!((&edge.refused, &edge.refused_detail), (&typed.refused, &typed.refused_detail));
}

/// **An older build's refused row** (its label the words with the numbers lifted out, its examples the numbers, no
/// `says`): each example crosses as the sentence it was, and an edge says it again.
#[test]
fn an_older_builds_refused_row_crosses_as_its_sentences() {
    let example = |numbers: &[&str]| DenialExample {
        symbol: "BTCUSDT".to_string(),
        numbers: numbers.iter().map(|n| n.to_string()).collect(),
        ..DenialExample::default()
    };
    let detail = DenialDetail {
        first_ms: None,
        last_ms: None,
        examples: vec![example(&["0", "1.5"]), example(&["0", "2.25"])],
    };
    let old = RunSummaryDocument {
        refused: vec![("spot cannot sell: it has #, this sells #".to_string(), 7)],
        refused_detail: vec![detail],
        ..RunSummaryDocument::default()
    };
    let wire = old.to_wire();
    let sentences: Vec<String> = wire.refused[0]
        .detail
        .examples
        .iter()
        .map(|e| e.says.as_ref().and_then(table).expect("each example says its sentence"))
        .collect();
    assert_eq!(
        sentences,
        [
            "spot cannot sell: it has 0, this sells 1.5",
            "spot cannot sell: it has 0, this sells 2.25"
        ]
    );
    assert_eq!(wire.refused[0].detail.examples[0].numbers, ["0", "1.5"], "its figures kept");
    let edge = wire.to_document(&table);
    let said = denial_row_sentence(&edge.refused[0].0, edge.refused_detail.first(), table);
    assert_eq!(said, sentences[0]);
}

/// A new run's document: a stamped summary with an INVALID run's note and its label, each id beside its words.
fn new_document() -> RunSummaryDocument {
    let whole = TradingRecordWire {
        equity_curve: vec![10_000.0, 4_000.0, -50.0, 30.0],
        equity_timestamp: vec![
            1_733_011_200_000,
            1_733_012_100_000,
            1_733_013_000_000,
            1_733_013_900_000,
        ],
        final_equity: 30.0,
        n_trades: 2,
        strategy_file: "trend/momentum.rs".to_string(),
        cost_model: Some(CostModelStampWire {
            source: "none".to_string(),
            variant: "none".to_string(),
            not_modelled: vec![RefusalBacktesthubLegacy::carry("a residual")],
            ..CostModelStampWire::default()
        }),
        data_warnings: vec!["BTCUSDT: a gap".to_string()],
        ..TradingRecordWire::default()
    };
    summarize(whole, 35_040.0, &table).0
}

/// **The document an edge prints is the one the backtesthub kept, its ids aside** (the edges keep their bytes): a new
/// run's document crosses the wire and an edge renders it back, through the screens' table, to the same JSON with no
/// `*_says`.
#[test]
fn an_edges_document_is_the_kept_one_without_its_ids() {
    let kept = new_document();
    assert!(
        kept.source_label_says.is_some() && kept.invalid_says.is_some(),
        "a new run keeps its ids"
    );
    let edge = kept.to_wire().to_document(&table);
    let mut bare = kept.clone();
    (bare.source_label_says, bare.invalid_says) = (None, None);
    assert_eq!(serde_json::to_string(&edge).unwrap(), serde_json::to_string(&bare).unwrap());
    assert!(!serde_json::to_string(&edge).unwrap().contains("_says"), "no id at an edge");
}

/// **A new run's document reads in an older build** (`Old`: the protocol-9 summary as it stood, the fields that carry
/// words): the ids beside the words are keys it skips, and every word is there.
#[test]
fn a_new_document_reads_in_an_older_build() {
    #[derive(serde::Deserialize)]
    struct OldStamp {
        not_modelled: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct Old {
        rows: Vec<(String, String)>,
        invalid: Option<String>,
        data_warnings: Vec<String>,
        cost_model: Option<OldStamp>,
        source_label: Option<String>,
    }
    let kept = new_document();
    let json = serde_json::to_string(&kept).unwrap();
    let packed = rmp_serde::to_vec_named(&kept).unwrap();
    for old in [
        serde_json::from_str::<Old>(&json).unwrap(),
        rmp_serde::from_slice::<Old>(&packed).unwrap(),
    ] {
        assert_eq!(old.rows.len(), kept.rows.len());
        assert_eq!(old.invalid, kept.invalid);
        assert_eq!(old.source_label, kept.source_label);
        assert_eq!(old.data_warnings, ["BTCUSDT: a gap"]);
        assert_eq!(old.cost_model.map(|stamp| stamp.not_modelled), Some(vec!["a residual".into()]));
    }
}

/// **A search's rows: the document is the protocol-9 row, and the wire names its overrides once** (P2): a row as an
/// older build wrote it (`OldRow`, the protocol-9 `ParamscanRowSummaryWire`'s copy) encodes to the very bytes of a
/// [`ParamscanRowSummaryDocument`], JSON and named msgpack alike, so every kept answer and reads' document on disk
/// reads; document → wire sends the first row's names once and each row's values by position, wire → document names
/// them back; and a page whose rows name other parameters is refused, never sent under the first row's names.
#[test]
fn a_searchs_rows_cross_by_axes_and_come_back_named() {
    #[derive(Serialize)]
    struct OldRow {
        overrides: Vec<(String, ParamValue)>,
        report: Option<TradingResultsTable>,
        error: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        score: Option<f64>,
    }
    let pairs = |fast: i64| {
        vec![("fast".to_string(), ParamValue::Int(fast)), ("on".into(), ParamValue::Bool(true))]
    };
    let old = [
        OldRow { overrides: pairs(5), report: None, error: None, score: Some(1.5) },
        OldRow {
            overrides: pairs(10),
            report: None,
            error: Some("strategy: no bars".into()),
            score: None,
        },
    ];
    let rows: Vec<ParamscanRowSummaryDocument> =
        serde_json::from_str(&serde_json::to_string(&old).unwrap()).expect("an old row reads");
    assert_eq!(serde_json::to_string(&rows).unwrap(), serde_json::to_string(&old).unwrap());
    assert_eq!(rmp_serde::to_vec_named(&rows).unwrap(), rmp_serde::to_vec_named(&old).unwrap());

    let (axes, wire) = rows_by_axes(&rows).expect("one name list");
    assert_eq!(axes, ["fast", "on"]);
    assert_eq!(wire[1].values, [ParamValue::Int(10), ParamValue::Bool(true)]);
    assert_eq!(
        serde_json::to_string(&wire[0]).unwrap(),
        r#"{"values":[5,true],"report":null,"error":null,"score":1.5}"#
    );
    let back: Vec<_> = wire.iter().map(|row| row.to_document(&axes)).collect();
    assert_eq!(back, rows, "named back as they were");
    assert_eq!(rows_by_axes(&[]).expect("no row"), (Vec::new(), Vec::new()));

    let mut mixed = rows.clone();
    mixed[1].overrides.swap(0, 1);
    assert_eq!(rows_by_axes(&mixed), Err(RefusalBacktesthub::ScanAxesMixed { row: 1 }));
    mixed[1].overrides.pop();
    assert_eq!(rows_by_axes(&mixed), Err(RefusalBacktesthub::ScanAxesMixed { row: 1 }));
}
