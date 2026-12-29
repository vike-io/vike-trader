//! A MOUNTED STRATEGY'S ORDER LISTS (`LiveBrokerState::submit_group`, `LiveBrokerState::submit_oco`,
//! `LiveBrokerState::submit_ladder`): each verb buffers ONE list on the mount's own symbol, and the drain lowers
//! it as ONE `OrderIntent::OrderList` with the venue and symbol stamped, or refuses it WHOLE as a `Denied`
//! in words before anything is minted or journaled. White-box, driven the way the runtime drives a strategy
//! (`drive_strategy_feed_status` -> the hook -> `drain_broker` -> `apply_strategy_intent`). What reached the
//! core is read off the journal's write-ahead `StrategySubmit`, which the drain writes before the lowering,
//! so these tests pin the drain and not what the core then does with a list. A mounted strategy's COMBO
//! (`LiveBrokerState::submit_combo`, wave 6) drains the same way, as ONE `OrderIntent::Combo`, and closes the file.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_journal::{Journal, JournalRecord};
use vike_model::{
    ContingencyType, LadderSpec, LadderTarget, OrderBroker, OrderEvent, OrderEventKind,
    OrderListLeg, OrderPlacement, OrderStrategyId, OrderType, TimeInForce,
};

use crate::runtime::test_support::core_of;
use vike_model::SymbolId;

#[path = "strategy_order_lists/drain_alone.rs"]
#[cfg(test)]
mod drain_alone;

#[path = "strategy_order_lists/drain_status.rs"]
#[cfg(test)]
mod drain_status;

#[path = "strategy_order_lists/held_legs.rs"]
#[cfg(test)]
mod held_legs;

#[path = "strategy_order_lists/list_verbs.rs"]
#[cfg(test)]
mod list_verbs;

/// The id `n`: the n-th order a mount places (decision 0313).
fn sid(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// The one refusal the operator's list holds (`CoreCold::denied_orders`): what an inherent verb's refusal is heard
/// as, since its order has no id and so no strategy hears an event of it (decision 0313).
fn the_listed_denial(c: &Core) -> &vike_model::events::OrderDenied {
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let [denied] = listed else { panic!("one denial listed: {listed:?}") };
    &denied.event
}

type Core = CoreThread<RecordingClient<OrderSessions>>;
type Heard = Arc<Mutex<Vec<OrderEvent>>>;
/// What the strategy buffers on its first feed-status call.
type Calls = fn(&mut LiveBroker);

const VENUE: Venue = Venue::Deribit;
const SYM: &str = "X";

/// A reduce-only, `gtc`, unlinked leg selling 2.
fn leg_of(order_type: OrderType, price: Option<f64>, trigger_price: Option<f64>) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty: 2.0,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: true,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// A take-profit limit at 110 and a stop at 95, both unlinked.
fn pair() -> (OrderListLeg, OrderListLeg) {
    (leg_of(OrderType::Limit, Some(110.0), None), leg_of(OrderType::Stop, None, Some(95.0)))
}

fn targets() -> Vec<LadderTarget> {
    vec![LadderTarget { price: 105.0, qty: 1.0 }, LadderTarget { price: 110.0, qty: 1.0 }]
}

/// A long ladder of 2 on `venue`/`symbol`: entry at 100, stop at 95, `targets`.
fn ladder(venue: Venue, symbol: &str, targets: Vec<LadderTarget>) -> LadderSpec {
    LadderSpec {
        venue,
        symbol: symbol.into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        targets,
        account: None,
    }
}

struct Lists {
    calls: Calls,
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for Lists {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        (self.calls)(broker);
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(*event);
    }
}

/// A journaling core on deribit with one mount on `X` whose strategy runs `calls` once; every lifecycle
/// event is delivered. Answers the core, what the strategy heard and every intent the drain journaled.
fn run(dir: &std::path::Path, calls: Calls) -> (Core, Vec<OrderEvent>, Vec<OrderIntent>) {
    run_declaring(dir, Vec::new(), calls)
}

/// [`run`] on a mount that declares `symbols` beside its own.
fn run_declaring(
    dir: &std::path::Path,
    symbols: Vec<MountLeg>,
    calls: Calls,
) -> (Core, Vec<OrderEvent>, Vec<OrderIntent>) {
    run_after(dir, symbols, |_| {}, calls)
}

/// [`run_declaring`] after `setup` changed the core (its trading state, its limits) before the strategy runs.
fn run_after(
    dir: &std::path::Path,
    symbols: Vec<MountLeg>,
    setup: fn(&mut Core),
    calls: Calls,
) -> (Core, Vec<OrderEvent>, Vec<OrderIntent>) {
    let heard: Heard = Arc::default();
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols,
        controller_id: Some("ol".to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Lists { calls, heard: Arc::clone(&heard) }).into(),
    };
    let config = CoreConfig {
        strategy: Some(mount),
        journal_fence_waits_out_stalls: true,
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(VENUE, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not: the lifecycle buffer.
    c.hot.engine.collect_applied_fills = true;
    setup(&mut c);
    // a white-box write of a status input, so the cache is refreshed as every production writer refreshes it
    c.refresh_status();
    c.drive_strategy_feed_status(VENUE, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    let intents = Journal::read_all(dir, &vike_order_sessions::test_support::table())
        .expect("readable")
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::StrategySubmit { intent, .. } => Some(intent),
            _ => None,
        })
        .collect();
    let heard = heard.lock().unwrap().clone();
    (c, heard, intents)
}

/// A two-leg call spread, priced by its legs when `limits` names them.
fn spread_legs(limits: Option<(f64, f64)>) -> Vec<vike_model::OrderComboLeg> {
    let leg = |symbol: &str, ratio, limit| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit,
    };
    vec![leg("C1", 1, limits.map(|l| l.0)), leg("C2", -1, limits.map(|l| l.1))]
}

/// The strategy's refusals: `(the order's id, its denial's word)` of each `Denied` it heard (it hears no refusal's
/// text id: plan D's B3; the operator's list carries it).
fn denials(heard: &[OrderEvent]) -> Vec<(Option<OrderStrategyId>, String)> {
    heard
        .iter()
        .filter_map(|e| match &e.kind {
            OrderEventKind::Denied { denial, .. } => {
                Some((e.order_strategy_id, denial.to_string()))
            }
            _ => None,
        })
        .collect()
}

/// The texts (and venue words) the error of each `Denied` the strategy heard carries, in order (SPEC_NO_TEXT §2: it
/// hears the error, never its words).
fn denial_texts(heard: &[OrderEvent]) -> Vec<Vec<String>> {
    let texts = |error: &vike_errors::ErrorCode| {
        error.params().iter().filter_map(vike_errors::ParamValue::named).collect()
    };
    heard
        .iter()
        .filter_map(|e| match &e.kind {
            OrderEventKind::Denied { error, .. } => Some(texts(&error.written())),
            _ => None,
        })
        .collect()
}
