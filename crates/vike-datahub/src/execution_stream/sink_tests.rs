//! The sink's mapping, one record at a time, and the two store reads it makes: no socket and no cursor.

use std::sync::Arc;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_datahub_client::execution_stream::{
    ExecutionForecastWire, ExecutionPositionSnapshotAccountWire, ExecutionPositionSnapshotWire,
    ExecutionReportCommissionCorrectionWire, ExecutionReportFillWire, ExecutionReportOrderWire,
    ExecutionUnverifiedWire,
};
use vike_model::AccountPosition;
use vike_model::events::PositionSide;

use super::*;

const JOURNAL: &str = "0123456789abcdef0123456789abcdef";

fn report(order_client_id: &str) -> ExecutionReportWire {
    ExecutionReportWire {
        caused_by_sequence: 40,
        at_ms: 1_000,
        ownership: ExecutionOwnership::Ours,
        account: Some("ALT".into()),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        order_client_id: order_client_id.into(),
        venue_order_id: Some("v-9".into()),
        mount_id: Some("maker-a".into()),
        order: None,
        fill: None,
        commission_correction: None,
    }
}

fn fill() -> ExecutionReportFillWire {
    ExecutionReportFillWire {
        trade_id: "t1".into(),
        side: 1,
        qty: 0.5,
        price: 65_000.0,
        commission: 0.13,
        commission_asset: "BNB".into(),
        liquidity_side: "maker".into(),
        mark_price: Some(65_001.0),
        position_side: Some("LONG".into()),
        quote_currency: None,
        account_per_quote: None,
    }
}

fn order() -> ExecutionReportOrderWire {
    ExecutionReportOrderWire {
        side: 1,
        qty: 1.0,
        order_type: "LIMIT".into(),
        status: "PARTIALLY_FILLED".into(),
        price: Some(65_000.0),
        trigger_price: None,
        filled_qty: 0.5,
        average_fill_price: 65_000.0,
        error: None,
        cancel_cause: None,
    }
}

fn record(sequence: u64, body: ExecutionRecordBodyWire) -> ExecutionRecordWire {
    ExecutionRecordWire {
        sequence,
        previous_sequence: sequence.checked_sub(1),
        recorded_ms: 1_005,
        body,
    }
}

fn window(records: &[ExecutionRecordWire]) -> Window<'_> {
    Window {
        journal_id: JOURNAL,
        after: Some(0),
        through: 99,
        records,
        first_contact_through: 0,
        generation: 3,
    }
}

