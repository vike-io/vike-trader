//! [`persist`]: two passes in a row, judged per divergence (the module doc).

use super::*;
use vike_model::events::{LiquiditySide, PositionSide};
use vike_model::{FillReport, PositionStatusReport};
use vike_order_sessions::test_support::{key, table};

fn orphan(order_client_id: &str) -> ReconcileDivergence {
    ReconcileDivergence::OrphanLocalOrder { order_client_id: key(order_client_id) }
}

/// A `BTCUSDT` drift: the venue holds `venue_qty`, the book `local_quantity`.
fn drift(venue_qty: f64, local_quantity: f64) -> ReconcileDivergence {
    ReconcileDivergence::PositionDrift {
        report: PositionStatusReport {
            venue: vike_model::Venue::Bybit,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: venue_qty,
            average_price: 100.0,
            timestamp: 1,
            margin_mode: Default::default(),
            isolated_margin: None,
            delta: None,
            collateral_rate: None,
        },
        local_quantity,
    }
}

fn missing_fill(trade_id: &'static str) -> ReconcileDivergence {
    ReconcileDivergence::MissingFill(FillReport {
        venue: vike_model::Venue::Bybit,
        symbol: "BTCUSDT".into(),
        trade_id: trade_id.into(),
        venue_order_id: "v1".into(),
        order_client_id: Some(key("c1")),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1,
    })
}

/// One pass that covers every kind and proves nothing.
fn pass(
    previous: &ReconcileStreak,
    raised: Vec<ReconcileDivergence>,
) -> (Vec<ReconcileDivergence>, ReconcileStreak) {
    persist(previous, raised, &table(), |_, _| true, |_| false)
}

/// The race: raised once, gone by the next pass. Nothing is confirmed and nothing is remembered.
#[test]
fn a_divergence_the_next_pass_no_longer_raises_is_never_confirmed() {
    let raised = vec![orphan("o-1"), drift(1.0, 0.0), missing_fill("t-1")];
    let (confirmed, streak) = pass(&ReconcileStreak::default(), raised);
    assert!(confirmed.is_empty(), "one pass is no proof: {confirmed:?}");
    assert!(!streak.is_empty(), "the pass is remembered");

    let (confirmed, streak) = pass(&streak, Vec::new());
    assert!(confirmed.is_empty());
    assert!(streak.is_empty(), "a covered pass that raised nothing drops every streak");
}

/// `pending` answers for what is raised and not confirmed yet, never for a standing divergence.
#[test]
fn pending_names_only_what_is_not_confirmed_yet() {
    let is_drift = |kind: ReconcileDivergenceKind| kind == ReconcileDivergenceKind::PositionDrift;
    let (_, streak) = pass(&ReconcileStreak::default(), vec![drift(1.0, 0.0), orphan("o-1")]);
    assert!(streak.pending(is_drift));
    let (_, streak) = pass(&streak, vec![drift(1.0, 0.0)]);
    assert!(!streak.pending(is_drift), "confirmed now");
    assert!(!streak.pending(|_| true), "and the orphan was dropped");
}

/// Raised by two passes in a row: confirmed on the second, and on every pass after it that still raises it.
#[test]
fn a_divergence_two_passes_in_a_row_raise_is_confirmed() {
    let raised = || vec![missing_fill("t-1"), drift(1.0, 0.0)];
    let (first, streak) = pass(&ReconcileStreak::default(), raised());
    assert!(first.is_empty());
    let (second, streak) = pass(&streak, raised());
    assert_eq!(second, raised(), "both, in the pass's order");
    let (third, _) = pass(&streak, raised());
    assert_eq!(third, raised(), "a standing divergence stays confirmed");
}

/// The orphan orders `resolve` folds into ONE row are judged one order at a time: two passes that each catch a
/// DIFFERENT order in flight confirm nothing, and an order missing on two passes in a row is confirmed alone.
#[test]
fn orphan_local_orders_are_judged_per_order() {
    let (_, streak) = pass(&ReconcileStreak::default(), vec![orphan("o-1")]);
    let (confirmed, streak) = pass(&streak, vec![orphan("o-2")]);
    assert!(confirmed.is_empty(), "another order each pass: {confirmed:?}");
    let (confirmed, _) = pass(&streak, vec![orphan("o-2"), orphan("o-3")]);
    assert_eq!(confirmed, vec![orphan("o-2")]);
}

/// A drift is the same divergence while its gap stands: the book and the venue may both move (the account keeps
/// trading beside a missed fill). A gap that flips is a new one (another fill in flight).
#[test]
fn a_position_drift_is_the_same_while_its_gap_stands() {
    let (_, streak) = pass(&ReconcileStreak::default(), vec![drift(0.003, 0.002)]);
    let (confirmed, _) = pass(&streak, vec![drift(0.005, 0.004)]);
    assert_eq!(confirmed.len(), 1, "the same one-lot gap after more trading");

    let (_, streak) = pass(&ReconcileStreak::default(), vec![drift(1.0, 0.0)]);
    let (confirmed, _) = pass(&streak, vec![drift(-1.0, 0.0)]);
    assert!(confirmed.is_empty(), "the gap flipped: another race");
}

