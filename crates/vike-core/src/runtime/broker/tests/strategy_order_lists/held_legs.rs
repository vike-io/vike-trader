//! A held leg the book drops is told `Canceled`: a denied parent, an OCO sibling, a dead exit, a strategy's cancel.

use super::*;
use vike_model::events::CancelCause;

/// **A held leg the book drops is told `Canceled`** (decision 0305's defect 2): a ladder placed as one group
/// (`OrderBroker::place_group`, one id per leg) whose entry the gate denies (its per-order ceiling) drops its held
/// stop and targets, each minted and journaled, and the mount hears each end under its leg's id in words naming its
/// parent, where it used to hear nothing.
#[test]
fn a_held_leg_whose_parent_is_denied_is_told_canceled() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-held-leg-canceled");
    let ceiling = |c: &mut Core| c.hot.engine.gate.limits.max_notional_per_order = Some(150.0);
    let (c, heard, _) = run_after(&dir, Vec::new(), ceiling, |b| {
        let spec = vike_model::LadderSpec {
            venue: vike_model::Venue::Sim,
            symbol: Default::default(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            targets: targets(),
            account: None,
        };
        let legs = vike_model::build_ladder(&spec).expect("a ladder").legs;
        let labelled = legs.into_iter().map(|leg| (String::new(), leg)).collect();
        vike_model::OrderBroker::place_group(b, SymbolId::OWN, labelled);
    });
    let refused = denials(&heard);
    assert_eq!(refused.len(), 1, "the entry is denied by the gate: {heard:?}");
    assert_eq!(refused[0].0, Some(sid(1)), "under the entry's id");
    let canceled: Vec<(Option<OrderStrategyId>, &CancelCause)> = heard
        .iter()
        .filter_map(|e| match &e.kind {
            OrderEventKind::Canceled { cause, .. } => Some((e.order_strategy_id, cause)),
            _ => None,
        })
        .collect();
    let ids: Vec<_> = canceled.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        [Some(sid(2)), Some(sid(3)), Some(sid(4))],
        "the stop and both targets: {heard:?}"
    );
    assert!(canceled.iter().all(|(_, cause)| **cause == CancelCause::ParentEnded), "{canceled:?}");
    assert!(c.cold.held_orders.is_empty(), "nothing held any more");
}

/// A HELD leg `id` of the mount (never sent): a reduce-only sell of 1 its mount placed, filed under the mount's id 1
/// as a placing verb files it (an order no placing verb made is heard by no order event).
fn held_leg(c: &mut Core, id: &str) {
    let req = OrderRequest {
        order_client_id: key(id),
        venue: VENUE,
        symbol: SYM.into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(110.0),
        reduce_only: true,
        ..Default::default()
    };
    let n = c.numbered(id);
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(n, req));
    c.set_mount_of_name(&oid(id), 0);
    c.file_id_named(0, sid(1), id);
}

/// The `Canceled` causes the strategy heard.
fn canceled(heard: &[OrderEvent]) -> Vec<CancelCause> {
    heard
        .iter()
        .filter_map(|e| match &e.kind {
            OrderEventKind::Canceled { cause, .. } => Some(*cause),
            _ => None,
        })
        .collect()
}

/// **A held OCO sibling a fill resolves away is told `Canceled`** (decision 0305's defect 2,
/// `cancel_fill_sibling`): the live leg `L` fills, and its OCO sibling `S`, still held behind its own unfilled
/// parent, is dropped from the book, its mount hearing the end as an OCO's (`CancelCause::Oco`).
#[test]
fn a_held_oco_sibling_a_fill_resolves_away_is_told_canceled() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-held-sibling-fill");
    let fill_resolves = |c: &mut Core| {
        let (l, s, p) = (c.numbered("L"), c.numbered("S"), c.numbered("P"));
        c.cold
            .contingency
            .with(&mut c.rare, |b| b.insert(l, Some(ContingencyType::Oco), None, vec![s]));
        c.cold
            .contingency
            .with(&mut c.rare, |b| b.insert(s, Some(ContingencyType::Oco), Some(p), vec![l]));
        held_leg(c, "S");
        c.drive_contingency_on_fill(l, 1.0, 100.0, true, 0);
    };
    let (c, heard, _) = run_after(&dir, Vec::new(), fill_resolves, |_| {});
    assert_eq!(canceled(&heard), [CancelCause::Oco], "{heard:?}");
    assert!(c.cold.held_orders.is_empty() && !c.book_named(oid("S")), "off the book");
}

