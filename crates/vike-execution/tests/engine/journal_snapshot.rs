//! `Engine::journal_snapshot`, the journal `Snapshot`'s form, is bounded by what is LIVE and loses nothing a
//! restart needs: every order that has not ended rides it whatever its age, an ended one only near the newest
//! order; the trade ids ride as a window of days with a FLOOR, and a ledger restored from it refuses every
//! re-delivery of a fill the window dropped while it books every new fill and every fill a reconcile pass may
//! still report (`vike_execution::account::fill_window`). The money moves never twice.

use vike_execution::account::fill_window::{WIDEST_WINDOW_DAYS, day_of, floor_ms, window_days};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{
    ENDED_ORDER_KEEP_MS, Engine, EngineSnapshot, EventBusOutbox, EventHandler, FillDrop,
};
use vike_model::MS_PER_DAY;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, OrderPartiallyFilled, PositionSide, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRecord, OrderRequest, OrderStatus, OrderType};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

/// Day 20,000 of the epoch (2024-10-04), the first fold.
const T0: i64 = 20_000 * MS_PER_DAY;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default())
}

fn order(order_client_id: &str, status: OrderStatus, created_ms: Option<i64>) -> OrderRecord {
    let req = OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    let mut mo = OrderRecord::new(req);
    mo.status = status;
    mo.created_ms = created_ms;
    mo
}

