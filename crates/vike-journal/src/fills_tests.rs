//! `fills_from_journal`: the filter (only bare `Event::Fill` records, each execution once), the order
//! (journal order, never sorted) and the error (a missing directory is `JournalReadError::Io`).

use vike_execution::{GatewayEvent, Ingest};
use vike_model::EventRingCursor;
use vike_model::Venue;
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_order_sessions::test_support::table;

use super::*;
use crate::JournalFileConfig;
use crate::testutil::*;

fn fill(trade_id: &str, side: i32, px: f64, ts: i64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(trade_id).unwrap(),
        order_client_id: key("c1"),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: 1.0,
        last_price: px,
        commission: 0.1,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: "maker".into(),
        timestamp: ts,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

#[test]
fn only_fills_come_back_and_in_journal_order_not_time_order() {
    let dir = tmp_dir("fills-filter");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    // Journal order: a command (skipped), a LATER-stamped fill, a command, an EARLIER-stamped fill.
    j.append_command(1_000, &ingest(0)).unwrap();
    j.append_command(1_001, &Ingest::Event(Event::Fill(fill("a", 1, 100.0, 30)))).unwrap();
    j.append_command(1_002, &ingest(1)).unwrap();
    j.append_command(1_003, &Ingest::Event(Event::Fill(fill("b", -1, 110.0, 10)))).unwrap();
    drop(j);

    let fills = fills_from_journal::<OrderSessions>(&dir).unwrap();
    let got: Vec<(String, i64)> =
        fills.iter().map(|f| (f.trade_id.to_string(), f.timestamp)).collect();
    assert_eq!(
        got,
        [("a".to_string(), 30), ("b".to_string(), 10)],
        "journal order, commands dropped, nothing sorted"
    );
}

/// **A commission correction is folded into the fill it restates** (`Event::CommissionCorrection`, decision 0238), so the tearsheet
/// reads the commission the account holds: the LAST correction of an execution wins (each states the total over the fill), a
/// fill that named no commission currency takes the correction's, a fill nobody corrected is untouched, and a correction is no
/// fill of its own (the list holds two fills, not three records).
#[test]
fn a_commission_correction_is_folded_into_the_fill_it_restates() {
    let adjustment = |trade_id: &str, extra: f64| {
        Ingest::Event(Event::CommissionCorrection(vike_model::events::CommissionCorrectionEvent {
            trade_id: TradeId::new(trade_id).unwrap(),
            order_client_id: key("c1"),
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            last_price: 100.0,
            extra_commission: extra,
            commission_asset: vike_model::Asset::from_word("USDT"),
            timestamp: 99,
        }))
    };
    let dir = tmp_dir("fills-fee-correction");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    let mut unknown = fill("a", 1, 100.0, 30);
    unknown.commission = 0.0;
    unknown.commission_asset = None;
    j.append_command(1_000, &Ingest::Event(Event::Fill(unknown))).unwrap();
    j.append_command(1_001, &Ingest::Event(Event::Fill(fill("b", -1, 110.0, 40)))).unwrap();
    j.append_command(1_002, &adjustment("a", 1.25)).unwrap();
    j.append_command(1_003, &adjustment("a", 1.40)).unwrap();
    j.append_command(1_004, &adjustment("b", 0.05)).unwrap();
    drop(j);

    let fills = fills_from_journal::<OrderSessions>(&dir).unwrap();
    assert_eq!(fills.len(), 2);
    assert_eq!(
        (fills[0].commission, vike_model::asset_word(&fills[0].commission_asset)),
        (1.40, "USDT")
    );
    assert!((fills[1].commission - 0.15).abs() < 1e-12, "{}", fills[1].commission);
}

/// **A correction restates ITS symbol's fill** (the stored door reads it alike: `vike_data::ExecFillRow`'s
/// `fill_events`): binance numbers trades per symbol, so `a` names a fill on BTCUSDT and another on ETHUSDT, and a
/// correction of the ETHUSDT one leaves the BTCUSDT commission as it was.
#[test]
fn a_correction_of_one_symbols_fill_leaves_the_same_id_on_another_symbol() {
    let dir = tmp_dir("fills-fee-correction-per-symbol");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    let eth = FillEvent { symbol: "ETHUSDT".into(), ..fill("a", 1, 100.0, 30) };
    j.append_command(1_000, &Ingest::Event(Event::Fill(fill("a", 1, 100.0, 30)))).unwrap();
    j.append_command(1_001, &Ingest::Event(Event::Fill(eth))).unwrap();
    let correction = vike_model::events::CommissionCorrectionEvent {
        trade_id: TradeId::new("a").unwrap(),
        order_client_id: key("c1"),
        venue: Venue::Binance,
        symbol: "ETHUSDT".into(),
        last_price: 100.0,
        extra_commission: 0.5,
        commission_asset: vike_model::Asset::from_word("USDT"),
        timestamp: 99,
    };
    j.append_command(1_002, &Ingest::Event(Event::CommissionCorrection(correction))).unwrap();
    drop(j);

    let commissions: Vec<(String, f64)> = fills_from_journal::<OrderSessions>(&dir)
        .unwrap()
        .iter()
        .map(|f| (f.symbol.to_string(), f.commission))
        .collect();
    assert_eq!(commissions, [("BTCUSDT".to_string(), 0.1), ("ETHUSDT".to_string(), 0.1 + 0.5)]);
}

/// **Why a door leaves those fills out, in the row's numbers**: 1,000 USD of inverse `BTC-PERPETUAL` from 60,000 to
/// 66,000 books +100 on the account and folds to +6,000,000 on a sheet, which reads every unit as linear 1.0. Left out,
/// the sheet holds nothing it cannot value.
#[test]
fn an_inverse_round_trip_is_100_on_the_account_and_no_trade_on_the_sheet() {
    use vike_analytics::{
        TradingResultsTableFillOrder, reconstruct_trades, trading_results_table_from_fills,
        without_non_default_contracts,
    };
    use vike_execution::{Account, BalanceMode};
    use vike_model::ContractValue;

    let symbol = "BTC-PERPETUAL";
    let on_deribit = |id: &str, side: i32, px: f64, ts: i64| FillEvent {
        venue: Venue::Deribit,
        symbol: symbol.into(),
        last_qty: 1_000.0,
        commission: 0.0,
        ..fill(id, side, px, ts)
    };
    let fills = vec![on_deribit("a", 1, 60_000.0, 1), on_deribit("b", -1, 66_000.0, 2)];

    let inverse = ContractValue::inverse(1.0);
    let grid = [(symbol.to_string(), inverse)].into_iter().collect();
    let mut account = Account::new(1.0, Venue::Deribit, Some(grid), BalanceMode::Delta);
    for f in &fills {
        account.apply_fill(f);
    }
    assert!((account.realized_pnl - 100.0).abs() < 1e-9, "{}", account.realized_pnl);
    assert_eq!(reconstruct_trades(&fills)[0].pnl, 6_000_000.0, "what the linear fold reads");

    let contracts = [(Venue::Deribit, symbol.to_string(), inverse)];
    let (kept, left) = without_non_default_contracts(fills, &contracts);
    assert!(kept.is_empty());
    assert_eq!(left[0].fills, 2);
    let sheet = trading_results_table_from_fills(
        kept,
        TradingResultsTableFillOrder::AsHeld,
        10_000.0,
        252.0,
    )
    .0;
    assert_eq!(sheet.metric(vike_analytics::metric_catalog::MetricId::NTrades), Some(0.0));
}

/// A fill that came over a gateway's trade link is journaled as an `Ingest::GatewayEvent` (v18),
/// and it is a fill: a tearsheet that ignored it would silently lose every trade of a tradehub that
/// runs behind a gateway. Journal order holds across the two doors.
#[test]
fn a_fill_that_came_over_a_gateway_is_a_fill() {
    let dir = tmp_dir("fills-gateway");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    let over_gateway = |f: FillEvent, seq: u64| {
        Ingest::GatewayEvent(Box::new(GatewayEvent {
            event: Event::Fill(f),
            route_key: vike_execution::testing::account_key("binance"),
            cursor: EventRingCursor { gateway_epoch: 3, sequence: seq, timestamp_ms: 0 },
        }))
    };
    j.append_command(1_000, &Ingest::Event(Event::Fill(fill("a", 1, 100.0, 30)))).unwrap();
    j.append_command(1_001, &over_gateway(fill("b", -1, 110.0, 10), 1)).unwrap();
    // a non-fill event over the gateway is skipped like any other
    j.append_command(
        1_002,
        &Ingest::GatewayEvent(Box::new(GatewayEvent {
            event: Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                order_client_id: vike_order_sessions::test_support::key("c1"),
                timestamp: 1,
            }),
            route_key: vike_execution::testing::account_key("binance"),
            cursor: EventRingCursor { gateway_epoch: 3, sequence: 2, timestamp_ms: 0 },
        })),
    )
    .unwrap();
    j.append_command(1_003, &over_gateway(fill("c", 1, 120.0, 20), 3)).unwrap();
    drop(j);

    let fills = fills_from_journal::<OrderSessions>(&dir).unwrap();
    let got: Vec<String> = fills.iter().map(|f| f.trade_id.to_string()).collect();
    assert_eq!(got, ["a", "b", "c"], "both doors, journal order, the lifecycle event skipped");
}

