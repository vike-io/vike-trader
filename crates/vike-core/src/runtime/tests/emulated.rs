//! The EMULATED orders' working kinds (`emulated.rs`, decision 0275) on the real `lower_submit`, the
//! boundary drive, the two order-outcome lanes and the restore: a pegged order and a visible size the venue
//! does not hold are armed (never sent), worked through one plain limit at a time, heard as ONE order by
//! their owner, refused whole over a ceiling, never modified, and re-adopted (never cancelled) after a
//! restart. White-box over a `RecordingClient` on a venue whose row has no pegged kind, no visible size and a
//! native limit modify. The simulator runs the same law: `crates/vike-simulator/tests/laws/emulated_orders.rs`.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::events::{FillEvent, OrderAccepted, OrderSubmitted, PositionSide, TradeId};
use vike_model::{OrderEvent, OrderEventKind, OrderPeg, OrderPegAnchor, OrderType};

use crate::runtime::test_support::{core_of, param, said_note};
use vike_model::SymbolId;

type Core = CoreThread<RecordingClient<OrderSessions>>;

const V: Venue = Venue::Bybit;
const SYM: &str = "BTCUSDT";
const NOW: i64 = 1_000;

fn core() -> Core {
    core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    )
}

fn pegged(qty: f64) -> OrderRequest {
    OrderRequest {
        venue: V,
        symbol: SYM.into(),
        side: 1,
        qty,
        order_type: OrderType::Pegged,
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 }),
        ..Default::default()
    }
}

fn shown(qty: f64, price: f64, display: f64) -> OrderRequest {
    OrderRequest {
        venue: V,
        symbol: SYM.into(),
        side: 1,
        qty,
        order_type: OrderType::Limit,
        price: Some(price),
        display_quantity: Some(display),
        ..Default::default()
    }
}

fn submit(c: &mut Core, req: OrderRequest) -> OrderClientId {
    c.apply_intent(OrderIntent::Submit(Box::new(req)), NOW).pop().expect("an order client id")
}

/// A fresh touch on the board, then one boundary pass.
fn touch(c: &mut Core, ts: i64, bid: f64, ask: f64) {
    c.hot.engine.price_board.set_quote(vike_model::InstrumentKey::new(V, SYM), bid, ask, ts);
    c.drive_emulated(ts);
}

/// The venue's `[OrderSubmitted, OrderAccepted]` for `order_client_id`, folded and delivered (the run loop's `handle`).
fn accept(c: &mut Core, order_client_id: &OrderClientId) {
    let _ = c.handle(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        timestamp: 0,
    })));
    let _ = c.handle(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue_order_id: Some(format!("v-{order_client_id}").into()),
        timestamp: 0,
    })));
}

/// A venue fill of `qty` at `px` for `order_client_id`, folded and delivered (and its `OrderFilled` when it is whole).
fn fill(c: &mut Core, order_client_id: &OrderClientId, tid: &str, qty: f64, px: f64, whole: bool) {
    let f = FillEvent {
        trade_id: TradeId::prefixed("t-", tid),
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: V,
        symbol: SYM.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(px),
        position_side: PositionSide::Both,
    };
    let _ = c.handle(Ingest::Event(Event::Fill(f.clone())));
    if whole {
        let _ = c.handle(Ingest::Event(Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: f,
            timestamp: 0,
        })));
    }
}

/// The errors the ring's `OrderRejected` twins carry, the delivered events drained in first as `handle` does: where a
/// refusal by the venue's row says why (its line names only the order).
fn rejections(c: &mut Core) -> Vec<vike_errors::ErrorCode> {
    c.drain_delivered();
    crate::runtime::test_support::twin_errors(c, vike_model::events::EventKind::OrderRejected)
        .into_iter()
        .flatten()
        .collect()
}

fn last_child(c: &Core) -> OrderClientId {
    vike_order_sessions::test_support::name(
        c.hot.engine.client.submissions.last().expect("a child went out").order_client_id,
    )
}

