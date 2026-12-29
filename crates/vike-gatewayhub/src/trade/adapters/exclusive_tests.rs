//! `exclusive`'s unit tests: a claim is taken once, released when it drops, names its holder, and a
//! running resource's claim rides its client and ends with it.

use super::*;
use vike_order_sessions::OrderSessions;

fn label(text: &str) -> AccountLabel {
    AccountLabel::parse(text).expect("a legal label")
}

/// One claim per resource per process.
#[test]
fn the_claim_is_taken_once_and_refused_while_it_is_held() {
    let claimed = Mutex::new(Vec::new());
    let held = claim_in(&claimed, "JForex sidecar").expect("the first caller claims it");
    assert!(claim_in(&claimed, "JForex sidecar").is_none(), "refused while it is held");
    drop(held);
    assert!(claim_in(&claimed, "JForex sidecar").is_some(), "…and free once the guard dropped");
}

/// THE RELEASE (Review Focus 3): a claim dropped frees the resource for the next account.
#[test]
fn a_claim_that_is_dropped_is_released() {
    let claimed = Mutex::new(Vec::new());
    {
        let _failed = claim_in(&claimed, "JForex sidecar").expect("claimed");
        assert!(
            claim_in(&claimed, "JForex sidecar").is_none(),
            "held while the start is in flight"
        );
    }
    let second = claim_in(&claimed, "JForex sidecar").expect("a FAILED start leaves it claimable");
    assert!(claim_in(&claimed, "JForex sidecar").is_none(), "…and the one that started holds it");
    drop(second);
}

/// A claim held on one resource does not block another resource's.
#[test]
fn two_resources_claim_independently() {
    let claimed = Mutex::new(Vec::new());
    let a = claim_in(&claimed, "JForex sidecar").expect("the first claim wins");
    assert!(claim_in(&claimed, "another venue's resource").is_some(), "another resource is free");
    drop(a);
}

/// Hand `claimed` to a thread that panics while holding its lock, so the mutex is POISONED.
fn poison(claimed: &Mutex<Vec<String>>) {
    std::thread::scope(|s| {
        let joined = s
            .spawn(|| {
                let _held = claimed.lock().expect("not yet poisoned");
                panic!("a thread dies holding the claim set");
            })
            .join();
        assert!(joined.is_err(), "the thread panicked");
    });
    assert!(claimed.is_poisoned(), "precondition: the set is poisoned");
}

/// ⚠ A POISONED set is recovered, not read as "already claimed". Both halves: a claim over it is
/// granted, and a guard dropped over it still releases — otherwise the next account would be
/// refused with a reason that is not true.
#[test]
fn a_poisoned_claim_set_still_claims_and_releases() {
    let claimed = Mutex::new(Vec::new());
    poison(&claimed);
    {
        let _first = claim_in(&claimed, "JForex sidecar").expect("a poisoned set still claims");
        assert!(claim_in(&claimed, "JForex sidecar").is_none(), "…and still refuses a second");
    }
    assert!(
        claim_in(&claimed, "JForex sidecar").is_some(),
        "a guard dropped over a poisoned set still releases its resource"
    );
}

/// The holder rule.
#[test]
fn the_policy_names_the_holder_and_the_default_yields() {
    assert_eq!(pick_holder(&[]), AccountLabel::Default);
    assert_eq!(pick_holder(&[label("3716974")]), label("3716974"));
    assert_eq!(
        pick_holder(&[label("3709890"), label("3716974")]),
        label("3709890"),
        "the pick must be deterministic, or two starts of one box would trade two brokers"
    );
}

fn live_outcome() -> vike_bridge_core::venue_adapter::AdapterOutcome {
    use vike_bridge_core::venue_adapter::{
        AdapterOutcome, VenueAdapterExecutionOutcome, VenueAdapterExecutionRunning,
    };
    AdapterOutcome {
        exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
            client: Box::new(vike_tradehub_core::test_support::doubles::NoopClient),
            bound_tier: vike_model::AccountTier::Demo,
            grid: None,
            contract_value: None,
            margin_mode: None,
            leg_grids: Vec::new(),
        }),
        reconcile: None,
        identity: None,
    }
}

/// A running resource's claim rides its client: held while the client lives, released the moment it
/// drops (the adapter ended), claimable again afterwards.
#[test]
fn a_running_resources_claim_is_held_by_its_client_and_released_when_it_drops() {
    const RESOURCE: &str = "the hold-while-running test's resource";
    let claim = claim(RESOURCE).expect("the first caller claims it");
    let outcome = hold_while_running(claim, live_outcome());
    assert!(super::claim(RESOURCE).is_none(), "held while the client lives");
    drop(outcome);
    let again = super::claim(RESOURCE);
    assert!(again.is_some(), "the client dropped, so the resource is claimable again");
}

