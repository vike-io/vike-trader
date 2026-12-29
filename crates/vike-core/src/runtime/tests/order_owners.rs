//! ORDER OWNERSHIP across a RESTART (decision 0113): a core records which mount owns each order it
//! mints, and each mount's ledger, in the ownership file (`vike_tradehub_core::order_owners`); a NEW core assembled over the same
//! file gives a pre-restart order's fill back to the mount that placed it.
//!
//! Every "restart" here is the real one minus the process: the first core is DROPPED (its log drains,
//! flushes and joins its writer), and a second core is assembled through `assemble_core` over a new
//! log on the same file. Mounts are matched by MOUNT ID, so a reordered profile, a mount that comes
//! back only as a runtime mount, and an explicit unmount each get their own test.
//!
//! The assertions are about OWNERSHIP RESTORED — the mount's `order_client_id_mount` entry, its ledger, its
//! `on_fill` — which is what main lacks today: a pre-restart order's fill there falls back to the
//! FIRST mount on the pair and books into no ledger. Decision 0116 (the unattributed-fill PR) makes
//! the converse true as well: without the restored entry such a fill would reach no mount at all.

use super::*;
use crate::replay::OrderOwnerCandidate;
use crate::scratch::Scratch;
use std::sync::Mutex as TestMutex;
use vike_execution::order_owners::OrderOwnersHook;
use vike_execution::testing::RecordingClient;
use vike_model::Venue;
use vike_model::{OrderStatus, OrderStrategyId};
use vike_order_sessions::OrderSessions;
use vike_tradehub_core::order_owners::{ORDER_OWNERS_FILE, OrderOwnerLog};

use super::runtime_mount_tests::{
    Step, mount_command, order_client_id_fill, quoter_factory, spec, unmount_command,
};
use crate::runtime::test_support::core_with;
use vike_model::SymbolId;

use vike_execution::Account;
use vike_execution::order_owners::OrderOwnerEntry;
use vike_model::RiskLimits;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_risk::RiskGate;

#[path = "order_owners/core_lines.rs"]
#[cfg(test)]
mod core_lines;

#[path = "order_owners/ownership_restart.rs"]
#[cfg(test)]
mod ownership_restart;

#[path = "order_owners/restored_orders.rs"]
#[cfg(test)]
mod restored_orders;

#[path = "order_owners/strategy_ids.rs"]
#[cfg(test)]
mod strategy_ids;

/// The core clock every core here runs on: records are stamped with it and the boot's
/// time-to-live is measured back from it, so nothing ages out between the two cores.
pub(super) const NOW: i64 = 1_700_000_000_000;

/// What every mount heard through `on_fill`: `(label, fill size)`.
type Heard = Arc<TestMutex<Vec<(&'static str, f64)>>>;

/// The side the mount quotes on the next `on_feed_status` (`1` buys at 100, `-1` sells at 110; `0`
/// cancels its last quote by its id instead), consumed by that quote.
pub(super) type NextQuote = Arc<TestMutex<Option<i32>>>;

/// The id `n` of a mount's orders (decision 0313: its n-th placing verb's).
pub(super) fn sid(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// The id of a mount's first quote, labelled `q`: its first order.
pub(super) fn q_id() -> OrderStrategyId {
    sid(1)
}

/// A profile-mount strategy: quotes when told to and records each fill it hears.
struct Owner {
    label: &'static str,
    next: NextQuote,
    heard: Heard,
    /// The id of its last quote (what its place returned), the one a `0` cancels.
    last: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for Owner {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        match self.next.lock().unwrap().take() {
            Some(0) => {
                if let Some(id) = self.last {
                    vike_model::OrderBroker::cancel(broker, id);
                }
            }
            Some(side) => {
                let price = if side > 0 { 100.0 } else { 110.0 };
                let limit = vike_model::OrderPlacement::Limit { price };
                self.last = Some(vike_model::OrderBroker::place(
                    broker,
                    SymbolId::OWN,
                    "q",
                    side,
                    1.0,
                    limit,
                    false,
                ));
            }
            None => {}
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().push((self.label, fill.size));
    }
}

/// An [`Owner`] mount on `(sim, BTCUSDT, 1m)` under its own controller id.
fn owner(label: &'static str, cid: &str, next: &NextQuote, heard: &Heard) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(cid.to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Owner {
            label,
            next: Arc::clone(next),
            heard: Arc::clone(heard),
            last: None,
        })
        .into(),
    }
}

