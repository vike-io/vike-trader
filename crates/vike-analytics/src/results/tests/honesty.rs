//! The honesty counters, the realism stamp and "not recorded" rather than zero.

use super::*;
use vike_model::RefusalOrderDenial;

/// ⚠ **A clean run's table does not move.** Everything added here is conditional on something
/// having happened (`is_noteworthy`) or on a stamp existing, which is what keeps every report
/// fixture and every operator's muscle memory intact.
#[test]
fn a_clean_run_s_table_gains_no_row() {
    let report = TradingResults::from_record(Some("demo".into()), &sample_result(), 252.0);
    let table = report.to_string();
    assert!(!table.contains("honesty"), "a clean run printed an honesty block:\n{table}");
    assert!(!table.contains("realism"), "an unstamped run printed a realism row:\n{table}");
}

/// ⚠ **THE ITEM-3 DOOR, stated as a test.** `aggregate_denials` was always a free function and
/// the zero-trade gate was never inside it — the gate lived in
/// `ZeroTradeReport::analyze`, its only caller. So a run that traded 400 times with 3,000
/// orders refused by the margin gate had a reject ledger nothing ever read. Calling the same
/// function unconditionally is the whole fix.
#[test]
fn the_reject_ledger_reaches_a_run_that_traded() {
    let mut r = sample_result();
    let (margin, volume_cap) =
        (RefusalOrderDenial::InsufficientMargin, RefusalOrderDenial::VolumeCap);
    counters(&mut r).dropped = vec![
        denied("BTCUSDT", margin, 1.0),
        denied("BTCUSDT", margin, 2.0),
        denied("ETHUSDT", volume_cap, 3.0),
    ];
    counters(&mut r).intrabar_both_hit = 7;

    // The run traded, so the zero-trade analyzer declines it — which is exactly the state in
    // which the counters used to vanish.
    assert!(crate::zero_trade::ZeroTradeReport::analyze(&r).is_none());

    let report = TradingResults::from_record(None, &r, 252.0);
    let h = report.honesty.as_ref().expect("a composed report always carries the counters");
    assert_eq!(h.intrabar_both_hit, 7);
    assert_eq!(h.denials, vec![(label_of(margin), 2), (label_of(volume_cap), 1)]);
    assert!(h.is_noteworthy());

    // ...and it is VISIBLE, which is the half that was missing.
    let table = report.to_string();
    // This crate holds no words (`crate::zero_trade`'s module doc): the table prints the row's label.
    assert!(table.contains(&format!("{}: 2", label_of(margin))), "{table}");
    assert!(table.contains("intrabar_both_hit"), "{table}");
}

/// `warmup` is recorded and deliberately does not make the block print: essentially every
/// strategy declares one, so counting it would fire the block on every run and there would be
/// no signal left in it.
#[test]
fn a_warmup_alone_is_not_noteworthy() {
    let mut r = sample_result();
    counters(&mut r).warmup = 200;
    let report = TradingResults::from_record(None, &r, 252.0);
    let h = report.honesty.as_ref().unwrap();
    assert_eq!(h.warmup, 200);
    assert!(!h.is_noteworthy());
    assert!(!report.to_string().contains("honesty"));
}

