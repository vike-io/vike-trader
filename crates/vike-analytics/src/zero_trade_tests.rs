use super::*;
use crate::record::TradingRecordSource;
use vike_errors::ErrorCode;
use vike_model::{RefusalOrderDenial, RefusalOrderDrop};
use vike_risk::RefusalExecutionRisk;

/// A typed drop of `symbol`, refused by `code`, of `size`.
fn typed(symbol: &str, code: ErrorCode, size: f64) -> OrderDrop {
    OrderDrop { symbol: symbol.into(), reason: KeptError::from(code), size, weight: 0.0 }
}

/// A drop an older build wrote, its reason in `words` (`RefusalOrderDrop::Words`, what its file reads back as).
fn worded(symbol: &str, words: &str, size: f64) -> OrderDrop {
    let carrier = RefusalOrderDrop::Words { words: words.to_string() };
    typed(symbol, carrier.error_code(), size)
}

/// A spot sell refused with `qty` and nothing held.
fn sells(qty: f64) -> ErrorCode {
    RefusalExecutionRisk::CashOversell { free: 0.0, qty }.code()
}

/// The decimal label of `code`'s group (`group_denials`).
fn label(code: &ErrorCode) -> String {
    code.id.0.to_string()
}

/// The screens' words of `code` (`vike_errors_table::words_of`).
fn said(code: &ErrorCode) -> String {
    vike_errors_table::words_of(vike_errors::HubKey::LOCAL, code)
}

fn inputs() -> ZeroTradeInputs {
    ZeroTradeInputs { steps: 100, ..Default::default() }
}

/// The cause codes [`rank_causes`] puts out, in order, for `stale` stale-price deferrals,
/// `session` session-closed deferrals and `denied` insufficient-margin denials.
fn blocked_ranking(stale: u64, session: u64, denied: u64) -> Vec<ZeroTradeCauseCode> {
    let got = rank_causes(&ZeroTradeInputs {
        stale_deferrals: stale,
        session_deferrals: session,
        denials: vec![("insufficient-margin".into(), denied)],
        ..inputs()
    });
    got.into_iter().map(|c| c.code).collect()
}

/// [`ZeroTradeReport::analyze`] of a run with `n_trades` closed trades over `equity_curve`.
fn analyze(n_trades: usize, equity_curve: Vec<f64>) -> Option<ZeroTradeReport> {
    ZeroTradeReport::analyze(&TradingRecord { n_trades, equity_curve, ..Default::default() })
}

#[test]
fn empty_data_is_the_top_cause() {
    let got = rank_causes(&ZeroTradeInputs { steps: 0, ..Default::default() });
    assert_eq!(got[0].code, ZeroTradeCauseCode::NoData);
}

#[test]
fn empty_data_outranks_a_stale_signal() {
    // steps == 0 is a structural certainty (sentinel weight) — it must lead even if some other
    // counter is somehow non-zero.
    let got =
        rank_causes(&ZeroTradeInputs { steps: 0, stale_deferrals: 9_999, ..Default::default() });
    assert_eq!(got[0].code, ZeroTradeCauseCode::NoData, "empty data is the definitive cause");
}

#[test]
fn warmup_shortfall_fires_when_warmup_ge_steps() {
    let got = rank_causes(&ZeroTradeInputs { steps: 10, warmup: 50, ..Default::default() });
    assert_eq!(got[0].code, ZeroTradeCauseCode::WarmupShortfall);
    assert!(got[0].headline.contains("50"));
    assert!(got[0].headline.contains("10"));
}

#[test]
fn warmup_shortfall_does_not_fire_at_boundary_below() {
    // warmup < steps ⇒ the dispatch gate DID open ⇒ not a warm-up shortfall.
    let got = rank_causes(&ZeroTradeInputs { steps: 10, warmup: 9, ..Default::default() });
    assert!(got.iter().all(|c| c.code != ZeroTradeCauseCode::WarmupShortfall));
    // nothing else applies -> the catch-all.
    assert_eq!(got[0].code, ZeroTradeCauseCode::NoOrders);
}

#[test]
fn default_warmup_never_trips_the_shortfall() {
    // The default `Strategy::warmup() == 0` must never be read as a shortfall.
    let got = rank_causes(&ZeroTradeInputs { steps: 5, warmup: 0, ..Default::default() });
    assert!(got.iter().all(|c| c.code != ZeroTradeCauseCode::WarmupShortfall));
}

