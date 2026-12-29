//! The mount LEVERAGE cap at the drain and at a held order's release (`leverage_refusal_on`, through
//! `vike_risk::judge_mount_leverage`, rule v3 and decision 0249's amendment of 2026-12-19): each verb judged on
//! the MOUNT's own book WITH the mount's resting orders (its callback's earlier verbs among them, so a callback's
//! verbs are summed in its drain's order), netted on the order's row, an order list judged whole (its held child
//! with its parent), a combo as one unit, a reduce-only order judged unless it covers the mount's own row, a modify
//! as its whole unit at its new terms, a held release when it releases, a held row nothing prices valued at its
//! entry, an order valued at the worse of its price and the mark, an order of unknown value refused, and the cap
//! judged LAST, after the drain's other refusals. What the resting orders add is `mount_leverage/resting.rs`'s.
//!
//! Every rig is "sim"/BTCUSDT at 100 with a sizing equity of 10 000: mount `first` is capped at 2 (it may hold
//! 20 000), its sibling `second` states no cap. The recording venue fills nothing, so what a mount sends rests.

use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use super::mount_budget::{budget_journal_dir, budget_mount, order_client_id_fill};
use super::*;
use vike_model::RefusalOrderDenial;
use vike_model::SymbolId;
use vike_model::{OrderBroker, OrderListLeg, OrderPlacement, OrderRelease, TimeInForce};

#[path = "mount_leverage/resting.rs"]
#[cfg(test)]
mod resting;

const SYM: &str = "BTCUSDT";

type Action = Box<dyn FnOnce(&mut LiveBroker) + Send>;

/// What a test hands a mount and reads back from it.
#[derive(Default, Clone)]
struct Handles {
    actions: Arc<Mutex<Vec<Action>>>,
    denied: Arc<Mutex<Vec<RefusalOrderDenial>>>,
    errors: Arc<Mutex<Vec<vike_errors::ErrorCode>>>,
    /// The id each refusal was heard under, in order.
    ids: Arc<Mutex<Vec<Option<u64>>>>,
}

impl Handles {
    fn queue(&self, action: impl FnOnce(&mut LiveBroker) + Send + 'static) {
        self.actions.lock().unwrap().push(Box::new(action));
    }

    fn denied(&self) -> Vec<RefusalOrderDenial> {
        self.denied.lock().unwrap().clone()
    }

    /// The ids the refusals were heard under, in order.
    fn denied_ids(&self) -> Vec<Option<u64>> {
        self.ids.lock().unwrap().clone()
    }

    /// The error of every refusal heard, in order.
    fn errors(&self) -> Vec<vike_errors::ErrorCode> {
        self.errors.lock().unwrap().clone()
    }

    /// How many refusals heard are the leverage cap's.
    fn cap_refusals(&self) -> usize {
        self.denied().iter().filter(|&&d| d == RefusalOrderDenial::OverMountLeverage).count()
    }
}

/// Runs every queued action on a quote tick, and keeps the denial's word and the error of every order the core
/// refused it (the strategy hears the denial and its error, never words: SPEC_NO_TEXT §2).
struct Script(Handles);

impl Strategy<LiveBroker<'_>> for Script {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        let actions: Vec<Action> = self.0.actions.lock().unwrap().drain(..).collect();
        for action in actions {
            action(broker);
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, error } = &event.kind {
            self.0.denied.lock().unwrap().push(*denial);
            self.0.errors.lock().unwrap().push(error.written());
            let id = event.order_strategy_id.map(vike_model::OrderStrategyId::get);
            self.0.ids.lock().unwrap().push(id);
        }
    }
}

fn capped(cap: f64) -> MountBudget {
    MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: Some(cap),
    }
}

/// The rig: `first` (capped at 2, declaring `legs`) and `second` on "sim"/BTCUSDT, marked at 100.
fn rig_with_legs(
    legs: Vec<MountLeg>,
) -> (CoreThread<RecordingClient<OrderSessions>>, [Handles; 2]) {
    rig_over(legs, CoreConfig::default())
}

/// [`rig_with_legs`] over `config`'s other fields (a journal, account rules).
fn rig_over(
    legs: Vec<MountLeg>,
    config: CoreConfig,
) -> (CoreThread<RecordingClient<OrderSessions>>, [Handles; 2]) {
    rig_on(RecordingClient::<OrderSessions>::default(), legs, config)
}

/// [`rig_over`] on a sim engine driving `client` (one that rests what a restart hands back, as a paper book does).
fn rig_on(
    client: RecordingClient<OrderSessions>,
    legs: Vec<MountLeg>,
    config: CoreConfig,
) -> (CoreThread<RecordingClient<OrderSessions>>, [Handles; 2]) {
    let handles = [Handles::default(), Handles::default()];
    let mount = |id: &str, h: &Handles| Mount {
        controller_id: Some(id.to_string()),
        strategy: Box::new(Script(h.clone())).into(),
        ..budget_mount(SYM)
    };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount { symbols: legs, ..mount("first", &handles[0]) }),
        extra_mounts: vec![mount("second", &handles[1])],
        mount_budgets: [(vike_model::MountId::new("first"), capped(2.0))].into_iter().collect(),
        ..config
    };
    let engine = crate::runtime::test_support::sim_engine_with(client);
    let mut core = crate::runtime::test_support::core_of(engine, Vec::new(), config);
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.hot.engine.collect_applied_fills = true;
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, SYM),
        100.0,
        0,
    );
    (core, handles)
}