/// **A dead exit's held OCO sibling is told `Canceled`** (`CoreConfig::oco_cancel_sibling_on_dead_exit` on):
/// the released exit `X` ends unfilled, and its sibling `S`, still held, is dropped with it, its mount hearing
/// the end as an OCO's (`CancelCause::Oco`).
#[test]
fn a_dead_exits_held_sibling_is_told_canceled() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-dead-exit-sibling");
    let exit_dies = |c: &mut Core| {
        c.hot.config.oco_cancel_sibling_on_dead_exit = true;
        let (x, s, entry, other) =
            (c.numbered("X"), c.numbered("S"), c.numbered("E"), c.numbered("P"));
        c.cold
            .contingency
            .with(&mut c.rare, |b| b.insert(x, Some(ContingencyType::Oco), Some(entry), vec![s]));
        c.cold
            .contingency
            .with(&mut c.rare, |b| b.insert(s, Some(ContingencyType::Oco), Some(other), vec![x]));
        held_leg(c, "S");
        c.drive_contingency_on_terminal(x);
    };
    let (c, heard, _) = run_after(&dir, Vec::new(), exit_dies, |_| {});
    assert_eq!(canceled(&heard), [CancelCause::Oco], "{heard:?}");
    assert!(c.cold.held_orders.is_empty() && !c.book_named(oid("S")), "off the book");
}

/// **A held leg its own strategy cancels is told `Canceled`** (decision 0303: no order vanishes; the step-3
/// review's S5): a placed ladder's stop, held while its entry rests, cancelled by its id, was dropped with a ring
/// line alone; now its mount hears its end, under its id, and the id names no order any more.
#[test]
fn a_held_leg_the_strategy_cancels_is_told_canceled() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-held-leg-cancel");
    let (c, heard, _) = run(&dir, |b| {
        let legs =
            vike_model::build_ladder(&ladder(Venue::Sim, "", targets())).expect("a ladder").legs;
        let labels = ["entry", "stop", "t1", "t2"].map(str::to_string);
        // one id per leg, in leg order: the stop's is the second
        let ids =
            OrderBroker::place_group(b, SymbolId::OWN, labels.into_iter().zip(legs).collect());
        OrderBroker::cancel(b, ids[1]);
    });
    let canceled: Vec<Option<OrderStrategyId>> = heard
        .iter()
        .filter(|e| matches!(e.kind, OrderEventKind::Canceled { .. }))
        .map(|e| e.order_strategy_id)
        .collect();
    assert_eq!(canceled, [Some(sid(2))], "its end heard under its id: {heard:?}");
    assert!(c.id_named(0, sid(2)).is_none(), "the id names no order any more");
}

/// **An OPERATOR's held leg is told nobody**: a bracket from the control door on the mounted pair whose entry the
/// gate denies drops its two held exits, and no mount minted them, so no `Canceled` is queued for them and the
/// ring gains no "reached no strategy" line for either (the denied entry's own line stays, as before).
#[test]
fn an_operators_dropped_held_leg_is_told_nobody() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-operator-held-leg");
    let operator_bracket = |c: &mut Core| {
        c.hot.engine.gate.limits.max_notional_per_order = Some(50.0);
        let bracket = OrderBracket {
            venue: VENUE,
            symbol: SYM.into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        };
        c.apply_intent(OrderIntent::Bracket(Box::new(bracket)), 0);
    };
    let (c, heard, _) = run_after(&dir, Vec::new(), operator_bracket, |_| {});
    assert!(heard.is_empty(), "no mount minted the bracket: {heard:?}");
    assert!(c.cold.held_orders.is_empty(), "premise: the exits were dropped");
    use crate::runtime::NoteCoreOrderFlowId::{UnroutedEvent, UnroutedFill};
    let unrouted = [UnroutedEvent.word(), UnroutedFill.word()];
    let unheard = crate::runtime::test_support::said_notes(&c, &unrouted).len();
    assert!(unheard <= 1, "at most the denied entry's own line, none per exit: {:?}", c.hot.recent);
}
