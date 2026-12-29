use std::time::Instant;

use vike_analytics::TradingRecord;
use vike_analytics::paramscan::{ParamscanReport, ParamscanRow, RankBy, RankMetric};
use vike_analytics::permutation::PermutationTestReport;
use vike_analytics::record::{TradingRecordSimulator, TradingRecordSource};
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::{CombinatorialWalkforwardReport, WalkforwardResults};
use vike_hub_protocol::frame::{BodyCodec, MAX_FRAME_LEN, decode_body, encode_reply};
use vike_model::params::ParamValue;
use vike_model::{OrderDrop, Trade};

use super::*;
use crate::json_nan::read;
use crate::report::{BacktestReportWire, ReportKindWire, ReportWire};
use crate::summary::{CurvePageWire, RunSummaryWire, TradesPageWire, summarize};
use crate::wire_studio::TradingRecordWire;

const FIRST_BAR_MS: i64 = 1_733_011_200_000;
const BAR_MS: i64 = 900_000;

/// A seeded walk whose values carry every digit a real equity does, a flat step every seventh (ties).
fn walk(n: usize) -> Vec<f64> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut equity = 10_000.0;
    (0..n)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            if !i.is_multiple_of(7) {
                equity *= 1.0 + ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.006;
            }
            equity
        })
        .collect()
}

fn trade(i: usize) -> Trade {
    let entry = 96_515.51 + i as f64 * 1.375_25;
    Trade {
        entry_price: entry,
        exit_price: entry * 1.003_141_59,
        size: 1.0,
        pnl: entry * 0.003_141_59 - 193.65,
        commissions: 193.654_321,
        entry_timestamp: FIRST_BAR_MS + (i as i64) * 30 * BAR_MS,
        exit_timestamp: FIRST_BAR_MS + (i as i64) * 30 * BAR_MS + 7 * BAR_MS,
        symbol: "BTCUSDT".to_string(),
        mae: 0.012_345_678,
        mfe: 0.023_456_789,
        is_long: !i.is_multiple_of(3),
    }
}

/// The JOAT run's refusals in shape (1,530 rows over 1,386 distinct reasons, each naming its quantity): the spot sell
/// rule's typed refusal (`execution.risk.cash_oversell`) with its figures.
fn joat_refusals() -> Vec<(OrderDrop, u64)> {
    let oversell =
        vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"execution.risk.cash_oversell"));
    (0..1_530u64)
        .map(|i| {
            let qty = vike_errors::ParamValue::Float((i % 1_386) as f64 * 0.000_1);
            let code =
                vike_errors::ErrorCode::of(oversell, [vike_errors::ParamValue::Float(0.0), qty]);
            let drop = OrderDrop {
                symbol: if i % 2 == 0 { "BTCUSDT" } else { "ETHUSDT" }.into(),
                reason: vike_errors::KeptError::from(code),
                size: i as f64 * 0.000_1,
                weight: 1.0,
            };
            (drop, 1 + i % 3)
        })
        .collect()
}

/// A whole answer of the JOAT run's shape: 66,786 steps, 400 trades, its refusals.
fn joat_whole_answer() -> TradingRecordWire {
    let equity_curve = walk(66_786);
    TradingRecordWire {
        final_equity: *equity_curve.last().unwrap(),
        equity_timestamp: (0..equity_curve.len() as i64)
            .map(|i| FIRST_BAR_MS + i * BAR_MS)
            .collect(),
        equity_curve,
        n_trades: 400,
        per_symbol_pnl: vec![("BTCUSDT".to_string(), -10_611.989), ("ETHUSDT".to_string(), 0.0)],
        trades: (0..400).map(trade).collect(),
        refused_orders: joat_refusals(),
        ..TradingRecordWire::default()
    }
}

