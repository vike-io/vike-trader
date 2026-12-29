use super::*;
use crate::proto::Response;
use crate::wire_studio::TradingRecordWire;

/// No renderer: the stamp's notes keep their ids alone (the tests' summaries carry no stamp).
fn no_words(_: &KeptError) -> Option<String> {
    None
}
use vike_analytics::metrics::max_drawdown;
use vike_analytics::results::TradingResults;
use vike_errors::KeptError;
use vike_model::{OrderDrop, RefusalOrderDenial, RefusalOrderDrop};

/// `denial`'s refusal, as a drop carries it.
fn denied(denial: RefusalOrderDenial) -> KeptError {
    KeptError::from(denial.error_code())
}

/// The spot sell rule's refusal (`execution.risk.cash_oversell`) with nothing held and `qty` sold, as a drop
/// carries it.
fn oversell(qty: f64) -> KeptError {
    let id = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"execution.risk.cash_oversell"));
    let figures = [vike_errors::ParamValue::Float(0.0), vike_errors::ParamValue::Float(qty)];
    KeptError::from(vike_errors::ErrorCode::of(id, figures))
}

/// The row label of a typed refusal's group: its id's number (decision 0078's amendment of 2026-12-13).
fn label(reason: &KeptError) -> String {
    reason.id().0.to_string()
}

/// The 16:43 run's shape (decision 0078's amendment): the "SMA cross" template over binance BTCUSDT
/// 15m on the CI box, 2026-11-16: 66,786 bars from 2024-12-01, 2,194 closed trades.
const BARS: usize = 66_786;
const TRADES: usize = 2_194;
const FIRST_BAR_MS: i64 = 1_733_011_200_000;
const BAR_MS: i64 = 900_000;

/// A deterministic walk whose values carry every digit a real equity does (a seeded LCG, no
/// randomness crate).
fn walk(n: usize, start: f64) -> Vec<f64> {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut v = start;
    (0..n)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let step = ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.006;
            v *= 1.0 + step;
            v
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
        is_long: true,
    }
}

/// A whole answer of the 16:43 run's size.
fn whole_answer() -> TradingRecordWire {
    let equity_curve = walk(BARS, 10_000.0);
    TradingRecordWire {
        final_equity: *equity_curve.last().unwrap(),
        equity_timestamp: (0..BARS as i64).map(|i| FIRST_BAR_MS + i * BAR_MS).collect(),
        equity_curve,
        n_trades: TRADES,
        per_symbol_pnl: vec![("BTCUSDT".to_string(), -10_611.989)],
        trades: (0..TRADES).map(trade).collect(),
        ..TradingRecordWire::default()
    }
}

fn frame_len(response: &Response) -> usize {
    serde_json::to_vec(response).expect("a response encodes").len()
}

/// The owner's measurement, held: the whole answer of the 16:43 run was about 2.8 MB; its summary
/// must stay under 100 KB, in the very frame the backtesthub writes.
#[test]
fn the_sixteen_forty_three_run_answers_in_under_a_hundred_kilobytes() {
    let whole = whole_answer();
    let whole_len = frame_len(&Response::RunResult(Box::new(whole.clone())));
    let (summary, trades) = summarize(whole, 35_040.0, &no_words);
    let summary_len = frame_len(&Response::RunSummary(Box::new(summary.to_wire())));
    eprintln!("whole answer {whole_len} bytes, summary {summary_len} bytes");
    assert!(whole_len > 2_500_000, "the whole answer is the 2.8 MB one: {whole_len}");
    assert!(summary_len < 100_000, "the summary is under 100 KB: {summary_len}");
    assert_eq!(trades.len(), TRADES, "every trade stays with the caller, none on the wire");
    assert_eq!(summary.curve_len, BARS);
    assert!(summary.curve.len() <= CURVE_POINTS + 4, "{}", summary.curve.len());
    assert_eq!(summary.n_trades, TRADES);
}