/// **One logic, the core's half of the equivalence** (the deleted executor suite's
/// `the_same_quotes_give_the_same_child_orders_on_the_engine_and_the_core`, its five touches): a pegged
/// BUY at the best bid is accepted and armed, never sent; the first fresh touch places ONE plain limit at the
/// bid, every move of the bid re-prices it in place (the price alone), an unchanged touch sends nothing, and a
/// cancel of the parent pulls the child and ends it once. The simulator's twin asserts the same children.
#[test]
fn the_same_quotes_give_the_same_child_orders_as_the_simulator() {
    let mut c = core();
    let parent = submit(&mut c, pegged(1.0));
    assert!(c.hot.engine.client.submissions.is_empty(), "the parent is never sent");
    assert!(
        !c.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(parent.as_str())),
        "and is in no registry"
    );
    let armed = said_note(&c, NoteCoreEmulatedId::ArmedChase.word());
    let armed: Vec<_> = armed.iter().map(|n| (param(n, "order"), param(n, "venue"))).collect();
    assert_eq!(armed, [(parent.to_string(), "bybit".to_string())], "{:?}", c.hot.recent);
    let views = c.emulated_views();
    assert_eq!(
        (views.len(), views[0].kind, views[0].id),
        (
            1,
            Some(vike_execution::OrderEmulationViewKind::Chase),
            vike_order_sessions::test_support::key(parent.as_str())
        )
    );

    touch(&mut c, 1, 100.0, 101.0);
    let child = last_child(&c);
    let sent = &c.hot.engine.client.submissions[0];
    assert_eq!(
        (sent.order_type.clone(), sent.side, sent.qty, sent.price, sent.peg, sent.display_quantity),
        (OrderType::Limit, 1, 1.0, Some(100.0), None, None),
        "a plain limit at the bid"
    );
    accept(&mut c, &child);
    for (ts, bid, ask) in
        [(2, 100.5, 101.0), (3, 101.0, 101.5), (4, 100.5, 101.5), (5, 100.5, 101.0)]
    {
        touch(&mut c, ts, bid, ask);
    }
    let reprices: Vec<_> =
        c.hot.engine.client.modifies.iter().map(|(id, q, p)| (oid(id), *q, *p)).collect();
    assert_eq!(
        reprices,
        vec![
            (child.clone(), None, Some(100.5)),
            (child.clone(), None, Some(101.0)),
            (child.clone(), None, Some(100.5)),
        ],
        "re-priced in place, never re-sized"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "one child only");

    c.apply_intent(
        OrderIntent::Cancel(vike_order_sessions::test_support::key(parent.as_str())),
        NOW,
    );
    assert_eq!(c.hot.engine.client.cancels, vec![child], "the cancel pulls the child");
    assert!(c.cold.emulated.working.is_empty(), "and ends the parent");
    let ended = c
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(parent.as_str()))
        .expect("the parent is listed once more, finished");
    assert_eq!(ended.status, vike_model::OrderStatus::Canceled);
}

/// **An iceberg** rests one slice of its visible size at its price; a slice's whole fill frees it and the
/// next market message rests the next one, the last slice what remains; the parent's progress is its
/// children's fills, and it ends FILLED once.
#[test]
fn an_iceberg_rests_one_slice_at_a_time_and_ends_filled() {
    let mut c = core();
    let parent = submit(&mut c, shown(2.5, 100.0, 1.0));
    assert!(c.hot.engine.client.submissions.is_empty());
    let sizes =
        |c: &Core| c.hot.engine.client.submissions.iter().map(|r| r.qty).collect::<Vec<_>>();
    touch(&mut c, 1, 99.0, 101.0);
    assert_eq!(sizes(&c), vec![1.0]);
    let first = last_child(&c);
    accept(&mut c, &first);
    fill(&mut c, &first, "a", 1.0, 100.0, true);
    touch(&mut c, 2, 99.0, 101.0);
    assert_eq!(sizes(&c), vec![1.0, 1.0], "the next slice after the last filled");
    let second = last_child(&c);
    accept(&mut c, &second);
    fill(&mut c, &second, "b", 1.0, 100.0, true);
    touch(&mut c, 3, 99.0, 101.0);
    assert_eq!(sizes(&c), vec![1.0, 1.0, 0.5], "the last slice is what remains");
    let third = last_child(&c);
    accept(&mut c, &third);
    fill(&mut c, &third, "c", 0.5, 100.0, true);
    touch(&mut c, 4, 99.0, 101.0);
    assert!(c.cold.emulated.working.is_empty(), "done");
    let ended = c
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(parent.as_str()))
        .expect("listed once more, finished");
    assert_eq!((ended.status, ended.filled_qty), (vike_model::OrderStatus::Filled, 2.5));
    assert!(c.hot.engine.client.submissions.iter().all(|r| r.price == Some(100.0)));
}

