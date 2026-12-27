//! The equity series and the trade ledger: decimation, the round trip, and the write ordering.

use super::*;
use std::assert_matches;

/// Under the cap nothing is touched: a stride of `1` is the claim "this is the whole curve",
/// and a reader keys on it to know whether a statistic recomputed from the file is exact.
#[test]
fn a_curve_that_fits_under_the_cap_is_kept_whole_at_stride_one() {
    let samples: Vec<f64> = (0..100).map(f64::from).collect();

    let (kept, stride) = decimate(&samples, 1_000);

    assert_eq!(kept, samples, "nothing may be dropped under the cap");
    assert_eq!(stride, 1, "stride 1 IS the exactness claim");
}

/// The bound is the whole point: a curve far over the cap comes back bounded, and the stride
/// says by how much it was thinned.
#[test]
fn a_curve_over_the_cap_is_thinned_to_the_cap_and_says_by_how_much() {
    let samples: Vec<u32> = (0..100_000).collect();

    let (kept, stride) = decimate(&samples, 1_000);

    assert!(stride > 1, "a thinned curve must not claim stride 1");
    assert!(
        kept.len() <= 1_001,
        "the cap is soft by exactly one — the appended last sample: {}",
        kept.len()
    );
    assert_eq!(kept[0], 0, "the first sample is the run's opening equity");
}

/// The LAST sample is the run's OUTCOME. A decimation that dropped it would make
/// `final_equity` derived from the file disagree with the one in `report.json`, which is the
/// single comparison a reader is most likely to make.
#[test]
fn the_final_sample_survives_a_stride_that_does_not_land_on_it() {
    // 8 samples into a cap of 3 gives stride 3: indices 0, 3, 6 — and 7 is the one that must
    // be appended, because the stride does not land on it.
    let samples: Vec<u32> = (0..8).collect();

    let (kept, stride) = decimate(&samples, 3);

    assert_eq!(stride, 3);
    assert_eq!(*kept.last().unwrap(), 7, "the last sample must survive: {kept:?}");
    assert_eq!(kept, vec![0, 3, 6, 7]);
}

/// A cap of zero is "keep nothing" — the shape a future `--keep-series none` spells — and it
/// reports stride `0` so a reader can tell it apart from an empty run.
#[test]
fn a_cap_of_zero_keeps_nothing_and_says_so_with_stride_zero() {
    let samples: Vec<u32> = (0..10).collect();

    let (kept, stride) = decimate(&samples, 0);

    assert!(kept.is_empty());
    assert_eq!(stride, 0, "stride 0 means NOTHING was kept, not `kept everything`");
}

/// An empty curve is a real run (a slice with no rows), not an error, and it claims exactness.
#[test]
fn an_empty_curve_is_exact_rather_than_thinned() {
    let samples: Vec<f64> = Vec::new();

    let (kept, stride) = decimate(&samples, 1_000);

    assert!(kept.is_empty());
    assert_eq!(stride, 1);
}

fn a_series() -> RunSeries {
    RunSeries {
        schema: SERIES_SCHEMA,
        equity: vec![10_000.0, 10_100.0, 9_950.0],
        equity_timestamp: vec![1_756_000_000_000, 1_756_000_060_000, 1_756_000_120_000],
        per_symbol_equity: vec![("BTCUSDT".to_string(), vec![0.0, 100.0, -50.0])],
        benchmark_equity: Vec::new(),
        stride: 1,
        source_len: 3,
        diagnostics: RunDiagnostics {
            warmup: 20,
            intrabar_both_hit: 1,
            stale_deferrals: 2,
            impact_unpriced: 3,
            session_deferrals: 4,
            below_min_reversals: 5,
            maker_fills: 6,
            taker_fills: 7,
            commissions_paid: 8.5,
            dropped: vec![vike_model::OrderDrop {
                symbol: "BTCUSDT".into(),
                reason: vike_errors::KeptError::from(
                    vike_model::RefusalOrderDenial::OverMaxNotional.error_code(),
                ),
                size: 0.5,
                weight: 1.0,
            }],
            dropped_at: vec![1_756_000_060_000],
        },
    }
}

