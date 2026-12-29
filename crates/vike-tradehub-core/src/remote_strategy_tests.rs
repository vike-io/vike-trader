//! The sandboxed mount's two halves together, with no process: the child is [`serve`] on a thread over
//! two pipes, running a strategy written here, so every rule of the module root's failure table but the
//! jail itself is driven through the real proxy, supervisor and protocol code. The jail and the loaded
//! artifact are the real child's (`crates/vike-strategy-sandbox`'s tests).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_core::{BarHistory, LiveBroker, LiveBrokerState};
use vike_hub_protocol::child_pipe;
use vike_marketdata::Bar;
use vike_model::{
    OrderBroker, OrderPlacement, OrderStrategyId, OrderTerms, RebalanceOptions, Strategy,
    StrategyState, SymbolId, SymbolIds, TimeInForce,
};

use super::protocol::CHILD_MAX_FRAME_LEN;
use super::protocol::{
    self, BrokerCall, Event, FromChild, Hook, Open, Opened, PipeStatus, SentNames, SeriesDelta,
    ToChild, View, ViewBroker, ViewRow,
};
use super::proxy::{FoldView, Pending};
use super::supervisor::{INBOX_BYTES_MAX, INBOX_FRAMES_MAX, Sent};
use super::*;

/// A strategy over the pipe trades as the same one mounted directly, over a whole run on a stepped core.
#[path = "remote_strategy_tests/whole_run.rs"]
mod whole_run;

/// A sandboxed mount starts warm as an in-process one does, on a real live core.
#[path = "remote_strategy_tests/warm_start.rs"]
mod warm_start;

/// The age a held reply the `placer` mounts are constructed with may reach and still be applied
/// (`RemoteSpec::held_reply_max_age`): short, so a test waits it out.
const MAX_AGE: Duration = Duration::from_millis(300);

/// The build both ends state here (the binary hands in `vike_buildinfo::summary`; a library links none).
const BUILD: &str = "git 0123abcd clean, built 2026-11-19T00:00:00Z, rustc 1.0.0, test";

/// The `LiveBroker` the core builds per hook, empty but for what a test sets.
fn ctx(position: f64, now: i64) -> LiveBrokerState {
    let mut b = LiveBrokerState::default();
    b.price = 100.0;
    b.equity = 1_000.0;
    b.now = now;
    b.set_position(position, 101.5);
    b.set_quote_rate(1.0);
    b.set_grid(0.001, 0.1, 0.0, 0.0);
    b
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close, close, close, close, 1.0)
}

/// The first event the supervisor sends a child with `ctx`'s read side (every name, the whole history), as the child
/// reads it off the frame.
fn first_event(ctx: &LiveBroker) -> Event {
    framed(Sent::default().event(1, Hook::Start, Some(&FoldView::capture(ctx)), 0, None))
}

/// `event` as the child reads it off the frame.
fn framed(event: Event) -> Event {
    let wire = frame(&ToChild::Event(Box::new(event)));
    let ToChild::Event(event) = child_pipe::read_message(&mut wire.as_slice()).expect("an event")
    else {
        panic!("not an event")
    };
    *event
}

/// A child's broker that took in [`first_event`] of `ctx`.
fn first_child(ctx: &LiveBroker) -> ViewBroker {
    let mut child = ViewBroker::default();
    child.receive(first_event(ctx)).expect("the first event fits");
    child
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

/// The order id `n`.
fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("not zero")
}

/// The label the core's broker buffered its `k`-th order under (`vike_core`'s `BufferedSubmit::label`): text for
/// people, read here only to tell a test's orders apart.
fn label(applied: &LiveBrokerState, k: usize) -> &str {
    applied.submissions[k].label.as_str()
}

/// What a test strategy may say ([`say`]), by place; `event:<n>` is said as `n` past them.
const WORDS: [&str; 6] =
    ["?", "fill", "status:active", "status:reducing", "status:halted", "taken"];

/// The value of a forecast that carries words ([`say`]), which no other test forecast has.
const SAID: f64 = -7.0;

/// A test strategy's one channel back that is no order and mints no id: a forecast whose horizon carries the
/// words it heard, by their place in [`WORDS`] (a forecast names its symbol by id, so no text crosses with it).
fn say(b: &mut ViewBroker, words: &str) {
    let place = match words.strip_prefix("event:") {
        Some(n) => WORDS.len() + n.parse::<usize>().expect("an order id"),
        None => WORDS.iter().position(|w| *w == words).unwrap_or(0),
    };
    let horizon = 1 + i64::try_from(place).expect("a small place");
    b.publish_forecast(
        SymbolId::OWN,
        vike_model::Forecast::new(SAID, horizon, None).expect("a forecast"),
    );
}

/// What a test strategy said ([`say`]) in a reply the core's broker took, in order.
fn said(applied: &LiveBrokerState) -> Vec<String> {
    let words = |place: usize| {
        WORDS.get(place).map_or_else(|| format!("event:{}", place - WORDS.len()), |w| w.to_string())
    };
    let place = |f: &vike_model::Forecast| usize::try_from(f.horizon_ms() - 1).expect("a place");
    applied
        .forecasts
        .iter()
        .filter(|(_, f)| f.value() == SAID)
        .map(|(_, f)| words(place(f)))
        .collect()
}

/// Every read the child answers is the one the core's `LiveBroker` answers, by id: for the own symbol, a
/// declared leg and an id past the universe, on an undeclared and on a declared mount (the NaN of a declared
/// row included), the universe itself and the mount-wide status too.
#[test]
fn the_child_reads_what_the_core_broker_reads() {
    let mut undeclared = ctx(2.0, 7);
    undeclared.set_universe_names(&["BTCUSDT"]);
    let mut undeclared = LiveBroker::new(&mut undeclared);
    undeclared.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0)]);
    undeclared.index = 1;
    let mut declared = ctx(2.0, 7);
    let fx = vike_model::MarketDayKind::FxWeek;
    declared.set_universe_markets(&["BTCUSDT", "ETHUSDT"], &[vike_model::MarketDayKind::Utc, fx]);
    let mut declared = LiveBroker::new(&mut declared);
    declared.bar_views = vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), BarHistory::from(vec![bar(1, 99.0)])),
        (vike_marketdata::Symbol::new("ETHUSDT"), BarHistory::from(vec![bar(1, 5.0), bar(2, 6.0)])),
    ];
    declared.positions = vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), 3.0),
        (vike_marketdata::Symbol::new("ETHUSDT"), -1.0),
    ];
    declared.prices = vec![(vike_marketdata::Symbol::new("ETHUSDT"), 6.0)];
    let cv = vike_model::ContractValue::default();
    declared.leg_values = Some(Arc::from(vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), cv, None, None),
        (
            vike_marketdata::Symbol::new("ETHUSDT"),
            cv,
            None,
            Some(vike_model::StreamDelay::RealTime),
        ),
    ]));
    // its own account halted, its leg's another account's: an id past the universe reads the own route's
    let (halted, reducing) = two_statuses();
    declared.trading_status = two_routes(halted, reducing).trading_status;
    // a cap of 3 and a 25% initial margin: the ceiling reads 3 and 4
    declared.set_leverage_inputs(Some(3.0), Some(0.25));
    for core in [&undeclared, &declared] {
        let child = first_child(core);
        for s in (0..4).map(SymbolId::from_u32) {
            assert!(
                same(OrderBroker::position(&child, s), OrderBroker::position(core, s)),
                "{s:?}"
            );
            assert!(same(child.price(s), core.price(s)), "price {s:?}");
            assert!(same(child.average_price(s), core.average_price(s)), "avg {s:?}");
            assert_eq!(child.data_delay(s), core.data_delay(s), "delay {s:?}");
            assert_eq!(child.instrument_grid(s), core.instrument_grid(s), "grid {s:?}");
            assert_eq!(child.contract_value(s), core.contract_value(s), "value {s:?}");
            assert_eq!(child.market_day(s), core.market_day(s), "market day {s:?}");
            assert_eq!(child.bars(s), core.bars(s), "bars {s:?}");
            assert_eq!(child.trading_status(Some(s)), core.trading_status(Some(s)), "status {s:?}");
            assert_eq!(child.symbol_name(s), core.symbol_name(s), "name {s:?}");
        }
        assert_eq!(child.trading_status(None), core.trading_status(None), "the mount-wide status");
        assert_eq!(child.symbols(), core.symbols(), "the universe");
        assert_eq!((child.equity(), child.index(), child.now()), (1_000.0, core.index, 7));
        assert_eq!(child.leverage_ceiling(), core.leverage_ceiling(), "the leverage ceiling");
    }
    assert_eq!(declared.market_day(SymbolId::from_u32(1)), fx, "the leg's market crosses");
}

/// A rebalance's legs as a strategy asks one: its own symbol and the leg after it.
const REBALANCE_LEGS: [(SymbolId, f64); 2] = [(SymbolId::OWN, 0.4), (SymbolId::from_u32(1), -0.25)];

/// A rebalance's own buffer and smallest order.
const REBALANCE_OPTIONS: RebalanceOptions =
    RebalanceOptions { buffer: Some(0.01), min_order: 0.001 };

/// A strategy's REBALANCE (decision 0312) crosses the pipe whole: the child's broker records it as its own call
/// under the id it answers, the frame keeps every leg bit for bit (a NaN weight included, which the core's law
/// refuses in its words), and the core's replay buffers it on the mount's `LiveBroker` as the strategy's own verb,
/// each leg the universe's symbol of its id, under that id, which its drain judges.
#[test]
fn a_rebalance_crosses_the_pipe_and_reaches_the_cores_broker_whole() {
    let mut legs = REBALANCE_LEGS;
    legs[1].1 = f64::NAN;
    let mut child = ViewBroker::default();
    let minted = child.rebalance("rb", &legs, REBALANCE_OPTIONS);
    assert_eq!(minted, id(1));
    let calls = std::mem::take(&mut child.calls);
    let mut wire = Vec::new();
    child_pipe::write_message(&mut wire, &FromChild::Reply { sequence: 3, calls }).unwrap();
    let FromChild::Reply { calls, .. } = child_pipe::read_message(&mut wire.as_slice()).unwrap()
    else {
        panic!("not the reply")
    };
    let mut state = ctx(0.0, 0);
    state.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    protocol::apply_reply(calls, &mut LiveBroker::new(&mut state)).expect("the core takes it");
    let [buffered] = state.submissions.as_slice() else {
        panic!("one buffered verb, not {}", state.submissions.len())
    };
    let got = buffered.rebalance.as_deref().expect("the core buffered the rebalance");
    let got_legs: Vec<_> =
        got.legs.iter().map(|l| (l.leg.to_string(), l.weight.to_bits())).collect();
    let want =
        [("BTCUSDT".to_string(), 0.4f64.to_bits()), ("ETHUSDT".to_string(), f64::NAN.to_bits())];
    assert_eq!(got_legs, want, "each leg the universe's symbol of its id, its weight bit for bit");
    assert_eq!((got.label.as_str(), got.options), ("rb", REBALANCE_OPTIONS));
    assert_eq!(got.id, Some(minted), "the core's broker stamped the child's id");
}

/// Terms with every field set: a `gtd` lifetime, its expiry and a release.
const TERMS: OrderTerms =
    OrderTerms { time_in_force: TimeInForce::Gtd, gtd_expiry: Some(60_000), release: Some(5_000) };

/// A strategy's order on TERMS (`OrderBroker::place_on_terms`) crosses the pipe whole: the child's broker records the
/// verb itself under the id it answers (the seam's default would cross it as a `place` or a `deny`, its terms lost),
/// the frame keeps every term, and the core's replay makes it through the core's own `place_on_terms` under that id.
/// Today that is the seam's default (A5 overrides it): plain terms buffer as the place they are, any other is
/// refused by name.
#[test]
fn a_termed_order_crosses_the_pipe_with_its_terms() {
    let limit = OrderPlacement::Limit { price: 99.5 };
    let mut child = ViewBroker::default();
    let plain = OrderTerms::default();
    let first = child.place_on_terms(SymbolId::OWN, "plain", 1, 0.5, limit, false, plain);
    let second = child.place_on_terms(SymbolId::OWN, "termed", -1, 0.25, limit, true, TERMS);
    assert_eq!((first, second), (id(1), id(2)));
    let want = vec![
        BrokerCall::PlaceOnTerms {
            id: first,
            symbol: 0,
            label: "plain".into(),
            side: 1,
            qty: 0.5,
            order: limit,
            reduce_only: false,
            terms: plain,
        },
        BrokerCall::PlaceOnTerms {
            id: second,
            symbol: 0,
            label: "termed".into(),
            side: -1,
            qty: 0.25,
            order: limit,
            reduce_only: true,
            terms: TERMS,
        },
    ];
    let calls = std::mem::take(&mut child.calls);
    assert_eq!(calls, want, "the child records the verb with its terms");
    let wire = frame(&FromChild::Reply { sequence: 3, calls });
    let FromChild::Reply { calls, .. } = child_pipe::read_message(&mut wire.as_slice()).unwrap()
    else {
        panic!("not the reply")
    };
    assert_eq!(calls, want, "every term reads back");
    let mut state = ctx(0.0, 0);
    state.set_universe_names(&["BTCUSDT"]);
    protocol::apply_reply(calls, &mut LiveBroker::new(&mut state)).expect("the core takes it");
    let [placed, refused] = state.submissions.as_slice() else {
        panic!("two buffered verbs, not {}", state.submissions.len())
    };
    assert_eq!((placed.id, refused.id), (Some(first), Some(second)), "under the child's ids");
    assert_eq!((placed.side, placed.price), (1, Some(99.5)), "plain terms are the place itself");
    assert!(placed.terms.as_ref().is_none_or(|t| t.refused.is_none()), "plain terms are placed");
    let why = vike_model::RefusalOrderTerms::LifetimeOffEngine { tif: TimeInForce::Gtd };
    let got = refused.terms.as_ref().and_then(|t| t.refused);
    assert_eq!(got, Some(why.error_code()), "a core that works no lifetime refuses it by name");
}

/// Each broker call crosses as its variant's INDEX (`codes`), its place in the declaration: a call goes LAST, so no
/// call's code ever moves. The match names every call with no `_` arm, so a new one does not compile until it is
/// pinned here, and [`every_message`] holds one of each.
#[test]
fn the_call_codes_keep_their_order() {
    let code = |call: &BrokerCall| -> u8 {
        match call {
            BrokerCall::Place { .. } => 0,
            BrokerCall::PlaceGroup { .. } => 1,
            BrokerCall::Modify { .. } => 2,
            BrokerCall::Cancel { .. } => 3,
            BrokerCall::Deny { .. } => 4,
            BrokerCall::PublishForecast { .. } => 5,
            BrokerCall::Rebalance { .. } => 6,
            BrokerCall::PlaceOnTerms { .. } => 7,
        }
    };
    let mut seen = std::collections::BTreeSet::new();
    for message in every_message().1 {
        let FromChild::Reply { calls, .. } = message else { continue };
        for call in &calls {
            let bytes = rmp_serde::to_vec(call).expect("a call");
            // a one-entry map (0x81) from the index, a positive fixint, to the payload
            assert_eq!(bytes[..2], [0x81, code(call)], "{call:?}");
            seen.insert(code(call));
        }
    }
    assert_eq!(seen.into_iter().collect::<Vec<u8>>(), (0..=7).collect::<Vec<u8>>(), "one of each");
}

/// The child's door answers the core's universe by name; a name the mount does not trade gets its own id outside the
/// universe, the same at every ask, said at `warn!` (the child's stderr, which the daemon logs) at its first ask,
/// never silently. A forecast on it is refused in the child (decision 0318), in words naming its text, and nothing
/// crosses; the pipe carries an id alone, so if one still reached the supervisor the core hears the untraded sentinel
/// and refuses it too, naming it "an untraded symbol".
#[tracing_test::traced_test]
#[test]
fn the_childs_door_says_a_name_the_mount_does_not_trade() {
    const OTHER: &str = "A_COMPLETELY_DIFFERENT_SYMBOL";
    let mut core = ctx(0.0, 0);
    core.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    let mut child = first_child(&LiveBroker::new(&mut core));
    assert_eq!(child.symbol(""), Some(SymbolId::OWN));
    assert_eq!(child.symbol("ETHUSDT"), Some(SymbolId::from_u32(1)));
    assert!(!logs_contain("does not trade"), "a traded name is said nowhere");
    let other = child.symbol(OTHER).expect("its own id outside the universe");
    assert!(other.index() >= 2 && other != SymbolId::UNTRADED, "{other:?}");
    assert_eq!(child.symbol(OTHER), Some(other), "the same id at every ask");
    assert!(logs_contain(OTHER), "the untraded name is said");
    assert!(logs_contain("does not trade"));
    let forecast = vike_model::Forecast::new(0.5, 60_000, None).unwrap();
    child.publish_forecast(other, forecast);
    assert!(child.calls.is_empty(), "the child refuses it: nothing crosses");
    assert!(logs_contain(&format!(
        "{OTHER} is not in this strategy's symbols(); declare it to forecast it"
    )));
    let call = BrokerCall::PublishForecast { symbol: other.get(), forecast };
    // the core says it under its own target, which `traced_test`'s filter (this crate's) does not hear
    let (applied, said) =
        vike_log::capture::captured(|| call.apply(&mut LiveBroker::new(&mut core)));
    applied.expect("a forecast mints nothing");
    assert!(core.forecasts.is_empty(), "the core refuses one that crossed anyway");
    let refusal =
        "an untraded symbol is not in this strategy's symbols(); declare it to forecast it";
    assert!(said.iter().any(|e| e.message == refusal), "{said:?}");
}

/// The frame keeps every bit, a NaN included (JSON would have written `null`).
#[test]
fn a_frame_keeps_a_nan_and_every_kind_of_call() {
    let calls = vec![
        BrokerCall::Place {
            id: id(1),
            symbol: 0,
            label: "bid".into(),
            side: 1,
            qty: f64::NAN,
            order: OrderPlacement::StopLimit { trigger: 1.0, limit: 2.0 },
            reduce_only: true,
        },
        BrokerCall::Modify { order: id(1), new_qty: None, new_price: Some(3.0), new_trigger: None },
        BrokerCall::Cancel { order: id(2) },
        BrokerCall::PublishForecast {
            symbol: 1,
            forecast: vike_model::Forecast::new(-0.25, 60_000, Some(0.75)).unwrap(),
        },
    ];
    let mut wire = Vec::new();
    child_pipe::write_message(&mut wire, &FromChild::Reply { sequence: 9, calls: calls.clone() })
        .unwrap();
    let back: FromChild = child_pipe::read_message(&mut wire.as_slice()).unwrap();
    let FromChild::Reply { sequence: 9, calls: got } = back else { panic!("not the reply") };
    let BrokerCall::Place { qty, .. } = &got[0] else { panic!("not the place") };
    assert!(qty.is_nan());
    assert_eq!(got[1..], calls[1..]);
    let mut event = first_event(&LiveBroker::new(&mut ctx(0.0, 0)));
    event.view.as_mut().expect("a view").rows[0].average_price = f64::NAN;
    let mut child = ViewBroker::default();
    child.receive(framed(event)).expect("the event fits");
    assert!(child.average_price(SymbolId::OWN).is_nan());
}

/// A history is sent once: the new bars only, the last bar again when it re-closed, the whole series when
/// it was replaced, and nothing when nothing changed.
#[test]
fn a_history_is_sent_as_its_change() {
    let s = vec![bar(1, 1.0), bar(2, 2.0), bar(3, 3.0)];
    let names = &mut SentNames::default();
    let sent = (2, bar(2, 2.0));
    assert_eq!(SeriesDelta::between(0, Some(&sent), &s, names).unwrap().from, 2);
    assert!(SeriesDelta::between(0, Some(&(3, bar(3, 3.0))), &s, names).is_none());
    let reclosed = (3, bar(3, 2.5));
    assert_eq!(SeriesDelta::between(0, Some(&reclosed), &s, names).unwrap().from, 2);
    let replaced = (2, bar(9, 9.0));
    assert_eq!(SeriesDelta::between(0, Some(&replaced), &s, names).unwrap().from, 0);
    assert!(SeriesDelta::between(0, None, &[], names).is_none());
    let shrunk = SeriesDelta::between(0, Some(&(5, bar(5, 5.0))), &[], names).unwrap();
    assert_eq!((shrunk.from, shrunk.bars.len()), (0, 0));
}

/// A series whose bars share one symbol crosses it as one number and no list; bars that differ cross one number each;
/// no bar crosses its text, and the child puts every bar's symbol back as it was.
#[test]
fn a_series_crosses_its_shared_symbol_once_and_a_mixed_one_per_bar() {
    use vike_model::InputId;
    let with = |symbol: Option<&str>, ts: i64| Bar {
        symbol: symbol.map(vike_marketdata::Symbol::new),
        ..bar(ts, 1.0)
    };
    let shared = vec![with(Some("BTCUSDT"), 1), with(Some("BTCUSDT"), 2)];
    let mixed = vec![with(Some("BTCUSDT"), 1), with(None, 2), with(Some("ETHUSDT"), 3)];
    let mut names = SentNames::default();
    let one = SeriesDelta::between(0, None, &shared, &mut names).expect("a change");
    assert_eq!((one.symbol, one.symbols.len()), (Some(0), 0));
    let each = SeriesDelta::between(1, None, &mixed, &mut names).expect("a change");
    assert_eq!((each.symbol, each.symbols.as_slice()), (None, [Some(0), None, Some(1)].as_slice()));
    assert!(
        one.bars.iter().chain(&each.bars).all(|b| b.symbol.is_none()),
        "a bar crossed its text"
    );
    let declared = ["4h", "1d"].map(String::from);
    let mut child = ViewBroker::for_mount(Some(vike_marketdata::Symbol::new("BTCUSDT")), &declared);
    child.learn(names.fresh());
    let mut view = first_event(&LiveBroker::new(&mut ctx(0.0, 0))).view.expect("a view");
    (view.universe, view.bars, view.inputs) = (None, Vec::new(), vec![one, each]);
    child.absorb(view).expect("the view fits");
    assert_eq!(child.input_bars(InputId::nth(0)), shared);
    assert_eq!(child.input_bars(InputId::nth(1)), mixed);
}

/// A broker on a DECLARED mount (legs `A` and `B`), dispatched on `leg`'s series, as the core lends it:
/// the broker's own `bars` is a lend of that leg's row's history.
fn leg_context(legs: &[(&str, BarHistory)], leg: usize) -> LiveBrokerState {
    let mut c = ctx(0.0, 0);
    c.bar_views = legs.iter().map(|(n, s)| (vike_marketdata::Symbol::new(n), s.clone())).collect();
    c.bars = legs[leg].1.clone();
    c
}

/// Quotes, marks and flow conflate per stream; books per stream too, on a declared mount per LEG (the
/// series the book dispatched on), and not when that leg is not known; a bar never does.
#[test]
fn only_the_market_streams_conflate() {
    let quote = |symbol: &str| {
        Hook::TickQuote(vike_marketdata::TickQuote {
            timestamp: 0,
            local_timestamp: 0,
            bid: 1.0,
            ask: 2.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        })
    };
    let plain = FoldView::capture(&LiveBroker::new(&mut ctx(0.0, 0)));
    let pending = |hook: Hook, view: &FoldView| Pending { hook, view: Some(view.clone()) };
    assert!(pending(quote("A"), &plain).conflates_with(&quote("A"), Some(&plain)));
    assert!(!pending(quote("A"), &plain).conflates_with(&quote("B"), Some(&plain)));
    let book = || Hook::OrderBook(Arc::new(vike_marketdata::L2Book::new(0.1)));
    assert!(pending(book(), &plain).conflates_with(&book(), Some(&plain)));
    let legs =
        [("A", BarHistory::from(vec![bar(1, 1.0)])), ("B", BarHistory::from(vec![bar(1, 2.0)]))];
    let (a, b) = (
        FoldView::capture(&LiveBroker::new(&mut leg_context(&legs, 0))),
        FoldView::capture(&LiveBroker::new(&mut leg_context(&legs, 1))),
    );
    assert_eq!((a.dispatched, b.dispatched), (Some(0), Some(1)));
    assert!(pending(book(), &a).conflates_with(&book(), Some(&a)), "leg A's newer book wins");
    assert!(
        !pending(book(), &a).conflates_with(&book(), Some(&b)),
        "leg B's book is another stream"
    );
    let mut unknown = leg_context(&legs, 0);
    let mut unknown = LiveBroker::new(&mut unknown);
    unknown.bars = BarHistory::default();
    let unknown = FoldView::capture(&unknown);
    assert!(!pending(book(), &unknown).conflates_with(&book(), Some(&unknown)), "no leg: queued");
    let bar_hook = |ts| Hook::Bar(bar(ts, 1.0));
    assert!(!pending(bar_hook(1), &plain).conflates_with(&bar_hook(2), Some(&plain)));
}