fn fill(n: u64, side: i32, px: f64, ts: i64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("t-", n),
        order_client_id: Default::default(),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: 1.0,
        last_price: px,
        commission: 0.25,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: ts,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// Fold `f` on `e` with the engine clock at `now`, as the core's dispatch stamps it.
fn fold(e: &mut Engine<RecordingClient<OrderSessions>>, f: &FillEvent, now: i64) {
    e.now_ms = now;
    e.on_event(&Event::Fill(f.clone()), &mut EventBusOutbox::default());
}

/// The account's money, bit for bit.
fn money(e: &Engine<RecordingClient<OrderSessions>>) -> (u64, u64, u64, u64) {
    let a = &e.account;
    let size = a.positions.values().map(|p| p.size).sum::<f64>();
    (a.balance.to_bits(), a.realized_pnl.to_bits(), a.commissions_paid.to_bits(), size.to_bits())
}

#[test]
fn the_journal_snapshot_keeps_every_order_that_has_not_ended_and_only_the_recent_ended_ones() {
    let mut e = engine();
    let old = T0;
    let newest = T0 + 100 * MS_PER_DAY;
    for (order_client_id, status, created) in [
        ("old-working", OrderStatus::Accepted, Some(old)),
        ("old-unsent", OrderStatus::Initialized, Some(old)),
        ("old-pending-cancel", OrderStatus::PendingCancel, Some(old)),
        ("old-partial", OrderStatus::PartiallyFilled, Some(old)),
        ("old-filled", OrderStatus::Filled, Some(old)),
        ("old-canceled", OrderStatus::Canceled, Some(old)),
        ("old-rejected", OrderStatus::Rejected, Some(old)),
        ("adopted-live", OrderStatus::Accepted, None),
        ("adopted-ended", OrderStatus::Canceled, None),
        ("edge-filled", OrderStatus::Filled, Some(newest - ENDED_ORDER_KEEP_MS)),
        ("late-filled", OrderStatus::Filled, Some(newest - ENDED_ORDER_KEEP_MS - 1)),
        ("newest-filled", OrderStatus::Filled, Some(newest)),
    ] {
        e.registry.insert(key(order_client_id), order(order_client_id, status, created));
    }
    let snap = e.journal_snapshot();
    let kept: Vec<&str> = snap.registry.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(
        kept,
        [
            "old-working",
            "old-unsent",
            "old-pending-cancel",
            "old-partial",
            "adopted-live",
            "edge-filled",
            "newest-filled"
        ],
        "every order that has not ended, in registry order, and the ended ones near the newest"
    );
    assert_eq!(snap.ended_orders_left_out, 5);
    let left: Vec<String> = e
        .journal_left_out(&[])
        .map(|(c, _)| vike_order_sessions::test_support::name(c).to_string())
        .collect();
    assert_eq!(
        left,
        ["old-filled", "old-canceled", "old-rejected", "adopted-ended", "late-filled"]
    );
    assert_eq!(e.snapshot_state().registry.len(), 12, "the whole registry is still the engine's");
    assert_eq!(e.registry.len(), 12, "the engine itself forgets nothing");

    // A snapshot of the engine a replay rebuilds from it is the same bytes, and counts the same orders.
    let back = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    assert_eq!(back.journal_snapshot(), snap);
    assert_eq!(back.snapshot_state().ended_orders_left_out, 5);
    // ...and a later order that ends adds one more to the count once it ages out.
    let mut later = back;
    later.registry.insert(
        key("much-later"),
        order("much-later", OrderStatus::Accepted, Some(newest + 10 * ENDED_ORDER_KEEP_MS)),
    );
    let s = later.journal_snapshot();
    assert_eq!(s.ended_orders_left_out, 7, "edge-filled and newest-filled aged out");
    assert_eq!(s.registry.len() as u64 + s.ended_orders_left_out, 13);
}

/// **An ended member of a modify chain still OPEN rides the snapshot whatever its age**, so the engine a restart
/// rebuilds from it still holds what the chain filled (an OTO parent's children arm at the chain's share when it
/// ends: `vike_core`'s `filled_over_chain`): a root of 3 that filled 1 and was replaced, then a day of other orders,
/// survives two restarts while its replacement rests, and ages out like any ended order once the chain ends.
#[test]
fn an_ended_member_of_an_open_modify_chain_survives_the_restart() {
    let mut e = engine();
    let mut root = order("root", OrderStatus::Canceled, Some(T0));
    (root.request.qty, root.filled_qty, root.replaces) = (3.0, 1.0, Some(key("root")));
    let mut next = order("root-r1", OrderStatus::PartiallyFilled, Some(T0 + 1));
    (next.request.qty, next.filled_qty, next.replaces) = (2.0, 0.5, Some(key("root")));
    let mut other = order("other-chain", OrderStatus::Canceled, Some(T0));
    other.replaces = Some(key("other-chain"));
    e.registry.insert(key("root"), root);
    e.registry.insert(key("root-r1"), next);
    e.registry.insert(key("other-chain"), other);
    e.registry.insert(key("newest"), order("newest", OrderStatus::Accepted, Some(T0 + MS_PER_DAY)));
    let chain = |snap: &EngineSnapshot| -> Vec<(String, f64)> {
        let members = snap.registry.iter().filter(|(_, o)| o.replaces == Some(key("root")));
        members.map(|(c, o)| (c.as_str().to_owned(), o.filled_qty)).collect()
    };

    let snap = e.journal_snapshot();
    let whole = vec![("root".to_owned(), 1.0), ("root-r1".to_owned(), 0.5)];
    assert_eq!(chain(&snap), whole, "the ended root rides beside its open replacement");
    let left: Vec<String> = e
        .journal_left_out(&[])
        .map(|(c, _)| vike_order_sessions::test_support::name(c).to_string())
        .collect();
    assert_eq!(left, ["other-chain"], "an ended chain's member ages out as any ended order");
    let mut back = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("restores");
    assert_eq!(chain(&back.journal_snapshot()), whole, "and so does the next restart's");

    // the chain ends: its members age out
    back.registry.get_mut(&key("root-r1")).expect("restored").status = OrderStatus::Canceled;
    assert!(chain(&back.journal_snapshot()).is_empty(), "both ended a day before the newest");
}

/// **A chain re-priced N times with no fill rides ONE ended record, its root**: a member that filled nothing adds
/// nothing to `filled_over_chain`'s sum, so only the root (the size) and a member that filled ride, and the Snapshot
/// grows with a chain's fills, not its modifies.
#[test]
fn an_open_chain_re_priced_n_times_with_no_fill_keeps_only_its_root() {
    let mut e = engine();
    let mut root = order("root", OrderStatus::Canceled, Some(T0));
    (root.request.qty, root.replaces) = (3.0, Some(key("root")));
    e.registry.insert(key("root"), root);
    for n in 1..=5 {
        let mut gone = order(&format!("root-r{n}"), OrderStatus::Canceled, Some(T0 + n));
        gone.replaces = Some(key("root"));
        e.registry.insert(key(&format!("root-r{n}")), gone);
    }
    let mut filled = order("root-r6", OrderStatus::Canceled, Some(T0 + 6));
    (filled.filled_qty, filled.replaces) = (0.5, Some(key("root")));
    e.registry.insert(key("root-r6"), filled);
    let mut live = order("root-r7", OrderStatus::Accepted, Some(T0 + 7));
    live.replaces = Some(key("root"));
    e.registry.insert(key("root-r7"), live);
    e.registry.insert(key("newest"), order("newest", OrderStatus::Accepted, Some(T0 + MS_PER_DAY)));

    let snap = e.journal_snapshot();
    let mut kept: Vec<String> = snap
        .registry
        .iter()
        .filter(|(_, o)| o.replaces == Some(key("root")))
        .map(|(c, _)| c.as_str().to_owned())
        .collect();
    kept.sort();
    assert_eq!(
        kept,
        ["root", "root-r6", "root-r7"],
        "the root, the member that filled, the live one"
    );
    assert_eq!(snap.ended_orders_left_out, 5, "the five re-prices that filled nothing");
}

/// **A booted engine's ended chain records ride its `Snapshot` AHEAD of the registry, by the same keep rule**
/// (`Engine::journal_snapshot_unsorted`'s `ended`). A boot restores no registry, and the venue's pass adopts the live
/// replacement with no lineage (the `Snapshot`'s chain row names its root). The ended root of 3 that filled 1, which
/// the core hands back, rides first while the chain is open; an engine rebuilt from that `Snapshot` (a refold's
/// replay core) writes the same bytes; and once the chain ends both leave the root out as any ended order.
#[test]
fn a_booted_chains_ended_records_ride_the_snapshot_before_the_registry() {
    let mut live = engine();
    let mut root = order("root", OrderStatus::Canceled, Some(T0));
    (root.request.qty, root.filled_qty, root.replaces) = (3.0, 1.0, Some(key("root")));
    let mut next = order("root-r1", OrderStatus::Accepted, Some(T0 + 1));
    (next.request.qty, next.replaces) = (2.0, Some(key("root")));
    live.registry.insert(key("root"), root);
    live.registry.insert(key("root-r1"), next);
    let snap = live.journal_snapshot();
    assert_eq!(snap.chain_members.len(), 1, "PREMISE: a row names the fresh mint's root");

    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    let mut adopted = order("root-r1", OrderStatus::Accepted, None);
    adopted.request.qty = 2.0;
    booted.registry.insert(key("root-r1"), adopted);
    let ended: Vec<(OrderIdKey, OrderRecord)> = (snap.registry.iter())
        .filter(|(_, o)| o.status.is_terminal() && o.replaces.is_some())
        .map(|(id, o)| (key(id.as_str()), o.clone()))
        .collect();
    let ids = |s: &EngineSnapshot| -> Vec<String> {
        s.registry.iter().map(|(c, _)| c.as_str().to_owned()).collect()
    };
    let written = booted.journal_snapshot_unsorted(&ended);
    assert_eq!(ids(&written), ["root", "root-r1"], "the ended root first, then the registry");
    let kept: Vec<OrderIdKey> = booted.journal_kept_keys(&ended).collect();
    assert_eq!(kept, [key("root"), key("root-r1")], "the keys in the rows' order");
    assert_eq!(booted.journal_left_out(&ended).count(), 0);
    let mut back = Engine::from_snapshot(
        &written,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("restores");
    assert_eq!(back.journal_snapshot(), written, "an engine rebuilt from it writes the same bytes");

    // a later order comes while the adopted member rests: the chain is open (its row names the root, no `replaces`
    // does), so the root rides past the floor in both
    let later = order("later", OrderStatus::Accepted, Some(T0 + ENDED_ORDER_KEEP_MS + 1));
    for e in [&mut booted, &mut back] {
        e.registry.insert(key("later"), later.clone());
    }
    let s = booted.journal_snapshot_unsorted(&ended);
    assert_eq!(ids(&s), ["root", "root-r1", "later"], "the open chain keeps its root");
    assert_eq!(back.journal_snapshot(), s, "and so does the rebuilt engine");

    // the chain ends: the root ages out of both
    for e in [&mut booted, &mut back] {
        e.registry.get_mut(&key("root-r1")).expect("held").status = OrderStatus::Canceled;
    }
    let s = booted.journal_snapshot_unsorted(&ended);
    assert_eq!(ids(&s), ["later"]);
    assert_eq!(s.ended_orders_left_out, 2, "the ended root and its ended replacement");
    let left: Vec<String> = booted
        .journal_left_out(&ended)
        .map(|(c, _)| vike_order_sessions::test_support::name(c).to_string())
        .collect();
    assert_eq!(left, ["root", "root-r1"]);
    assert_eq!(
        back.journal_snapshot(),
        s,
        "the rebuilt engine leaves out what the booted one does"
    );
}

#[test]
fn the_journal_snapshot_writes_the_newest_closed_pnl_rows_and_the_full_one_writes_them_all() {
    let mut e = engine();
    let rows = vike_execution::JOURNAL_CLOSED_PNLS + 10;
    for i in 0..2 * rows as u64 {
        let side = if i % 2 == 0 { 1 } else { -1 };
        fold(&mut e, &fill(i, side, 100.0 + (i % 3) as f64, T0), T0);
    }
    assert_eq!(e.snapshot_state().account.closed_pnls.len(), rows);
    let journal = e.journal_snapshot().account.closed_pnls;
    assert_eq!(journal, e.account.closed_pnls[10..], "the newest rows, in order");
    assert_eq!(e.journal_snapshot().account.realized_pnl, e.account.realized_pnl);
    // A replay rebuilt from it keeps the newest again as it folds more.
    let mut back = Engine::from_snapshot(
        &e.journal_snapshot(),
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    for i in 0..4u64 {
        let f = fill(10_000 + i, if i % 2 == 0 { 1 } else { -1 }, 101.0, T0);
        fold(&mut back, &f, T0);
        fold(&mut e, &f, T0);
    }
    assert_eq!(
        back.journal_snapshot(),
        e.journal_snapshot(),
        "live and replay write the same Snapshot"
    );
}

/// One fill a day for 120 days, flat every other day. Returns the engine and the fills.
fn a_hundred_and_twenty_days() -> (Engine<RecordingClient<OrderSessions>>, Vec<FillEvent>) {
    let mut e = engine();
    let mut fills = Vec::new();
    for d in 0..120u64 {
        let ts = T0 + d as i64 * MS_PER_DAY + 3_600_000;
        let f = fill(d, if d % 2 == 0 { 1 } else { -1 }, 100.0 + (d % 7) as f64, ts);
        fold(&mut e, &f, ts + 5);
        fills.push(f);
    }
    (e, fills)
}

#[test]
fn the_journal_snapshot_keeps_a_window_of_days_and_states_the_floor() {
    let (e, _) = a_hundred_and_twenty_days();
    let full = e.snapshot_state();
    assert_eq!(full.seen_trade_ids.len(), 120);
    assert_eq!(full.fill_floor_ms, None, "the full form leaves nothing out");
    let snap = e.journal_snapshot();
    let newest = day_of(T0) + 119;
    let first = newest - WIDEST_WINDOW_DAYS;
    assert_eq!(snap.seen_trade_ids.len(), (newest - first + 1) as usize, "the window's days only");
    assert_eq!(snap.seen_trade_days.len(), snap.seen_trade_ids.len(), "a day per id");
    assert!(snap.seen_trade_days.iter().all(|&d| d >= first));
    let mut sorted = snap.seen_trade_ids.clone();
    sorted.sort();
    assert_eq!(sorted, snap.seen_trade_ids, "the ids stay sorted: the canonical form");
    assert_eq!(snap.fill_floor_ms, Some(floor_ms(newest, WIDEST_WINDOW_DAYS)));
    assert_eq!(snap.fill_floor_ms, Some(i64::from(first + 1) * MS_PER_DAY));
    assert!(
        snap.fill_floor_ms.unwrap() <= T0 + 119 * MS_PER_DAY - u32::MAX as i64,
        "the floor is behind the longest reconcile read-back"
    );
}

/// THE MONEY PROOF. A ledger restored from the bounded `Snapshot` (the replay's `from_snapshot` and the live boot's
/// `restore_runtime_state` alike) refuses every fill the venue re-delivers, those the window kept by their id and
/// those it dropped by the floor, and books a new fill and a fill a reconcile pass reads back at its longest.
#[test]
fn a_ledger_restored_from_the_window_books_no_redelivery_twice_and_every_new_fill_once() {
    let (live, fills) = a_hundred_and_twenty_days();
    let snap = live.journal_snapshot();
    let mut replayed = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    let now = T0 + 120 * MS_PER_DAY;
    for e in [&mut replayed, &mut booted] {
        assert_eq!(money(e), money(&live), "the restore holds the live money");
        let before = money(e);
        for f in &fills {
            fold(e, f, now);
        }
        assert_eq!(money(e), before, "no re-delivered fill booked again, in or out of the window");
        assert_eq!(e.account.duplicate_fills_refused, 120, "each one refused");
        assert_eq!(e.fill_drop_reason(&fills[0]), Some(FillDrop::BeforeDedupWindow), "dropped");
        assert_eq!(e.fill_drop_reason(&fills[119]), Some(FillDrop::AlreadyFolded), "kept");

        // A NEW fill books, and so does one a pass reads back at the longest lookback the setting allows.
        let new = fill(500, 1, 101.0, now);
        assert_eq!(e.fill_drop_reason(&new), None);
        fold(e, &new, now);
        let oldest_readback = fill(501, -1, 101.0, now - u32::MAX as i64);
        assert_eq!(e.fill_drop_reason(&oldest_readback), None, "within every lookback");
        fold(e, &oldest_readback, now);
        assert_eq!(e.account.duplicate_fills_refused, 120);
        assert_eq!(
            e.account.realized_pnl, live.account.realized_pnl,
            "a flat round trip at one price"
        );
        let size: f64 = e.account.positions.values().map(|p| p.size).sum();
        assert_eq!(size, live.account.positions.values().map(|p| p.size).sum::<f64>());
        assert!(e.take_unproven_fills().is_empty(), "every refusal above was proven, none parked");
    }
}

/// THE NO-TIMESTAMP PROOF. A venue that re-sends an OLD fill without its timestamp (`ts` 0: a frame that omitted
/// the field) to a ledger restored from the window books NOTHING: no stamp can put it after the floor, and the
/// window no longer holds its id. The fill is parked for the operator (the core holds it as a reconcile row) and
/// a confirm would be refused by the same reason. A fill the window still holds is an ordinary duplicate.
#[test]
fn a_timestamp_less_redelivery_of_an_old_fill_books_nothing_and_is_held_for_the_operator() {
    let (live, fills) = a_hundred_and_twenty_days();
    let snap = live.journal_snapshot();
    let mut replayed = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    let now = T0 + 120 * MS_PER_DAY;
    let unstamped = |f: &FillEvent| FillEvent { timestamp: 0, ..f.clone() };
    for e in [&mut replayed, &mut booted] {
        let before = money(e);
        let dropped = unstamped(&fills[0]);
        assert_eq!(e.fill_drop_reason(&dropped), Some(FillDrop::BeforeDedupWindow));
        fold(e, &dropped, now);
        fold(e, &dropped, now);
        fold(e, &unstamped(&fills[119]), now);
        assert_eq!(money(e), before, "nothing booked");
        let parked = e.take_unproven_fills();
        assert_eq!(
            parked.len(),
            1,
            "the dropped one parked once; the kept one is a plain duplicate"
        );
        assert_eq!(parked[0].trade_id, dropped.trade_id);
        assert_eq!(e.account.duplicate_fills_refused, 1, "only the kept id counts as a duplicate");
        assert!(!e.account.has_folded_fill(&dropped.trade_id), "its id is not burned");
        // The same fill WITH a stamp the window vouches for is new and books.
        let stamped = FillEvent { timestamp: now, ..dropped.clone() };
        assert_eq!(e.fill_drop_reason(&stamped), None);
        fold(e, &stamped, now);
        assert_ne!(money(e), before, "a stamp proves it new");
    }
}

/// ...and a GENUINELY new fill without a timestamp still books wherever no floor applies: a process that never
/// restored a window, and one restored from a `Snapshot` whose ledger left nothing out.
#[test]
fn a_new_timestamp_less_fill_books_when_no_floor_applies() {
    let new = fill(9_000, 1, 100.0, 0);
    let mut fresh = engine();
    fold(&mut fresh, &new, T0);
    assert_eq!(fresh.account.positions.values().map(|p| p.size).sum::<f64>(), 1.0, "booked");

    let mut short = engine();
    for d in 0..10u64 {
        fold(
            &mut short,
            &fill(d, 1, 100.0, T0 + d as i64 * MS_PER_DAY),
            T0 + d as i64 * MS_PER_DAY,
        );
    }
    let snap = short.journal_snapshot();
    assert_eq!(snap.fill_floor_ms, None, "ten days span no window: nothing left out, no floor");
    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    fold(&mut booted, &new, T0 + 10 * MS_PER_DAY);
    assert_eq!(booted.account.positions.values().map(|p| p.size).sum::<f64>(), 11.0, "booked");
    assert!(booted.take_unproven_fills().is_empty());
}

#[test]
fn a_snap_written_before_the_window_restores_every_id_at_its_own_day_and_no_floor() {
    let (live, fills) = a_hundred_and_twenty_days();
    let old = live.snapshot_state();
    assert!(
        old.seen_trade_days.is_empty() && old.fill_floor_ms.is_none(),
        "the full form: old bytes"
    );
    let mut tree = serde_json::to_value(&old).unwrap();
    for key in [
        "seen_trade_days",
        "fsm_only_trade_ids",
        "fsm_only_trade_days",
        "fill_window_days",
        "fill_floor_ms",
        "ended_orders_left_out",
    ] {
        assert!(
            tree.as_object_mut().unwrap().remove(key).is_none(),
            "{key} writes no key when empty"
        );
    }
    let old: EngineSnapshot = serde_json::from_value(tree).unwrap();
    let mut e = engine();
    e.restore_runtime_state(&old);
    assert_eq!(e.account.fill_floor_ms(), None);
    assert_eq!(e.seen_trade_ids().count(), 120, "every id of the old Snapshot");
    let before = money(&e);
    for f in &fills {
        fold(&mut e, f, T0 + 200 * MS_PER_DAY);
    }
    assert_eq!(money(&e), before, "none booked again");
    // The next bounded snapshot stamps them at the old Snapshot's own day, so it keeps them all for a window.
    let next = e.journal_snapshot();
    assert_eq!(next.seen_trade_ids.len(), 120);
    assert!(next.seen_trade_days.iter().all(|&d| d == day_of(old.now_ms)));
}

#[test]
fn the_window_bookkeeping_is_left_out_of_the_state_hash() {
    let (mut e, _) = a_hundred_and_twenty_days();
    e.size_fill_window(HOUR_MS);
    let snap = e.journal_snapshot();
    let mut bare = snap.clone();
    bare.seen_trade_days.clear();
    bare.fsm_only_trade_days.clear();
    bare.fill_window_days = None;
    bare.fill_floor_ms = None;
    bare.ended_orders_left_out = 0;
    assert_eq!(
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[snap])),
        vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[bare]))
    );
}