/// **A fill journaled again is read ONCE, as its first record** (bybit#DEMO, 2026-11-25: the gateway's history replay
/// delivered one fill 65 times and each delivery was journaled; the ledger folded the first). The same trade id on
/// another symbol is another execution (binance's ids are per symbol), and stays.
#[test]
fn a_fill_journaled_again_is_read_once() {
    let dir = tmp_dir("fills-repeated");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    let over_gateway = |f: FillEvent, seq: u64| {
        Ingest::GatewayEvent(Box::new(GatewayEvent {
            event: Event::Fill(f),
            route_key: vike_execution::testing::account_key("binance"),
            cursor: EventRingCursor { gateway_epoch: 3, sequence: seq, timestamp_ms: 0 },
        }))
    };
    let eth = FillEvent { symbol: "ETHUSDT".into(), ..fill("a", 1, 100.0, 30) };
    j.append_command(1_000, &over_gateway(fill("a", 1, 100.0, 30), 1)).unwrap();
    for seq in 2..5 {
        let restated = FillEvent { commission: 0.2, ..fill("a", 1, 100.0, 30) };
        j.append_command(1_000 + seq as i64, &over_gateway(restated, seq)).unwrap();
    }
    j.append_command(1_010, &over_gateway(eth, 9)).unwrap();
    drop(j);

    let fills = fills_from_journal::<OrderSessions>(&dir).unwrap();
    let got: Vec<(&str, String, f64)> =
        fills.iter().map(|f| (f.symbol.as_str(), f.trade_id.to_string(), f.commission)).collect();
    let a = || "a".to_string();
    assert_eq!(got, [("BTCUSDT", a(), 0.1), ("ETHUSDT", a(), 0.1)], "the first record, once");
}