/// A summary carries the results' ONE label, built from the record with the strategy file attached
/// (`TradingResults::source_label`): the words `vike-trader report run:` heads the same run with. A
/// run whose answer named no file is labelled `(unnamed)`, never left unlabelled.
#[test]
fn a_summary_carries_the_results_label_naming_its_strategy_file() {
    let whole = TradingRecordWire {
        equity_curve: vec![10_000.0, 10_100.0],
        equity_timestamp: vec![FIRST_BAR_MS, FIRST_BAR_MS + BAR_MS],
        final_equity: 10_100.0,
        strategy_file: "trend/momentum.rs".to_string(),
        ..TradingRecordWire::default()
    };
    let (summary, _) = summarize(whole.clone(), 35_040.0, &no_words);
    assert_eq!(
        summary.source_label.as_deref(),
        Some("backtest trend/momentum.rs 2024-12-01 00:00 – 2024-12-01 00:15 UTC")
    );
    let json = serde_json::to_string(&summary).unwrap();
    let label = summary.source_label.unwrap();
    assert!(json.contains(&format!(r#""source_label":"{label}","results":{{"#)), "{json}");

    let unnamed = TradingRecordWire { strategy_file: String::new(), ..whole };
    let (summary, _) = summarize(unnamed, 35_040.0, &no_words);
    assert_eq!(
        summary.source_label.as_deref(),
        Some("backtest (unnamed) 2024-12-01 00:00 – 2024-12-01 00:15 UTC")
    );
}

/// A summary's results name the run's trade size as the whole answer stated it, and a row of a search keeps its point's
/// through the page's wire form; an answer that stated none leaves the field out.
#[test]
fn a_summary_and_a_search_row_carry_the_trade_size_the_answer_stated() {
    let chosen = vike_model::TradeSize::resolve(None, None).expect("the default size");
    let whole = TradingRecordWire {
        equity_curve: vec![10_000.0, 10_100.0],
        final_equity: 10_100.0,
        trade_size: Some(chosen),
        ..TradingRecordWire::default()
    };
    let (summary, _) = summarize(whole.clone(), 35_040.0, &no_words);
    assert_eq!(summary.results.as_ref().and_then(|r| r.trade_size), Some(chosen));
    let wire = summary.to_wire();
    assert_eq!(wire.results.as_ref().and_then(|r| r.trade_size), Some(chosen), "on the wire too");
    let (summary, _) =
        summarize(TradingRecordWire { trade_size: None, ..whole }, 35_040.0, &no_words);
    let json = serde_json::to_string(&summary).unwrap();
    assert!(!json.contains("trade_size"), "{json}");

    let row = crate::document::ParamscanRowSummaryDocument {
        overrides: vec![(
            "size.percent_of_equity".to_string(),
            vike_model::params::ParamValue::Float(5.0),
        )],
        report: None,
        error: None,
        score: None,
        trade_size: Some(chosen),
    };
    let (axes, page) = crate::document::rows_by_axes(std::slice::from_ref(&row)).expect("one grid");
    assert_eq!(page[0].trade_size, Some(chosen));
    assert_eq!(page[0].to_document(&axes), row);
}

/// The results table crosses optionally (the owner's word of 2026-11-19): a summary carrying it decodes to
/// the same bytes, one without it has no `results` key at all, and that frame (an older server's) decodes to
/// a summary without it.
#[test]
fn the_results_table_round_trips_with_and_without_it() {
    let (with, _) = summarize(whole_answer(), 35_040.0, &no_words);
    let table = with.results.as_ref().expect("summarize fills the table");
    assert_eq!(table.n_trades, with.n_trades);
    let json = serde_json::to_string(&with).unwrap();
    let decoded: RunSummaryDocument = serde_json::from_str(&json).unwrap();
    assert!(decoded.results.is_some());
    assert_eq!(serde_json::to_string(&decoded).unwrap(), json, "the same bytes back");

    let without = RunSummaryDocument { results: None, ..with };
    let json = serde_json::to_string(&without).unwrap();
    assert!(!json.contains(r#""results""#), "{json}");
    let decoded: RunSummaryDocument = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.results, None);
    assert_eq!(serde_json::to_string(&decoded).unwrap(), json, "the same bytes back");
}

/// The thinned curve's maximum drawdown is the whole curve's, to the bit, on a walk and on the case
/// a plain per-bucket min/max misses: a peak that is not its bucket's highest point (a higher point
/// later in the same bucket) followed by the trough.
#[test]
fn the_thinned_curve_keeps_the_true_maximum_drawdown() {
    let mut curves = vec![walk(BARS, 10_000.0), walk(5_001, 1.0)];
    let mut tricky = vec![100.0; 4_000];
    tricky[2_000] = 150.0; // the peak
    tricky[2_001] = 60.0; // the trough
    tricky[2_002] = 160.0; // the bucket's highest point, after the trough
    curves.push(tricky);
    for curve in curves {
        let thinned: Vec<f64> =
            downsample(&curve, CURVE_POINTS).into_iter().map(|(_, v)| v).collect();
        assert!(thinned.len() < curve.len());
        assert_eq!(
            max_drawdown(&thinned).to_bits(),
            max_drawdown(&curve).to_bits(),
            "thinned {} of {} points",
            thinned.len(),
            curve.len()
        );
    }
}

/// The thinned curve keeps both ends, the global extremes, and its indices in order.
#[test]
fn the_thinned_curve_keeps_both_ends_and_the_extremes_in_step_order() {
    let curve = walk(BARS, 10_000.0);
    let thinned = downsample(&curve, CURVE_POINTS);
    assert_eq!(thinned.first(), Some(&(0, curve[0])));
    assert_eq!(thinned.last(), Some(&(BARS - 1, curve[BARS - 1])));
    assert!(thinned.windows(2).all(|w| w[0].0 < w[1].0));
    let high = curve.iter().copied().fold(f64::MIN, f64::max);
    let low = curve.iter().copied().fold(f64::MAX, f64::min);
    assert!(thinned.iter().any(|&(_, v)| v == high));
    assert!(thinned.iter().any(|&(_, v)| v == low));
    let short = walk(10, 1.0);
    assert_eq!(downsample(&short, CURVE_POINTS).len(), 10, "a short curve crosses whole");
}

/// Pages cut the trades in close order, the last page short, a page past the end empty, a zero size
/// the default and an oversized one held at the cap.
#[test]
fn trades_page_in_close_order() {
    let trades: Vec<Trade> = (0..TRADES).map(trade).collect();
    let mut seen = Vec::new();
    for page in 0..=TRADES / TRADES_PAGE_SIZE {
        let cut = TradesPageWire::of(&trades, page, TRADES_PAGE_SIZE);
        assert_eq!(cut.total, TRADES);
        assert_eq!(cut.page, page);
        seen.extend(cut.trades);
    }
    assert_eq!(seen, trades, "the pages, joined, are every trade once, in order");
    assert_eq!(TradesPageWire::of(&trades, 10, 200).trades.len(), 194);
    assert!(TradesPageWire::of(&trades, 11, 200).trades.is_empty());
    assert!(TradesPageWire::of(&trades, usize::MAX, 200).trades.is_empty());
    assert_eq!(TradesPageWire::of(&trades, 0, 0).page_size, TRADES_PAGE_SIZE);
    assert_eq!(TradesPageWire::of(&trades, 0, 5_000).trades.len(), TRADES_PAGE_SIZE_MAX);
}

/// **A Studio scan read off a profile search** (the research-cloud plan's row 5.4): each row's numbers are its metric
/// table's, the ones a point's own run summarizes to; a row that FAILED reads INVALID in the search's words; the
/// search's deflated Sharpe and PBO, a non-finite one as none; its saved run, the profile it ran and the best point's
/// cost stamp.
#[test]
fn a_profile_search_reads_as_the_studio_scan() {
    let best = summarize(whole_answer(), 35_040.0, &no_words).0.to_wire();
    let table = best.results.as_ref().map(TradingResultsTable::from_report).expect("a table");
    let row = |fast: i64, report: Option<TradingResultsTable>, error: Option<&str>| {
        ParamscanRowSummaryWire {
            values: vec![ParamValue::Int(fast)],
            report,
            error: error.map(str::to_string),
            score: None,
            trade_size: None,
        }
    };
    let overfit: vike_analytics::overfit::OverfitStats =
        serde_json::from_value(serde_json::json!({
            "buckets": 8, "requested_buckets": 8, "trials": 2, "excluded": 1, "splits": 4,
            "pbo": 0.25, "effective_n": 1.0, "deflated_sharpe": null, "observed_sharpe": null,
            "observations": 0, "verdict": "low",
        }))
        .expect("the stats decode");
    let search = ParamscanProfileSummaryWire {
        run: "held-1".to_string(),
        saved_run: "1765400000-1".to_string(),
        total: 2,
        page_size: PARAMSCAN_ROWS_PAGE_SIZE,
        axes: vec!["fast".to_string()],
        rows: vec![row(5, Some(table), None), row(8, None, Some("no bars in range"))],
        rank_by: "sharpe".to_string(),
        summary: None,
        account_currency: None,
        engine: Default::default(),
        strategy_file: "drafts/0123456789abcdef.rhai".to_string(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        data_warnings: Vec::new(),
        strategy_failures: vike_model::StrategyFailures::default(),
        answered_from_saved_run: String::new(),
        overfit: Some(overfit),
    };
    let scan = ParamscanSummaryWire::of_profile(search, Some(best.clone()), "[data]".to_string());
    let point = ParamscanPointWire::of(vec![ParamValue::Int(5)], &best);
    assert_eq!(scan.points[0], point, "a row reads as the point its own run summarizes to");
    assert_eq!(scan.axes, ["fast"], "the scan names its points' values once");
    let named = point_overrides(&scan.axes, &scan.points[0].values);
    assert_eq!(named, [("fast".to_string(), ParamValue::Int(5))], "and names them back");
    let failed = &scan.points[1];
    assert_eq!(failed.invalid.as_deref(), Some("the point failed: no bars in range"));
    assert_eq!((failed.sharpe, failed.n_trades), (None, 0));
    assert_eq!((scan.dsr, scan.pbo, scan.best_index), (None, Some(0.25), 0));
    assert_eq!((scan.run.as_str(), scan.profile.as_str()), ("1765400000-1", "[data]"));
    assert_eq!(scan.cost_model, best.cost_model);
    assert_eq!(scan.best, Some(best));
}

/// The histogram is the Distribution tab's old fold: every return in one of the bins.
#[test]
fn the_histogram_bins_every_return() {
    let curve = walk(1_000, 100.0);
    let returns = metrics::returns(&curve);
    let histogram = ReturnsHistogramWire::of(&returns);
    assert_eq!(histogram.counts.len(), HISTOGRAM_BINS);
    assert_eq!(histogram.counts.iter().sum::<u64>(), returns.len() as u64);
    assert_eq!(ReturnsHistogramWire::of(&[]), ReturnsHistogramWire::default());
}

/// Refusals are counted by reason alone, across symbols and sizes, in first-seen order, with the
/// server's counts kept exact.
#[test]
fn refusals_count_by_reason_in_first_seen_order() {
    let drop = |symbol: &str, reason: KeptError, size: f64| OrderDrop {
        symbol: symbol.into(),
        reason,
        size,
        weight: 1.0,
    };
    let (spot, cash) = (oversell(1.0), denied(RefusalOrderDenial::CashOverbuy));
    let whole = TradingRecordWire {
        refused_orders: vec![
            (drop("BTCUSDT", spot.clone(), 1.0), 40_000),
            (drop("ETHUSDT", cash.clone(), 2.0), 3),
            (drop("ETHUSDT", oversell(2.0), 2.0), 2),
        ],
        ..TradingRecordWire::default()
    };
    let (summary, _) = summarize(whole, 252.0, &no_words);
    assert_eq!(summary.refused, vec![(label(&spot), 40_002), (label(&cash), 3)]);
}

/// The sentence a group's words and an example's numbers came from: `vike_analytics::zero_trade::denial_sentence`,
/// which reads a reason's own `#` (written `##`) back too.
fn put_back(words: &str, numbers: &[String]) -> String {
    vike_analytics::zero_trade::denial_sentence(words, numbers)
}

/// **A summary's refusals are grouped by their reason without its numbers, and cross ONCE** (decision 0078's
/// amendment of 2026-11-19): [`many_refusals`]' 1,386 sentences, each naming its own quantity, are one reason. Its
/// count is the total the rows counted (saturating), no denial is lost (every sentence is the group's words with its
/// own numbers put back, and the examples are sentences of the run), and the results table's honesty block carries
/// none of them: `refused` is the one list.
#[test]
fn refusals_group_by_their_words_and_cross_once() {
    let rows = many_refusals();
    let total: u64 = rows.iter().map(|(_, n)| n).sum();
    let words = "spot cannot sell: it has #, this sells #";
    let whole = TradingRecordWire { refused_orders: rows.clone(), ..whole_answer() };
    let (summary, _) = summarize(whole, 35_040.0, &no_words);
    assert_eq!(summary.refused, vec![(words.to_string(), total)]);
    for (drop, _) in &rows {
        let said = drop.words().expect("an older build's words");
        let (template, numbers) = vike_analytics::zero_trade::denial_template(said);
        assert_eq!((template.as_str(), put_back(words, &numbers).as_str()), (words, said));
    }
    let [detail] = summary.refused_detail.as_slice() else { panic!("one group, one detail") };
    assert_eq!((detail.first_ms, detail.last_ms), (None, None), "the wire carries no times");
    let examples: Vec<String> =
        detail.examples.iter().map(|e| put_back(words, &e.numbers)).collect();
    let sentences: Vec<String> =
        rows.iter().take(3).map(|(drop, _)| drop.words().unwrap().to_string()).collect();
    assert_eq!(examples, sentences, "the first three, their numbers lifted out");
    assert_eq!(detail.examples[1].symbol, "ETHUSDT");
    let honesty = summary.results.as_ref().and_then(|r| r.honesty.as_ref()).expect("honesty");
    assert!(
        honesty.denials.is_empty() && honesty.denial_details.is_empty(),
        "the list crosses once"
    );

    let mut saturated = rows;
    saturated.push((saturated[5].0.clone(), u64::MAX));
    let whole = TradingRecordWire { refused_orders: saturated, ..TradingRecordWire::default() };
    assert_eq!(
        summarize(whole, 35_040.0, &no_words).0.refused,
        vec![(words.to_string(), u64::MAX)]
    );
}

/// **A summary's typed refusals are grouped by their id without the figures, and cross ONCE** (decision 0078's
/// amendment of 2026-12-13): [`typed_refusals`]' 1,386 refusals, each with its own quantity, are one row labelled by
/// the id's number, its count the rows' total, its first three examples saying the run's own first three refusals,
/// and the results table's honesty block carries none of them.
#[test]
fn typed_refusals_group_by_their_id_and_cross_once() {
    let rows = typed_refusals();
    let total: u64 = rows.iter().map(|(_, n)| n).sum();
    let whole = TradingRecordWire { refused_orders: rows.clone(), ..whole_answer() };
    let (summary, _) = summarize(whole, 35_040.0, &no_words);
    assert_eq!(summary.refused, vec![(label(&oversell(0.0)), total)]);
    let [detail] = summary.refused_detail.as_slice() else { panic!("one group, one detail") };
    let says: Vec<Option<&KeptError>> = detail.examples.iter().map(|e| e.says.as_ref()).collect();
    let first: Vec<Option<&KeptError>> =
        rows.iter().take(3).map(|(drop, _)| Some(&drop.reason)).collect();
    assert_eq!(says, first, "the first three, each saying its refusal");
    assert!(detail.examples.iter().all(|e| e.numbers.is_empty()), "no numbers lifted");
    let honesty = summary.results.as_ref().and_then(|r| r.honesty.as_ref()).expect("honesty");
    assert!(
        honesty.denials.is_empty() && honesty.denial_details.is_empty(),
        "the list crosses once"
    );
}

/// **An older server's summary opens, JSON and msgpack alike** (one written before the reason was typed: its rows
/// labelled by their words, its examples' numbers lifted out, no `says`): it decodes to the same rows, and each row's
/// sentence is the one that server's run said.
#[test]
fn an_older_servers_summary_reads_and_says_its_sentences() {
    let rows = many_refusals();
    let whole = TradingRecordWire { refused_orders: rows.clone(), ..whole_answer() };
    let (older, _) = summarize(whole, 35_040.0, &no_words);
    let json: RunSummaryDocument =
        serde_json::from_str(&serde_json::to_string(&older).unwrap()).unwrap();
    let msgpack: RunSummaryDocument =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&older).unwrap()).unwrap();
    for back in [json, msgpack] {
        assert_eq!((&back.refused, &back.refused_detail), (&older.refused, &older.refused_detail));
        let said = vike_analytics::zero_trade::denial_row_sentence(
            &back.refused[0].0,
            back.refused_detail.first(),
            |_| None,
        );
        assert_eq!(said, rows[0].0.words().unwrap(), "the run's own first sentence");
        assert!(back.refused_detail[0].examples.iter().all(|e| e.says.is_none()));
    }
}

/// **A refused order of a non-finite size does not cost the summary its decode**: JSON writes a NaN or an infinity
/// as `null`, which no `f64` reads back, so `refused_detail` keeps an example's size only when finite. The summary of
/// a full record with a NaN-size and an infinite-size refusal crosses JSON and comes back equal.
#[test]
fn a_non_finite_refused_size_round_trips_through_the_summary() {
    let mut record = from_wire_record(whole_answer());
    let vike_analytics::TradingRecordSource::Backtest(simulator) = &mut record.source else {
        panic!("a backtest's record")
    };
    let drop = |size: f64| OrderDrop {
        symbol: "BTCUSDT".into(),
        reason: denied(RefusalOrderDenial::OverMaxNotional),
        size,
        weight: 1.0,
    };
    simulator.dropped = vec![drop(f64::NAN), drop(f64::INFINITY)];
    simulator.dropped_at = vec![FIRST_BAR_MS, FIRST_BAR_MS + BAR_MS];
    let (summary, _) = summarize_record(whole_answer(), record, None, 35_040.0, &no_words);
    let frame = serde_json::to_string(&summary).expect("a summary encodes");
    let back: RunSummaryDocument = serde_json::from_str(&frame).expect("and decodes");
    assert_eq!(back.refused, vec![(label(&denied(RefusalOrderDenial::OverMaxNotional)), 2)]);
    assert_eq!(back.refused_detail[0].examples[0].size, None, "no size rather than a false one");
    assert_eq!(back.refused_detail, summary.refused_detail);
}

/// **An older client decodes the new summary** (decision 0078's amendments of 2026-11-19 and 2026-12-13): the
/// fields it knows keep their types, the ones it does not (`refused_detail` before 2026-11-19, the honesty block's
/// `denial_details`, an example's `says`) it skips, and it still counts the denials in `refused`, each labelled by its
/// id's number. `Old` is `RunSummaryWire` as it stood before the amendment, its honesty block as an older
/// `TradingResultsHonesty` had it; `Desktop` is the summary's refusals as today's desktop reads them, JSON and
/// msgpack.
#[test]
fn an_older_client_decodes_the_new_summary() {
    #[derive(serde::Deserialize)]
    struct DesktopExample {
        symbol: String,
        numbers: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct DesktopDetail {
        examples: Vec<DesktopExample>,
    }
    #[derive(serde::Deserialize)]
    struct Desktop {
        refused: Vec<(String, u64)>,
        refused_detail: Vec<DesktopDetail>,
    }
    #[derive(serde::Deserialize)]
    struct OldHonesty {
        intrabar_both_hit: u32,
        warmup: usize,
        denials: Vec<(String, u64)>,
    }
    #[derive(serde::Deserialize)]
    struct OldResults {
        n_trades: usize,
        honesty: Option<OldHonesty>,
    }
    #[derive(serde::Deserialize)]
    struct Old {
        rows: Vec<(String, String)>,
        curve: Vec<(usize, f64)>,
        refused: Vec<(String, u64)>,
        results: Option<OldResults>,
    }
    let mut record = from_wire_record(whole_answer());
    let vike_analytics::TradingRecordSource::Backtest(simulator) = &mut record.source else {
        panic!("a backtest's record")
    };
    simulator.dropped = typed_refusals().into_iter().map(|(drop, _)| drop).collect();
    simulator.dropped_at = (0..simulator.dropped.len() as i64).map(|i| FIRST_BAR_MS + i).collect();
    simulator.warmup = 6;
    let (summary, _) = summarize_record(whole_answer(), record, None, 35_040.0, &no_words);
    assert!(!summary.refused_detail.is_empty(), "the new field is in the frame");
    let frame = serde_json::to_string(&summary).expect("a summary encodes");
    let packed = rmp_serde::to_vec_named(&summary).expect("a summary packs");
    for desktop in [
        serde_json::from_str::<Desktop>(&frame).expect("today's desktop decodes it"),
        rmp_serde::from_slice::<Desktop>(&packed).expect("from msgpack too"),
    ] {
        assert_eq!(
            desktop.refused,
            vec![(label(&oversell(0.0)), 1_530)],
            "its id's number, counted"
        );
        let [detail] = desktop.refused_detail.as_slice() else { panic!("one group") };
        assert_eq!(detail.examples[1].symbol, "ETHUSDT");
        assert!(
            detail.examples.iter().all(|e| e.numbers.is_empty()),
            "no numbers: it shows the label"
        );
    }
    let old: Old = serde_json::from_str(&frame).expect("an older client decodes it");
    let rows: Vec<(String, String)> =
        summary.rows.iter().map(|(id, text)| (id.word().to_string(), text.clone())).collect();
    assert_eq!((old.rows, old.curve, old.refused), (rows, summary.curve, summary.refused));
    let results = old.results.expect("the results table");
    let honesty = results.honesty.expect("its honesty block");
    assert_eq!((results.n_trades, honesty.intrabar_both_hit, honesty.warmup), (TRADES, 0, 6));
    assert!(honesty.denials.is_empty(), "the denials are in `refused`, once");
}

/// **A whole answer whose equity reached zero summarizes INVALID** (owner 2026-11-16): the words name the day, its
/// rows open with the INVALID row, it carries no Sharpe, return, PSR or return histogram, and a scan point of it is
/// INVALID too. A healthy answer carries no mark.
#[test]
fn a_run_whose_equity_reached_zero_summarizes_invalid() {
    let whole = TradingRecordWire {
        equity_curve: vec![10_000.0, 4_000.0, -50.0, 30.0],
        equity_timestamp: (0..4).map(|i| FIRST_BAR_MS + i * BAR_MS).collect(),
        final_equity: 30.0,
        n_trades: 2,
        ..TradingRecordWire::default()
    };
    let (summary, _) = summarize(whole, 35_040.0, &no_words);
    let why = "equity reached 0 on 2024-12-01: metrics are not meaningful";
    assert_eq!(summary.invalid.as_deref(), Some(why));
    assert_eq!(summary.rows[0], (MetricWord::of(vike_analytics::INVALID_LABEL), why.to_string()));
    assert_eq!(summary.rows[0].0, MetricWord::Unknown(vike_analytics::INVALID_LABEL.to_string()));
    let ratios = (summary.sharpe, summary.total_return, summary.probabilistic_sharpe);
    assert_eq!(ratios, (None, None, None));
    assert!(summary.returns_histogram.counts.is_empty());
    assert_eq!(
        ParamscanPointWire::of(Vec::new(), &summary.to_wire()).invalid.as_deref(),
        Some(why)
    );

    let (healthy, _) = summarize(whole_answer(), 35_040.0, &no_words);
    assert_eq!(healthy.invalid, None);
    assert!(healthy.sharpe.is_some());
}

/// **Every metric row renders back from the wire's results table** (the typed-plane spec's P1, protocol 10): the rows a
/// summary rendered for its document are, byte for byte, the rows an edge renders from the results the wire carries
/// (`RunSummaryWire::rendered_rows`), the table crossing with its source and period cut, its trades emptied and its
/// denials moved out, so leaving `rows` off the wire loses no metric. Held for the 16:43 run over its full record with
/// its closed-trade block, an INVALID run (its INVALID row first) and a two-symbol portfolio.
#[test]
fn every_metric_row_renders_back_from_the_wires_results() {
    let mut record = from_wire_record(whole_answer());
    record.closed_trades = Some(Default::default());
    let full = summarize_record(whole_answer(), record, None, 35_040.0, &no_words).0;
    let invalid = TradingRecordWire {
        equity_curve: vec![10_000.0, 4_000.0, -50.0, 30.0],
        equity_timestamp: (0..4).map(|i| FIRST_BAR_MS + i * BAR_MS).collect(),
        final_equity: 30.0,
        n_trades: 2,
        ..TradingRecordWire::default()
    };
    let invalid = summarize(invalid, 35_040.0, &no_words).0;
    let mut portfolio = whole_answer();
    portfolio.per_symbol_pnl =
        vec![("BTCUSDT".to_string(), -10_611.989), ("ETHUSDT".to_string(), 512.25)];
    for trade in portfolio.trades.iter_mut().skip(1).step_by(2) {
        trade.symbol = "ETHUSDT".to_string();
    }
    let portfolio = summarize(portfolio, 35_040.0, &no_words).0;
    assert_eq!(invalid.rows[0].0, MetricWord::Unknown(vike_analytics::INVALID_LABEL.to_string()));
    assert!(full.rows.iter().any(|(id, _)| id.word().starts_with("closed_")), "the closed block");
    for summary in [full, invalid, portfolio] {
        let wire = summary.to_wire();
        assert_eq!(wire.rendered_rows(), summary.rows);
        assert_eq!(wire.to_document(&no_words).rows, summary.rows, "an edge's document holds them");
    }
}

/// FNV-1a 64 of `bytes`, as 16 hex digits: what the golden below pins a whole summary by.
fn fnv(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// A profiled run's refusals in shape (2026-11-19): 1,530 rows over 1,386 distinct reasons, each reason embedding
/// its quantity, the first 144 repeated across two symbols. Written by an older build (each reason its words,
/// `RefusalOrderDrop::Words`), so the pins below are still the bytes of the tree before the reason was typed: such
/// drops group and cross as they did, byte for byte.
fn many_refusals() -> Vec<(OrderDrop, u64)> {
    (0..1_530u64)
        .map(|i| {
            let words = format!("spot cannot sell: it has 0, this sells 0.{:04}", i % 1_386);
            let drop = OrderDrop {
                symbol: if i % 2 == 0 { "BTCUSDT" } else { "ETHUSDT" }.into(),
                reason: KeptError::from(RefusalOrderDrop::Words { words }.error_code()),
                size: i as f64 * 0.000_1,
                weight: 1.0,
            };
            (drop, 1 + i % 3)
        })
        .collect()
}

/// [`many_refusals`] as this build's simulator writes them: the spot sell rule's typed refusal with each quantity.
fn typed_refusals() -> Vec<(OrderDrop, u64)> {
    (0..1_530u64)
        .map(|i| {
            let drop = OrderDrop {
                symbol: if i % 2 == 0 { "BTCUSDT" } else { "ETHUSDT" }.into(),
                reason: oversell((i % 1_386) as f64 * 0.000_1),
                size: i as f64 * 0.000_1,
                weight: 1.0,
            };
            (drop, 1 + i % 3)
        })
        .collect()
}

/// **A long run's summary and trades, pinned by the FNV-1a of their bytes**: the 16:43 run's shape with a flat step
/// every seventh bar (so its returns tie) and [`many_refusals`]. Pinned against the tree BEFORE the summary read its
/// Sharpe, return and PSR moments off its report, indexed its refusals by reason and sorted its returns unstably
/// (2026-11-19): each is the same function over the same values, so no byte may move. Never re-pin it to pass.
///
/// The server's summary of the same run's FULL record ([`summarize_record`]) has a pin of its own, taken 2026-11-19
/// when the server stopped summarizing the decoded record (decision 0078's amendment of that day): it carries the
/// closed-trade block and the four simulator counters the decoded record drops, so its bytes differ from the
/// decoded one's by those and by nothing the fixes above moved.
///
/// ⚠ Both re-pinned ONCE, 2026-11-19, for a change the owner ordered, not to pass (decision 0078's amendment on the
/// denials): the 1,386 refusal sentences are one reason now, its numbers lifted out, sent once in `refused` with its
/// detail beside it and no longer in the results table's honesty block. The pins before were `64a0e7ed4756dfe9` and
/// `34e4f1a8936807f3`.
///
/// ⚠ Re-pinned a second time, 2026-12-23, for the owner's rename of a trade's charge to «commission» (journal format
/// 50): the keys `fees`, `fees_paid` and `total_fees` are `commissions`, `commissions_paid` and `total_commissions`,
/// and no value moved. The pins before were `3f8ff26eca47e396` and `0728310984a0229a`.
///
/// ⚠ Both re-pinned a third time, 2026-12-29, for the owner's ruling «Метрики считать за 1 обход плюс 1 выбор
/// квантилей. Если последние знаки сдвинутся, это принимается так же, как у индикаторов» (decision 0294's
/// amendment of that day): the report's variance and higher moments come off one walk's power sums and its
/// K-ratio's fit off one walk's sums, so the summary's Sharpe and the results table's curve statistics moved in
/// their last digits. The pins before were `425e76777c87d5aa` and `3b42c0f69ec51736`.
#[test]
fn a_long_runs_summary_is_pinned() {
    let mut whole = whole_answer();
    for i in (7..whole.equity_curve.len()).step_by(7) {
        whole.equity_curve[i] = whole.equity_curve[i - 1];
    }
    whole.final_equity = *whole.equity_curve.last().unwrap();
    whole.refused_orders = many_refusals();
    let (mut summary, trades) = summarize(whole.clone(), 35_040.0, &no_words);
    assert_eq!(summary.refused.len(), 1);
    // The curve's times (2026-11-20) are new bytes BESIDE the pinned ones: held to the run's own timestamps here
    // and taken out of the pin, so no byte the pin guards may move.
    let kept: Vec<i64> =
        summary.curve.iter().map(|&(step, _)| whole.equity_timestamp[step]).collect();
    assert_eq!(std::mem::take(&mut summary.curve_timestamp), kept);
    // The label's id (protocol 10, 2026-12-14) is new bytes beside the pinned ones too: held to its note here and
    // taken out of the pin.
    let label_id = |summary: &mut RunSummaryDocument| {
        std::mem::take(&mut summary.source_label_says).map(|says| says.id())
    };
    let span = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"analytics.label.backtest_span"));
    assert_eq!(label_id(&mut summary), Some(span));
    let json = serde_json::to_string(&(summary, trades)).expect("a summary encodes");
    assert_eq!(fnv(json.as_bytes()), "664349667150352b");

    let mut record = from_wire_record(whole.clone());
    record.closed_trades = Some(Default::default());
    let vike_analytics::TradingRecordSource::Backtest(counters) = &mut record.source else {
        panic!("the wire decodes a backtest's record")
    };
    (counters.intrabar_both_hit, counters.impact_unpriced) = (3, 4);
    (counters.below_min_reversals, counters.warmup) = (5, 6);
    // Handed the report a saved run computed over the same record, the summary is the bytes it computes itself.
    let report = TradingResults::from_record(None, &record, 35_040.0);
    let shared = summarize_record(whole.clone(), record.clone(), Some(report), 35_040.0, &no_words);
    let (summary, trades) = summarize_record(whole, record, None, 35_040.0, &no_words);
    let encoded = |s: &(RunSummaryDocument, Vec<Trade>)| serde_json::to_string(s).expect("encodes");
    assert_eq!(encoded(&shared), encoded(&(summary.clone(), trades.clone())));
    let results = summary.results.as_ref().expect("the results table");
    let honesty = results.honesty.as_ref().expect("the honesty block");
    let read = (honesty.intrabar_both_hit, honesty.impact_unpriced, honesty.below_min_reversals);
    assert_eq!((read, honesty.warmup), ((3, 4, 5), 6), "every counter, none read as zero");
    assert!(results.closed_trades.is_some(), "the closed-trade block");
    assert!(summary.rows.iter().any(|(id, _)| id.word().starts_with("closed_")), "and its rows");
    assert_eq!(summary.refused.len(), 1);
    let mut summary = summary;
    assert_eq!(
        std::mem::take(&mut summary.curve_timestamp),
        kept,
        "the same times, out of the pin"
    );
    assert_eq!(label_id(&mut summary), Some(span), "the same label, out of the pin");
    let json = serde_json::to_string(&(summary, trades)).expect("a summary encodes");
    assert_eq!(fnv(json.as_bytes()), "6f0c27a422ebd81f");
}

/// A writer that only counts, so a frame's length is measured without holding the frame.
struct Count(usize);

impl std::io::Write for Count {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The JSON length of `response`, the frame body the hub writes.
fn encoded_len(response: &Response) -> usize {
    let mut count = Count(0);
    serde_json::to_writer(&mut count, response).expect("a response encodes");
    count.0
}

/// One-minute steps from 2024-01-01: `steps` of them, the walk's equity and each step's timestamp.
fn minute_curve(steps: usize) -> (Vec<f64>, Vec<i64>) {
    let equity = walk(steps, 100_000.0);
    (equity, (0..steps as i64).map(|i| 1_704_067_200_000 + i * 60_000).collect())
}

/// `equity` and `timestamp` read back the way `crate::BacktesthubClient::read_whole_curve` reads them:
/// every page encoded and decoded as its own frame, at `page_size`. Answers the curve and the largest
/// frame.
fn through_pages(
    equity: &[f64],
    timestamp: &[i64],
    page_size: usize,
) -> (Vec<f64>, Vec<i64>, usize) {
    let (mut back_equity, mut back_timestamp, mut largest) = (Vec::new(), Vec::new(), 0);
    for page in 0.. {
        let frame = serde_json::to_vec(&Response::CurvePage(CurvePageWire::of(
            equity, timestamp, page, page_size,
        )))
        .expect("a page encodes");
        largest = largest.max(frame.len());
        let Ok(Response::CurvePage(part)) = serde_json::from_slice(&frame) else {
            panic!("a page decodes")
        };
        if part.equity.is_empty() {
            break;
        }
        back_equity.extend(part.equity);
        back_timestamp.extend(part.timestamp);
    }
    (back_equity, back_timestamp, largest)
}

fn bits(curve: &[f64]) -> Vec<u64> {
    curve.iter().map(|v| v.to_bits()).collect()
}

/// **The sizes of decision 0078's amendment of 2026-11-18**, on a 32-month 1-minute run (2024-01-01 to
/// 2026-09-01, 1,402,560 steps, 2,194 trades): the whole answer is tens of megabytes, near the frame cap;
/// the summary is under 100 KB; and the whole curve still reads back, bit for bit, in pages each far
/// under the cap. The numbers print under `--nocapture`.
#[test]
fn a_thirty_two_month_minute_run_answers_a_summary_and_pages_its_whole_curve() {
    const STEPS: usize = 974 * 1440;
    let (equity, timestamp) = minute_curve(STEPS);
    let whole = TradingRecordWire {
        final_equity: *equity.last().unwrap(),
        equity_curve: equity.clone(),
        equity_timestamp: timestamp.clone(),
        n_trades: TRADES,
        trades: (0..TRADES).map(trade).collect(),
        ..TradingRecordWire::default()
    };
    let periods = vike_analytics::results::periods_per_year_for_interval("1m");
    let whole_len = encoded_len(&Response::RunResult(Box::new(whole.clone())));
    let report = TradingResults::from_record(None, &from_wire_record(whole.clone()), periods);
    let report_len = serde_json::to_vec(&report).expect("a report encodes").len();
    let (summary, _) = summarize(whole, periods, &no_words);
    let summary_len = encoded_len(&Response::RunSummary(Box::new(summary.to_wire())));
    let (back_equity, back_timestamp, largest) =
        through_pages(&equity, &timestamp, CURVE_PAGE_SIZE);
    eprintln!(
        "32 months of 1m: whole RunResult {whole_len} bytes, report {report_len} bytes, summary \
         {summary_len} bytes, largest curve page {largest} bytes ({} pages)",
        STEPS.div_ceil(CURVE_PAGE_SIZE)
    );
    assert!(whole_len > 40_000_000, "the whole answer is the tens of megabytes: {whole_len}");
    assert!(summary_len < 100_000, "the summary is under 100 KB: {summary_len}");
    assert_eq!(bits(&back_equity), bits(&equity), "the pages are the curve, bit for bit");
    assert_eq!(back_timestamp, timestamp);
    assert!(largest < 4_000_000, "a default page is a few megabytes: {largest}");
}

/// **A curve past the frame cap reads back whole**: five years of 1-minute steps, whose whole answer
/// exceeds `vike_hub_protocol::frame::MAX_FRAME_LEN` and could not be written at all, cross as pages of
/// [`CURVE_PAGE_SIZE_MAX`] each under the cap, and put end to end they are the curve to the bit. A page
/// past the end is empty, a zero size is the default and an oversized one is held at the cap; a run with
/// no timestamps pages none.
#[test]
fn a_curve_past_the_frame_cap_reads_back_whole_in_pages() {
    const STEPS: usize = 1826 * 1440;
    let cap = vike_hub_protocol::frame::MAX_FRAME_LEN as usize;
    let (equity, timestamp) = minute_curve(STEPS);
    let whole = TradingRecordWire {
        equity_curve: equity.clone(),
        equity_timestamp: timestamp.clone(),
        ..TradingRecordWire::default()
    };
    let whole_len = encoded_len(&Response::RunResult(Box::new(whole)));
    assert!(whole_len > cap, "the whole answer is past the cap: {whole_len} > {cap}");
    let (back_equity, back_timestamp, largest) =
        through_pages(&equity, &timestamp, CURVE_PAGE_SIZE_MAX);
    assert!(largest < cap, "every page is under the cap: {largest}");
    assert_eq!(bits(&back_equity), bits(&equity));
    assert_eq!(back_timestamp, timestamp);

    let last = STEPS / CURVE_PAGE_SIZE_MAX;
    let tail = CurvePageWire::of(&equity, &timestamp, last, CURVE_PAGE_SIZE_MAX);
    assert_eq!((tail.total, tail.equity.len()), (STEPS, STEPS % CURVE_PAGE_SIZE_MAX));
    assert!(CurvePageWire::of(&equity, &timestamp, usize::MAX, 9).equity.is_empty());
    assert_eq!(CurvePageWire::of(&equity, &timestamp, 0, 0).page_size, CURVE_PAGE_SIZE);
    assert_eq!(CurvePageWire::of(&equity, &[], 0, usize::MAX).equity.len(), CURVE_PAGE_SIZE_MAX);
    assert!(CurvePageWire::of(&equity, &[], 1, 10).timestamp.is_empty());
}

/// The curve's times (2026-11-20): one a kept point, the run's own, in time order from its first bar to its last; a
/// run that kept no timestamps has none. A walk-forward's stitched curve thins its times the same way.
#[test]
fn a_thinned_curve_carries_each_kept_points_time() {
    let whole = whole_answer();
    let (summary, _) = summarize(whole.clone(), 35_040.0, &no_words);
    assert_eq!(summary.curve_timestamp.len(), summary.curve.len());
    for (&(step, _), &time) in summary.curve.iter().zip(&summary.curve_timestamp) {
        assert_eq!(time, FIRST_BAR_MS + step as i64 * BAR_MS);
    }
    assert!(summary.curve_timestamp.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(summary.curve_timestamp.first(), whole.equity_timestamp.first());
    assert_eq!(summary.curve_timestamp.last(), whole.equity_timestamp.last());
    let untimed = TradingRecordWire { equity_timestamp: Vec::new(), ..whole.clone() };
    assert!(summarize(untimed, 35_040.0, &no_words).0.curve_timestamp.is_empty());

    let walk = WalkforwardResultsWire {
        steps: Vec::new(),
        overall: summary.results.clone().expect("the results table"),
        equity_curve: whole.equity_curve.clone(),
        equity_timestamp: whole.equity_timestamp.clone(),
        profitable_step_share: 0.0,
        account_currency: None,
        engine: Default::default(),
        cost_model: None,
    };
    let thinned = WalkforwardSummaryWire::of(walk);
    assert_eq!(thinned.equity_curve, summary.curve);
    assert_eq!(thinned.equity_curve_timestamp, summary.curve_timestamp);
}

/// A scan point's maximum drawdown is its own run's: its summary's results', the whole curve's.
#[test]
fn a_scan_point_carries_its_runs_maximum_drawdown() {
    let whole = whole_answer();
    let summary = summarize(whole.clone(), 35_040.0, &no_words).0.to_wire();
    let point = ParamscanPointWire::of(Vec::new(), &summary);
    let drawdown = point.max_drawdown.expect("a finite drawdown");
    assert_eq!(drawdown.to_bits(), max_drawdown(&whole.equity_curve).to_bits());
    assert!(drawdown > 0.0, "the walk draws down");
    let older = RunSummaryWire { results: None, ..summary };
    assert_eq!(ParamscanPointWire::of(Vec::new(), &older).max_drawdown, None);
}

/// **A long walk's WHOLE answer carries its stitched times in memory only** (the review of 2026-11-20): five years of
/// minute samples, timed, answer the very bytes the untimed walk answers, the Studio reply and the profile's text
/// report (what a saved run keeps) alike, under the frame cap; only the summary carries times, thinned beside its
/// curve. A time a sample on the wire would have taken this walk past `MAX_FRAME_LEN`.
#[test]
fn a_long_walks_whole_answer_carries_no_times_and_fits_the_frame_cap() {
    use vike_analytics::walkforward::WalkforwardResults;
    use vike_hub_protocol::frame::{BodyCodec, MAX_FRAME_LEN};
    const STEPS: usize = 1826 * 1440;
    let (equity, timestamp) = minute_curve(STEPS);
    let overall = TradingResults::from_record(None, &TradingRecord::default(), 252.0);
    let untimed = WalkforwardResultsWire {
        steps: Vec::new(),
        overall: overall.clone(),
        equity_curve: equity.clone(),
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.5,
        account_currency: None,
        engine: Default::default(),
        cost_model: None,
    };
    let timed = WalkforwardResultsWire { equity_timestamp: timestamp.clone(), ..untimed.clone() };
    let frame = |walk: WalkforwardResultsWire| {
        let mut frame = Vec::new();
        crate::msgpack_body::write_reply(
            &mut frame,
            BodyCodec::Json,
            &Response::WalkforwardResult(Box::new(walk)),
        )
        .expect("the whole answer is written: under the frame cap");
        frame
    };
    let whole = frame(timed.clone());
    eprintln!("a five-year minute walk's whole answer: {} bytes", whole.len());
    assert!(whole.len() < MAX_FRAME_LEN as usize);
    assert!(whole == frame(untimed), "not a byte for the times");

    let report = |equity_timestamp: Vec<i64>| {
        serde_json::to_string(&WalkforwardResults {
            steps: Vec::new(),
            overall: overall.clone(),
            equity_curve: equity.clone(),
            equity_timestamp,
            profitable_step_share: 0.5,
            account_currency: None,
            engine: Default::default(),
        })
        .expect("the report encodes")
    };
    let text = report(timestamp.clone());
    assert!(text.len() < MAX_FRAME_LEN as usize, "{}", text.len());
    assert!(text == report(Vec::new()), "the text report and the saved run carry no times");

    let summary = WalkforwardSummaryWire::of(timed);
    assert_eq!(summary.equity_curve_timestamp.len(), summary.equity_curve.len());
    let kept: Vec<i64> = summary.equity_curve.iter().map(|&(step, _)| timestamp[step]).collect();
    assert_eq!(
        summary.equity_curve_timestamp, kept,
        "the summary thins the times beside its curve"
    );
}

/// **A summary row's typed id crosses as the word it replaced** (audit row S5): rows of known metrics, the INVALID
/// row and a word this build holds no metric for encode to the very bytes the `String` ids did, in JSON and in
/// msgpack, and those bytes decode back to the typed ids and re-encode identically, the unknown word kept.
#[test]
fn a_typed_row_id_crosses_as_the_word_it_replaced() {
    use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_reply};
    let words =
        ["sharpe", "final_equity", vike_analytics::INVALID_LABEL, "a_metric_from_a_newer_server"];
    let text: Vec<(String, String)> =
        words.iter().map(|w| (w.to_string(), format!("{w} text"))).collect();
    let typed: Vec<(MetricWord, String)> =
        words.iter().map(|w| (MetricWord::of(w), format!("{w} text"))).collect();
    assert_eq!(typed[0].0, MetricWord::Known(MetricId::Sharpe));
    assert_eq!(typed[3].0, MetricWord::Unknown("a_metric_from_a_newer_server".to_string()));
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let bytes = encode_reply(codec, &text).expect("the words encode");
        assert_eq!(encode_reply(codec, &typed).expect("the ids encode"), bytes, "{codec:?}");
        let read: Vec<(MetricWord, String)> = decode_body(&bytes[4..]).expect("the words decode");
        assert_eq!(read, typed, "{codec:?}");
        assert_eq!(encode_reply(codec, &read).expect("again"), bytes, "{codec:?}");
    }
    // A whole summary too: its JSON is the words' JSON.
    let (summary, _) = summarize(whole_answer(), 35_040.0, &no_words);
    let frame = serde_json::to_value(&summary).expect("a summary encodes");
    let rows: Vec<(String, String)> = serde_json::from_value(frame["rows"].clone()).expect("words");
    let words: Vec<(&str, &str)> =
        summary.rows.iter().map(|(id, t)| (id.word(), t.as_str())).collect();
    let read: Vec<(&str, &str)> = rows.iter().map(|(id, t)| (id.as_str(), t.as_str())).collect();
    assert_eq!(read, words);
    assert!(
        summary.rows.iter().all(|(id, _)| id.id().is_some()),
        "a valid run's rows are all metrics"
    );
}

/// **A new run's data warnings cross as their ids** (protocol 10): each line of the full record is its note with its
/// words (`vike_analytics::record::DataWarning`), so the document keeps the ids beside the words, the wire carries
/// the ids, and an edge's document, worded through the screens' table, says what the record said. A record with a
/// line of words alone keeps no id and every line crosses carried, its words intact.
#[test]
fn a_new_runs_data_warnings_cross_as_their_ids() {
    use vike_analytics::record::DataWarning;
    let rate = "USDT→USD rate not found, booked 1:1";
    let id = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"backtest.data.usdt_rate_not_found"));
    let noted = DataWarning {
        note: Some(KeptError::from(vike_errors::ErrorCode::of(id, []))),
        words: rate.to_string(),
    };
    let table = |note: &KeptError| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code()))
    };
    let mut record = from_wire_record(whole_answer());
    record.data_warnings = vec![noted.clone()];
    let (document, _) = summarize_record(whole_answer(), record.clone(), None, 35_040.0, &table);
    assert_eq!(document.data_warnings, [rate]);
    assert_eq!(document.data_warnings_says, [noted.note.clone().unwrap()]);
    let wire = document.to_wire();
    assert_eq!(wire.data_warnings, document.data_warnings_says, "the id, never a carrier");
    assert_eq!(wire.to_document(&table).data_warnings, [rate], "an edge says the record's words");

    record.data_warnings.push(DataWarning::words_only("an older line".to_string()));
    let (mixed, _) = summarize_record(whole_answer(), record, None, 35_040.0, &table);
    assert!(mixed.data_warnings_says.is_empty(), "a line with no id keeps none for any");
    let carried = mixed.to_wire().to_document(&table).data_warnings;
    assert_eq!(carried, [rate, "an older line"]);
}
