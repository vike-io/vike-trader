//! Netting-truth end-to-end gate (law A7): the fake bridge's `netting` mode replays the Java
//! sidecar's position-per-order behavior — including the authoritative `position` lines — and
//! the exec client's re-anchor legs must land the core `Account` on EXACTLY the venue's
//! realized/remaining-basis attribution (see `src/execution/netting.rs` module doc for the law).
//!
//! The brief's A/B scenario, in units of 1000 (venue minimum): short 1000@100 (A) +
//! short 1000@110 (B) → blended avg 105; buy 1000@108 nets against A in candidate order.
//! Venue truth: realized (100−108)·1000 = −8000, remainder short 1000@110. The blended fold
//! alone books −3000 and keeps 105 — the re-anchor legs must contribute the −5000 attribution
//! difference and re-base the remainder at 110. A final buy 1000@112 proves convergence: both
//! attributions agree on the last close (−2000), no further legs.

use std::assert_matches;
use vike_model::Venue;
use vike_order_sessions::test_support::{key, table};

use crate::support::{BRIDGE, config, priced_order};
use vike_dukascopy::ExecutionClientDukascopy;
use vike_execution::testing::recv_event;
use vike_execution::{Account, BalanceMode, ExecutionClient, Ingest, event_channel};
use vike_model::OrderRequest;
use vike_model::events::{CancelCause, Event};

/// Drain `n` events, folding every bare `Event::Fill` into `account` (exactly what the core's
/// engine does with the bare fill lane) and returning the drained events for shape asserts.
fn drain(
    rx: &mut tokio::sync::mpsc::Receiver<Ingest>,
    account: &mut Account,
    n: usize,
) -> Vec<Event> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let event = recv_event(rx);
        if let Event::Fill(fill) = &event {
            account.apply_fill(fill);
        }
        out.push(event);
    }
    out
}

fn position(account: &Account) -> (f64, f64) {
    let key: vike_execution::PositionKey = (
        vike_model::InstrumentKey::new(vike_model::Venue::Dukascopy, "EURUSD"),
        vike_model::events::PositionSide::Both,
    );
    account.positions.get(&key).map(|p| (p.size, p.average_price)).unwrap_or((0.0, 0.0))
}

