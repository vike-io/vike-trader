//! **The core judges an operator's order by the per-owner closing law at dispatch** (door spec §2a and §2b, «owner
//! yes 2026-12-22»; `crates/vike-core/src/runtime/cold/closing_only.rs`): in the restart window only a close the
//! operator's own share and his resting closes cover leaves, an opening is refused `awaiting-first-balance` before its
//! record (the door no longer refuses it), and at every status an order on a LIVE strategy's share is refused
//! `stop-strategy-first` until the strategy is unmounted. A strategy WAITING for its slot after a restart holds its
//! share the same way: the operator's own part beside it is his to close, the waiting share is not, and the account's
//! own closes the door does not judge (a Flatten, the panic button, the venue's liquidation) book it as a running one's.

use super::*;
use crate::runtime::order_owners_tests::{Events, assembled, cell, config_on, quote, spy_mount};
use crate::runtime::refusals::RefusalCoreOrder;
use crate::runtime::restore_tests::{open, report, run};
use crate::runtime::runtime_mount_tests::fill_at;
use crate::runtime::test_support::param;
use crate::scratch::Scratch;
use vike_model::events::PositionSide;
use vike_model::{OrderRequest, OrderType, RefusalOrderDenial};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::name;

const SYMBOL: &str = "BTCUSDT";

// The operator's tickets: ids of OURS (a session's shape, `OrderIdKey::is_ours`), as the door's are; a free text would
// be a foreign key, which the law leaves unaccounted (door spec §2).
const BUY: &str = "0badcafea1";
const REST: &str = "0badcafea2";
const ALL: &str = "0badcafea3";
const SIX: &str = "0badcafea4";
const OPEN: &str = "0badcafea5";
const CLOSE: &str = "0badcafea6";
const OWN: &str = "0badcafea7";
const TAKE: &str = "0badcafea8";
const TAKE_AFTER: &str = "0badcafea9";

/// A core of one `venue` account, `waiting` its first reconcile pass from the assembly, `mounted` a strategy (`grid`)
/// on its symbol, journaling into `journal`.
fn core(venue: Venue, waiting: bool, mounted: bool, journal: Option<&Scratch>) -> Core {
    let engine = engine_on(venue, SYMBOL, RecordingClient::<OrderSessions>::default());
    let mut mount = crate::testkit::mount_of(venue, SYMBOL, "1m", Box::new(Idle));
    mount.controller_id = Some("grid".into());
    let config = CoreConfig {
        first_pass_owed: if waiting { vec![engine.route_key] } else { Vec::new() },
        strategy: mounted.then_some(mount),
        journal: journal.map(|dir| crate::runtime::JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    core_of(engine, Vec::new(), config)
}

/// The account holds `size` (signed) of the symbol at 100.
fn hold(c: &mut Core, size: f64) {
    let venue = c.hot.engine.venue;
    let key = (vike_model::InstrumentKey::new(venue, SYMBOL), PositionSide::Both);
    let entry = vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(key, entry);
}

/// The operator's order `id`: `side` `qty`, a limit at `price` (a market order without one), not flagged.
fn order(c: &Core, id: &str, side: i32, qty: f64, price: Option<f64>) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: c.hot.engine.venue,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: if price.is_some() { OrderType::Limit } else { OrderType::Market },
        price,
        ..Default::default()
    }
}

/// Send `req` as the door sends an operator's order.
fn send(c: &mut Core, req: OrderRequest) {
    let _ = c.handle(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(req)))));
}

/// [`send`] the operator's [`order`] `id`: `side` `qty` at `price`.
fn place(c: &mut Core, (id, side, qty, price): (&str, i32, f64, Option<f64>)) {
    let req = order(c, id, side, qty, price);
    send(c, req);
}

/// Every order sent, `(id, side, qty, reduce_only)`.
fn sent(c: &Core) -> Vec<(String, i32, f64, bool)> {
    let sent = &c.hot.engine.client.submissions;
    sent.iter()
        .map(|r| (name(r.order_client_id).as_str().to_owned(), r.side, r.qty, r.reduce_only))
        .collect()
}