#[test]
fn a_missing_directory_is_an_io_error_naming_the_journal() {
    let dir = tmp_dir("fills-missing");
    let err =
        fills_from_journal::<OrderSessions>(&dir.join("absent")).expect_err("no such journal");
    assert!(matches!(err, JournalReadError::Io(_)));
    assert!(err.to_string().starts_with("reading command journal: "), "{err}");
}

// ---- The journal door's OLD output, pinned through the new composition ---------------------------
//
// `vike-report`'s `tearsheet_from_journal(dir, seed, periods_per_year)` was `fills_from_journal` followed by an
// UNSORTED fold, and the tearsheet CLI's `build_realized` (which
// `crates/vike-trader/src/cmd/report/journal/mod.rs` records) spelled the same four
// steps. Both are now `fills_from_journal` + `vike_analytics::trading_results_table_from_fills` with
// `TradingResultsTableFillOrder::AsHeld`. The hashes are the OLD functions' output, recorded on a lane against the old
// code before the move (every catalog row's `f64::to_bits`, FNV-1a; the same constants pin the
// fold in `crates/vike-analytics/src/results_table_tests.rs`). Never re-pin one to make a test pass.
//
// ⚠ RE-PINNED ONCE, 2026-11-09, with the analytics pin and for the same owner-ordered change, not to
// pass: `mar_ratio` left the catalog, the schema went to 2 and the curve is one sample per UTC day.
// Was `ORDERED_HASH = 0x02bf_1fef_90ab_7a53`, `AS_HELD_HASH = 0xe3a1_5809_ee35_5d7e`.