/// While the child is busy, a declared mount's books conflate per leg, the latest of each leg winning: the
/// child hears the book in flight, then the newest of each leg in the order their newest arrived.
#[test]
fn while_the_child_is_busy_the_latest_book_of_each_leg_wins() {
    struct Slow(
        Arc<std::sync::Mutex<Vec<i64>>>,
        Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
    );
    impl Strategy<ViewBroker> for Slow {
        fn on_l2_book(&mut self, _b: &mut ViewBroker, book: &vike_marketdata::L2Book) {
            let heard = {
                let mut h = self.0.lock().unwrap();
                h.push(book.best_bid().map_or(0, |l| l.price as i64));
                h.len()
            };
            if heard == 1 {
                // Busy until the test has queued the later books (it drops the sender), not for a fixed 300 ms
                // a stalled test thread could outlast; the supervisor's `HOOK_DEADLINE` still bounds the hook.
                let _ = self.1.lock().unwrap().recv();
            }
        }
    }
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = Arc::clone(&heard);
    let (release, busy) = std::sync::mpsc::channel::<()>();
    let busy = Arc::new(std::sync::Mutex::new(busy));
    let launcher: Launcher = Box::new(move || {
        let (child_in, to_child) = std::io::pipe()?;
        let (from_child, child_out) = std::io::pipe()?;
        let (log, busy) = (Arc::clone(&log), Arc::clone(&busy));
        std::thread::spawn(move || {
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((Slow(log, busy), None)));
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    });
    let (mut proxy, _remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let legs =
        [("A", BarHistory::from(vec![bar(1, 1.0)])), ("B", BarHistory::from(vec![bar(1, 2.0)]))];
    let book_at = |bid: f64| {
        let mut b = vike_marketdata::L2Book::new(1.0);
        b.apply_snapshot(
            1,
            &[vike_marketdata::L2BookLevel::new(bid, 1.0)],
            &[vike_marketdata::L2BookLevel::new(bid + 1.0, 1.0)],
        );
        b
    };
    proxy.on_l2_book(&mut LiveBroker::new(&mut leg_context(&legs, 0)), &book_at(100.0));
    until("the first book in flight", || heard.lock().unwrap().len() == 1);
    for (leg, bid) in [(0, 101.0), (0, 102.0), (1, 201.0), (0, 103.0)] {
        proxy.on_l2_book(&mut LiveBroker::new(&mut leg_context(&legs, leg)), &book_at(bid));
    }
    drop(release);
    until("the latest of each leg", || heard.lock().unwrap().len() == 3);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(*heard.lock().unwrap(), vec![100, 201, 103]);
}

/// One run of the proxy's book flood: a sandboxed mount whose child holds its first book until released, so each later
/// book waits in the queue and conflates the one before it (all of its cost on the calling thread, the core's fold
/// thread), handed `hooks` books of 1000 levels a side, each `lent` by the core's book lane
/// (`LiveBroker::lending_l2_book`) or not. Returns how many hooks copied the book. Short: the child must answer its
/// held hook within `HOOK_DEADLINE`.
fn proxy_flood(lent: bool, hooks: usize) -> usize {
    struct Holds(Arc<Mutex<std::sync::mpsc::Receiver<()>>>, Arc<AtomicUsize>);
    impl Strategy<ViewBroker> for Holds {
        fn on_l2_book(&mut self, _b: &mut ViewBroker, _book: &vike_marketdata::L2Book) {
            if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = self.0.lock().unwrap().recv();
            }
        }
    }
    let heard = Arc::new(AtomicUsize::new(0));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Arc::new(Mutex::new(held));
    let (log, hold) = (Arc::clone(&heard), Arc::clone(&held));
    let launcher: Launcher = Box::new(move || {
        let (child_in, to_child) = std::io::pipe()?;
        let (from_child, child_out) = std::io::pipe()?;
        let (log, hold) = (Arc::clone(&log), Arc::clone(&hold));
        std::thread::spawn(move || {
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((Holds(hold, log), None)));
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    });
    let (mut proxy, _remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let standing = Arc::new(book(91_234.5, 1000));
    let mut deliver = |standing: &Arc<vike_marketdata::L2Book>| {
        let mut state = ctx(0.0, 0);
        let mut broker = LiveBroker::new(&mut state);
        if lent {
            LiveBroker::lending_l2_book(standing, || proxy.on_l2_book(&mut broker, standing));
        } else {
            proxy.on_l2_book(&mut broker, standing);
        }
    };
    deliver(&standing);
    until("the first book in the child", || heard.load(Ordering::SeqCst) == 1);
    let mut copies = 0;
    for _ in 0..hooks {
        deliver(&standing);
        // the queue holds the lent `Arc` itself (a count of 2 with this one) or a copy of its own (1)
        copies += usize::from(Arc::strong_count(&standing) == 1);
    }
    drop(release);
    copies
}

/// **A book the core's lane lends is queued by its `Arc`**: the fold thread copies no level of it. A book the lane did
/// not lend is copied, as before.
#[test]
fn a_lent_book_is_queued_by_its_arc_and_an_unlent_one_is_copied() {
    assert_eq!(proxy_flood(true, 3), 0, "a lent book is queued by refcount");
    assert_eq!(proxy_flood(false, 3), 3, "a book the lane did not lend is copied");
}

/// The proxy flood's length (inside `HOOK_DEADLINE`). A lane runs each flood test and [`proxy_book_flood_setup`] under
/// `perf stat` and an allocation counter, and divides the difference by this: the per-hook cost.
const PROXY_FLOOD_HOOKS: usize = 2_000;

/// **The proxy's book flood, each book copied** (main's path): what each `on_l2_book` costs the fold thread. A
/// measurement, not a contract: `cargo test -p vike-tradehub-core --release --lib proxy_book_flood -- --ignored`.
#[test]
#[ignore = "a measurement (the proxy's book flood), run by hand on a lane"]
fn proxy_book_flood_copied() {
    let started = Instant::now();
    let copies = proxy_flood(false, PROXY_FLOOD_HOOKS);
    let ns = started.elapsed().as_nanos() / PROXY_FLOOD_HOOKS as u128;
    println!(
        "proxy_book_flood mode=copied hooks={PROXY_FLOOD_HOOKS} copies={copies} ns_per_hook={ns}"
    );
    assert_eq!(copies, PROXY_FLOOD_HOOKS);
}

/// **The proxy's book flood, each book lent by its `Arc`**: no level is copied.
#[test]
#[ignore = "a measurement (the proxy's book flood), run by hand on a lane"]
fn proxy_book_flood_lent() {
    let started = Instant::now();
    let copies = proxy_flood(true, PROXY_FLOOD_HOOKS);
    let ns = started.elapsed().as_nanos() / PROXY_FLOOD_HOOKS as u128;
    println!(
        "proxy_book_flood mode=lent hooks={PROXY_FLOOD_HOOKS} copies={copies} ns_per_hook={ns}"
    );
    assert_eq!(copies, 0);
}

/// The proxy flood's setup alone (the open and the held first book): the baseline a lane subtracts.
#[test]
#[ignore = "a measurement (the proxy's book flood), run by hand on a lane"]
fn proxy_book_flood_setup() {
    assert_eq!(proxy_flood(true, 0), 0);
}

/// An id the test mounts do not trade: past their own, the one symbol they have.
const STRAY: SymbolId = SymbolId::from_u32(1);

/// What the test child does.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// On a bar, rest a bid sized by the history it holds; on a fill, pull the order it names.
    Quote,
    /// On a bar, take longer than the hook deadline.
    Hang,
    /// On a bar, order a symbol the mount does not trade.
    Stray,
    /// On a bar, panic.
    Panic,
    /// On a bar, place under id 1 000, far past the next id the child's broker mints (a forged frame).
    Skip,
}

struct Probe {
    mode: Mode,
    fills: u64,
}

impl Strategy<ViewBroker> for Probe {
    fn warmup(&self) -> usize {
        2
    }
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        match self.mode {
            Mode::Quote => {
                let size = b.bars(SymbolId::OWN).len() as f64;
                let order = OrderPlacement::Limit { price: bar.close - 1.0 };
                b.place(SymbolId::OWN, "bid", 1, size, order, false);
            }
            Mode::Hang => std::thread::sleep(HOOK_DEADLINE + Duration::from_millis(500)),
            Mode::Stray => {
                b.place(STRAY, "", 1, 1.0, OrderPlacement::Market, false);
            }
            Mode::Panic => panic!("the test strategy panics on a bar"),
            Mode::Skip => b.calls.push(BrokerCall::Place {
                id: id(1_000),
                symbol: SymbolId::OWN.get(),
                label: "skip".into(),
                side: 1,
                qty: 1.0,
                order: OrderPlacement::Market,
                reduce_only: false,
            }),
        }
    }
    /// Says it heard a fill ([`say`]) and pulls the order the fill names.
    fn on_fill(&mut self, b: &mut ViewBroker, fill: &vike_model::Fill) {
        self.fills += 1;
        say(b, "fill");
        if let Some(order) = fill.order_strategy_id {
            b.cancel(order);
        }
    }
    /// Says the status it heard.
    fn on_trading_status(&mut self, b: &mut ViewBroker, status: &vike_model::TradingStatus) {
        if self.mode == Mode::Quote {
            say(b, &format!("status:{}", status.state().word()));
        }
    }
    /// Says the order event it heard, by the order's id, then `taken` when it is a rejection as one whose id the core
    /// took (`RefusalTradehubCoreSandbox::IdTaken`).
    fn on_order_event(&mut self, b: &mut ViewBroker, event: &vike_model::OrderEvent) {
        if self.mode == Mode::Quote {
            let order = event.order_strategy_id.map_or(0, OrderStrategyId::get);
            say(b, &format!("event:{order}"));
            let taken = RefusalTradehubCoreSandbox::IdTaken.error_code().id;
            if let vike_model::OrderEventKind::Rejected { error, .. } = &event.kind
                && error.get().is_some_and(|e| e.id == taken)
            {
                say(b, "taken");
            }
        }
    }
    fn save_state(&self) -> Option<StrategyState> {
        Some(fills_state(self.fills))
    }
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        self.fills = state.to_json_value().ok().and_then(|s| s["fills"].as_u64()).unwrap_or(0);
        Ok(())
    }
}

/// The state the probe saves after `fills` fills.
fn fills_state(fills: u64) -> StrategyState {
    StrategyState::from_json_value(&serde_json::json!({ "fills": fills }))
}

struct ThreadChild;

impl SandboxChild for ThreadChild {
    fn kill(&mut self) {}
    fn wait(&mut self) -> ChildExit {
        ChildExit::Said("a test thread".to_string())
    }
}

thread_local! {
    /// Whether the launchers made on THIS test thread hand their children a shared ring ([`over_the_ring`]): read
    /// where a launcher is made, on the test's thread, never where it runs (the supervisor's).
    static RING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `tests` again with every launcher made meanwhile on this thread handing its child a shared ring: the same
/// assertions over the ring's transport.
fn over_the_ring(tests: &[fn()]) {
    RING.with(|ring| ring.set(true));
    for test in tests {
        test();
    }
    RING.with(|ring| ring.set(false));
}

/// Whether the launcher being made hands its children a shared ring ([`RING`]).
fn ringed() -> bool {
    RING.with(std::cell::Cell::get)
}

/// A child started on a thread, `run` over its two pipes (its stdin, its stdout) and, with `ring`, the child's end of a
/// fresh shared ring whose host end the supervisor gets: what every launcher of these tests returns.
fn thread_child(
    ring: bool,
    run: impl FnOnce(std::io::PipeReader, std::io::PipeWriter, Option<vike_ring_shm::RingShmChild>)
    + Send
    + 'static,
) -> std::io::Result<Launched> {
    let (child_in, to_child) = std::io::pipe()?;
    let (from_child, child_out) = std::io::pipe()?;
    let host = ring.then(vike_ring_shm::RingShmHost::create).transpose()?;
    let child =
        host.as_ref().map(|host| vike_ring_shm::RingShmChild::attach(host.file())).transpose()?;
    std::thread::spawn(move || run(child_in, child_out, child));
    Ok(Launched {
        child: Box::new(ThreadChild),
        to_child: Box::new(to_child),
        from_child: Box::new(from_child),
        reasons: None,
        ring: host,
    })
}

/// A launcher whose child is [`serve`] on a thread; the `n`th start (0-based) runs `mode(n)`.
fn thread_launcher(
    mode: impl Fn(usize) -> Mode + Send + Sync + 'static,
) -> (Launcher, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let mode = mode(counter.fetch_add(1, Ordering::SeqCst));
        thread_child(ring, move |child_in, child_out, ring| {
            let _ =
                serve(child_in, child_out, BUILD, ring, |_| Ok((Probe { mode, fills: 0 }, None)));
        })
    });
    (launcher, starts)
}

fn spec() -> RemoteSpec {
    RemoteSpec {
        file: "trend/probe.rs".into(),
        sha256: "00".into(),
        params: String::new(),
        facts: vike_model::params::MountFacts {
            symbol: Some(vike_marketdata::Symbol::new("BTCUSDT")),
            venue: Some(Venue::Sim),
            interval: vike_marketdata::interval::BarInterval::from_word("1m"),
            ..Default::default()
        },
        controller_id: None,
        build: BUILD.into(),
        held_reply_max_age: std::time::Duration::from_millis(
            vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs(),
        ),
    }
}

type Lane = tokio::sync::mpsc::Receiver<vike_execution::Ingest>;

fn open(
    mode: impl Fn(usize) -> Mode + Send + Sync + 'static,
) -> (RemoteStrategy, RemoteHandle, Lane, Arc<AtomicUsize>) {
    let (launcher, starts) = thread_launcher(mode);
    let (proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("the strategy opens");
    let (lane, rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    (proxy, handle, rx, starts)
}

/// The intents of the next reply the core is handed, within `wait`, not yet applied.
fn next_intents(rx: &mut Lane, wait: Duration) -> Option<Box<vike_core::MountReplyIntents>> {
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        match rx.try_recv() {
            Ok(vike_execution::Ingest::MountReply(reply)) => {
                assert_eq!(reply.mount_id.name(), "sim__BTCUSDT__1m");
                return Some(reply.apply.downcast::<vike_core::MountReplyIntents>().unwrap());
            }
            Ok(other) => panic!("not a reply: {other:?}"),
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    None
}

/// The next reply the core is handed, applied to a fresh broker of the mount, within `wait`.
fn next_reply(rx: &mut Lane, wait: Duration) -> Option<LiveBrokerState> {
    let intents = next_intents(rx, wait)?;
    let mut b = ctx(0.0, 0);
    (intents.write)(&mut LiveBroker::new(&mut b));
    (intents.applied)();
    Some(b)
}

/// The next reply the core is handed, within `wait`, as the id it spends the mount's counter through, asserted to apply
/// nothing else: what a reply the core never took tells it (`Supervisor::spend_at_core`).
fn next_spend(rx: &mut Lane, wait: Duration) -> Option<OrderStrategyId> {
    next_reply(rx, wait).map(|b| spent(&b))
}

/// The id a reply applied as `b` spent the mount's counter through, asserted to have applied nothing else.
fn spent(b: &LiveBrokerState) -> OrderStrategyId {
    let buffered = [
        b.submissions.len(),
        b.modifications.len(),
        b.cancels.len(),
        b.brackets.len(),
        b.order_lists.len(),
        b.combos.len(),
        b.order_emulation_arms.len(),
        usize::from(*b.mass_cancel),
        b.forecasts.len(),
    ];
    assert_eq!(buffered, [0; 9], "a spend applies nothing");
    b.ids.last().expect("a spend names its last id")
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A bar reaches the child with its history, and the order it rests comes back to the core as the mount's
/// own buffered intent; the child's declarations answer the core's synchronous reads.
#[test]
fn a_hook_round_trips_as_the_mounts_own_intent() {
    let (mut proxy, handle, mut rx, _) = open(|_| Mode::Quote);
    assert_eq!(proxy.warmup(), 2);
    assert_eq!(handle.status(), RemoteStatus::Running);
    let mut core = ctx(0.0, 1_000);
    let mut core = LiveBroker::new(&mut core);
    core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0), bar(3, 101.0)]);
    core.index = 2;
    proxy.on_bar(&mut core, &bar(3, 101.0));
    assert!(core.submissions.is_empty(), "the proxy buffers nothing on the fold");
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the reply");
    let s = &applied.submissions[0];
    assert_eq!((label(&applied, 0), s.qty, s.price), ("bid", 3.0, Some(100.0)));
    assert!(proxy.hears_order_events(), "the child's declaration, the trait's default");
    // the next bar sends only the new bar: the child sizes off the four it now holds
    core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0), bar(3, 101.0), bar(4, 102.0)]);
    proxy.on_bar(&mut core, &bar(4, 102.0));
    assert_eq!(next_reply(&mut rx, Duration::from_secs(5)).unwrap().submissions[0].qty, 4.0);
}

/// A hook that runs past the deadline is killed and the child restarted; the reply it never sent applies
/// nothing.
#[test]
fn a_hung_hook_is_killed_at_the_deadline() {
    let (mut proxy, handle, mut rx, starts) =
        open(|n| if n == 0 { Mode::Hang } else { Mode::Quote });
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none(), "nothing applied");
    until("the restart to be said", || handle.status() == RemoteStatus::Running);
    // The crash outlives the restart, so a reader polling now still sees it (`MountViewWire::sandbox`).
    assert_eq!(handle.crashes(), 1);
    assert!(handle.last_reason().is_some_and(|why| !why.is_empty()));
}

/// **The core mints no id for the mount while one of its events is in flight, and the next event mints above what it
/// minted** (decision 0313 as amended 2026-12-21, `vike_core::MintGate`): while bar 1's reply travels the core's turn is
/// refused; the reply's apply opens the gate, the core's waiting mint (a rebalance's child) takes the id above the
/// reply's in that apply, and bar 2's reply places above the child: no id is the child's and the core's both.
#[test]
fn a_core_mint_waits_while_the_mounts_event_is_in_flight_and_the_next_reply_mints_above_it() {
    let (mut proxy, handle, mut rx, _) = open(|_| Mode::Quote);
    let gate = handle.mint_gate();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 99.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 1's reply");
    assert!(gate.turn().is_none(), "no core mint while the reply is in flight");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    (intents.write)(&mut core);
    assert_eq!(core.order_ids().last(), Some(id(1)), "the reply's bid");
    assert!(
        gate.waited(),
        "the reply's apply opened the gate: the waiting mint takes its turn in it"
    );
    let child = core.order_ids().mint();
    gate.turn().expect("the turn it waited for").end(Some(child));
    (intents.applied)();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 100.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 2's reply");
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(child);
    (intents.write)(&mut core);
    (intents.applied)();
    let last = core.order_ids().last();
    assert_eq!(label(&state, 0), "bid");
    assert_eq!(last, Some(id(3)), "above the core's child (2): no id shared");
}

/// **What the core delivers after a reply's consequences are told queues behind the hooks queued meanwhile** (the tell
/// `vike_core::MountReplyIntents::write` answers): a fill reaches the core while bar 1's reply travels and queues; the
/// reply's own consequence (its bid's `Accepted`) is heard ahead of it, as in-process, but what the core delivers once
/// the consequences are told (the turn of a rebalance that waited at the mount's gate, in that apply: here its child's
/// `Accepted`) is the core's later news and is heard after the fill, never ahead of it. A write whose core did not wait
/// builds no tell.
#[test]
fn a_delivery_after_a_replys_consequences_queues_behind_the_hooks_queued_meanwhile() {
    let (mut proxy, handle, mut rx, _) = open(|_| Mode::Quote);
    let gate = handle.mint_gate();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 99.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 1's reply");
    assert!(gate.turn().is_none(), "the rebalance's child waits: bar 1's reply is in flight");
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 1.0,
        commission: 0.0,
        timestamp: 2,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: Some(id(7)),
        rebalance_strategy_id: None,
    };
    proxy.on_fill(&mut LiveBroker::new(&mut ctx(0.0, 2)), &fill);
    let accepted = |n: u64| vike_model::OrderEvent {
        order_strategy_id: Some(id(n)),
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Accepted,
    };
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    let told = (intents.write)(&mut core).expect("the core waited: its turn runs in this apply");
    proxy.on_order_event(&mut core, &accepted(1));
    told();
    let turn = gate.turn().expect("the turn it waited for");
    proxy.on_order_event(&mut core, &accepted(8));
    turn.end(Some(id(8)));
    (intents.applied)();
    let heard: Vec<String> = (0..3)
        .flat_map(|_| said(&next_reply(&mut rx, Duration::from_secs(5)).expect("a reply")))
        .collect();
    assert_eq!(heard, ["event:1", "fill", "event:8"]);
    // the next reply's core waits at nothing: its write builds no tell
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 3)), &bar(3, 99.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 3's reply");
    let mut state = ctx(0.0, 3);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(8));
    assert!((intents.write)(&mut core).is_none(), "no turn: no tell");
    (intents.applied)();
}

/// **A reply that never comes leaves no core mint waiting**: the hook hangs, the core's mint is refused its turn, and
/// the child's kill at [`HOOK_DEADLINE`] opens the gate before the restart, handing the core its turn in a reply of no
/// calls, so the waiting mint goes on at once, not at the next child's first reply.
#[test]
fn a_hung_hook_opens_the_gate_and_hands_the_waiting_core_its_turn() {
    let (mut proxy, handle, mut rx, starts) =
        open(|n| if n == 0 { Mode::Hang } else { Mode::Quote });
    let gate = handle.mint_gate();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    until("the hook in flight, the core's mint refused", || gate.turn().is_none());
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the turn, at the kill");
    let mut state = ctx(0.0, 1);
    let told = (intents.write)(&mut LiveBroker::new(&mut state));
    assert!(state.submissions.is_empty(), "a reply of no calls");
    assert!(
        told.is_some(),
        "the opener opened the gate before this reply; the core waited: the tell is built"
    );
    assert!(gate.waited(), "open: the core takes its turn in this apply");
    gate.turn().expect("its turn").end(None);
    (intents.applied)();
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    assert_eq!(handle.crashes(), 1);
}

/// A child whose kill panics: the supervisor thread dies on it.
struct PanicsAtItsKill;

impl SandboxChild for PanicsAtItsKill {
    fn kill(&mut self) {
        panic!("the test child's kill panics the supervisor thread");
    }
    fn wait(&mut self) -> ChildExit {
        ChildExit::Said("a test thread".to_string())
    }
}

/// **A supervisor thread that dies opens its mount's gate** (the supervisor's `Drop`): the hook hangs with the gate
/// shut, and the kill at [`HOOK_DEADLINE`] panics the supervisor thread before it reaches the restart's open, so only
/// the drop can open it: the core's mint is not refused for good.
#[test]
fn a_supervisor_that_dies_opens_the_mounts_gate() {
    let launcher: Launcher = Box::new(|| {
        let mut launched = thread_child(false, |child_in, child_out, ring| {
            let hangs = Probe { mode: Mode::Hang, fills: 0 };
            let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((hangs, None)));
        })?;
        launched.child = Box::new(PanicsAtItsKill);
        Ok(launched)
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("the strategy opens");
    let (lane, _rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let gate = handle.mint_gate();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    until("the hook in flight, the core's mint refused", || gate.turn().is_none());
    until("the dead supervisor's gate open", || gate.turn().is_some());
}

/// A HOSTILE child over the pipes: it opens by the book, answers a `load_state` with `places` once `ready` says so
/// (asked again every millisecond), and every other event with nothing.
fn places_on_its_load_state(
    mut child_in: std::io::PipeReader,
    mut child_out: std::io::PipeWriter,
    places: &[BrokerCall],
    ready: impl Fn() -> bool,
) {
    let opened = Opened {
        symbols: Vec::new(),
        inputs: Vec::new(),
        warmup: 0,
        state: None,
        params: None,
        echo: None,
        hears_bar_steps: false,
        hears_order_events: true,
        hears: vike_model::StrategyHears::ALL.bits(),
        ring: false,
    };
    let open = child_pipe::send_build(&mut child_out, BUILD)
        .and_then(|()| child_pipe::check_build(&mut child_in, BUILD, "the tradehub"))
        .and_then(|()| child_pipe::read_message::<_, ToChild>(&mut child_in))
        .and_then(|_| {
            child_pipe::write_message(&mut child_out, &FromChild::Opened(Box::new(opened)))
        });
    if open.is_err() {
        return;
    }
    while let Ok(ToChild::Event(event)) = protocol::read_to_child(&mut child_in) {
        let calls = match event.hook {
            Hook::LoadState(_) => {
                while !ready() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                places.to_vec()
            }
            _ => Vec::new(),
        };
        if protocol::write_reply(&mut child_out, event.sequence, calls).is_err() {
            return;
        }
    }
}

/// Places a bid on every order event it hears, on whatever view it holds.
struct BidsOnAnAnswer;

impl Strategy<ViewBroker> for BidsOnAnAnswer {
    fn on_order_event(&mut self, b: &mut ViewBroker, _: &vike_model::OrderEvent) {
        b.place(SymbolId::OWN, "answer", 1, 1.0, OrderPlacement::Limit { price: 99.0 }, false);
    }
}

/// **An event with no view that the child can place on shuts the gate too**: a hostile child answers a `load_state`
/// with garbage (an order under id 1 for a symbol the mount does not trade), so its order is answered `Rejected` with
/// the `load_state`'s view, none, and the next child places a bid on that answer. While the answer is in flight the
/// core's mint is refused; the bid takes id 2, above the garbage's spent 1, and the core's waiting mint takes 3 in the
/// bid's apply: no id is the child's and the core's both.
#[test]
fn a_view_less_answer_the_child_places_on_shuts_the_gate() {
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let stray = BrokerCall::Place {
        id: id(1),
        symbol: STRAY.get(),
        label: "stray".into(),
        side: 1,
        qty: 1.0,
        order: OrderPlacement::Market,
        reduce_only: false,
    };
    let launcher = launcher_of(move |child_in, child_out| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            places_on_its_load_state(child_in, child_out, std::slice::from_ref(&stray), || true);
        } else {
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((BidsOnAnAnswer, None)));
        }
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let gate = handle.mint_gate();
    proxy.load_state(&fills_state(1)).expect("the proxy answers Ok");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    let spend = next_intents(&mut rx, Duration::from_secs(5)).expect("the garbage's spend");
    (spend.write)(&mut core);
    (spend.applied)();
    assert_eq!(core.order_ids().last(), Some(id(1)), "the garbage's id, spent");
    until("the answer in flight in the next child, the core's mint refused", || {
        gate.turn().is_none()
    });
    assert_eq!(starts.load(Ordering::SeqCst), 2, "the answer goes to the restarted child");
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the bid on the answer");
    (intents.write)(&mut core);
    assert_eq!(core.order_ids().last(), Some(id(2)), "the child's bid, above the spent id");
    assert!(
        gate.waited(),
        "the bid's apply opened the gate: the waiting mint takes its turn in it"
    );
    let child = core.order_ids().mint();
    gate.turn().expect("the turn it waited for").end(Some(child));
    (intents.applied)();
    assert_eq!(child, id(3), "the core's mint above the child's bid");
}

/// **A hostile child's place on its `load_state` is refused as never sent** (decision 0273: a restore only restores
/// state): the mount's gate is shut while the `load_state` is in flight, as for any event, so the core mints nothing
/// meanwhile; the child's own order under 1 is spent at the core and never applied, and the restarted child hears it end
/// `Rejected` as placed on a restore (`RefusalTradehubCoreSandbox::PlacedOnLoadState`), so it never ends unheard.
#[test]
fn a_hostile_childs_place_on_its_load_state_is_refused_as_never_sent() {
    let (asked, checked) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (on_ask, on_check) = (Arc::clone(&asked), Arc::clone(&checked));
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let p = Placer::default();
    let template = p.clone();
    let own = BrokerCall::Place {
        id: id(1),
        symbol: SymbolId::OWN.get(),
        label: "own".into(),
        side: 1,
        qty: 1.0,
        order: OrderPlacement::Market,
        reduce_only: false,
    };
    let launcher = launcher_of(move |child_in, child_out| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            let ready = || {
                on_ask.store(true, Ordering::SeqCst);
                on_check.load(Ordering::SeqCst)
            };
            places_on_its_load_state(child_in, child_out, std::slice::from_ref(&own), ready);
        } else {
            let strategy = template.clone();
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((strategy, None)));
        }
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let gate = handle.mint_gate();
    proxy.load_state(&fills_state(1)).expect("the proxy answers Ok");
    until("the load_state in the child", || asked.load(Ordering::SeqCst));
    let shut = gate.turn().is_none();
    checked.store(true, Ordering::SeqCst);
    assert!(shut, "the gate is shut while the load_state is in flight");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    let spend = next_intents(&mut rx, Duration::from_secs(5)).expect("the place's spend");
    (spend.write)(&mut core);
    (spend.applied)();
    assert_eq!(core.order_ids().last(), Some(id(1)), "its id, spent: no child mints it again");
    until("the answer", || !p.heard.lock().unwrap().is_empty());
    assert_eq!(rejected_as(&p.heard), [(1, "placed on a restore")]);
    assert_eq!(starts.load(Ordering::SeqCst), 2, "the answer goes to the restarted child");
    let why = handle.last_reason().unwrap_or_default();
    assert!(why.contains("load_state"), "{why}");
}