pub(super) fn cell() -> NextQuote {
    Arc::new(TestMutex::new(None))
}

fn heard() -> Heard {
    Arc::new(TestMutex::new(Vec::new()))
}

/// The config of one "process": `mounts` in order (the first is `CoreConfig::strategy`) and the
/// ownership file in `dir`.
pub(super) fn config_on(dir: &Scratch, mounts: Vec<Mount>) -> CoreConfig {
    let mut it = mounts.into_iter();
    CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| NOW),
        strategy: it.next(),
        extra_mounts: it.collect(),
        order_owners: Some(Box::new(OrderOwnerLog::in_state_dir(dir))),
        ..CoreConfig::default()
    }
}

/// Assemble `config` and arm the primary engine's fill capture, as `spawn_core_multi` does for a
/// core with mounts.
pub(super) fn assembled(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    core
}

/// Tell the mount behind `next` to quote `side`, and return the order client id it was given.
pub(super) fn quote(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    next: &NextQuote,
    side: i32,
) -> OrderClientId {
    *next.lock().unwrap() = Some(side);
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    vike_order_sessions::test_support::name(
        core.hot.engine.client.submissions.last().expect("the mount quoted").order_client_id,
    )
}

/// A venue fill for `order_client_id`, folded and delivered.
fn fill(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
    side: i32,
    qty: f64,
    px: f64,
) {
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), side, qty, px)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
}

/// What a restored `q` order of mount `maker_b` on `sim`/`BTCUSDT` looks like: its mount's first order.
pub(super) fn restored_q(order_client_id: &OrderClientId) -> OrderOwnerEntry {
    OrderOwnerEntry {
        order_client_id: order_client_id.clone(),
        mount_id: "maker_b".into(),
        venue: Some(vike_model::Venue::Sim),
        symbol: Some("BTCUSDT".into()),
        account: None,
        // the label, words for people
        tag: Some("q".into()),
        oid: Some(q_id()),
        // the terms the `own` line carries since the audit's G6 interim: a buy limit at 100
        price: Some(100.0),
        reduce_only: false,
        trigger_price: None,
        // stated at the mint even when it is the default: an absent one means nothing remembers it
        time_in_force: Some(vike_model::TimeInForce::Gtc),
        gtd_expiry: None,
        // the quote's whole quantity, as the line states it at the mint
        remaining: Some(1.0),
        order_type: Some(vike_model::OrderType::Limit),
        // the venue's acknowledgement is not echoed by the test client, so no id was learned
        venue_order_id: None,
        unread: None,
    }
}

/// What [`QuoteSpy`] heard: `(Debug of the event kind, the strategy's id it carries)`.
pub(super) type Events = Arc<TestMutex<Vec<(String, Option<OrderStrategyId>)>>>;

/// A mount that quotes, labelled `q`, and records every lifecycle event it hears.
pub(super) struct QuoteSpy {
    pub(super) next: NextQuote,
    pub(super) events: Events,
}

impl Strategy<LiveBroker<'_>> for QuoteSpy {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        if let Some(side) = self.next.lock().unwrap().take() {
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "q", side, 1.0, limit, false);
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.events.lock().unwrap().push((format!("{:?}", event.kind), event.order_strategy_id));
    }
}

pub(super) fn spy_mount(next: &NextQuote, events: &Events) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("maker-b".to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(QuoteSpy { next: Arc::clone(next), events: Arc::clone(events) }).into(),
    }
}

/// An engine on `binance`/`BTCUSDT` whose routing key is `route_key` (the two-account shape
/// `mount_account`'s fixtures use).
pub(super) fn binance_engine(route_key: &str, seed: f64) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(seed, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e.collect_applied_fills = true;
    e
}