/// **A capped slice ends its iceberg with what it filled** (B9): the venue's part fill of a slice and its `Canceled` in
/// `CancelCause::VolumeCap`, folded in one pump (a paper book under the backtest's volume cap,
/// `vike_paper::ExecutionClientPaper::with_volume_limit`), reach the law as that fill and then that end, never as a
/// `Filled` of the slice: the law stops (its child was pulled outside it), no next slice goes out, and the parent ends
/// `Canceled` with the slice's part filled. Heard as a `Filled`, the slice would have freed the slot for the next one.
#[test]
fn a_capped_slice_ends_its_iceberg_with_what_it_filled() {
    let mut c = core();
    let parent = submit(&mut c, shown(2.5, 100.0, 1.0));
    touch(&mut c, 1, 99.0, 101.0);
    let slice = last_child(&c);
    accept(&mut c, &slice);
    let slice_key = vike_order_sessions::test_support::key(slice.as_str());
    let part = FillEvent {
        trade_id: TradeId::prefixed("t-", "capped"),
        order_client_id: slice_key,
        venue: V,
        symbol: SYM.into(),
        side: 1,
        last_qty: 0.5,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    };
    let capped = vike_model::events::OrderCanceled {
        order_client_id: slice_key,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::VolumeCap,
        filled_qty: Some(0.5),
    };
    // one pump: both folded, then dispatched
    c.hot.bus.publish(Event::Fill(part), &mut c.hot.engine);
    c.hot.bus.publish(Event::OrderCanceled(capped), &mut c.hot.engine);
    c.dispatch_applied_fills();
    touch(&mut c, 2, 99.0, 101.0);
    touch(&mut c, 3, 99.0, 101.0);
    let sizes: Vec<_> = c.hot.engine.client.submissions.iter().map(|r| r.qty).collect();
    assert_eq!(sizes, vec![1.0], "no next slice after the capped one");
    assert!(c.cold.emulated.working.is_empty(), "the law stopped");
    let ended = c
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(parent.as_str()))
        .expect("listed once more, finished");
    assert_eq!((ended.status, ended.filled_qty), (vike_model::OrderStatus::Canceled, 0.5));
}

/// **A slice filled 1 + 1 in one pump reaches its law as both fills, then ONE `Filled`** (B9-2): each fill used to read
/// the slice's status after the whole pump, `Filled`, so the first let the child go and the law heard `Filled` after
/// it, then the second fill outside its live child (no id, not counted toward the child) and a second `Filled`.
#[test]
fn a_slice_filled_in_two_fills_of_one_pump_ends_once_after_its_last() {
    let mut c = core();
    submit(&mut c, shown(2.5, 100.0, 1.0));
    touch(&mut c, 1, 99.0, 101.0);
    let slice = last_child(&c);
    accept(&mut c, &slice);
    let slice_key = vike_order_sessions::test_support::key(slice.as_str());
    let half = |trade: &str| FillEvent {
        trade_id: TradeId::prefixed("t-", trade),
        order_client_id: slice_key,
        venue: V,
        symbol: SYM.into(),
        side: 1,
        last_qty: 0.5,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    };
    let (first, last) = (half("a"), half("b"));
    let partly = vike_model::events::OrderPartiallyFilled {
        order_client_id: slice_key,
        fill: first.clone(),
        timestamp: 0,
    };
    let filled = vike_model::events::OrderFilled {
        order_client_id: slice_key,
        fill: last.clone(),
        timestamp: 0,
    };
    // one pump: both fills and their lifecycle steps folded, then dispatched
    c.hot.bus.publish(Event::Fill(first), &mut c.hot.engine);
    c.hot.bus.publish(Event::OrderPartiallyFilled(partly), &mut c.hot.engine);
    c.hot.bus.publish(Event::Fill(last), &mut c.hot.engine);
    c.hot.bus.publish(Event::OrderFilled(filled), &mut c.hot.engine);
    c.dispatch_applied_fills();
    let (_, p) = c.cold.emulated.working.iter().next().expect("the iceberg works");
    let heard: Vec<_> = p
        .heard
        .iter()
        .map(|r| match r {
            crate::emulator::OrderEmulationChildReport::Fill(f) => (None, f.order_strategy_id),
            crate::emulator::OrderEmulationChildReport::Event(e) => {
                (Some(e.kind), e.order_strategy_id)
            }
        })
        .skip_while(|(kind, _)| kind.is_some())
        .collect();
    let child = heard.first().and_then(|h| h.1);
    assert!(child.is_some(), "the law knows its slice by an id: {heard:?}");
    assert_eq!(
        heard,
        vec![(None, child), (None, child), (Some(OrderEventKind::Filled), child)],
        "both fills of the slice, then its one end"
    );
    assert!(p.child.is_none(), "the slice is let go at its end");
    assert_eq!((p.child_filled, p.filled), (1.0, 1.0), "both fills counted toward the slice");
}