/// A long run's `TradingResults`: 20,000 steps, 400 trades, the JOAT refusals.
fn long_results(name: &str) -> TradingResults {
    let equity_curve = walk(20_000);
    let record = TradingRecord {
        final_equity: *equity_curve.last().unwrap(),
        equity_timestamp: (0..20_000).map(|i| FIRST_BAR_MS + i * BAR_MS).collect(),
        equity_curve,
        trades: (0..400).map(trade).collect(),
        n_trades: 400,
        source: TradingRecordSource::Backtest(TradingRecordSimulator {
            dropped: joat_refusals().into_iter().map(|(drop, _)| drop).collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    TradingResults::from_record(Some(name.to_string()), &record, 35_040.0)
}

/// A parameter scan's whole report: `points` rows best first, each its overrides and its own results, its last row
/// unrankable (a NaN score, `null` in its document).
fn sweep_report(points: usize) -> ParamscanReport {
    let base = long_results("scan");
    let rows = (0..points)
        .map(|i| ParamscanRow {
            overrides: vec![
                ("fast".to_string(), ParamValue::Int(5 + i as i64)),
                ("slow".to_string(), ParamValue::Int(50)),
            ],
            report: Some(TradingResults { sharpe: base.sharpe + i as f64 * 0.01, ..base.clone() }),
            error: None,
            score: Some(if i + 1 == points { f64::NAN } else { 2.0 - i as f64 * 0.01 }),
        })
        .collect();
    ParamscanReport {
        rows,
        rank_by: RankBy::Metric(RankMetric::TotalReturn),
        summary: None,
        account_currency: None,
        engine: Default::default(),
        strategy_file: "scan.rhai".to_string(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        overfit: None,
    }
}

/// A saved study run's report: `metrics` fold scores (the first NaN), three artifacts and a manifest.
fn study_report(metrics: usize) -> crate::study::WireStudyReport {
    use crate::study::WireStudyArtifact;
    let metrics: Vec<(String, f64)> = (0..metrics)
        .map(|i| {
            let value = if i == 0 { f64::NAN } else { 0.5 + i as f64 / 7.0 };
            (format!("fold_{i}_score"), value)
        })
        .collect();
    crate::study::WireStudyReport {
        run_id: Some("1763424000-1".to_string()),
        dir: Some("/srv/runs/1763424000-1".to_string()),
        manifest: Some(serde_json::json!({
            "kind": "study", "produced_by": "vike-backend backtesthub",
            "started_at": "2026-11-18T00:00:00Z", "finished_at": "2026-11-18T00:00:09Z",
        })),
        not_saved: None,
        study: "cohort".to_string(),
        report: crate::report::ReportWire::study(&metrics),
        artifacts: ["fold_scores.csv", "model.onnx", "notes.md"]
            .map(|name| WireStudyArtifact { name: name.to_string(), bytes: 4_096 })
            .to_vec(),
    }
}

/// A run's results that measured nothing (a NaN Sharpe and win rate, `null` in their document).
fn flat_results() -> TradingResults {
    TradingResults { sharpe: f64::NAN, win_rate: f64::NAN, ..long_results("flat") }
}

/// A stitched walk of two short curves, one sample NaN.
fn walk_results() -> WalkforwardResults {
    WalkforwardResults {
        steps: Vec::new(),
        overall: flat_results(),
        equity_curve: vec![10_000.0, f64::NAN, 10_250.5],
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.5,
        account_currency: None,
        engine: Default::default(),
    }
}

/// Every whole report kind (`crate::report::ReportKindWire`'s rows but a study's), each with a non-finite number.
fn every_whole_report() -> Vec<(&'static str, Response)> {
    let whole = ReportKindWire::into_report;
    let backtest = BacktestReportWire {
        results: flat_results(),
        forecasts: Some(vike_runs::RunForecasts { source_len: 3, ..Default::default() }),
        trade_ledger: None,
        series: None,
    };
    let permutation = PermutationTestReport {
        trained: true,
        seed: 7,
        real_score: 1.25,
        real_params: Some(vec![("fast".to_string(), ParamValue::Int(5))]),
        permuted_scores: vec![0.5, f64::NAN, 1.5],
        at_or_above: 2,
        p_value: 0.75,
        data_warnings: vec![vike_analytics::record::DataWarning::words_only("a gap".to_string())],
        strategy_file: "a.rhai".to_string(),
        strategy_sha256: "ab".to_string(),
    };
    let combinatorial = CombinatorialWalkforwardReport {
        groups: 4,
        test_groups: 2,
        embargo_bars: 0,
        splits: 6,
        equity_curve_stride: 1,
        equity_curve_len: 3,
        paths: vec![walk_results(), walk_results()],
    };
    let plan = crate::test_support::explained_data_plan();
    vec![
        ("Report", Response::Report(whole(ReportKindWire::Backtest(Box::new(backtest))))),
        ("Report", Response::Report(whole(ReportKindWire::DataPlan(Box::new(plan))))),
        (
            "ParamscanReport",
            Response::ParamscanReport(whole(ReportKindWire::Paramscan(Box::new(sweep_report(3))))),
        ),
        (
            "WalkforwardReport",
            Response::WalkforwardReport(whole(ReportKindWire::Walkforward(Box::new(
                walk_results(),
            )))),
        ),
        (
            "CombinatorialWalkforwardReport",
            Response::CombinatorialWalkforwardReport(whole(
                ReportKindWire::CombinatorialWalkforward(Box::new(combinatorial)),
            )),
        ),
        (
            "PermutationReport",
            Response::PermutationReport(whole(ReportKindWire::Permutation(Box::new(permutation)))),
        ),
    ]
}

/// A whole report variant's tag.
fn tag_of(response: &Response) -> &'static str {
    match response {
        Response::Report(_) => "Report",
        Response::ParamscanReport(_) => "ParamscanReport",
        Response::WalkforwardReport(_) => "WalkforwardReport",
        Response::CombinatorialWalkforwardReport(_) => "CombinatorialWalkforwardReport",
        Response::PermutationReport(_) => "PermutationReport",
        _ => "another",
    }
}

/// A whole report variant's typed report, or `None` for any other response.
fn report_of(response: &Response) -> Option<&ReportWire> {
    match response {
        Response::Report(report)
        | Response::ParamscanReport(report)
        | Response::WalkforwardReport(report)
        | Response::CombinatorialWalkforwardReport(report)
        | Response::PermutationReport(report) => Some(report),
        _ => None,
    }
}

/// A reply's body as the backtesthub writes it ([`write_reply`]), its length prefix off.
fn reply_body(codec: BodyCodec, response: &Response) -> Vec<u8> {
    let mut frame = Vec::new();
    write_reply(&mut frame, codec, response).expect("encodes");
    frame.split_off(4)
}

/// **A whole report crosses every codec typed, and its document is the very text it crossed as before**
/// (backtesthub protocol 10's step V7): for every kind, each with a non-finite number, the body in JSON, plain msgpack
/// and LZ4 reads back as the same variant whose document ([`ReportWire::whole_text`]) is the sent report's, byte for
/// byte; msgpack keeps every number to the bit, and JSON, which writes a NaN as `null`, reads that `null` back as NaN
/// (`crate::json_nan`) where it would refuse the frame. A kept answer's text reads back typed into that same text (a
/// data plan is never kept).
/// MUTATION PROOF: drop `ReportWire::kind`'s `deserialize_with` and the JSON frame of every kind with a NaN fails to
/// decode.
#[test]
fn a_whole_report_crosses_every_codec_typed_and_keeps_its_document() {
    for (tag, response) in every_whole_report() {
        let sent = report_of(&response).expect("a whole report");
        let document = sent.whole_text().expect("a document");
        for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
            let body = reply_body(codec, &response);
            let back: Response =
                decode_body(&body).unwrap_or_else(|e| panic!("{tag} {codec:?}: {e}"));
            let got = report_of(&back).expect("the same variant");
            assert_eq!(tag_of(&back), tag, "{codec:?}");
            assert_eq!(got.whole_text().unwrap(), document, "{tag} {codec:?}: the very document");
            // Its msgpack again (a field `#[serde(skip)]` leaves out, the results' `source`, crosses no codec).
            if codec != BodyCodec::Json {
                let bytes = |report: &ReportWire| rmp_serde::to_vec_named(report).unwrap();
                assert_eq!(bytes(got), bytes(sent), "{tag} {codec:?}: every number to the bit");
            }
        }
        let kept = match &sent.kind {
            ReportKindWire::Backtest(_) => ReportKindWire::Backtest(Box::new(
                BacktestReportWire::read_document(&document).unwrap(),
            )),
            // A plan is answered afresh each time, never kept: no kept text reads back into one.
            ReportKindWire::DataPlan(_) => continue,
            ReportKindWire::Paramscan(_) => {
                ReportKindWire::Paramscan(Box::new(read(&document).unwrap()))
            }
            ReportKindWire::Walkforward(_) => {
                ReportKindWire::Walkforward(Box::new(read(&document).unwrap()))
            }
            ReportKindWire::CombinatorialWalkforward(_) => {
                ReportKindWire::CombinatorialWalkforward(Box::new(read(&document).unwrap()))
            }
            ReportKindWire::Permutation(_) => {
                ReportKindWire::Permutation(Box::new(read(&document).unwrap()))
            }
            ReportKindWire::Study => unreachable!("no study here"),
        };
        assert_eq!(
            kept.into_report().whole_text().unwrap(),
            document,
            "{tag}: a kept text reads back into itself"
        );
    }
}

/// **A reply past the frame cap is answered as its refusal**, in every codec, naming the reply's size there and the
/// cap: nothing could carry the reply, and before, its write failed and the client read a closed connection.
#[test]
fn a_reply_past_the_frame_cap_is_answered_as_its_refusal() {
    let cap = u64::from(MAX_FRAME_LEN);
    let huge = Response::Error("x".repeat(MAX_FRAME_LEN as usize));
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let Ok(Response::Refused(refusal)) = decode_body::<Response>(&reply_body(codec, &huge))
        else {
            panic!("{codec:?}: no refusal in the reply's place");
        };
        assert_eq!(refusal.id, "backtest.run.answer_too_large", "{codec:?}");
        let bytes = refusal
            .text
            .strip_prefix("the run's answer is ")
            .and_then(|rest| rest.split(' ').next().and_then(|bytes| bytes.parse::<u64>().ok()));
        assert!(bytes.is_some_and(|bytes| bytes > cap), "{codec:?}: {}", refusal.text);
        assert!(
            refusal.text.contains(&format!("more than the {cap} one answer")),
            "{}",
            refusal.text
        );
    }
}

/// The typed columns' wire: a curve page's floats and times are one column each, and a trades page writes its
/// records' keys once, shorter than the same page's JSON.
#[test]
fn columns_write_a_curve_once_and_a_tables_keys_once() {
    let stamps: Vec<i64> = (0..1_000).map(|i| FIRST_BAR_MS + i * BAR_MS).collect();
    let curve = Response::CurvePage(CurvePageWire::of(&walk(1_000), &stamps, 0, 1_000));
    let body = reply_body(BodyCodec::Msgpack, &curve);
    assert!(body.len() < 1_000 * 16 + 128, "two columns of eight bytes a value: {}", body.len());
    let trades: Vec<Trade> = (0..200).map(trade).collect();
    let page = Response::TradesPage(TradesPageWire::of(&trades, 0, 200));
    let body = reply_body(BodyCodec::Msgpack, &page);
    let keys = body.windows(b"entry_price".len()).filter(|w| *w == b"entry_price").count();
    assert_eq!(keys, 1, "a table's key crosses once");
    let json = reply_body(BodyCodec::Json, &page);
    assert!(body.len() * 2 < json.len(), "{} against {}", body.len(), json.len());
}

/// A garbled column, or a table whose columns do not line up, is refused by [`table`], never read short.
#[test]
fn a_garbled_column_is_refused() {
    #[derive(serde::Deserialize)]
    struct Rows {
        #[serde(with = "table")]
        rows: Vec<i64>,
    }
    let read = |payload: &[u8]| {
        let mut body = vec![0x81, 0xa4];
        body.extend_from_slice(b"rows");
        body.extend_from_slice(payload);
        rmp_serde::from_slice::<Rows>(&body).map(|rows| rows.rows)
    };
    assert_eq!(read(&[0x92, 1, 2]).expect("a plain list reads"), vec![1, 2]);
    assert!(read(&[0x91, 0xc4, 0x03, F64_COLUMN, 1, 2]).is_err(), "a float column of three bytes");
    assert!(read(&[0x91, 0xc4, 0x01, 9]).is_err(), "an unknown head");
    // [TABLE, ["a"], [1, 2], [3]]: two columns for one key.
    assert!(
        read(&[0x94, 0xc4, 0x01, TABLE, 0x91, 0xa1, b'a', 0x92, 1, 2, 0x91, 3]).is_err(),
        "misaligned"
    );
    // [ROWS, [1, 2], [3]]: columns of two lengths.
    assert!(read(&[0x93, 0xc4, 0x01, ROWS, 0x92, 1, 2, 0x91, 3]).is_err(), "misaligned rows");
    // [1, TABLE]: a head inside a list.
    assert!(read(&[0x92, 1, 0xc4, 0x01, TABLE]).is_err(), "a head inside a list");
}

/// The typed columns: a curve page, the whole answer and a trades page read back to the bit through msgpack (the
/// sandbox pipe's and a msgpack reply's form), and their JSON is today's.
#[test]
fn the_typed_columns_read_back_to_the_bit_and_keep_their_json() {
    let page = CurvePageWire {
        total: 3,
        page: 0,
        page_size: 3,
        equity: vec![1.0, -0.0, f64::NAN],
        timestamp: vec![i64::MIN, 0, i64::MAX],
    };
    let back: CurvePageWire =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&page).unwrap()).unwrap();
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back.equity), bits(&page.equity));
    assert_eq!(back.timestamp, page.timestamp);
    assert_eq!(
        serde_json::to_string(&CurvePageWire {
            equity: vec![1.0, 2.5],
            timestamp: vec![1, 2],
            ..page
        })
        .unwrap(),
        "{\"total\":3,\"page\":0,\"page_size\":3,\"equity\":[1.0,2.5],\"timestamp\":[1,2]}"
    );
    let whole = joat_whole_answer();
    let back: TradingRecordWire =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&whole).unwrap()).unwrap();
    assert_eq!(back, whole);
    let trades = TradesPageWire::of(&whole.trades, 0, 200);
    let back: TradesPageWire =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&trades).unwrap()).unwrap();
    assert_eq!(back, trades);
    let summary = summarize(whole, 35_040.0, &|_| None).0.to_wire();
    let back: RunSummaryWire =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&summary).unwrap()).unwrap();
    // JSON, not `==`: the results' `source` and `period` are `#[serde(skip)]`, lost by either codec alike.
    assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&summary).unwrap());
    assert_eq!(
        bits(&back.curve.iter().map(|p| p.1).collect::<Vec<_>>()),
        bits(&summary.curve.iter().map(|p| p.1).collect::<Vec<_>>())
    );
}