fn rig() -> (CoreThread<RecordingClient<OrderSessions>>, [Handles; 2]) {
    rig_with_legs(Vec::new())
}

/// A fill of `side` · `qty` at 100 of an order mount `m` owns (`id`): into the account and the mount's ledger.
fn book(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    m: usize,
    id: &str,
    side: i32,
    qty: f64,
) {
    core.set_mount_of_name(&oid(id), m);
    let fill = order_client_id_fill(id, SYM, side, qty, 100.0);
    core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    core.dispatch_applied_fills();
}

/// One quote tick: every mount runs what it was queued.
fn tick(core: &mut CoreThread<RecordingClient<OrderSessions>>, now: i64) {
    core.drive_strategy_tick_named("sim", SYM, 100.0, 100.0, now, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    core.dispatch_applied_fills();
}

/// Whether an order of `side` · `qty` reached the venue.
fn sent(core: &CoreThread<RecordingClient<OrderSessions>>, side: i32, qty: f64) -> bool {
    core.hot.engine.client.submissions.iter().any(|r| r.side == side && r.qty == qty)
}

/// A place of `order` through the seam on `symbol` by its id (`""` the mount's own): its refusal is heard under the id
/// the place returned (decision 0313). A symbol the mount does not trade gets its own id outside the universe
/// (`OrderBroker::symbol`), which the drain refuses as undeclared.
fn placed(
    symbol: &'static str,
    side: i32,
    qty: f64,
    order: OrderPlacement,
    reduce_only: bool,
) -> impl FnOnce(&mut LiveBroker) + Send + 'static {
    move |b: &mut LiveBroker| {
        let id = b.symbol(symbol).expect("a mount's broker has a universe");
        b.place(id, "", side, qty, order, reduce_only);
    }
}

fn market(side: i32, qty: f64) -> impl FnOnce(&mut LiveBroker) + Send + 'static {
    placed("", side, qty, OrderPlacement::Market, false)
}

/// The id the mount's `n`-th placed order took (decision 0313: the n-th order a strategy places is id n).
fn id(n: u64) -> vike_model::OrderStrategyId {
    vike_model::OrderStrategyId::new(n).expect("an id is above zero")
}

/// How many refusals the core recorded (`CoreCold::denied_orders`) are the leverage cap's: what an inherent verb's
/// order's refusal is read by, as its strategy hears none (it has no id).
fn core_refusals(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    let listed = core.cold.denied_orders.as_deref().unwrap_or_default();
    listed.iter().filter(|d| d.event.denial == Some(RefusalOrderDenial::OverMountLeverage)).count()
}

/// A REVERSAL is netted on the mount's row: long 100, a sell of 200 holds 100 short after it (10 000), so a
/// cap-2 mount reverses; one of 400 (300 short, 30 000) is refused. Before the netting the sell of 200 was
/// judged 10 000 + 20 000 and refused, so an always-in-market strategy could never reverse.
#[test]
fn a_reversal_is_netted_on_the_mounts_own_row() {
    let (mut core, [first, _]) = rig();
    book(&mut core, 0, "f1", 1, 100.0);
    first.queue(market(-1, 200.0));
    first.queue(market(-1, 400.0));
    tick(&mut core, 1);
    assert!(sent(&core, -1, 200.0), "the reversal went out: {:?}", first.denied());
    assert!(!sent(&core, -1, 400.0), "300 short is past the cap");
    let denied = first.denied();
    assert!(denied == [RefusalOrderDenial::OverMountLeverage], "{denied:?}");
}

/// The MOUNT's own book decides what opens, never the account's: `first` long 150 closes it while its sibling's
/// short 300 leaves the account short 150 (before, the close read as an add to that short and was refused).
#[test]
fn a_mount_closes_its_own_position_whatever_its_sibling_holds() {
    let (mut core, [first, _]) = rig();
    book(&mut core, 0, "f1", 1, 150.0);
    book(&mut core, 1, "s1", -1, 300.0);
    first.queue(market(-1, 150.0));
    tick(&mut core, 1);
    assert!(sent(&core, -1, 150.0), "its own close went out: {:?}", first.denied());
    assert!(first.denied().is_empty(), "{:?}", first.denied());
}

/// ...and a flat mount cannot "reduce" a sibling's long past its own cap: its sell of 250 opens 25 000 on its
/// book (before, the account's long 300 covered it and it was never judged).
#[test]
fn a_mount_cannot_reduce_its_siblings_position_past_its_cap() {
    let (mut core, [first, second]) = rig();
    book(&mut core, 1, "s1", 1, 300.0);
    first.queue(market(-1, 250.0));
    tick(&mut core, 1);
    assert!(!sent(&core, -1, 250.0), "the sell stayed home");
    assert!(first.cap_refusals() > 0, "{:?}", first.denied());
    // the uncapped sibling sells its own
    second.queue(market(-1, 250.0));
    tick(&mut core, 2);
    assert!(sent(&core, -1, 250.0), "{:?}", second.denied());
}