fn a_trade(pnl: f64) -> vike_model::Trade {
    vike_model::Trade {
        entry_price: 100.0,
        exit_price: 100.0 + pnl,
        size: 1.0,
        pnl,
        commissions: 0.1,
        entry_timestamp: 1_756_000_000_000,
        exit_timestamp: 1_756_000_060_000,
        symbol: "BTCUSDT".to_string(),
        mae: 0.0,
        mfe: pnl.max(0.0),
        is_long: true,
    }
}

/// The whole point of the stage: what the run computed comes BACK, typed, through the reader
/// that lives beside the writer. A blob would have made the schema version meaningless.
#[test]
fn a_written_series_reads_back_with_every_sample_and_every_counter_intact() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let written = a_series();
    let extras = RunExtras { series: Some(&written), ..Default::default() };

    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();
    let back = read_series(&run.path).unwrap();

    assert_eq!(back.schema, SERIES_SCHEMA);
    assert_eq!(back.equity, written.equity);
    assert_eq!(back.equity_timestamp, written.equity_timestamp);
    assert_eq!(back.per_symbol_equity, written.per_symbol_equity);
    assert_eq!(back.stride, 1);
    assert_eq!(back.source_len, 3);
    assert_eq!(back.diagnostics.warmup, 20);
    assert_eq!(back.diagnostics.stale_deferrals, 2);
    assert_eq!(back.diagnostics.dropped.len(), 1);
    assert_eq!(
        back.diagnostics.dropped, written.diagnostics.dropped,
        "the refusal comes back typed"
    );
}

/// A dropped order is written under the four keys a run record always had, in their order: its `reason` the
/// refusal's catalog id (`order.risk.over_max_notional`) and figures, none here.
#[test]
fn a_dropped_order_keeps_its_four_keys_on_disk() {
    assert_eq!(
        serde_json::to_string(&a_series().diagnostics.dropped[0]).unwrap(),
        r#"{"symbol":"BTCUSDT","reason":{"id":11826222945827823338},"size":0.5,"weight":1.0}"#
    );
}

/// **An older build's `series.json` opens** (the owner's yes to the typed drop reason, 2026-12-13): a record written
/// before the reason was typed, its reasons in words (`volume_cap`, the spot law's sentence with its figures), reads
/// back, each drop holding those very words (`vike_model::OrderDrop::words`), and the rest of the record as written.
#[test]
fn an_older_builds_series_reads_back_with_its_words() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let spot = "a spot account cannot sell more than it holds: it has 0, this sells 0.0629; nothing was sent";
    let mut older = serde_json::to_value(a_series()).unwrap();
    older["diagnostics"]["dropped"] = json!([
        { "symbol": "BTCUSDT", "reason": "volume_cap", "size": 0.5, "weight": 1.0 },
        { "symbol": "BTCUSDT", "reason": spot, "size": 0.0629, "weight": 0.0 },
    ]);
    older["diagnostics"]["dropped_at"] = json!([1, 2]);
    let mut results = RunWriter::create_in(&run.path).unwrap();
    results
        .section(SERIES_SECTION, serde_json::to_string_pretty(&older).unwrap().as_bytes())
        .unwrap();
    results.finish_run(&a_manifest(&run.run_id)).unwrap();
    let back = read_series(&run.path).expect("an older build's record reads");
    let words: Vec<Option<&str>> = back.diagnostics.dropped.iter().map(|d| d.words()).collect();
    assert_eq!(words, vec![Some("volume_cap"), Some(spot)]);
    assert_eq!(
        (back.diagnostics.dropped[1].size, back.diagnostics.dropped_at.clone()),
        (0.0629, vec![1, 2])
    );
    assert_eq!(back.equity, a_series().equity);
}