/// The realism harm, as a test: a free run and a costed one must not print the same table. Each
/// stamped table says what it was charged, in words, under the name; an unstamped one adds nothing.
#[test]
fn a_stamped_run_says_what_it_was_charged_and_an_unstamped_one_adds_nothing() {
    use crate::realism::{RealismStamp, RealismStampCosts};
    let base = TradingResults::from_record(None, &sample_result(), 252.0);
    let stamped = |commissions: &str, charged_nothing: Option<&str>| {
        base.clone().with_realism(RealismStamp::new(
            [("engine.fee_rate".to_string(), "0".to_string())],
            RealismStampCosts {
                commissions: commissions.to_string(),
                slippage: "none".to_string(),
                funding: "not applicable".to_string(),
            },
            charged_nothing.map(str::to_string),
        ))
    };

    let free = stamped("no commissions", Some("every fill was free: no commissions, no slippage"))
        .to_string();
    assert!(
        free.contains(
            "costs:         commissions: no commissions; slippage: none; funding: not applicable\n"
        ),
        "{free}"
    );
    let venue = stamped("venue commissions: binance, taker 0.1%, maker 0.1%", None).to_string();
    assert!(
        venue.contains("costs:         commissions: venue commissions: binance, taker 0.1%"),
        "{venue}"
    );
    for table in [&free, &venue] {
        assert!(!table.to_lowercase().contains("frictionless"), "{table}");
    }
    assert_ne!(free, venue);
    assert!(!base.to_string().contains("costs:"), "no stamp, no row: {base}");
}

/// A run booked in another currency than the dollar labels it, right under the name and its source,
/// because every money cell below is an amount of THAT currency; a dollar run's table does not move by
/// one byte.
#[test]
fn a_run_booked_off_the_dollar_labels_its_currency_and_a_dollar_run_does_not() {
    use crate::realism::{ACCOUNT_CURRENCY_KEY, RealismStamp};

    let base = TradingResults::from_record(Some("demo".into()), &sample_result(), 252.0);
    // A stamp carrying the ledger key alone (no cost words), so only the ledger label can move a row.
    let stamped = |currency: &str| {
        base.clone().with_realism(RealismStamp {
            values: [(ACCOUNT_CURRENCY_KEY.to_string(), currency.to_string())].into(),
            ..RealismStamp::default()
        })
    };

    let yen = stamped("JPY").to_string();
    assert_eq!(yen.lines().nth(2), Some("account_currency:   JPY"), "under the source:\n{yen}");
    assert!(yen.lines().nth(1).is_some_and(|l| l.starts_with("source:")), "{yen}");
    assert_eq!(yen.lines().next(), base.to_string().lines().next());

    assert_eq!(
        stamped(vike_model::DEFAULT_CURRENCY).to_string(),
        base.to_string(),
        "a dollar table moves no row"
    );
    assert_eq!(base.to_string().lines().filter(|l| l.starts_with("account_currency")).count(), 0);
}

/// A run of the vectorized kernel is LABELLED, in its text table (under the source) and as the first of its
/// rendered rows, which the CLI's summary, the Studio's Performance tab and every JSON document print; an event
/// run, stamped `events` or not stamped at all, moves no byte of either.
#[test]
fn a_vector_run_is_labelled_in_its_table_and_its_rows_and_an_event_run_is_not() {
    use crate::realism::{ENGINE_KEY, RealismStamp};
    use vike_model::run_request::engine::RunEngine;

    let base = TradingResults::from_record(Some("demo".into()), &sample_result(), 252.0);
    let stamped = |engine: &str| {
        base.clone().with_realism(RealismStamp {
            values: [(ENGINE_KEY.to_string(), engine.to_string())].into(),
            ..RealismStamp::default()
        })
    };

    let vector = stamped("vector");
    assert_eq!(vector.engine_label(), Some(RunEngine::Vector));
    let text = vector.to_string();
    assert_eq!(text.lines().nth(2), Some("engine:        vector"), "under the source:\n{text}");
    let rows = vector.rendered_rows();
    assert_eq!(rows[0], (crate::ENGINE_LABEL, "vector".to_string()));
    assert_eq!(rows[1..], base.rendered_rows()[..], "the metrics are what they were");

    // The label alone, where the run's whole stamp is not at hand (a summary): read the same way, and an event
    // run's results are not touched.
    let labelled = base.clone().with_engine_label(RunEngine::Vector);
    assert_eq!(labelled.engine_label(), Some(RunEngine::Vector));
    assert_eq!(labelled.rendered_rows(), rows);
    assert_eq!(base.clone().with_engine_label(RunEngine::Events), base);

    // an INVALID run keeps its INVALID row first, the label second
    let mut ruined = stamped("vector");
    ruined.invalid = Some("equity reached zero".to_string());
    let rows = ruined.rendered_rows();
    assert_eq!((rows[0].0, rows[1].0), (crate::INVALID_LABEL, crate::ENGINE_LABEL));

    for event in [stamped("events"), stamped("a word of a newer build"), base.clone()] {
        assert_eq!(event.engine_label(), None);
        assert_eq!(event.to_string(), base.to_string(), "an event table moves no row");
        assert_eq!(event.rendered_rows(), base.rendered_rows());
    }
}