#[test]
fn netted_close_reanchors_account_to_venue_attribution() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["netting".into()],
        &config(),
        events,
    )
    .expect("ready");
    let mut account = Account::new(1.0, Venue::Dukascopy, None, BalanceMode::Delta);

    // 1) Short 1000 @ 100 (order A): Submitted, Accepted, bare Fill, OrderFilled — the venue
    //    position line (−1000 @ 100) matches the blend, so NO synthesized legs follow.
    client.submit(&priced_order("c1", -1, 1000.0, 100.0, 1), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 4);
    assert_matches!(&evs[3], Event::OrderFilled(e) if e.order_client_id == key("c1"), "{evs:?}");
    assert_eq!(position(&account), (-1000.0, 100.0));

    // 2) Short 1000 @ 110 (order B): blended avg (105) still equals the venue's signed-weighted
    //    avg of two WHOLE orders — in sync, no legs.
    client.submit(&priced_order("c2", -1, 1000.0, 110.0, 2), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 4);
    assert_matches!(&evs[3], Event::OrderFilled(e) if e.order_client_id == key("c2"), "{evs:?}");
    assert_eq!(position(&account), (-2000.0, 105.0));

    // 3) Buy 1000 @ 108 → netted close of A. The blend books (108−105)·(−1000) = −3000 and
    //    keeps 105; the venue realized (100−108)·1000 = −8000 and keeps the remainder at 110.
    //    The position line (−1000 @ 110) triggers the re-anchor: close 1000 @ 110 (realizing
    //    the −5000 attribution difference) + reopen short 1000 @ 110 — SIX events total.
    client.submit(&priced_order("c3", 1, 1000.0, 108.0, 3), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 6);
    assert_matches!(&evs[3], Event::OrderFilled(e) if e.order_client_id == key("c3"), "{evs:?}");
    let (Event::Fill(close), Event::Fill(reopen)) = (&evs[4], &evs[5]) else {
        panic!("expected two bare re-anchor fills after the wrap, got {evs:?}");
    };
    assert!(close.trade_id.starts_with("NETRA-EURUSD:"), "{}", close.trade_id);
    assert!(reopen.trade_id.starts_with("NETRA-EURUSD:"), "{}", reopen.trade_id);
    assert_ne!(close.trade_id, reopen.trade_id);
    assert_eq!((close.side, close.last_qty, close.last_price), (1, 1000.0, 110.0));
    assert_eq!((reopen.side, reopen.last_qty, reopen.last_price), (-1, 1000.0, 110.0));
    // EXACT venue attribution on the Account: realized −8000 as [−3000 blend, −5000 re-anchor],
    // remainder short 1000 re-based at B's own entry 110.
    assert_eq!(account.closed_pnls, vec![-3000.0, -5000.0]);
    assert_eq!(account.realized_pnl, -8000.0);
    assert_eq!(position(&account), (-1000.0, 110.0));

    // 4) Buy 1000 @ 112 closes the remainder. Blend and venue agree on a FULL close
    //    ((110−112)·1000 = −2000) — flat position line, NO further legs.
    client.submit(&priced_order("c4", 1, 1000.0, 112.0, 4), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 4);
    assert_matches!(&evs[3], Event::OrderFilled(e) if e.order_client_id == key("c4"), "{evs:?}");
    assert_eq!(account.closed_pnls, vec![-3000.0, -5000.0, -2000.0]);
    assert_eq!(account.realized_pnl, -10000.0);
    assert_eq!(position(&account), (0.0, 0.0));

    client.detach();
}

/// **A reduce-only close the venue can only PARTLY take ends partly filled, then canceled in words, never
/// `OrderFilled`.** The node holds 2000 long where the venue holds 1000 (an unheard close, a stop-loss that fired after
/// a restart), and the flatten sells 2000 reduce-only: the jar closes the 1000 the venue holds and drops the rest
/// (`NettingPlan.compute` with `reduceOnly`), then reported that one leg as the order's `OrderFilled`, which read as a
/// full close in `order ls` (v0.1.95 to v0.1.96). The fill is the same either way (the account closes exactly the
/// 1000); the order's end is now `OrderPartiallyFilled` then `OrderCanceled` naming the 1000 not executed, and the order
/// FSM (`OrderRecord::apply`) takes both.
#[test]
fn a_reduce_only_close_larger_than_the_venues_position_ends_partly_filled_then_canceled_in_words() {
    use vike_model::{OrderRecord, OrderStatus};
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["netting".into()],
        &config(),
        events,
    )
    .expect("ready");
    let mut account = Account::new(1.0, Venue::Dukascopy, None, BalanceMode::Delta);

    client.submit(&priced_order("open", 1, 1000.0, 1.10, 1), &table()).unwrap();
    drain(&mut rx, &mut account, 4);
    assert_eq!(position(&account), (1000.0, 1.10));

    let flatten = OrderRequest { reduce_only: true, ..priced_order("flat", -1, 2000.0, 1.12, 2) };
    let mut mo = OrderRecord::new(flatten.clone());
    client.submit(&flatten, &table()).unwrap();
    // Submitted, Accepted, the bare Fill of the one leg, its wrap; then the end.
    let mut evs = drain(&mut rx, &mut account, 4);
    assert_matches!(
        &evs[3], Event::OrderPartiallyFilled(e) if e.order_client_id == key("flat") && e.fill.last_qty == 1000.0,
        "a close filled short is not the order's OrderFilled: {evs:?}"
    );
    evs.push(recv_event(&mut rx));
    let Event::OrderCanceled(c) = &evs[4] else {
        panic!("expected the cancel of the rest, got {evs:?}")
    };
    // the other 1000 were NOT executed: a reduce-only order never opens a position (1000 of 2000 filled, below)
    assert_eq!(c.cause, CancelCause::ReduceOnly, "{c:?}");

    for event in evs.iter().filter(|e| !matches!(e, Event::Fill(_))) {
        mo.apply(event).unwrap_or_else(|e| panic!("the order FSM refused {event:?}: {e:?}"));
    }
    assert_eq!((mo.status, mo.filled_qty), (OrderStatus::Canceled, 1000.0));
    assert_eq!(
        position(&account),
        (0.0, 0.0),
        "the 1000 the venue held is closed, nothing else booked"
    );
    client.detach();
}