/// Every denial listed, `(id, denial)`.
fn denied(c: &Core) -> Vec<(String, Option<RefusalOrderDenial>)> {
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    listed
        .iter()
        .map(|d| (name(d.event.order_client_id).as_str().to_owned(), d.event.denial))
        .collect()
}

/// **The window refuses the operator's opening at dispatch and counts his own resting closes**: long 10, a buy is
/// refused `awaiting-first-balance` with nothing sent; a resting sell of 4 leaves; a sell of 10 beside it is refused (4 +
/// 10 is past the 10 he holds) and one of 6 leaves. Retried once the pass has run, the refused buy's id is taken (m-9).
#[test]
fn the_window_refuses_an_operators_opening_at_dispatch_and_counts_his_resting_closes() {
    let mut c = core(Venue::Sim, true, false, None);
    assert!(c.first_pass_owed(0), "PREMISE: the wait stands");
    hold(&mut c, 10.0);
    let buy = order(&c, BUY, 1, 1.0, None);
    send(&mut c, buy.clone());
    assert!(sent(&c).is_empty(), "nothing reached the venue: {:?}", c.hot.recent);
    assert_eq!(denied(&c), [(BUY.to_owned(), Some(RefusalOrderDenial::AwaitingFirstBalance))]);

    place(&mut c, (REST, -1, 4.0, Some(110.0)));
    place(&mut c, (ALL, -1, 10.0, None));
    place(&mut c, (SIX, -1, 6.0, None));
    let left: Vec<String> = sent(&c).into_iter().map(|s| s.0).collect();
    assert_eq!(left, [REST, SIX], "{:?}", c.hot.recent);
    assert_eq!(
        denied(&c).last(),
        Some(&(ALL.to_owned(), Some(RefusalOrderDenial::AwaitingFirstBalance)))
    );

    pass(&mut c, "sim", 0);
    assert!(!c.first_pass_owed(0), "PREMISE: the pass ended the wait");
    send(&mut c, buy);
    assert_eq!(sent(&c).last().map(|s| s.0.as_str()), Some(BUY), "the refused id is taken again");
}

/// **A covered close on a venue that clips the flag is flagged before its record, and a refused order writes no
/// record** (§2a's P1 and P3): bybit, long 10, in the window. The plain sell of 4 leaves `reduce_only` and its write-ahead
/// `Command` carries the flag, so a replay re-applies it flagged; the refused buy reaches no `Command` record.
#[test]
fn a_covered_close_is_journaled_flagged_and_a_refused_order_writes_no_command_record() {
    assert!(Venue::Bybit.clips_reduce_only(), "PREMISE");
    let dir = Scratch::reserved("vco-operator-closing");
    let mut c = core(Venue::Bybit, true, false, Some(&dir));
    assert!(c.rare & RARE_JOURNAL != 0, "PREMISE: journaling");
    hold(&mut c, 10.0);
    place(&mut c, (OPEN, 1, 1.0, None));
    place(&mut c, (CLOSE, -1, 4.0, None));
    assert_eq!(sent(&c), [(CLOSE.to_owned(), -1, 4.0, true)], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(OPEN.to_owned(), Some(RefusalOrderDenial::AwaitingFirstBalance))]);
    crate::testkit::waiting_out_stalls(|| {
        c.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(c);

    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("the journal reads back");
    let journaled: Vec<(String, bool)> = records
        .iter()
        .filter_map(|r| match r {
            vike_journal::JournalRecord::Command {
                message: Ingest::Command(Command::Order(OrderIntent::Submit(req))),
                ..
            } => Some((name(req.order_client_id).as_str().to_owned(), req.reduce_only)),
            _ => None,
        })
        .collect();
    assert_eq!(journaled, [(CLOSE.to_owned(), true)]);
}

/// **Stop the strategy first** (§2b, the owner's rule of 2026-12-22), at `Active`: the mount `grid` holds a long of 5 of
/// the account's 8. The operator's sell of 3 is his own and leaves; a sell of 4 more would take the strategy's and is
/// refused `stop-strategy-first`, naming the mount; a buy takes no share and leaves. Once `grid` is unmounted, its share
/// is his and the sell of 4 leaves.
#[test]
fn an_operators_order_on_a_live_strategys_share_is_refused_until_it_is_unmounted() {
    let mut c = core(Venue::Sim, false, true, None);
    hold(&mut c, 8.0);
    c.hot.mount_attribution[0].size = 5.0;
    place(&mut c, (OWN, -1, 3.0, None));
    hold(&mut c, 5.0); // the operator's sell filled: the strategy's 5 are left
    place(&mut c, (TAKE, -1, 4.0, None));
    place(&mut c, (BUY, 1, 1.0, None));
    let ids: Vec<String> = sent(&c).into_iter().map(|s| s.0).collect();
    assert_eq!(ids, [OWN, BUY], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(TAKE.to_owned(), Some(RefusalOrderDenial::MountHoldsShare))]);
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let error = listed[0].event.error.map(|e| e.written().id);
    let refusal = RefusalCoreOrder::MountHoldsShare {
        mount: vike_model::MountId::new("grid"),
        symbol: vike_marketdata::Symbol::from(SYMBOL),
    };
    assert_eq!(error, Some(refusal.error_code().id), "the mount is named beside the denial");

    c.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: "grid".into(),
        position: vike_model::UnmountPosition::Keep,
    }));
    assert!(c.hot.mounts[0].is_none(), "PREMISE: unmounted");
    place(&mut c, (TAKE_AFTER, -1, 4.0, None));
    assert_eq!(sent(&c).last().map(|s| s.0.as_str()), Some(TAKE_AFTER), "{:?}", c.hot.recent);
}