/// **One record alone makes a whole row**: a fill on a known order yields one `exec_fill` row and one `exec_order`
/// row, every field from the record itself; a commission correction is `commission_correction_row`'s shape; a forecast is its
/// row at the record's time; an unverified record is a gap row; and a FOREIGN report carries no mount.
#[test]
fn one_record_alone_makes_a_whole_row() {
    let commission = ExecutionReportCommissionCorrectionWire {
        corrects_trade_id: "t1".into(),
        commission: 0.25,
        commission_asset: "BNB".into(),
        price: 65_000.0,
    };
    let records = [
        record(
            41,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                fill: Some(fill()),
                order: Some(order()),
                ..report("c1")
            })),
        ),
        record(
            42,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                commission_correction: Some(commission),
                ownership: ExecutionOwnership::Foreign,
                ..report("c1")
            })),
        ),
        record(
            43,
            ExecutionRecordBodyWire::Forecast(ExecutionForecastWire {
                mount_id: "maker-a".into(),
                venue: "binance".into(),
                symbol: "BTCUSDT".into(),
                value: 0.7,
                horizon_ms: 60_000,
                confidence: None,
            }),
        ),
        record(
            44,
            ExecutionRecordBodyWire::Unverified(ExecutionUnverifiedWire {
                journal_id: JOURNAL.into(),
                after_sequence: 30,
                through_sequence: 39,
                from_ms: Some(1),
                to_ms: Some(2),
                order_client_ids: vec!["c1".into()],
                reason: "a snapshot-only restore".into(),
            }),
        ),
    ];
    let rows = rows_of(&window(&records), 7);
    let series = (SeriesOrigin::venue(Venue::Binance), "BTCUSDT".to_string());
    let fills = &rows.fills[&series];
    assert_eq!(
        fills[0],
        ExecFillRow {
            ts: 1_000,
            trade_id: "t1".into(),
            order_client_id: "c1".into(),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 0.5,
            px: 65_000.0,
            commission: 0.13,
            mark_price: Some(65_001.0),
            liquidity_side: "maker".into(),
            commission_asset: "BNB".into(),
            venue_order_id: Some("v-9".into()),
            account: Some("ALT".into()),
            position_side: Some("LONG".into()),
            corrects_trade_id: None,
            correction_seq: None,
            mount_id: Some("maker-a".into()),
            received_ms: None,
            ownership: Some(OWNERSHIP_OURS.into()),
            journal_sequence: Some(41),
            journal_generation: Some(3),
            quote_currency: None,
            account_per_quote: None,
        }
    );
    assert_eq!(
        fills[1],
        ExecFillRow {
            ts: 1_000,
            trade_id: String::new(),
            order_client_id: "c1".into(),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: 0,
            qty: 0.0,
            px: 65_000.0,
            commission: 0.25,
            mark_price: None,
            liquidity_side: String::new(),
            commission_asset: "BNB".into(),
            venue_order_id: Some("v-9".into()),
            account: Some("ALT".into()),
            position_side: None,
            corrects_trade_id: Some("t1".into()),
            correction_seq: Some(40),
            mount_id: None,
            received_ms: Some(1_005),
            ownership: Some(OWNERSHIP_FOREIGN.into()),
            journal_sequence: Some(42),
            journal_generation: Some(3),
            quote_currency: None,
            account_per_quote: None,
        },
        "a foreign report's mount is dropped whatever it said"
    );
    assert_eq!(
        rows.orders[&series],
        vec![ExecOrderRow {
            ts: 1_000,
            order_client_id: "c1".into(),
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: "LIMIT".into(),
            status: "PARTIALLY_FILLED".into(),
            price: Some(65_000.0),
            trigger_price: None,
            venue_order_id: Some("v-9".into()),
            filled_qty: 0.5,
            avg_fill_px: 65_000.0,
            account: Some("ALT".into()),
            mount_id: Some("maker-a".into()),
            ownership: Some(OWNERSHIP_OURS.into()),
            journal_sequence: Some(41),
            journal_generation: Some(3),
            reason: None,
            cancel_cause: None,
            error: None,
        }]
    );
    assert_eq!(
        rows.forecasts[&series],
        vec![ExecForecastRow {
            ts: 1_005,
            mount_id: "maker-a".into(),
            value: 0.7,
            horizon_ms: 60_000,
            confidence: None,
        }]
    );
    assert_eq!(
        rows.unverified,
        vec![ExecutionStreamGapRow {
            journal_id: JOURNAL.into(),
            kind: GAP_UNVERIFIED.into(),
            after_sequence: 30,
            resumes_at_sequence: 40,
            lost_from_ms: Some(1),
            lost_to_ms: Some(2),
            noted_ms: 7,
            reason: Some("a snapshot-only restore".into()),
            order_client_ids: vec!["c1".into()],
        }]
    );
    assert_eq!(rows.counts, SinkCounts::default());
}