/// **An emulated order's child is born at the pass that places it** (T2: `apply_emulated_step` stamps it), never at its
/// parent's birth, whose request it copies: an iceberg stamped at `NOW` rests each slice stamped at the core's clock of
/// the touch that places it, so a `day` slice counts its day from there.
#[test]
fn an_emulated_child_is_stamped_at_the_pass_that_places_it() {
    let mut c = core();
    submit(&mut c, OrderRequest { timestamp: NOW, ..shown(2.0, 100.0, 1.0) });
    // the step a pass places a child by is a command, dispatched at the core's clock
    c.hot.config.clock = Box::new(|| NOW + 5);
    touch(&mut c, NOW + 5, 99.0, 101.0);
    let first = last_child(&c);
    accept(&mut c, &first);
    fill(&mut c, &first, "a", 1.0, 100.0, true);
    c.hot.config.clock = Box::new(|| NOW + 9);
    touch(&mut c, NOW + 9, 99.0, 101.0);
    let stamps: Vec<i64> = c.hot.engine.client.submissions.iter().map(|r| r.timestamp).collect();
    assert_eq!(stamps, [NOW + 5, NOW + 9], "each slice at its pass");
}

/// **The ceiling judges the WHOLE parent**: an iceberg whose total is over the per-order notional cap is
/// refused at accept, though each slice would pass; nothing is armed or sent. The refusal is the gate's
/// `Denied`, as a plain order's (decision 0305: one refusal, one event kind), never a `Rejected`.
#[test]
fn a_parent_over_the_per_order_ceiling_is_refused_whole() {
    let mut c = core();
    c.hot.engine.collect_applied_fills = true;
    c.hot.engine.gate.limits.max_notional_per_order = Some(250.0);
    let parent = submit(&mut c, shown(10.0, 100.0, 1.0));
    assert!(c.cold.emulated.working.is_empty(), "not armed");
    assert!(c.hot.engine.client.submissions.is_empty());
    assert!(
        c.hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(parent.as_str()))
            .is_none(),
        "a denied order is never registered"
    );
    let kinds: Vec<&OrderEventKind> = c
        .hot
        .engine
        .order_events
        .iter()
        .filter(|e| e.order_client_id == vike_order_sessions::test_support::key(parent.as_str()))
        .map(|e| &e.event.kind)
        .collect();
    let whole = vike_risk::RefusalExecutionRiskId::EmulatedParent.word();
    let whole = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(whole.as_bytes()));
    assert!(
        matches!(kinds.as_slice(), [OrderEventKind::Denied { error, .. }] if error.written().id == whole),
        "its owner hears one Denied, the gate's refusal of the whole parent: {kinds:?}"
    );
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let denial = listed.last().and_then(|d| d.event.denial);
    assert_eq!(denial, Some(vike_model::RefusalOrderDenial::OverMaxNotional), "{listed:?}");
    // its ring line is the delivered `OrderDenied` (noted when the delivered events drain, as `handle` does), the
    // gate's refusal of the whole parent riding its twin
    c.drain_delivered();
    let parent_key = vike_order_sessions::test_support::key(parent.as_str());
    let twins: Vec<_> = c
        .cold
        .recent_notes
        .iter()
        .filter_map(|t| match &t.line {
            vike_execution::RecentLine::Order {
                kind: vike_model::events::EventKind::OrderDenied,
                order_client_id,
                error,
            } if *order_client_id == parent_key => {
                Some(error.as_deref().map(|kept| kept.code().id))
            }
            _ => None,
        })
        .collect();
    assert_eq!(twins, [Some(whole)], "{:?}", c.hot.recent);
}

