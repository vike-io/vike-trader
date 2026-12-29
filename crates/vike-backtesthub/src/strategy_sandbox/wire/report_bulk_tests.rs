//! The report's bulk on the child pipe ([`super::ReportBulk`]): its closed-row columns come back to the bit and refuse
//! what does not add up, as `super::super::trade_columns` does, and a report's bulk comes off it in the child and goes
//! back on in the parent, the report as it was.

use vike_analytics::TradingRecord;
use vike_analytics::results::TradingResults;
use vike_backtesthub_client::proto::Response;
use vike_backtesthub_client::report::{BacktestReportWire, ReportKindWire, ReportWire};
use vike_hub_protocol::child_pipe::{read_message, write_message_named};
use vike_runs::RunTrades;
use vike_trade_ledger::{TradeClosedEntry, TradeClosedMetrics, TradeClosedStatistics};

use super::ReportBulk;
use super::closed_columns::{decode, encode};
use crate::strategy_sandbox::wire::ChildFrame;

/// Row `k` of a run over `symbol`, tagged `tag`.
fn row(k: usize, symbol: &str, tag: &str) -> TradeClosedEntry {
    TradeClosedEntry {
        symbol: symbol.to_string(),
        tag: tag.to_string(),
        side: if k.is_multiple_of(2) { 1 } else { -1 },
        entry_timestamp: k as i64 * 60_000,
        exit_timestamp: i64::MAX - k as i64,
        entry_price: 100.0 + k as f64 / 8.0,
        exit_price: 101.5,
        qty: 0.25,
        net: -1.0 / 3.0,
        net_percent: 0.001,
        runup: 2.5,
        drawdown: -0.75,
        cum_net: k as f64,
        bars: k * 7,
    }
}

/// Every float of every row, as bits.
fn bits(rows: &[TradeClosedEntry]) -> Vec<[u64; 8]> {
    rows.iter()
        .map(|r| {
            [
                r.entry_price,
                r.exit_price,
                r.qty,
                r.net,
                r.net_percent,
                r.runup,
                r.drawdown,
                r.cum_net,
            ]
            .map(f64::to_bits)
        })
        .collect()
}

/// **Every field of every row comes back to the bit**: a NaN, a negative zero, both infinities, a side that is
/// neither long nor short, the largest bar count, a symbol that is not ASCII, an empty one, tags; and a list of none
/// is a count and two empty dictionaries.
#[test]
fn closed_rows_come_back_to_the_bit() {
    let odd = TradeClosedEntry {
        side: i32::MIN,
        exit_price: f64::NAN,
        qty: -0.0,
        net: f64::INFINITY,
        drawdown: f64::NEG_INFINITY,
        bars: usize::MAX,
        ..row(3, "ÉUR/€", "breakout")
    };
    let rows = vec![row(0, "BTCUSDT", ""), odd, row(2, "", "x"), row(4, "BTCUSDT", "")];
    let back = decode(&encode(&rows).expect("encode")).expect("decode");
    assert_eq!(format!("{back:?}"), format!("{rows:?}"));
    assert_eq!(bits(&back), bits(&rows));
    assert_eq!(encode(&[]).expect("encode"), [0_u8; 16], "a count and two empty dictionaries");
    assert!(decode(&encode(&[]).expect("encode")).expect("decode").is_empty());
}

/// **A dictionary's indices are as wide as it needs**: a run of one symbol with every tag empty carries NO index at
/// all, two tags a byte a row, three hundred two bytes, seventy thousand four; each comes back.
#[test]
fn each_dictionary_is_as_wide_as_it_needs() {
    const FIXED: usize = 4 + 11 * 8;
    let n = 70_000;
    let one: Vec<TradeClosedEntry> = (0..n).map(|k| row(k, "BTCUSDT", "")).collect();
    let bytes = encode(&one).expect("encode");
    assert_eq!(bytes.len(), 8 + n * FIXED + (4 + 4 + 7) + (4 + 4), "one symbol, no tag: no index");
    assert_eq!(decode(&bytes).expect("decode").len(), n);
    // Each case: how many distinct tags, and the bytes a row's index takes.
    for (tags, wide) in [(2, 1), (300, 2), (n, 4)] {
        let tag = |k: usize| format!("tag {}", k % tags);
        let rows: Vec<TradeClosedEntry> = (0..n).map(|k| row(k, "BTCUSDT", &tag(k))).collect();
        let distinct: std::collections::BTreeSet<&str> =
            rows.iter().map(|r| r.tag.as_str()).collect();
        let text: usize = distinct.iter().map(|t| 4 + t.len()).sum();
        let bytes = encode(&rows).expect("encode");
        assert_eq!(
            bytes.len(),
            8 + n * FIXED + (4 + 4 + 7) + 4 + text + n * wide,
            "{wide} bytes a row"
        );
        let back = decode(&bytes).expect("decode");
        assert!(back.iter().zip(&rows).all(|(a, b)| a.tag == b.tag && a.symbol == b.symbol));
        assert_eq!(back.len(), n);
    }
}