/// ⚠ **"Not recorded" is not "zero".** A run whose report predates the extended block must say
/// so by name — rendering `0.0000` for its Sortino is the failure this whole `Option` exists to
/// prevent, and it would look exactly like a strategy with no downside.
#[test]
fn an_unrecorded_metric_says_so_rather_than_rendering_zero() {
    use crate::metric_catalog::{MetricSelection, parse_metric_selection};

    let old = a_finite_report(); // no extended block, as an older document reads back
    assert!(old.metric_value(crate::metric_catalog::MetricId::Sortino).is_none());

    let selection = parse_metric_selection("sortino").unwrap();
    assert!(selection.needs_extended());
    let rendered = old.render_metrics(&selection);
    assert!(rendered.contains("not recorded"), "{rendered}");
    assert!(!rendered.contains("0.0000"), "a zero would read as a real answer: {rendered}");

    // The two non-metric keywords answer the same way, each about its own block.
    assert!(old.render_metrics(&MetricSelection::Honesty).contains("not recorded"));
    assert!(old.render_metrics(&MetricSelection::Realism).contains("not recorded"));
}

/// The long-form block, the counters and the stamp all survive the round trip — they are keys
/// of `report.json`, which is the document a reading verb holds.
#[test]
fn the_three_new_blocks_round_trip_and_stay_optional() {
    let mut r = sample_result();
    counters(&mut r).dropped = vec![denied("BTCUSDT", RefusalOrderDenial::BelowMinQty, 0.1)];
    let written = TradingResults::from_record(Some("demo".into()), &r, 252.0).with_realism(
        crate::realism::RealismStamp::new(
            [("engine.slippage".to_string(), "0.0001".to_string())],
            crate::realism::RealismStampCosts::default(),
            None,
        ),
    );

    let json = serde_json::to_string(&written).unwrap();
    let back: TradingResults = serde_json::from_str(&json).unwrap();

    // Exact on the counts, tolerant on the float — serde_json's default (non-`float_roundtrip`)
    // parser is not always bit-exact on the way back in, the documented limitation
    // `json_round_trips` above already states.
    let (a, b) = (back.extended.as_ref().unwrap(), written.extended.as_ref().unwrap());
    assert_eq!(a.consecutive_wins, b.consecutive_wins);
    assert!(
        (a.sortino - b.sortino).abs() <= b.sortino.abs() * 1e-9 + 1e-12,
        "sortino {} vs {}",
        a.sortino,
        b.sortino
    );
    assert_eq!(back.honesty.as_ref().unwrap().denials.len(), 1);
    let says = |r: &TradingResults| -> Vec<Option<vike_errors::KeptError>> {
        let details = &r.honesty.as_ref().unwrap().denial_details;
        details.iter().flat_map(|d| &d.examples).map(|e| e.says.clone()).collect()
    };
    assert_eq!(says(&back), says(&written), "each example's refusal reads back");
    assert!(says(&back).iter().all(Option::is_some));
    assert_eq!(back.realism.as_ref().unwrap().get("engine.slippage"), Some("0.0001"));

    // ...and a document that carries none of the three still parses, which is what makes them
    // safe to add to a file already on people's disks.
    let bare = oldest_report(None);
    let old: TradingResults = serde_json::from_str(&bare).unwrap();
    assert!(old.extended.is_none() && old.honesty.is_none() && old.realism.is_none());
}