/// **An operator's order on a CLOSING strategy's share is refused `strategy-closing`** (door spec §2c, P3): `grid`
/// holds the account's long of 5 and the operator asked it to stop and close, so the core is selling those 5 itself. His
/// own sell of 4 would take the same share: refused by its own word, the closing mount named, nothing sent; a buy takes
/// no share and leaves.
#[test]
fn an_operator_order_on_a_closing_share_is_refused_strategy_closing() {
    let mut c = core(Venue::Sim, false, true, None);
    hold(&mut c, 5.0);
    c.hot.mount_attribution[0].size = 5.0;
    c.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: "grid".into(),
        position: vike_model::UnmountPosition::Close,
    }));
    let closes: Vec<(i32, f64, bool)> = sent(&c).into_iter().map(|s| (s.1, s.2, s.3)).collect();
    assert_eq!(
        closes,
        [(-1, 5.0, true)],
        "PREMISE: the core's own close is out: {:?}",
        c.hot.recent
    );
    assert!(c.hot.mounts[0].is_some(), "PREMISE: closing, not unmounted yet");

    place(&mut c, (TAKE, -1, 4.0, None));
    place(&mut c, (BUY, 1, 1.0, None));
    let ids: Vec<String> = sent(&c).into_iter().skip(1).map(|s| s.0).collect();
    assert_eq!(ids, [BUY], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(TAKE.to_owned(), Some(RefusalOrderDenial::MountUnmounting))]);
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let error = listed[0].event.error.map(|e| e.written().id);
    let refusal = RefusalCoreOrder::MountUnmounting { mount: vike_model::MountId::new("grid") };
    assert_eq!(
        error,
        Some(refusal.error_code().id),
        "the closing mount is named beside the denial"
    );
    assert_eq!(named(&c, 0), "grid");
}