/// The denials lead, counted whole; their reasons are the report's refused rows, which a screen words (decision
/// 0078's amendment of 2026-12-13), so the cause's detail names none of them.
#[test]
fn denials_are_the_flagship_cause_counting_every_refusal() {
    let got = rank_causes(&ZeroTradeInputs {
        denials: vec![("insufficient-margin".into(), 12), ("below-min-qty".into(), 3)],
        ..inputs()
    });
    assert_eq!(got[0].code, ZeroTradeCauseCode::OrdersDenied);
    assert_eq!(got[0].headline, "All 15 submitted order(s) were rejected before filling.");
    assert_eq!(
        got[0].detail,
        "These are RiskGate / cash-gate / volume-cap / latency drops - the strategy submitted orders but none \
         was admitted; the refused orders list each reason. Review the gate limits (margin, min-qty/notional, \
         price collar, buying power) or the order sizes."
    );
}

#[test]
fn causes_rank_by_evidence_weight() {
    // stale (20) > denials (5) > session (2): the blocked-order signals rank by count.
    assert_eq!(
        blocked_ranking(20, 2, 5),
        [
            ZeroTradeCauseCode::StalePrice,
            ZeroTradeCauseCode::OrdersDenied,
            ZeroTradeCauseCode::SessionClosed
        ]
    );
}

#[test]
fn ties_keep_push_order_denials_then_stale_then_session() {
    // Equal weights: a stable sort must keep the fixed push order.
    assert_eq!(
        blocked_ranking(7, 7, 7),
        [
            ZeroTradeCauseCode::OrdersDenied,
            ZeroTradeCauseCode::StalePrice,
            ZeroTradeCauseCode::SessionClosed
        ]
    );
}

#[test]
fn fallback_no_orders_when_nothing_specific_applies() {
    let got = rank_causes(&inputs());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].code, ZeroTradeCauseCode::NoOrders);
    assert!(got[0].detail.contains("100"), "mentions the bar count");
}

#[test]
fn aggregate_denials_counts_by_reason_first_seen_order() {
    let (margin, min_qty) = (
        RefusalOrderDenial::InsufficientMargin.error_code(),
        RefusalOrderDenial::BelowMinQty.error_code(),
    );
    let dropped = vec![
        typed("BTCUSDT", margin, 1.0),
        typed("BTCUSDT", min_qty, 1.0),
        typed("BTCUSDT", margin, 2.0),
    ];
    let got = aggregate_denials(&dropped);
    assert_eq!(got, vec![(label(&margin), 2), (label(&min_qty), 1)]);
    let older: Vec<OrderDrop> =
        [("insufficient-margin", 1.0), ("below-min-qty", 1.0), ("insufficient-margin", 2.0)]
            .map(|(words, size)| worded("BTCUSDT", words, size))
            .into();
    assert_eq!(
        aggregate_denials(&older),
        vec![("insufficient-margin".to_string(), 2), ("below-min-qty".to_string(), 1)],
        "an older build's drops count by their words, as they did"
    );
}

/// **A reason's numbers are lifted out, its words kept** (decision 0078's amendment of 2026-11-19): a number that
/// stands apart becomes `#` and its own text a field, signed, fractional or with an exponent; a digit joined to a
/// name, a version, a word or an order label stays in the words; a `#` of the reason's own (a label's, `long#3`) is
/// written `##`; and the words with the numbers put back
/// ([`denial_sentence`]) are the sentence.
#[test]
fn a_reasons_numbers_are_lifted_out_and_its_words_kept() {
    let cases: [(&str, &str, &[&str]); 13] = [
        (
            "long#3 is busy: modify it, or cancel it first",
            "long##3 is busy: modify it, or cancel it first",
            &[],
        ),
        ("order #5 of long#3 at 7", "order ##5 of long##3 at #", &["7"]),
        (
            "5#x and # alone, -2 after ## and #-4",
            "5##x and ## alone, # after #### and ##-#",
            &["-2", "4"],
        ),
        ("a # at the end #", "a ## at the end ##", &[]),
        (
            "a spot account cannot sell more than it holds: it has 0, this sells 0.0629; nothing was sent",
            "a spot account cannot sell more than it holds: it has #, this sells #; nothing was sent",
            &["0", "0.0629"],
        ),
        ("it has -0.5 and 1e-5 and 2E+3.", "it has # and # and #.", &["-0.5", "1e-5", "2E+3"]),
        ("leg BTC-27MAR26-120000-C refused", "leg BTC-27MAR26-#-C refused", &["120000"]),
        ("on 2024-12-01 at 5", "on #-#-# at #", &["2024", "12", "01", "5"]),
        ("version 1.2.3 of x1 and v2", "version 1.2.3 of x1 and v2", &[]),
        ("5eth over 5 eth", "5eth over # eth", &["5"]),
        ("insufficient-margin", "insufficient-margin", &[]),
        ("", "", &[]),
        ("…7 µ8", "…# µ#", &["7", "8"]),
    ];
    for (reason, words, numbers) in cases {
        let (template, lifted) = denial_template(reason);
        let texts: Vec<&str> = lifted.iter().map(String::as_str).collect();
        assert_eq!((template.as_str(), texts.as_slice()), (words, numbers), "{reason:?}");
        assert_eq!(
            denial_sentence(&template, &lifted),
            reason,
            "the numbers put back are the sentence"
        );
    }
}

