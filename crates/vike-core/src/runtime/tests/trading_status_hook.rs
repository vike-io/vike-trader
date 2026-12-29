//! The strategy hears its account's trading status (`CoreThread::drive_strategy_trading_status`, decision 0305's
//! step 5): every route's CURRENT status at the mount's first moment, before any data hook (the live core calls no
//! `on_start`); each change once, in mount order, not warmup-gated; two mounts on one pair both hear; and the read
//! inside the hook (`OrderBroker::trading_status`) answers what the hook heard. A change is told before the mount's next
//! hook or order event (`tell_status_if_due`) and at the drain-loop boundary, after the not-active policy answered it;
//! the unit fixtures run no drain loop, so a test runs the boundary's two passes itself ([`boundary`]).

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::TradingState::{Active, Halted};
use vike_model::TradingStatusCause as Cause;

use crate::runtime::test_support::core_of;
use vike_model::SymbolId;

type Core = CoreThread<RecordingClient<OrderSessions>>;
type Heard = Arc<Mutex<Vec<(String, TradingState, Option<Cause>, bool)>>>;
type Ends = Arc<Mutex<Vec<vike_model::OrderEventKind>>>;

/// Records every status it hears as `(name, state, cause, the read agreed)`, and what a quote hook reads; trades only
/// from a halted status hook.
struct Listener {
    name: &'static str,
    heard: Heard,
    ends: Ends,
    warmup: usize,
}

impl Strategy<LiveBroker<'_>> for Listener {
    fn warmup(&self) -> usize {
        self.warmup
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.ends.lock().unwrap().push(event.kind);
    }
    /// The lazy `on_start` (the first hook's): what it reads, as `(name:start, state, cause, true)`.
    fn on_start(&mut self, broker: &mut LiveBroker) {
        let read = broker.trading_status(None);
        self.heard.lock().unwrap().push((
            format!("{}:start", self.name),
            read.state(),
            read.cause(),
            true,
        ));
    }
    /// A data hook: what it reads, as `(name:tick, state, cause, true)`.
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _quote: &vike_marketdata::TickQuote) {
        let read = broker.trading_status(None);
        self.heard.lock().unwrap().push((
            format!("{}:tick", self.name),
            read.state(),
            read.cause(),
            true,
        ));
    }
    fn on_trading_status(&mut self, broker: &mut LiveBroker, status: &vike_model::TradingStatus) {
        let agreed = broker.trading_status(None) == *status;
        if status.state() == Halted {
            // an opening order sent from the hook under the halt: refused at the drain, typed, never silent
            let order = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "q", 1, 1.0, order, false);
        }
        self.heard.lock().unwrap().push((
            self.name.to_string(),
            status.state(),
            status.cause(),
            agreed,
        ));
    }
}

fn mount(name: &'static str, heard: &Heard, warmup: usize) -> Mount {
    mount_with(name, heard, &Ends::default(), warmup)
}

fn mount_with(name: &'static str, heard: &Heard, ends: &Ends, warmup: usize) -> Mount {
    let strategy = Listener { name, heard: Arc::clone(heard), ends: Arc::clone(ends), warmup };
    // two mounts on one pair need distinct ids (`load_mount_ids`)
    let mut m =
        crate::testkit::mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(strategy));
    m.controller_id = Some(name.to_string());
    m
}

fn core(mounts: Vec<Mount>) -> Core {
    let mut config = CoreConfig::default();
    let mut mounts = mounts.into_iter();
    config.strategy = mounts.next();
    config.extra_mounts = mounts.collect();
    core_of(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    )
}

/// Every mount hears its `on_start`, as its first hook would start it (`ensure_mount_started`); what they heard is dropped.
fn started(c: &mut Core, heard: &Heard) {
    for slot in 0..c.hot.mounts.len() {
        c.ensure_mount_started(slot, 0);
    }
    taken(heard);
}