/// A leg of `side` · `qty`, a limit at `price` or a stop at `trigger`, held for leg `parent`'s fill when given.
fn leg(side: i32, qty: f64, order: OrderPlacement, parent: Option<usize>) -> OrderListLeg {
    let (order_type, price, trigger_price, trail) = order.request_terms();
    OrderListLeg {
        side,
        qty,
        order_type,
        price,
        trigger_price,
        trail,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// An ORDER LIST's held OTO child is judged at the drain WITH its parent, as the simulator's `judge_group`
/// judges it, since the core releases it later with no judge: a market buy of 1 arming a breakout buy of 1 000
/// at 101 is 1 001 on a flat book, refused whole, each leg hearing it under its id (before, the child was
/// skipped and the mount reached 10x). A ladder whose entry fits goes out (its exits reach no further).
#[test]
fn an_order_lists_child_is_judged_with_its_parent_at_the_drain() {
    let (mut core, [first, _]) = rig();
    let entry = leg(1, 1.0, OrderPlacement::Market, None);
    let child = leg(1, 1_000.0, OrderPlacement::Stop { trigger: 101.0 }, Some(0));
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, vec![("e".into(), entry), ("c".into(), child)]);
    });
    tick(&mut core, 1);
    assert_eq!(first.cap_refusals(), 2, "each leg hears it: {:?}", first.denied());
    assert!(core.hot.engine.client.submissions.is_empty(), "nothing went out");
    let ladder = vec![
        ("in".into(), leg(1, 150.0, OrderPlacement::Limit { price: 100.0 }, None)),
        ("sl".into(), leg(-1, 150.0, OrderPlacement::Stop { trigger: 90.0 }, Some(0))),
        ("tp".into(), leg(-1, 150.0, OrderPlacement::Limit { price: 110.0 }, Some(0))),
    ];
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, ladder);
    });
    tick(&mut core, 2);
    assert_eq!(first.cap_refusals(), 2, "the ladder passes: {:?}", first.denied());
}

/// A CALLBACK's orders are SUMMED in its drain's order (decision 0249's amendment of 2026-12-19; before, each was
/// judged alone and both went): of a market buy of 150 and a limit buy of 100 in one callback, whichever is placed
/// first goes and the second is refused, their sum (25 000) past the cap; the first rests when the second is judged.
#[test]
fn a_callbacks_orders_are_summed_in_drain_order() {
    for market_first in [true, false] {
        let (mut core, [first, _]) = rig();
        let limit = |b: &mut LiveBroker| {
            b.place(SymbolId::OWN, "l", 1, 100.0, OrderPlacement::Limit { price: 99.0 }, false);
        };
        if market_first {
            first.queue(market(1, 150.0));
            first.queue(limit);
        } else {
            first.queue(limit);
            first.queue(market(1, 150.0));
        }
        tick(&mut core, 1);
        let (market_went, limit_went) = (sent(&core, 1, 150.0), sent(&core, 1, 100.0));
        assert_eq!(
            (market_went, limit_went),
            (market_first, !market_first),
            "{:?}",
            first.denied()
        );
        assert_eq!(first.cap_refusals(), 1, "{market_first}");
        assert_eq!(first.denied_ids(), [Some(2)], "the second placed, under its id");
    }
}

/// A MODIFY is judged on its WHOLE new rest beside what the mount holds (decision 0249's amendment of 2026-12-19;
/// before, on its growth over what was left, so 180 went though the mount could then reach 240): a buy of 100 at
/// 100, 60 of it filled, modified to rest 180 reaches 60 + 180 (24 000) and is refused with its terms kept; to 140
/// it reaches 20 000, at the cap, and goes. A decrease passes.
#[test]
fn a_modify_is_judged_on_its_whole_new_rest() {
    let (mut core, [first, _]) = rig();
    // the mount's first order: id 1
    first.queue(|b| {
        b.place(SymbolId::OWN, "q", 1, 100.0, OrderPlacement::Limit { price: 100.0 }, false);
    });
    tick(&mut core, 1);
    let occ = core.hot.engine.client.submissions.last().expect("the buy went out").order_client_id;
    // the venue accepts it and 60 of it fills, as a bridge emits a partial fill (`[Fill, wrap]`): the ledger
    // and its `filled_qty`
    let fill = order_client_id_fill(
        vike_order_sessions::test_support::name(occ).as_str(),
        SYM,
        1,
        60.0,
        100.0,
    );
    let events = [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: occ,
            timestamp: 1,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: occ,
            venue_order_id: Some(
                format!("v-{}", vike_order_sessions::test_support::name(occ)).into(),
            ),
            timestamp: 1,
        }),
        Event::Fill(fill.clone()),
        Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
            order_client_id: occ,
            fill,
            timestamp: 1,
        }),
    ];
    for event in events {
        core.dispatch(Ingest::Event(event));
    }
    core.dispatch_applied_fills();
    assert_eq!(core.hot.engine.registry.get(&occ).map(|o| o.filled_qty), Some(60.0));
    assert_eq!(core.hot.mount_attribution[0].size, 60.0);
    first.queue(|b| OrderBroker::modify(b, id(1), Some(180.0), None, None));
    tick(&mut core, 2);
    assert_eq!(modifies_refused(&core), 1, "{:?}", core.hot.recent);
    assert!(!grew(&core, 180.0), "nothing went out");
    first.queue(|b| OrderBroker::modify(b, id(1), Some(140.0), None, None));
    tick(&mut core, 3);
    assert!(grew(&core, 140.0), "at the cap it goes: {:?}", core.hot.recent);
    first.queue(|b| OrderBroker::modify(b, id(1), Some(20.0), None, None));
    tick(&mut core, 4);
    assert_eq!(modifies_refused(&core), 1, "a decrease too: {:?}", core.hot.recent);
}