/// **A restore's place under an id the core already holds is never answered `IdTaken`**: the core calls `load_state`
/// before it raises the mount's counter to the ids it restored (a boot, a late install), so the `load_state`'s floor is
/// stale. Here the core holds 1 to 3 when the hostile child's places of 1 to 4 are spent: 1 to 3 are the mount's own
/// from before the event (the gate was shut, so the core minted none of them meanwhile) and are not answered, which
/// would end an order the mount still holds; 4 is answered `Rejected` as placed on a restore.
#[test]
fn a_restores_place_under_ids_the_core_restored_is_never_answered_taken() {
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let p = Placer::default();
    let template = p.clone();
    let own = |n: u64| BrokerCall::Place {
        id: id(n),
        symbol: SymbolId::OWN.get(),
        label: "own".into(),
        side: 1,
        qty: 1.0,
        order: OrderPlacement::Market,
        reduce_only: false,
    };
    let places: Vec<BrokerCall> = (1..=4).map(own).collect();
    let launcher = launcher_of(move |child_in, child_out| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            places_on_its_load_state(child_in, child_out, &places, || true);
        } else {
            let strategy = template.clone();
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((strategy, None)));
        }
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.load_state(&fills_state(1)).expect("the proxy answers Ok");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    // the counter the core raised after the `load_state` to the ids it restored
    core.spend_order_ids_through(id(3));
    let spend = next_intents(&mut rx, Duration::from_secs(5)).expect("the places' spend");
    (spend.write)(&mut core);
    (spend.applied)();
    assert_eq!(core.order_ids().last(), Some(id(4)), "every id spent");
    until("the answer", || !p.heard.lock().unwrap().is_empty());
    assert_eq!(rejected_as(&p.heard), [(4, "placed on a restore")]);
    assert_eq!(starts.load(Ordering::SeqCst), 2, "the answer goes to the restarted child");
}

/// A reply with an intent for a symbol the mount does not trade applies NONE of its intents, and the child
/// is restarted saying why; the core hears only the id it spent.
#[test]
fn garbage_applies_nothing() {
    let (mut proxy, handle, mut rx, starts) = open(|_| Mode::Stray);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    assert_eq!(next_spend(&mut rx, Duration::from_secs(5)), Some(id(1)), "only its id, spent");
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none(), "nothing applied");
    drop(handle);
}

/// A launcher whose child is `child` on a thread, over the two pipes: its first argument the child's stdin, its second
/// its stdout.
fn launcher_of(
    child: impl Fn(std::io::PipeReader, std::io::PipeWriter) + Clone + Send + 'static,
) -> Launcher {
    Box::new(move || {
        let (child_in, to_child) = std::io::pipe()?;
        let (from_child, child_out) = std::io::pipe()?;
        let child = child.clone();
        std::thread::spawn(move || child(child_in, child_out));
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    })
}

/// A child that states its build, then declares a frame of the pipe's whole ceiling (64 MiB) and sends none of it, is
/// refused at those four bytes as garbage and its mount does not open: the frame is over the sandbox's cap, so the host
/// neither allocates it nor waits for it.
#[test]
fn a_frame_over_the_sandbox_cap_is_garbage_before_it_is_read() {
    let launcher = launcher_of(|mut child_in, mut child_out| {
        let _ = child_pipe::send_build(&mut child_out, BUILD);
        let huge = vike_hub_protocol::frame::MAX_FRAME_LEN.to_be_bytes();
        let _ = std::io::Write::write_all(&mut child_out, &huge);
        let _ = std::io::copy(&mut child_in, &mut std::io::sink());
    });
    let Err(reason) = RemoteStrategy::open(spec(), launcher) else { panic!("it opened") };
    let reason = reason.to_string();
    assert!(reason.starts_with("garbage: "), "{reason}");
    assert!(reason.contains(&format!("{CHILD_MAX_FRAME_LEN}-byte cap")), "{reason}");
}

/// A child whose saved state is as large as the sandbox's cap holds (its `Opened` frame a KiB under the cap) opens, and
/// the mount saves that state whole: the cap refuses only what no strategy sends.
#[test]
fn a_state_just_under_the_sandbox_cap_crosses_whole() {
    /// Saves a state of `.0` bytes ([`bin_state`]).
    struct Hoard(usize);
    impl Strategy<ViewBroker> for Hoard {
        fn save_state(&self) -> Option<StrategyState> {
            Some(bin_state(self.0))
        }
    }
    let held = CHILD_MAX_FRAME_LEN as usize - 1024 - 5;
    let launcher = launcher_of(move |child_in, child_out| {
        let _ = serve(child_in, child_out, BUILD, None, |_| Ok((Hoard(held), None)));
    });
    let (proxy, _handle) = RemoteStrategy::open(spec(), launcher).expect("the largest state opens");
    let saved = proxy.save_state().expect("the state it opened with");
    assert_eq!(saved.bytes().len(), 5 + held);
}

/// A reply placing 10,000 orders, MEASURED against the sandbox's cap: far under it, and it reads back through the
/// capped read the host's reader uses.
#[test]
fn a_reply_of_ten_thousand_orders_is_far_under_the_sandbox_cap() {
    let mut child = ViewBroker::default();
    for i in 0..10_000u32 {
        let order = OrderPlacement::Limit { price: 100.0 + f64::from(i) };
        child.place(SymbolId::OWN, &format!("level-{i}"), 1, 1.0, order, false);
    }
    let wire = frame(&FromChild::Reply { sequence: 1, calls: std::mem::take(&mut child.calls) });
    println!(
        "MEASURED a reply of 10,000 orders: {} bytes; the cap {CHILD_MAX_FRAME_LEN}",
        wire.len()
    );
    assert!(wire.len() < CHILD_MAX_FRAME_LEN as usize / 8, "{} bytes", wire.len());
    let read =
        child_pipe::read_message_capped::<_, FromChild>(&mut wire.as_slice(), CHILD_MAX_FRAME_LEN);
    assert!(matches!(read, Ok(FromChild::Reply { calls, .. }) if calls.len() == 10_000));
}

/// A state of `len` bytes after its header: one msgpack bin (`0xc6`, a big-endian `u32` length, then the bytes).
fn bin_state(len: usize) -> StrategyState {
    let mut bytes = vec![0xc6];
    bytes.extend_from_slice(&u32::try_from(len).expect("under 4 GiB").to_be_bytes());
    bytes.resize(5 + len, 7);
    StrategyState::from_bytes(bytes)
}

/// A child's stdout that, right after the child's third frame (its build, its `Opened`, its first reply), writes `flood`
/// more: `FromChild::State`s, each with a state `len` bytes long when `len` is not 0.
struct Flooding {
    out: std::io::PipeWriter,
    frames: usize,
    flood: usize,
    len: usize,
}

impl std::io::Write for Flooding {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.out, buf)
    }
    /// Each frame ends with ONE flush (`child_pipe::write_message`).
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.out)?;
        self.frames += 1;
        if self.frames == 3 {
            let state = (self.len > 0).then(|| bin_state(self.len));
            for _ in 0..self.flood {
                let frame = FromChild::State { state: state.clone(), params: None };
                child_pipe::write_message(&mut self.out, &frame)?;
            }
        }
        Ok(())
    }
}

/// A first child that floods ([`Flooding`]: `flood` states of `len` bytes) right after its first reply, while the core
/// has not applied that reply, so the supervisor takes nothing from the inbox (but that reply, if it had not yet): the
/// reader stops with at most [`INBOX_FRAMES_MAX`] deliveries and the child's end in it, and the inbox grows no further.
/// Once the reply is applied the child is restarted: its frames and bytes as its words count them, and its words.
fn flooding_child_is_restarted(flood: usize, len: usize) -> (usize, usize, String) {
    let starts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&starts);
    let launcher = launcher_of(move |child_in, child_out| {
        let flood = if counted.fetch_add(1, Ordering::SeqCst) == 0 { flood } else { 0 };
        let out = Flooding { out: child_out, frames: 0, flood, len };
        let _ = serve(child_in, out, BUILD, None, |_| {
            Ok((Probe { mode: Mode::Quote, fills: 0 }, None))
        });
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let mut core = ctx(0.0, 1_000);
    let mut core = LiveBroker::new(&mut core);
    core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0)]);
    core.index = 1;
    proxy.on_bar(&mut core, &bar(2, 100.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the reply");
    let mut stopped = None;
    until("the reader to stop", || {
        stopped = handle.inbox_when_ended();
        stopped.is_some()
    });
    let stopped = stopped.expect("it stopped");
    assert!(stopped <= INBOX_FRAMES_MAX + 1, "{stopped} deliveries waiting");
    std::thread::sleep(Duration::from_millis(200));
    let now = handle.inbox_when_ended();
    assert!(now.is_some_and(|now| now <= stopped), "the inbox grew past {stopped}: {now:?}");
    (intents.write)(&mut LiveBroker::new(&mut ctx(0.0, 0)));
    (intents.applied)();
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    until("the reason", || handle.last_reason().is_some());
    let reason = handle.last_reason().expect("the reason");
    assert!(reason.starts_with("garbage: "), "{reason}");
    // `garbage: <frames> frames (<bytes> bytes) its supervisor had not taken, ...`
    let count = |words: &str, after: &str, unit: &str| -> usize {
        let from = words.find(after).expect("the count's word") + after.len();
        words[from..].split(unit).next().and_then(|n| n.parse().ok()).expect("a count")
    };
    (count(&reason, "garbage: ", " frames"), count(&reason, "frames (", " bytes"), reason)
}

/// A child that writes 100 small frames while its reply is applied is restarted as garbage at the inbox's
/// [`INBOX_FRAMES_MAX`] frames, its reader stopped there.
#[test]
fn a_child_flooding_the_inbox_with_frames_is_garbage() {
    let (frames, bytes, reason) = flooding_child_is_restarted(100, 0);
    assert_eq!(frames, INBOX_FRAMES_MAX + 1, "{reason}");
    assert!(bytes < 64 << 10, "{reason}");
}

/// A child that writes states of 6 MiB while its reply is applied is restarted as garbage at the inbox's
/// [`INBOX_BYTES_MAX`] (two frame caps, 32 MiB), before its frames' count.
#[test]
fn a_child_flooding_the_inbox_with_bytes_is_garbage() {
    let (frames, bytes, reason) = flooding_child_is_restarted(8, 6 << 20);
    assert!(frames <= INBOX_FRAMES_MAX && bytes > INBOX_BYTES_MAX, "{reason}");
}

/// On a bar at `t`: a place labelled `a<t>`, a group of legs `b<t>` and `c<t>`, an unlabelled place, a modify of
/// `a<t>` and a cancel of an id naming no order; on a feed status: a place `f@<n>`, `n` the order events heard so
/// far. When `stray`, the FIRST child also places `e<t>` on a bar, and its feed status's place, on a symbol the mount
/// does not trade. Counts its bars, records every order event it hears and, when `replace`, places `r` on each.
#[derive(Clone, Default)]
struct Placer {
    stray: bool,
    replace: bool,
    bars: Arc<AtomicUsize>,
    heard: Arc<Mutex<Vec<vike_model::OrderEvent>>>,
    /// How many children's serve loops have returned.
    ended: Arc<AtomicUsize>,
}

impl Strategy<ViewBroker> for Placer {
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        self.bars.fetch_add(1, Ordering::SeqCst);
        let t = bar.timestamp;
        let a = b.place(SymbolId::OWN, &format!("a{t}"), 1, 1.0, OrderPlacement::Market, false);
        let legs = vec![(format!("b{t}"), leg(None)), (format!("c{t}"), leg(None))];
        b.place_group(SymbolId::OWN, legs);
        b.place(SymbolId::OWN, "", -1, 1.0, OrderPlacement::Market, false);
        b.modify(a, Some(2.0), None, None);
        b.cancel(id(999));
        if self.stray {
            b.place(STRAY, &format!("e{t}"), 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_feed_status(&mut self, b: &mut ViewBroker, _status: vike_model::FeedStatus) {
        let symbol = if self.stray { STRAY } else { SymbolId::OWN };
        let heard = self.heard.lock().unwrap().len();
        b.place(symbol, &format!("f@{heard}"), 1, 1.0, OrderPlacement::Market, false);
    }
    fn on_order_event(&mut self, b: &mut ViewBroker, e: &vike_model::OrderEvent) {
        self.heard.lock().unwrap().push(*e);
        if self.replace {
            b.place(SymbolId::OWN, "r", 1, 1.0, OrderPlacement::Market, false);
        }
    }
}

/// A sandboxed mount whose every child is `template` (`stray` on the first only; its lane NOT attached).
fn placer(template: &Placer) -> (RemoteStrategy, RemoteHandle) {
    placer_with(template, MAX_AGE)
}

/// [`placer`] with its held reply's `max_age` handed in: a test whose verdict must not hang on [`MAX_AGE`]'s short one.
fn placer_with(template: &Placer, max_age: Duration) -> (RemoteStrategy, RemoteHandle) {
    let template = template.clone();
    let mut first = true;
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let mut strategy = template.clone();
        strategy.stray &= std::mem::take(&mut first);
        let ended = Arc::clone(&template.ended);
        thread_child(ring, move |child_in, child_out, ring| {
            let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((strategy, None)));
            ended.fetch_add(1, Ordering::SeqCst);
        })
    });
    let spec = RemoteSpec { held_reply_max_age: max_age, ..spec() };
    RemoteStrategy::open(spec, launcher).expect("it opens")
}

/// Send bar 1 to a mount whose lane is not attached, and return once its reply is held: the child ran the
/// hook and the supervisor began holding the reply it wrote (waited for, not slept for: a supervisor starved past
/// a fixed margin would read the reply after the test attached the lane, and hold nothing).
fn hold_bar_one(proxy: &mut RemoteStrategy, handle: &RemoteHandle, p: &Placer) {
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    until("bar 1 heard", || p.bars.load(Ordering::SeqCst) == 1);
    until("the reply held for the lane", || handle.holds() == 1);
}

/// The id of each event heard, each a terminal `Rejected` of an order the core never took.
fn rejected_ids(heard: &Mutex<Vec<vike_model::OrderEvent>>) -> Vec<u64> {
    let heard = heard.lock().unwrap();
    for e in heard.iter() {
        assert!(matches!(e.kind, vike_model::OrderEventKind::Rejected { .. }), "{e:?}");
        assert_eq!(e.rebalance_strategy_id, None, "{e:?}");
    }
    heard.iter().map(|e| e.order_strategy_id.expect("an answer names its order").get()).collect()
}

/// [`rejected_ids`], each with its reason: `"taken"` when the core gave that id to an order of its own meanwhile
/// ([`RefusalTradehubCoreSandbox::IdTaken`], the guard), `"placed on a restore"` for one a `load_state` placed
/// ([`RefusalTradehubCoreSandbox::PlacedOnLoadState`]), `"not sent"` for a plain one (`vike_model::RefusalOrder::NotSent`).
fn rejected_as(heard: &Mutex<Vec<vike_model::OrderEvent>>) -> Vec<(u64, &'static str)> {
    let ids = rejected_ids(heard);
    let taken = RefusalTradehubCoreSandbox::IdTaken.error_code().id;
    let restore = RefusalTradehubCoreSandbox::PlacedOnLoadState.error_code().id;
    let not_sent = vike_model::RefusalOrder::NotSent.error_code().id;
    let reasons: Vec<&'static str> = heard
        .lock()
        .unwrap()
        .iter()
        .map(|e| {
            let vike_model::OrderEventKind::Rejected { error, .. } = e.kind else { unreachable!() };
            match error.get().expect("an interned reason").id {
                id if id == taken => "taken",
                id if id == restore => "placed on a restore",
                id if id == not_sent => "not sent",
                id => panic!("another reason: {id:?}"),
            }
        })
        .collect();
    ids.into_iter().zip(reasons).collect()
}

/// A garbage reply applies none of its intents, and the restarted child hears each order the reply placed
/// end `Rejected` under its id (decision 0273: an intent that never reached the core is answered as a
/// rejection): `a1` (1), each leg of the group (2, 3), the unlabelled one (4) and the stray one (5); not the
/// modify or the cancel, whose orders still rest. The core is told the five ids spent and applies nothing else, so no
/// id it mints for the mount on its own (a rebalance's child) is one of them.
#[test]
fn a_garbage_reply_answers_each_order_it_placed_rejected() {
    let p = Placer { stray: true, ..Placer::default() };
    let (mut proxy, handle) = placer(&p);
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    assert_eq!(next_spend(&mut rx, Duration::from_secs(5)), Some(id(5)), "the core mints above 5");
    until("the answers", || p.heard.lock().unwrap().len() >= 5);
    assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none(), "nothing applied");
    assert_eq!(rejected_ids(&p.heard), [1, 2, 3, 4, 5]);
    assert_eq!(handle.status(), RemoteStatus::Running, "restarted");
}

/// **A garbage reply answers an id the core took while its spend travelled as TAKEN** (decisions 0273 and 0313): the
/// core mints id 1 for the mount on its own (a rebalance's child, on a core that holds no gate of the mount) before it
/// reads the spend, so 1 names the core's order: the strategy's own order 1 is heard `Rejected` as one whose id the core
/// took (`RefusalTradehubCoreSandbox::IdTaken`), never left to end unheard, and 2 to 5 as not sent.
#[test]
fn a_garbage_reply_answers_an_id_the_core_minted_while_its_spend_travelled_as_taken() {
    let p = Placer { stray: true, ..Placer::default() };
    let (mut proxy, handle) = placer(&p);
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the spend");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(1));
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(core.order_ids().last(), Some(id(5)), "the core mints above 5");
    until("the answers", || p.heard.lock().unwrap().len() >= 5);
    let sent = "not sent";
    assert_eq!(rejected_as(&p.heard), [(1, "taken"), (2, sent), (3, sent), (4, sent), (5, sent)]);
}

/// A garbage reply to a LOSSLESS hook (a feed status): the restarted child hears the answer to its order BEFORE
/// the hook is retried, so the retry's place comes after that end, under the next id.
#[test]
fn a_garbage_replys_answers_come_before_its_retried_hook() {
    let p = Placer { stray: true, ..Placer::default() };
    let (mut proxy, handle) = placer(&p);
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_feed_status(&mut LiveBroker::new(&mut ctx(0.0, 1)), vike_model::FeedStatus::Stale);
    assert_eq!(next_spend(&mut rx, Duration::from_secs(5)), Some(id(1)), "the garbage's id, spent");
    let applied =
        next_reply(&mut rx, Duration::from_secs(5)).expect("the retried feed status's place");
    assert_eq!(label(&applied, 0), "f@1", "it had heard one answer");
    assert_eq!(rejected_ids(&p.heard), [1]);
}

/// A reply before the core's lane is attached WAITS for it and, the lane coming within
/// its `max_age`, is applied; the lossless hook queued behind it follows it, and the bar queued behind
/// it is dropped at the end of the hold. That bar never reaching the child is the proof the reply was held.
#[test]
fn a_reply_before_the_lane_is_attached_is_held_then_applied_and_the_market_backlog_dropped() {
    let p = Placer::default();
    // A `max_age` no stall of this thread outlasts: with `MAX_AGE`'s 300 ms a late attach read as a stale one.
    let (mut proxy, handle) = placer_with(&p, Duration::from_secs(30));
    hold_bar_one(&mut proxy, &handle, &p);
    proxy.on_feed_status(&mut LiveBroker::new(&mut ctx(0.0, 2)), vike_model::FeedStatus::Stale);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 3)), &bar(3, 1.0));
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the held reply");
    assert_eq!(label(&applied, 0), "a1");
    assert_eq!((applied.submissions.len(), applied.order_lists.len()), (2, 1));
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the feed status, after it");
    assert_eq!(label(&applied, 0), "f@0");
    assert!(
        next_reply(&mut rx, Duration::from_millis(300)).is_none(),
        "the queued bar was dropped"
    );
    assert_eq!(p.bars.load(Ordering::SeqCst), 1, "the child never heard bar 3");
    assert!(p.heard.lock().unwrap().is_empty(), "nothing answered");
}

/// A held reply whose lane comes LATER than its `max_age` is never re-sent from its stale view (decision 0273): nothing
/// applied, and each order it placed is answered `Rejected` once the lane is attached and the core took its ids'
/// spend, never before: the hold has no wait of its own to run out (decision 0273 as amended 2026-12-21).
#[test]
fn a_reply_held_past_its_max_age_answers_each_order_it_placed_rejected() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    hold_bar_one(&mut proxy, &handle, &p);
    std::thread::sleep(MAX_AGE * 3);
    assert!(p.heard.lock().unwrap().is_empty(), "nothing answered while the lane is not there");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    assert_eq!(next_spend(&mut rx, Duration::from_secs(5)), Some(id(4)), "the core mints above 4");
    until("the answers", || p.heard.lock().unwrap().len() >= 4);
    assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none(), "nothing applied");
    assert_eq!(rejected_ids(&p.heard), [1, 2, 3, 4]);
}

/// **A held reply past its `max_age` is answered above the core's ids, once the core took its spend, and the core's
/// own mint waits for it** (decisions 0273 and 0313 as amended 2026-12-21): the core's counter stands above a restored
/// working rebalance's ids (to 5) before the mount's first hook, so the reply places 6 to 9 and is held for the lane;
/// the rebalance's next child, which the core would mint meanwhile, is refused its turn while the reply is in flight.
/// The lane comes after `max_age`: the spend reaches the core and opens the gate in its apply, the child takes 10 there,
/// and only after the ack is each of 6 to 9 heard `Rejected`, none an id of the core's. The mount's next order takes 11.
#[test]
fn a_held_reply_past_its_max_age_is_answered_above_the_cores_ids_and_shares_none() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    let gate = handle.mint_gate();
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(5));
    proxy.on_bar(&mut core, &bar(1, 1.0));
    until("bar 1 heard", || p.bars.load(Ordering::SeqCst) == 1);
    until("the reply held for the lane", || handle.holds() == 1);
    std::thread::sleep(MAX_AGE * 2);
    assert!(gate.turn().is_none(), "the rebalance's child waits: the held reply is in flight");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the spend");
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(5));
    (intents.write)(&mut core);
    assert_eq!(core.order_ids().last(), Some(id(9)), "the reply's ids, spent");
    assert!(p.heard.lock().unwrap().is_empty(), "no answer before the core acked the spend");
    assert!(
        gate.waited(),
        "the spend opened the gate: the waiting child takes its turn in this apply"
    );
    let child = core.order_ids().mint();
    assert_eq!(child, id(10), "the core's child, above the reply's ids");
    gate.turn().expect("the turn it waited for").end(Some(child));
    (intents.applied)();
    until("the answers", || p.heard.lock().unwrap().len() >= 4);
    assert_eq!(rejected_ids(&p.heard), [6, 7, 8, 9], "above the core's ids, none of them its");
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 3)), &bar(3, 1.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 3's reply");
    let mut state = ctx(0.0, 3);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(child);
    (intents.write)(&mut core);
    (intents.applied)();
    let last = core.order_ids().last();
    assert_eq!(label(&state, 0), "a3");
    assert_eq!(last, Some(id(14)), "11 to 14: above the core's child, no id shared");
}