/// The drain-loop boundary's order (`run_loop.rs`): the not-active policy, then the tell.
fn boundary(c: &mut Core) {
    c.run_mount_policies();
    c.drive_strategy_trading_status();
}

fn taken(heard: &Heard) -> Vec<(String, TradingState, Option<Cause>, bool)> {
    std::mem::take(&mut *heard.lock().unwrap())
}

#[test]
fn a_mount_hears_the_current_status_first_and_each_change_once_in_mount_order() {
    let heard = Heard::default();
    // a warm-up no bar has reached: the status is a safety signal, never gated on it
    let mut c = core(vec![mount("a", &heard, 50), mount("b", &heard, 0)]);
    assert!(c.rare & RARE_STATUS_TELL != 0, "the assembly's refresh owes the first tell");
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    assert_eq!(
        taken(&heard),
        [("a".into(), Active, None, true), ("b".into(), Active, None, true)],
        "both mounts on the pair hear the start, in mount order, the read agreeing"
    );
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    assert!(taken(&heard).is_empty(), "nothing is told inside the message: the boundary tells it");
    boundary(&mut c);
    assert_eq!(
        taken(&heard),
        [
            ("a".into(), Halted, Some(Cause::Operator), true),
            ("b".into(), Halted, Some(Cause::Operator), true)
        ],
        "the change is told at the boundary after the message that made it"
    );
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    boundary(&mut c);
    assert!(taken(&heard).is_empty(), "an unchanged status is told nothing");
    c.dispatch(Ingest::Command(Command::SetTradingState(Active)));
    boundary(&mut c);
    assert_eq!(taken(&heard).len(), 2, "the way back is told too");
}

/// The owner's В4 (2026-12-01): a halt and its resume with no tell between them are both told, change by change and
/// mount by mount within one, each read agreeing with what its hook hears, as the simulator tells each point; told
/// once, and a repeat of the standing status queues nothing.
#[test]
fn a_halt_and_its_resume_between_two_tells_are_both_told_in_order() {
    let heard = Heard::default();
    let mut c = core(vec![mount("a", &heard, 0), mount("b", &heard, 0)]);
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    taken(&heard);
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    c.dispatch(Ingest::Command(Command::SetTradingState(Active)));
    c.dispatch(Ingest::Command(Command::SetTradingState(Active)));
    boundary(&mut c);
    assert_eq!(
        taken(&heard),
        [
            ("a".into(), Halted, Some(Cause::Operator), true),
            ("b".into(), Halted, Some(Cause::Operator), true),
            ("a".into(), Active, None, true),
            ("b".into(), Active, None, true),
        ],
        "both changes, the halt to every mount first, each read the status its hook heard"
    );
    boundary(&mut c);
    assert!(taken(&heard).is_empty(), "told once");
}

/// A quote on the mount's pair, at `now`.
fn quote_tick(c: &mut Core) {
    let q = vike_marketdata::TickQuote {
        timestamp: 0,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    c.drive_strategy_tick_named("sim", "BTCUSDT", 99.0, 101.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &q)
    });
}

/// Start, status, hook (decision 0305): a mount never told hears its lazy `on_start`, then its CURRENT status, before
/// its FIRST data hook, whatever the drain batch (a runtime or hot mount's first hook too), and each reads what it
/// was told.
#[test]
fn a_mount_is_told_before_its_first_data_hook() {
    let heard = Heard::default();
    let mut c = core(vec![mount("a", &heard, 0)]);
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted))); // before any tell
    quote_tick(&mut c);
    assert_eq!(
        taken(&heard),
        [
            ("a:start".into(), Halted, Some(Cause::Operator), true),
            ("a".into(), Halted, Some(Cause::Operator), true),
            ("a:tick".into(), Halted, Some(Cause::Operator), true)
        ],
        "started first, then told, then the hook reads what it heard"
    );
}

