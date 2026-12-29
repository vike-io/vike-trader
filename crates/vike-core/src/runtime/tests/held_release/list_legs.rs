//! A LEG OF AN ORDER LIST that carries a release (`held_release.rs` and `cold/contingency.rs`). Held for its release, an
//! order is in no registry and outside the contingency book (`lower_submit` holds it before the book files its links), so
//! its list could not reach it there: an OCO sibling's fill would not cancel it, an OUO sibling's would not resize it,
//! the list's end would not drop it, and its release would be judged apart from its live siblings. No door builds such a
//! leg (a submit's wire carries no link; a list's and a bracket's legs carry no release): the core refuses one at accept
//! (`RefusalCoreOrder::ListLegTakesNoRelease`), holding nothing and sending nothing. A release its VENUE holds is no core
//! hold, and a lone leg with no release goes at once beside its siblings, one claim with them on a spot holding.

use super::*;
use crate::runtime::refusals::RefusalCoreOrder;
use vike_model::events::{
    CancelCause, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderPartiallyFilled,
    OrderSubmitted, PositionSide,
};
use vike_order_sessions::OrderSessions;

/// A SELL 1 limit at `price` on `venue`'s `symbol` under the id `id`, the OCO leg of `other`, released at `release`.
fn oco_leg(
    (venue, symbol): (Venue, &str),
    (id, other): (&str, &str),
    price: f64,
    release: Option<OrderRelease>,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue,
        symbol: symbol.into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(price),
        release,
        contingency_type: Some(vike_model::ContingencyType::Oco),
        linked_order_ids: vec![key(other)],
        ..Default::default()
    }
}

/// The venue's answer to the order `order` on `(venue, symbol)`, as a real adapter sends it: submitted and accepted, then,
/// with `fill`, its whole `qty` filled at `px`.
fn venue_says(
    c: &mut Core,
    order: &OrderClientId,
    (venue, symbol): (Venue, &str),
    fill: Option<(f64, f64)>,
) {
    venue_fills(c, order, (venue, symbol), fill.map(|(qty, px)| (qty, px, true)));
}

/// [`venue_says`] with a fill of `qty` at `px` that is the order's last (`whole`) or a partial one.
fn venue_fills(
    c: &mut Core,
    order: &OrderClientId,
    (venue, symbol): (Venue, &str),
    fill: Option<(f64, f64, bool)>,
) {
    let order_client_id = key(order.as_str());
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id,
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id,
        venue_order_id: Some(format!("v-{order}").into()),
        timestamp: 0,
    })));
    let Some((qty, px, whole)) = fill else { return };
    let side = c.hot.engine.registry.get(&order_client_id).expect("a sent order").request.side;
    let fill = FillEvent {
        trade_id: vike_model::events::TradeId::prefixed("t-", order),
        order_client_id,
        venue,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(px),
        position_side: PositionSide::Both,
    };
    c.dispatch(Ingest::Event(Event::Fill(fill.clone())));
    c.dispatch(Ingest::Event(if whole {
        Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: 0 })
    } else {
        Event::OrderPartiallyFilled(OrderPartiallyFilled { order_client_id, fill, timestamp: 0 })
    }));
}

/// The ids of every order that reached `c`'s venue, in order.
fn sent(c: &Core) -> Vec<String> {
    let sent = &c.hot.engine.client.submissions;
    sent.iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect()
}

/// The registry status of THE order `order`, if any.
fn status(c: &Core, order: &OrderClientId) -> Option<OrderStatus> {
    c.hot.engine.registry.get(&key(order.as_str())).map(|m| m.status)
}

/// `order` was refused AT ACCEPT: rejected in the core's own words, held nowhere and never sent. Asked right after its
/// submit, before any release time: a refusal at the release would fail it.
fn refused_at_accept(c: &mut Core, order: &OrderClientId) {
    assert_eq!(status(c, order), Some(OrderStatus::Rejected), "at accept: {:?}", c.hot.recent);
    assert!(c.held_release_number(order).is_none(), "held nowhere");
    assert!(!sent(c).contains(&order.to_string()), "never sent: {:?}", c.hot.recent);
    let words = RefusalCoreOrder::ListLegTakesNoRelease.error_code();
    assert!(rejections(c).contains(&words), "in the core's own words");
}