/// Whether a modify to `q` (or, on a venue that replaces the order, a new order of `q`) went out.
fn grew(core: &CoreThread<RecordingClient<OrderSessions>>, q: f64) -> bool {
    core.hot.engine.client.modifies.iter().any(|m| m.1 == Some(q)) || sent(core, 1, q)
}

/// How many modifies the cap refused: the note each leaves, the order's terms kept, whose refusal is the cap's (its
/// words start with the cap's word).
fn modifies_refused(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    let refused = crate::runtime::test_support::said_notes(
        core,
        &[NoteCoreStrategyDriveId::ModifyRefused.word()],
    );
    let by_the_cap = |note: &&vike_errors::ErrorCode| match note.params().last() {
        Some(vike_errors::ParamValue::Error(refusal)) => {
            vike_execution::testing::said(refusal.get().as_ref(), "")
                .starts_with(vike_model::RefusalOrderDenialId::OverMountLeverage.template())
        }
        _ => false,
    };
    refused.iter().filter(by_the_cap).count()
}

/// A TIMED order is judged at its RELEASE, against the mount's book then, as the simulator's `release_held`
/// judges it: a buy of 150 held for 5 000 goes out on a flat book, and is refused (ended by a journaled cancel,
/// the ring naming the cap) once the mount bought 100 meanwhile, 25 000. Before, it was judged at accept
/// (15 000) and released whatever the mount held by then.
#[test]
fn an_order_held_for_its_release_is_judged_at_the_release() {
    for bought in [false, true] {
        let (mut core, [first, _]) = rig();
        let release = OrderRelease { at: 5_000, price: None };
        first.queue(move |b| b.submit_market_at(SymbolId::OWN, 1, 150.0, release));
        tick(&mut core, 1);
        assert_eq!(core.cold.held_releases.len(), 1, "{bought}: held, never judged at accept");
        if bought {
            book(&mut core, 0, "f1", 1, 100.0);
        }
        core.drive_due_timers(5_000);
        core.dispatch_applied_fills();
        assert!(core.cold.held_releases.is_empty(), "{bought}: the hold ends either way");
        assert_eq!(sent(&core, 1, 150.0), !bought, "{bought}: {:?}", core.hot.recent);
        let refused = not_released_over_leverage(&core);
        assert_eq!(refused, bought, "{bought}: {:?}", core.hot.recent);
    }
}

/// Whether the ring says a held order was NOT RELEASED for its mount's leverage cap, either refusal of it.
fn not_released_over_leverage(core: &CoreThread<RecordingClient<OrderSessions>>) -> bool {
    use crate::runtime::test_support::{error_at, said_note, word_id};
    use vike_risk::RefusalExecutionRiskId;
    let caps = [
        word_id(RefusalExecutionRiskId::MountLeverageOver.word()),
        word_id(RefusalExecutionRiskId::MountLeverageUnpriced.word()),
    ];
    said_note(core, crate::runtime::NoteCoreHeldReleaseId::NotReleasedLeverage.word())
        .iter()
        .any(|note| error_at(note, 1).is_some_and(|refusal| caps.contains(&refusal.id)))
}

/// A REDUCE-ONLY order passes unjudged only as a covered reduce of the mount's OWN row, judged on its STATED
/// size (review #8): a flat `first`'s reduce-only sell of 250 against its sibling's long 150 would fill up to
/// the ACCOUNT's position (the venue caps it there) and book short on `first`; judged as stated (25 000), it is
/// refused, as the simulator now judges it before its reduce-only clamp (the clamped 150 was 15 000 there).
#[test]
fn a_flat_mounts_reduce_only_sell_against_its_siblings_long_is_judged() {
    let (mut core, [first, _]) = rig();
    book(&mut core, 1, "s1", 1, 150.0);
    first.queue(placed("", -1, 250.0, OrderPlacement::Market, true));
    tick(&mut core, 1);
    assert!(!sent(&core, -1, 250.0), "it stayed home");
    assert!(first.cap_refusals() > 0, "{:?}", first.denied());
}