/// A change is told before the next hook the mount sees, not at the end of the drain batch.
#[test]
fn a_change_is_told_before_the_next_hook_not_at_the_batch_end() {
    let heard = Heard::default();
    let mut c = core(vec![mount("a", &heard, 0)]);
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    assert_eq!(taken(&heard).len(), 1, "the start");
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    quote_tick(&mut c); // the same batch: no boundary between
    assert_eq!(
        taken(&heard),
        [
            ("a".into(), Halted, Some(Cause::Operator), true),
            ("a:tick".into(), Halted, Some(Cause::Operator), true)
        ]
    );
    boundary(&mut c);
    assert!(taken(&heard).is_empty(), "told once");
}

#[test]
fn an_emptied_slot_is_skipped() {
    let heard = Heard::default();
    let mut c = core(vec![mount("a", &heard, 0), mount("b", &heard, 0)]);
    c.hot.mounts[0] = None; // what an unmount or a hook's panic leaves
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    assert_eq!(taken(&heard), [("b".into(), Active, None, true)]);
    assert_eq!(c.cold.mount_told[0], Vec::<vike_model::TradingStatus>::new());
}

/// An opening order sent from the hook under `Halted` is refused before the mint (step 3's drain gate) and
/// heard `Denied` with its typed denial: never silent, nothing reaches the venue.
#[test]
fn a_place_from_the_hook_under_a_halt_is_denied_typed() {
    let (heard, ends) = (Heard::default(), Ends::default());
    let mut c = core(vec![mount_with("a", &heard, &ends, 0)]);
    c.hot.engine.collect_applied_fills = true; // as `spawn` sets it for a mounted core
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    boundary(&mut c);
    c.dispatch_applied_fills(); // the order events the drain left for the mount
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    // the operator's typed list holds the refusal with its denial (the wire event's typed field)
    let listed: Vec<_> = c
        .cold
        .denied_orders
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| d.event.denial)
        .collect();
    assert_eq!(listed, [Some(vike_model::RefusalOrderDenial::Halted)]);
    // ...and the mount HEARS it `Denied`, the same type
    let ends = std::mem::take(&mut *ends.lock().unwrap());
    let halted = vike_model::RefusalOrderDenial::Halted;
    assert!(
        matches!(ends.as_slice(), [vike_model::OrderEventKind::Denied { denial, .. }] if *denial == halted),
        "{ends:?}"
    );
}

/// A mount its not-active policy STOPPED hears no status (it hears no hook at all), and after the operator's
/// resume it hears what moved while it was stopped, once.
#[test]
fn a_stopped_mount_hears_nothing_and_after_its_resume_what_moved() {
    let heard = Heard::default();
    let mut config = CoreConfig { strategy: Some(mount("a", &heard, 0)), ..CoreConfig::default() };
    let id = vike_model::mount_id_with(Some("a"), "", "", "");
    config
        .mount_not_active_policies
        .insert(vike_model::MountId::new(&id), vike_model::NotActivePolicy::Stop);
    let mut c = core_of(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    started(&mut c, &heard);
    c.drive_strategy_trading_status();
    assert_eq!(taken(&heard), [("a".into(), Active, None, true)]);
    c.dispatch(Ingest::Command(Command::SetTradingState(Halted)));
    boundary(&mut c);
    assert!(c.mount_is_stopped(0), "the policy stopped it");
    assert!(taken(&heard).is_empty(), "a stopped mount is told nothing");
    c.dispatch(Ingest::Command(Command::ResumeMount { mount_id: "a".into() }));
    assert!(!c.mount_is_stopped(0));
    boundary(&mut c);
    let resumed = [
        ("a:start".into(), Halted, Some(Cause::Operator), true),
        ("a".into(), Halted, Some(Cause::Operator), true),
    ];
    assert_eq!(taken(&heard), resumed, "the resume's `on_start`, then the status it is told");
    boundary(&mut c);
    assert!(taken(&heard).is_empty(), "told once");
}