/// **A held reply whose ids the core minted on its own meanwhile answers each as TAKEN** (decisions 0273 and 0313):
/// during the hold the core's counter passed 4, seen by a hook of the mount (a core that holds no gate of the mount: one
/// that does mints none while the reply is in flight), so ids 1 to 4 name the core's orders: no spend is sent (the
/// core holds them all), and each of the strategy's own orders 1 to 4 is heard `Rejected` as one whose id the core took
/// (`RefusalTradehubCoreSandbox::IdTaken`), ahead of the next hook: none ends unheard.
#[test]
fn a_held_reply_whose_ids_the_core_minted_meanwhile_answers_each_as_taken() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    hold_bar_one(&mut proxy, &handle, &p);
    std::thread::sleep(MAX_AGE * 2);
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(4));
    proxy.on_tick_quote(&mut core, &quote(1.0));
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_feed_status(&mut LiveBroker::new(&mut ctx(0.0, 3)), vike_model::FeedStatus::Stale);
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the feed status's place");
    assert_eq!(label(&applied, 0), "f@4", "no spend before it, and the four answers heard first");
    let taken = [(1, "taken"), (2, "taken"), (3, "taken"), (4, "taken")];
    assert_eq!(rejected_as(&p.heard), taken, "1 to 4 name the core's own orders");
}

/// **A held reply's ids are SPENT though the core never took them** (decision 0313): held past its `max_age`, its
/// strategy heard each `Rejected` under its id (1 to 4) once the core took their spend, so its next reply places above
/// them (5 to 8), and a core whose own counter never saw 1 to 4 takes them across the gap (`OrderStrategyIds::next_is`):
/// the strategy holds the ids the core files its orders under.
#[test]
fn a_held_replys_ids_are_spent_and_the_next_reply_takes_the_ids_above_them() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    hold_bar_one(&mut proxy, &handle, &p);
    std::thread::sleep(MAX_AGE * 2);
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    assert_eq!(next_spend(&mut rx, Duration::from_secs(5)), Some(id(4)), "spent at the core");
    until("the answers", || p.heard.lock().unwrap().len() >= 4);
    assert_eq!(rejected_ids(&p.heard), [1, 2, 3, 4]);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 1.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 2's reply");
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(
        core.order_ids().last(),
        Some(id(8)),
        "a2, the group's two legs, the unlabelled one"
    );
    assert_eq!(label(&state, 0), "a2");
    assert_eq!((state.submissions.len(), state.order_lists.len()), (2, 1), "all of it applied");
}

/// **A child's id the mount has used is refused, the reply WHOLE** (decision 0313): the core's replay lines its
/// counter up with the child's first id, and one at or below the core's last mint names an order already placed,
/// so nothing of the reply is applied (a cancel ahead of the place included) and it is handed back in words. The
/// same calls from a child minting above the floor are taken, under the child's ids.
#[test]
fn a_childs_id_the_mount_has_used_is_refused_and_nothing_applied() {
    let mut state = ctx(0.0, 0);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(5));
    let mut child = ViewBroker::default();
    child.cancel(id(2));
    assert_eq!(child.place(SymbolId::OWN, "bid", 1, 1.0, OrderPlacement::Market, false), id(1));
    let calls = std::mem::take(&mut child.calls);
    let Err((back, why)) = protocol::apply_reply(calls.clone(), &mut core) else {
        panic!("an id the mount used was taken")
    };
    assert_eq!(why, "order id 1 is not new for this mount");
    assert_eq!(back, calls, "handed back whole");
    assert_eq!(core.order_ids().last(), Some(id(5)), "the core's counter did not move");
    let mut above = ViewBroker::default();
    above.resume_ids_above(core.order_ids().last());
    above.cancel(id(2));
    assert_eq!(above.place(SymbolId::OWN, "bid", 1, 1.0, OrderPlacement::Market, false), id(6));
    let calls = std::mem::take(&mut above.calls);
    protocol::apply_reply(calls, &mut core).expect("an id above the floor is taken");
    assert_eq!(core.order_ids().last(), Some(id(6)), "filed under the child's id");
    assert_eq!((state.submissions.len(), state.cancels.len()), (1, 1), "only the second reply");
    // a group's ids line up from its first leg; one of no legs places none
    let mut core = LiveBroker::new(&mut state);
    let mut child = ViewBroker::default();
    child.resume_ids_above(core.order_ids().last());
    assert_eq!(
        child.place_group(SymbolId::OWN, vec![("a".into(), leg(None)), ("b".into(), leg(None))]),
        [id(7), id(8)]
    );
    assert!(child.place_group(SymbolId::OWN, Vec::new()).is_empty());
    protocol::apply_reply(std::mem::take(&mut child.calls), &mut core).expect("taken");
    assert_eq!(core.order_ids().last(), Some(id(8)));
}

/// **A group whose first id and legs disagree is applied NOT AT ALL** (decisions 0303 and 0313): the one call that
/// would have the core mint other ids than the child's (its legs under ids the strategy never heard) is refused before
/// the core mints or buffers anything, and handed back with the calls after it, so every new order they placed is
/// answered `Rejected` under the child's id and no order of the core's goes unnamed. The calls before it apply.
#[test]
fn a_group_whose_first_id_and_legs_disagree_is_handed_back_unapplied() {
    let mut state = ctx(0.0, 0);
    let mut core = LiveBroker::new(&mut state);
    let mut child = ViewBroker::default();
    assert_eq!(child.place(SymbolId::OWN, "a", 1, 1.0, OrderPlacement::Market, false), id(1));
    let legs = vec![("b".into(), leg(None)), ("c".into(), leg(None))];
    let forged = BrokerCall::PlaceGroup { first: None, symbol: SymbolId::OWN.get(), legs };
    child.calls.push(forged.clone());
    assert_eq!(child.place(SymbolId::OWN, "d", 1, 1.0, OrderPlacement::Market, false), id(2));
    let after = child.calls.last().cloned().expect("the place after the group");
    let Err((back, why)) = protocol::apply_reply(std::mem::take(&mut child.calls), &mut core)
    else {
        panic!("a group of legs naming no first id was taken")
    };
    assert_eq!(why, "a group of 2 leg(s) names no first id");
    assert_eq!(back, [forged, after], "the group and the call after it");
    assert_eq!(core.order_ids().last(), Some(id(1)), "the core minted nothing for the group");
    assert_eq!((state.submissions.len(), state.order_lists.len()), (1, 0), "only the first place");
    let not_sent = vike_model::RefusalOrder::NotSent.error_code();
    let answered: Vec<_> =
        super::supervisor::not_sent_answers(&back, Some(id(1)), Some(id(1)), not_sent)
            .into_iter()
            .map(|e| e.order_strategy_id)
            .collect();
    assert_eq!(answered, [Some(id(2))], "the place after it is answered under its id");
}

/// **A child's id the CORE used while the reply travelled** (the core mints too: a rebalance's children, a restored
/// order's id; here a core that holds no gate of the mount) is a protocol fault: the core's replay applies none of the
/// reply, the child is restarted saying why, its own order of that id is heard `Rejected` as one whose id the core took
/// (so it never ends unheard), and the restarted child opens ABOVE the floor (`Open::order_ids_floor`), so its next
/// order takes the core's next id.
#[test]
fn a_restarted_child_mints_above_the_floor_the_core_raised() {
    let (mut proxy, handle, mut rx, starts) = open(|_| Mode::Quote);
    let mut first = ctx(0.0, 1);
    let mut first = LiveBroker::new(&mut first);
    first.bars = BarHistory::from(vec![bar(1, 99.0)]);
    proxy.on_bar(&mut first, &bar(1, 99.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 1's reply");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(40));
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(core.order_ids().last(), Some(id(40)), "the core's counter did not move");
    assert!(state.submissions.is_empty(), "nothing of the reply applied");
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    let why = handle.last_reason().unwrap_or_default();
    assert!(why.contains("order id 1 is not new for this mount"), "{why}");
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the answer's reply");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(40));
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(
        said(&state),
        ["status:active", "event:1", "taken"],
        "re-told, then its own order 1 heard ended as one whose id the core took"
    );
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 100.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 2's reply");
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(40));
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(core.order_ids().last(), Some(id(41)), "the restarted child minted above the floor");
    assert_eq!(label(&state, 0), "bid");
    assert!(said(&state).is_empty(), "{:?}", said(&state));
}

/// **One reply moves the mount's counter by its own orders at most** (decision 0313): an honest child mints from the
/// event's floor in a row (`Event::order_ids_floor`), so an id past that (1 000, where the next is 1) is a forged frame,
/// refused as garbage with nothing of it spent; the counter never jumps (at `u64::MAX` every mint is one id) and the
/// restarted child's next order takes id 1.
#[test]
fn a_reply_that_skips_ids_is_refused_and_spends_none_of_them() {
    let (mut proxy, handle, mut rx, starts) =
        open(|n| if n == 0 { Mode::Skip } else { Mode::Quote });
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 99.0));
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    let why = handle.last_reason().unwrap_or_default();
    assert!(why.contains("order id 1000 skips ids"), "{why}");
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 100.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 2's reply, the first");
    let mut state = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut state);
    (intents.write)(&mut core);
    (intents.applied)();
    assert_eq!(core.order_ids().last(), Some(id(1)), "the next order takes the next id");
    assert_eq!(label(&state, 0), "bid");
}

/// **A reply the core's replay refuses spends its ids at the core too** (decision 0313): the core minted id 1 while the
/// reply of ids 1 to 4 travelled (a core that holds no gate of the mount), so nothing of it applies and its strategy
/// hears 2 to 4 end `Rejected` as not sent and its own order 1 as one whose id the core took
/// (`RefusalTradehubCoreSandbox::IdTaken`: 1 is the core's order, and the strategy's never ends unheard); the core's
/// counter resumes above 4, so no id it mints for the mount on its own before the next reply (a rebalance's child) is
/// one the strategy heard `Rejected`. A hook the core hands the mount between the spend and the ack (as the drain's own
/// deliveries are, `CoreThread::apply_mount_reply`) moves none of those answers.
#[test]
fn a_reply_the_core_refuses_spends_its_ids_at_the_core() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("bar 1's reply");
    let mut state = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut state);
    core.order_ids().resume_above(id(1));
    (intents.write)(&mut core);
    proxy.on_tick_quote(&mut core, &quote(1.0));
    (intents.applied)();
    assert_eq!(core.order_ids().last(), Some(id(4)), "the core mints above every id it was told");
    let buffered = (state.submissions.len(), state.order_lists.len(), state.modifications.len());
    assert_eq!(buffered, (0, 0, 0), "nothing of the reply applied");
    until("the answers", || p.heard.lock().unwrap().len() >= 4);
    let sent = "not sent";
    assert_eq!(rejected_as(&p.heard), [(1, "taken"), (2, sent), (3, sent), (4, sent)]);
}

/// A queue that filled while the host held the lane back restarts nothing: at the end of the hold its market
/// events are dropped and the full-queue flag cleared.
#[test]
fn a_queue_that_filled_during_a_hold_restarts_nothing() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    hold_bar_one(&mut proxy, &handle, &p);
    for ts in 0..QUEUE_CAP as i64 + 10 {
        let trade = vike_marketdata::TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 100.0,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        };
        proxy.on_tick_trade(&mut LiveBroker::new(&mut ctx(0.0, ts)), &trade);
    }
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    // the held reply, applied or answered by its age: either way the supervisor goes on to the queue
    let _ = next_reply(&mut rx, Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        (handle.status(), handle.last_reason()),
        (RemoteStatus::Running, None),
        "no restart"
    );
}

/// The mount going away while its reply is held (its lane never came) ends the supervisor (the child's pipe closes),
/// answers nothing (no strategy is left to hear it) and opens the mount's gate: the hold's wait ends with the mount, and
/// leaves no core mint waiting.
#[test]
fn a_mount_dropped_during_a_hold_ends_and_answers_nothing() {
    let p = Placer::default();
    let (mut proxy, handle) = placer(&p);
    let gate = handle.mint_gate();
    hold_bar_one(&mut proxy, &handle, &p);
    assert!(gate.turn().is_none(), "shut: the held reply is in flight");
    drop(proxy);
    until("the child to end", || p.ended.load(Ordering::SeqCst) == 1);
    until("the gate to open", || gate.turn().is_some());
    assert!(p.heard.lock().unwrap().is_empty(), "nothing answered");
    drop(handle);
}

/// NO SPIN: while its reply waits for the lane, a strategy that places again on every `Rejected` hears nothing at all
/// (the hold answers only once the lane came), so it has nothing to loop on; once the lane is attached, the held reply
/// is answered and the re-place reaches the core.
#[test]
fn a_strategy_that_re_places_on_rejected_does_not_spin_while_its_reply_waits() {
    let p = Placer { replace: true, ..Placer::default() };
    let (mut proxy, handle) = placer(&p);
    hold_bar_one(&mut proxy, &handle, &p);
    std::thread::sleep(MAX_AGE * 3);
    assert!(p.heard.lock().unwrap().is_empty(), "no answer while the lane is not there");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    // answered by its age (its ids spent at the core), then placed again, now to it
    let mut applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the spend");
    if applied.submissions.is_empty() {
        spent(&applied);
        applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the re-place");
    }
    assert_eq!(label(&applied, 0), "r");
}

/// A child that dies inside a fill is restarted with the state it last sent, and the next child hears that
/// fill: an order's end is never lost.
#[test]
fn a_crash_restarts_with_the_state_and_hears_the_fill_again() {
    let (mut proxy, handle, mut rx, starts) =
        open(|n| if n == 0 { Mode::Panic } else { Mode::Quote });
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 1.0,
        commission: 0.0,
        timestamp: 1,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: Some(id(7)),
        rebalance_strategy_id: None,
    };
    proxy.load_state(&fills_state(4)).expect("the proxy answers Ok: the child loads it");
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0)); // the first child panics here
    proxy.on_fill(&mut LiveBroker::new(&mut ctx(0.0, 2)), &fill);
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the fill's cancel");
    // the fresh child hears the CURRENT status first (`Open::retell`, decision 0305), then the fill
    assert_eq!(said(&applied), ["status:active", "fill"]);
    assert_eq!(applied.cancels, [id(7)], "the order the fill named, pulled by its id");
    until("the state", || proxy.save_state() == Some(fills_state(5)));
    assert_eq!(handle.status(), RemoteStatus::Running);
}

/// Five crashes in the window stop the mount: no more restarts, events dropped, nothing cancelled.
#[test]
fn a_crash_loop_stops_the_mount() {
    let (mut proxy, handle, mut rx, starts) = open(|_| Mode::Panic);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut ts = 0;
    while !matches!(handle.status(), RemoteStatus::Stopped { .. }) {
        assert!(Instant::now() < deadline, "no crash loop: {}", handle.status());
        ts += 1;
        proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, ts)), &bar(ts, 1.0));
        std::thread::sleep(Duration::from_millis(50));
    }
    let RemoteStatus::Stopped { reason } = handle.status() else { unreachable!() };
    assert!(reason.starts_with("crash loop: "), "{reason}");
    assert_eq!(starts.load(Ordering::SeqCst), CRASH_LIMIT);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, ts + 1)), &bar(ts + 1, 1.0));
    assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none());
}

/// A child that refuses the open (its file did not load) leaves the mount unopened, in the child's words, with the
/// id of a declared refusal kept across the pipe (`FromChild::Refused::id`) and none invented for free text.
#[test]
fn a_refused_open_is_the_mounts_reason() {
    use vike_utility::errors::{CarriedRefusal, Declared};
    let refused_with = |refusal: CarriedRefusal| -> Launcher {
        Box::new(move || {
            let (child_in, to_child) = std::io::pipe()?;
            let (from_child, child_out) = std::io::pipe()?;
            let refusal = refusal.clone();
            std::thread::spawn(move || {
                let _ = serve::<Probe, _, _>(child_in, child_out, BUILD, None, |_| Err(refusal));
            });
            Ok(Launched {
                child: Box::new(ThreadChild),
                to_child: Box::new(to_child),
                from_child: Box::new(from_child),
                reasons: None,
                ring: None,
            })
        })
    };
    let declared = CarriedRefusal::new(
        Some("strategy.sandbox.not_created".into()),
        "`x.rs` did not build from its params and mount facts".into(),
    );
    let Err(reason) = RemoteStrategy::open(spec(), refused_with(declared)) else {
        panic!("it opened")
    };
    assert_eq!(reason.declared_id(), Some("strategy.sandbox.not_created"), "{reason}");
    assert!(
        reason.to_string().starts_with("refused: `x.rs` did not build from its params"),
        "the bare words: {reason}"
    );
    let Err(reason) = RemoteStrategy::open(spec(), refused_with("built for version 7".into()))
    else {
        panic!("it opened")
    };
    assert_eq!(reason.declared_id(), None, "free text has no id: {reason}");
    let reason = reason.to_string();
    assert!(reason.contains("built for version 7"), "{reason}");
}

/// Hears trades and order ends, in order, and has every trade's order refused by the core's drain (an
/// order end the core delivers as a CONSEQUENCE of applying the hook's orders).
struct Ledger(Arc<std::sync::Mutex<Vec<String>>>);

/// The strategy's own refusal of the trade at `at` (a stand-in id), its time the one param: what crosses the child
/// pipe and comes back in the `Denied` (SPEC_NO_TEXT §2.2).
fn refused_at(at: i64) -> vike_errors::ErrorCode {
    let params = [vike_errors::ParamValue::Int(at)];
    vike_errors::ErrorCode::new(vike_errors::ErrorId(1), &params).expect("one param")
}

impl<B: OrderBroker> Strategy<B> for Ledger {
    fn on_tick_trade(&mut self, b: &mut B, t: &vike_marketdata::TickTrade) {
        self.0.lock().unwrap().push(format!("trade {}", t.timestamp));
        let label = format!("t{}", t.timestamp);
        b.deny(SymbolId::OWN, &label, 1.0, refused_at(t.timestamp));
    }
    fn on_order_event(&mut self, _b: &mut B, e: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { error, .. } = &e.kind
            && let [vike_errors::ParamValue::Int(at)] = error.written().params()
        {
            self.0.lock().unwrap().push(format!("refused {at}"));
        }
    }
}

/// What a mount on a REAL core hears when three trades arrive back to back: in-process, or sandboxed.
fn heard_on_a_core(sandboxed: bool) -> Vec<String> {
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (strategy, remote) = if sandboxed {
        let log = Arc::clone(&heard);
        let ring = ringed();
        let launcher: Launcher = Box::new(move || {
            let log = Arc::clone(&log);
            thread_child(ring, move |child_in, child_out, ring| {
                let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((Ledger(log), None)));
            })
        });
        let (proxy, remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
        (Box::new(proxy) as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, Some(remote))
    } else {
        (
            Box::new(Ledger(Arc::clone(&heard)))
                as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
            None,
        )
    };
    let engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        crate::test_support::doubles::NoopClient,
        Venue::Sim,
        "BTCUSDT",
    );
    let mount = vike_core::Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: match &remote {
            Some(remote) => vike_core::StrategyMounted::gated(strategy, remote.mint_gate()),
            None => strategy.into(),
        },
    };
    let core = vike_core::spawn_core(
        engine,
        vike_core::CoreConfig { strategy: Some(mount), ..vike_core::CoreConfig::default() },
    );
    if let Some(remote) = &remote {
        remote.attach(core.event_sender());
    }
    for ts in 1..=3 {
        let trade = vike_marketdata::TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 100.0,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        };
        let update = vike_execution::TradeUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            trade,
            lane: vike_execution::TickLaneNo::NONE,
        };
        core.tick_sender().trade(update).unwrap();
    }
    until("six things heard", || heard.lock().unwrap().len() >= 6);
    core.shutdown_and_join();
    heard.lock().unwrap().clone()
}

/// THE ORDER (ruling 4 of the F5 review): a sandboxed mount hears every consequence of its orders (here
/// the core's refusal of each) BEFORE the next hook, exactly as in-process, although the next trades
/// reached the core while its reply was still travelling.
#[test]
fn a_sandboxed_mount_hears_its_orders_consequences_in_the_in_process_order() {
    let in_process = heard_on_a_core(false);
    assert_eq!(
        in_process,
        ["trade 1", "refused 1", "trade 2", "refused 2", "trade 3", "refused 3"],
        "the in-process order this pins"
    );
    assert_eq!(heard_on_a_core(true), in_process);
}

/// Hears its trades, its start and its stop, in order, and quotes on each trade; its answer to the FIRST trade is
/// slow, so a stop the core makes meanwhile meets that answer still travelling.
struct SlowQuoter(Arc<Mutex<Vec<String>>>);

impl<B: OrderBroker> Strategy<B> for SlowQuoter {
    fn on_tick_trade(&mut self, b: &mut B, t: &vike_marketdata::TickTrade) {
        self.0.lock().unwrap().push(format!("trade {}", t.timestamp));
        if t.timestamp == 1 {
            std::thread::sleep(Duration::from_millis(300));
        }
        b.place(SymbolId::OWN, "q", 1, 1.0, OrderPlacement::Limit { price: 90.0 }, false);
    }
    fn on_start(&mut self, _b: &mut B) {
        self.0.lock().unwrap().push("start".to_string());
    }
    fn on_stop(&mut self, _b: &mut B) {
        self.0.lock().unwrap().push("stop".to_string());
    }
}

/// **A sandboxed mount the `stop` policy stops with an answer in flight runs again on `resume`** (decision 0305,
/// `vike_core`'s `mount_policy.rs`): the core applies that late answer as a stopped mount's (its opening quote
/// refused) and ACKS it, so the supervisor hands the child its `on_stop`, then the resume's `on_start`, then the
/// next trade (the mount's first `on_start` came before its first trade, as a backtest's before its first bar). An answer dropped without its ack left the supervisor waiting for good and a resumed mount deaf.
#[test]
fn a_stopped_sandboxed_mount_with_an_answer_in_flight_hears_hooks_again_after_resume() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&heard);
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let log = Arc::clone(&log);
        thread_child(ring, move |child_in, child_out, ring| {
            let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((SlowQuoter(log), None)));
        })
    });
    let (proxy, remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        crate::test_support::doubles::NoopClient,
        Venue::Sim,
        "BTCUSDT",
    );
    let mount = vike_core::Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: vike_core::StrategyMounted::gated(Box::new(proxy), remote.mint_gate()),
    };
    let core = vike_core::spawn_core(
        engine,
        vike_core::CoreConfig {
            strategy: Some(mount),
            mount_not_active_policies: [(
                vike_model::MountId::new("sim__BTCUSDT__1m"),
                vike_model::NotActivePolicy::Stop,
            )]
            .into_iter()
            .collect(),
            ..vike_core::CoreConfig::default()
        },
    );
    remote.attach(core.event_sender());
    let trade = |ts: i64| vike_execution::TradeUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        trade: vike_marketdata::TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 100.0,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    core.tick_sender().trade(trade(1)).unwrap();
    until("the first trade at the child", || heard.lock().unwrap().iter().any(|h| h == "trade 1"));
    // the stop lands while the child still answers trade 1
    core.send_command(vike_execution::Command::SetTradingState(vike_model::TradingState::Halted));
    until("the stop at the child", || heard.lock().unwrap().iter().any(|h| h == "stop"));
    core.send_command(vike_execution::Command::ResumeMount { mount_id: "sim__BTCUSDT__1m".into() });
    let starts = || heard.lock().unwrap().iter().filter(|h| *h == "start").count();
    until("the resume's start at the child", || starts() == 2);
    core.tick_sender().trade(trade(2)).unwrap();
    until("the next trade at the child", || heard.lock().unwrap().iter().any(|h| h == "trade 2"));
    core.shutdown_and_join();
    // `on_start` before the first hook (the live lifecycle is the backtest's), and again at the resume
    assert_eq!(*heard.lock().unwrap(), ["start", "trade 1", "stop", "start", "trade 2"]);
}

/// Logs its start and its bars; the FIRST child of the mount panics in its first bar.
struct CrashOnce {
    log: Arc<Mutex<Vec<String>>>,
    panics: bool,
}

impl<B: OrderBroker> Strategy<B> for CrashOnce {
    fn on_start(&mut self, _b: &mut B) {
        self.log.lock().unwrap().push("start".to_string());
    }
    fn on_bar(&mut self, _b: &mut B, bar: &Bar) {
        assert!(!self.panics, "the first child dies in its first bar");
        self.log.lock().unwrap().push(format!("bar {}", bar.timestamp));
    }
}

/// **A sandboxed child's crash restart is no start** (`vike_model::Strategy::on_start`'s doc): the mount it serves
/// goes on in the node, so the child opened again with its last state hears no second `on_start`, and goes on
/// hearing the mount's hooks.
#[test]
fn a_crash_restart_hands_the_child_no_second_start() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let starts = Arc::new(AtomicUsize::new(0));
    let (shared, counter) = (Arc::clone(&log), Arc::clone(&starts));
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let panics = counter.fetch_add(1, Ordering::SeqCst) == 0;
        let log = Arc::clone(&shared);
        thread_child(ring, move |child_in, child_out, ring| {
            let _ =
                serve(child_in, child_out, BUILD, ring, |_| Ok((CrashOnce { log, panics }, None)));
        })
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, _rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    proxy.on_start(&mut LiveBroker::new(&mut ctx(0.0, 1)));
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 1.0)); // the first child panics here
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 3)), &bar(3, 1.0));
    until("the next child's bar", || log.lock().unwrap().iter().any(|l| l == "bar 3"));
    let starts_heard = log.lock().unwrap().iter().filter(|l| *l == "start").count();
    assert_eq!(
        starts_heard,
        1,
        "no second start after the crash restart: {:?}",
        log.lock().unwrap()
    );
}

/// A sandboxed mount whose child records the facts of every open, with its static commission floor at `static_rate`.
fn opens_of(static_rate: Option<f64>) -> (RemoteStrategy, RemoteHandle, Opens) {
    let opens: Opens = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = Arc::clone(&opens);
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let log = Arc::clone(&log);
        thread_child(ring, move |child_in, child_out, ring| {
            let build = |open: &protocol::Open| {
                log.lock().unwrap().push(open.facts.clone());
                Ok((Probe { mode: Mode::Quote, fills: 0 }, None))
            };
            let _ = serve(child_in, child_out, BUILD, ring, build);
        })
    });
    let mut spec = spec();
    spec.facts.commission_round_trip_rate_static = static_rate;
    let (proxy, remote) = RemoteStrategy::open(spec, launcher).expect("it opens");
    (proxy, remote, opens)
}