/// An outcome that came up empty (`Paper`) takes the claim down at once.
#[test]
fn a_start_that_came_up_empty_releases_the_claim_at_once() {
    const RESOURCE: &str = "the empty-outcome test's resource";
    let claim = claim(RESOURCE).expect("the first caller claims it");
    let outcome =
        hold_while_running(claim, vike_bridge_core::venue_adapter::AdapterOutcome::paper());
    assert!(super::claim(RESOURCE).is_some(), "nothing runs, so nothing is held");
    drop(outcome);
}

/// Records every `ExecutionClient` door it is called through, by name, with a distinctive answer where the
/// trait has a default that would differ.
struct Recording {
    calls: std::sync::Arc<Mutex<Vec<&'static str>>>,
}

impl Recording {
    fn note(&self, door: &'static str) {
        self.calls.lock().expect("the log").push(door);
    }
}

impl vike_execution::ExecutionClient for Recording {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.note("submit");
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.note("cancel");
        Ok(())
    }
    fn modify(
        &mut self,
        _order: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _q: Option<f64>,
        _p: Option<f64>,
    ) -> Result<(), &'static str> {
        self.note("modify");
        Ok(())
    }
    fn modify_trigger(
        &mut self,
        _order: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _q: Option<f64>,
        _p: Option<f64>,
        _t: f64,
    ) -> Result<(), &'static str> {
        self.note("modify_trigger");
        Ok(())
    }
    fn submit_batch(
        &mut self,
        _requests: &[vike_model::OrderRequest],
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.note("submit_batch");
        Ok(())
    }
    fn cancel_batch(
        &mut self,
        _keys: &[OrderIdKey],
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.note("cancel_batch");
        Ok(())
    }
    fn confirm(
        &mut self,
        _key: OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.note("confirm");
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.note("begin_detach");
    }
    fn detach(&mut self) {
        self.note("detach");
    }
    fn poll_events(&mut self) -> Option<vike_model::events::Event> {
        self.note("poll_events");
        None
    }
    fn submit_numbered(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _order: Option<vike_execution::OrderCoreId>,
        _symbol: vike_marketdata::Symbol,
    ) -> Result<(), &'static str> {
        self.note("submit_numbered");
        Ok(())
    }
    fn submit_born(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _order: vike_execution::OrderCoreId,
        _symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.note("submit_born");
        Ok(Some(vike_model::LifecycleStep::Accepted))
    }
    fn submit_born_plain(
        &mut self,
        _request: vike_model::OrderRequestPlain<&vike_model::OrderRequest>,
        _sessions: &std::sync::Arc<OrderSessions>,
        _order: vike_execution::OrderCoreId,
        _symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.note("submit_born_plain");
        Ok(Some(vike_model::LifecycleStep::Accepted))
    }
    fn submit_born_plain_reduce_only(
        &mut self,
        _request: vike_model::OrderRequestPlain<&vike_model::OrderRequest>,
        _sessions: &std::sync::Arc<OrderSessions>,
        _order: vike_execution::OrderCoreId,
        _symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.note("submit_born_plain_reduce_only");
        Ok(Some(vike_model::LifecycleStep::Accepted))
    }
    fn poll_numbered(&mut self) -> Option<vike_execution::Polled> {
        self.note("poll_numbered");
        None
    }
    fn cancel_numbered(
        &mut self,
        _key: OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _order: Option<vike_execution::OrderCoreId>,
        _intent: vike_model::OrderCancelIntent,
        _cause: vike_model::events::CancelCause,
    ) -> Result<(), &'static str> {
        self.note("cancel_numbered");
        Ok(())
    }
    fn cancel_batch_numbered(
        &mut self,
        _keys: &[OrderIdKey],
        _sessions: &std::sync::Arc<OrderSessions>,
        _orders: &[Option<vike_execution::OrderCoreId>],
        _intent: vike_model::OrderCancelIntent,
        _cause: vike_model::events::CancelCause,
    ) -> Result<(), &'static str> {
        self.note("cancel_batch_numbered");
        Ok(())
    }
    fn modify_numbered(
        &mut self,
        _order: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _number: Option<vike_execution::OrderCoreId>,
        _q: Option<f64>,
        _p: Option<f64>,
    ) -> Result<(), &'static str> {
        self.note("modify_numbered");
        Ok(())
    }
    fn modify_trigger_numbered(
        &mut self,
        _order: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
        _number: Option<vike_execution::OrderCoreId>,
        _q: Option<f64>,
        _p: Option<f64>,
        _t: f64,
    ) -> Result<(), &'static str> {
        self.note("modify_trigger_numbered");
        Ok(())
    }
    fn has_events(&self) -> bool {
        self.note("has_events");
        false
    }
    fn mints_unique_trade_ids(&self) -> bool {
        self.note("mints_unique_trade_ids");
        true
    }
    fn on_bar(&mut self, _bar: &vike_marketdata::Bar) {
        self.note("on_bar");
    }
    fn on_bar_sides(
        &mut self,
        _bar: &vike_marketdata::Bar,
        _sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.note("on_bar_sides");
    }
    fn book_index(&self, _symbol: vike_marketdata::Symbol) -> Option<usize> {
        self.note("book_index");
        Some(3)
    }
    fn on_bar_sides_at(
        &mut self,
        _book: usize,
        _bar: &vike_marketdata::Bar,
        _sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.note("on_bar_sides_at");
    }
    fn on_tick_quote_key(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        _bid: f64,
        _ask: f64,
        _timestamp: i64,
    ) {
        self.note("on_tick_quote_key");
    }
    fn on_tick_trade_key(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        _price: f64,
        _size: f64,
        _timestamp: i64,
    ) {
        self.note("on_tick_trade_key");
    }
    fn takes_l2_books(&self) -> bool {
        self.note("takes_l2_books");
        true
    }
    fn on_l2_book(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        _book: &std::sync::Arc<vike_marketdata::L2Book>,
    ) {
        self.note("on_l2_book");
    }
    fn wants_in_bar_facts(&self) -> bool {
        self.note("wants_in_bar_facts");
        true
    }
    fn in_bar_facts(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        _order: OrderIdKey,
        _facts: vike_model::InBarOrderFacts,
    ) {
        self.note("in_bar_facts");
    }
    fn fill_at_close(&mut self, _keys: &[OrderIdKey], _bar_width_ms: i64) {
        self.note("fill_at_close");
    }
    fn fill_at_close_numbered(
        &mut self,
        _orders: &[vike_execution::OrderCoreId],
        _bar_width_ms: i64,
    ) {
        self.note("fill_at_close_numbered");
    }
    fn fill_at_open(&mut self, _keys: &[OrderIdKey]) {
        self.note("fill_at_open");
    }
    fn hold_for_close(&mut self, _hold: bool) {
        self.note("hold_for_close");
    }
    fn bars_closed(&mut self, _close_ms: i64) {
        self.note("bars_closed");
    }
    fn moment_close(&mut self, _close_ms: i64) {
        self.note("moment_close");
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        self.note("modify_semantics");
        Some(vike_venues::ModifySemantics::CancelReplace)
    }
    fn wire_id_for(
        &self,
        _key: OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
    ) -> Option<OrderIdKey> {
        self.note("wire_id_for");
        Some(sessions.parse("wire-of-key"))
    }
    fn adopt_restored(
        &mut self,
        _orders: &[vike_execution::RestoredOrder],
        _sessions: &std::sync::Arc<OrderSessions>,
    ) {
        self.note("adopt_restored");
    }
    fn on_contract_value(
        &mut self,
        _symbol: vike_marketdata::Symbol,
        _value: vike_model::ContractValue,
    ) {
        self.note("on_contract_value");
    }
    fn on_position(&mut self, _symbol: vike_marketdata::Symbol, _size: f64) {
        self.note("on_position");
    }
    fn on_lot(&mut self, _symbol: vike_marketdata::Symbol, _lot: f64) {
        self.note("on_lot");
    }
    fn on_quote_rate(&mut self, _symbol: vike_marketdata::Symbol, _rate: f64) {
        self.note("on_quote_rate");
    }
    fn rest_restored(
        &mut self,
        _order: &vike_model::OrderRecord,
        _mark: Option<f64>,
        _last_fill_n: u64,
    ) -> bool {
        self.note("rest_restored");
        true
    }
    fn share_order_sessions(&mut self, _sessions: &std::sync::Arc<OrderSessions>) {
        self.note("share_order_sessions");
    }
}

