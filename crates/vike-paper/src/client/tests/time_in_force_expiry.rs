use super::support::{bar, drain};
use super::*;
use crate::multi::ExecutionClientPaperMulti;
use std::assert_matches;
use vike_execution::ExecutionClient;
use vike_model::Venue;
use vike_model::events::CancelCause;
use vike_model::{OrderRequest, TimeInForce};
use vike_order_sessions::test_support::{key, name, table};
// The day helpers now live in the model (dedup A4) — the local aliases were removed.
use vike_model::{MS_PER_DAY, utc_day};

/// A resting buy limit at 90 that only fills if the bar trades down to it.
fn limit(
    order_client_id: &str,
    tif: TimeInForce,
    gtd_expiry: Option<i64>,
    ts: i64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        time_in_force: tif,
        gtd_expiry,
        timestamp: ts,
        ..Default::default()
    }
}

fn client() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0)
}

/// (order client id, ts) of every `OrderExpired` — the model's purpose-built expiry variant, which is
/// what a venue emits and what the OMS FSM terminalizes as `OrderStatus::Expired`.
fn expired_in(events: &[Event]) -> Vec<(String, i64)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderExpired(x) => Some((name(x.order_client_id).to_string(), x.timestamp)),
            _ => None,
        })
        .collect()
}

/// (order client id, cause) of every `OrderCanceled` — expiry itself must NOT use this vocabulary.
fn canceled_in(events: &[Event]) -> Vec<(String, CancelCause)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(x) => Some((name(x.order_client_id).to_string(), x.cause)),
            _ => None,
        })
        .collect()
}

fn expired(c: &mut ExecutionClientPaper) -> Vec<(String, i64)> {
    expired_in(&drain(c))
}