/// A core on the spot pair `(venue, symbol)` (a `Cash` symbol) holding 1.
fn spot_holding_one((venue, symbol): (Venue, &str)) -> Core {
    let mut c = core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    );
    c.hot.engine.account.admit_margin_mode(symbol, Some(vike_model::MarginMode::Cash));
    let book = (vike_model::InstrumentKey::new(venue, symbol), PositionSide::Both);
    let long =
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(book, long);
    c
}

/// **Suspect 1: no held leg outlives its OCO sibling's fill.** `b`, held for its release at 5 000, is the OCO leg of
/// `a`, which rests and fills whole before that. Held outside the book, `b` was out of the fill's reach: the drive said
/// it cancelled `b` and the release sent it at 5 000 all the same, a second sell of one OCO pair (a double fill). Refused
/// at accept, it is held nowhere and never sent; `a` alone ever reaches the venue.
#[test]
fn an_oco_leg_with_a_release_never_outlives_its_siblings_fill() {
    let at_x = (Venue::Deribit, SYM);
    let mut c = core_on(Venue::Deribit, None);
    let b = submit(&mut c, oco_leg(at_x, ("oco-b", "oco-a"), 120.0, at(5_000)));
    refused_at_accept(&mut c, &b);
    let a = submit(&mut c, oco_leg(at_x, ("oco-a", "oco-b"), 110.0, None));
    venue_says(&mut c, &a, at_x, Some((1.0, 110.0)));
    assert_eq!(status(&c, &a), Some(OrderStatus::Filled), "PREMISE: the sibling filled");

    c.drive_due_timers(5_000);
    assert_eq!(
        sent(&c),
        [a.to_string()],
        "the filled leg alone ever reached the venue: {:?}",
        c.hot.recent
    );
    assert!(c.held_release_number(&b).is_none(), "nothing of the leg is still held");
    assert_eq!(status(&c, &b), Some(OrderStatus::Rejected), "{:?}", c.hot.recent);
}

/// **Suspect 2: a held leg is never judged apart from its group.** On a spot pair (a `Cash` symbol) holding 1, `a` and
/// `b` are an OCO pair of sells: ONE claim on the holding (`vike_execution::Engine::linked_exits`). `b` was held for its
/// release and released by a plain `OrderOn`, which names no group, so the spot rule counted `a`, live, as a second sell
/// and DENIED `b` at its release. Refused at accept, `b` is never judged apart from `a`, which rests alone.
#[test]
fn a_spot_oco_leg_with_a_release_is_never_judged_apart_from_its_live_sibling() {
    let at_spot = (Venue::Binance, "BTCUSDT");
    let mut c = spot_holding_one(at_spot);
    let b = submit(&mut c, oco_leg(at_spot, ("spot-b", "spot-a"), 120.0, at(5_000)));
    refused_at_accept(&mut c, &b);
    let a = submit(&mut c, oco_leg(at_spot, ("spot-a", "spot-b"), 110.0, None));
    venue_says(&mut c, &a, at_spot, None);
    assert_eq!(status(&c, &a), Some(OrderStatus::Accepted), "PREMISE: the sibling rests");

    c.drive_due_timers(5_000);
    // a gate's denial registers nothing: the ring's line is where it shows
    assert!(
        !c.hot.recent.iter().any(|l| l.contains("OrderDenied spot-b")),
        "judged apart from its live sibling, as a second sell of the one holding: {:?}",
        c.hot.recent
    );
    assert_eq!(sent(&c), [a.to_string()], "the sibling alone rests: {:?}", c.hot.recent);
    assert!(c.held_release_number(&b).is_none(), "nothing of the leg is still held");
    assert_eq!(status(&c, &b), Some(OrderStatus::Rejected), "{:?}", c.hot.recent);
}