/// The doors the test below drives: the `ExecutionClient` methods, all 46.
const DOORS: [&str; 46] = [
    "submit",
    "cancel",
    "modify",
    "modify_trigger",
    "submit_batch",
    "cancel_batch",
    "confirm",
    "begin_detach",
    "detach",
    "poll_events",
    "submit_numbered",
    "submit_born",
    "submit_born_plain",
    "submit_born_plain_reduce_only",
    "poll_numbered",
    "cancel_numbered",
    "cancel_batch_numbered",
    "modify_numbered",
    "modify_trigger_numbered",
    "has_events",
    "mints_unique_trade_ids",
    "on_bar",
    "on_bar_sides",
    "book_index",
    "on_bar_sides_at",
    "on_tick_quote_key",
    "on_tick_trade_key",
    "takes_l2_books",
    "on_l2_book",
    "wants_in_bar_facts",
    "in_bar_facts",
    "fill_at_close",
    "fill_at_close_numbered",
    "fill_at_open",
    "hold_for_close",
    "bars_closed",
    "moment_close",
    "modify_semantics",
    "wire_id_for",
    "adopt_restored",
    "on_contract_value",
    "on_position",
    "on_lot",
    "on_quote_rate",
    "rest_restored",
    "share_order_sessions",
];

/// **`ExclusiveClaimClient` forwards EVERY `ExecutionClient` door to the client it wraps** (review 15, finding 4).
/// It sits in front of the dukascopy client for the life of the adapter: a door it forgot would answer
/// the trait's DEFAULT (a no-op `begin_detach`/`detach` would leave the sidecar running at teardown, a
/// `cancel_numbered` default would drop the number) and compile without a word. Each door is driven
/// once through the wrapper and must be seen by the inner client, in order, its answer passed back.
#[test]
fn the_claimed_client_forwards_every_door_of_the_execution_client() {
    use vike_execution::ExecutionClient;
    const RESOURCE: &str = "the forwarding test's resource";
    let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
    let mut client = ExclusiveClaimClient {
        inner: Box::new(Recording { calls: std::sync::Arc::clone(&calls) }),
        _claim: claim(RESOURCE).expect("the first caller claims it"),
    };
    let order = vike_model::OrderRequest::default();
    let bar = vike_marketdata::Bar {
        timestamp: 1,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 0.0,
        symbol: None,
    };
    // a key another table gave: a default that renders it would refuse it, so an `Ok` below is the inner client's
    let (key, sessions) =
        (OrderSessions::new().parse("elsewhere"), std::sync::Arc::new(OrderSessions::new()));
    let risk_off = vike_model::OrderCancelIntent::RiskOff;
    assert_eq!(client.submit(&order, &sessions), Ok(()));
    assert_eq!(client.cancel(key, &sessions, risk_off), Ok(()));
    assert_eq!(client.modify(&order, &sessions, Some(1.0), None), Ok(()));
    assert_eq!(
        client.modify_trigger(&order, &sessions, None, None, 1.0),
        Ok(()),
        "the inner client's answer, not the trait's refusal"
    );
    assert_eq!(client.submit_batch(std::slice::from_ref(&order), &sessions), Ok(()));
    assert_eq!(client.cancel_batch(&[key], &sessions, risk_off), Ok(()));
    assert_eq!(client.confirm(key, &sessions), Ok(()));
    client.begin_detach();
    client.detach();
    assert!(client.poll_events().is_none());
    assert_eq!(
        client.submit_numbered(&order, &sessions, None, vike_marketdata::Symbol::default()),
        Ok(())
    );
    assert_eq!(
        client.submit_born(
            &order,
            &sessions,
            vike_execution::OrderSlab::default().insert(()),
            Default::default()
        ),
        Ok(Some(vike_model::LifecycleStep::Accepted)),
        "the inner client's answer, not the trait's default"
    );
    // the trait's default would reach the inner `submit_born` and log THAT door a second time
    let mut plain = order.clone();
    let plain = vike_model::OrderRequestPlain::write(&mut plain, None).expect("a plain market");
    assert_eq!(
        client.submit_born_plain(
            plain.lent(),
            &sessions,
            vike_execution::OrderSlab::default().insert(()),
            Default::default()
        ),
        Ok(Some(vike_model::LifecycleStep::Accepted))
    );
    let mut closing = vike_model::OrderRequest { reduce_only: true, ..order.clone() };
    let closing =
        vike_model::OrderRequestPlain::write(&mut closing, None).expect("a plain market close");
    assert_eq!(
        client.submit_born_plain_reduce_only(
            closing.lent(),
            &sessions,
            vike_execution::OrderSlab::default().insert(()),
            Default::default()
        ),
        Ok(Some(vike_model::LifecycleStep::Accepted))
    );
    assert!(client.poll_numbered().is_none());
    let user = vike_model::events::CancelCause::User;
    assert_eq!(client.cancel_numbered(key, &sessions, None, risk_off, user), Ok(()));
    assert_eq!(client.cancel_batch_numbered(&[key], &sessions, &[None], risk_off, user), Ok(()));
    assert_eq!(client.modify_numbered(&order, &sessions, None, Some(1.0), None), Ok(()));
    assert_eq!(
        client.modify_trigger_numbered(&order, &sessions, None, None, None, 1.0),
        Ok(()),
        "the inner client's answer, not the trait's refusal"
    );
    assert!(!client.has_events(), "the inner client's answer, not the trait's default");
    assert!(client.mints_unique_trade_ids(), "the inner client's answer, not the trait's default");
    client.on_bar(&bar);
    client.on_bar_sides(&bar, None);
    assert_eq!(
        client.book_index(vike_marketdata::Symbol::new("s")),
        Some(3),
        "the inner client's answer, not the trait's default"
    );
    client.on_bar_sides_at(3, &bar, None);
    client.on_tick_quote_key(vike_marketdata::Symbol::new("s"), 1.0, 1.0, 1);
    client.on_tick_trade_key(vike_marketdata::Symbol::new("s"), 1.0, 1.0, 1);
    assert!(client.takes_l2_books(), "the inner client's answer, not the trait's default `false`");
    let book = std::sync::Arc::new(vike_marketdata::L2Book::new(0.01));
    client.on_l2_book(vike_marketdata::Symbol::new("s"), &book);
    assert!(
        client.wants_in_bar_facts(),
        "the inner client's answer, not the trait's default `false`"
    );
    client.in_bar_facts(vike_marketdata::Symbol::new("s"), key, Default::default());
    client.fill_at_close(&[key], 1);
    client.fill_at_close_numbered(&[], 1);
    client.fill_at_open(&[key]);
    client.hold_for_close(true);
    client.bars_closed(1);
    client.moment_close(1);
    assert_eq!(
        client.modify_semantics(),
        Some(vike_venues::ModifySemantics::CancelReplace),
        "the inner client's answer, not the trait's default"
    );
    assert_eq!(
        client.wire_id_for(key, &sessions),
        Some(sessions.parse("wire-of-key")),
        "the inner client's answer, not the default `None`"
    );
    client.adopt_restored(&[vike_execution::RestoredOrder::new(key, "w")], &sessions);
    client
        .on_contract_value(vike_marketdata::Symbol::new("c"), vike_model::ContractValue::default());
    client.on_position(vike_marketdata::Symbol::new("s"), 1.0);
    client.on_lot(vike_marketdata::Symbol::new("s"), 0.1);
    client.on_quote_rate(vike_marketdata::Symbol::new("s"), 0.5);
    assert!(
        client.rest_restored(&vike_model::OrderRecord::new(order.clone()), None, 0),
        "the inner client's answer, not the trait's default `false`"
    );
    client.share_order_sessions(&sessions);

    assert_eq!(
        *calls.lock().expect("the log"),
        DOORS,
        "every door reached the inner client, once, in the order driven"
    );
}