/// ...so a protective exit sent SEPARATELY is still refused near the cap: a reduce-only take profit of 150 at 140
/// sent beside its entry of 150 is judged with the entry resting (decision 0249's amendment of 2026-12-19), and on
/// the flat row it may fill first, opening 21 000 short, refused; the same exits sent as a BRACKET are covered by
/// its entry and go out (near the cap, send a bracket or a list).
#[test]
fn a_separate_protective_stop_is_still_refused_near_the_cap() {
    let (mut core, [first, _]) = rig();
    first.queue(market(1, 150.0));
    first.queue(placed("", -1, 150.0, OrderPlacement::Limit { price: 140.0 }, true));
    tick(&mut core, 1);
    assert!(sent(&core, 1, 150.0) && !sent(&core, -1, 150.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 1, "{:?}", first.denied());
    let (mut core, [first, _]) = rig();
    first.queue(|b| b.submit_bracket(1, 150.0, None, 90.0, 140.0));
    tick(&mut core, 1);
    assert_eq!(first.cap_refusals(), 0, "{:?}", first.denied());
}

/// An order whose value cannot be known is REFUSED, fail closed (review #5), and a declared leg never traded is
/// judged on a row at its own resolver mark (review #7): ETHUSDT, declared, never quoted, never traded, takes
/// no market buy (nothing values it) and takes a limit buy, valued at its own price.
#[test]
fn a_market_order_on_a_never_quoted_leg_is_refused() {
    let (mut core, [first, _]) = rig_with_legs(vec![MountLeg::same_venue("ETHUSDT")]);
    first.queue(placed("ETHUSDT", 1, 1.0, OrderPlacement::Market, false));
    first.queue(placed("ETHUSDT", 1, 2.0, OrderPlacement::Limit { price: 50.0 }, false));
    tick(&mut core, 1);
    assert!(!sent(&core, 1, 1.0), "the market buy stayed home");
    assert_eq!(first.cap_refusals(), 1, "the limit passes the cap: {:?}", first.denied());
    let unpriced = vike_risk::RefusalExecutionRisk::MountLeverageUnpriced.code();
    assert!(first.errors().contains(&unpriced), "{:?}", first.errors());
}

/// The cap is judged LAST, after the drain's other refusals, as the simulator judges it (review #9): a buy
/// of 1 000 (100 000, far past the cap) at a limit no finite number names hears the terms rule, never the cap.
#[test]
fn the_cap_is_judged_after_the_drains_other_refusals() {
    let (mut core, [first, _]) = rig();
    let infinite = OrderPlacement::Limit { price: f64::INFINITY };
    first.queue(placed("", 1, 1_000.0, infinite, false));
    tick(&mut core, 1);
    let denied = first.denied();
    assert_eq!(denied, [RefusalOrderDenial::BrokenTerms]);
    let not_finite = vike_model::RefusalOrderTerms::PriceNotFinite { price: f64::INFINITY };
    assert_eq!(first.errors(), [not_finite.error_code()]);
}

/// A held row its resolver cannot price (ETHUSDT, no mark: a leg a settlement left in the ledger) is valued at
/// its own average entry price, never refused for it (before, every opening order was refused for ever): 5 at
/// 50 counts 250 and a buy goes out; 150 at 100 counts 15 000 and a buy of 60 more (6 000) is refused.
#[test]
fn an_unpriced_held_row_is_valued_at_its_entry() {
    for (held, average, qty, goes) in [(5.0, 50.0, 1.0, true), (150.0, 100.0, 60.0, false)] {
        let (mut core, [first, _]) = rig_with_legs(vec![MountLeg::same_venue("ETHUSDT")]);
        let key = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT");
        let eth = core.hot.mount_attribution[0].leg_mut(key, None);
        (eth.size, eth.average_price) = (held, average);
        first.queue(market(1, qty));
        tick(&mut core, 1);
        assert_eq!(sent(&core, 1, qty), goes, "{held}: {:?}", first.denied());
        assert_eq!(first.cap_refusals() > 0, !goes, "{held}");
    }
}

/// An OPENING order is valued at the WORSE of its own price and the mark (review round 4 #1): a sell limit of
/// 300 at 1 fills near the mark (30 000, refused; it counted 300 before); a resting buy of 150 at 50 (15 000
/// at the mark) re-priced to 140, through the market, is judged on all it rests at the new price (21 000,
/// refused; a price-only modify passed before).
#[test]
fn an_order_priced_through_the_market_counts_at_the_market() {
    let (mut core, [first, _]) = rig();
    // the refused sell takes id 1 (a refused place spends its id), the buy id 2
    first.queue(placed("", -1, 300.0, OrderPlacement::Limit { price: 1.0 }, false));
    first.queue(placed("", 1, 150.0, OrderPlacement::Limit { price: 50.0 }, false));
    tick(&mut core, 1);
    assert!(!sent(&core, -1, 300.0) && sent(&core, 1, 150.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 1, "{:?}", first.denied());
    first.queue(|b| OrderBroker::modify(b, id(2), None, Some(140.0), None));
    tick(&mut core, 2);
    assert_eq!(modifies_refused(&core), 1, "{:?}", core.hot.recent);
}

/// A modify that grows a HELD OTO child is judged with the parent that arms it, as its list was (review round
/// 4 #2): a buy of 1 at 50 arming a buy of 100 at 101 passes (101 at 101, 10 201); growing the held child to 300
/// adds 200 to the parent's 1 (20 301), refused with the child's terms kept. Before, the drain found no live
/// order and the held child's stored request took the new size unjudged.
#[test]
fn a_modify_of_a_held_child_is_judged_with_its_parent() {
    let (mut core, [first, _]) = rig();
    let parent = leg(1, 1.0, OrderPlacement::Limit { price: 50.0 }, None);
    let child = leg(1, 100.0, OrderPlacement::Limit { price: 101.0 }, Some(0));
    // the parent is id 1, the child id 2 (a group's legs in a row)
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, vec![("p".into(), parent), ("c".into(), child)]);
    });
    tick(&mut core, 1);
    assert_eq!(first.cap_refusals(), 0, "{:?}", first.denied());
    assert_eq!(core.cold.held_orders.len(), 1, "the child waits for its parent");
    first.queue(|b| OrderBroker::modify(b, id(2), Some(300.0), None, None));
    tick(&mut core, 2);
    assert_eq!(modifies_refused(&core), 1, "{:?}", core.hot.recent);
    assert!(core.cold.held_orders.iter().all(|(_, r)| r.qty == 100.0), "its terms kept");
}