/// **A lone leg with no release is ONE claim with its live sibling on a spot holding.** On a spot pair holding 1, `a`
/// and `b` are an OCO pair of sells submitted one by one, neither with a release: `a` rests, then `b` goes beside it, the
/// two one claim on the holding (`vike_execution::Engine::linked_exits`), as a list's legs are. Told no group, the spot
/// rule counted `a` as a second sell of the one holding and `b` was never sent.
#[test]
fn a_lone_spot_oco_leg_is_one_claim_with_its_live_sibling() {
    let at_spot = (Venue::Binance, "BTCUSDT");
    let mut c = spot_holding_one(at_spot);
    let a = submit(&mut c, oco_leg(at_spot, ("pair-a", "pair-b"), 110.0, None));
    venue_says(&mut c, &a, at_spot, None);
    assert_eq!(status(&c, &a), Some(OrderStatus::Accepted), "PREMISE: the sibling rests");
    let b = submit(&mut c, oco_leg(at_spot, ("pair-b", "pair-a"), 120.0, None));
    assert_eq!(sent(&c), [a.to_string(), b.to_string()], "both rest: {:?}", c.hot.recent);
}

/// Every order that reached `c`'s venue with the size it went at, in order.
fn sent_sizes(c: &Core) -> Vec<(String, f64)> {
    let sent = &c.hot.engine.client.submissions;
    let name =
        |r: &OrderRequest| vike_order_sessions::test_support::name(r.order_client_id).to_string();
    sent.iter().map(|r| (name(r), r.qty)).collect()
}

/// **Suspect 4: a held OUO leg is resized with its group.** `s` (SELL 2) and `t` (SELL 1) are OUO legs; `s` is held for
/// its release at 5 000 and `t` rests and fills 0.5 before that. Held outside the book, `s` was in neither the held map
/// nor a registry, so the fill's resize passed it by and it went at 5 000 at its whole 2, not the 1.5 the fill left it:
/// 0.5 more sold than the group holds, a reversal once both fill. Refused at accept, it is never sent at any size.
#[test]
fn an_ouo_leg_with_a_release_is_never_sent_at_a_size_its_siblings_fill_spent() {
    let at_x = (Venue::Deribit, SYM);
    let mut c = core_on(Venue::Deribit, None);
    let ouo = |(id, other): (&str, &str), qty: f64, price: f64, release| OrderRequest {
        qty,
        contingency_type: Some(vike_model::ContingencyType::Ouo),
        ..oco_leg(at_x, (id, other), price, release)
    };
    let s = submit(&mut c, ouo(("ouo-s", "ouo-t"), 2.0, 120.0, at(5_000)));
    refused_at_accept(&mut c, &s);
    let t = submit(&mut c, ouo(("ouo-t", "ouo-s"), 1.0, 110.0, None));
    venue_fills(&mut c, &t, at_x, Some((0.5, 110.0, false)));
    let part = Some(OrderStatus::PartiallyFilled);
    assert_eq!(status(&c, &t), part, "PREMISE: the sibling part-filled");

    c.drive_due_timers(5_000);
    assert_eq!(
        sent_sizes(&c),
        [(t.to_string(), 1.0)],
        "the part-filled leg alone ever reached the venue: {:?}",
        c.hot.recent
    );
    assert!(c.held_release_number(&s).is_none(), "nothing of the leg is still held");
    assert_eq!(status(&c, &s), Some(OrderStatus::Rejected), "{:?}", c.hot.recent);
}