/// **The open-position limit judges the WHOLE parent at accept** (RISK-10, spec row 4): an iceberg on a new symbol
/// while another symbol holds the account's only slot is refused at accept, never armed and nothing sent, under
/// `over-open-positions`; each slice of a parent that passes meets the gate again when it is sent.
#[test]
fn a_parent_on_a_new_symbol_past_the_open_positions_limit_is_refused_whole_at_accept() {
    let mut c = core();
    c.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    c.hot.engine.gate.limits.open_positions_max = Some(1);
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(V, "ETHUSDT"), PositionSide::Both),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    submit(&mut c, shown(10.0, 100.0, 1.0));
    assert!(c.cold.emulated.working.is_empty(), "not armed");
    assert!(c.hot.engine.client.submissions.is_empty(), "{:?}", c.hot.recent);
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let denial = listed.last().and_then(|d| d.event.denial);
    assert_eq!(denial, Some(vike_model::RefusalOrderDenial::OverOpenPositions), "{listed:?}");
}

/// **No modify**: a modify of an emulated order is refused as the simulator refuses it, and nothing reaches the
/// venue.
#[test]
fn an_emulated_order_is_never_modified() {
    let mut c = core();
    let parent = submit(&mut c, pegged(1.0));
    let modify = OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key(parent.as_str()),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    };
    c.apply_intent(modify, NOW);
    let why = vike_execution::emulated::modify_refusal(parent.as_str());
    let said: Vec<_> = said_note(&c, why.id().word())
        .iter()
        .map(|n| vike_execution::testing::said(Some(n), ""))
        .collect();
    assert_eq!(said, [why.to_string()], "{:?}", c.hot.recent);
    assert_eq!(
        c.cold
            .emulated
            .working
            .get(c.emulated_parent_named(&parent).expect("worked"))
            .expect("worked")
            .request
            .qty,
        1.0,
        "unchanged"
    );
}

/// **No emulation where none is honest**: a hidden order and an IOC peg keep the row's refusal; nothing is
/// armed.
#[test]
fn where_no_emulation_exists_the_rows_refusal_stands() {
    let mut c = core();
    submit(&mut c, OrderRequest { display_quantity: Some(0.0), ..shown(1.0, 100.0, 0.0) });
    submit(&mut c, OrderRequest { time_in_force: vike_model::TimeInForce::Ioc, ..pegged(1.0) });
    assert!(c.cold.emulated.working.is_empty());
    assert!(c.hot.engine.client.submissions.is_empty());
    assert_eq!(rejections(&mut c).len(), 2, "each in the row's refusal: {:?}", c.hot.recent);
}