mod door_pin {
    use vike_analytics::{
        TradingResultsTable, TradingResultsTableFillOrder, trading_results_table_from_fills,
    };

    use super::*;

    // RE-PINNED 2026-11-13 for the owner's phase-4 rename (P4.5c): the serialized key and catalog-id
    // words are spelled out; every value is the same (the comparisons beside each pin still pass).
    // Was `0xf478_fbbb_2f33_406e` / `0x81a7_131b_d75d_a061`. RE-PINNED 2026-12-23 for the owner's commission names:
    // the catalog's `total_fees` is `total_commissions`; every value is the same.
    // Was `0x4afc_2972_8f5a_24dc` / `0xb629_eee6_a899_8f7b`.
    const ORDERED_HASH: u64 = 0x8fb3_dd75_f355_1451;
    const AS_HELD_HASH: u64 = 0x9ce1_f33d_404f_af96;

    fn journal_of(tag: &str, fills: &[FillEvent]) -> Scratch {
        let dir = tmp_dir(tag);
        let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
        let mut j = Journal::open(&dir, config).unwrap();
        j.share_order_sessions(table());
        for (i, f) in fills.iter().enumerate() {
            j.append_command(1_000 + i as i64, &Ingest::Event(Event::Fill(f.clone()))).unwrap();
        }
        drop(j);
        dir
    }

    fn fnv(sheet: &TradingResultsTable) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let rows = sheet.rows().map(|(s, v)| (s.id.word(), v.map_or(u64::MAX, f64::to_bits)));
        for (id, b) in rows.chain([("schema", u64::from(sheet.schema))]) {
            for byte in id.bytes().chain(b.to_le_bytes()) {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    }

    fn door(dir: &Path) -> TradingResultsTable {
        let fills = fills_from_journal::<OrderSessions>(dir).unwrap();
        trading_results_table_from_fills(
            fills,
            TradingResultsTableFillOrder::AsHeld,
            10_000.0,
            252.0,
        )
        .0
    }

    #[test]
    fn a_time_ordered_journal_folds_to_the_old_tearsheet() {
        let fills = vec![
            fill("t1", 1, 100.0, 10),
            fill("t2", 1, 130.0, 20),
            fill("t3", -1, 150.0, 30),
            fill("t4", -1, 140.0, 40),
            fill("t5", -1, 120.0, 50),
            fill("t6", 1, 125.0, 60),
        ];
        // Same fixture as the analytics pin, whose quantities differ per fill: rebuild them here.
        let qty = [2.0, 1.0, 1.0, 2.0, 1.0, 1.0];
        let fills: Vec<FillEvent> =
            fills.into_iter().zip(qty).map(|(f, q)| FillEvent { last_qty: q, ..f }).collect();
        let dir = journal_of("door-ordered", &fills);
        assert_eq!(fnv(&door(&dir)), ORDERED_HASH);
    }

    #[test]
    fn a_journal_whose_timestamp_is_not_ascending_is_folded_as_read() {
        let mut fills =
            vec![fill("u1", -1, 110.0, 30), fill("u2", 1, 100.0, 10), fill("u3", 1, 105.0, 20)];
        fills[0].last_qty = 2.0;
        let dir = journal_of("door-unordered", &fills);
        let sheet = door(&dir);
        assert_eq!(fnv(&sheet), AS_HELD_HASH);
        assert_eq!(
            sheet.metric(vike_analytics::metric_catalog::MetricId::NTrades),
            Some(2.0),
            "journal order, not time order"
        );
    }
}