/// A size-only grow of a HELD child on the OPPOSITE side of its parent is judged on its WHOLE new size after
/// the parent, exactly as its list was (review round 5 #1): a buy of 100 at 99 arming a sell of 100 at 110,
/// grown to 350, reaches 250 short at 110 (27 500), refused, where its growth alone (16 500) passed; a
/// size-only decrease passes.
#[test]
fn a_grow_of_a_held_child_on_the_far_side_is_judged_on_its_whole_size() {
    let (mut core, [first, _]) = rig();
    let parent = leg(1, 100.0, OrderPlacement::Limit { price: 99.0 }, None);
    let child = leg(-1, 100.0, OrderPlacement::Limit { price: 110.0 }, Some(0));
    // the parent is id 1, the child id 2
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, vec![("p".into(), parent), ("c".into(), child)]);
    });
    tick(&mut core, 1);
    assert_eq!((first.cap_refusals(), core.cold.held_orders.len()), (0, 1), "{:?}", first.denied());
    first.queue(|b| OrderBroker::modify(b, id(2), Some(350.0), None, None));
    tick(&mut core, 2);
    first.queue(|b| OrderBroker::modify(b, id(2), Some(50.0), None, None));
    tick(&mut core, 3);
    assert_eq!(modifies_refused(&core), 1, "the grow alone: {:?}", core.hot.recent);
}

/// A PRICE-ONLY modify of a held exit its own list covers passes (review round 5 #2): a market buy of 190 with
/// its reduce-only stop and target held under it, the mount long 20 since, re-prices its stop; the entry puts
/// 210 on and the stop takes 190 off, so it adds nothing (judged as if the entry filled it read 21 000).
#[test]
fn a_repriced_held_exit_its_list_covers_passes() {
    let (mut core, [first, _]) = rig();
    let exit = |order: OrderPlacement, other: usize| OrderListLeg {
        reduce_only: true,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        ..leg(-1, 190.0, order, Some(0))
    };
    let legs = vec![
        ("in".into(), leg(1, 190.0, OrderPlacement::Market, None)),
        ("sl".into(), exit(OrderPlacement::Stop { trigger: 90.0 }, 2)),
        ("tp".into(), exit(OrderPlacement::Limit { price: 110.0 }, 1)),
    ];
    // the entry is id 1, its stop id 2, its target id 3
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, legs);
    });
    tick(&mut core, 1);
    assert_eq!((first.cap_refusals(), core.cold.held_orders.len()), (0, 2), "{:?}", first.denied());
    book(&mut core, 0, "f1", 1, 20.0);
    first.queue(|b| OrderBroker::modify(b, id(2), None, Some(85.0), None));
    tick(&mut core, 2);
    assert_eq!(modifies_refused(&core), 0, "{:?}", core.hot.recent);
}

/// A COMBO is judged as ONE unit, all its legs or none (review round 4 #3): a roll of `first`'s long 150 of
/// BTCUSDT into 150 of ETHUSDT holds 15 000 either way and goes (judged leg by leg, the ETH leg counted 30 000
/// beside the long and was refused), while a combo buying 110 of each on a flat book reaches 22 000, refused
/// (each leg alone was 11 000).
#[test]
fn a_combo_is_judged_as_one_unit() {
    for (held, ratios, qty, refused) in [(150.0, [-1, 1], 150.0, 0), (0.0, [1, 1], 110.0, 1)] {
        let (mut core, [first, _]) = rig_with_legs(vec![MountLeg::same_venue("ETHUSDT")]);
        core.hot.engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
            100.0,
            0,
        );
        if held > 0.0 {
            book(&mut core, 0, "f1", 1, held);
        }
        first.queue(move |b| {
            let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                symbol: symbol.into(),
                ratio,
                limit: None,
            };
            b.submit_combo(1, qty, vec![leg(SYM, ratios[0]), leg("ETHUSDT", ratios[1])], None);
        });
        tick(&mut core, 1);
        // a combo is an inherent verb's order (no id): its refusal is read off the core's record, not heard
        let recorded = core_refusals(&core);
        assert_eq!(recorded, refused, "{held}: {:?}", core.cold.denied_orders);
    }
}