/// The driven list is the trait's method list. The trait lives in `vike-execution` (a measured crate, never
/// edited here), so its source is READ AT RUN TIME from the workspace; a checkout that does not carry it
/// (the published mirror) skips loudly rather than failing to compile.
#[test]
fn the_forwarding_test_drives_exactly_the_methods_of_the_execution_client() {
    // Built in two steps on purpose: a trait edit is a non-comment edit of `vike-execution`, which already runs
    // this crate (a dependent), so the planner needs no `SOURCES_READ_AS_TEXT` row for a comment-only one.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../vike-execution")
        .join("src/execution_engine/client.rs");
    let Ok(source) = std::fs::read_to_string(&path) else {
        eprintln!("SKIPPED: {} is not in this checkout", path.display());
        return;
    };
    let body = source
        .split("pub trait ExecutionClient {")
        .nth(1)
        .expect("the trait exists")
        .split("\n}\n")
        .next()
        .expect("the trait ends");
    // A method bounded `Self: Sized` is not in a `dyn` client's vtable, so the boxed inner cannot be forwarded it
    // (`ExecutionClient::modify_numbered_in_place`, a history core's alone). The signature ends at its body or `;`.
    let mut declared: Vec<&str> = body
        .split("\n    fn ")
        .skip(1)
        .filter(|decl| !decl.split(['{', ';']).next().unwrap_or_default().contains("Self: Sized"))
        .filter_map(|decl| decl.split(['(', '<']).next())
        .collect();
    declared.sort_unstable();
    let mut driven = DOORS.to_vec();
    driven.sort_unstable();
    assert_eq!(
        declared, driven,
        "an ExecutionClient method that `ExclusiveClaimClient` is not tested to forward"
    );
}