/// **An older build's drops group by their words** (its `series.json` opened by this build): the counts sum to the
/// drops' (no denial is lost), each group keeps the first and last time it was refused at and its first examples whose
/// numbers or symbol differ, and a group's examples stop at [`DENIAL_EXAMPLES`]: the rows that build made.
#[test]
fn denials_group_by_their_words_with_times_and_examples() {
    let drop = |symbol: &str, reason: String| worded(symbol, &reason, 1.5);
    let sells = |n: u32| format!("it has 0, this sells 0.{n:03}");
    let drops = vec![
        drop("BTCUSDT", sells(1)),
        drop("BTCUSDT", "insufficient-margin".to_string()),
        drop("BTCUSDT", sells(1)),
        drop("ETHUSDT", sells(1)),
        drop("BTCUSDT", sells(2)),
        drop("BTCUSDT", sells(3)),
    ];
    let at = [5_000, 6_000, 7_000, 8_000, 9_000, 4_000];
    let (groups, details) =
        group_denials(drops.iter().zip(at).map(|(drop, at)| (drop, 2, Some(at))));
    assert_eq!(
        groups,
        vec![("it has #, this sells #".to_string(), 10), ("insufficient-margin".to_string(), 2)]
    );
    let total: u64 = groups.iter().map(|(_, n)| n).sum();
    assert_eq!(total, 2 * drops.len() as u64, "every drop counted once");
    assert_eq!((details[0].first_ms, details[0].last_ms), (Some(4_000), Some(9_000)));
    let shown: Vec<(&str, &[String])> =
        details[0].examples.iter().map(|e| (e.symbol.as_str(), e.numbers.as_slice())).collect();
    let numbers = |n: &str| vec!["0".to_string(), n.to_string()];
    let (one, two) = (numbers("0.001"), numbers("0.002"));
    assert_eq!(shown, vec![("BTCUSDT", &one[..]), ("ETHUSDT", &one[..]), ("BTCUSDT", &two[..])]);
    assert_eq!(details[0].examples[0].at_ms, Some(5_000));
    assert!(
        details.iter().flat_map(|d| &d.examples).all(|e| e.says.is_none()),
        "no refusal to say"
    );
    assert_eq!(details[1].examples.len(), 1);
    assert_eq!(aggregate_denials(&drops)[0], ("it has #, this sells #".to_string(), 5));
}

/// **A run's typed denials group by their refusal without its figures** (decision 0078's amendment of 2026-12-13):
/// the counts sum to the drops', each group keeps its times and its first examples whose refusal or symbol differ,
/// each example saying its refusal (`says`) with no numbers lifted, and the row is labelled by the id's number.
#[test]
fn typed_denials_group_by_their_id_with_times_and_examples() {
    let margin = RefusalOrderDenial::InsufficientMargin.error_code();
    let codes = [sells(0.001), margin, sells(0.001), sells(0.001), sells(0.002), sells(0.003)];
    let symbols = ["BTCUSDT", "BTCUSDT", "BTCUSDT", "ETHUSDT", "BTCUSDT", "BTCUSDT"];
    let drops: Vec<OrderDrop> =
        symbols.iter().zip(codes).map(|(s, code)| typed(s, code, 1.5)).collect();
    let at = [5_000, 6_000, 7_000, 8_000, 9_000, 4_000];
    let (groups, details) =
        group_denials(drops.iter().zip(at).map(|(drop, at)| (drop, 2, Some(at))));
    assert_eq!(groups, vec![(label(&sells(0.0)), 10), (label(&margin), 2)]);
    assert_eq!((details[0].first_ms, details[0].last_ms), (Some(4_000), Some(9_000)));
    let shown: Vec<(&str, Option<&KeptError>)> =
        details[0].examples.iter().map(|e| (e.symbol.as_str(), e.says.as_ref())).collect();
    let (one, two) = (KeptError::from(sells(0.001)), KeptError::from(sells(0.002)));
    assert_eq!(
        shown,
        vec![("BTCUSDT", Some(&one)), ("ETHUSDT", Some(&one)), ("BTCUSDT", Some(&two))]
    );
    assert!(
        details.iter().flat_map(|d| &d.examples).all(|e| e.numbers.is_empty()),
        "no numbers lifted"
    );
    assert_eq!(details[1].examples.len(), 1);
    assert_eq!(aggregate_denials(&drops)[0], (label(&sells(0.0)), 5));
}