/// **An operator's modify that grows his close past what he holds is refused at dispatch; a shrink goes** (the door's
/// old `modify_closes` refusal, now the core's): long 10, his resting sell of 4 at 110, in the window. Grown to 12 it
/// would reverse: the judge refuses it (the window is the one closing-only cause here, so `awaiting-first-balance`),
/// nothing is sent and the order rests at 4; shrunk to 2 it goes. The sim's table answers `Refused` for this modify and
/// the apply sends it natively all the same, so the judge sizes it as the native send (it once let it pass unjudged).
#[test]
fn an_operators_growing_modify_in_the_window_is_refused_and_a_shrink_goes() {
    let modified = |new_qty: f64| -> (bool, usize, Option<f64>) {
        let mut c = core(Venue::Sim, true, false, None);
        hold(&mut c, 10.0);
        place(&mut c, (REST, -1, 4.0, Some(110.0)));
        assert_eq!(sent(&c).len(), 1, "PREMISE: the covered sell rests");
        for event in [
            Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                order_client_id: key(REST),
                timestamp: 1,
            }),
            Event::OrderAccepted(vike_model::events::OrderAccepted {
                order_client_id: key(REST),
                venue_order_id: Some("v-op-rest".into()),
                timestamp: 1,
            }),
        ] {
            c.dispatch(Ingest::Event(event));
        }
        assert!(
            c.first_pass_owed(0) && c.rare & RARE_FIRST_PASS_OWED != 0,
            "PREMISE: the wait stands"
        );
        let (at, head) = c.order_to_act_on(key(REST));
        assert_eq!((at, head), (0, key(REST)), "PREMISE: the live order");
        assert!(head.is_ours(), "PREMISE: the operator's ticket");
        let modify = || OrderIntent::Modify {
            order_client_id: key(REST),
            new_qty: Some(new_qty),
            new_price: None,
            new_trigger_price: None,
        };
        let refused = c.operator_order_refused(&mut modify());
        if !refused {
            let _ = c.handle(Ingest::Command(Command::Order(modify())));
        }
        let rests = c.hot.engine.registry.get(&key(REST)).map(|o| o.request.qty);
        (refused, c.hot.engine.client.modifies.len(), rests)
    };
    assert_eq!(modified(12.0), (true, 0, Some(4.0)), "grown past the long");
    let (refused, sent, _) = modified(2.0);
    assert_eq!((refused, sent), (false, 1), "a shrink goes to the venue");
}

/// The id of the mount [`waiting`] leaves waiting (`spy_mount`'s `maker-b`, sanitized).
const WAITING: &str = "maker_b";

/// A core restarted with the profile's mount `maker-b` WAITING for its strategy
/// (`CoreConfig::mounts_awaiting_strategy`): no mount runs, and its share, the long of 1 it bought before the restart,
/// waits under its id on the instrument its ownership line names. With `rests`, the sell of 1 it left resting is
/// adopted by a pass into the registry, unknown to any mount (`OrderStageRestore::AwaitsMount`).
fn waiting(dir: &Scratch, rests: bool) -> Core {
    let (next, events) = (cell(), Events::default());
    let mut first = assembled(config_on(dir, vec![spy_mount(&next, &events)]));
    let bought = quote(&mut first, &next, 1);
    fill_at(&mut first, bought.as_str(), 1, 1.0, 100.0);
    let resting = rests.then(|| quote(&mut first, &next, -1));
    drop(first);

    let mut config = open(config_on(dir, vec![spy_mount(&next, &events)]));
    config.mounts_awaiting_strategy = vec![vike_model::MountId::new(WAITING)];
    let mut c = assembled(config);
    if let Some(resting) = resting {
        let mut listed = report(&resting, vike_model::OrderStatus::Accepted);
        listed.side = -1;
        run(&mut c, vec![listed], Vec::new());
        let stage = c.cold.restored_orders.get(key(resting.as_str())).map(|(_, s)| *s);
        use crate::runtime::cold::restore::OrderStageRestore::AwaitsMount;
        assert_eq!(stage, Some(AwaitsMount { adopted: true }), "PREMISE: its sell waits, adopted");
    }
    assert!(c.hot.mounts.is_empty(), "PREMISE: no mount runs");
    let row = c.cold.pending_owners.get(vike_model::MountId::new(WAITING));
    let share = row.and_then(|p| p.ledger.as_ref()).map(|l| l.size);
    assert_eq!(share, Some(1.0), "PREMISE: its share waits under its id");
    c
}

/// The mount the `at`-th listed denial's error names.
fn named(c: &Core, at: usize) -> String {
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let code = listed[at].event.error.expect("the denial carries its error").written();
    param(&code, "mount")
}