/// GTD expires on the first bar whose OPEN ts is at or past its deadline — not on the bar
/// before it — and that bar's fill pass no longer sees the order.
#[test]
fn gtd_expires_on_the_first_bar_at_or_past_its_deadline() {
    let mut c = client();
    c.submit(&limit("g1", TimeInForce::Gtd, Some(2_000), 0), &table()).unwrap();

    // a bar strictly BEFORE the deadline: still resting, nothing expired.
    c.on_bar(&bar(1_999, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty(), "not yet expired one ms before the deadline");
    assert_eq!(c.pending.len(), 1, "still resting");

    // the bar AT the deadline expires it, stamped with that ts.
    c.on_bar(&bar(2_000, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c), vec![("g1".to_string(), 2_000)]);
    assert!(c.pending.is_empty(), "expired order left the resting book");
}

/// Expiry fires exactly ONCE — later bars re-emit nothing.
#[test]
fn gtd_expires_only_once() {
    let mut c = client();
    c.submit(&limit("g2", TimeInForce::Gtd, Some(1_000), 0), &table()).unwrap();
    c.on_bar(&bar(1_000, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c).len(), 1, "expires on the deadline bar");
    for ts in [2_000, 3_000, 4_000] {
        c.on_bar(&bar(ts, 100.0, 101.0, 95.0, 100.0));
    }
    assert!(expired(&mut c).is_empty(), "never expires a second time");
    assert!(c.expiry.is_empty(), "the deadline entry is dropped with the order");
}

/// The expiry sweep runs BEFORE the fill pass: an order whose deadline this bar carries it
/// past cannot fill on that bar, even though the bar's range would trigger it.
#[test]
fn an_expiring_order_does_not_fill_on_the_bar_that_expires_it() {
    let mut c = client();
    c.submit(&limit("g3", TimeInForce::Gtd, Some(2_000), 0), &table()).unwrap();
    // low 85 trades THROUGH the buy limit at 90 — it would fill if it were still alive.
    c.on_bar(&bar(2_000, 100.0, 101.0, 85.0, 95.0));
    assert!(c.fills.lock().unwrap().is_empty(), "expired order does not fill");
    assert_eq!(expired(&mut c).len(), 1, "it is terminalized as expired instead");
}

/// Expiry cancels resting orders WITHOUT touching fills or position: an order that fills
/// before its deadline is untouched by the sweep.
#[test]
fn a_fill_before_the_deadline_is_unaffected() {
    let mut c = client();
    c.submit(&limit("g4", TimeInForce::Gtd, Some(9_000), 0), &table()).unwrap();
    c.on_bar(&bar(1_000, 100.0, 101.0, 85.0, 95.0)); // trades through 90 → fills
    assert_eq!(c.fills.lock().unwrap().len(), 1, "fills normally before the deadline");
    assert_eq!(c.position, 1.0);
    c.on_bar(&bar(9_000, 100.0, 101.0, 95.0, 100.0)); // past the deadline
    assert!(expired(&mut c).is_empty(), "a filled order never expires afterwards");
    assert_eq!(c.fills.lock().unwrap().len(), 1, "no extra fill");
    assert_eq!(c.position, 1.0, "expiry never moves position");
}

/// A `Gtd` with no `gtd_expiry` has no deadline and rests like GTC.
#[test]
fn gtd_without_a_deadline_never_expires() {
    let mut c = client();
    c.submit(&limit("g5", TimeInForce::Gtd, None, 0), &table()).unwrap();
    assert!(c.expiry.is_empty() && c.expiry_next == i64::MAX, "no date: no deadline kept");
    c.on_bar(&bar(i64::MAX / 2, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty());
    assert_eq!(c.pending.len(), 1);
}

/// Day expires at the UTC-day boundary of the day it was born on (its stamp, `day_anchor_of`): it
/// survives every bar on that day and dies on the first bar of the next one.
#[test]
fn day_expires_at_the_utc_day_boundary() {
    let mut c = client();
    // stamped mid-day on UTC day 0: its day
    c.submit(&limit("d1", TimeInForce::Day, None, 12 * 3_600_000), &table()).unwrap();
    // last ms of UTC day 0: still alive
    c.on_bar(&bar(MS_PER_DAY - 1, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty(), "alive through the end of its own UTC day");
    assert_eq!(c.pending.len(), 1);
    // first ms of the next UTC day: expired
    c.on_bar(&bar(MS_PER_DAY, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c), vec![("d1".to_string(), MS_PER_DAY)]);
    assert!(c.pending.is_empty());
}

/// GTC — the default on every existing order — never expires, and records no state at all,
/// which is what keeps the r7 gate and every existing caller byte-identical.
#[test]
fn gtc_never_expires_and_records_nothing() {
    let mut c = client();
    c.submit(&limit("k1", TimeInForce::Gtc, Some(1), 0), &table()).unwrap(); // deadline ignored for GTC
    assert!(c.expiry.is_empty(), "GTC records no expiry state");
    for ts in [1, 1_000, 10 * MS_PER_DAY] {
        c.on_bar(&bar(ts, 100.0, 101.0, 95.0, 100.0));
    }
    assert!(expired(&mut c).is_empty(), "GTC never expires");
    assert_eq!(c.pending.len(), 1, "still resting after ten days");
}

/// A default-constructed request (the `..Default::default()` every in-tree producer builds) is
/// GTC, so it records nothing AND its event stream carries no expiry/cancel at all — the
/// byte-identity property the r7 gate depends on, asserted on the stream rather than on the
/// guard's own spelling. It carries `qty: 1.0` and nothing else: the book refuses an order with no
/// size at the submit, and this test is about the default LIFETIME, not the default size.
#[test]
fn a_default_request_is_inert() {
    let mut c = client();
    let req = OrderRequest { order_client_id: key("z1"), qty: 1.0, ..Default::default() };
    assert_matches!(
        req.time_in_force,
        TimeInForce::Gtc,
        "the model default must stay Gtc — an expiring default would move the parity fixtures"
    );
    c.submit(&req, &table()).unwrap();
    assert!(c.expiry.is_empty(), "a default request records no deadline");
    for ts in [0, MS_PER_DAY, 10 * MS_PER_DAY] {
        c.on_bar(&bar(ts, 100.0, 101.0, 95.0, 100.0));
    }
    let events = drain(&mut c);
    assert!(expired_in(&events).is_empty(), "no expiry on the default path");
    assert!(canceled_in(&events).is_empty(), "no cancel on the default path");
}

/// IOC/FOK are immediate-execution semantics, not a resting deadline — this sweep leaves them
/// alone (documented on `OrderExpiry`), so they cannot silently start disappearing.
#[test]
fn ioc_and_fok_are_untouched_by_the_deadline_sweep() {
    for tif in [TimeInForce::Ioc, TimeInForce::Fok] {
        let mut c = client();
        c.submit(&limit("i1", tif, Some(1), 0), &table()).unwrap();
        assert!(c.expiry.is_empty(), "{tif:?} records no deadline");
        c.on_bar(&bar(10 * MS_PER_DAY, 100.0, 101.0, 95.0, 100.0));
        assert!(expired(&mut c).is_empty(), "{tif:?} is not expired by this check");
    }
}

/// Cancel-then-expire cannot double-emit: a user cancel drops the deadline with the order.
#[test]
fn a_user_cancel_removes_the_deadline() {
    let mut c = client();
    c.submit(&limit("c1", TimeInForce::Gtd, Some(1_000), 0), &table()).unwrap();
    c.cancel(key("c1"), &table(), vike_model::OrderCancelIntent::Unspecified).unwrap();
    assert!(c.expiry.is_empty(), "cancel drops the deadline entry");
    c.on_bar(&bar(1_000, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty(), "an already-canceled order never expires");
}

/// Expiry uses the model's `OrderExpired` variant, NOT an `OrderCanceled` —
/// the distinction a strategy reacting to `OrderEventKind::Expired` depends on, and the reason
/// a paper trade log and a live trade log agree on status for the identical order.
#[test]
fn expiry_emits_order_expired_not_a_cancel() {
    let mut c = client();
    c.submit(&limit("v1", TimeInForce::Gtd, Some(1_000), 0), &table()).unwrap();
    c.on_bar(&bar(1_000, 100.0, 101.0, 95.0, 100.0));
    let events = drain(&mut c);
    assert_eq!(expired_in(&events), vec![("v1".to_string(), 1_000)]);
    assert!(canceled_in(&events).is_empty(), "expiry must not use the cancel vocabulary");
}

/// RESOLUTION CAVEAT, pinned deliberately: `Bar.ts` is the bar's OPEN, so a deadline lying
/// strictly INSIDE a bar interval is only noticed at the NEXT open — the order survives, and
/// can fill, for up to one interval past its deadline. This is inherent to bar-resolution
/// simulation; the test exists so the overshoot cannot silently change.
#[test]
fn a_deadline_inside_a_bar_overshoots_to_the_next() {
    let mut c = client();
    // 1m bars; deadline 30s into the 12:00:00 bar.
    let open = 12 * 3_600_000;
    c.submit(&limit("o1", TimeInForce::Gtd, Some(open + 30_000), 0), &table()).unwrap();
    // the bar that CONTAINS the deadline: its open is still before it, so the order lives —
    // and the bar's full range fills it, 30s "after" it should have been dead.
    c.on_bar(&bar(open, 100.0, 101.0, 85.0, 95.0));
    assert!(expired(&mut c).is_empty(), "an interior deadline is not seen at the bar open");
    assert_eq!(c.fills.lock().unwrap().len(), 1, "it fills off the containing bar's range");

    // and with no fill available, expiry lands on the next open instead.
    let mut c2 = client();
    c2.submit(&limit("o2", TimeInForce::Gtd, Some(open + 30_000), 0), &table()).unwrap();
    c2.on_bar(&bar(open, 100.0, 101.0, 95.0, 100.0)); // never trades down to 90
    assert!(expired(&mut c2).is_empty(), "still resting through the containing bar");
    c2.on_bar(&bar(open + 60_000, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c2), vec![("o2".to_string(), open + 60_000)], "expires next open");
}

/// A `Day` order whose request was never stamped (`OrderRequest::timestamp` defaults to 0: a
/// caller handing the book a request directly, not through the core) must NOT be born expired:
/// the session anchors on the first BAR, so it lives out that bar's UTC day.
#[test]
fn an_unstamped_day_order_is_not_born_expired() {
    let mut c = client();
    c.submit(&limit("u1", TimeInForce::Day, None, 0), &table()).unwrap(); // ts = 0 ⇒ utc_day 0 (1970)
    assert_eq!(c.expiry_next, i64::MIN, "unanchored: the next bar walks");
    let today = 20_650 * MS_PER_DAY; // a plausible modern bar clock
    c.on_bar(&bar(today, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty(), "an unstamped Day order survives its first bar");
    assert_eq!(c.pending.len(), 1);
    assert_eq!(c.expiry_next, today + MS_PER_DAY, "anchored on that bar, once");
    c.on_bar(&bar(today + MS_PER_DAY, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c).len(), 1, "and expires on the next UTC day as normal");
}

/// Submitter CLOCK SKEW (the classic seconds-vs-ms mixup) is the CORE's to remove, not the book's:
/// the core stamps every order with its own clock (vike-core's `CoreThread::enter_operator_order`, pinned by
/// its `an_order_is_stamped_at_the_cores_clock_and_its_replacement_keeps_the_stamp`), and the book
/// reads the stamp it is given. So a seconds stamp handed to the book directly is a 1970 day,
/// over by the first bar. (Before T2 the book anchored on the first bar and this order lived out
/// `today`; the bar clock was the only clock the book could trust, as nothing stamped a request.)
#[test]
fn a_day_order_reads_the_stamp_it_is_given_and_the_core_removes_skew() {
    let mut c = client();
    let today = 20_650 * MS_PER_DAY;
    c.submit(&limit("u2", TimeInForce::Day, None, today / 1_000), &table()).unwrap(); // ts in SECONDS
    c.on_bar(&bar(today, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c), vec![("u2".to_string(), today)], "its stamp's day is long over");
}

/// A `Day` order lives out the UTC day it was BORN on, not the day of the first bar it sees: placed
/// Friday 20:00 on a market whose next bar is Monday's, it is expired by that bar, before its fill
/// pass. (Anchored on its first bar, as before T2, it rested and filled all Monday.)
#[test]
fn a_day_order_placed_friday_evening_is_expired_by_mondays_first_bar() {
    let friday = 20_651 * MS_PER_DAY; // 1970-01-01 (day 0) was a Thursday
    let monday_open = friday + 3 * MS_PER_DAY + 14 * 3_600_000;
    let mut c = client();
    c.submit(&limit("f1", TimeInForce::Day, None, friday + 20 * 3_600_000), &table()).unwrap();
    c.on_bar(&bar(monday_open, 100.0, 101.0, 85.0, 95.0)); // trades through the 90 buy
    assert_eq!(expired(&mut c), vec![("f1".to_string(), monday_open)]);
    assert!(c.fills.lock().unwrap().is_empty(), "it never fills on Monday");
}

/// A restored `Day` order keeps the live one's day (`day_anchor_of`, read by `submit` and by
/// `rest_journaled` alike): the book that restarted and the book that never did both keep it
/// through Friday and both end it on Saturday's first bar; a restored UNSTAMPED one takes its
/// registration's day (`OrderRecord::created_ms`), never the first bar after the boot.
#[test]
fn a_restored_day_order_expires_when_the_live_one_does() {
    let friday = 20_651 * MS_PER_DAY;
    let born = friday + 20 * 3_600_000;
    let (friday_late, saturday) = (friday + 23 * 3_600_000, friday + MS_PER_DAY + 3_600_000);
    let quiet = |ts| bar(ts, 100.0, 101.0, 95.0, 100.0); // never reaches the 90 buy
    // the live book that took it at `stamp`, and a fresh book handed its journaled record back
    let books = |stamp: i64| {
        let r = limit("r1", TimeInForce::Day, None, stamp);
        let mut live = client();
        let mut rec = vike_model::OrderRecord::new(r.clone());
        live.submit(&r, &table()).unwrap();
        super::trigger_kinds::apply_all(&mut rec, &drain(&mut live));
        rec.created_ms = Some(born); // the core registered it at its birth
        let mut restored = client();
        assert!(restored.rest_restored(&rec, None, 0), "it rests again");
        assert!(drain(&mut restored).is_empty(), "and says nothing");
        (live, restored)
    };
    let (mut live, mut restored) = books(born);
    let saturday_midnight = friday + MS_PER_DAY;
    assert_eq!(
        (live.expiry_next, restored.expiry_next),
        (saturday_midnight, saturday_midnight),
        "the restored order keeps the deadline it was born with"
    );
    for c in [&mut live, &mut restored] {
        c.on_bar(&quiet(friday_late));
        assert!(expired(c).is_empty(), "alive through Friday");
        c.on_bar(&quiet(saturday));
        assert_eq!(expired(c), vec![("r1".to_string(), saturday)], "ended by Saturday's first bar");
    }
    let (_, mut restored) = books(0);
    assert_eq!(restored.expiry_next, saturday_midnight, "its registration's day's end");
    restored.on_bar(&quiet(saturday));
    assert_eq!(
        expired(&mut restored),
        vec![("r1".to_string(), saturday)],
        "its registration's day"
    );
}

/// An expiring OTO PARENT cascade-cancels its held children: they can only ever arm on the
/// parent's FILL, so leaving them resting-but-inactive would strand them live for the rest of
/// the run.
#[test]
fn an_expiring_bracket_parent_cancels_its_held_children() {
    let mut c = client();
    let mut entry = limit("e1", TimeInForce::Gtd, Some(1_000), 0);
    entry.contingency_type = Some(vike_model::ContingencyType::Oto);
    c.submit(&entry, &table()).unwrap();
    for child in ["sl", "tp"] {
        let mut leg = limit(child, TimeInForce::Gtc, None, 0);
        leg.side = -1;
        leg.parent_order_id = Some(key("e1"));
        leg.linked_order_ids = vec![key("sl"), key("tp")];
        c.submit(&leg, &table()).unwrap();
    }
    assert_eq!(c.pending.len(), 3, "entry + two held exits resting");

    c.on_bar(&bar(1_000, 100.0, 101.0, 95.0, 100.0));
    let events = drain(&mut c);
    assert_eq!(expired_in(&events), vec![("e1".to_string(), 1_000)], "the parent expires");
    let mut cancels = canceled_in(&events);
    cancels.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        cancels,
        vec![
            ("sl".to_string(), CancelCause::ParentEnded),
            ("tp".to_string(), CancelCause::ParentEnded),
        ],
        "both held children are cascade-canceled, distinctly reasoned"
    );
    assert!(c.pending.is_empty(), "no orphaned leg left resting");
    assert!(c.contingency.is_empty(), "and no orphaned linkage left behind");
}

/// Per-book expiry under `ExecutionClientPaperMulti`: a symbol-less bar advances EVERY book
/// (so an order expires off the shared clock), while a symbol-tagged bar advances only its own
/// book — expiry is driven by the bar stream the book actually receives.
#[test]
fn multi_book_expiry_follows_each_books_own_bar_stream() {
    let mut multi = ExecutionClientPaperMulti::new();
    multi.add_book(ExecutionClientPaper::new(Venue::Sim, "AAA", 0.0, 0.0, 0.0));
    multi.add_book(ExecutionClientPaper::new(Venue::Sim, "BBB", 0.0, 0.0, 0.0));
    let mut a = limit("a1", TimeInForce::Gtd, Some(1_000), 0);
    a.symbol = "AAA".into();
    multi.submit(&a, &table()).unwrap();

    // a bar for the OTHER book only: book AAA never advances, so nothing expires.
    let mut b_bar = bar(1_000, 100.0, 101.0, 95.0, 100.0);
    b_bar.symbol = Some("BBB".into());
    multi.on_bar(&b_bar);
    assert_eq!(multi.book(Symbol::new("AAA")).expect("book AAA").pending.len(), 1, "AAA untouched");

    // a symbol-less bar fans out to every book, expiring the AAA order.
    multi.on_bar(&bar(1_000, 100.0, 101.0, 95.0, 100.0));
    assert!(
        multi.book(Symbol::new("AAA")).expect("book AAA").pending.is_empty(),
        "expired off the fanout"
    );
    let expiries: Vec<vike_model::orders::client_id::OrderIdKey> =
        std::iter::from_fn(|| multi.poll_events())
            .filter_map(|e| match e {
                Event::OrderExpired(x) => Some(x.order_client_id),
                _ => None,
            })
            .collect();
    assert_eq!(expiries, vec![key("a1")], "and surfaces through the router exactly once");
}

/// **Each timed order leaves its OWN deadline, by its number** (`qid`, the book's number of the order, which every
/// accepted order has, numbered by the core or not): a GTD order that FILLS drops its entry, one CANCELLED drops
/// its own, and the DAY order left still expires on the next UTC day, its fill pass never seeing it. The others'
/// entries stand at every step.
#[test]
fn each_timed_order_leaves_its_own_deadline_by_number() {
    let mut c = client();
    c.submit(&limit("fills", TimeInForce::Gtd, Some(10 * MS_PER_DAY), 0), &table()).unwrap();
    c.submit(
        &OrderRequest {
            price: Some(80.0),
            ..limit("cancelled", TimeInForce::Gtd, Some(10 * MS_PER_DAY), 0)
        },
        &table(),
    )
    .unwrap();
    c.submit(
        &OrderRequest { price: Some(70.0), ..limit("day", TimeInForce::Day, None, 0) },
        &table(),
    )
    .unwrap();
    let deadlines = |c: &ExecutionClientPaper| -> Vec<(u64, String)> {
        c.expiry.iter().map(|(qid, id, _)| (*qid, name(*id).to_string())).collect()
    };
    let all = vec![(1, "fills".into()), (2, "cancelled".into()), (3, "day".into())];
    assert_eq!(deadlines(&c), all, "under each order's number, ascending");

    // the bar trades down to 85: the 90 buy fills and only its deadline leaves
    c.on_bar(&bar(1_000, 100.0, 101.0, 85.0, 95.0));
    let filled: Vec<String> = drain(&mut c)
        .into_iter()
        .filter_map(|e| match e {
            Event::OrderFilled(f) => Some(name(f.order_client_id).to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(filled, vec!["fills".to_string()]);
    assert_eq!(deadlines(&c), all[1..].to_vec(), "the filled order's deadline left by its number");

    c.cancel(key("cancelled"), &table(), vike_model::OrderCancelIntent::Unspecified).unwrap();
    assert_eq!(canceled_in(&drain(&mut c)), vec![("cancelled".to_string(), CancelCause::User)]);
    assert_eq!(deadlines(&c), all[2..].to_vec(), "the cancelled order's deadline left with it");

    // the next UTC day: the Day order (anchored on the first bar) expires before the pass, which trades
    // through its 70 and fills nothing
    c.on_bar(&bar(MS_PER_DAY + 1_000, 100.0, 101.0, 60.0, 95.0));
    let events = drain(&mut c);
    assert_eq!(expired_in(&events), vec![("day".to_string(), MS_PER_DAY + 1_000)]);
    assert!(
        !events.iter().any(|e| matches!(e, Event::OrderFilled(_))),
        "an expired order never fills"
    );
    assert!(c.expiry.is_empty() && c.pending.is_empty());
}

/// **The book's nearest deadline follows its earliest timed order** (`expiry_next`; the owner's «are you checking it on
/// every bar?», 2026-12-22): each deadline is kept once, at the order's birth, so a bar asks one compare and walks the
/// deadlines only when one is due. A later order with an earlier deadline lowers it; the earliest leaving (its fill,
/// its cancel, its expiry) moves it to the next; a modify keeps the deadline the order was born with.
#[test]
fn the_nearest_deadline_follows_the_earliest_order() {
    let mut c = client();
    assert_eq!(c.expiry_next, i64::MAX, "no timed order: nothing is due");
    let gtd = |id, price, deadline| OrderRequest {
        price: Some(price),
        ..limit(id, TimeInForce::Gtd, Some(deadline), 0)
    };
    let day = OrderRequest { price: Some(60.0), ..limit("day", TimeInForce::Day, None, 1_000) };
    let placed = [
        (day, MS_PER_DAY),
        (gtd("modified", 70.0, 6_000), 6_000),
        (gtd("cancelled", 80.0, 5_000), 5_000),
        (gtd("fills", 90.0, 4_000), 4_000),
    ];
    for (request, nearest) in &placed {
        c.submit(request, &table()).unwrap();
        assert_eq!(c.expiry_next, *nearest, "{:?} lowers it", name(request.order_client_id));
    }
    c.on_bar(&bar(1_000, 100.0, 101.0, 85.0, 95.0)); // fills the 90 buy only
    assert_eq!(c.fills.lock().unwrap().len(), 1);
    assert_eq!(c.expiry_next, 5_000, "the earliest filled: the next");
    c.cancel(key("cancelled"), &table(), vike_model::OrderCancelIntent::Unspecified).unwrap();
    assert_eq!(c.expiry_next, 6_000, "the earliest cancelled: the next");
    c.modify(&placed[1].0, &table(), None, Some(75.0)).unwrap();
    assert_eq!(c.expiry_next, 6_000, "a modify keeps the deadline it was born with");
    drain(&mut c);
    c.on_bar(&bar(5_999, 100.0, 101.0, 95.0, 100.0));
    assert!(expired(&mut c).is_empty(), "nothing is due before the nearest");
    c.on_bar(&bar(6_000, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c), vec![("modified".to_string(), 6_000)], "exactly at its deadline");
    assert_eq!(c.expiry_next, MS_PER_DAY, "the earliest expired: the next");
    c.on_bar(&bar(MS_PER_DAY, 100.0, 101.0, 95.0, 100.0));
    assert_eq!(expired(&mut c), vec![("day".to_string(), MS_PER_DAY)]);
    assert_eq!(c.expiry_next, i64::MAX, "the last one gone: nothing is due");
}

/// A quote is the clock too: a GTD order expires on the first quote at or past its deadline, and a quote of a book
/// holding no timed order (which drops `quote_cold`) leaves the next timed order's expiry to the quotes after it.
#[test]
fn gtd_expires_on_the_first_quote_at_or_past_its_deadline() {
    let mut c = client();
    let symbol = Symbol::new("BTCUSDT");
    c.on_tick_quote_key(symbol, 100.0, 101.0, 500);
    assert!(!c.quote_cold, "a quote of a book with no timed order and no term drops the flag");
    c.submit(&limit("gq", TimeInForce::Gtd, Some(2_000), 600), &table()).unwrap();
    assert!(c.quote_cold, "a timed order raises it");
    c.on_tick_quote_key(symbol, 100.0, 101.0, 1_999);
    assert!(expired(&mut c).is_empty(), "not yet expired one ms before the deadline");
    c.on_tick_quote_key(symbol, 100.0, 101.0, 2_000);
    assert_eq!(expired(&mut c), vec![("gq".to_string(), 2_000)]);
    assert!(c.pending.is_empty() && c.expiry.is_empty());
}

#[test]
fn utc_day_floors_across_the_epoch() {
    assert_eq!(utc_day(0), 0);
    assert_eq!(utc_day(MS_PER_DAY - 1), 0);
    assert_eq!(utc_day(MS_PER_DAY), 1);
    assert_eq!(utc_day(-1), -1, "pre-epoch floors down, so days stay monotone");
}

/// A `Gtd` order that takes a queue PARTIAL keeps its deadline for the rest that rests on (`client/book_fill.rs`'s
/// `fill_partials`): the rest expires at the deadline as the whole order would have. Before, the piece's fill dropped
/// the deadline (`emit_fill`, which drops the deadline of the order it fills) and the rest never expired.
#[test]
fn a_queue_partials_rest_keeps_its_deadline() {
    let btc = Symbol::new("BTCUSDT");
    let mut c = queue_book();
    let order = OrderRequest { qty: 4.0, ..limit("g", TimeInForce::Gtd, Some(2_000), 1) };
    c.submit(&order, &table()).unwrap();
    // five ahead at 90: a print of 7 there fills 2, and the rest of 2 rests on
    c.on_tick_trade_key(btc, 90.0, 7.0, 1_000);
    assert_eq!(c.fills.lock().unwrap().len(), 1, "a piece filled");
    assert_eq!(c.pending.first().map(|o| o.size), Some(2.0), "the rest rests on");
    drain(&mut c);
    // a print at the deadline that reaches no order: the rest expires on it
    c.on_tick_trade_key(btc, 100.0, 1.0, 2_000);
    assert_eq!(expired(&mut c), vec![("g".to_string(), 2_000)], "the rest expires at its deadline");
    assert!(c.pending.is_empty() && c.ids.is_empty() && c.expiry.is_empty(), "nothing is left");
}

/// A queue book (the risk-averse model, seed 0) handed a book of 5 at the bid 90 and 5 at the ask 101.
fn queue_book() -> ExecutionClientPaper {
    use vike_fills::queue_model::QueueModelKind;
    use vike_marketdata::{L2Book, L2BookLevel};
    let mut c = client().with_queue_model(QueueModelKind::RiskAverse, 0.0);
    let mut book = L2Book::new(0.01);
    book.apply_snapshot(1, &[L2BookLevel::new(90.0, 5.0)], &[L2BookLevel::new(101.0, 5.0)]);
    c.on_l2_book(Symbol::new("BTCUSDT"), &Arc::new(book));
    c
}

/// The deadline held across a piece's fill goes with a rest the reduce-only law then ends: long 1, a `Gtd` reduce-only
/// sell of 3 at 101 five behind; a print of 7 there gives it 2, capped to the 1 it reduces, and its rest ends
/// (`ReduceOnly`) with its deadline: no deadline is left, and the book's nearest is none (`i64::MAX`).
#[test]
fn a_reduce_only_queue_partials_ended_rest_takes_its_deadline() {
    let btc = Symbol::new("BTCUSDT");
    let mut c = queue_book();
    c.on_position(btc, 1.0);
    let order = limit("x", TimeInForce::Gtd, Some(2_000), 1);
    let order = OrderRequest { side: -1, qty: 3.0, price: Some(101.0), reduce_only: true, ..order };
    c.submit(&order, &table()).unwrap();
    drain(&mut c);
    c.on_tick_trade_key(btc, 101.0, 7.0, 1_000);
    let events = drain(&mut c);
    assert_eq!(c.fills.lock().unwrap().len(), 1, "{events:?}");
    assert_eq!(canceled_in(&events), vec![("x".to_string(), CancelCause::ReduceOnly)]);
    assert_eq!(c.position, 0.0);
    assert!(c.pending.is_empty() && c.ids.is_empty(), "nothing rests");
    assert!(c.expiry.is_empty() && c.expiry_next == i64::MAX, "no deadline is left");
}