/// **The typed grouping is the grouping of their words** (decision 0078's amendment of 2026-12-13; the owner's
/// fourth point): today's grouping cases above, and the refusals with figures, signs, places, a symbol holding
/// numbers, a carried refusal and none a backtest drops, grouped by their typed key, give the same rows in the same
/// order with the same counts and times, and the same examples saying the same sentences, as the grouping of the
/// same drops' words, each rendered by the screens' table and grouped as an older build's (by `denial_template`).
#[test]
fn the_typed_grouping_is_the_grouping_of_their_words() {
    let leg = |symbol: &str, refusal: RefusalExecutionRisk| RefusalExecutionRisk::Leg {
        symbol: symbol.into(),
        refusal: Box::new(refusal),
    };
    let no_mark = || RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::LegNoMark };
    let exposure =
        |projected| RefusalExecutionRisk::OverAccountExposure { projected, cap: 1000.0 }.code();
    let off_grid = |symbol: &str, qty| {
        RefusalExecutionRisk::LegOffGridQty { symbol: symbol.into(), qty, admitted: 0.1 }.code()
    };
    let cases: Vec<(&str, ErrorCode)> = vec![
        ("BTCUSDT", sells(0.001)),
        ("BTCUSDT", RefusalOrderDenial::InsufficientMargin.error_code()),
        ("BTCUSDT", sells(0.001)),
        ("ETHUSDT", sells(0.001)),
        ("BTCUSDT", sells(0.002)),
        ("BTCUSDT", sells(0.003)),
        ("BTCUSDT", RefusalOrderDenial::BelowMinQty.error_code()),
        ("BTCUSDT", RefusalExecutionRisk::CashOversell { free: -0.5, qty: 2.5e-7 }.code()),
        ("BTCUSDT", exposure(1234.567)),
        ("ETHUSDT", exposure(2000.0)),
        ("BTCUSDT", exposure(f64::NAN)),
        ("BTC-27MAR26-120000-C", leg("BTC-27MAR26-120000-C", no_mark()).code()),
        ("BTC-27MAR26-130000-C", leg("BTC-27MAR26-130000-C", no_mark()).code()),
        ("ETH-27MAR26-3000-P", leg("ETH-27MAR26-3000-P", no_mark()).code()),
        (
            "BTC-27MAR26-120000-C",
            leg(
                "BTC-27MAR26-120000-C",
                RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::BelowMinQty },
            )
            .code(),
        ),
        ("BTC-27MAR26-120000-C", off_grid("BTC-27MAR26-120000-C", 0.15)),
        ("BTC-27MAR26-130000-C", off_grid("BTC-27MAR26-130000-C", 0.25)),
        (
            "BTCUSDT",
            RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::OverMaxNotional }.code(),
        ),
        (
            "BTCUSDT",
            RefusalExecutionRisk::MountLeverageOver {
                gross_notional_after: 5000.0,
                cap: 2.0,
                sizing_equity: 1000.0,
            }
            .code(),
        ),
        ("BTCUSDT", RefusalExecutionRisk::MountStopped.code()),
        ("BTCUSDT", RefusalOrderDenial::VolumeCap.error_code()),
        ("BTCUSDT", RefusalOrderDenial::LatencyReject.error_code()),
        ("BTCUSDT", RefusalOrderDenial::VolumeCap.error_code()),
    ];
    let typed_drops: Vec<OrderDrop> =
        cases.iter().enumerate().map(|(i, (s, code))| typed(s, *code, i as f64)).collect();
    let worded_drops: Vec<OrderDrop> =
        cases.iter().enumerate().map(|(i, (s, code))| worded(s, &said(code), i as f64)).collect();
    let at = |i: usize| Some(1_000 * (i as i64 % 7));
    let group = |drops: &[OrderDrop]| {
        group_denials(drops.iter().enumerate().map(|(i, d)| (d, 1 + i as u64, at(i))))
    };
    let ((typed_rows, typed_details), (worded_rows, worded_details)) =
        (group(&typed_drops), group(&worded_drops));
    let counts = |rows: &[(String, u64)]| rows.iter().map(|(_, n)| *n).collect::<Vec<u64>>();
    assert_eq!(
        counts(&typed_rows),
        counts(&worded_rows),
        "the same rows, in order, with the same counts"
    );
    assert_eq!(typed_rows.len(), 14, "{typed_rows:?}");
    for ((typed_row, typed_detail), (worded_row, worded_detail)) in
        typed_rows.iter().zip(&typed_details).zip(worded_rows.iter().zip(&worded_details))
    {
        let first =
            typed_detail.examples[0].says.as_ref().expect("a typed example says its refusal");
        assert_eq!(typed_row.0, first.id().0.to_string(), "labelled by its id's number");
        assert_eq!(
            worded_row.0,
            denial_template(&said(&first.code())).0,
            "labelled by its words' template"
        );
        assert_eq!(
            (typed_detail.first_ms, typed_detail.last_ms),
            (worded_detail.first_ms, worded_detail.last_ms)
        );
        let sentences =
            |detail: &DenialDetail, row: &str| -> Vec<(String, String, Option<f64>, Option<i64>)> {
                let sentence = |e: &DenialExample| match &e.says {
                    Some(says) => said(&says.code()),
                    None => denial_sentence(row, &e.numbers),
                };
                detail
                    .examples
                    .iter()
                    .map(|e| (e.symbol.clone(), sentence(e), e.size, e.at_ms))
                    .collect()
            };
        assert_eq!(sentences(typed_detail, &typed_row.0), sentences(worded_detail, &worded_row.0));
    }
}