/// **A restart never cancels**: a parent restored with a live child places nothing and cancels nothing,
/// however the touch moves, until the venue confirms the child (the reconcile pass's synthetic `Accepted`);
/// then it re-prices THAT child in place. Restored with no live child, the first hook gives the slot up
/// (no cancel reaches the venue) and the next one places.
#[test]
fn a_restored_parent_readopts_its_child_and_never_cancels_it() {
    let mut a = core();
    let parent = submit(&mut a, pegged(1.0));
    touch(&mut a, 1, 100.0, 101.0);
    let child = last_child(&a);
    accept(&mut a, &child);
    let snap = a.emulated_snap();
    assert_eq!(snap[0].child, Some(vike_order_sessions::test_support::key(child.as_str())));

    let mut b = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { emulated: snap, ..CoreConfig::default() },
    );
    let restored = said_note(&b, NoteCoreEmulatedId::Restored.word());
    assert_eq!(
        restored.iter().map(|n| param(n, "count")).collect::<Vec<_>>(),
        ["1"],
        "{:?}",
        b.hot.recent
    );
    // The child the restore pass re-registers (`reregister_orders`) as the venue reports it.
    let mut mo = vike_model::OrderRecord::new(
        a.hot.engine.registry[&vike_order_sessions::test_support::key(child.as_str())]
            .request
            .clone(),
    );
    mo.status = vike_model::OrderStatus::Accepted;
    b.hot.engine.registry.insert(vike_order_sessions::test_support::key(child.as_str()), mo);
    for (ts, bid) in [(2, 100.5), (3, 101.0)] {
        touch(&mut b, ts, bid, 102.0);
    }
    let client = &b.hot.engine.client;
    assert!(
        client.submissions.is_empty() && client.cancels.is_empty(),
        "no second child and no cancel before the venue confirms it (a restored live child may be \
         re-priced in place meanwhile, the law's own rule)"
    );
    assert!(client.modifies.iter().all(|(id, q, _)| *id == child && q.is_none()));
    let views = b.emulated_views();
    // Why it waits is typed (its catalog id and the child it names); a screen says it through the generated table.
    let says = views[0].waiting_says.as_deref().expect("why it waits").code();
    let unconfirmed = NoteCoreEmulatedWait::ChildUnconfirmed { child: child.clone() };
    assert_eq!(says.id, unconfirmed.error_code().id);
    let words = vike_execution::testing::said(Some(&says), "?");
    assert!(words.contains(child.as_str()), "{words}");

    b.queue_order_event_of_key(
        0,
        vike_model::InstrumentKey::new(V, SYM),
        vike_order_sessions::test_support::key(child.as_str()),
        OrderEventKind::Accepted,
    );
    b.dispatch_applied_fills();
    touch(&mut b, 4, 100.5, 102.0);
    let client = &b.hot.engine.client;
    assert!(client.submissions.is_empty() && client.cancels.is_empty(), "adopted, never doubled");
    assert_eq!(
        client.modifies.last(),
        Some(&(child.to_string(), None, Some(100.5))),
        "re-priced in place"
    );
    assert!(b.emulated_parent_named(&parent).is_some());

    // Restored between two children: the slot is given up at the first hook, and the next one places.
    let mut fresh = a.emulated_snap();
    fresh[0].child = None;
    fresh[0].children.clear();
    let mut d = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { emulated: fresh, ..CoreConfig::default() },
    );
    touch(&mut d, 2, 100.0, 101.0);
    assert!(d.hot.engine.client.submissions.is_empty() && d.hot.engine.client.cancels.is_empty());
    touch(&mut d, 3, 100.0, 101.0);
    assert_eq!(d.hot.engine.client.submissions.len(), 1, "the next hook places");
}