type Opens = Arc<std::sync::Mutex<Vec<vike_model::params::MountFacts>>>;

/// The floor the IN-PROCESS maker was re-armed to for the same account (`vike_market_making::commission_floor_rearm` over its
/// params bag at the static lane's floor), or `None` when it kept its maker.
fn in_process_floor(
    static_rate: f64,
    schedule: Option<vike_model::CommissionSchedule>,
) -> Option<f64> {
    let mut params = vike_model::params::Params::default();
    params.insert("commission_round_trip_rate", static_rate);
    let armed = vike_market_making::commission_floor_rearm(&params, schedule, "sim", "BTCUSDT")?;
    armed.get("commission_round_trip_rate").and_then(vike_model::params::ParamValue::as_f64)
}

/// F6b's finding 2: a sandboxed maker gets the SAME commission floor as the in-process one for the same account, at
/// the same moment (the assembly's re-arm, before the core runs): the account's own rate rebuilds the file
/// with it in its facts when the in-process law moves the floor, and leaves the file as it opened when it
/// does not (a rate equal to the static lane's, a shape with no flat rate, no engine answering).
#[test]
fn a_sandboxed_maker_is_re_armed_to_the_in_process_floor() {
    let static_rate = 0.0004; // 2 bps a side, the static lane
    let account =
        vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 1.0, taker_bps: 5.5 };
    let (_proxy, remote, opens) = opens_of(Some(static_rate));
    assert!(remote.commission_rearm()(Some(account)).is_none(), "the mount keeps its proxy");
    let opened = opens.lock().unwrap().clone();
    assert_eq!(opened.len(), 2, "the file was rebuilt once: {opened:?}");
    assert_eq!(opened[0].commission_round_trip_rate_account, None, "it opened at the static lane");
    let expected = in_process_floor(static_rate, Some(account));
    assert_eq!(expected, Some(0.0002), "the in-process maker's re-armed floor");
    assert_eq!(opened[1].commission_round_trip_rate_account, expected, "the same floor, sandboxed");
    assert_eq!(
        opened[1].commission_round_trip_rate_static,
        Some(static_rate),
        "the rest of the facts stay"
    );

    for schedule in [
        Some(vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.5 }),
        Some(vike_model::CommissionSchedule::Free),
        None,
    ] {
        assert_eq!(in_process_floor(static_rate, schedule), None, "in-process keeps its maker");
        let (_proxy, remote, opens) = opens_of(Some(static_rate));
        assert!(remote.commission_rearm()(schedule).is_none());
        assert_eq!(opens.lock().unwrap().len(), 1, "nothing rebuilt at {schedule:?}");
    }
}

/// Book W35: a forecast the sandboxed file publishes is recorded as its own call (not an order, so the mount's
/// symbol check does not hold it) and replayed onto the core's `LiveBroker`, which buffers it for the drain to
/// journal under the name its id stands for (the own id the mount's own). One past the universe the child refuses
/// (decision 0318): it never crosses.
#[test]
fn a_forecast_crosses_from_the_child_to_the_cores_broker() {
    let forecast = vike_model::Forecast::new(0.5, 60_000, None).unwrap();
    let mut core = ctx(0.0, 7);
    core.set_universe_names(&["BTCUSDT", "XRPUSDT"]);
    let mut child = first_child(&LiveBroker::new(&mut core));
    child.publish_forecast(SymbolId::OWN, forecast);
    child.publish_forecast(SymbolId::from_u32(1), forecast);
    child.publish_forecast(SymbolId::from_u32(2), forecast);
    assert_eq!(child.calls.len(), 2, "the one past the universe is refused in the child");
    assert!(child.calls.iter().all(|c| c.symbol().is_none()), "no symbol check holds a forecast");
    let mut core = LiveBroker::new(&mut core);
    protocol::apply_reply(std::mem::take(&mut child.calls), &mut core).expect("no order, no id");
    let named = |name: &str| (Some(name.to_string()), forecast);
    assert_eq!(core.forecasts, [named("BTCUSDT"), named("XRPUSDT")]);
    assert!(core.submissions.is_empty(), "a forecast is no order");
}

/// The child's stderr is its log's only way out of the jail: each line reaches the daemon's log under
/// the mount's id (the spread maker's break-even refusal was said there and nowhere else), the crash
/// tail still keeps the end, and a child printing per tick is held to the budget, the rest counted.
#[test]
fn the_childs_stderr_lines_reach_the_daemons_log_within_a_budget() {
    let refusal = "2026-11-19T07:12:25Z  WARN strategy_file: maker HOLDING: no half-spread is both \
                   under max_half_spread_ticks and above the round-trip commission \
                   break_even_half_spread=12.73 max_half_spread=6.0";
    let mut stderr = format!("{refusal}\n");
    for i in 0..100 {
        stderr.push_str(&format!("tick {i}\n"));
    }
    stderr.push_str("a last line with no newline");
    let tail = std::sync::Mutex::new(std::collections::VecDeque::new());
    let ((), events) = vike_log::capture::captured(|| {
        supervisor::read_reasons(stderr.as_bytes(), &tail, "bybit__BTCUSDT_P__1m");
    });
    let logged: Vec<&str> = events
        .iter()
        .filter(|e| e.level == tracing::Level::INFO)
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(logged.len(), 60, "the budget holds a per-tick printer: {logged:?}");
    assert_eq!(logged[0], format!("sandboxed strategy: {refusal}"), "the line, whole");
    assert!(
        events
            .iter()
            .all(|e| e.fields.get("mount_id").map(String::as_str) == Some("bybit__BTCUSDT_P__1m")),
        "every line names its mount: {events:?}"
    );
    let dropped: Vec<_> = events.iter().filter(|e| e.level == tracing::Level::WARN).collect();
    assert_eq!(dropped.len(), 1, "the rest are counted once: {events:?}");
    assert_eq!(dropped[0].fields.get("dropped").map(String::as_str), Some("42"));
    let tail: Vec<u8> = tail.into_inner().expect("not poisoned").into_iter().collect();
    assert!(tail.ends_with(b"a last line with no newline"), "the crash tail keeps the end");
}

// The lean pipe (2026-11-19, decision 0281's amendment of that day): positional messages behind a build
// check, and the state as the text the strategy wrote.

/// `msg` framed as the pipe framed it before 2026-11-19: every struct a map of its field names.
fn named_frame<T: serde::Serialize>(msg: &T) -> Vec<u8> {
    let body = rmp_serde::to_vec_named(msg).expect("msgpack");
    let mut bytes = u32::try_from(body.len()).expect("a frame").to_be_bytes().to_vec();
    bytes.extend(body);
    bytes
}

/// `msg` framed as the pipe frames it.
fn frame<T: serde::Serialize>(msg: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    child_pipe::write_message(&mut bytes, msg).expect("a frame");
    bytes
}

/// A closed row; with an empty `tag` its body leaves `TradeClosedRow::tag` out (second of thirteen).
fn closed_row(tag: &str, net: f64) -> vike_model::TradeClosedRow {
    vike_model::TradeClosedRow {
        symbol: "BTCUSDT".into(),
        tag: tag.into(),
        side: -1,
        entry_timestamp: 1_000,
        entry_bar: 2,
        entry_price: 100.0,
        exit_timestamp: 2_000,
        exit_bar: 3,
        exit_price: 99.5,
        qty: 0.25,
        pnl: 0.125,
        commission: 0.01,
        net,
    }
}

/// A group leg; with no `trail` its body leaves `OrderListLeg::trail` out (sixth of twelve).
fn leg(trail: Option<f64>) -> vike_model::OrderListLeg {
    vike_model::OrderListLeg {
        side: -1,
        qty: 2.0,
        order_type: vike_model::OrderType::default(),
        price: Some(101.0),
        trigger_price: None,
        trail,
        reduce_only: true,
        time_in_force: vike_model::TimeInForce::default(),
        parent: Some(0),
        contingency: None,
        linked: vec![0],
        order_client_id: None,
    }
}

/// The maker's params with a ladder and no refresh tolerance, both left out of a body when `None`.
fn maker_params() -> vike_model::StrategyParams {
    vike_model::StrategyParams::SpreadMaker(vike_model::SpreadMakerParams {
        qty: 0.001,
        half_spread: 1.5,
        target_inventory: 0.0,
        max_inventory: 0.01,
        skew: 0.5,
        fill_window_ms: 60_000,
        net_fill_threshold: 0.002,
        suppress_cooldown_ms: 30_000,
        style: vike_model::QuoteStyle::default(),
        depth_levels: 3,
        tick_size: 0.1,
        filter_own: true,
        avellaneda_stoikov: None,
        refresh_tolerance: None,
        ladder: Some(vike_model::LadderParams {
            levels: 3,
            offset_step: 2.0,
            offset_unit: vike_model::LadderOffsetUnit::default(),
            size_profile: vike_model::LadderSizeProfile::default(),
            size_ratio: 1.5,
        }),
        reward: None,
        toxicity: None,
    })
}

fn quote(bid: f64) -> vike_marketdata::TickQuote {
    vike_marketdata::TickQuote {
        timestamp: 5,
        local_timestamp: 6,
        bid,
        ask: bid + 1.0,
        bid_size: 1.0,
        ask_size: 2.0,
        symbol: "BTCUSDT".into(),
    }
}

/// A book of `levels` a side around `mid`.
fn book(mid: f64, levels: usize) -> vike_marketdata::L2Book {
    let side = |sign: f64| -> Vec<vike_marketdata::L2BookLevel> {
        (1..=levels)
            .map(|k| vike_marketdata::L2BookLevel::new(mid + sign * 0.1 * k as f64, k as f64 * 0.5))
            .collect()
    };
    let mut book = vike_marketdata::L2Book::new(0.1);
    book.apply_snapshot(7, &side(-1.0), &side(1.0));
    book
}

/// One of every hook, at `i`, the optional fields both ways.
fn every_hook(i: i64) -> Vec<Hook> {
    let price = 100.0 + i as f64 * 0.5;
    let fill = |order: Option<u64>, rebalance: Option<u64>| vike_model::Fill {
        side: -1,
        size: 0.5,
        price,
        commission: 0.01,
        timestamp: i,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        // not the default, so the pipe is seen to carry it
        mode: vike_model::FillMode::Close,
        order_strategy_id: order.and_then(OrderStrategyId::new),
        rebalance_strategy_id: rebalance.and_then(OrderStrategyId::new),
    };
    let order_event = |order: Option<u64>, rebalance: Option<u64>, kind| {
        Hook::OrderEvent(vike_model::OrderEvent {
            order_strategy_id: order.and_then(OrderStrategyId::new),
            rebalance_strategy_id: rebalance.and_then(OrderStrategyId::new),
            kind,
        })
    };
    vec![
        Hook::Start,
        Hook::Bar(Bar { symbol: Some("BTCUSDT.BYBIT".into()), ..bar(i, price) }),
        Hook::TickQuote(quote(price)),
        Hook::TickTrade(vike_marketdata::TickTrade {
            timestamp: i,
            local_timestamp: i + 1,
            price,
            size: 0.25,
            is_buyer_maker: i % 2 == 0,
            symbol: Default::default(),
        }),
        Hook::OrderBook(Arc::new(book(price, 3))),
        Hook::Fill(fill(None, None)),
        Hook::Fill(fill(Some(3), Some(2))),
        Hook::FeedStatus(vike_model::FeedStatus::Stale),
        Hook::TradingStatus(PipeStatus::of(
            vike_model::TradingStatus::new(
                vike_model::accounts::account_keys::AccountRef::from_word("bybit#HEDGE").ok(),
                vike_model::TradingState::Halted,
                vike_model::TradingStatusCause::of_arming(vike_model::ArmingBlock::NoCredentials)
                    .expect("a block it does not run under"),
                i,
            )
            .expect("a cause at its step"),
        )),
        Hook::Mark(vike_model::TickMark {
            symbol: vike_marketdata::Symbol::new("btcusdt"),
            price,
            timestamp: i,
        }),
        Hook::ReferenceQuote { venue: Venue::Binance, quote: quote(price - 1.0) },
        Hook::Flow(vike_model::FlowToxicity { bid: 0.25, ask: 0.75, timestamp: i }),
        order_event(
            None,
            None,
            vike_model::OrderEventKind::Canceled {
                cause: vike_model::events::CancelCause::Venue,
                error: None,
            },
        ),
        order_event(Some(4), Some(2), vike_model::OrderEventKind::Filled),
        order_event(
            Some(3),
            None,
            vike_model::OrderEventKind::Denied {
                error: vike_errors::NestedError::new(
                    vike_model::RefusalOrderDenial::Halted.error_code(),
                ),
                denial: vike_model::RefusalOrderDenial::Halted,
            },
        ),
        order_event(
            Some(3),
            None,
            vike_model::OrderEventKind::ModifyDenied {
                error: vike_errors::NestedError::new(
                    vike_model::RefusalOrderDenial::Halted.error_code(),
                ),
                denial: vike_model::RefusalOrderDenial::Halted,
            },
        ),
        order_event(
            Some(4),
            None,
            vike_model::OrderEventKind::ModifyRejected {
                error: vike_errors::NestedError::new(
                    vike_model::RefusalOrder::ModifyRefused.error_code(),
                ),
            },
        ),
        Hook::ParamsUpdated(Box::new(maker_params())),
        Hook::LoadState(StrategyState::from_json_value(&serde_json::json!({ "fills": i }))),
        // `ABI_VERSION` 17's step: its bars by slot, a slot with none included
        Hook::BarStep(Box::new(super::protocol::BarStepCopy {
            timestamp: 60_000 * i,
            bars: vec![
                Some(Bar { symbol: Some("ETHUSDT".into()), ..bar(60_000 * i, 100.0) }),
                None,
                Some(bar(60_000 * i, 101.0)),
            ],
            joined: Vec::new(),
            left: Vec::new(),
            symbols: Vec::new(),
        })),
        // an account rule's cut (sdk-17): its id and both sizes, by value
        Hook::OrderResized {
            order: OrderStrategyId::new(5).expect("an id"),
            asked: 10.0,
            sent: 6.0,
        },
        // a live mount's warm bar (decision 0195's item 9), its symbol crossing as its index as a live bar's
        Hook::BarWarm(Bar { symbol: Some("BTCUSDT.BYBIT".into()), ..bar(i, price) }),
        Hook::Stop,
    ]
}

/// What the child of a hand-built stream holds: its bars, its closed rows, its names, whether it was told the
/// universe.
#[derive(Default)]
struct Held {
    bars: usize,
    closed: usize,
    names: SentNames,
    universe: bool,
}

impl Held {
    /// Event `sequence` (`i` its clock) carrying `hook` as the supervisor sends it: its view ([`Self::view_at`]; none
    /// for a state), the universe on the first, every name numbered.
    fn event(
        &mut self,
        sequence: u64,
        i: i64,
        hook: Hook,
        order_ids_floor: Option<OrderStrategyId>,
    ) -> ToChild {
        let mut view = (!matches!(hook, Hook::LoadState(_))).then(|| self.view_at(i, &hook));
        if let Some(view) = &mut view
            && !self.universe
        {
            self.universe = true;
            view.universe = Some(vec![self.names.number("BTCUSDT".into())]);
        }
        let (hook, symbol) = self.names.hook(hook);
        let names = self.names.fresh();
        ToChild::Event(Box::new(Event { sequence, hook, view, order_ids_floor, names, symbol }))
    }

    /// The view of event `i`: a bar appends one, every third event appends a closed row (untagged and tagged in
    /// turn), and a row's NaN crosses.
    fn view_at(&mut self, i: i64, hook: &Hook) -> View {
        let status = if i % 2 == 0 {
            vike_model::TradingStatus::default()
        } else {
            vike_model::TradingStatus::new(
                Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Bybit)),
                vike_model::TradingState::Reducing,
                vike_model::TradingStatusCause::AwaitingReconcile,
                i,
            )
            .expect("a cause at its step")
        };
        let row = ViewRow { trading_status: self.names.status(status), ..view_row(i) };
        let bars = match hook {
            Hook::Bar(b) => {
                self.bars += 1;
                let mut bar = b.clone();
                let symbol = bar.symbol.take().map(|s| self.names.number(s));
                let symbols = Vec::new();
                vec![SeriesDelta {
                    place: 0,
                    from: self.bars - 1,
                    bars: vec![bar],
                    symbol,
                    symbols,
                }]
            }
            _ => Vec::new(),
        };
        let mut rows = if i % 3 == 0 {
            vec![closed_row(if i % 2 == 0 { "" } else { "bid" }, i as f64 * 0.01)]
        } else {
            Vec::new()
        };
        // each row's symbol crosses as its index, as the supervisor's `Sent` numbers it
        let closed_symbols =
            rows.iter_mut().map(|row| self.names.number(std::mem::take(&mut row.symbol))).collect();
        let closed_from = self.closed;
        self.closed += rows.len();
        View {
            rows: vec![row],
            places: None,
            seq: 0,
            equity: 1_000.0 + i as f64,
            index: self.bars,
            now: i,
            bars,
            inputs: Vec::new(),
            closed_from,
            closed: rows,
            closed_symbols,
            trading_status: PipeStatus::default(),
            leverage_ceiling: vike_model::LeverageCeiling::default(),
            universe: None,
            perp_metrics: Vec::new(),
        }
    }
}

/// A view row at `i`, its status `Active` on no route.
fn view_row(i: i64) -> ViewRow {
    ViewRow {
        position: (i % 5) as f64,
        price: 100.0 + i as f64,
        average_price: if i % 4 == 0 { f64::NAN } else { 100.0 },
        data_delay: (i % 2 == 0).then_some(vike_model::StreamDelay::Delayed { lag_ms: None }),
        grid: Some(vike_model::Grid {
            tick_size: Some(0.1),
            lot_size: None,
            min_notional: Some(5.0),
            min_qty: None,
        }),
        contract_value: Some(vike_model::ContractValue::default()),
        market_day: if i % 3 == 0 {
            vike_model::MarketDayKind::FxWeek
        } else {
            vike_model::MarketDayKind::Utc
        },
        trading_status: PipeStatus::default(),
    }
}

fn open_message(state: Option<&str>, order_ids_floor: Option<u64>) -> ToChild {
    ToChild::Open(Box::new(Open {
        file: "market_making/maker.rs".into(),
        params: "qty = 0.001\n".into(),
        facts: vike_model::params::MountFacts {
            tick_size: Some(0.1),
            commission_round_trip_rate_static: Some(0.0004),
            ..spec().facts
        },
        state: state.map(json_state),
        retell: false,
        order_ids_floor: order_ids_floor.and_then(OrderStrategyId::new),
    }))
}

/// The state whose document is the JSON `text` (msgpack with field names).
fn json_state(text: &str) -> StrategyState {
    StrategyState::from_json_value(&serde_json::from_str(text).expect("the test's JSON"))
}