/// **A run saved before the commission rename reads its commissions** (decision 0324: the disk keeps what every older
/// build wrote): its series' `fees_paid` and its trades' `fees`, the keys a build before `33d9a4c562` wrote, read as
/// `commissions_paid` and `commissions`, the values whole.
#[test]
fn a_run_saved_before_the_commission_rename_reads_its_commissions() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let mut series = serde_json::to_value(a_series()).unwrap();
    let diagnostics = series["diagnostics"].as_object_mut().unwrap();
    let paid = diagnostics.remove("commissions_paid").unwrap();
    diagnostics.insert("fees_paid".to_string(), paid);
    let trades = json!({
        "schema": TRADES_SCHEMA,
        "trades": [{
            "entry_price": 100.0, "exit_price": 101.0, "size": 1.0, "pnl": 1.0, "fees": 0.1,
            "entry_timestamp": 1_756_000_000_000_i64, "exit_timestamp": 1_756_000_060_000_i64,
            "symbol": "BTCUSDT", "mae": 0.0, "mfe": 1.0, "is_long": true
        }],
        "source_len": 1
    });
    let mut results = RunWriter::create_in(&run.path).unwrap();
    results.section(SERIES_SECTION, series.to_string().as_bytes()).unwrap();
    results.section(TRADES_SECTION, trades.to_string().as_bytes()).unwrap();
    results.finish_run(&a_manifest(&run.run_id)).unwrap();
    let series = read_series(&run.path).expect("the old series reads");
    assert_eq!(series.diagnostics, a_series().diagnostics, "commissions_paid 8.5 comes through");
    assert_eq!(read_trades(&run.path).expect("the old trades read").trades, vec![a_trade(1.0)]);
}

/// **A run record with a refused order of a non-finite size reads back**: JSON writes its NaN and infinity as `null`,
/// `vike_model::OrderDrop` reads them as NaN, and the finite drop and the times beside them come back whole.
#[test]
fn a_run_record_with_a_non_finite_dropped_size_reads_back() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let mut written = a_series();
    let finite = written.diagnostics.dropped[0].clone();
    let sized = |size: f64| vike_model::OrderDrop { size, ..finite.clone() };
    written.diagnostics.dropped = vec![sized(f64::NAN), sized(f64::INFINITY), finite.clone()];
    written.diagnostics.dropped_at = vec![1, 2, 3];
    let extras = RunExtras { series: Some(&written), ..Default::default() };

    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();
    let back = read_series(&run.path).expect("the record reads back");

    let dropped = &back.diagnostics.dropped;
    assert_eq!((dropped[0].size.is_nan(), dropped[1].size.is_nan()), (true, true));
    assert_eq!(dropped[2], finite);
    assert_eq!(back.diagnostics.dropped_at, vec![1, 2, 3]);
}

/// The parallel-vector hazard, refused by an invariant a reader can CHECK rather than by a
/// convention it has to trust: `vike_analytics::metrics::returns` SKIPS zero-denominator steps,
/// so a returns vector is not index-alignable with a timestamp vector — which is exactly why
/// this record persists the CURVE and lets a reader derive returns from it.
#[test]
fn a_series_is_aligned_when_its_timestamps_match_its_samples_or_are_absent() {
    assert!(a_series().is_aligned(), "equal lengths are aligned");

    let untimed = RunSeries { equity_timestamp: Vec::new(), ..a_series() };
    assert!(untimed.is_aligned(), "an untracked-timestamp run is the other valid shape");

    let ragged = RunSeries { equity_timestamp: vec![1, 2], ..a_series() };
    assert!(!ragged.is_aligned(), "two lengths that are neither equal nor empty is not a document");
}

/// A ledger is a PREFIX when it is bounded, never a sample: `source_len` is what tells a reader
/// it is holding part of a ledger rather than all of a short one.
#[test]
fn a_bounded_trade_ledger_says_how_many_trades_the_run_actually_closed() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let written = RunTrades {
        schema: TRADES_SCHEMA,
        trades: vec![a_trade(1.0), a_trade(-2.0)],
        source_len: 900,
    };
    let extras = RunExtras { trades: Some(&written), ..Default::default() };

    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();
    let back = read_trades(&run.path).unwrap();

    assert_eq!(back.trades.len(), 2);
    assert_eq!(back.source_len, 900, "the ledger is a prefix and must say so");
    assert_eq!(back.trades[1].pnl, -2.0);
}

/// A run that kept no series is the ordinary shape of every run written before this stage, and
/// of any producer with no curve. It must read as MISSING — the same distinct answer the
/// manifest's absence already carries — never as a corrupt document.
#[test]
fn a_run_with_no_series_reads_as_missing_rather_than_broken() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    write_run(&run.path, &a_manifest(&run.run_id), &json!({ "sharpe": 1.0 })).unwrap();

    let err = read_series(&run.path).unwrap_err();

    assert_matches!(err, RunReadError::Missing { .. }, "expected Missing, got {err:?}");
    assert!(err.to_string().contains(SERIES_FILE), "the message must name the file: {err}");
}