/// **Columns that do not add up are refused, never read short**: every cut of a body, a byte past it, a count past its
/// bytes, a dictionary or a length past them, a string that is not UTF-8, an index that names no value, and rows
/// that name a dictionary of none.
#[test]
fn closed_columns_that_do_not_add_up_are_refused() {
    let rows = vec![row(0, "BTC", "a"), row(1, "ETH", "b"), row(2, "BTC", "a")];
    let good = encode(&rows).expect("encode");
    assert!(decode(&good).is_ok(), "the control");
    for cut in 0..good.len() {
        assert!(decode(&good[..cut]).is_err(), "cut at {cut} of {}", good.len());
    }
    let mut longer = good.clone();
    longer.push(0);
    assert!(decode(&longer).is_err(), "a byte past the end");
    let mut huge = good.clone();
    huge[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(decode(&huge).is_err(), "a count past the bytes");
    let mut fewer = good.clone();
    fewer[..8].copy_from_slice(&2_u64.to_le_bytes());
    assert!(decode(&fewer).is_err(), "a count that leaves bytes over");
    // Three rows: the count, the fixed columns, the symbols (`BTC`, `ETH`: a byte a row), then the tags.
    let symbols = 8 + 3 * (4 + 11 * 8);
    let (symbol_text, symbol_at) = (symbols + 4 + 2 * 4, symbols + 4 + 2 * 4 + 6);
    let mut more = good.clone();
    more[symbols..symbols + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&more).is_err(), "a dictionary past the bytes");
    let mut long = good.clone();
    long[symbols + 4..symbols + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&long).is_err(), "a string's length past the bytes");
    let mut not_text = good.clone();
    not_text[symbol_text] = 0xff;
    assert!(decode(&not_text).is_err(), "a string that is not UTF-8");
    let mut no_such = good.clone();
    no_such[symbol_at] = 2;
    assert!(decode(&no_such).is_err(), "an index that names no value");
    // One row and a symbol dictionary of NONE: its width is none, and the row names nothing.
    let one = encode(&rows[..1]).expect("encode");
    let symbols = 8 + 4 + 11 * 8;
    let none = [&one[..symbols], &0_u32.to_le_bytes(), &one[symbols + 4 + 4 + 3..]].concat();
    assert!(decode(&one).is_ok() && decode(&none).is_err(), "a row naming a dictionary of none");
}

/// `value` as a frame writes it (named msgpack): a report's `serde(skip)` fields (its source, its period) cross no
/// frame of any kind, so two reports are compared so.
fn packed<T: serde::Serialize>(value: &T) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("packs")
}

/// A single backtest's report whose closed-trade block lists `rows`, its ledger `ledger`.
fn single(rows: Vec<TradeClosedEntry>, ledger: Option<RunTrades>) -> Box<ReportWire> {
    let mut results = TradingResults::from_record(None, &TradingRecord::default(), 252.0);
    let all = TradeClosedStatistics { trades: rows.len(), ..Default::default() };
    results.closed_trades = Some(TradeClosedMetrics { all, trades: rows, ..Default::default() });
    let report =
        BacktestReportWire { results, forecasts: None, trade_ledger: ledger, series: None };
    ReportKindWire::Backtest(Box::new(report)).into_report()
}