/// **A refusal that carries its `error` keeps it through the sink** (SPEC_NO_TEXT Q3): the typed error is the order
/// row's `error`, with no words beside it (the row's `reason` column, kept for older rows, is written empty).
/// **A fill booked at a rate stores both columns** (decision 0243 item 6): a stamped wire fill writes its quote
/// currency and its rate on the fill row as the stream stated them, and an unstamped one writes neither.
#[test]
fn a_fill_booked_at_a_rate_stores_its_quote_currency_and_rate() {
    let stamped = ExecutionReportFillWire {
        quote_currency: Some("JPY".into()),
        account_per_quote: Some(1.0 / 150.0),
        ..fill()
    };
    let records = [
        record(
            1,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                fill: Some(stamped),
                ..report("c1")
            })),
        ),
        record(
            2,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                fill: Some(ExecutionReportFillWire { trade_id: "t2".into(), ..fill() }),
                ..report("c1")
            })),
        ),
    ];
    let rows = rows_of(&window(&records), 7);
    let fills = &rows.fills[&(SeriesOrigin::venue(Venue::Binance), "BTCUSDT".to_string())];
    let stated: Vec<_> =
        fills.iter().map(|r| (r.quote_currency.as_deref(), r.account_per_quote)).collect();
    assert_eq!(stated, [(Some("JPY"), Some(1.0 / 150.0)), (None, None)]);
}

#[test]
fn a_refusal_with_its_error_keeps_it_through_the_sink() {
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let code = vike_model::RefusalOrderDenial::MountStopped.error_code();
    let denied =
        ExecutionReportOrderWire { status: "DENIED".into(), error: Some(code.into()), ..order() };
    let records = [record(
        1,
        ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
            venue_order_id: None,
            order: Some(denied),
            ..report("c-denied")
        })),
    )];
    write_window(store.as_ref(), &window(&records), 0, None, &|_| false).expect("written");
    let rows = store.scan_exec_orders(SeriesOrigin::venue(Venue::Binance), "BTCUSDT").unwrap();
    assert_eq!(
        rows.iter().map(|r| (r.reason.as_deref(), r.error.clone())).collect::<Vec<_>>(),
        vec![(None, Some(vike_errors::KeptError::from(code)))]
    );
}

/// **A window held while the store refuses writes its error's words** (`vike_errors::KeptError`): a refusal whose
/// error holds the venue's words is held while `TEXT_SLOTS` × 2 newer texts push its own handle out of this process's
/// text table; the row the window writes still says them, never `<evicted>`.
#[test]
fn a_held_window_writes_its_errors_words_after_the_text_table_dropped_them() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS};
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let words = "the venue said: -2010 account has insufficient balance";
    let code = ErrorCode::of(ErrorId(1), [ParamValue::text(words), ParamValue::Uint(7)]);
    let ParamValue::Text(handle) = code.params()[0] else { unreachable!("a text param") };
    let rejected =
        ExecutionReportOrderWire { status: "REJECTED".into(), error: Some(code.into()), ..order() };
    let records = [record(
        1,
        ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
            order: Some(rejected),
            ..report("c-rejected")
        })),
    )];
    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = vike_errors::TextId::new(&format!("a newer text {n}"));
    }
    assert!(handle.get().is_none(), "the table dropped the refusal's own text");
    write_window(store.as_ref(), &window(&records), 0, None, &|_| false).expect("written");
    let rows = store.scan_exec_orders(SeriesOrigin::venue(Venue::Binance), "BTCUSDT").unwrap();
    let json = serde_json::to_string(&rows[0].error.as_ref().map(vike_errors::code_serde::Bare))
        .expect("serializes");
    assert!(json.contains(words) && !json.contains("<evicted>"), "{json}");
}