/// **The JSON path and the msgpack path read the same summary and print the same `--json`**: the JOAT-shaped
/// summary decoded from a JSON frame and from a msgpack one (plain and LZ4) is one value, and
/// `serde_json::to_string` of it (what `vike-trader backtest run --json` prints) is one string.
#[test]
fn the_json_path_and_the_msgpack_path_read_one_summary() {
    let summary = summarize(joat_whole_answer(), 35_040.0, &|_| None).0.to_wire();
    let response = Response::RunSummary(Box::new(summary));
    let json: Response = decode_body(&reply_body(BodyCodec::Json, &response)).unwrap();
    for codec in [BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let msgpack: Response = decode_body(&reply_body(codec, &response)).unwrap();
        let (Response::RunSummary(a), Response::RunSummary(b)) = (&json, &msgpack) else {
            panic!("a summary")
        };
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{codec:?}");
        assert_eq!(serde_json::to_string(a).unwrap(), serde_json::to_string(b).unwrap());
    }
}

/// The median of `runs` timings of `work`, in microseconds.
fn median_micros(runs: usize, mut work: impl FnMut()) -> u128 {
    let mut took: Vec<u128> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            work();
            start.elapsed().as_micros()
        })
        .collect();
    took.sort_unstable();
    took[runs / 2]
}