/// **A refused order of a non-finite size does not cost the report its decode** (decision 0078's amendment of
/// 2026-11-19): JSON writes a NaN or an infinity as `null`, which no `f64` reads back, so a denial example keeps its
/// size only when finite. The report round-trips, and the example says no size rather than a false one.
#[test]
fn a_non_finite_refused_size_round_trips_through_the_report() {
    // The refusal names the size, so a non-finite one is a text param (`vike_errors::ParamValue::float`).
    let drop = |size: f64| vike_model::OrderDrop {
        symbol: "BTCUSDT".into(),
        reason: vike_errors::KeptError::from(
            vike_risk::RefusalExecutionRisk::OverAccountExposure { projected: size, cap: 100.0 }
                .code(),
        ),
        size,
        weight: 1.0,
    };
    let mut r = sample_result();
    counters(&mut r).dropped = vec![drop(f64::NAN), drop(f64::INFINITY), drop(2.5)];
    let report = TradingResults::from_record(None, &r, 252.0);
    let text = serde_json::to_string(&report).unwrap();
    let back: TradingResults = serde_json::from_str(&text).expect("the report reads back");
    let honesty = back.honesty.expect("the honesty block");
    let sizes: Vec<Option<f64>> =
        honesty.denial_details.iter().flat_map(|d| &d.examples).map(|e| e.size).collect();
    assert_eq!(honesty.denials.iter().map(|(_, n)| n).sum::<u64>(), 3);
    assert_eq!(sizes, vec![None, None, Some(2.5)]);
}

/// **The text report says each refused row as it did before the reason was typed** (decision 0078's amendment of
/// 2026-12-13: words appear only at display, and they do appear there): a run whose drops carry typed refusals, its
/// table printed with the binary's renderer (`TradingResults::text` with `vike_errors_table::words_of`, what the
/// `backtest` CLI hands it), is byte for byte the table of the same run whose drops held those refusals' words, as
/// an older build printed it. With no renderer the plain `Display` prints each row's label, its id's number.
#[test]
fn the_text_reports_honesty_block_says_each_refusal_as_before() {
    let spot = |qty: f64| vike_risk::RefusalExecutionRisk::CashOversell { free: 0.0, qty }.code();
    let codes = [
        RefusalOrderDenial::InsufficientMargin.error_code(),
        spot(0.0629),
        spot(0.0631),
        RefusalOrderDenial::VolumeCap.error_code(),
    ];
    let words = |says: &vike_errors::KeptError| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &says.code()))
    };
    let report_of = |reasons: Vec<vike_errors::KeptError>| {
        let mut r = sample_result();
        counters(&mut r).dropped = reasons
            .into_iter()
            .map(|reason| vike_model::OrderDrop {
                symbol: "BTCUSDT".into(),
                reason,
                size: 1.0,
                weight: 1.0,
            })
            .collect();
        TradingResults::from_record(None, &r, 252.0)
    };
    let typed = report_of(codes.iter().map(|c| vike_errors::KeptError::from(*c)).collect());
    let older = report_of(
        codes
            .iter()
            .map(|c| {
                let said = vike_errors_table::words_of(vike_errors::HubKey::LOCAL, c);
                vike_errors::KeptError::from(
                    vike_model::RefusalOrderDrop::Words { words: said }.error_code(),
                )
            })
            .collect(),
    );
    let text = typed.text(&words).to_string();
    assert_eq!(
        text,
        older.to_string(),
        "the typed run's table is the older build's, byte for byte"
    );
    assert!(text.contains("    insufficient-margin: 1\n"), "{text}");
    assert!(
        text.contains("    a spot account cannot sell more than it holds: it has #, this sells #; nothing was sent: 2\n"),
        "{text}"
    );
    assert!(text.contains("    volume_cap: 1\n"), "{text}");
    let plain = typed.to_string();
    let margin = label_of(RefusalOrderDenial::InsufficientMargin);
    assert!(plain.contains(&format!("    {margin}: 1\n")), "no renderer, the label: {plain}");
}