#[test]
fn analyze_returns_none_for_a_run_with_trades() {
    // The OFF path: a run that closed a trade is never diagnosed -> its report is unchanged.
    assert!(analyze(3, vec![1000.0, 1000.0, 1000.0]).is_none());
}

#[test]
fn analyze_returns_none_when_equity_moved() {
    // A buy-and-hold: 0 CLOSED trades but the marked equity moved -> NOT flagged.
    assert!(analyze(0, vec![1000.0, 1001.0, 1002.0]).is_none());
}

#[test]
fn analyze_fires_on_a_flat_zero_trade_run_with_denials() {
    let r = TradingRecord {
        n_trades: 0,
        equity_curve: vec![1000.0, 1000.0, 1000.0],
        source: TradingRecordSource::Backtest(TradingRecordSimulator {
            dropped: vec![typed(
                "BTCUSDT",
                RefusalOrderDenial::InsufficientMargin.error_code(),
                1.0,
            )],
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = ZeroTradeReport::analyze(&r).expect("flat + zero trades must diagnose");
    assert_eq!(report.causes[0].code, ZeroTradeCauseCode::OrdersDenied);
}

#[test]
fn analyze_threads_the_warmup_field_through() {
    // Proves `TradingRecordSimulator::warmup` reaches the diagnosis: warmup (50) > the 10 flat steps.
    let r = TradingRecord {
        n_trades: 0,
        equity_curve: vec![1000.0; 10],
        source: TradingRecordSource::Backtest(TradingRecordSimulator {
            warmup: 50,
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = ZeroTradeReport::analyze(&r).expect("flat + zero trades must diagnose");
    assert_eq!(report.causes[0].code, ZeroTradeCauseCode::WarmupShortfall);
}

#[test]
fn analyze_empty_curve_is_no_data() {
    let report = analyze(0, Vec::new()).expect("empty curve is flat + zero trades");
    assert_eq!(report.causes[0].code, ZeroTradeCauseCode::NoData);
}

#[test]
fn equity_is_flat_recognizes_constant_and_empty_curves() {
    assert!(equity_is_flat(&[]));
    assert!(equity_is_flat(&[1000.0]));
    assert!(equity_is_flat(&[1000.0, 1000.0, 1000.0]));
    assert!(!equity_is_flat(&[1000.0, 1000.0, 1000.01]));
}

#[test]
fn display_numbers_the_ranked_causes() {
    let report = ZeroTradeReport {
        causes: vec![
            ZeroTradeCause {
                code: ZeroTradeCauseCode::OrdersDenied,
                headline: "H1".to_string(),
                detail: "D1".to_string(),
            },
            ZeroTradeCause {
                code: ZeroTradeCauseCode::StalePrice,
                headline: "H2".to_string(),
                detail: "D2".to_string(),
            },
        ],
    };
    let s = report.to_string();
    assert!(s.contains("probable cause"));
    assert!(s.contains("[1] H1"));
    assert!(s.contains("[2] H2"));
    assert!(s.contains("D1"));
}

#[test]
fn report_serializes_causes_as_an_array() {
    let report = ZeroTradeReport::analyze(&TradingRecord {
        n_trades: 0,
        equity_curve: vec![1000.0, 1000.0],
        ..Default::default()
    })
    .unwrap();
    let json = serde_json::to_string(&report).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v["causes"].is_array());
    assert_eq!(v["causes"][0]["code"], "no-orders");
}

/// **A cause's code is its old word, both ways**: the six tags `ZeroTradeCause::code` held as free text before it
/// was typed (the site and every saved `report.json` read them), and a word outside the six is refused at the
/// decode, never read as one of them.
#[test]
fn a_cause_code_is_its_old_word_both_ways_and_an_unknown_word_is_refused() {
    let words = [
        (ZeroTradeCauseCode::NoData, "no-data"),
        (ZeroTradeCauseCode::WarmupShortfall, "warmup-shortfall"),
        (ZeroTradeCauseCode::OrdersDenied, "orders-denied"),
        (ZeroTradeCauseCode::StalePrice, "stale-price"),
        (ZeroTradeCauseCode::SessionClosed, "session-closed"),
        (ZeroTradeCauseCode::NoOrders, "no-orders"),
    ];
    for (code, word) in words {
        assert_eq!(serde_json::to_value(code).unwrap(), serde_json::json!(word));
        assert_eq!(
            serde_json::from_value::<ZeroTradeCauseCode>(serde_json::json!(word)).unwrap(),
            code
        );
    }
    for unknown in ["no-trades", "No-Data", "no_data", ""] {
        let read = serde_json::from_value::<ZeroTradeCauseCode>(serde_json::json!(unknown));
        assert!(read.is_err(), "{unknown:?} read as {read:?}");
    }
    // The whole cause as a saved report wrote it, text for text.
    let saved = r#"{"code":"stale-price","headline":"H","detail":"D"}"#;
    let cause: ZeroTradeCause = serde_json::from_str(saved).unwrap();
    assert_eq!(cause.code, ZeroTradeCauseCode::StalePrice);
    assert_eq!(serde_json::to_string(&cause).unwrap(), saved);
}

/// **A row's sentence, whoever wrote it**: a typed row says its first example's refusal in the screen's words; a row
/// an older build wrote puts its first example's numbers back in its template; a row with no example (an older
/// server's summary) shows `…` in each hole; a refusal the screen cannot render shows the label.
#[test]
fn a_rows_sentence_is_its_first_refusal_or_its_template_with_the_numbers_put_back() {
    let words = |says: &KeptError| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &says.code()))
    };
    let typed_drops = [typed("BTCUSDT", sells(0.0629), 1.0), typed("BTCUSDT", sells(0.07), 1.0)];
    let (rows, details) = group_denials(typed_drops.iter().map(|d| (d, 1, None)));
    assert_eq!(
        denial_row_sentence(&rows[0].0, details.first(), words),
        "a spot account cannot sell more than it holds: it has 0, this sells 0.0629; nothing was sent"
    );
    let sentence = "it has 0, this sells 0.0629";
    let older = [worded("BTCUSDT", sentence, 1.0)];
    let (rows, details) = group_denials(older.iter().map(|d| (d, 1, None)));
    assert_eq!(denial_row_sentence(&rows[0].0, details.first(), words), sentence);
    let carrier = RefusalOrderDrop::Words { words: sentence.to_string() };
    assert_eq!(said(&carrier.error_code()), sentence, "an older build's words render as they are");
    assert_eq!(
        denial_row_sentence("it has #, this sells #", None, words),
        "it has …, this sells …"
    );
    assert_eq!(denial_row_sentence("insufficient-margin", None, words), "insufficient-margin");
    let unknown = DenialDetail {
        examples: vec![DenialExample {
            says: Some(KeptError::from(ErrorCode::of(vike_errors::ErrorId(7), []))),
            ..DenialExample::default()
        }],
        ..DenialDetail::default()
    };
    assert_eq!(
        denial_row_sentence("7", Some(&unknown), words),
        "error [#0000000000000007]",
        "a newer id shows raw, its number in brackets"
    );
}