/// **A report's bulk comes off it in the child and goes back on in the parent**: across the NAMED frame
/// (`ChildFrame::Report`) the report is the one taken apart, every closed row and its whole ledger back; across a
/// saved run's (`ChildFrame::StudioRun`) its closed rows come back and no ledger went up. A report with no closed-trade
/// block carries no rows; a report of another kind carries nothing.
#[test]
fn a_reports_bulk_comes_off_in_the_child_and_back_on_in_the_parent() {
    let trade = |k: i64| vike_model::Trade {
        entry_price: 100.0,
        exit_price: 101.0,
        size: 1.0,
        pnl: 1.0,
        commissions: 0.1,
        entry_timestamp: k,
        exit_timestamp: k + 1,
        symbol: "BTCUSDT".into(),
        mae: -0.5,
        mfe: 1.5,
        is_long: k % 2 == 0,
    };
    let trades: Vec<vike_model::Trade> = (0..5).map(trade).collect();
    let ledger = RunTrades { schema: 1, trades, source_len: 9 };
    let rows: Vec<TradeClosedEntry> = (0..4).map(|k| row(k, "BTCUSDT", "")).collect();
    let whole = single(rows.clone(), Some(ledger.clone()));
    let mut sent = whole.clone();
    // The run's phases go up beside it, as its parent's relay records them (`jobs::record_phases`).
    let phases =
        vike_backtesthub_client::job::RunPhasesWire { load_ms: 1, engine_ms: 2, report_ms: 3 };
    let bulk = ReportBulk { phases: Some(phases), ..ReportBulk::take_from(&mut sent) };
    assert_eq!((bulk.closed.len(), bulk.ledger.as_ref()), (4, Some(&ledger)), "taken off");
    let mut bare = whole.clone();
    if let ReportKindWire::Backtest(one) = &mut bare.kind {
        one.results.closed_trades.as_mut().expect("a block").trades.clear();
        one.trade_ledger = None;
    }
    assert_eq!(sent, bare, "the report crosses without them, its statistics kept");
    let mut frame = Vec::new();
    write_message_named(&mut frame, &ChildFrame::Report(sent, bulk)).expect("written");
    let Ok(ChildFrame::Report(mut report, bulk)) = read_message::<_, ChildFrame>(&mut &frame[..])
    else {
        panic!("the report's frame reads back");
    };
    assert_eq!(bulk.phases, Some(phases), "the phases came up beside it");
    bulk.put_back(&mut report).expect("put back");
    assert_eq!(packed(&report), packed(&whole), "the report the child took apart");

    // A saved run's report: its rows cross, its ledger stays where it was made.
    let mut run = crate::backtesthub_server::saved_run::StudioRun::of(
        "[strategy]\n".to_string(),
        Response::Report(whole.clone()),
    );
    let Response::Report(report) = &mut run.answer else { unreachable!("a report") };
    let bulk = ReportBulk { ledger: None, ..ReportBulk::take_from(report) };
    let mut frame = Vec::new();
    write_message_named(&mut frame, &ChildFrame::StudioRun(Box::new(run), bulk)).expect("written");
    let Ok(ChildFrame::StudioRun(mut run, bulk)) = read_message::<_, ChildFrame>(&mut &frame[..])
    else {
        panic!("the saved run's frame reads back");
    };
    let Response::Report(report) = &mut run.answer else { panic!("a report") };
    bulk.put_back(report).expect("put back");
    let Response::Report(report) = &run.answer else { panic!("a report") };
    assert_eq!(packed(report), packed(&single(rows.clone(), None)), "every row back, no ledger");

    // Nowhere to put them: refused, the report as it came.
    let mut unarmed = single(Vec::new(), None);
    let ReportKindWire::Backtest(one) = &mut unarmed.kind else { unreachable!("a single run") };
    one.results.closed_trades = None;
    let before = unarmed.clone();
    let rows_bulk = || ReportBulk { closed: rows.clone(), ..ReportBulk::default() };
    assert!(
        rows_bulk().put_back(&mut unarmed).is_err(),
        "rows for a report with no closed-trade block"
    );
    assert_eq!(unarmed, before);
    assert!(ReportBulk::default().put_back(&mut unarmed).is_ok(), "no rows for none");
    let mut walk = ReportKindWire::Study.into_report();
    assert!(ReportBulk::take_from(&mut walk).closed.is_empty(), "another kind carries nothing");
    assert!(ReportBulk::default().put_back(&mut walk).is_ok());
    assert!(rows_bulk().put_back(&mut walk).is_err(), "rows beside another kind of report");
}