/// One of every message each way, the optional fields both ways.
fn every_message() -> (Vec<ToChild>, Vec<FromChild>) {
    let mut to_child =
        vec![open_message(Some(r#"{"fills": [1, 2.5]}"#), Some(40)), open_message(None, None)];
    // facts stating no symbol, venue or interval leave them out: only the named island keeps the rest in place
    let ToChild::Open(bare) = open_message(None, None) else { unreachable!("an open") };
    let facts = vike_model::params::MountFacts { tick_size: Some(0.1), ..Default::default() };
    to_child.push(ToChild::Open(Box::new(Open { facts, ..*bare })));
    let mut held = Held::default();
    for (n, hook) in (0_i64..).zip(every_hook(3)) {
        let (sequence, order_ids_floor) =
            (n.unsigned_abs(), OrderStrategyId::new(n.unsigned_abs()));
        to_child.push(held.event(sequence, n, hook, order_ids_floor));
    }
    let forecast = |value, confidence| {
        vike_model::Forecast::new(value, 60_000, confidence).expect("a forecast")
    };
    let calls = vec![
        BrokerCall::Place {
            id: id(1),
            symbol: 0,
            label: "bid".into(),
            side: 1,
            qty: 0.5,
            order: OrderPlacement::Limit { price: 99.5 },
            reduce_only: false,
        },
        BrokerCall::Place {
            id: id(2),
            symbol: 1,
            label: "peg".into(),
            side: -1,
            qty: 0.5,
            order: OrderPlacement::Pegged {
                peg: vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Mid, offset: -0.1 },
            },
            reduce_only: true,
        },
        BrokerCall::Place {
            id: id(3),
            symbol: 0,
            label: String::new(),
            side: 1,
            qty: 0.5,
            order: OrderPlacement::TakeProfit { trigger: 105.0, limit: None },
            reduce_only: false,
        },
        BrokerCall::PlaceGroup {
            first: Some(id(4)),
            symbol: 1,
            legs: vec![("entry".into(), leg(None)), ("trail".into(), leg(Some(1.5)))],
        },
        BrokerCall::PlaceGroup { first: None, symbol: 0, legs: Vec::new() },
        BrokerCall::Modify {
            order: id(1),
            new_qty: None,
            new_price: Some(99.6),
            new_trigger: None,
        },
        BrokerCall::Cancel { order: id(2) },
        BrokerCall::Deny {
            id: id(6),
            symbol: 0,
            label: "x".into(),
            qty: 1.0,
            error: vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
        },
        BrokerCall::PublishForecast { symbol: 0, forecast: forecast(0.5, None) },
        BrokerCall::PublishForecast { symbol: 1, forecast: forecast(-0.5, Some(0.9)) },
        BrokerCall::Rebalance {
            id: id(7),
            label: "rb".into(),
            legs: REBALANCE_LEGS.iter().map(|&(s, w)| (s.get(), w)).collect(),
            options: REBALANCE_OPTIONS,
        },
        BrokerCall::Rebalance {
            id: id(9),
            label: String::new(),
            legs: Vec::new(),
            options: RebalanceOptions::default(),
        },
        BrokerCall::PlaceOnTerms {
            id: id(10),
            symbol: 1,
            label: "gtd".into(),
            side: 1,
            qty: 0.5,
            order: OrderPlacement::Limit { price: 99.5 },
            reduce_only: false,
            terms: TERMS,
        },
        BrokerCall::PlaceOnTerms {
            id: id(11),
            symbol: 0,
            label: String::new(),
            side: -1,
            qty: 0.5,
            order: OrderPlacement::Market,
            reduce_only: true,
            terms: OrderTerms::default(),
        },
    ];
    let from_child = vec![
        FromChild::Opened(Box::new(Opened {
            symbols: vec!["ETHUSDT".into()],
            inputs: vec!["funding".into()],
            warmup: 3,
            state: Some(json_state("{}")),
            params: Some(Box::new(maker_params())),
            echo: Some(vec![("qty".into(), "0.001".into())]),
            hears_bar_steps: true,
            hears_order_events: false,
            hears: vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::TICKS).bits(),
            ring: true,
        })),
        FromChild::Opened(Box::new(Opened {
            symbols: Vec::new(),
            inputs: Vec::new(),
            warmup: 0,
            state: None,
            params: None,
            echo: None,
            hears_bar_steps: false,
            hears_order_events: true,
            hears: vike_model::StrategyHears::ALL.bits(),
            ring: false,
        })),
        FromChild::Refused { reason: "built for version 7".into(), id: None },
        FromChild::Refused {
            reason: "`x.rs` did not build from its params and mount facts".into(),
            id: Some("strategy.sandbox.not_created".into()),
        },
        FromChild::Reply { sequence: 7, calls },
        FromChild::Reply { sequence: 8, calls: Vec::new() },
        FromChild::State {
            state: Some(json_state(r#"{"fills": 5, "note": "café"}"#)),
            params: Some(Box::new(maker_params())),
        },
        FromChild::State { state: None, params: None },
    ];
    (to_child, from_child)
}

/// `Opened::hears` is LAST and defaulted: the answer of an older child, which sends none, opens hearing every kind,
/// never none, and its other fields read where they were.
#[test]
fn an_opened_of_an_older_child_hears_every_kind() {
    #[derive(serde::Serialize)]
    struct OpenedBefore {
        symbols: Vec<String>,
        inputs: Vec<String>,
        warmup: usize,
        state: Option<vike_model::StrategyState>,
        #[serde(with = "vike_hub_protocol::child_pipe::named")]
        params: Option<Box<vike_model::StrategyParams>>,
        echo: Option<Vec<(String, String)>>,
        hears_bar_steps: bool,
        hears_order_events: bool,
    }
    let before = OpenedBefore {
        symbols: vec!["ETHUSDT".into()],
        inputs: Vec::new(),
        warmup: 2,
        state: None,
        params: None,
        echo: None,
        hears_bar_steps: false,
        hears_order_events: true,
    };
    let opened: Opened =
        child_pipe::read_message(&mut frame(&before).as_slice()).expect("an older child's answer");
    assert_eq!(opened.hears, vike_model::StrategyHears::ALL.bits(), "every kind, never none");
    assert_eq!((opened.symbols, opened.warmup), (vec!["ETHUSDT".to_string()], 2));
    assert!(opened.hears_order_events && !opened.hears_bar_steps);
    assert!(!opened.ring, "an older child attached no shared ring: its hooks cross the pipe");
}

/// Every message, each way, reads back from the positional pipe as it reads back named (the pipe before
/// 2026-11-19), field for field, and in fewer bytes. The payloads that leave a field out in the MIDDLE of
/// a struct cross named inside (`vike_hub_protocol::child_pipe::named`), and the end shows why: positional alone, a closed
/// row with no tag reads its later fields into the wrong slots.
#[test]
fn every_message_crosses_positional_as_it_crosses_named() {
    fn both<T>(msg: &T) -> (usize, usize)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug,
    {
        let (positional, named) = (frame(msg), named_frame(msg));
        let a: T = child_pipe::read_message(&mut positional.as_slice()).expect("positional reads");
        let b: T = child_pipe::read_message(&mut named.as_slice()).expect("named reads");
        let want = format!("{msg:?}");
        assert_eq!(format!("{a:?}"), want, "positional");
        assert_eq!(format!("{b:?}"), want, "named");
        (positional.len(), named.len())
    }
    let (to_child, from_child) = every_message();
    let (mut positional, mut named) = (0, 0);
    for (p, n) in to_child.iter().map(both).chain(from_child.iter().map(both)) {
        assert!(p <= n, "positional is never the larger: {p} > {n}");
        (positional, named) = (positional + p, named + n);
    }
    assert!(positional < named, "{positional} B positional, {named} B named");
    let row = closed_row("", 1.0);
    let bare = rmp_serde::to_vec(&row).expect("msgpack");
    let back = rmp_serde::from_slice::<vike_model::TradeClosedRow>(&bare);
    assert!(!back.is_ok_and(|back| back == row), "without the island this row does not cross");
}

/// What the sandbox pipe writes as TEXT today, each with its reason (`vike_hub_protocol::test_support::wire_text`): every
/// value of ours crosses as a number (`remote_strategy/protocol/codes.rs`), so what stays is a person's or a strategy's
/// words, a setting's, a name declared once, the build check's, and the one block word below.
const SANDBOX_PIPE_TEXT: &[(&str, &str)] = {
    use vike_hub_protocol::test_support::wire_text::{BUILD, ONCE, PERSON, SETTINGS, USER};
    /// A not-running account's arming block (`NotRunningReason::Arming`): its serde reads only its word, the strategy
    /// ABI carries it as that word too (`TradingStatusAbi::block`), and only a not-running account's status names one.
    const BLOCK_WORD: &str = "an arming block's word, as the strategy ABI carries it";
    &[
        ("(root): text", BUILD),
        ("BrokerCall::Deny.0: text", USER),
        ("BrokerCall::Place.0: text", USER),
        ("BrokerCall::PlaceGroup.0: text", USER),
        ("BrokerCall::PlaceOnTerms.0: text", USER),
        ("BrokerCall::Rebalance.0: text", USER),
        ("Event.names: text", ONCE),
        // the open's refusal: its words and its declared id, which the mount's NOT RUNNING row shows
        ("FromChild::Refused.0: text", PERSON),
        ("FromChild::State.0 island.SpreadMaker.ladder.offset_unit: text", SETTINGS),
        ("FromChild::State.0 island.SpreadMaker.ladder.size_profile: text", SETTINGS),
        ("FromChild::State.0 island.SpreadMaker.style: text", SETTINGS),
        ("FromChild::State.0 island.note: text", USER),
        ("Hook::ParamsUpdated.0 island.SpreadMaker.ladder.offset_unit: text", SETTINGS),
        ("Hook::ParamsUpdated.0 island.SpreadMaker.ladder.size_profile: text", SETTINGS),
        ("Hook::ParamsUpdated.0 island.SpreadMaker.style: text", SETTINGS),
        ("NotRunningReason::Arming.0: text", BLOCK_WORD),
        ("Open.facts island.interval: text", ONCE),
        ("Open.facts island.symbol: text", ONCE),
        ("Open.facts island.venue: text", ONCE),
        ("Open.file: text", USER),
        ("Open.params: text", SETTINGS),
        ("Opened.echo: text", SETTINGS),
        ("Opened.inputs: text", ONCE),
        ("Opened.params island.SpreadMaker.ladder.offset_unit: text", SETTINGS),
        ("Opened.params island.SpreadMaker.ladder.size_profile: text", SETTINGS),
        ("Opened.params island.SpreadMaker.style: text", SETTINGS),
        ("Opened.symbols: text", ONCE),
        ("TradeClosedRow.0: text", USER),
    ]
};

/// **Every text the sandbox pipe writes is on [`SANDBOX_PIPE_TEXT`]** (the owner's rule: the wire carries numbers),
/// over [`every_message`]: a new enum crossing by its variant NAME, or a new id as a string, fails here instead of
/// in an F0 row (the market day's ~280 instructions a row a hook, 2026-12-16).
#[test]
fn every_text_on_the_sandbox_pipe_is_pinned() {
    use vike_hub_protocol::test_support::wire_text::{assert_pinned, text_sites_of};
    let (to_child, from_child) = every_message();
    let mut found = text_sites_of(&to_child);
    found.extend(text_sites_of(&from_child));
    found.extend(vike_hub_protocol::test_support::wire_text::text_sites(&BUILD));
    assert_pinned("sandbox pipe", &found, SANDBOX_PIPE_TEXT);
}

/// The messages are positional, so another build is refused before one is read, in words naming both, at
/// both ends: the tradehub's open fails with them, and the child answers nothing but its own build. A
/// first frame that is no build at all (the pipe before the check) is refused the same way.
#[test]
fn another_build_is_refused_in_words_at_both_ends() {
    let other = "git 0123abcd clean, built 2026-01-01T00:00:00Z, rustc 1.0.0, nowhere".to_string();
    let theirs = other.clone();
    let launcher: Launcher = Box::new(move || {
        let (mut child_in, to_child) = std::io::pipe()?;
        let (from_child, mut child_out) = std::io::pipe()?;
        let theirs = theirs.clone();
        std::thread::spawn(move || {
            let _ = child_pipe::write_message(&mut child_out, &theirs);
            let _ = std::io::copy(&mut child_in, &mut std::io::sink());
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    });
    let Err(reason) = RemoteStrategy::open(spec(), launcher) else {
        panic!("another build opened")
    };
    let reason = reason.to_string();
    assert!(reason.contains(&other), "{reason}");
    assert!(reason.contains(BUILD), "{reason}");

    for (first, words) in
        [(frame(&other), other.as_str()), (named_frame(&open_message(None, None)), "no build")]
    {
        let mut input = first;
        input.extend(frame(&open_message(None, None)));
        let mut output = Vec::new();
        let refused = serve(input.as_slice(), &mut output, BUILD, None, |_| {
            Ok((Probe { mode: Mode::Quote, fills: 0 }, None))
        })
        .expect_err("another build is refused");
        assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported, "{refused}");
        assert!(refused.to_string().contains(words), "{refused}");
        assert_eq!(output, frame(&BUILD), "nothing but its own build");
    }
}

/// The state crosses as the bytes the strategy encoded (msgpack with field names, decision 0296's ABI 15):
/// the tradehub keeps them as they are, hands them back byte for byte to a restarted child, and the core
/// saves exactly them, nothing decoded or re-encoded on the way, a NaN and a negative zero included.
#[test]
fn the_saved_state_crosses_as_its_bytes() {
    #[derive(serde::Serialize)]
    struct Saved {
        trades: Vec<(f64, f64)>,
        note: &'static str,
        n: u64,
        neg: f64,
    }
    let state = StrategyState::of(&Saved {
        trades: vec![(0.1 + 0.2, 1e-7), (65_000.5, f64::NAN)],
        note: "café \"q\"",
        n: u64::MAX,
        neg: -0.0,
    })
    .expect("encodes");
    struct Fixed(Mode, StrategyState);
    impl Strategy<ViewBroker> for Fixed {
        fn on_bar(&mut self, _b: &mut ViewBroker, _bar: &Bar) {
            assert!(self.0 != Mode::Panic, "the first child dies on a bar");
        }
        fn save_state(&self) -> Option<StrategyState> {
            Some(self.1.clone())
        }
    }
    let opens = Arc::new(Mutex::new(Vec::new()));
    let starts = Arc::new(AtomicUsize::new(0));
    let (log, counter, theirs) = (Arc::clone(&opens), Arc::clone(&starts), state.clone());
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        let mode =
            if counter.fetch_add(1, Ordering::SeqCst) == 0 { Mode::Panic } else { Mode::Quote };
        let (log, theirs) = (Arc::clone(&log), theirs.clone());
        thread_child(ring, move |child_in, child_out, ring| {
            let build = |open: &Open| {
                log.lock().unwrap().push(open.state.clone());
                Ok((Fixed(mode, theirs), None))
            };
            let _ = serve(child_in, child_out, BUILD, ring, build);
        })
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0)); // the first child dies here
    until("the second open", || opens.lock().unwrap().len() == 2);
    until("the restart to be said", || handle.status() == RemoteStatus::Running);
    assert_eq!(opens.lock().unwrap()[1].as_ref(), Some(&state), "handed back byte for byte");
    assert_eq!(proxy.save_state(), Some(state), "the core saves the very bytes");
}

/// A strategy file whose `save_state` bytes stop being msgpack is stopped ONCE, in those words, when the
/// changed bytes arrive: no crash, no restart (one would be handed the same bytes), nothing more reaches
/// it, and the last good state is kept. One whose state is not msgpack at its open does not mount, same
/// words. Each kind `vike_model::StrategyState::check` refuses (the check the sidecar's read and the child's
/// load door make too): a reserved marker, bytes after the value, a value cut short.
#[test]
fn a_state_that_is_not_msgpack_stops_the_mount_once() {
    /// A good state (an empty map) until the first fill, then `broken`; or `broken` from the open.
    struct Broken {
        fills: u64,
        never: bool,
        broken: Vec<u8>,
    }
    impl Strategy<ViewBroker> for Broken {
        fn on_fill(&mut self, _b: &mut ViewBroker, _fill: &vike_model::Fill) {
            self.fills += 1;
        }
        fn save_state(&self) -> Option<StrategyState> {
            let good = self.fills == 0 && !self.never;
            Some(StrategyState::from_bytes(if good { vec![0x80] } else { self.broken.clone() }))
        }
    }
    fn launcher(broken: &[u8], never: bool, starts: Arc<AtomicUsize>) -> Launcher {
        let broken = broken.to_vec();
        Box::new(move || {
            starts.fetch_add(1, Ordering::SeqCst);
            let (child_in, to_child) = std::io::pipe()?;
            let (from_child, child_out) = std::io::pipe()?;
            let broken = broken.clone();
            std::thread::spawn(move || {
                let child = Broken { fills: 0, never, broken };
                let _ = serve(child_in, child_out, BUILD, None, |_| Ok((child, None)));
            });
            Ok(Launched {
                child: Box::new(ThreadChild),
                to_child: Box::new(to_child),
                from_child: Box::new(from_child),
                reasons: None,
                ring: None,
            })
        })
    }
    const WORDS: &str = "the strategy's save_state is not valid msgpack: ";
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 1.0,
        commission: 0.0,
        timestamp: 1,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    };
    let refused: [&[u8]; 3] = [&[0x81, 0xc1], &[0x80, 0x80], &[0x92, 0x01]];
    for broken in refused {
        assert!(StrategyState::check(broken).is_err(), "{broken:02x?} is refused by the check");
        let starts = Arc::new(AtomicUsize::new(0));
        let (mut proxy, handle) =
            RemoteStrategy::open(spec(), launcher(broken, false, Arc::clone(&starts)))
                .expect("a msgpack state opens");
        proxy.on_fill(&mut LiveBroker::new(&mut ctx(0.0, 1)), &fill);
        until("the stop", || matches!(handle.status(), RemoteStatus::Stopped { .. }));
        let RemoteStatus::Stopped { reason } = handle.status() else { unreachable!() };
        assert!(reason.starts_with(WORDS), "{broken:02x?}: {reason}");
        proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 2)), &bar(2, 1.0));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(starts.load(Ordering::SeqCst), 1, "{broken:02x?}: never restarted");
        assert_eq!(handle.status(), RemoteStatus::Stopped { reason }, "stopped once, as it was");
        let kept = Some(StrategyState::from_bytes(vec![0x80]));
        assert_eq!(proxy.save_state(), kept, "the last good state is kept");

        let starts = Arc::new(AtomicUsize::new(0));
        let Err(reason) = RemoteStrategy::open(spec(), launcher(broken, true, Arc::clone(&starts)))
        else {
            panic!("a state that is not msgpack mounted: {broken:02x?}")
        };
        assert!(reason.to_string().starts_with(WORDS), "{broken:02x?}: {reason}");
        assert_eq!(starts.load(Ordering::SeqCst), 1, "{broken:02x?}: one open, no restart");
    }
}

/// The replay's child: an order verb on most hooks, made from the fields it was handed, and a state that
/// remembers what it heard, so a field read into the wrong place changes an order or the state.
#[derive(Default)]
struct Replay {
    heard: u64,
    sum: f64,
    notes: Vec<String>,
    /// The document behind the last state the serve loop read: what the pipe before 2026-11-19 carried.
    said: Arc<Mutex<Option<serde_json::Value>>>,
}

impl Replay {
    fn note(&mut self, what: String) {
        self.heard += 1;
        match self.notes.len() {
            0..8 => self.notes.push(what),
            n => self.notes[usize::try_from(self.heard).expect("small") % n] = what,
        }
    }
}

impl Strategy<ViewBroker> for Replay {
    fn on_start(&mut self, _b: &mut ViewBroker) {
        self.note("start".into());
    }
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        let held = b.bars(SymbolId::OWN).len() as f64;
        let closed = b
            .closed_trades()
            .map_or(0.0, |rows| rows.iter().map(|r| r.net + r.tag.len() as f64).sum::<f64>());
        self.sum += closed;
        self.note(format!("bar {} {:?} held {held}", bar.close, bar.symbol));
        let order = OrderPlacement::Limit { price: bar.close - 1.0 };
        b.place(SymbolId::OWN, "bid", 1, held, order, false);
    }
    fn on_tick_quote(&mut self, b: &mut ViewBroker, q: &vike_marketdata::TickQuote) {
        b.modify(id(1), None, Some(q.bid), None);
        b.modify(id(2), Some(q.ask_size), Some(q.ask), None);
    }
    fn on_tick_trade(&mut self, b: &mut ViewBroker, t: &vike_marketdata::TickTrade) {
        let traded = [
            vike_errors::ParamValue::float(t.price),
            vike_errors::ParamValue::Uint(u64::from(t.is_buyer_maker)),
        ];
        let error =
            vike_errors::ErrorCode::new(vike_errors::ErrorId(2), &traded).expect("two params");
        b.deny(SymbolId::OWN, "taker", t.size, error);
    }
    fn on_l2_book(&mut self, b: &mut ViewBroker, book: &vike_marketdata::L2Book) {
        if let Some(level) = book.best_ask() {
            b.modify(id(2), Some(level.qty), Some(level.price), None);
        }
    }
    fn on_fill(&mut self, b: &mut ViewBroker, fill: &vike_model::Fill) {
        self.sum += fill.size * fill.price;
        self.note(format!("fill {:?} {:?}", fill.order_strategy_id, fill.rebalance_strategy_id));
        b.cancel(fill.order_strategy_id.unwrap_or(id(1)));
    }
    fn on_feed_status(&mut self, _b: &mut ViewBroker, status: vike_model::FeedStatus) {
        self.note(format!("{status:?}"));
    }
    fn on_tick_mark(&mut self, b: &mut ViewBroker, mark: &vike_model::TickMark) {
        let forecast =
            vike_model::Forecast::new(mark.price / 1e3, 60_000, None).expect("a forecast");
        b.publish_forecast(SymbolId::OWN, forecast);
    }
    fn on_tick_quote_reference(
        &mut self,
        b: &mut ViewBroker,
        venue: Venue,
        q: &vike_marketdata::TickQuote,
    ) {
        b.modify(id(1), None, Some(q.bid.min(b.price(SymbolId::OWN))), None);
        self.note(format!("{venue} {}", b.average_price(SymbolId::OWN)));
    }
    fn on_flow_toxicity(&mut self, _b: &mut ViewBroker, flow: vike_model::FlowToxicity) {
        self.sum += flow.bid - flow.ask;
    }
    fn on_order_event(&mut self, b: &mut ViewBroker, event: &vike_model::OrderEvent) {
        self.note(format!("{event:?}"));
        let stop = leg(Some(b.position(SymbolId::OWN)));
        b.place_group(SymbolId::OWN, vec![("entry".into(), leg(None)), ("stop".into(), stop)]);
    }
    fn on_strategy_params(&mut self, _b: &mut ViewBroker, params: &vike_model::StrategyParams) {
        self.note(format!("{params:?}"));
    }
    fn on_stop(&mut self, _b: &mut ViewBroker) {
        self.note("stop".into());
    }
    fn save_state(&self) -> Option<StrategyState> {
        let document =
            serde_json::json!({ "heard": self.heard, "sum": self.sum, "notes": self.notes });
        *self.said.lock().unwrap() = Some(document.clone());
        Some(StrategyState::from_json_value(&document))
    }
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        let document = state.to_json_value().expect("the replay's states are msgpack");
        self.note(format!("loaded {document}"));
        Ok(())
    }
}

/// The stream the replay sends: the open, then forty rounds of every hook with its view, each event's id floor
/// raised past what the child minted, so a floor read into the wrong place changes an order's id.
fn recorded_stream() -> Vec<ToChild> {
    let mut stream = vec![open_message(None, Some(7))];
    let (mut held, mut sequence) = (Held::default(), 0u64);
    for round in 0..40 {
        for hook in every_hook(round) {
            sequence += 1;
            let i = i64::try_from(sequence).expect("small");
            stream.push(held.event(sequence, i, hook, OrderStrategyId::new(sequence * 3)));
        }
    }
    stream
}

/// The child's answers to `stream` framed by `encode`: its replies, the bytes of its last state, and the
/// document behind that state.
fn replay(
    stream: &[ToChild],
    encode: fn(&ToChild) -> Vec<u8>,
) -> (Vec<String>, Option<StrategyState>, Option<serde_json::Value>) {
    let mut input = frame(&BUILD);
    for message in stream {
        input.extend(encode(message));
    }
    let said = Arc::new(Mutex::new(None));
    let child = Replay { said: Arc::clone(&said), ..Replay::default() };
    let mut output = Vec::new();
    serve(input.as_slice(), &mut output, BUILD, None, |_| Ok((child, None)))
        .expect("the child serves the whole stream");
    let mut answers = output.as_slice();
    let build: String = child_pipe::read_message(&mut answers).expect("its build first");
    assert_eq!(build, BUILD);
    let (mut replies, mut state) = (Vec::new(), None);
    while !answers.is_empty() {
        match super::protocol::read_from_child(&mut answers).expect("an answer") {
            reply @ FromChild::Reply { .. } => replies.push(format!("{reply:?}")),
            FromChild::State { state: text, .. } => state = text,
            other => assert!(matches!(other, FromChild::Opened(_)), "{other:?}"),
        }
    }
    let document = said.lock().unwrap().clone();
    (replies, state, document)
}

/// A recorded stream (every hook, forty rounds, each with its view) replayed through the child, framed as
/// the pipe framed it before 2026-11-19 and as it frames it now: the same orders in the same order and the
/// same last state, whose one parse is the document the old pipe carried. (A state the refresh clock adds
/// lands between replies and is not compared; the stream ends on `on_stop`, which states the last.)
#[test]
fn a_recorded_stream_replays_to_the_same_orders_and_state_in_either_encoding() {
    let stream = recorded_stream();
    let (old_replies, old_state, old_document) = replay(&stream, named_frame::<ToChild>);
    let (new_replies, new_state, new_document) = replay(&stream, frame::<ToChild>);
    assert_eq!(old_replies.len(), stream.len() - 1, "one reply an event");
    assert!(old_replies.iter().filter(|r| r.contains("PlaceGroup")).count() >= 80, "orders made");
    assert_eq!(new_replies, old_replies);
    assert_eq!(new_state, old_state);
    assert_eq!(new_document, old_document);
    let state = new_state.expect("a state was sent");
    assert_eq!(state.to_json_value().ok(), new_document, "the bytes are the document's msgpack");
}

/// The maker's state the shape the CI box's bybit maker writes (2026-11-19: 39.5 KB, almost all its
/// `as_state/trades`), `net_fill` (near the end of the text) the field that moves.
fn maker_state_text(trades: usize, net_fill: f64) -> String {
    let rows: Vec<serde_json::Value> = (0..trades)
        .map(|k| {
            serde_json::json!({
                "timestamp": 1_763_510_400_000_u64 + k as u64 * 731,
                "price": 91_234.5 + (k % 97) as f64 * 0.1,
                "size": 0.001 * (1 + k % 7) as f64,
                "buy": k % 3 == 0,
            })
        })
        .collect();
    serde_json::json!({
        "as_state": { "trades": rows, "sigma": 1.234e-4, "kappa": 1.75 },
        "breaker": { "bid_until": 0, "ask_until": 1_763_510_400_000_u64, "net_fill": net_fill },
    })
    .to_string()
}

/// PERF MEASUREMENT (not a gate): the pipe's bytes and time per event, the encoding before 2026-11-19
/// (named; the state a document the child parsed, compared and sent) against the one now (positional; the
/// state its msgpack bytes, compared as bytes and checked once). Each time is one side's encode plus the other's decode, the best of
/// five runs. Release only: `cargo test -p vike-tradehub-core --release --lib -- --ignored --nocapture
/// --exact remote_strategy::remote_strategy_tests::measure_the_pipe_per_event`.
#[test]
#[ignore = "release-only measurement"]
fn measure_the_pipe_per_event() {
    use std::hint::black_box;
    fn ns_per(n: u32, mut f: impl FnMut()) -> f64 {
        (0..5)
            .map(|_| {
                let t = Instant::now();
                for _ in 0..n {
                    f();
                }
                t.elapsed().as_nanos() as f64 / f64::from(n)
            })
            .fold(f64::INFINITY, f64::min)
    }
    fn trip<T>(label: &str, msg: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let (old, new) = (named_frame(msg).len(), frame(msg).len());
        let old_ns = ns_per(20_000, || {
            let bytes = named_frame(black_box(msg));
            black_box(child_pipe::read_message::<_, T>(&mut bytes.as_slice()).expect("named"));
        });
        let new_ns = ns_per(20_000, || {
            let bytes = frame(black_box(msg));
            black_box(child_pipe::read_message::<_, T>(&mut bytes.as_slice()).expect("positional"));
        });
        let share = 100.0 * new as f64 / old as f64;
        println!(
            "PIPE-BENCH {label}: bytes old={old} new={new} ({share:.0}%), encode+decode ns \
             old={old_ns:.0} new={new_ns:.0}"
        );
    }
    let maker_row = ViewRow {
        position: 0.003,
        price: 91_234.5,
        average_price: 91_200.1,
        data_delay: Some(vike_model::StreamDelay::RealTime),
        grid: Some(vike_model::Grid {
            tick_size: Some(0.1),
            lot_size: Some(0.001),
            min_notional: Some(5.0),
            min_qty: Some(0.001),
        }),
        contract_value: Some(vike_model::ContractValue::default()),
        market_day: vike_model::MarketDayKind::Utc,
        trading_status: PipeStatus::default(),
    };
    let view = View {
        rows: vec![maker_row],
        places: None,
        seq: 0,
        equity: 10_000.0,
        index: 1_440,
        now: 1_763_510_400_000,
        bars: Vec::new(),
        inputs: Vec::new(),
        closed_from: 12,
        closed: Vec::new(),
        closed_symbols: Vec::new(),
        trading_status: PipeStatus::default(),
        leverage_ceiling: vike_model::LeverageCeiling { mount: Some(3.0), account: Some(20.0) },
        universe: None,
        perp_metrics: Vec::new(),
    };
    // a child told the mount's name already: a hook's symbol crosses as its index (decision 0321)
    let mut told = SentNames::default();
    told.number("BTCUSDT".into());
    told.fresh();
    let mut event = |hook: Hook, view: &View| {
        let (view, order_ids_floor) = (Some(view.clone()), Some(id(41)));
        let (hook, symbol) = told.hook(hook);
        let names = told.fresh();
        ToChild::Event(Box::new(Event { sequence: 1, hook, view, order_ids_floor, names, symbol }))
    };
    let trade = vike_marketdata::TickTrade {
        timestamp: 1_763_510_400_000,
        local_timestamp: 1_763_510_400_003,
        price: 91_234.5,
        size: 0.004,
        is_buyer_maker: true,
        symbol: "BTCUSDT".into(),
    };
    let order_event = vike_model::OrderEvent {
        order_strategy_id: Some(id(41)),
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Accepted,
    };
    let mut with_bar = view.clone();
    with_bar.bars = vec![SeriesDelta {
        place: 0,
        from: 1_440,
        bars: vec![bar(1, 91_234.5)],
        symbol: None,
        symbols: Vec::new(),
    }];
    trip("quote", &event(Hook::TickQuote(quote(91_234.5)), &view));
    trip("trade", &event(Hook::TickTrade(trade), &view));
    trip("book-10", &event(Hook::OrderBook(Arc::new(book(91_234.5, 10))), &view));
    trip("book-25", &event(Hook::OrderBook(Arc::new(book(91_234.5, 25))), &view));
    trip("order-event", &event(Hook::OrderEvent(order_event), &view));
    trip("bar", &event(Hook::Bar(bar(1, 91_234.5)), &with_bar));
    let modify = |order, price| BrokerCall::Modify {
        order,
        new_qty: Some(0.001),
        new_price: Some(price),
        new_trigger: None,
    };
    let two_modifies = vec![modify(id(41), 91_234.4), modify(id(42), 91_234.6)];
    trip("reply-2-modifies", &FromChild::Reply { sequence: 1, calls: two_modifies });
    trip("reply-empty", &FromChild::Reply { sequence: 1, calls: Vec::new() });

    // The state refresh (at most once a second): what the child does from the text the file lent it (copied
    // in both encodings) to the tradehub holding the state, for a state that did not move and one that did.
    let (said, moved) = (maker_state_text(565, -0.002), maker_state_text(565, -0.003));
    let said_document: serde_json::Value = serde_json::from_str(&said).expect("JSON");
    let old_still = ns_per(200, || {
        let document: serde_json::Value =
            serde_json::from_str(&black_box(&said).clone()).expect("JSON");
        assert!(document == said_document);
    });
    let old_moved = ns_per(200, || {
        let document: serde_json::Value =
            serde_json::from_str(&black_box(&moved).clone()).expect("JSON");
        assert!(document != said_document);
        let bytes = named_frame(&document.clone());
        black_box(
            child_pipe::read_message::<_, serde_json::Value>(&mut bytes.as_slice()).expect("named"),
        );
    });
    // New (`ABI_VERSION` 15): the bytes the file lent are msgpack; a moved state is framed, read and
    // checked once (`supervisor.rs`'s `unusable_state`), never decoded.
    let msgpack = |text: &str| {
        StrategyState::from_json_value(&serde_json::from_str(text).expect("the maker's JSON"))
    };
    let (said_state, moved_state) = (msgpack(&said), msgpack(&moved));
    let new_still = ns_per(200, || {
        let state = black_box(&said_state).clone();
        assert!(state == said_state);
    });
    let new_moved = ns_per(200, || {
        let state = black_box(&moved_state).clone();
        assert!(state != said_state);
        let bytes = frame(&FromChild::State { state: Some(state), params: None });
        let read =
            child_pipe::read_message::<_, FromChild>(&mut bytes.as_slice()).expect("positional");
        let FromChild::State { state: Some(state), .. } = read else { panic!("a state: {read:?}") };
        StrategyState::check(state.bytes()).expect("msgpack");
        black_box(state);
    });
    println!(
        "PIPE-BENCH state-refresh {} B as JSON, {} B as msgpack: still old={:.1}us new={:.1}us, \
         moved old={:.1}us new={:.1}us",
        said.len(),
        said_state.bytes().len(),
        old_still / 1e3,
        new_still / 1e3,
        old_moved / 1e3,
        new_moved / 1e3
    );
}