/// **A law whose saved state does not read ENDS its parent** instead of working it again from a state
/// it does not have: no new child goes out, its live child is pulled, and once that child is gone the
/// parent ends cancelled. Restored with no live child, it ends at its first hook, sending nothing.
#[test]
fn a_restored_parent_whose_law_state_does_not_read_ends_instead_of_starting_again() {
    let mut a = core();
    let parent = submit(&mut a, shown(3.0, 100.0, 1.0));
    touch(&mut a, 1, 99.0, 101.0);
    let child = last_child(&a);
    accept(&mut a, &child);
    let mut snap = a.emulated_snap();
    snap[0].law = serde_json::json!("not a state this build reads");
    let restored = |snap: Vec<vike_journal::JournalSnapshotOrderEmulation>| {
        core_of(
            engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            CoreConfig { emulated: snap, ..CoreConfig::default() },
        )
    };
    let ended = |c: &Core| {
        c.hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(parent.as_str()))
            .map(|o| o.status)
    };

    let mut b = restored(snap.clone());
    let mut mo = vike_model::OrderRecord::new(
        a.hot.engine.registry[&vike_order_sessions::test_support::key(child.as_str())]
            .request
            .clone(),
    );
    mo.status = vike_model::OrderStatus::Accepted;
    b.hot.engine.registry.insert(vike_order_sessions::test_support::key(child.as_str()), mo);
    touch(&mut b, 2, 99.0, 101.0);
    assert!(b.hot.engine.client.submissions.is_empty(), "no new child");
    assert_eq!(b.hot.engine.client.cancels, vec![child.clone()], "its live child is pulled");
    assert_eq!(ended(&b), None, "the parent waits for its child to be gone");
    b.queue_order_event_of_key(
        0,
        vike_model::InstrumentKey::new(V, SYM),
        vike_order_sessions::test_support::key(child.as_str()),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    b.dispatch_applied_fills();
    touch(&mut b, 3, 99.0, 101.0);
    assert!(b.hot.engine.client.submissions.is_empty() && b.cold.emulated.working.is_empty());
    assert_eq!(ended(&b), Some(vike_model::OrderStatus::Canceled));

    snap[0].child = None;
    snap[0].children.clear();
    let mut d = restored(snap);
    touch(&mut d, 2, 99.0, 101.0);
    assert!(d.hot.engine.client.submissions.is_empty() && d.hot.engine.client.cancels.is_empty());
    assert_eq!(ended(&d), Some(vike_model::OrderStatus::Canceled));
}

/// A mount's owner side: the strategy's pegged order is ONE order to it, `Accepted` once, every child fill under
/// ITS id (never a child's lifecycle, nor a child's id: the law's children take ids of their own space), and the
/// child is the mount's own order (its ledger).
struct Pegs {
    sent: bool,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Strategy<LiveBroker<'_>> for Pegs {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        if !std::mem::replace(&mut self.sent, true) {
            let peg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };
            let pegged = vike_model::OrderPlacement::Pegged { peg };
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "entry", 1, 1.0, pegged, false);
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, e: &OrderEvent) {
        let id = e.order_strategy_id.map(vike_model::OrderStrategyId::get);
        self.heard.lock().unwrap().push(format!("{id:?} {:?}", e.kind));
    }
    fn on_fill(&mut self, _broker: &mut LiveBroker, f: &Fill) {
        let id = f.order_strategy_id.map(vike_model::OrderStrategyId::get);
        self.heard.lock().unwrap().push(format!("fill {} {id:?}", f.size));
    }
}

#[test]
fn a_strategys_pegged_order_is_one_order_to_it_and_its_child_is_its_own() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("peg".to_string()),
        underlying_symbol: None,
        venue: V,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Pegs { sent: false, heard: Arc::clone(&heard) }).into(),
    };
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { strategy: Some(mount), ..CoreConfig::default() },
    );
    c.hot.engine.collect_applied_fills = true;
    c.drive_strategy_feed_status(V, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
    assert_eq!(c.cold.emulated.working.len(), 1, "armed for the mount");
    touch(&mut c, 1, 100.0, 101.0);
    let child = last_child(&c);
    assert_eq!(c.mount_of_name(&child), Some(0), "the child is the mount's own order");
    accept(&mut c, &child);
    fill(&mut c, &child, "a", 1.0, 100.0, true);
    touch(&mut c, 2, 100.0, 101.0);
    c.dispatch_applied_fills();
    let heard = heard.lock().unwrap().clone();
    assert_eq!(
        heard,
        vec![
            "Some(1) Accepted".to_string(),
            "fill 1 Some(1)".to_string(),
            "Some(1) Filled".to_string(),
        ],
        "one order, the mount's first (id 1): its acceptance, its fill under its id, its end"
    );
}