/// A pass that cannot judge a kind keeps its streaks as they stood; the next pass that can, and raises it, confirms.
#[test]
fn a_pass_that_cannot_judge_a_kind_neither_breaks_nor_extends_its_streak() {
    let (_, streak) = pass(&ReconcileStreak::default(), vec![drift(1.0, 0.0)]);
    let no_positions =
        |kind: ReconcileDivergenceKind, _| kind != ReconcileDivergenceKind::PositionDrift;
    let (confirmed, streak) = persist(&streak, Vec::new(), &table(), no_positions, |_| false);
    assert!(confirmed.is_empty());
    assert!(!streak.is_empty(), "kept: the pass carried no position row");
    let (confirmed, _) = pass(&streak, vec![drift(1.0, 0.0)]);
    assert_eq!(confirmed.len(), 1);
}

/// The same for a position or a missed fill on a symbol the pass did not read: the key names the symbol, so a pass
/// that judges positions and fills but not `BTCUSDT` keeps both sightings.
#[test]
fn a_pass_that_did_not_read_a_symbol_neither_breaks_nor_extends_its_streak() {
    let raised = || vec![drift(1.0, 0.0), missing_fill("t-1")];
    let (_, streak) = pass(&ReconcileStreak::default(), raised());
    let unread_btc = |_, symbol: Option<Symbol>| symbol.is_none_or(|s| s != "BTCUSDT");
    let (_, streak) = persist(&streak, Vec::new(), &table(), unread_btc, |_| false);
    assert!(streak.pending(|_| true), "kept: the pass never asked about BTCUSDT");
    let fill = |kind: ReconcileDivergenceKind| kind == ReconcileDivergenceKind::MissingFill;
    assert!(streak.pending(fill), "the missed BTCUSDT fill too");
    let (confirmed, _) = pass(&streak, raised());
    assert_eq!(confirmed.len(), 2);
}

/// The order kinds name the symbol their order rests on: a per-symbol order read never asked about an unread one.
#[test]
fn the_order_kinds_name_their_orders_symbol() {
    let order = vike_model::OrderStatusReport {
        venue: vike_model::Venue::Bybit,
        symbol: "ETHUSDT".into(),
        venue_order_id: "v1".into(),
        order_client_id: None,
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: vike_model::OrderStatus::Accepted,
        timestamp: 1,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let terms = ReconcileDivergence::OrderTermsDrift {
        venue: "bybit".into(),
        symbol: "ETHUSDT".into(),
        order_client_id: key("c1"),
        price: Some((1.0, 2.0)),
        trigger_price: None,
        qty: None,
        timestamp: 1,
    };
    let unknown = ReconcileDivergence::UnknownOrder(order.clone());
    for d in [unknown, ReconcileDivergence::MissingTerminal { order }, terms] {
        assert_eq!(read_symbol(&d), Some(Symbol::new("ETHUSDT")), "{:?}", d.kind());
    }
}

/// What a fold explained is forgotten (decision 0043 as amended 2026-12-18): an entry of a kind a fill can explain
/// that the folded book no longer raises goes, pending or confirmed, so the same reading on the next pass is a first
/// sighting. One it still raises keeps its count; `MissingFill`, the order kinds and a kind the pass could not judge
/// are not touched.
#[test]
fn forget_explained_forgets_only_what_the_folded_book_no_longer_raises() {
    let raised = || vec![drift(1.0, 0.0), drift(2.0, 0.5), missing_fill("t-1"), orphan("o-1")];
    let (_, pending) = pass(&ReconcileStreak::default(), raised());

    // the fold explained the gap of 1.0; the folded book still raises the gap of 1.5
    let mut folded = pending.clone();
    folded.forget_explained(&[drift(2.0, 0.5)], &table(), |_, _| true);
    let (confirmed, _) = pass(&folded, raised());
    assert_eq!(
        confirmed,
        vec![drift(2.0, 0.5), missing_fill("t-1"), orphan("o-1")],
        "the explained gap is a first sighting again; the rest keep their count"
    );

    let (_, mut standing) = pass(&pending, raised());
    standing.forget_explained(&[], &table(), |_, _| true);
    let (confirmed, _) = pass(&standing, raised());
    assert_eq!(confirmed, vec![missing_fill("t-1"), orphan("o-1")], "a confirmed entry goes too");

    let mut blind = pending;
    blind.forget_explained(&[], &table(), |kind, _| kind != ReconcileDivergenceKind::PositionDrift);
    let (confirmed, _) = pass(&blind, raised());
    assert_eq!(confirmed, raised(), "kept: the pass could not judge positions");

    assert!(a_fill_can_explain(ReconcileDivergenceKind::BalanceDrift));
    assert!(!a_fill_can_explain(ReconcileDivergenceKind::MissingFill));
    assert!(!a_fill_can_explain(ReconcileDivergenceKind::OrphanLocalOrder));
}

/// A divergence other evidence proves is confirmed on its first pass, and the next pass finds it seen.
#[test]
fn a_proven_divergence_is_confirmed_at_once() {
    let proven = |d: &ReconcileDivergence| matches!(d, ReconcileDivergence::MissingFill(_));
    let raised = || vec![missing_fill("t-1"), orphan("o-1")];
    let (confirmed, streak) =
        persist(&ReconcileStreak::default(), raised(), &table(), |_, _| true, proven);
    assert_eq!(confirmed, vec![missing_fill("t-1")], "the orphan waits for its second pass");
    let (confirmed, _) = pass(&streak, raised());
    assert_eq!(confirmed, raised());
}