/// A venue that is no catalog venue, a symbol the store cannot name and an order row with no order client id are
/// SKIPPED and counted, never the window; a user name is filed under its store name.
#[test]
fn a_record_the_store_cannot_name_is_skipped_and_counted() {
    let records = [
        record(
            1,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                venue: "../etc".into(),
                fill: Some(fill()),
                ..report("c1")
            })),
        ),
        record(
            2,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                symbol: String::new(),
                fill: Some(fill()),
                ..report("c1")
            })),
        ),
        record(
            3,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                order: Some(order()),
                ..report("")
            })),
        ),
        record(
            4,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                venue: "hyperliquid".into(),
                symbol: "XYZ:TSLAUSDC.P".into(),
                fill: Some(fill()),
                ..report("c1")
            })),
        ),
        record(
            5,
            ExecutionRecordBodyWire::PositionSnapshot(ExecutionPositionSnapshotWire {
                accounts: vec![
                    ExecutionPositionSnapshotAccountWire {
                        venue: "../etc".into(),
                        account: "MAIN".into(),
                        positions: Vec::new(),
                        unknown: None,
                    },
                    ExecutionPositionSnapshotAccountWire {
                        venue: "binance".into(),
                        account: "MAIN".into(),
                        positions: vec![AccountPosition {
                            symbol: "BTCUSDT".into(),
                            position_side: PositionSide::Both,
                            size: -1.0,
                            average_price: 99.5,
                        }],
                        unknown: None,
                    },
                ],
            }),
        ),
    ];
    let rows = rows_of(&window(&records), 0);
    assert_eq!(rows.counts.unnamed, 4, "the snapshot's account on no catalog venue too");
    let filed: Vec<_> = rows.fills.keys().cloned().collect();
    assert_eq!(
        filed,
        vec![(SeriesOrigin::venue(Venue::Hyperliquid), "XYZ-TSLAUSDC.P".to_string())]
    );
    assert_eq!(rows.fills[&filed[0]][0].symbol, "XYZ:TSLAUSDC.P", "the row keeps the booked name");
    assert_eq!(
        rows.account_positions,
        vec![ExecutionAccountPositionsRow {
            journal_id: JOURNAL.into(),
            generation: 3,
            sequence: 5,
            as_of_ms: 1_005,
            venue: "binance".into(),
            account: "MAIN".into(),
            unknown: None,
            positions: vec![AccountPosition {
                symbol: "BTCUSDT".into(),
                position_side: PositionSide::Both,
                size: -1.0,
                average_price: 99.5,
            }],
        }],
        "one row per account, under the window's journal and generation, the record's sequence and time"
    );
}

/// **A late fill without a venue order id takes its order's** (a fill after a restart, on an order the OMS no
/// longer holds): from the newest order row of that order in the same series, the window's own first, else the
/// store's. With none it stays `None`, counted.
#[test]
fn a_late_fill_without_a_venue_order_id_takes_its_orders() {
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let stored = ExecOrderRow {
        ts: 10,
        order_client_id: "c-old".into(),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: "LIMIT".into(),
        status: "CANCELED".into(),
        price: Some(1.0),
        trigger_price: None,
        venue_order_id: Some("v-old".into()),
        filled_qty: 0.0,
        avg_fill_px: 0.0,
        account: Some("ALT".into()),
        mount_id: None,
        ownership: Some(OWNERSHIP_OURS.into()),
        journal_sequence: Some(3),
        journal_generation: None,
        reason: None,
        cancel_cause: None,
        error: None,
    };
    store
        .append_exec_orders(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", &[stored], Some("seed"))
        .unwrap();
    let late = |id: &str, trade: &str| ExecutionReportWire {
        venue_order_id: None,
        fill: Some(ExecutionReportFillWire { trade_id: trade.into(), ..fill() }),
        ..report(id)
    };
    let records = [
        record(5, ExecutionRecordBodyWire::Report(Box::new(late("c-old", "t1")))),
        record(
            6,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                venue_order_id: Some("v-new".into()),
                order: Some(order()),
                ..report("c-new")
            })),
        ),
        record(7, ExecutionRecordBodyWire::Report(Box::new(late("c-new", "t2")))),
        record(8, ExecutionRecordBodyWire::Report(Box::new(late("c-gone", "t3")))),
    ];
    let w = Window {
        journal_id: JOURNAL,
        after: Some(4),
        through: 8,
        records: &records,
        first_contact_through: 0,
        generation: 1,
    };
    let written = write_window(store.as_ref(), &w, 0, None, &|_| false).expect("written");
    assert_eq!(written.counts.venue_order_id_unknown, 1, "c-gone has no order row");
    let ids: Vec<(String, Option<String>)> = store
        .scan_exec_fills(SeriesOrigin::venue(Venue::Binance), "BTCUSDT")
        .unwrap()
        .into_iter()
        .map(|r| (r.trade_id, r.venue_order_id))
        .collect();
    assert_eq!(
        ids,
        vec![
            ("t1".to_string(), Some("v-old".to_string())),
            ("t2".to_string(), Some("v-new".to_string())),
            ("t3".to_string(), None),
        ]
    );
}