/// A bracket's exits net its row in QUANTITY (review round 4 #4): flat, a market buy of 190 with a stop at 90
/// and a take-profit at 300 is its entry (19 000) and goes; netting in notional counted the far target as
/// 57 000 of profit against the entry and refused it.
#[test]
fn a_brackets_far_take_profit_is_no_exposure() {
    let (mut core, [first, _]) = rig();
    first.queue(|b| b.submit_bracket(1, 190.0, None, 90.0, 300.0));
    tick(&mut core, 1);
    assert_eq!(first.cap_refusals(), 0, "{:?}", first.denied());
}

/// A DISCRETIONARY limit is judged at the worst price it may fill at, as the simulator judges it (review round
/// 4 #5): a buy of 190 at 100 with a discretion of 10 may fill at 110 (20 900), refused; judged at its limit it
/// was 19 000.
#[test]
fn a_discretionary_limit_is_judged_at_its_worst_price() {
    let (mut core, [first, _]) = rig();
    let attributes =
        vike_model::OrderAttributes { discretionary_amount: Some(10.0), ..Default::default() };
    first.queue(move |b| b.submit_limit_attributed(1, 190.0, 100.0, attributes));
    tick(&mut core, 1);
    assert!(!sent(&core, 1, 190.0), "it stayed home");
    assert_eq!(core_refusals(&core), 1, "{:?}", core.cold.denied_orders);
    // an inherent verb's order: refused and recorded, heard by no order event (it has no id, decision 0313)
    assert!(first.denied().is_empty(), "{:?}", first.denied());
}

/// **The cap's refusals and an undeclared symbol's are said through the mount's denial log**, in the drain's
/// words (read through the capture door): three buys of 300 (30 000, past the cap) and two buys of a symbol the
/// mount never declared log ONE line each, under its typed denial; the repeats are counted, not logged, and every
/// refusal is still heard.
#[test]
fn the_caps_and_an_undeclared_symbols_refusals_are_logged_once_a_key() {
    let (mut core, [first, _]) = rig();
    for _ in 0..3 {
        first.queue(market(1, 300.0));
    }
    for _ in 0..2 {
        first.queue(placed("ETHUSDT", 1, 1.0, OrderPlacement::Market, false));
    }
    let ((), events) = vike_log::capture::captured(|| tick(&mut core, 1));
    let said: Vec<_> = events
        .iter()
        .filter(|e| e.target == "vike_execution::risk")
        .map(|e| (e.message.as_str(), e.field("refusal_id")))
        .collect();
    let drain = "order refused at the drain, before the mint";
    let word = |d: vike_model::RefusalOrderDenial| Some(d.id().word());
    assert_eq!(
        said,
        [
            (drain, word(vike_model::RefusalOrderDenial::OverMountLeverage)),
            (drain, word(vike_model::RefusalOrderDenial::UndeclaredSymbol)),
        ],
        "one line a key"
    );
    assert_eq!(first.denied().len(), 5, "each refusal still heard: {:?}", first.denied());
    assert_eq!(first.cap_refusals(), 3, "{:?}", first.denied());
}

/// `first` alone, capped at 2 on "sim"/BTCUSDT, declaring its legs in the order `legs` names them, journaling into
/// `journal`, its ledger restored from `rows` (a `Snapshot`'s), every instrument marked: BTCUSDT and ETHUSDT at 100,
/// SOLUSDT at 50.
fn capped_with_legs(
    legs: [&str; 2],
    journal: &std::path::Path,
    rows: Vec<vike_journal::JournalSnapshotMountAttribution>,
) -> (CoreThread<RecordingClient<OrderSessions>>, Handles) {
    let handles = Handles::default();
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount {
            controller_id: Some("first".to_string()),
            strategy: Box::new(Script(handles.clone())).into(),
            symbols: legs.map(MountLeg::same_venue).to_vec(),
            ..budget_mount(SYM)
        }),
        mount_budgets: [(vike_model::MountId::new("first"), capped(2.0))].into_iter().collect(),
        journal: Some(JournalConfig::at(journal.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        mount_attribution: rows,
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into(), "SOLUSDT".into()]);
    core.hot.engine.collect_applied_fills = true;
    for (symbol, px) in [(SYM, 100.0), ("ETHUSDT", 100.0), ("SOLUSDT", 50.0)] {
        let key = vike_model::InstrumentKey::new(vike_model::Venue::Sim, symbol);
        core.hot.engine.price_board.set_mark(key, px, 0);
    }
    (core, handles)
}

