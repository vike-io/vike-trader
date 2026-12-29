//! The shutdown seam: our restored resting order's fill at the journal's end.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- THE SHUTDOWN SEAM (the owner's "yes" of 2026-11-22, decisions 0043 and 0120 amended): our restored resting
// order's fill the restored ledger lacks is booked on its second pass in a row, whatever its stamp
// (`crates/vike-core/src/runtime/cold/reconcile.rs`'s `book_own_fills_filled_while_down`) ----

/// The restored journal's last record in the seam's restarts (the old tradehub's shutdown `Snapshot`), a minute before
/// this boot (`CoreConfig::restored_downtime_ms`'s first half).
const SEAM_JOURNAL_END: i64 = NOW - 60_000;

/// the CI box's fill of `S000204gbqnkk7c0jcnFS` on bybit#DEMO (venue time 09:25:19.548), on the clock of these cores: 401 ms
/// BEFORE the restored journal's last record (09:25:19.949), so outside the down window.
const SEAM_FILL: i64 = SEAM_JOURNAL_END - 401;

/// The trade id bybit gave that fill.
const SEAM_TRADE: &str = "18758aca-7873-41e8-9181-4a1f75294bbc";

/// A core on `venue`/`BTCUSDT`, the venue's one account, whose mount `maker-b` quotes through `next` over the ownership
/// file in `dir`; `restored`: the gate open and a restore that folded a journal ending at [`SEAM_JOURNAL_END`].
fn seam_boot(
    dir: &Scratch,
    venue: Venue,
    next: &NextQuote,
    events: &Events,
    restored: bool,
) -> Core {
    let mut mount = spy_mount(next, events);
    mount.venue = venue;
    let mut config = config_on(dir, vec![mount]);
    if restored {
        config = open(config);
        config.restored_downtime_ms = Some((SEAM_JOURNAL_END, NOW));
    }
    let mut engine = Engine::new(
        Account::new(10_000.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        venue,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.collect_applied_fills = true;
    core_of(engine, Vec::new(), config)
}

/// Tell `core`'s mount to quote a `q` buy of 1 at 100 on `venue`, and return the order client id it was given.
fn quote_on(core: &mut Core, next: &NextQuote, venue: &str) -> OrderClientId {
    *next.lock().unwrap() = Some(1);
    let venue = vike_model::Venue::from_word(venue).expect("a venue's word");
    core.drive_strategy_feed_status(venue, "BTCUSDT".into(), FeedStatus::Live);
    vike_order_sessions::test_support::name(
        core.hot.engine.client.submissions.last().expect("the mount quoted").order_client_id,
    )
}

/// Boot 1 on `venue` rests a `q` buy and dies; boot 2 restores it over the same file ([`seam_boot`]). Returns the
/// order client id and boot 2.
fn rest_one_on(dir: &Scratch, venue: Venue) -> (OrderClientId, Core) {
    let (next, events) = (cell(), Events::default());
    let mut first = seam_boot(dir, venue, &next, &events, false);
    let order_client_id = quote_on(&mut first, &next, venue.word());
    drop(first);
    (order_client_id, seam_boot(dir, venue, &next, &events, true))
}

/// The seam row on `venue`: `order_client_id`'s buy of 1 at 100 under [`SEAM_TRADE`], stamped [`SEAM_FILL`].
fn seam_row(venue: &str, order_client_id: &OrderClientId) -> FillReport {
    FillReport {
        venue: Venue::from_word(venue).expect("a roster venue"),
        trade_id: TradeId::new(SEAM_TRADE).expect("a non-empty trade id"),
        timestamp: SEAM_FILL,
        ..fill_of(order_client_id)
    }
}

/// The same execution as a ledger that folded it holds: [`SEAM_TRADE`], a buy of 1 at 100 on `venue`.
fn seam_fold(venue: &str) -> Event {
    Event::Fill(vike_model::events::FillEvent {
        trade_id: TradeId::new(SEAM_TRADE).expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: SEAM_FILL,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// One pass of `venue`'s one account reporting `fills`, delivered.
fn venue_pass(core: &mut Core, venue: &str, fills: Vec<FillReport>) {
    core.reconcile_reports(pass_for(venue, None, Vec::new(), fills));
    core.dispatch_applied_fills();
}

/// How many passes wrote the booking note.
fn bookings(core: &Core) -> usize {
    crate::runtime::test_support::booked_own_fills(core).len()
}

/// 43 — **THE 2026-11-22 SEAM: our restored resting order's fill stamped BEFORE the restored journal's last record is
/// booked on its SECOND pass in a row.** the CI box's buy of `S000204gbqnkk7c0jcnFS` on bybit#DEMO filled 401 ms before the
/// old tradehub's shutdown `Snapshot`, which still listed the order resting, and its ledger lacked the trade: outside
/// the down window and in no registry, so it was held for an operator. On a venue whose stream and history share the
/// trade id, the first pass holds it as before (the restore's proof alone books only inside the window), the second
/// books it, drops the row the first held and tells the mount, and a third books nothing more.
#[test]
fn our_restored_orders_fill_at_the_shutdown_seam_is_booked_on_the_second_pass() {
    let dir = Scratch::reserved("vco-restore-seam");
    let (order_client_id, mut core) = rest_one_on(&dir, Venue::Bybit);
    let row = seam_row("bybit", &order_client_id);

    venue_pass(&mut core, "bybit", vec![row.clone()]);
    assert_eq!(
        core.cold.restore_counters.restored_orders_filled_while_down, 1,
        "the restore spent it"
    );
    assert_eq!(open_position(&core), (0.0, 0.0), "the first pass books nothing");
    assert_eq!(held_fills(&core), vec![order_client_id.clone()], "held, as before");

    venue_pass(&mut core, "bybit", vec![row.clone()]);
    assert_eq!(open_position(&core), (1.0, 100.0), "booked on the second pass");
    assert!(held_fills(&core).is_empty(), "the first pass's row went: {:?}", alert_kinds(&core));
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "its mount heard the fill");
    let seams: Vec<_> = crate::runtime::test_support::booked_own_fills(&core)
        .iter()
        .map(|note| crate::runtime::test_support::uint_at(note, 3))
        .collect();
    assert!(seams.contains(&Some(1)), "one of an order the restored state held resting: {seams:?}");

    venue_pass(&mut core, "bybit", vec![row]);
    assert_eq!(open_position(&core), (1.0, 100.0), "booked once");
    assert_eq!(bookings(&core), 1, "booked once");
}

/// 44 — **A trade id a ledger on the account's book already holds is never booked again.** The old process folded the
/// seam fill, so the restored ledger holds the trade: the passes raise nothing and the book stays long 1. On a SHARED
/// BOOK (two `binance` labels on one venue account) the other label's engine folded it: the label whose order it was
/// holds the row, as before, and books nothing.
#[test]
fn a_seam_fill_a_ledger_on_the_book_holds_is_not_booked_again() {
    let dir = Scratch::reserved("vco-restore-seam-folded");
    let (order_client_id, mut core) = rest_one_on(&dir, Venue::Bybit);
    core.publish_to(0, seam_fold("bybit"));
    for _ in 0..3 {
        venue_pass(&mut core, "bybit", vec![seam_row("bybit", &order_client_id)]);
    }
    assert_eq!(open_position(&core), (1.0, 100.0), "the restored ledger's fill, once");
    assert!(held_fills(&core).is_empty(), "{:?}", alert_kinds(&core));
    assert_eq!(bookings(&core), 0);

    let dir = Scratch::reserved("vco-restore-seam-shared");
    let ((_, alt_order_client_id), mut core) =
        two_linked_accounts(&dir, (10, Some("one-wallet")), (30, Some("one-wallet")));
    core.hot.config.restored_downtime_ms = Some((SEAM_JOURNAL_END, NOW));
    core.publish_to(0, seam_fold("binance"));
    for _ in 0..3 {
        let row = seam_row("binance", &alt_order_client_id);
        core.reconcile_reports(pass_for("binance", Some("binance#ALT"), Vec::new(), vec![row]));
        core.dispatch_applied_fills();
    }
    let alt = core.hot.extra_engines[0].1.account.positions.values().find(|p| p.size != 0.0);
    assert!(alt.is_none(), "ALT booked nothing");
    assert_eq!(held_fills(&core), vec![alt_order_client_id], "held, as before");
    assert_eq!(bookings(&core), 0);
}

/// 45 — **A fill before the window of an order the restore did not find resting stays HELD**, stamped at the seam and
/// seen on every pass: a stranger's order (the ownership file does not know it), and an order this process placed
/// (in its registry, minted by its mount, never restored).
#[test]
fn a_seam_fill_of_an_order_not_restored_resting_stays_held() {
    let dir = Scratch::reserved("vco-restore-seam-not-restored");
    let (next, events) = (cell(), Events::default());
    let mut core = seam_boot(&dir, Venue::Bybit, &next, &events, true);
    assert!(core.cold.restored_orders.is_empty(), "PREMISE: a first boot restores nothing");
    let placed = quote_on(&mut core, &next, "bybit");
    let rows = vec![
        FillReport {
            trade_id: TradeId::new("t-placed").expect("a non-empty trade id"),
            ..seam_row("bybit", &placed)
        },
        seam_row("bybit", &oid("stranger")),
    ];
    for _ in 0..3 {
        venue_pass(&mut core, "bybit", rows.clone());
    }
    assert_eq!(open_position(&core), (0.0, 0.0), "nothing booked");
    let mut held = held_fills(&core);
    held.sort_unstable();
    let mut expected = vec![placed, oid("stranger")];
    expected.sort_unstable();
    assert_eq!(held, expected, "both held for the operator");
    assert_eq!(bookings(&core), 0);
}

/// 46 — **A venue whose stream and history do not name one fill by one trade id keeps the seam row HELD**, however many
/// passes see it: IBKR's rows carry the time of the READ, and `sim` is no roster venue (an unknown venue fails
/// closed, `vike_venues::venue_fill_identity::stream_and_history_share_the_trade_id`).
#[test]
fn a_seam_fill_on_a_venue_without_one_trade_id_stays_held() {
    for venue in [Venue::Ibkr, Venue::Sim] {
        let dir = Scratch::reserved(&format!("vco-restore-seam-unproven-{venue}"));
        let (order_client_id, mut core) = rest_one_on(&dir, venue);
        for _ in 0..3 {
            venue_pass(&mut core, venue.word(), vec![seam_row(venue.word(), &order_client_id)]);
        }
        assert_eq!(
            core.cold.restore_counters.restored_orders_filled_while_down, 1,
            "{venue}: spent"
        );
        assert_eq!(open_position(&core), (0.0, 0.0), "{venue}: nothing booked");
        assert_eq!(held_fills(&core), vec![order_client_id], "{venue}: held");
        assert_eq!(bookings(&core), 0, "{venue}");
    }
}