/// A build from before the keys ignores them: the struct takes no `deny_unknown_fields`, so a bounded
/// snapshot's JSON reads into the shape that knew none of them.
#[test]
fn a_build_from_before_the_window_reads_a_bounded_snapshot() {
    #[derive(serde::Deserialize)]
    struct Before {
        seen_trade_ids: Vec<String>,
        registry: Vec<(String, OrderRecord)>,
    }
    let (e, _) = a_hundred_and_twenty_days();
    let snap = e.journal_snapshot();
    let before: Before = serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
    assert_eq!(snap.seen_trade_ids, before.seen_trade_ids);
    assert_eq!(before.registry.len(), snap.registry.len());
}

/// One hour, the default `config.reconcile_lookback_ms`.
const HOUR_MS: i64 = 3_600_000;

/// THE WINDOW FOLLOWS THE NODE'S READ-BACK. An engine sized to a one-hour reconcile lookback keeps the hour in whole
/// days, the stamp skew and the margin (four days back from the newest id), its floor sits behind everything a pass
/// may report, a replay core rebuilt from its `Snapshot` cuts alike, and a boot restore keeps the mount's own window.
#[test]
fn the_window_is_the_nodes_reconcile_read_back_plus_the_margin() {
    assert_eq!(window_days(HOUR_MS), 4, "1 day of read-back, 1 of skew, 2 of margin");
    assert_eq!(window_days(0), 3);
    assert_eq!(window_days(10 * MS_PER_DAY), 13);
    assert_eq!(WIDEST_WINDOW_DAYS, window_days(u32::MAX as i64));
    assert_eq!(
        WIDEST_WINDOW_DAYS, 53,
        "49.7 days of read-back rounded up, the skew and the margin"
    );

    let (mut e, _) = a_hundred_and_twenty_days();
    e.size_fill_window(HOUR_MS);
    let snap = e.journal_snapshot();
    let newest = day_of(T0) + 119;
    assert_eq!(snap.fill_window_days, Some(4));
    assert_eq!(snap.seen_trade_ids.len(), 5, "the newest day and the four before it");
    assert_eq!(snap.fill_floor_ms, Some(floor_ms(newest, 4)));
    let newest_fill = T0 + 119 * MS_PER_DAY + HOUR_MS;
    assert!(
        snap.fill_floor_ms.unwrap() <= newest_fill - HOUR_MS,
        "a pass's read-back is after the floor"
    );

    let back = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    assert_eq!(back.journal_snapshot(), snap, "a replay core cuts as the live engine did");
    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    assert_eq!(booted.journal_snapshot().fill_window_days, None, "the mount's own: the widest");
}