/// The mount rows of the `Snapshot` `core` writes now into `journal`, read back from the disk.
fn snapped_rows(
    mut core: CoreThread<RecordingClient<OrderSessions>>,
    journal: &std::path::Path,
) -> Vec<vike_journal::JournalSnapshotMountAttribution> {
    core.write_snap(31_000);
    crate::testkit::waiting_out_stalls(|| {
        core.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(core);
    let records =
        vike_journal::Journal::read_all(journal, &vike_order_sessions::test_support::table())
            .expect("the journal reads back");
    records
        .iter()
        .rev()
        .find_map(|r| match r {
            vike_journal::JournalRecord::Snapshot { mount_attribution, .. } => {
                Some(mount_attribution.clone())
            }
            _ => None,
        })
        .expect("a Snapshot was written")
}

/// ⚠ **A capped mount's leg rows survive a restart and judge the same, whatever order it declares its legs in**
/// (the owner's 12-09 form Б): in memory a leg row is keyed by its instrument's typed key, the fill's own, or on a
/// restart built ONCE from the NAME the `Snapshot` keeps; never by a number of the process, as a declared leg's slot
/// moves when `symbols()` is reordered. Long 50 BTCUSDT at 100, short 30 ETHUSDT at 100, long 40 SOLUSDT at 50:
/// 10 000 of the 20 000 the cap allows. On each instrument a market order that stays under the cap goes and one
/// past it is refused, before the restart and after it with the legs declared either way round, at the same gross
/// notional and valuation; and the restored core writes its rows back as they were read.
#[test]
fn a_capped_two_leg_mount_judges_the_same_across_a_restart_whatever_order_it_declares_its_legs_in()
{
    // (symbol, "" the mount's own; side; qty; goes): 19 000 / 21 000, 19 100 / 21 100, 19 050 / 21 050
    let orders: [(&'static str, i32, f64, bool); 6] = [
        ("", 1, 90.0, true),
        ("", 1, 110.0, false),
        ("ETHUSDT", -1, 91.0, true),
        ("ETHUSDT", -1, 111.0, false),
        ("SOLUSDT", 1, 181.0, true),
        ("SOLUSDT", 1, 221.0, false),
    ];
    // each order judged on the book alone: placed in a callback of its own, then mass-cancelled, its cancel out
    // before the next (a resting order counts against the next, decision 0249's amendment of 2026-12-19)
    let judged = |core: &mut CoreThread<RecordingClient<OrderSessions>>, h: &Handles| {
        let mut now = 0;
        for (symbol, side, qty, _) in orders {
            h.queue(placed(symbol, side, qty, OrderPlacement::Market, false));
            now += 1;
            tick(core, now);
            h.queue(|b: &mut LiveBroker| b.mass_cancel());
            now += 1;
            tick(core, now);
        }
        assert_eq!(h.cap_refusals(), 3, "{:?}", h.denied());
        orders.map(|(symbol, side, qty, _)| {
            let symbol = if symbol.is_empty() { SYM } else { symbol };
            core.hot
                .engine
                .client
                .submissions
                .iter()
                .any(|r| r.symbol == symbol && r.side == side && r.qty == qty)
        })
    };

    let dir = budget_journal_dir();
    let (mut core, first) = capped_with_legs(["ETHUSDT", "SOLUSDT"], &dir, Vec::new());
    for (id, symbol, side, qty, px) in [
        ("f1", SYM, 1, 50.0, 100.0),
        ("f2", "ETHUSDT", -1, 30.0, 100.0),
        ("f3", "SOLUSDT", 1, 40.0, 50.0),
    ] {
        core.set_mount_of_name(&oid(id), 0);
        core.hot.bus.publish(
            Event::Fill(order_client_id_fill(id, symbol, side, qty, px)),
            &mut core.hot.engine,
        );
        core.dispatch_applied_fills();
    }
    let keys: Vec<_> = core.hot.mount_attribution[0].legs.iter().map(|l| l.key).collect();
    let key = |symbol| vike_model::InstrumentKey::new(vike_model::Venue::Sim, symbol);
    assert_eq!(keys, [key("ETHUSDT"), key("SOLUSDT")], "a row per leg, keyed by its fill's key");
    let gross = core.mount_gross_notional(0);
    assert_eq!(gross, 10_000.0, "5 000 + 3 000 + 2 000");
    let valuation = core.mount_valuation(0);
    let verdicts = judged(&mut core, &first);
    assert_eq!(verdicts, orders.map(|o| o.3), "under the cap goes, past it is refused");
    let rows = snapped_rows(core, &dir);
    let words: Vec<_> =
        rows.iter().map(|r| (r.venue.map(vike_model::Venue::word), r.symbol.as_deref())).collect();
    assert_eq!(
        words,
        [(Some("sim"), Some("ETHUSDT")), (Some("sim"), Some("SOLUSDT")), (None, None)],
        "the NAME on disk, the legs first and the own row last"
    );

    for legs in [["ETHUSDT", "SOLUSDT"], ["SOLUSDT", "ETHUSDT"]] {
        let again = budget_journal_dir();
        let (mut back, first) = capped_with_legs(legs, &again, rows.clone());
        let keys: Vec<_> = back.hot.mount_attribution[0].legs.iter().map(|l| l.key).collect();
        assert_eq!(keys, [key("ETHUSDT"), key("SOLUSDT")], "{legs:?}: keyed from the name, once");
        assert_eq!(back.mount_gross_notional(0), gross, "{legs:?}");
        assert_eq!(back.mount_valuation(0), valuation, "{legs:?}");
        assert_eq!(judged(&mut back, &first), verdicts, "{legs:?}: judged the same");
        assert_eq!(snapped_rows(back, &again), rows, "{legs:?}: written back as read");
    }
}