/// **Suspect 5: a held exit ends with its list.** With `oco_cancel_sibling_on_dead_exit` ON, `e` (BUY 1, OTO) is the
/// entry of the exits `sl` and `tp` (an OCO pair); `tp` is held for its release at 5 000. `e` fills, `sl` goes and the
/// venue cancels it: the knob ends the list, cancelling `tp`. Held outside the book, `tp` was out of the knob's reach (it
/// cancelled nothing at the venue and dropped nothing held) and outlived its list, held still, to go at 5 000. Refused
/// at accept, nothing of it is held when the list ends, and it never reaches the venue.
#[test]
fn an_exit_with_a_release_never_outlives_the_list_its_dead_sibling_ends() {
    let config = CoreConfig { oco_cancel_sibling_on_dead_exit: true, ..CoreConfig::default() };
    let at_x = (Venue::Deribit, SYM);
    let mut c = core_of(
        engine_on(at_x.0, at_x.1, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    let exit = |(id, other): (&str, &str), price: f64, release| OrderRequest {
        parent_order_id: Some(key("list-e")),
        ..oco_leg(at_x, (id, other), price, release)
    };
    let entry = OrderRequest {
        side: 1,
        contingency_type: Some(vike_model::ContingencyType::Oto),
        linked_order_ids: vec![key("list-sl"), key("list-tp")],
        ..oco_leg(at_x, ("list-e", "list-sl"), 100.0, None)
    };
    let e = submit(&mut c, entry);
    let sl = submit(&mut c, exit(("list-sl", "list-tp"), 130.0, None));
    let tp = submit(&mut c, exit(("list-tp", "list-sl"), 120.0, at(5_000)));
    refused_at_accept(&mut c, &tp);
    venue_says(&mut c, &e, at_x, Some((1.0, 100.0)));
    let (went, filled) = ([e.to_string(), sl.to_string()], Some(OrderStatus::Filled));
    assert_eq!(status(&c, &e), filled, "PREMISE: the entry filled: {:?}", c.hot.recent);
    assert_eq!(sent(&c), went, "PREMISE: its fill sent the other exit: {:?}", c.hot.recent);
    venue_says(&mut c, &sl, at_x, None);
    c.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key(sl.as_str()),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    })));

    let held = c.held_release_number(&tp);
    assert!(
        held.is_none(),
        "the list ended: nothing of its exit is still held: {:?}",
        c.hot.recent
    );
    c.drive_due_timers(5_000);
    assert_eq!(sent(&c), went, "the exit never went: {:?}", c.hot.recent);
    assert_eq!(status(&c, &tp), Some(OrderStatus::Rejected), "{:?}", c.hot.recent);
}

/// **A release its VENUE holds is no core hold** (`release_held_by_venue`): on an ibkr engine told
/// `native_time_release`, an OCO pair whose one leg carries a time release goes at accept, the release on its wire, and
/// nothing is held; both legs are in the book, so the other leg's fill cancels it at the venue.
#[test]
fn a_linked_leg_whose_venue_holds_its_release_goes_at_accept_and_its_siblings_fill_cancels_it() {
    let at_ibkr = (Venue::Ibkr, SYM);
    let mut c = core_on(Venue::Ibkr, None);
    c.hot.engine.set_native_time_release(true);
    let b = submit(&mut c, oco_leg(at_ibkr, ("ib-b", "ib-a"), 120.0, at(5_000)));
    let a = submit(&mut c, oco_leg(at_ibkr, ("ib-a", "ib-b"), 110.0, None));
    assert_eq!(sent(&c), [b.to_string(), a.to_string()], "both at accept: {:?}", c.hot.recent);
    assert!(c.hot.engine.client.submissions[0].release.is_some(), "its release on the wire");
    assert!(c.held_release_number(&b).is_none(), "nothing held");
    venue_says(&mut c, &b, at_ibkr, None);
    venue_says(&mut c, &a, at_ibkr, Some((1.0, 110.0)));
    let cancels = &c.hot.engine.client.cancels;
    assert!(cancels.contains(&b.to_string()), "its sibling's fill cancels it: {:?}", c.hot.recent);
}

/// **A replay re-derives the refusal.** On a journaled core a leg with a release is refused at accept; the fenced offline
/// replay of that journal (`crate::replay::replay_offline`: the engine's hash, the resting books, the id counters) ends
/// where the live core ended, the refused leg's record with it: the refusal reads nothing a replay lacks.
#[test]
fn a_replay_rederives_the_refusal_of_a_leg_with_a_release() {
    let dir = crate::scratch::Scratch::reserved("held-release-list-leg-replay");
    let config = CoreConfig {
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        ..CoreConfig::default()
    };
    let at_x = (Venue::Deribit, SYM);
    let mut c = core_of(
        engine_on(at_x.0, at_x.1, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    c.write_snap(1); // the replay's base
    let leg = oco_leg(at_x, ("replay-b", "replay-a"), 120.0, at(FAR));
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(leg)))));
    refused_at_accept(&mut c, &"replay-b".into());
    let live = c.hot.engine.snapshot_state();
    c.write_snap(2);
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    drop(c);

    let out = crate::replay::replay_offline::<OrderSessions>(&dir)
        .unwrap_or_else(|e| panic!("the fence: {e}"));
    let hash = vike_order_sessions::test_support::in_table(|| {
        vike_execution::state_hash(std::slice::from_ref(&live))
    });
    assert_eq!(out.final_hash, hash, "the replay ends where the live core ended");
}