/// THE RAISED READ-BACK. A `Snapshot` cut to a one-hour lookback's window, restored by a node whose operator raised
/// the lookback to thirty days: every fill the venue re-delivers is refused (the window's by id, the older ones by
/// the restored floor), a fill a thirty-day pass reports from before that floor is not booked, the floor does not
/// move back with the wider window, and a new fill books.
#[test]
fn a_read_back_raised_past_a_restored_window_books_no_redelivery_twice() {
    let (mut live, fills) = a_hundred_and_twenty_days();
    live.size_fill_window(HOUR_MS);
    let snap = live.journal_snapshot();
    let floor = snap.fill_floor_ms.expect("the short window left ids out");
    let mut booted = engine();
    booted.size_fill_window(30 * MS_PER_DAY);
    booted.restore_runtime_state(&snap);
    let now = T0 + 120 * MS_PER_DAY;
    let before = money(&booted);
    assert_eq!(before, money(&live), "the restore holds the live money");
    for f in &fills {
        fold(&mut booted, f, now);
    }
    assert_eq!(money(&booted), before, "no re-delivered fill booked again");
    assert_eq!(booted.account.duplicate_fills_refused, 120, "each one refused");
    assert_eq!(booted.fill_drop_reason(&fills[100]), Some(FillDrop::BeforeDedupWindow));
    assert_eq!(booted.fill_drop_reason(&fills[119]), Some(FillDrop::AlreadyFolded));

    let reported = fill(700, 1, 101.0, now - 20 * MS_PER_DAY);
    assert!(reported.timestamp < floor, "inside the raised read-back, before the restored floor");
    assert_eq!(booted.fill_drop_reason(&reported), Some(FillDrop::BeforeDedupWindow));
    let next = booted.journal_snapshot();
    assert_eq!(next.fill_window_days, Some(window_days(30 * MS_PER_DAY)));
    assert_eq!(next.fill_floor_ms, Some(floor), "a floor never moves back");

    let new = fill(701, 1, 101.0, now);
    assert_eq!(booted.fill_drop_reason(&new), None);
    fold(&mut booted, &new, now);
    assert_ne!(money(&booted), before, "a new fill books");
}