/// **A paper order's fill names no venue order id, and that is no unknown** (spec B's B1): a paper book has no venue,
/// so its order's rows name none. Its fill is written with `None` and not counted, whether the order's row is in the
/// fill's own window or only in the store; a fill whose order no row holds still is.
#[test]
fn a_paper_orders_fill_without_a_venue_order_id_is_not_an_unknown() {
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let paper = |id: &str| ExecutionReportWire { venue_order_id: None, ..report(id) };
    let paper_fill = |id: &str, trade: &str| ExecutionReportWire {
        fill: Some(ExecutionReportFillWire { trade_id: trade.into(), ..fill() }),
        ..paper(id)
    };
    let accepted = [record(
        1,
        ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
            order: Some(order()),
            ..paper("p-stored")
        })),
    )];
    let first = write_window(store.as_ref(), &window(&accepted), 0, None, &|_| false);
    assert_eq!(first.expect("written").counts, SinkCounts::default());
    let records = [
        // the order's row in the fill's own window
        record(
            2,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                order: Some(order()),
                ..paper_fill("p-window", "t1")
            })),
        ),
        // the order's row only in the store
        record(3, ExecutionRecordBodyWire::Report(Box::new(paper_fill("p-stored", "t2")))),
        record(4, ExecutionRecordBodyWire::Report(Box::new(paper_fill("p-gone", "t3")))),
    ];
    let w = Window { after: Some(1), through: 4, ..window(&records) };
    let written = write_window(store.as_ref(), &w, 0, None, &|_| false).expect("written");
    assert_eq!(written.counts.venue_order_id_unknown, 1, "only p-gone has no order row");
    let ids: Vec<(String, Option<String>)> = store
        .scan_exec_fills(SeriesOrigin::venue(Venue::Binance), "BTCUSDT")
        .unwrap()
        .into_iter()
        .map(|r| (r.trade_id, r.venue_order_id))
        .collect();
    let none = |t: &str| (t.to_string(), None);
    assert_eq!(ids, vec![none("t1"), none("t2"), none("t3")]);
}

/// Below the free-space floor a window stores no forecast and says why; the fills are written as ever.
#[test]
fn below_the_floor_a_window_stores_no_forecast() {
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let records = [
        record(
            1,
            ExecutionRecordBodyWire::Forecast(ExecutionForecastWire {
                mount_id: "m".into(),
                venue: "binance".into(),
                symbol: "BTCUSDT".into(),
                value: 1.0,
                horizon_ms: 1,
                confidence: Some(0.5),
            }),
        ),
        record(
            2,
            ExecutionRecordBodyWire::Report(Box::new(ExecutionReportWire {
                fill: Some(fill()),
                ..report("c1")
            })),
        ),
    ];
    let floor = || Some("the disk is full".to_string());
    let written = write_window(store.as_ref(), &window(&records), 0, Some(&floor), &|_| false)
        .expect("written");
    assert_eq!(written.forecasts_held_back.as_deref(), Some("the disk is full"));
    assert_eq!(written.counts.forecasts_held_back, 1);
    let all = vike_data::TimestampRange { start: None, end: None };
    assert!(
        store
            .scan_forecasts(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", all)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.scan_exec_fills(SeriesOrigin::venue(Venue::Binance), "BTCUSDT").unwrap().len(),
        1
    );
}