/// The ONE-TRANSACTION contract, proved rather than asserted in prose: the manifest is the COMPLETION MARKER and lands
/// with every part, so a writer refused before it finishes leaves the run unfinished and NONE of its parts, and a
/// database that cannot be written refuses the whole run.
#[test]
fn a_failure_part_way_leaves_no_part_and_no_manifest() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let series = a_series();
    let mut results = RunWriter::create_in(&run.path).unwrap();
    results.section(SERIES_SECTION, b"{}").unwrap();
    results.begin("left-open").unwrap();
    let err = results.finish_run(&a_manifest(&run.run_id)).unwrap_err();

    assert_matches!(err, RunPersistError::Write { .. }, "expected Write, got {err:?}");
    assert_matches!(read_manifest(&run.path).unwrap_err(), RunReadError::Missing { .. });
    assert_matches!(read_series(&run.path).unwrap_err(), RunReadError::Missing { .. });

    let blocked = root.path().join("blocked.db");
    std::fs::write(&blocked, "no database ".repeat(400)).unwrap();
    let extras = RunExtras { series: Some(&series), ..Default::default() };
    let err = write_run_with(
        &blocked.join("1756000001-1-0"),
        &a_manifest("1756000001-1-0"),
        &json!({}),
        &extras,
    )
    .unwrap_err();
    assert_matches!(err, RunPersistError::Write { .. }, "expected Write, got {err:?}");
    assert_eq!(
        std::fs::read(&blocked).unwrap(),
        "no database ".repeat(400).as_bytes(),
        "a file that is no database is never written over"
    );
}

/// A part cut short (damage the integrity check did not see) is refused in words, never read as a shorter document.
#[test]
fn a_cut_part_is_refused_in_words() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let run = create_run_dir(&runs, 1_756_000_000, None).unwrap();
    let series = a_series();
    let extras = RunExtras { series: Some(&series), ..Default::default() };
    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();
    let held = crate::store::database(&runs, false).unwrap().expect("the database is there");
    held.lock()
        .unwrap()
        .execute(
            "UPDATE part SET bytes = substr(bytes, 1, length(bytes) / 2) WHERE name = ?1",
            [SERIES_SECTION],
        )
        .unwrap();

    let err = read_series(&run.path).unwrap_err();

    assert_matches!(err, RunReadError::Read { .. }, "expected Read, got {err:?}");
    assert!(err.to_string().contains(SERIES_SECTION), "the message names the part: {err}");
}

/// The WHOLE curve (decision 0078's amendment of 2026-11-18) comes back bit for bit through its reader, a NaN and a
/// negative zero included, at sixteen bytes a step; a file cut short is refused in words rather than read as a
/// shorter curve, and a run that kept none answers `Missing`.
#[test]
fn a_whole_equity_curve_reads_back_bit_for_bit_and_a_cut_file_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let written = RunEquityCurve {
        equity: vec![1000.0, 1000.1 + 1e-12, f64::NAN, -0.0, 1e-300],
        timestamp: vec![0, 60_000, 120_000, 180_000, i64::MAX],
    };
    let extras = RunExtras { equity_curve: Some(&written), ..Default::default() };
    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();

    let back = read_equity_curve(&run.path).unwrap();
    let bits = |c: &RunEquityCurve| c.equity.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back), bits(&written));
    assert_eq!(back.timestamp, written.timestamp);
    let bytes = read_section(&run.path, EQUITY_CURVE_SECTION).unwrap();
    assert_eq!(bytes.len(), 24 + 16 * 5);

    let cut =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_002, None).unwrap();
    let mut results = RunWriter::create_in(&cut.path).unwrap();
    results.section(EQUITY_CURVE_SECTION, &bytes[..bytes.len() - 8]).unwrap();
    results.finish_run(&a_manifest(&cut.run_id)).unwrap();
    let err = read_equity_curve(&cut.path).unwrap_err();
    assert_matches!(err, RunReadError::Parse { .. }, "expected Parse, got {err:?}");

    let bare =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_001, None).unwrap();
    write_run(&bare.path, &a_manifest(&bare.run_id), &json!({})).unwrap();
    assert_matches!(read_equity_curve(&bare.path).unwrap_err(), RunReadError::Missing { .. });
}