/// Multi-leg netting: one buy sweeps BOTH shorts (partial + terminal legs under one order client id) and
/// opens a remainder. The re-anchor fires MID-PLAN — after leg 1 the venue's remaining basis is
/// B's own 110 while the blend still holds 105 — and from then on every leg realizes exactly the
/// venue's per-order attribution, so the running `closed_pnls` match the venue leg-for-leg.
#[test]
fn full_sweep_with_remainder_reanchors_mid_plan() {
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program(
        BRIDGE,
        &["netting".into()],
        &config(),
        events,
    )
    .expect("ready");
    let mut account = Account::new(1.0, Venue::Dukascopy, None, BalanceMode::Delta);

    client.submit(&priced_order("c1", -1, 1000.0, 100.0, 1), &table()).unwrap();
    drain(&mut rx, &mut account, 4);
    client.submit(&priced_order("c2", -1, 1000.0, 110.0, 2), &table()).unwrap();
    drain(&mut rx, &mut account, 4);

    // Buy 3000 @ 108: leg 1 closes A (partial wrap; venue line −1000@110 → re-anchor pair),
    // leg 2 closes B (partial wrap; flat line, in sync), remainder opens long 1000 (terminal
    // wrap; line +1000@108, in sync) — Submitted + Accepted + 3 × (bare fill + wrap) + 2
    // re-anchor legs = 10 events.
    client.submit(&priced_order("c5", 1, 3000.0, 108.0, 3), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 10);
    assert_matches!(
        &evs[3], Event::OrderPartiallyFilled(e) if e.order_client_id == key("c5"),
        "{evs:?}"
    );
    assert_matches!(
        (&evs[4], &evs[5]), (Event::Fill(c), Event::Fill(o))
        if c.trade_id.starts_with("NETRA-") && o.trade_id.starts_with("NETRA-"),
        "{evs:?}"
    );
    assert_matches!(
        &evs[7], Event::OrderPartiallyFilled(e) if e.order_client_id == key("c5"),
        "{evs:?}"
    );
    assert_matches!(&evs[9], Event::OrderFilled(e) if e.order_client_id == key("c5"), "{evs:?}");
    // Per-leg venue attribution, exactly: leg A −8000 (as −3000 blend + −5000 re-anchor),
    // leg B +2000 ((110−108) short), remainder long 1000 opens at 108 on both sides.
    assert_eq!(account.closed_pnls, vec![-3000.0, -5000.0, 2000.0]);
    assert_eq!(account.realized_pnl, -6000.0);
    assert_eq!(position(&account), (1000.0, 108.0));

    // Nothing further pending: the next submit's Submitted event must be the NEXT thing on the
    // lane (i.e. no stray re-anchor legs were queued behind the sweep).
    client.submit(&priced_order("c6", -1, 1000.0, 109.0, 4), &table()).unwrap();
    let evs = drain(&mut rx, &mut account, 4);
    assert_matches!(&evs[0], Event::OrderSubmitted(e) if e.order_client_id == key("c6"), "{evs:?}");
    assert_matches!(&evs[3], Event::OrderFilled(e) if e.order_client_id == key("c6"), "{evs:?}");
    assert_eq!(account.realized_pnl, -5000.0); // −6000 + (109−108)·1000
    assert_eq!(position(&account), (0.0, 0.0));

    client.detach();
}