/// **Bytes and time, before and after** (run on a lane with `--ignored --nocapture`, release): each message's JSON
/// frame (today) against its msgpack and LZ4 bodies, and the encode-and-decode time of each, the median of 15.
#[test]
#[ignore = "a measurement: prints bytes and times, asserts only that every form reads back"]
fn bytes_and_time_before_and_after() {
    let (document, _) = summarize(joat_whole_answer(), 35_040.0, &|_| None);
    // Protocol 10's step (the typed-plane spec's P1, P5, P7): the summary as protocol 9 sent it (its document, the
    // words and the rendered rows) against the wire's, in each codec.
    eprintln!("| JOAT summary | codec | protocol 9 (document) bytes | protocol 10 (wire) bytes |");
    eprintln!("|---|---|---|---|");
    #[derive(serde::Serialize)]
    enum Protocol9<'a> {
        RunSummary(&'a crate::document::RunSummaryDocument),
    }
    let summary = document.to_wire();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let before = encode_reply(codec, &Protocol9::RunSummary(&document)).unwrap();
        let after = encode_reply(codec, &Response::RunSummary(Box::new(summary.clone()))).unwrap();
        eprintln!("| JOAT summary | {codec:?} | {} | {} |", before.len() - 4, after.len() - 4);
    }
    // V2's step (P2): a 50-point search's page (`fast` 5..14 × `slow` 20..60, each row its metric table) as protocol 9
    // sent it, each row its overrides by name (the document's rows), against the wire's names once and values a row.
    #[derive(serde::Serialize)]
    struct Protocol9Page {
        total: usize,
        page: usize,
        page_size: usize,
        #[serde(with = "crate::msgpack_body::table")]
        rows: Vec<crate::document::ParamscanRowSummaryDocument>,
    }
    #[derive(serde::Serialize)]
    enum Protocol9Rows {
        ParamscanRows(Protocol9Page),
    }
    let table = vike_analytics::TradingResultsTable::from_report(&long_results("point"));
    let rows: Vec<crate::document::ParamscanRowSummaryDocument> = (5..15)
        .flat_map(|fast| [20, 30, 40, 50, 60].map(|slow| (fast, slow)))
        .map(|(fast, slow)| crate::document::ParamscanRowSummaryDocument {
            overrides: vec![
                ("fast".to_string(), vike_model::params::ParamValue::Int(fast)),
                ("slow".to_string(), vike_model::params::ParamValue::Int(slow)),
            ],
            report: Some(table.clone()),
            error: None,
            score: None,
            trade_size: None,
        })
        .collect();
    let page = crate::summary::ParamscanRowsPageWire::of(&rows, 0, 0).expect("one name list");
    let old =
        Protocol9Rows::ParamscanRows(Protocol9Page { total: 50, page: 0, page_size: 1000, rows });
    eprintln!(
        "| 50-point search page | codec | protocol 9 (by name) bytes | protocol 10 (axes) bytes |"
    );
    eprintln!("|---|---|---|---|");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let before = encode_reply(codec, &old).unwrap();
        let after = encode_reply(codec, &Response::ParamscanRows(page.clone())).unwrap();
        let back: Response = decode_body(&after[4..]).unwrap();
        assert!(
            matches!(&back, Response::ParamscanRows(read) if read.axes == page.axes),
            "{codec:?}"
        );
        eprintln!(
            "| 50-point search page | {codec:?} | {} | {} |",
            before.len() - 4,
            after.len() - 4
        );
    }
    // V4's step (P8): one 64 KiB page of a saved run's binary file (a network's `model.onnx`, incompressible) as
    // protocol 9 sent it, base64 text under `data_base64`, against the wire's bytes (`bin` in msgpack).
    #[derive(serde::Serialize)]
    struct Protocol9Artifact {
        run_id: String,
        file: String,
        offset: u64,
        total: u64,
        data_base64: String,
    }
    #[derive(serde::Serialize)]
    enum Protocol9Artifacts {
        RunArtifact(Protocol9Artifact),
    }
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let bytes: Vec<u8> = (0..crate::study::RUN_ARTIFACT_PAGE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[7]
        })
        .collect();
    let artifact =
        crate::study::WireRunArtifact::of("1763424000-1", "model.onnx", 0, 1 << 20, &bytes);
    let old = Protocol9Artifacts::RunArtifact(Protocol9Artifact {
        run_id: artifact.run_id.clone(),
        file: artifact.file.clone(),
        offset: 0,
        total: artifact.total,
        data_base64: {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        },
    });
    eprintln!(
        "| 64 KiB artifact page | codec | protocol 9 (base64) bytes | protocol 10 (bin) bytes |"
    );
    eprintln!("|---|---|---|---|");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let before = encode_reply(codec, &old).unwrap();
        let after = encode_reply(codec, &Response::RunArtifact(artifact.clone())).unwrap();
        let back: Response = decode_body(&after[4..]).unwrap();
        assert!(matches!(&back, Response::RunArtifact(read) if read.data == bytes), "{codec:?}");
        eprintln!(
            "| 64 KiB artifact page | {codec:?} | {} | {} |",
            before.len() - 4,
            after.len() - 4
        );
    }
    // V5's step (P3): a saved study run's report, 40 metrics (one NaN) and three artifacts, as protocol 9 sent it (its
    // document's JSON text, written at the daemon and parsed at the client) against the typed body (rendered at the
    // client into the same document).
    let study = study_report(40);
    let document = study.to_document(&|_| None);
    #[derive(serde::Serialize)]
    enum Protocol9Study {
        StudyReport(String),
    }
    eprintln!(
        "| study report | codec | protocol 9 (text) bytes | µs | protocol 10 (typed) bytes | µs |"
    );
    eprintln!("|---|---|---|---|---|---|");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let before = || {
            let text = serde_json::to_string(&document).unwrap();
            encode_reply(codec, &Protocol9Study::StudyReport(text)).unwrap()
        };
        let read_before = |body: &[u8]| {
            let tagged: std::collections::BTreeMap<String, String> =
                decode_body(&body[4..]).unwrap();
            let text = tagged.values().next().expect("one variant");
            serde_json::from_str::<crate::document::StudyReportDocument>(text).unwrap()
        };
        let after = || reply_body(codec, &Response::StudyReport(Box::new(study.clone())));
        let read_after = |body: &[u8]| match decode_body::<Response>(body).unwrap() {
            Response::StudyReport(report) => report.to_document(&|_| None),
            other => panic!("{other:?}"),
        };
        assert_eq!(read_before(&before()), document);
        assert_eq!(read_after(&after()), document, "{codec:?}: the same document");
        let before_micros = median_micros(15, || {
            std::hint::black_box(read_before(&before()));
        });
        let after_micros = median_micros(15, || {
            std::hint::black_box(read_after(&after()));
        });
        eprintln!(
            "| study report | {codec:?} | {} | {before_micros} | {} | {after_micros} |",
            before().len() - 4,
            after().len()
        );
    }
    // V7's step: a whole report as protocol 10 sent it until then (the JSON text the server made, in one string)
    // against the typed body (whose document the client writes: the same text).
    #[derive(serde::Serialize)]
    enum Protocol9Text {
        Report(String),
        ParamscanReport(String),
    }
    let whole = ReportKindWire::into_report;
    let long = whole(ReportKindWire::Backtest(Box::new(BacktestReportWire {
        results: long_results("long"),
        forecasts: None,
        trade_ledger: None,
        series: None,
    })));
    let sweep = whole(ReportKindWire::Paramscan(Box::new(sweep_report(40))));
    let reports = [
        (
            "long report (Report)",
            Response::Report(long.clone()),
            Protocol9Text::Report(long.whole_text().unwrap()),
        ),
        (
            "40-point sweep (ParamscanReport)",
            Response::ParamscanReport(sweep.clone()),
            Protocol9Text::ParamscanReport(sweep.whole_text().unwrap()),
        ),
    ];
    eprintln!("| whole report | codec | text bytes | µs | typed bytes | µs |");
    eprintln!("|---|---|---|---|---|---|");
    for (name, typed, text) in &reports {
        let document = report_of(typed).unwrap().whole_text().unwrap();
        for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
            let read_text = |body: &[u8]| {
                let tagged: std::collections::BTreeMap<String, String> = decode_body(body).unwrap();
                tagged.into_values().next().expect("one variant")
            };
            let read_typed = |body: &[u8]| {
                report_of(&decode_body::<Response>(body).unwrap()).unwrap().whole_text().unwrap()
            };
            let (before, after) = (encode_reply(codec, text).unwrap(), reply_body(codec, typed));
            assert_eq!(read_text(&before[4..]), document);
            assert_eq!(read_typed(&after), document, "{name} {codec:?}: the same document");
            let before_micros = median_micros(15, || {
                std::hint::black_box(read_text(&encode_reply(codec, text).unwrap()[4..]));
            });
            let after_micros = median_micros(15, || {
                std::hint::black_box(read_typed(&reply_body(codec, typed)));
            });
            eprintln!(
                "| {name} | {codec:?} | {} | {before_micros} | {} | {after_micros} |",
                before.len() - 4,
                after.len()
            );
        }
    }
    let page = CurvePageWire::of(&walk(263_000), &(0..263_000).collect::<Vec<i64>>(), 0, 263_000);
    let messages = [
        ("JOAT summary (RunSummary)", Response::RunSummary(Box::new(summary))),
        ("JOAT whole answer (RunResult)", Response::RunResult(Box::new(joat_whole_answer()))),
        ("263k-step curve page (CurvePage)", Response::CurvePage(page)),
    ];
    eprintln!("| message | codec | bytes | encode+decode µs |");
    eprintln!("|---|---|---|---|");
    for (name, response) in &messages {
        for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
            let body = reply_body(codec, response);
            let back: Response = decode_body(&body).unwrap();
            assert_eq!(
                serde_json::to_string(&back).unwrap(),
                serde_json::to_string(response).unwrap(),
                "{name} reads back in {codec:?}"
            );
            let micros = median_micros(15, || {
                std::hint::black_box(
                    decode_body::<Response>(&reply_body(codec, response)).unwrap(),
                );
            });
            eprintln!("| {name} | {codec:?} | {} | {micros} |", body.len());
        }
    }
}