/// The EVENT LOG a bar run keeps in place of its curve (decision 0078's amendment of 2026-11-19) is written before the
/// completion marker and read back byte for byte; a run that kept none answers `Missing`, the ordinary answer.
#[test]
fn an_equity_log_reads_back_byte_for_byte_and_its_absence_is_ordinary() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let written: Vec<u8> = (0..=255).collect();
    let days: Vec<u8> = (0..=255).rev().collect();
    let extras =
        RunExtras { equity_log: Some(&written), day_stamps: Some(&days), ..Default::default() };
    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();
    assert_eq!(read_equity_log(&run.path).unwrap(), written);
    assert_eq!(read_day_stamps(&run.path).unwrap(), days);
    assert_matches!(read_equity_curve(&run.path).unwrap_err(), RunReadError::Missing { .. });

    let bare =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_001, None).unwrap();
    write_run(&bare.path, &a_manifest(&bare.run_id), &json!({})).unwrap();
    assert_matches!(read_equity_log(&bare.path).unwrap_err(), RunReadError::Missing { .. });
    assert_matches!(read_day_stamps(&bare.path).unwrap_err(), RunReadError::Missing { .. });
}

/// **The trades section keeps every trade a summarized run's reads page, and `trades.json` is its bounded prefix**
/// (decision 0078's amendment of 2026-12-15): a section over [`MAX_TRADES`] reads back as the first [`MAX_TRADES`]
/// with the run's own count, byte for byte the document [`RunTrades`]'s bounded ledger was written as before.
#[test]
fn the_trades_document_is_the_sections_bounded_prefix_byte_for_byte() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let every: Vec<_> = (0..MAX_TRADES + 2).map(|i| a_trade(i as f64 * 0.5 - 7.0)).collect();
    let kept = RunTrades { schema: TRADES_SCHEMA, trades: every.clone(), source_len: every.len() };
    let extras = RunExtras { trades: Some(&kept), ..Default::default() };
    write_run_with(&run.path, &a_manifest(&run.run_id), &json!({}), &extras).unwrap();

    let bounded = RunTrades {
        schema: TRADES_SCHEMA,
        trades: every[..MAX_TRADES].to_vec(),
        source_len: MAX_TRADES + 2,
    };
    let mut before = serde_json::to_string_pretty(&bounded).unwrap();
    before.push('\n');
    assert_eq!(read_document(&run.path, TRADES_FILE).unwrap(), before.as_bytes());
    assert_eq!(read_trades(&run.path).unwrap(), bounded);
    let all: RunTrades =
        serde_json::from_slice(&read_section(&run.path, TRADES_SECTION).unwrap()).unwrap();
    assert_eq!(all.trades.len(), MAX_TRADES + 2, "the section keeps every trade");
}

/// **A backtest's run kept as its ANSWER** ([`write_answered_run`]): `report.json` is made from the answer's text
/// parsed and written again pretty, its keys sorted and a newline, byte for byte what the backtesthub wrote before;
/// the answer itself reads back as it was sent.
#[test]
fn an_answered_runs_report_is_its_answer_pretty_with_its_keys_sorted() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let answer = r#"{"zeta":1,"alpha":{"b":[1.5,null],"a":"x"},"mid":-0.0}"#;
    write_answered_run(&run.path, &a_manifest(&run.run_id), answer, &RunExtras::default()).unwrap();

    let value: serde_json::Value = serde_json::from_str(answer).unwrap();
    let mut before = serde_json::to_string_pretty(&value).unwrap();
    before.push('\n');
    assert_eq!(read_document(&run.path, REPORT_FILE).unwrap(), before.as_bytes());
    assert!(before.find("alpha") < before.find("zeta"), "sorted: {before}");
    assert_eq!(read_section(&run.path, ANSWER_SECTION).unwrap(), answer.as_bytes());
    let bits = held_documents(&run.path);
    assert_ne!(bits & run_document_bit(REPORT_FILE), 0, "an answer is a report");
    assert_eq!(bits & run_document_bit(TRADES_FILE), 0, "and no ledger was kept");
}