/// Fold `f` on `e` as a venue delivers a fill of `order_client_id`: the bare fill, then its `OrderPartiallyFilled` wrap.
fn deliver(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    f: &FillEvent,
    order_client_id: &str,
    now: i64,
) {
    fold(e, f, now);
    let wrap = OrderPartiallyFilled {
        order_client_id: key(order_client_id),
        fill: f.clone(),
        timestamp: f.timestamp,
    };
    e.on_event(&Event::OrderPartiallyFilled(wrap), &mut EventBusOutbox::default());
}

/// THE ORDER SIDE OF THE FLOOR. An order still resting carries a fill from before the window. After a restore (the
/// replay's, which keeps the order in its registry, and the boot's, where the first reconcile pass re-adopts it) the
/// venue re-lists that fill, the bare fill AND its `OrderPartiallyFilled` wrap (bybit's gap-sentinel resync lists a
/// week): neither is counted again, so the money and the order's filled quantity stay what they were, and a new
/// fill on the order still counts.
#[test]
fn a_resting_orders_old_fill_relisted_after_a_restore_is_not_counted_twice() {
    let mut live = engine();
    live.size_fill_window(HOUR_MS);
    // `x` rests at 10 with one partial fill on the first day; `y` fills a unit a day for ten days after it.
    for (order_client_id, qty) in [("x", 10.0), ("y", 1_000.0)] {
        let mut resting = order(order_client_id, OrderStatus::Accepted, Some(T0));
        resting.request.qty = qty;
        live.registry.insert(key(order_client_id), resting);
    }
    let old = FillEvent { order_client_id: key("x"), ..fill(1, 1, 100.0, T0 + HOUR_MS) };
    deliver(&mut live, &old, "x", old.timestamp + 5);
    for d in 1..=10u64 {
        let ts = T0 + d as i64 * MS_PER_DAY + HOUR_MS;
        let f = FillEvent { order_client_id: key("y"), ..fill(100 + d, 1, 100.0, ts) };
        deliver(&mut live, &f, "y", ts + 5);
    }
    let filled = |e: &Engine<RecordingClient<OrderSessions>>| e.registry[&key("x")].filled_qty;
    assert_eq!(filled(&live), 1.0);
    let snap = live.journal_snapshot();
    assert!(snap.fill_floor_ms.is_some_and(|floor| old.timestamp < floor), "before the floor");
    let id = &old.trade_id;
    assert!(!snap.seen_trade_ids.contains(id) && !snap.fsm_only_trade_ids.contains(id));

    let mut replayed = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    let mut booted = engine();
    booted.size_fill_window(HOUR_MS);
    booted.restore_runtime_state(&snap);
    let (_, x) =
        snap.registry.iter().find(|(c, _)| c == "x").expect("a resting order rides the Snapshot");
    booted.registry.insert(key("x"), x.clone());
    let now = T0 + 11 * MS_PER_DAY;
    for e in [&mut replayed, &mut booted] {
        let before = money(e);
        deliver(e, &old, "x", now);
        assert_eq!(filled(&*e), 1.0, "the re-listed wrap is not counted again");
        assert_eq!(money(e), before, "nor the bare fill");
        let new = FillEvent { order_client_id: key("x"), ..fill(200, 1, 100.0, now) };
        deliver(e, &new, "x", now);
        assert_eq!(filled(&*e), 2.0, "a new fill on the order counts");
    }
}