/// The status hook crosses to a first child ONCE, as the core tells it (no re-tell on a first open), and
/// rides the reply as its own; the child's read of the status answers the view's row.
#[test]
fn a_first_child_hears_the_status_once_as_the_core_tells_it() {
    let (mut proxy, _handle, mut rx, _) = open(|_| Mode::Quote);
    let halted = vike_model::TradingStatus::new(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim)),
        vike_model::TradingState::Halted,
        vike_model::TradingStatusCause::Operator,
        1,
    )
    .expect("a cause at its step");
    proxy.on_trading_status(&mut LiveBroker::new(&mut ctx(0.0, 1)), &halted);
    let told = next_reply(&mut rx, Duration::from_secs(5)).expect("the status hook's reply");
    assert_eq!(said(&told), ["status:halted"]);
    let mut core = ctx(0.0, 2);
    let mut core = LiveBroker::new(&mut core);
    core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0)]);
    proxy.on_bar(&mut core, &bar(2, 100.0));
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the bar's reply");
    assert!(said(&applied).is_empty(), "a first child is not re-told: {:?}", said(&applied));
    assert_eq!(applied.submissions.len(), 1);
}

/// The status is lossless (a full queue never drops it, a restart re-sends it), never a conflating stream,
/// and the child's broker answers each row's status, `Active` on no route before any view.
#[test]
fn the_status_is_lossless_and_the_view_answers_it() {
    let status = vike_model::TradingStatus::new(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Bybit)),
        vike_model::TradingState::Reducing,
        vike_model::TradingStatusCause::AwaitingReconcile,
        3,
    )
    .expect("a cause at its step");
    let hook = Hook::TradingStatus(PipeStatus::of(status));
    assert!(hook.is_lossless());
    assert_eq!(hook.name(), "on_trading_status");
    let mut core = ctx(0.0, 1);
    core.trading_status = vike_core::MountTradingStatus { own: status, legs: None, mount: status };
    let child = first_child(&LiveBroker::new(&mut core));
    assert_eq!(child.trading_status(None), status);
    assert_eq!(child.route_statuses(), vec![status]);
    assert_eq!(ViewBroker::default().trading_status(None), vike_model::TradingStatus::default());
}

/// The child numbers the core's universe as the core does: an undeclared mount's one row is the mount's own
/// symbol (from the open), a declared mount's rows its own and its legs, in order; a symbol it does not trade gets
/// its own id outside the universe, which no row's handle finds.
#[test]
fn the_child_numbers_the_mounts_universe_as_the_core_does() {
    use vike_marketdata::Symbol;
    let mut child = ViewBroker::for_mount(Some(Symbol::new("BTCUSDT")), &[]);
    child.receive(first_event(&LiveBroker::new(&mut ctx(0.0, 1)))).expect("the event fits");
    assert_eq!(child.symbol("BTCUSDT"), Some(SymbolId::OWN));
    assert_eq!(child.symbol_id(Symbol::new("BTCUSDT")), Some(SymbolId::OWN));
    let outside = child.symbol("ETHUSDT").expect("its own id outside the universe");
    assert!(outside.index() >= child.symbols().count(), "{outside:?}");
    assert_eq!(child.symbol_name(SymbolId::OWN), "BTCUSDT");
    assert_eq!(child.symbol_id(Symbol::new("ETHUSDT")), None);
    let (halted, reducing) = two_statuses();
    let mut child = ViewBroker::for_mount(Some(Symbol::new("BTCUSDT")), &[]);
    child.receive(first_event(&LiveBroker::new(&mut two_routes(halted, reducing)))).expect("fits");
    let eth = child.symbol("ETHUSDT").expect("a declared leg");
    assert_eq!((eth.index(), child.symbol_name(eth)), (1, "ETHUSDT"));
    assert_eq!(child.symbol_id(Symbol::new("ETHUSDT")), Some(eth));
    assert_eq!(child.symbol_id(Symbol::new("SOLUSDT")), None);
    assert_eq!(child.symbols(), SymbolIds::new(2), "one id per row");
}

/// The child reads each input by its DECLARED place: one series per place of the strategy's declaration, a repeated
/// name included, from the first hook on; a view's change fills the place it names, a place past the declared ones
/// reads no bars, and a change naming one does not fit.
#[test]
fn the_child_reads_each_input_by_its_declared_place() {
    use vike_model::InputId;
    let declared = ["4h", "1d", "4h"].map(String::from);
    let mut child = ViewBroker::for_mount(Some(vike_marketdata::Symbol::new("BTCUSDT")), &declared);
    let at = |place: u32, now: i64| {
        let mut event = first_event(&LiveBroker::new(&mut ctx(0.0, now)));
        let bars = vec![bar(0, 2.0)];
        let delta = SeriesDelta { place, from: 0, bars, symbol: None, symbols: Vec::new() };
        event.view.as_mut().expect("a view").inputs = vec![delta];
        event
    };
    child.receive(at(1, 1)).expect("the event fits");
    assert_eq!(child.input_bars(InputId::nth(1)), [bar(0, 2.0)]);
    assert!(child.input_bars(InputId::nth(0)).is_empty(), "no bar of it came yet");
    assert!(child.input_bars(InputId::nth(3)).is_empty(), "past the declared inputs");
    assert!(child.receive(at(3, 2)).is_err(), "a place past the declared inputs does not fit");
}

/// The mount's own account `sim` halted by its operator, and another account `bybit` reducing until it reconciles.
fn two_statuses() -> (vike_model::TradingStatus, vike_model::TradingStatus) {
    let status = |venue: Venue, state, cause| {
        let route = Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(venue));
        vike_model::TradingStatus::new(route, state, cause, 1).expect("a cause at its step")
    };
    (
        status(
            Venue::Sim,
            vike_model::TradingState::Halted,
            vike_model::TradingStatusCause::Operator,
        ),
        status(
            Venue::Bybit,
            vike_model::TradingState::Reducing,
            vike_model::TradingStatusCause::AwaitingReconcile,
        ),
    )
}

/// A mount declaring BTCUSDT (its own, on `own`'s account) and an ETHUSDT leg on `leg`'s (decision 0293).
fn two_routes(own: vike_model::TradingStatus, leg: vike_model::TradingStatus) -> LiveBrokerState {
    let mut c = ctx(0.0, 1);
    c.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    c.bar_views = vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), BarHistory::from(vec![bar(1, 99.0)])),
        (vike_marketdata::Symbol::new("ETHUSDT"), BarHistory::from(vec![bar(1, 5.0)])),
    ];
    let legs = vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), own),
        (vike_marketdata::Symbol::new("ETHUSDT"), leg),
    ];
    let mount = own.fold(leg);
    c.trading_status = vike_core::MountTradingStatus { own, legs: Some(Arc::from(legs)), mount };
    c
}

/// **A restart re-tells EVERY route** (decision 0305): the child dies before its mount's status hook reaches
/// it, so its replacement's first viewed event IS that hook, of the own route; it still hears the leg's other
/// account from the view first, then the hook its own, so a mount with legs on two accounts loses neither.
#[test]
fn a_restart_whose_first_event_is_a_status_re_tells_every_other_route() {
    let (mut proxy, _handle, mut rx, starts) =
        open(|n| if n == 0 { Mode::Panic } else { Mode::Quote });
    let (halted, reducing) = two_statuses();
    proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0)); // the first child panics here
    proxy.on_trading_status(&mut LiveBroker::new(&mut two_routes(halted, reducing)), &halted);
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    let told = next_reply(&mut rx, Duration::from_secs(5)).expect("the status hook's reply");
    assert_eq!(said(&told), ["status:reducing", "status:halted"]);
}

/// **A refusal never overtakes the status tell** (decision 0305): the core tells a halt while the bar's reply
/// travels, so the tell waits in the queue; the refusal the core then delivers as a consequence of applying
/// that reply was judged at the halt (its view reads it), so it goes BEHIND the tell, and the child never hears
/// a `Denied` of a status it was not told. The consequence still goes ahead of what was queued after the tell.
#[test]
fn a_refusal_the_core_delivers_never_overtakes_the_status_tell() {
    let (mut proxy, _handle, mut rx, _) = open(|_| Mode::Quote);
    let (halted, _) = two_statuses();
    let mut core = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut core);
    core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0)]);
    proxy.on_bar(&mut core, &bar(2, 100.0));
    let mut told = ctx(0.0, 2);
    let mut told = LiveBroker::new(&mut told);
    told.trading_status.own = halted;
    proxy.on_trading_status(&mut told, &halted);
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 1.0,
        commission: 0.0,
        timestamp: 2,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: Some(id(9)),
        rebalance_strategy_id: None,
    };
    proxy.on_fill(&mut told, &fill);
    let intents = next_intents(&mut rx, Duration::from_secs(5)).expect("the bar's reply");
    let mut applied = ctx(0.0, 2);
    let mut applied = LiveBroker::new(&mut applied);
    (intents.write)(&mut applied);
    assert_eq!(applied.submissions.len(), 1, "the bar's bid");
    assert_eq!(applied.order_ids().last(), Some(id(1)), "the bid is order 1");
    let denial = vike_model::RefusalOrderDenial::Halted;
    let kind = vike_model::OrderEventKind::Denied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let denied = vike_model::OrderEvent {
        order_strategy_id: Some(id(1)),
        rebalance_strategy_id: None,
        kind,
    };
    proxy.on_order_event(&mut told, &denied);
    (intents.applied)();
    let heard: Vec<Vec<String>> = (0..3)
        .map(|_| said(&next_reply(&mut rx, Duration::from_secs(5)).expect("a reply")))
        .collect();
    let heard: Vec<&str> = heard.iter().flatten().map(String::as_str).collect();
    // the fill's hook says so (the probe's `on_fill`)
    assert_eq!(heard, ["status:halted", "event:1", "fill"]);
}

/// The child reads as the core does (decision 0305, verdict 4): no symbol is the MOUNT-WIDE status, every route
/// folded, what the drain judges each order against; a symbol reads its own route's. Here the own account reduces
/// and the leg's is halted, so no symbol reads `Halted` while the own symbol reads `Reducing`.
#[test]
fn the_child_reads_the_mount_wide_status_for_no_symbol_and_a_routes_for_a_symbol() {
    let (halted, reducing) = two_statuses();
    let mut core = two_routes(reducing, halted);
    let core = LiveBroker::new(&mut core);
    assert_eq!(vike_model::OrderBroker::trading_status(&core, None), halted, "the core's own read");
    let child = first_child(&core);
    assert_eq!(child.trading_status(None), halted, "mount-wide: the fold");
    assert_eq!(child.trading_status(Some(SymbolId::OWN)), reducing, "the own route");
    assert_eq!(child.trading_status(Some(SymbolId::from_u32(1))), halted, "the leg's route");
}

/// The account every series of [`labelled_mount`] trades on: a LABELLED one, whose label is a name of the pipe's table.
const LABELLED: &str = "bybit#DEMO";

/// `state` since `since` on [`LABELLED`]'s account.
fn labelled(state: vike_model::TradingState, since: i64) -> vike_model::TradingStatus {
    let route = vike_model::accounts::account_keys::AccountRef::from_word(LABELLED).ok();
    match state {
        vike_model::TradingState::Active => vike_model::TradingStatus::active(route, since),
        state => vike_model::TradingStatus::new(
            route,
            state,
            vike_model::TradingStatusCause::AwaitingReconcile,
            since,
        )
        .expect("a cause at its step"),
    }
}

/// A DECLARED mount on [`LABELLED`]'s account, `BTCUSDT` its own and `legs` after it, each series `n` bars long, each
/// bar naming its symbol, the hook dispatched on the own one: what the core lends a sandboxed mount's hook.
fn labelled_mount(legs: &[&str], n: i64, status: vike_model::TradingStatus) -> LiveBrokerState {
    let mut c = ctx(1.5, n);
    let names: Vec<&str> = std::iter::once("BTCUSDT").chain(legs.iter().copied()).collect();
    c.set_universe_names(&names);
    c.bar_views = (0..)
        .zip(&names)
        .map(|(k, name)| {
            let symbol = vike_marketdata::Symbol::new(name);
            let close = |t: i64| 100.0 * f64::from(k) + t as f64;
            let bars: Vec<Bar> =
                (0..n).map(|t| Bar { symbol: Some(symbol), ..bar(t, close(t)) }).collect();
            (symbol, BarHistory::from(bars))
        })
        .collect();
    c.bars = c.bar_views[0].1.clone();
    let legs: Vec<_> = names.iter().map(|n| (vike_marketdata::Symbol::new(n), status)).collect();
    c.trading_status =
        vike_core::MountTradingStatus { own: status, legs: Some(Arc::from(legs)), mount: status };
    c
}

/// Whether `frame` holds `word`'s bytes anywhere.
fn holds(frame: &[u8], word: &str) -> bool {
    frame.windows(word.len()).any(|w| w == word.as_bytes())
}

/// **Each name crosses ONCE** (decision 0321): fifty hooks of a two-symbol declared mount on a labelled account (bars
/// on both legs, a mark, a reference quote, a status change, a universe rebuilt mid-run) go through the supervisor's
/// own bookkeeping and the frame into one child, which reads after each exactly what the core's `LiveBroker` answered,
/// and hears each hook as the core called it. Each name's bytes are in the frame that first carried it and no other;
/// a venue's word is in none.
#[test]
fn names_cross_once_and_every_read_answers_as_in_process() {
    use vike_model::{InputId, TradingState};
    let (mut sent, mut child) = (Sent::default(), ViewBroker::default());
    let mut frames = Vec::new();
    for t in 1..=50i64 {
        let legs: &[&str] = if t <= 30 { &["ETHUSDT"] } else { &["ETHUSDT", "SOLUSDT"] };
        let state = if t < 20 { TradingState::Active } else { TradingState::Reducing };
        let mut core = labelled_mount(legs, t, labelled(state, t));
        let core = LiveBroker::new(&mut core);
        let last = |k: usize| core.bar_views[k].1.last().expect("a bar").clone();
        let mark = vike_model::TickMark { symbol: "ETHUSDT".into(), price: 2.0, timestamp: t };
        let hook = match t % 5 {
            0 => Hook::Mark(mark),
            1 => Hook::ReferenceQuote { venue: Venue::Binance, quote: quote(t as f64) },
            2 => Hook::TradingStatus(PipeStatus::of(OrderBroker::trading_status(&core, None))),
            3 => Hook::Bar(last(1)),
            _ => Hook::Bar(last(0)),
        };
        let want = format!("{hook:?}");
        let event = sent.event(t.unsigned_abs(), hook, Some(&FoldView::capture(&core)), 0, None);
        let wire = frame(&ToChild::Event(Box::new(event)));
        let ToChild::Event(event) = child_pipe::read_message(&mut wire.as_slice()).expect("read")
        else {
            panic!("not an event")
        };
        let heard = child.receive(*event).expect("the event fits");
        assert_eq!(format!("{heard:?}"), want, "the hook as the core called it, at {t}");
        for s in (0..4).map(SymbolId::from_u32) {
            let position = OrderBroker::position(&child, s);
            assert!(same(position, OrderBroker::position(&core, s)), "position {s:?}");
            assert!(same(child.price(s), core.price(s)), "price {s:?}");
            assert!(same(child.average_price(s), core.average_price(s)), "avg {s:?}");
            assert_eq!(child.bars(s), core.bars(s), "bars {s:?} at {t}");
            assert_eq!(child.symbol_name(s), core.symbol_name(s), "name {s:?}");
            let status = child.trading_status(Some(s));
            assert_eq!(status, core.trading_status(Some(s)), "status {s:?}");
            assert_eq!(status.route(), core.trading_status(Some(s)).route(), "its route");
            if let Some(symbol) = core.bars(s).last().and_then(|b| b.symbol) {
                assert_eq!(child.symbol_id(symbol), core.symbol_id(symbol), "the handle of {s:?}");
            }
        }
        assert_eq!(child.input_bars(InputId::nth(0)), core.input_bars(InputId::nth(0)));
        assert_eq!(child.trading_status(None), core.trading_status(None), "the mount-wide status");
        assert_eq!(child.symbols(), core.symbols(), "the universe");
        frames.push(wire);
    }
    let carried = |word: &str| -> Vec<usize> {
        frames.iter().enumerate().filter(|(_, f)| holds(f, word)).map(|(k, _)| k).collect()
    };
    for name in ["BTCUSDT", "ETHUSDT", "DEMO"] {
        assert_eq!(carried(name), [0], "{name} crosses with the first event alone");
    }
    assert_eq!(carried("SOLUSDT"), [30], "a rebuilt universe's new name crosses once");
    for word in ["bybit", "binance"] {
        assert!(carried(word).is_empty(), "a venue crosses as its code, never its word {word}");
    }
}

/// A restarted child is told every name again: the supervisor's bookkeeping is per child (`Live::sent`), so the
/// first event to a fresh one carries every name the first child was told, and the child reads as the core does.
#[test]
fn a_restarted_child_hears_every_name_again() {
    let mut core = labelled_mount(&["ETHUSDT"], 3, labelled(vike_model::TradingState::Reducing, 1));
    let core = LiveBroker::new(&mut core);
    let mut sent = Sent::default();
    let first = sent.event(1, Hook::Start, Some(&FoldView::capture(&core)), 0, None);
    let second = sent.event(2, Hook::Start, Some(&FoldView::capture(&core)), 0, None);
    let told: [vike_marketdata::Symbol; 3] = ["BTCUSDT".into(), "ETHUSDT".into(), "DEMO".into()];
    assert_eq!(first.names, told);
    assert!(second.names.is_empty(), "the same child is told none twice");
    assert!(second.view.as_ref().is_some_and(|v| v.universe.is_none()), "nor the universe");
    let again = Sent::default().event(1, Hook::Start, Some(&FoldView::capture(&core)), 0, None);
    assert_eq!(again.names, first.names, "every name again");
    let mut child = ViewBroker::default();
    child.receive(framed(again)).expect("the first event to a fresh child fits");
    let leg = SymbolId::from_u32(1);
    assert_eq!(child.symbol_name(leg), "ETHUSDT");
    assert_eq!(child.bars(leg), core.bars(leg));
    assert_eq!(child.trading_status(None), core.trading_status(None));
}

/// A conflated event never loses a name: the name is numbered when an event is SENT, so the quote that first named
/// a symbol, replaced in the queue by a newer one while the child was busy, takes no name with it; the child hears
/// the newer quote under its symbol.
#[test]
fn a_conflated_event_never_loses_a_name() {
    type Busy = Arc<Mutex<std::sync::mpsc::Receiver<()>>>;
    struct Heard(Arc<Mutex<Vec<String>>>, Busy);
    impl Strategy<ViewBroker> for Heard {
        fn on_tick_quote(&mut self, _b: &mut ViewBroker, q: &vike_marketdata::TickQuote) {
            let heard = {
                let mut h = self.0.lock().unwrap();
                h.push(format!("{} {}", q.symbol, q.bid));
                h.len()
            };
            if heard == 1 {
                let _ = self.1.lock().unwrap().recv();
            }
        }
    }
    let heard = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&heard);
    let (release, busy) = std::sync::mpsc::channel::<()>();
    let busy = Arc::new(Mutex::new(busy));
    let launcher: Launcher = Box::new(move || {
        let (child_in, to_child) = std::io::pipe()?;
        let (from_child, child_out) = std::io::pipe()?;
        let (log, busy) = (Arc::clone(&log), Arc::clone(&busy));
        std::thread::spawn(move || {
            let _ = serve(child_in, child_out, BUILD, None, |_| Ok((Heard(log, busy), None)));
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: None,
        })
    });
    let (mut proxy, _remote) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let named =
        |symbol: &str, bid: f64| vike_marketdata::TickQuote { symbol: symbol.into(), ..quote(bid) };
    proxy.on_tick_quote(&mut LiveBroker::new(&mut ctx(0.0, 1)), &named("BTCUSDT", 1.0));
    until("the first quote in flight", || heard.lock().unwrap().len() == 1);
    proxy.on_tick_quote(&mut LiveBroker::new(&mut ctx(0.0, 2)), &named("XRPUSDT", 2.0));
    proxy.on_tick_quote(&mut LiveBroker::new(&mut ctx(0.0, 3)), &named("XRPUSDT", 3.0));
    drop(release);
    until("the newer quote", || heard.lock().unwrap().len() == 2);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(*heard.lock().unwrap(), ["BTCUSDT 1", "XRPUSDT 3"]);
}

/// An index past the child's table is refused in words (the two sides' bookkeeping disagree): the child stops, its
/// serve loop ending in those words, and the supervisor restarts it from nothing (a fresh `Sent`), which tells every
/// name again (`a_restarted_child_hears_every_name_again`).
#[test]
fn an_index_past_the_names_is_refused_in_words() {
    let event = || Event {
        sequence: 1,
        hook: Hook::Bar(bar(1, 1.0)),
        view: None,
        order_ids_floor: None,
        names: Vec::new(),
        symbol: Some(5),
    };
    let why = ViewBroker::default().receive(event()).expect_err("no name 5 was told");
    assert_eq!(why, "name 5 past the 0 this child was told");
    let mut input = frame(&BUILD);
    input.extend(frame(&open_message(None, None)));
    input.extend(frame(&ToChild::Event(Box::new(event()))));
    let probe = Probe { mode: Mode::Quote, fills: 0 };
    let ended = serve(input.as_slice(), &mut Vec::new(), BUILD, None, |_| Ok((probe, None)));
    let stopped = ended.expect_err("the child stops");
    assert!(stopped.to_string().contains("name 5 past the 0"), "{stopped}");
}

/// A status's route crosses as two numbers beside it (its venue's code, its label's index), its own route empty: no
/// route, a venue's default account and a labelled one each read back as the same status; a venue's word never
/// crosses, a label once.
#[test]
fn a_status_route_crosses_as_two_numbers() {
    let at = |word: Option<&str>| {
        let route = word.map(|w| {
            vike_model::accounts::account_keys::AccountRef::from_word(w).expect("an account key")
        });
        vike_model::TradingStatus::active(route, 4)
    };
    let (mut names, mut child) = (SentNames::default(), ViewBroker::default());
    let bybit = Venue::Bybit.code();
    let cases = [
        (at(None), (0, 0)),
        (at(Some("bybit")), (bybit, 0)),
        (at(Some("bybit#DEMO")), (bybit, 1)),
        (at(Some("bybit#DEMO")), (bybit, 1)),
    ];
    for (k, (status, numbers)) in cases.into_iter().enumerate() {
        let pipe = names.status(status);
        assert_eq!((pipe.route_venue, pipe.route_label), numbers);
        assert_eq!(pipe.status.route(), None, "the status crosses with no route");
        let (hook, told) = (Hook::TradingStatus(pipe), names.fresh());
        let event = Event {
            sequence: 1,
            hook,
            view: None,
            order_ids_floor: None,
            names: told,
            symbol: None,
        };
        let wire = frame(&ToChild::Event(Box::new(event)));
        assert!(!holds(&wire, "bybit"), "the venue's word never crosses");
        assert_eq!(holds(&wire, "DEMO"), k == 2, "the label crosses once");
        let ToChild::Event(event) = child_pipe::read_message(&mut wire.as_slice()).expect("read")
        else {
            panic!("not an event")
        };
        let Hook::TradingStatus(back) = child.receive(*event).expect("fits") else {
            panic!("not the status")
        };
        assert_eq!(back.status, status, "the same status, its route put back");
    }
}