/// **A waiting strategy's share is not the operator's to close** (the closing law per owner; a strategy's share is its
/// own while it waits): after a restart the mount waits for its strategy and the account's only position is the long
/// of 1 it holds. The operator's sell of 1 would take it and is refused `stop-strategy-first`, the WAITING mount named,
/// nothing sent; a buy takes no share and leaves.
#[test]
fn an_operators_close_of_a_waiting_strategys_share_is_refused_naming_it() {
    let dir = Scratch::reserved("vco-operator-closing-waits");
    let mut c = waiting(&dir, false);
    hold(&mut c, 1.0);
    place(&mut c, (TAKE, -1, 1.0, Some(101.0)));
    place(&mut c, (BUY, 1, 1.0, Some(100.0)));
    let ids: Vec<String> = sent(&c).into_iter().map(|s| s.0).collect();
    assert_eq!(ids, [BUY], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(TAKE.to_owned(), Some(RefusalOrderDenial::MountHoldsShare))]);
    assert_eq!(named(&c, 0), WAITING, "the waiting mount is named beside the denial");
}

/// **The operator's part beside a waiting strategy's share is his to close, and no more**: the account holds 3, the
/// waiting mount's 1 and his 2. A sell of all 3 would take the waiting share and is refused, the waiting mount named;
/// his sell of 2 leaves.
#[test]
fn an_operators_part_beside_a_waiting_strategys_share_is_closable_and_no_more() {
    let dir = Scratch::reserved("vco-operator-closing-beside");
    let mut c = waiting(&dir, false);
    hold(&mut c, 3.0);
    place(&mut c, (ALL, -1, 3.0, Some(101.0)));
    place(&mut c, (OWN, -1, 2.0, Some(101.0)));
    let ids: Vec<String> = sent(&c).into_iter().map(|s| s.0).collect();
    assert_eq!(ids, [OWN], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(ALL.to_owned(), Some(RefusalOrderDenial::MountHoldsShare))]);
    assert_eq!(named(&c, 0), WAITING, "the waiting mount is named beside the denial");
}

/// **A waiting strategy's resting close is its own, never counted against the operator** (the law's book is one
/// owner's): the account holds 3, the waiting mount's 1 and the operator's 2, and the waiting mount's sell of 1 rests,
/// adopted by the restart's pass. The operator's sell of 2 is covered by his own share and leaves; one more would take
/// the waiting share and is refused.
#[test]
fn a_waiting_strategys_resting_close_is_not_counted_against_the_operator() {
    let dir = Scratch::reserved("vco-operator-closing-rests");
    let mut c = waiting(&dir, true);
    hold(&mut c, 3.0);
    place(&mut c, (OWN, -1, 2.0, Some(101.0)));
    place(&mut c, (TAKE, -1, 1.0, Some(101.0)));
    let ids: Vec<String> = sent(&c).into_iter().map(|s| s.0).collect();
    assert_eq!(ids, [OWN], "{:?}", c.hot.recent);
    assert_eq!(denied(&c), [(TAKE.to_owned(), Some(RefusalOrderDenial::MountHoldsShare))]);
    assert_eq!(named(&c, 0), WAITING, "the waiting mount is named beside the denial");
}

/// The waiting mount's share, its pending row's own row.
fn waiting_share(c: &Core) -> Option<f64> {
    let row = c.cold.pending_owners.get(vike_model::MountId::new(WAITING));
    row.and_then(|p| p.ledger.as_ref()).map(|l| l.size)
}

/// The account's one-way position in the symbol.
fn account_holds(c: &Core) -> f64 {
    c.hot.engine.position_size_of_key(SYMBOL.into(), PositionSide::Both)
}

