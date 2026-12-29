//! The WELD: `apply_fill` refuses an already-folded `trade_id` on its own, with no help from
//! `Engine`. Every test here drives `Account` DIRECTLY — that is the point.

use super::*;
use vike_model::Venue;
use vike_model::events::FillEvent;
use vike_order_sessions::test_support::key;

fn fill(trade_id: &str, symbol: &str, side: i32, qty: f64, px: f64, comm: f64) -> FillEvent {
    FillEvent {
        trade_id: vike_model::events::TradeId::new(trade_id).expect("test ids are non-empty"),
        order_client_id: key("c1"),
        venue: Venue::Binance,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: comm,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

fn account() -> Account {
    Account::new(1.0, Venue::Binance, None, BalanceMode::Delta)
}

fn btc_key() -> PositionKey {
    (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"), PositionSide::Both)
}

/// THE INVARIANT. Folding one fill twice moves money exactly ONCE — every quantity, not just the
/// position: `balance` (the commission), `commissions_paid`, `commissions_by_asset`, `realized_pnl` and
/// `closed_pnls` — for a DIRECT caller, with no engine-side guard in front.
#[test]
fn applying_the_same_fill_twice_moves_money_exactly_once() {
    let mut a = account();
    let open = fill("t1", "BTCUSDT", 1, 2.0, 100.0, 0.5);

    assert_eq!(a.apply_fill(&open), FillFold::Applied);
    let after_one = (
        a.balance,
        a.commissions_paid,
        a.realized_pnl,
        a.positions[&btc_key()],
        a.closed_pnls.len(),
        a.commissions_by_asset
            .get(&vike_model::Asset::from_word("USDT").expect("an asset"))
            .copied(),
    );
    assert_eq!(a.balance.to_bits(), (-0.5_f64).to_bits(), "commission netted once");

    assert_eq!(a.apply_fill(&open), FillFold::Duplicate, "the SECOND fold is refused");
    assert_eq!(
        (
            a.balance,
            a.commissions_paid,
            a.realized_pnl,
            a.positions[&btc_key()],
            a.closed_pnls.len(),
            a.commissions_by_asset
                .get(&vike_model::Asset::from_word("USDT").expect("an asset"))
                .copied(),
        ),
        after_one,
        "a refused duplicate must not move ANY money-bearing field"
    );
    assert_eq!(a.duplicate_fills_refused, 1, "and the refusal is COUNTED, not silent");
    assert_eq!(a.colliding_fills_refused, 0, "same fill re-delivered is not a collision");
}

/// The equity delta of a re-delivery is EXACTLY zero — bitwise, not within a tolerance. Stated
/// separately because equity is the number an operator watches.
#[test]
fn the_equity_delta_of_a_redelivered_fill_is_bitwise_zero() {
    let mut a = account();
    let f = fill("t1", "BTCUSDT", 1, 2.0, 100.0, 0.5);
    a.apply_fill(&f);
    a.set_mark_from(vike_model::Venue::Binance, "BTCUSDT", 110.0, MarkSource::VenueMark, 0);
    let before = a.equity_all(1_000.0);
    for _ in 0..5 {
        assert_eq!(a.apply_fill(&f), FillFold::Duplicate);
    }
    assert_eq!(a.equity_all(1_000.0).to_bits(), before.to_bits());
    assert_eq!(a.duplicate_fills_refused, 5);
}

/// A realized-PnL round trip: the CLOSING fill re-delivered must not book its PnL twice. The
/// commission-only tests above would pass even if `fold` were re-run on a flat position, so this
/// exercises the `closed_pnls` push specifically.
#[test]
fn a_redelivered_closing_fill_does_not_realize_pnl_twice() {
    let mut a = account();
    a.apply_fill(&fill("t1", "BTCUSDT", 1, 2.0, 100.0, 0.0));
    assert_eq!(a.apply_fill(&fill("t2", "BTCUSDT", -1, 2.0, 110.0, 0.0)), FillFold::Applied);
    assert_eq!(a.closed_pnls.len(), 1);
    let realized = a.realized_pnl;

    assert_eq!(a.apply_fill(&fill("t2", "BTCUSDT", -1, 2.0, 110.0, 0.0)), FillFold::Duplicate);
    assert_eq!(a.closed_pnls.len(), 1, "no second closed PnL");
    assert_eq!(a.realized_pnl.to_bits(), realized.to_bits());
}

/// Distinct ids fold independently — the guard must not be a blanket "one fill per symbol".
#[test]
fn distinct_trade_ids_all_fold() {
    let mut a = account();
    for i in 0..4 {
        assert_eq!(
            a.apply_fill(&fill(&format!("t{i}"), "BTCUSDT", 1, 1.0, 100.0, 0.0)),
            FillFold::Applied
        );
    }
    assert_eq!(a.positions[&btc_key()].size, 4.0);
    assert_eq!(a.duplicate_fills_refused, 0);
    assert_eq!(a.seen_fill_ids().count(), 4);
}

/// The untagged-fill case has no fold test because it has no code: `TradeId::new` refuses the
/// empty string, so an unguardable fill cannot be constructed. The property is the type's, pinned
/// by `vike-model`'s `new_refuses_the_empty_string` /
/// `default_is_not_implemented_and_that_is_the_whole_point`.
#[test]
fn an_empty_trade_id_cannot_be_constructed_so_no_untagged_fill_exists() {
    assert!(vike_model::events::TradeId::new("").is_err(), "the whole branch rests on this");
}

/// THE NARROW-KEY HAZARD, made loud. Two DIFFERENT executions sharing one id string — reachable
/// today via binance/aster `t` and okx `tradeId` (per-SYMBOL venue sequences) on a multi-symbol
/// engine.
/// The second fill is still refused (see `apply_fill`'s doc for why folding on a mismatch is
/// worse), but it is reported as a COLLISION, counted separately and logged at ERROR — so a
/// dropped genuine fill can never be mistaken for a collapsed reconnect replay.
#[test]
fn a_trade_id_collision_is_reported_as_a_collision_not_a_replay() {
    let mut a = account();
    assert_eq!(a.apply_fill(&fill("7", "BTCUSDT", 1, 2.0, 100.0, 0.0)), FillFold::Applied);
    // Same id, DIFFERENT symbol — exactly the per-symbol-sequence shape.
    assert_eq!(a.apply_fill(&fill("7", "ETHUSDT", 1, 3.0, 50.0, 0.0)), FillFold::Collision);
    assert_eq!(a.colliding_fills_refused, 1);
    assert_eq!(a.duplicate_fills_refused, 0, "a collision is NOT a routine duplicate");
    // Same id, same symbol, DIFFERENT qty — the paper-counter shape within one symbol.
    assert_eq!(a.apply_fill(&fill("7", "BTCUSDT", 1, 9.0, 100.0, 0.0)), FillFold::Collision);
    assert_eq!(a.colliding_fills_refused, 2);
    // Nothing moved on either refusal.
    assert_eq!(a.positions[&btc_key()].size, 2.0);
    let eth: PositionKey =
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETHUSDT"), PositionSide::Both);
    assert!(!a.positions.contains_key(&eth));
}

/// The fingerprint deliberately EXCLUDES `commission` and `ts`, because binance perp's early
/// `TRADE_LITE` fill and its authoritative twin share one `t` and differ in exactly those fields.
/// Treating that designed-in pair as a collision would put an ERROR in front of every perp fill.
#[test]
fn a_redelivery_that_restates_only_commission_or_timestamp_is_a_duplicate_not_a_collision() {
    let mut a = account();
    assert_eq!(a.apply_fill(&fill("t1", "BTCUSDT", 1, 2.0, 100.0, 0.0)), FillFold::Applied);
    let mut authoritative = fill("t1", "BTCUSDT", 1, 2.0, 100.0, 0.4);
    authoritative.timestamp = 99;
    assert_eq!(a.apply_fill(&authoritative), FillFold::Duplicate);
    assert_eq!(a.colliding_fills_refused, 0);
    assert_eq!(a.balance.to_bits(), 0.0_f64.to_bits(), "the early fill carried no commission");
}

/// A SEEDED id (restored from `EngineSnapshot::seen_trade_ids`) carries no fingerprint, so a
/// refusal against it is a plain duplicate — never a false collision ERROR in front of a restart.
#[test]
fn a_seeded_id_refuses_without_claiming_a_collision() {
    let mut a = account();
    a.seed_seen_fill_ids(["t1".into()]);
    assert!(a.has_folded_fill(&"t1".into()));
    // Deliberately a DIFFERENT fill body than anything this session folded.
    assert_eq!(a.apply_fill(&fill("t1", "ETHUSDT", -1, 7.0, 5.0, 1.0)), FillFold::Duplicate);
    assert_eq!(a.colliding_fills_refused, 0, "an unknown fingerprint is not a collision");
    assert_eq!(a.duplicate_fills_refused, 1);
    assert_eq!(a.balance.to_bits(), 0.0_f64.to_bits());
}

/// `fill_print` is an IDENTITY hash, not arithmetic: it must separate the four fields it reads and
/// ignore the ones it does not. Guards against a lazy implementation that concatenates the symbol
/// and side into an ambiguous byte stream.
#[test]
fn fill_print_separates_the_identifying_fields() {
    let base = fill("x", "BTCUSDT", 1, 2.0, 100.0, 0.0);
    assert_eq!(fill_print(&base), fill_print(&fill("y", "BTCUSDT", 1, 2.0, 100.0, 9.9)));
    assert_ne!(fill_print(&base), fill_print(&fill("x", "ETHUSDT", 1, 2.0, 100.0, 0.0)));
    assert_ne!(fill_print(&base), fill_print(&fill("x", "BTCUSDT", -1, 2.0, 100.0, 0.0)));
    assert_ne!(fill_print(&base), fill_print(&fill("x", "BTCUSDT", 1, 2.5, 100.0, 0.0)));
    assert_ne!(fill_print(&base), fill_print(&fill("x", "BTCUSDT", 1, 2.0, 100.5, 0.0)));
    // The sentinel is never mintable, so a computed print can never be read as "unknown".
    assert_ne!(fill_print(&base), PRINT_UNKNOWN);
}

/// **No fold pays for the whole ledger.** A std map moved EVERY id in the one insert that doubled it:
/// 10-18 ms on the core thread at an account's 57,345th distinct fill, twice that at each doubling after.
/// 120,000 distinct fills pass the first two doublings; no table of the ledger may then have room for
/// more than one shard's ids (`trade_id_ledger::SHARD_IDS`), the most one insert can rehash, and every
/// id still dedups.
#[test]
fn no_fill_rehashes_more_than_one_shard_of_the_ledger() {
    let mut a = account();
    for i in 0..120_000 {
        let f = fill(&format!("t{i}"), "BTCUSDT", 1, 1.0, 100.0, 0.0);
        assert_eq!(a.apply_fill(&f), FillFold::Applied, "t{i}");
    }
    let largest = a.fill_ledger_largest_table();
    let shard = trade_id_ledger::SHARD_IDS;
    assert!(
        largest <= shard,
        "a table of the ledger has room for {largest} ids, more than a shard's {shard}"
    );
    assert_eq!(a.seen_fill_ids().count(), 120_000);
    for i in [0, 57_344, 57_345, 114_688, 119_999] {
        let f = fill(&format!("t{i}"), "BTCUSDT", 1, 1.0, 100.0, 0.0);
        assert_eq!(a.apply_fill(&f), FillFold::Duplicate, "t{i} folded once already");
    }
}

/// **The ledger keeps an id in the form its producer handed it** (the compile fence's P8: the producer keys a paper
/// trade id, and the engine's fold reads no text into a key). A paper book's fill comes keyed (`TradeId::paper`: the
/// in-process book, the gateway reader, a journal or snapshot read in its table), so a paper-SHAPED TEXT that reaches
/// the fold is a text no reader of ours keyed (a venue's), held as that text: never keyed in the engine's table, so
/// it is not our book's fill of the same words, and that fill folds on its own.
#[test]
fn a_paper_shaped_text_is_held_as_the_text_it_arrived_as() {
    let sessions = vike_order_sessions::OrderSessions::new();
    let minted = vike_model::events::TradeId::paper(sessions.parse("C-1"), 7);
    let written = minted.text_in(&sessions).to_string();
    assert_eq!(written, "paper-C-1-7");
    let mut a = account();
    let as_text = fill(&written, "BTCUSDT", 1, 1.0, 100.0, 0.0);
    assert!(as_text.trade_id.paper_parts().is_none(), "PREMISE: read outside every table, a text");
    assert_eq!(a.apply_fill_on_day(&as_text, 0, &sessions, 0), FillFold::Applied);
    assert!(!a.has_folded_fill(&minted), "the text was not keyed in the engine's table");
    assert!(a.has_folded_fill(&as_text.trade_id), "it is held as the text it arrived as");
    let ours = FillEvent { trade_id: minted, ..as_text.clone() };
    assert_eq!(a.apply_fill_on_day(&ours, 0, &sessions, 0), FillFold::Applied, "our own fill");
    assert_eq!(a.apply_fill_on_day(&as_text, 0, &sessions, 0), FillFold::Duplicate);
}