/// **Every sandbox death the catalog names renders back to the words the supervisor wrote** (`NoteTradehubCoreSandbox`,
/// the mount row's `MountSandboxWire::says`): each way a child ends (an exit code or a signal, with and without its
/// last line) after its pipe ended, or killed after a hook hung, at edge values (`i32::MIN`, `-1`, `0`, `9`, `101`,
/// `i32::MAX`; a non-ASCII last line holding braces, a last line holding U+001F) gives `died` a twin whose words in
/// the generated table (what a screen runs, `vike_execution::testing::said`) are the words
/// `<why> (<exit>[, last words: <line>])` the supervisor wrote before, kept here as the reference. A death the catalog
/// does not name (a broken pipe, a hung child that exited by itself, a wait that failed) carries no twin: the words
/// stand alone. Every id is built.
#[test]
fn every_sandbox_death_renders_back_to_its_words() {
    use std::collections::BTreeSet;

    use super::supervisor::{Crash, Ended, died};
    use vike_execution::testing::said;

    let id_of = |word: &str| vike_errors::ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes()));
    let mut built = BTreeSet::new();
    let ms = HOOK_DEADLINE.as_millis();
    for n in [i32::MIN, -1, 0, 9, 101, i32::MAX] {
        for last in [None, Some("panicked at 'boom'"), Some("ЖЁЛТЫЙ {last} ✓"), Some("a\u{1f}b")]
        {
            let tail = last.map_or(String::new(), |line| format!(", last words: {line}"));
            let ended = |exit| Ended { exit, last: last.map(str::to_string) };
            let deaths = [
                (Crash::ProcessEnded, ChildExit::Code(n), "the strategy process ended (exit code"),
                (
                    Crash::ProcessEnded,
                    ChildExit::Signal(n),
                    "the strategy process ended (killed by signal",
                ),
                (Crash::Hung { hook: "on_bar" }, ChildExit::Signal(n), ""),
            ];
            for (why, exit, lead) in deaths {
                let old = if lead.is_empty() {
                    format!("hang: no reply to on_bar within {ms} ms (killed by signal {n}{tail})")
                } else {
                    format!("{lead} {n}{tail})")
                };
                let death = died(why, ended(exit));
                assert_eq!(death.words, old, "the words the supervisor wrote");
                let code = death.says.unwrap_or_else(|| panic!("{old:?} carries no twin")).code();
                assert_eq!(said(Some(&code), "<not in the table>"), old, "a screen's words");
                let id =
                    NoteTradehubCoreSandboxId::ALL.iter().find(|id| id_of(id.word()) == code.id);
                built.insert(id.expect("one of the catalog's ids").word());
            }
        }
    }
    // `Said` is no death of its own: the node wraps the words of a death the catalog names no closer in it where they
    // cross (`vike-tradehub`'s `config/sandboxed.rs`), and the test below holds those deaths to their words.
    let deaths = NoteTradehubCoreSandboxId::ALL.iter().map(|id| id.word());
    assert_eq!(
        built,
        deaths.filter(|word| *word != "tradehub_core.sandbox.said").collect::<BTreeSet<_>>(),
        "every id is built"
    );

    let unnamed = [
        (Crash::Said("the pipe to the strategy broke: gone".into()), ChildExit::Signal(9), None),
        (Crash::Hung { hook: "on_bar" }, ChildExit::Code(0), None),
        (Crash::ProcessEnded, ChildExit::Said("could not be waited for: gone".into()), None),
    ];
    for (why, exit, last) in unnamed {
        let words = format!("{why} ({})", Ended { exit: exit.clone(), last: last.clone() });
        let death = died(why, Ended { exit, last });
        assert_eq!((death.words, death.says), (words, None), "the words alone");
    }
}

/// **The short form's per-symbol perp metrics cross by universe id** (decision 0328's amendment of 2026-12-16): a delta
/// `of_symbol` fills what `perp_metrics_of` answers at that id, an input's delta its declared place, a later delta
/// replaces a tail, and a new universe drops what the ids held (the supervisor then sends each whole).
#[test]
fn per_symbol_perp_metrics_cross_the_pipe_by_universe_id() {
    use super::protocol::PerpMetricDelta;
    let row = |ts: i64| vike_marketdata::PerpMetric {
        ts,
        funding_rate: Some(ts as f64),
        ..vike_marketdata::PerpMetric::default()
    };
    let view = |universe: Option<Vec<u32>>, perp_metrics: Vec<PerpMetricDelta>| View {
        rows: Vec::new(),
        places: None,
        seq: 0,
        equity: 0.0,
        index: 0,
        now: 0,
        bars: Vec::new(),
        inputs: Vec::new(),
        closed_from: 0,
        closed: Vec::new(),
        closed_symbols: Vec::new(),
        trading_status: PipeStatus::default(),
        leverage_ceiling: vike_model::LeverageCeiling { mount: None, account: None },
        universe,
        perp_metrics,
    };
    let (own, leg) = (SymbolId::from_index(0), SymbolId::from_index(1));
    let mut child = ViewBroker::for_mount(None, &["perp_metrics".to_string()]);
    let first = vec![
        PerpMetricDelta::between((0, false), &[], &[row(1)]).expect("a change"),
        PerpMetricDelta::between((0, true), &[], &[row(1)]).expect("a change"),
        PerpMetricDelta::between((1, true), &[], &[row(2), row(3)]).expect("a change"),
    ];
    child.absorb(view(None, first)).expect("fits");
    assert_eq!(child.perp_metrics(vike_model::InputId::nth(0)), &[row(1)]);
    assert_eq!(child.perp_metrics_of(own), &[row(1)]);
    assert_eq!(child.perp_metrics_of(leg), &[row(2), row(3)]);
    assert_eq!(child.perp_metric_of(leg).and_then(|r| r.funding_rate), Some(3.0));
    assert!(child.perp_metrics_of(SymbolId::from_index(2)).is_empty(), "past the ids sent");
    let tail = PerpMetricDelta::between((1, true), &[row(2), row(3)], &[row(2), row(4)]);
    assert_eq!(tail.as_ref().map(|d| (d.from, d.of_symbol)), Some((1, true)));
    child.absorb(view(None, tail.into_iter().collect())).expect("fits");
    assert_eq!(child.perp_metrics_of(leg), &[row(2), row(4)], "a replaced tail");
    child.learn(vec!["BTCUSDT".into()]);
    child.absorb(view(Some(vec![0]), Vec::new())).expect("a new universe");
    assert!(child.perp_metrics_of(own).is_empty() && child.perp_metrics_of(leg).is_empty());
    assert_eq!(
        child.perp_metrics(vike_model::InputId::nth(0)),
        &[row(1)],
        "an input keeps its rows"
    );
}

/// **Every supervisor test of the failure table, again over the SHARED RING** (`vike_ring_shm`): the same launchers
/// hand each child a fresh ring ([`over_the_ring`]), so the hook round trip, the hang, garbage, the crash and its
/// restart with the id floor, the re-told status, the lane hold, the full queue, the re-arm, the state cache and the
/// in-process order hold on the ring's transport as they hold on the pipe.
#[test]
fn the_supervisor_tests_hold_over_the_shared_ring() {
    over_the_ring(&[
        a_hook_round_trips_as_the_mounts_own_intent,
        a_hung_hook_is_killed_at_the_deadline,
        a_core_mint_waits_while_the_mounts_event_is_in_flight_and_the_next_reply_mints_above_it,
        a_hung_hook_opens_the_gate_and_hands_the_waiting_core_its_turn,
        garbage_applies_nothing,
        a_garbage_reply_answers_each_order_it_placed_rejected,
        a_garbage_replys_answers_come_before_its_retried_hook,
        a_reply_before_the_lane_is_attached_is_held_then_applied_and_the_market_backlog_dropped,
        a_reply_held_past_its_max_age_answers_each_order_it_placed_rejected,
        a_held_reply_past_its_max_age_is_answered_above_the_cores_ids_and_shares_none,
        a_held_replys_ids_are_spent_and_the_next_reply_takes_the_ids_above_them,
        a_restarted_child_mints_above_the_floor_the_core_raised,
        a_queue_that_filled_during_a_hold_restarts_nothing,
        a_mount_dropped_during_a_hold_ends_and_answers_nothing,
        a_strategy_that_re_places_on_rejected_does_not_spin_while_its_reply_waits,
        a_crash_restarts_with_the_state_and_hears_the_fill_again,
        a_crash_loop_stops_the_mount,
        a_sandboxed_mount_hears_its_orders_consequences_in_the_in_process_order,
        a_stopped_sandboxed_mount_with_an_answer_in_flight_hears_hooks_again_after_resume,
        a_crash_restart_hands_the_child_no_second_start,
        a_sandboxed_maker_is_re_armed_to_the_in_process_floor,
        the_saved_state_crosses_as_its_bytes,
        a_first_child_hears_the_status_once_as_the_core_tells_it,
        a_restart_whose_first_event_is_a_status_re_tells_every_other_route,
        a_refusal_the_core_delivers_never_overtakes_the_status_tell,
        an_oversized_event_and_reply_keep_their_order,
        a_first_event_far_over_the_pipes_buffer_reaches_the_child_and_its_reply_comes_back,
        a_state_bigger_than_a_slot_crosses_whole,
        a_reply_published_just_before_the_childs_end_is_applied_once,
    ]);
}

/// The bars of a history far over a pipe's buffer: about 4 MB on the pipe (1,000 bars are about 48 KB), sixty times a
/// pipe's 64 KiB and twenty times the unix socket's 208 KiB a production child reads.
const FAR_OVER_A_BUFFER: i64 = 80_000;

/// [`FAR_OVER_A_BUFFER`] bars, each closing at 2.
fn far_over_a_buffer() -> BarHistory {
    BarHistory::from((1..=FAR_OVER_A_BUFFER).map(|ts| bar(ts, 2.0)).collect::<Vec<_>>())
}

/// **A first event far over the pipe's buffer reaches the child, and its reply comes back** (the CI box, 2026-12-23: a fresh
/// child of the demo maker was sent its whole view, 25,176 closed trades in about 2 MB, and its mount heard nothing
/// since). Over the shared ring the event's `OnSocket` slot goes first and the child reads its frame as it is written
/// (written first, the frame filled the buffer while the child waited on the ring); over the pipe the child reads it
/// off the pipe. Either way the bid holds every bar, and nothing restarted.
#[test]
fn a_first_event_far_over_the_pipes_buffer_reaches_the_child_and_its_reply_comes_back() {
    let (mut proxy, handle, mut rx, starts) = open(|_| Mode::Quote);
    let mut core = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut core);
    core.bars = far_over_a_buffer();
    proxy.on_bar(&mut core, &bar(FAR_OVER_A_BUFFER, 2.0));
    let applied = next_reply(&mut rx, Duration::from_secs(10)).expect("the reply");
    assert_eq!(applied.submissions[0].qty, FAR_OVER_A_BUFFER as f64, "the child holds every bar");
    assert_eq!((starts.load(Ordering::SeqCst), handle.last_reason()), (1, None), "no restart");
}

/// A test child whose kill is a flag its thread ends on, as a process ends at its SIGKILL: its pipe's ends go with it.
struct KilledBy(Arc<AtomicBool>);

impl SandboxChild for KilledBy {
    fn kill(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
    fn wait(&mut self) -> ChildExit {
        ChildExit::Said("a test thread".to_string())
    }
}

/// A child that answers its open by the book (its build, `Opened`, the shared ring with `ring`) and then reads NOTHING:
/// it holds its pipe and its ring unread until its kill ([`KilledBy`]). A restarted child is an honest [`Probe`].
fn never_reads_launcher(ring: bool) -> (Launcher, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let launcher: Launcher = Box::new(move || {
        if counter.fetch_add(1, Ordering::SeqCst) > 0 {
            return thread_child(ring, |child_in, child_out, ring| {
                let probe = Probe { mode: Mode::Quote, fills: 0 };
                let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((probe, None)));
            });
        }
        let killed = Arc::new(AtomicBool::new(false));
        let held = Arc::clone(&killed);
        let mut launched = thread_child(ring, move |mut child_in, mut child_out, ring| {
            let opened = Opened {
                symbols: Vec::new(),
                inputs: Vec::new(),
                warmup: 0,
                state: None,
                params: None,
                echo: None,
                hears_bar_steps: false,
                hears_order_events: true,
                hears: vike_model::StrategyHears::ALL.bits(),
                ring: ring.is_some(),
            };
            let _ = child_pipe::send_build(&mut child_out, BUILD)
                .and_then(|()| child_pipe::check_build(&mut child_in, BUILD, "the tradehub"))
                .and_then(|()| child_pipe::read_message::<_, ToChild>(&mut child_in))
                .and_then(|_| {
                    child_pipe::write_message(&mut child_out, &FromChild::Opened(Box::new(opened)))
                });
            // the pipe and the ring are held, unread, to the kill, and go with the thread
            while !held.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        })?;
        launched.child = Box::new(KilledBy(killed));
        Ok(launched)
    });
    (launcher, starts)
}

/// **A child that never reads its event fails at the hook's deadline, in words, and nothing hangs** (the failure
/// table's hang row): the first event, far over the pipe's buffer, is written by the supervisor's writer thread, so
/// the supervisor waits on the deadline, never on the write, and restarts the child with the reason `hang: the strategy
/// did not take its on_bar event whole`, over the pipe and over the shared ring alike. Before the writer, the
/// supervisor blocked in that write for good: no reason, no restart, the queue's events dropped unsaid.
#[test]
fn a_child_that_never_reads_its_event_fails_at_the_deadline_in_words() {
    for ring in [false, true] {
        let (launcher, starts) = never_reads_launcher(ring);
        let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
        let (lane, _rx) = vike_execution::event_channel(64);
        handle.attach(lane);
        let mut core = ctx(0.0, 1);
        let mut core = LiveBroker::new(&mut core);
        core.bars = far_over_a_buffer();
        let sent = Instant::now();
        proxy.on_bar(&mut core, &bar(FAR_OVER_A_BUFFER, 2.0));
        until("the restart", || starts.load(Ordering::SeqCst) == 2);
        let took = sent.elapsed();
        let why = handle.last_reason().unwrap_or_default();
        let words = "hang: the strategy did not take its on_bar event whole within 1000 ms";
        assert!(why.starts_with(words), "ring {ring}: {why}");
        assert!(took < HOOK_DEADLINE * 5, "ring {ring}: at the deadline, not later: {took:?}");
        until("the restarted child", || handle.status() == RemoteStatus::Running);
    }
}

/// The pipe to the child with the bytes offered to it counted, BEFORE each write: the supervisor's writer thread writes,
/// so a count after the write could trail the child's answer to it.
struct CountedWrites {
    inner: Box<dyn std::io::Write + Send>,
    bytes: Arc<AtomicUsize>,
}

impl std::io::Write for CountedWrites {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.fetch_add(buf.len(), Ordering::SeqCst);
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// **On the ring, no byte of a hook crosses the pipe**: once the child said it attached (`Opened::ring`), the
/// event and the reply go by the ring alone; with no ring, every hook's frame crosses the pipe as before.
#[test]
fn on_the_ring_no_byte_of_a_hook_crosses_the_pipe() {
    for ring in [false, true] {
        let bytes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&bytes);
        let launcher: Launcher = Box::new(move || {
            let mut launched = thread_child(ring, |child_in, child_out, ring| {
                let probe = Probe { mode: Mode::Quote, fills: 0 };
                let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((probe, None)));
            })?;
            let inner = std::mem::replace(&mut launched.to_child, Box::new(std::io::sink()));
            launched.to_child = Box::new(CountedWrites { inner, bytes: Arc::clone(&counted) });
            Ok(launched)
        });
        let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
        let (lane, mut rx) = vike_execution::event_channel(64);
        handle.attach(lane);
        let opened = bytes.load(Ordering::SeqCst);
        let mut core = ctx(0.0, 1_000);
        let mut core = LiveBroker::new(&mut core);
        core.bars = BarHistory::from(vec![bar(1, 99.0), bar(2, 100.0)]);
        proxy.on_bar(&mut core, &bar(2, 100.0));
        let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the reply");
        assert_eq!(applied.submissions[0].qty, 2.0, "ring {ring}");
        let hook = bytes.load(Ordering::SeqCst) - opened;
        assert_eq!(hook == 0, ring, "ring {ring}: {hook} bytes of the hook on the pipe");
        assert_eq!(handle.ring_replies(), u64::from(ring), "ring {ring}: the reply's way");
    }
}

/// Places as many orders as its bar's close, each sized by the history it holds (as [`Probe`] sizes its one).
struct Many;

impl Strategy<ViewBroker> for Many {
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        let held = b.bars(SymbolId::OWN).len() as f64;
        for _ in 0..bar.close as usize {
            b.place(SymbolId::OWN, "many", 1, held, OrderPlacement::Limit { price: 1.0 }, false);
        }
    }
}

/// **A message longer than a slot crosses the socket and keeps its place**: the first event of a mount with a
/// thousand bars (~48 KB) and its reply of 400 orders (~21 KB) each cross the pipe in place of an `OnSocket` slot,
/// the next hook's (one new bar, two orders) a slot, and the two replies reach the core in their order, whole.
#[test]
fn an_oversized_event_and_reply_keep_their_order() {
    long_then_short_reply(ringed(), Duration::ZERO);
}

/// **A long reply's frame the reader delivers BEFORE its `OnSocket` slot is published waits for that slot**: the child
/// writes the frame first, so the reader's poke for it can reach a supervisor waiting on the ring before the slot
/// does (here forced: the child publishes the slot 200 ms after its frame). It is the reply, not an unasked message:
/// applied whole, in its order, and the child is not restarted.
#[test]
fn a_long_replys_frame_poked_before_its_slot_waits_for_the_slot() {
    long_then_short_reply(true, Duration::from_millis(200));
}

/// The child's pipe, sleeping `hold` after it flushes a frame longer than a slot: the `OnSocket` slot that follows
/// that frame is published `hold` after the frame is on the pipe.
struct SlotLate {
    inner: std::io::PipeWriter,
    unflushed: usize,
    hold: Duration,
}

impl std::io::Write for SlotLate {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.unflushed += n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()?;
        if std::mem::take(&mut self.unflushed) > vike_ring_shm::SLOT_PAYLOAD {
            std::thread::sleep(self.hold);
        }
        Ok(())
    }
}

/// [`an_oversized_event_and_reply_keep_their_order`]'s two hooks, the child publishing each long reply's `OnSocket`
/// slot `hold` after its frame ([`SlotLate`]).
fn long_then_short_reply(ring: bool, hold: Duration) {
    let launcher: Launcher = Box::new(move || {
        thread_child(ring, move |child_in, inner, ring| {
            let child_out = SlotLate { inner, unflushed: 0, hold };
            let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((Many, None)));
        })
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let mut history: Vec<Bar> = (1..=1000).map(|ts| bar(ts, 1.0)).collect();
    let mut core = ctx(0.0, 1);
    let mut core = LiveBroker::new(&mut core);
    core.bars = BarHistory::from(history.clone());
    proxy.on_bar(&mut core, &bar(1000, 400.0));
    history.push(bar(1001, 2.0));
    core.bars = BarHistory::from(history);
    proxy.on_bar(&mut core, &bar(1001, 2.0));
    let first = next_reply(&mut rx, Duration::from_secs(5)).expect("the long reply");
    assert_eq!(first.submissions.len(), 400, "the long reply whole");
    assert_eq!(first.submissions[0].qty, 1000.0, "the long event whole: its child holds every bar");
    let second = next_reply(&mut rx, Duration::from_secs(5)).expect("the short reply");
    assert_eq!((second.submissions.len(), second.submissions[0].qty), (2, 1001.0), "then the next");
    assert_eq!((handle.status(), handle.last_reason()), (RemoteStatus::Running, None));
}

/// A state longer than a slot (40 KB) crosses whole: every state goes by the socket, the ring or not.
#[test]
fn a_state_bigger_than_a_slot_crosses_whole() {
    struct Hoard;
    impl Strategy<ViewBroker> for Hoard {
        fn save_state(&self) -> Option<StrategyState> {
            Some(bin_state(40_000))
        }
    }
    let ring = ringed();
    let launcher: Launcher = Box::new(move || {
        thread_child(ring, |child_in, child_out, ring| {
            let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((Hoard, None)));
        })
    });
    let (proxy, _handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    assert_eq!(proxy.save_state().map(|s| s.bytes().len()), Some(5 + 40_000));
}

/// Places `last` on a fill, then dies in the `save_state` that follows a fill's reply (`serve`'s rule): its reply is
/// out before its end.
struct DiesAfterItsReply(bool);

impl Strategy<ViewBroker> for DiesAfterItsReply {
    fn on_fill(&mut self, b: &mut ViewBroker, _fill: &vike_model::Fill) {
        self.0 = true;
        b.place(SymbolId::OWN, "last", 1, 1.0, OrderPlacement::Market, false);
    }
    fn save_state(&self) -> Option<StrategyState> {
        assert!(!self.0, "the child dies after its reply");
        None
    }
}

/// **A reply the child sent just before it died is applied, once**: its end comes after it (the pipe's frame before
/// its end of stream; the ring's slot before the reader's poke), and the fill it answered is not heard again.
#[test]
fn a_reply_published_just_before_the_childs_end_is_applied_once() {
    let starts = Arc::new(AtomicUsize::new(0));
    let (counter, ring) = (Arc::clone(&starts), ringed());
    let launcher: Launcher = Box::new(move || {
        let first = counter.fetch_add(1, Ordering::SeqCst) == 0;
        thread_child(ring, move |child_in, child_out, ring| {
            let _ = if first {
                serve(child_in, child_out, BUILD, ring, |_| Ok((DiesAfterItsReply(false), None)))
            } else {
                let probe = Probe { mode: Mode::Quote, fills: 0 };
                serve(child_in, child_out, BUILD, ring, |_| Ok((probe, None)))
            };
        })
    });
    let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
    let (lane, mut rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 1.0,
        commission: 0.0,
        timestamp: 1,
        is_maker: true,
        symbol: "BTCUSDT".into(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    };
    proxy.on_fill(&mut LiveBroker::new(&mut ctx(0.0, 1)), &fill);
    let applied = next_reply(&mut rx, Duration::from_secs(5)).expect("the reply before the end");
    assert_eq!(label(&applied, 0), "last");
    until("the restart", || starts.load(Ordering::SeqCst) == 2);
    assert!(next_reply(&mut rx, Duration::from_millis(300)).is_none(), "applied once");
}

/// A HOSTILE child over the shared ring: it opens by the book (its build, `Opened { ring: true }`), takes the first
/// event off the ring, then `corrupt`s the region (its second view, `RingShmChild::raw_cells`) in place of a reply,
/// and holds its pipe open, so its death is not what the supervisor judges. A restarted child is an honest [`Probe`].
fn hostile_launcher(corrupt: fn(&[std::sync::atomic::AtomicU32])) -> (Launcher, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&starts);
    let launcher: Launcher = Box::new(move || {
        if counter.fetch_add(1, Ordering::SeqCst) > 0 {
            return thread_child(true, |child_in, child_out, ring| {
                let probe = Probe { mode: Mode::Quote, fills: 0 };
                let _ = serve(child_in, child_out, BUILD, ring, |_| Ok((probe, None)));
            });
        }
        let host = vike_ring_shm::RingShmHost::create()?;
        let child = vike_ring_shm::RingShmChild::attach(host.file())?;
        let raw = vike_ring_shm::RingShmChild::attach(host.file())?;
        let (mut child_in, to_child) = std::io::pipe()?;
        let (from_child, mut child_out) = std::io::pipe()?;
        std::thread::spawn(move || {
            let opened = Opened {
                symbols: Vec::new(),
                inputs: Vec::new(),
                warmup: 0,
                state: None,
                params: None,
                echo: None,
                hears_bar_steps: false,
                hears_order_events: true,
                hears: vike_model::StrategyHears::ALL.bits(),
                ring: true,
            };
            let open = child_pipe::send_build(&mut child_out, BUILD)
                .and_then(|()| child_pipe::check_build(&mut child_in, BUILD, "the tradehub"))
                .and_then(|()| child_pipe::read_message::<_, ToChild>(&mut child_in))
                .and_then(|_| {
                    child_pipe::write_message(&mut child_out, &FromChild::Opened(Box::new(opened)))
                });
            if open.is_err() {
                return;
            }
            let (mut events, _replies) = child.split();
            let asleep = vike_ring_shm::Wait { spin: Duration::ZERO, deadline: None };
            if events.recv(&mut Vec::new(), &asleep) == Ok(vike_ring_shm::Recv::Message) {
                corrupt(raw.raw_cells());
            }
            let _ = std::io::copy(&mut child_in, &mut std::io::sink());
            drop(child_out);
        });
        Ok(Launched {
            child: Box::new(ThreadChild),
            to_child: Box::new(to_child),
            from_child: Box::new(from_child),
            reasons: None,
            ring: Some(host),
        })
    });
    (launcher, starts)
}

/// **A malformed ring slot is garbage** (the module root's failure table): a head out of the ring's window, a slot not
/// at its position, a kind no slot has, each planted by a hostile child in place of its reply, restarts the child in
/// those words (`garbage: ring: <fault>`) and applies nothing.
#[test]
fn a_malformed_ring_slot_is_garbage_and_applies_nothing() {
    // `crates/vike-ring-shm/src/layout.rs`'s cells: the from-child head, and the from-child ring's first slot (its
    // position, its length, its kind)
    const HEAD: usize = 384 / 4;
    const SLOT: usize = 135_168 / 4;
    fn far_head(cells: &[std::sync::atomic::AtomicU32]) {
        cells[HEAD].store(20, Ordering::Release);
    }
    fn wrong_position(cells: &[std::sync::atomic::AtomicU32]) {
        cells[SLOT].store(7, Ordering::Relaxed);
        cells[SLOT + 2].store(1, Ordering::Relaxed);
        cells[HEAD].store(1, Ordering::Release);
    }
    fn unknown_kind(cells: &[std::sync::atomic::AtomicU32]) {
        cells[SLOT + 2].store(9, Ordering::Relaxed);
        cells[HEAD].store(1, Ordering::Release);
    }
    let words = [
        "the peer's head 20 is out of bounds (this side holds 0)",
        "a slot of position 7 read at 0",
        "a slot of kind 9, which no kind has",
    ];
    let plants: [fn(&[std::sync::atomic::AtomicU32]); 3] = [far_head, wrong_position, unknown_kind];
    for (corrupt, words) in plants.into_iter().zip(words) {
        let (launcher, starts) = hostile_launcher(corrupt);
        let (mut proxy, handle) = RemoteStrategy::open(spec(), launcher).expect("it opens");
        let (lane, mut rx) = vike_execution::event_channel(64);
        handle.attach(lane);
        proxy.on_bar(&mut LiveBroker::new(&mut ctx(0.0, 1)), &bar(1, 1.0));
        until("the restart", || starts.load(Ordering::SeqCst) == 2);
        until("the reason", || handle.last_reason().is_some());
        let why = handle.last_reason().unwrap_or_default();
        assert!(why.starts_with(&format!("garbage: ring: {words}")), "{why}");
        assert!(next_reply(&mut rx, Duration::from_millis(200)).is_none(), "nothing applied");
    }
}