/// **The door's unjudged closes of the account book a WAITING strategy's share flat, and its closed trades** (PR-share-2b,
/// row 1: the law a running strategy's share obeys since PR-share-1, `the_panic_button_folds_the_shares_flat`): after a
/// restart the mount waits for its strategy and holds the account's long of 1 at 100, its closed-trade ledger waiting
/// under its id (`CoreCold::pending_closed`, as a journal's comes back). The operator's account Flatten, and the panic
/// button, sell the 1, filled at 90: the waiting share is flat, as the account is, and its waiting closed trades book
/// the close.
#[test]
fn a_flatten_and_the_panic_button_book_a_waiting_strategys_share_flat() {
    let venue = Venue::Sim;
    let exits = [
        OrderIntent::Flatten { venue, symbol: SYMBOL.into(), account: None },
        OrderIntent::MarketExit { venue: Some(venue), account: None },
    ];
    for (n, exit) in exits.into_iter().enumerate() {
        let dir = Scratch::reserved(&format!("vco-operator-closing-exit-{n}"));
        let mut c = waiting(&dir, false);
        hold(&mut c, 1.0);
        let id = vike_model::MountId::new(WAITING);
        let mut ledger = vike_trade_ledger::TradeClosedLedger::default();
        let bought = vike_model::Fill {
            side: 1,
            size: 1.0,
            price: 100.0,
            commission: 0.0,
            timestamp: 0,
            is_maker: false,
            symbol: SYMBOL.into(),
            mode: vike_model::FillMode::Venue,
            order_strategy_id: None,
            rebalance_strategy_id: None,
        };
        ledger.apply(&bought, "", 0, vike_model::ContractValue::default(), 1.0);
        *c.cold.pending_closed.get_or_default(id) =
            crate::runtime::cold::closed_trades::TradeClosedPendingLedger::parked(ledger, None, 0);
        let _ = c.handle(Ingest::Command(Command::Order(exit)));
        let legs = sent(&c);
        let sides: Vec<(i32, f64)> = legs.iter().map(|s| (s.1, s.2)).collect();
        assert_eq!(sides, [(-1, 1.0)], "PREMISE: one leg, of the 1 the account holds (exit {n})");
        fill_at(&mut c, legs[0].0.as_str(), -1, 1.0, 90.0);
        assert_eq!(account_holds(&c), 0.0, "PREMISE: the leg left the account flat (exit {n})");
        assert_eq!(waiting_share(&c), Some(0.0), "the waiting share is flat (exit {n})");
        let closed = c.closed_trades_for_snap();
        let ledger = closed.iter().find(|l| l.mount_id == id).expect("its closed trades wait");
        let rows: Vec<(f64, f64)> = ledger.rows.iter().map(|r| (r.exit_price, r.qty)).collect();
        assert_eq!(rows, [(90.0, 1.0)], "its closed trades book the close (exit {n})");
        assert!(ledger.lots.is_empty(), "no lot is left (exit {n}): {:?}", ledger.lots);
    }
}

/// **The venue's own liquidation books a WAITING strategy's share flat** (PR-share-2b, row 1, as
/// `a_venue_liquidation_folds_the_shares` for a running one): the mount waits for its strategy and holds the account's
/// long of 1; the venue liquidates it at 90. The account closes the 1, and the waiting share closes it too.
#[test]
fn a_venue_liquidation_books_a_waiting_strategys_share_flat() {
    let dir = Scratch::reserved("vco-operator-closing-liquidated");
    let mut c = waiting(&dir, false);
    hold(&mut c, 1.0);
    let frame = vike_model::events::PositionLiquidated {
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        position_side: PositionSide::Both,
        qty: 1.0,
        liquidation_price: 90.0,
        fee: 0.0,
        timestamp: 1,
        trade_id: None,
        route_key: None,
        fee_currency: None,
    };
    c.dispatch(Ingest::Event(Event::PositionLiquidated(frame)));
    assert_eq!(account_holds(&c), 0.0, "PREMISE: the account closed the 1 it held");
    assert_eq!(waiting_share(&c), Some(0.0), "the waiting share is flat, as the account");
}

/// **A replay core never judges** (§2a's P5): it re-applies what was journaled, so the law answers `false` at once even
/// for an opening in the window.
#[test]
fn a_replay_core_never_judges_an_operators_order() {
    let mut c = core(Venue::Sim, true, false, None);
    hold(&mut c, 10.0);
    c.hot.config.replay_core = true;
    let mut opening = OrderIntent::Submit(Box::new(order(&c, BUY, 1, 1.0, None)));
    assert!(!c.operator_order_refused(&mut opening));
    assert!(denied(&c).is_empty());
}