/// **A leg of an order list is never emulated** (`OrderIntent::preflight_form`'s `Group`, the owner's A5 (b) of
/// 2026-11-29): a pegged leg bybit does not hold refuses the WHOLE list in the row's words, nothing sent and nothing
/// worked, while a pegged order alone is worked (above).
#[test]
fn a_pegged_leg_of_an_order_list_refuses_the_whole_list() {
    let mut c = core();
    let leg = |order_type, price: Option<f64>, other| vike_model::OrderListLeg {
        side: 1,
        qty: 1.0,
        order_type,
        price,
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: None,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        order_client_id: None,
    };
    let list = vike_model::OrderList {
        venue: V,
        symbol: SYM.into(),
        legs: vec![leg(OrderType::Limit, Some(99.0), 1), leg(OrderType::Pegged, None, 0)],
        account: None,
    };
    c.apply_intent(OrderIntent::OrderList(Box::new(list)), NOW);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing sent: {:?}", c.hot.recent);
    assert!(c.cold.emulated.working.is_empty(), "nothing worked");
    let whole =
        [NoteCoreOrderId::ListLegRefusedWhole.word(), NoteCoreOrderId::ListVenueCannotHold.word()];
    let said = crate::runtime::test_support::said_notes(&c, &whole);
    assert_eq!(said.len(), 1, "refused whole, said: {:?}", c.hot.recent);
}

/// **A BATCH's leg is judged as its own submit** (`OrderIntent::preflight_form`'s `EachLeg`, the owner's A4 of
/// 2026-11-29): a visible-size leg bybit does not hold is EMULATED as the single submit emulates it, and the plain leg
/// beside it is placed. The batch's one call refused it in the row's words: it took no emulation step.
#[test]
fn a_batch_leg_the_venue_does_not_hold_is_emulated_as_a_submit_of_it_is() {
    let mut c = core();
    let plain = OrderRequest { display_quantity: None, ..shown(1.0, 99.0, 0.0) };
    c.apply_intent(OrderIntent::SubmitBatch(vec![shown(2.0, 100.0, 0.5), plain]), NOW);
    assert_eq!(
        c.cold.emulated.working.len(),
        1,
        "the visible-size leg is worked: {:?}",
        c.hot.recent
    );
    assert!(rejections(&mut c).is_empty(), "neither leg is refused: {:?}", c.hot.recent);
    let sent: Vec<_> = c.hot.engine.client.submissions.iter().map(|r| r.qty).collect();
    assert!(sent.contains(&1.0), "the plain leg is placed: {sent:?}");
    assert!(
        c.hot.engine.client.submissions.iter().all(|r| r.display_quantity.is_none()),
        "the visible size never reaches the venue: {:?}",
        c.hot.engine.client.submissions
    );
}

/// **The restart window (D5, decision 0246's amendment of 2026-12-20).** A pegged BUY restored with no live child on an
/// account that owes its first reconcile pass places NOTHING however the touch moves (its row saying why), because the
/// child would be judged on a book no pass has adopted the venue's orders into. After the pass its law runs as ever: the
/// first hook gives the slot up, the next one places.
#[test]
fn a_restored_emulated_parent_places_no_child_before_the_first_pass() {
    let mut a = core();
    submit(&mut a, pegged(1.0));
    touch(&mut a, 1, 100.0, 101.0);
    let mut snap = a.emulated_snap();
    snap[0].child = None;
    snap[0].children.clear();
    let mut d = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { emulated: snap, ..CoreConfig::default() },
    );
    let route_key = vike_execution::testing::account_key("bybit");
    d.note_trading_status_fact(vike_execution::TradingStatusFact::FirstBalancePending {
        route_key,
    });
    for ts in 2..5 {
        touch(&mut d, ts, 100.0, 101.0);
    }
    assert!(
        d.hot.engine.client.submissions.is_empty(),
        "no child before the pass: {:?}",
        d.hot.recent
    );
    let views = d.emulated_views();
    let held = vike_errors::KeptError::from(NoteCoreEmulatedWait::HeldForFirstPass.error_code());
    assert_eq!(views[0].waiting_says.as_deref(), Some(&held), "why it waits, by its catalog id");

    d.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "bybit",
        None,
        Vec::new(),
        Vec::new(),
    ));
    touch(&mut d, 5, 100.0, 101.0);
    touch(&mut d, 6, 100.0, 101.0);
    assert_eq!(
        d.hot.engine.client.submissions.len(),
        1,
        "after the pass the law places: {:?}",
        d.hot.recent
    );
}
