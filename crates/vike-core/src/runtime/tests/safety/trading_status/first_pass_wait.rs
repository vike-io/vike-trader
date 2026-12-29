//! **The restart window** (decision 0246's amendment of 2026-12-20, В1–В3): while an account owes its first
//! reconcile pass only a CLOSE leaves it, by the control door's one rule (`vike_model::order_closes_position`), judged at
//! the drain apart from the folded status; a modify that grows its order past a close is refused, and so is one of a
//! restored order no pass adopted yet; the wait stands from the assembly (`CoreConfig::first_pass_owed`).

use super::*;
use crate::runtime::order_owners_tests::{Events, assembled, cell, config_on, q_id, spy_mount};
use crate::runtime::restore_tests::{open, report, rest_one, run};
use crate::runtime::test_support::sim_engine_with;
use crate::scratch::Scratch;
use vike_marketdata::TickQuote;
use vike_model::events::PositionSide;
use vike_model::{OrderBroker, OrderEventKind, OrderPlacement, RefusalOrderDenial};
use vike_order_sessions::OrderSessions;
use vike_risk::OrderShape;

/// The two legs of the combo below, on `deribit` (`sim`'s row takes no combo).
const LEG_A: &str = "BTC-27MAR26-100000-C";
const LEG_B: &str = "BTC-27MAR26-120000-C";

/// What the test strategy does on its next quote tick.
#[derive(Clone)]
enum Verb {
    /// `place(side, qty, placement, reduce_only)`.
    Place(i32, f64, OrderPlacement, bool),
    /// A modify of the `n`-th order it placed: `(n, new qty, new price)`.
    Modify(usize, Option<f64>, Option<f64>),
    /// A combo of `qty` units on `side`: `LEG_A` at ratio 1 against `LEG_B` at −1.
    Combo(i32, f64),
}

/// Runs the queued verbs on its quote tick and keeps every order event it heard.
struct Verbs {
    queue: Arc<std::sync::Mutex<Vec<Verb>>>,
    heard: Arc<std::sync::Mutex<Vec<OrderEventKind>>>,
    placed: Vec<vike_model::OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for Verbs {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        let verbs: Vec<Verb> = self.queue.lock().unwrap().drain(..).collect();
        for verb in verbs {
            match verb {
                Verb::Place(side, qty, placement, reduce_only) => {
                    let id = broker.place(SymbolId::OWN, "", side, qty, placement, reduce_only);
                    self.placed.push(id);
                }
                Verb::Modify(n, qty, price) => broker.modify(self.placed[n], qty, price, None),
                Verb::Combo(side, qty) => {
                    let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                        symbol: symbol.into(),
                        ratio,
                        limit: None,
                    };
                    broker.submit_combo(side, qty, vec![leg(LEG_A, 1), leg(LEG_B, -1)], None);
                }
            }
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.heard.lock().unwrap().push(event.kind);
    }
}

/// One mount running [`Verbs`] on its engine's venue and symbol, the account owing its first pass from the assembly.
struct Rig {
    core: Core,
    queue: Arc<std::sync::Mutex<Vec<Verb>>>,
    heard: Arc<std::sync::Mutex<Vec<OrderEventKind>>>,
    now: i64,
    on: (Venue, &'static str),
}

impl Rig {
    /// A `sim` `BTCUSDT` account that modifies in place, owing its first pass.
    fn waiting() -> Rig {
        let client = RecordingClient::<OrderSessions> {
            declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
            ..Default::default()
        };
        Rig::on(sim_engine_with(client), "BTCUSDT")
    }

    /// The rig on `engine`, its one mount on the engine's venue and `symbol`, its account owing its first pass.
    fn on(engine: Engine<RecordingClient<OrderSessions>>, symbol: &'static str) -> Rig {
        let queue = Arc::default();
        let heard = Arc::default();
        let strategy =
            Verbs { queue: Arc::clone(&queue), heard: Arc::clone(&heard), placed: Vec::new() };
        let venue = engine.venue;
        let mount = Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: None,
            underlying_symbol: None,
            venue,
            symbol: symbol.into(),
            interval: "1m".into(),
            strategy: Box::new(strategy).into(),
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount),
            first_pass_owed: vec![engine.route_key],
            ..CoreConfig::default()
        };
        let mut core = core_of(engine, Vec::new(), config);
        core.hot.engine.collect_applied_fills = true;
        Rig { core, queue, heard, now: 0, on: (venue, symbol) }
    }

    /// Run `verbs` on one quote tick at 100 and deliver what they raised.
    fn run(&mut self, verbs: Vec<Verb>) {
        self.queue.lock().unwrap().extend(verbs);
        self.now += 1;
        let (venue, symbol) = self.on;
        let q = quote_at(symbol, self.now);
        self.core.drive_strategy_tick_named(
            venue.word(),
            symbol,
            100.0,
            100.0,
            self.now,
            |s, b| s.on_tick_quote(b, &q),
        );
        self.core.dispatch_applied_fills();
    }

    /// Every order sent so far, `(side, qty)`.
    fn sent(&self) -> Vec<(i32, f64)> {
        self.core.hot.engine.client.submissions.iter().map(|r| (r.side, r.qty)).collect()
    }

    /// The denials the core listed (`CoreCold::denied_orders`): a combo's too, which no order event names.
    fn listed(&self) -> Vec<Option<RefusalOrderDenial>> {
        let listed = self.core.cold.denied_orders.as_deref().unwrap_or_default();
        listed.iter().map(|d| d.event.denial).collect()
    }

    /// The denials of a modify the strategy heard (`ModifyDenied`).
    fn modify_denied(&self) -> Vec<RefusalOrderDenial> {
        let heard = self.heard.lock().unwrap();
        heard
            .iter()
            .filter_map(|k| match k {
                OrderEventKind::ModifyDenied { denial, .. } => Some(*denial),
                _ => None,
            })
            .collect()
    }

    /// The venue accepts the last order sent, as a bridge reports it: a modify of it then leaves for the venue.
    fn accept_last(&mut self) {
        let occ = self
            .core
            .hot
            .engine
            .client
            .submissions
            .last()
            .expect("an order went out")
            .order_client_id;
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
        ];
        for event in events {
            self.core.dispatch(Ingest::Event(event));
        }
        self.core.dispatch_applied_fills();
    }

    /// The account's one delivered, empty pass, its balance read: the wait ends.
    fn pass(&mut self) {
        pass(&mut self.core, self.on.0.word(), 0);
    }
}

/// A quote tick of `symbol` at 100 stamped `ts`.
fn quote_at(symbol: &str, ts: i64) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: ts,
        bid: 100.0,
        ask: 100.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: symbol.into(),
    }
}

/// Engine `index` of `c` holds `size` (signed) of `symbol` at 100.
fn set_position(c: &mut Core, index: usize, symbol: &str, size: f64) {
    let venue = c.engine(index).venue;
    let key = (vike_model::InstrumentKey::new(venue, symbol), PositionSide::Both);
    let entry = vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() };
    c.engine_mut(index).account.positions.insert(key, entry);
}

/// Engine `index` of `c` is marked at 100 on `symbol`, on its account and its board.
fn mark(c: &mut Core, index: usize, symbol: &str) {
    let e = c.engine_mut(index);
    let venue = e.venue;
    e.account.set_mark_from(venue, symbol, 100.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(vike_model::InstrumentKey::new(venue, symbol), 100.0, 0);
}

fn market(side: i32, qty: f64) -> Verb {
    Verb::Place(side, qty, OrderPlacement::Market, false)
}

/// `AwaitingFirstBalance` as the fold states it: the status a mount reads in the window.
fn awaiting() -> vike_model::TradingStatus {
    vike_model::TradingStatus::caused(None, TradingStatusCause::AwaitingFirstBalance, 0)
}

/// **The owner's example, 10 000 / 30 000 / 25 000 / 50 000** (the account ceiling `max_account_exposure`, whose
/// resting half is the gate's `live_order_notional`, the registry's live orders by `counted_remaining`), both columns of
/// RISK-3's row 4: boot 1 leaves a resting buy of 30 000 at the venue; boot 2 holds a long of 10 000 and owes its first
/// pass. Either way a new buy of 25 000 in the window is refused `awaiting-first-balance` before the mint, though the
/// gate, whose book does not yet hold the resting buy, would see 35 000 and admit it.
/// - **Gate OPEN** (an enabled venue): the pass adopts the resting buy; the same buy is then refused by the gate
///   (65 000 > 50 000), and one of 10 000 (50 000) goes.
/// - **Gate CLOSED** (the table's default for a venue whose row is not `Enabled`): the pass ends the wait with NOTHING
///   adopted, and the same buy of 25 000 goes: the gate sees 35 000 while 65 000 is real. That is the residual of every
///   venue whose restore is off (polymarket and aster), stated here.
#[test]
fn the_65k_example_is_judged_on_the_adopted_order_and_missed_behind_a_closed_gate() {
    let buy = |core: &mut Core, ts: i64, qty: f64| {
        core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, ts, |_, b| {
            b.place(SymbolId::OWN, "", 1, qty, OrderPlacement::Market, false);
        });
        core.dispatch_applied_fills();
    };
    let listed = |core: &Core| -> Vec<Option<RefusalOrderDenial>> {
        let listed = core.cold.denied_orders.as_deref().unwrap_or_default();
        listed.iter().map(|d| d.event.denial).collect()
    };
    let sent = |core: &Core| -> Vec<(i32, f64)> {
        core.hot.engine.client.submissions.iter().map(|r| (r.side, r.qty)).collect()
    };
    for gate_open in [true, false] {
        let dir = Scratch::reserved("vco-first-pass-65k");
        let (nb, events) = (cell(), Events::default());
        let mut first = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
        first.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 1, |_, b| {
            b.place(SymbolId::OWN, "q", 1, 300.0, OrderPlacement::Limit { price: 100.0 }, false);
        });
        let rested =
            first.hot.engine.client.submissions.last().expect("boot 1 rests its buy").clone();
        assert_eq!((rested.side, rested.qty), (1, 300.0), "PREMISE: 30 000 rests at the venue");
        let resting = vike_order_sessions::test_support::name(rested.order_client_id);
        drop(first);

        let mut config = config_on(&dir, vec![spy_mount(&nb, &events)]);
        if gate_open {
            config = open(config);
        }
        config.first_pass_owed = vec![vike_execution::testing::account_key("sim")];
        let mut core = assembled(config);
        core.hot.engine.gate.limits.max_account_exposure = Some(50_000.0);
        set_position(&mut core, 0, "BTCUSDT", 100.0);
        mark(&mut core, 0, "BTCUSDT");

        buy(&mut core, 2, 250.0);
        assert_eq!(
            listed(&core),
            [Some(RefusalOrderDenial::AwaitingFirstBalance)],
            "open {gate_open}"
        );
        assert!(sent(&core).is_empty(), "open {gate_open}: nothing reached the venue");

        let mut resting_row = report(&resting, vike_model::OrderStatus::Accepted);
        (resting_row.qty, resting_row.price) = (300.0, Some(100.0));
        run(&mut core, vec![resting_row], Vec::new());
        assert!(!core.first_pass_owed(0), "open {gate_open}: the pass ended the wait");
        let key = vike_order_sessions::test_support::key(resting.as_str());
        assert_eq!(
            core.hot.engine.registry.get(&key).is_some_and(|o| o.status.is_live()),
            gate_open,
            "PREMISE: the resting buy is adopted only behind an open gate"
        );

        buy(&mut core, 3, 250.0);
        if gate_open {
            assert_eq!(
                listed(&core).last(),
                Some(&Some(RefusalOrderDenial::OverAccountExposure)),
                "65 000 > 50 000: {:?}",
                core.hot.recent
            );
            assert!(sent(&core).is_empty());
            buy(&mut core, 4, 100.0);
            assert_eq!(sent(&core), [(1, 100.0)], "50 000 fits: {:?}", core.hot.recent);
        } else {
            assert_eq!(sent(&core), [(1, 250.0)], "the residual: 35 000 seen, 65 000 real");
            assert_eq!(listed(&core).len(), 1, "only the window's refusal: {:?}", core.hot.recent);
        }
    }
}

/// **A covered close passes the window** (the spec's rows 5 and 6): long 10, a plain sell of the whole position and a
/// reduce-only sell of 4 both reach the venue while the first pass is owed; nothing is refused.
#[test]
fn a_covered_close_passes_while_the_first_pass_is_owed() {
    let mut rig = Rig::waiting();
    assert!(rig.core.first_pass_owed(0), "PREMISE: the wait stands");
    set_position(&mut rig.core, 0, "BTCUSDT", 10.0);
    rig.run(vec![market(-1, 10.0)]);
    rig.run(vec![Verb::Place(-1, 4.0, OrderPlacement::Market, true)]);
    assert_eq!(rig.sent(), [(-1, 10.0), (-1, 4.0)], "{:?}", rig.core.hot.recent);
    assert!(rig.listed().is_empty(), "{:?}", rig.listed());
}

/// **A close of the whole position passes the window although the book holds a fill's float dust** (the owner's ruling
/// of 2026-12-22): long `0.3 - 0.1` on a 0.1 lot, a plain sell of 0.2 is a close by the gate's reading of a reduce (the
/// position and its size on its lot, `Engine::cover_on_lot_of_key`), at the window's rule and at the drain's status
/// judgement, and reaches the venue; with no lot it would be past the position. A size sized `0.1 + 0.2` against a
/// whole 0.3 is that close too.
#[test]
fn a_close_of_a_dusty_position_on_its_lot_passes_while_the_first_pass_is_owed() {
    let (symbol, none) = (
        vike_marketdata::Symbol::from("BTCUSDT"),
        vike_model::orders::client_id::OrderIdKey::EMPTY,
    );
    let mut rig = Rig::waiting();
    set_position(&mut rig.core, 0, "BTCUSDT", 0.3 - 0.1);
    assert!(!rig.core.closes_in_wait(0, symbol, (-1, 0.2, false), &none), "PREMISE: no lot");
    rig.core.hot.engine.gate.limits.lot_size = Some(0.1);
    assert!(rig.core.closes_in_wait(0, symbol, (-1, 0.2, false), &none), "0.2 on its lot");
    set_position(&mut rig.core, 0, "BTCUSDT", 0.3);
    assert!(rig.core.closes_in_wait(0, symbol, (-1, 0.1 + 0.2, false), &none), "a size on its lot");
    set_position(&mut rig.core, 0, "BTCUSDT", 0.3 - 0.1);
    rig.run(vec![market(-1, 0.2)]);
    assert_eq!(rig.sent(), [(-1, 0.2)], "{:?}", rig.core.hot.recent);
    assert!(rig.listed().is_empty(), "{:?}", rig.listed());
}

/// **A reversal past flat is refused WHOLE** (the spec's row 9, the owner's В2): long 10, a sell of 35 is refused
/// `awaiting-first-balance` and nothing reaches the venue, where the folded `Reducing` judges only its direction and
/// would admit it; the close of 10 sent apart passes.
#[test]
fn a_reversal_past_flat_is_refused_while_the_first_pass_is_owed() {
    let reversal = OrderShape::Order { side: -1, qty: 35.0, reduce_only: false };
    assert!(
        vike_risk::trading_status_admits(&awaiting(), reversal, Some(10.0)).is_ok(),
        "PREMISE: the fold's `Reducing` admits the reversal by its direction"
    );
    let mut rig = Rig::waiting();
    set_position(&mut rig.core, 0, "BTCUSDT", 10.0);
    rig.run(vec![market(-1, 35.0)]);
    assert!(rig.sent().is_empty(), "never split into its close and its rest");
    assert_eq!(rig.listed(), [Some(RefusalOrderDenial::AwaitingFirstBalance)]);
    rig.run(vec![market(-1, 10.0)]);
    assert_eq!(rig.sent(), [(-1, 10.0)], "the close alone goes");
}

/// **A flagged reduce on a flat book closes only where the venue puts the flag on the wire** (the spec's rows 7 and 8,
/// the door's `order_closes`): on bybit it cannot open, so the window lets it out; on ibkr, whose wire drops the flag, it
/// would go out plain and open, so it is no close; without the flag neither is.
#[test]
fn a_flagged_reduce_on_a_flat_book_passes_only_where_the_venue_puts_the_flag_on_the_wire() {
    assert!(Venue::Bybit.clips_reduce_only(), "PREMISE");
    assert!(!Venue::Ibkr.clips_reduce_only(), "PREMISE");
    let bybit = engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let ibkr = engine_on(Venue::Ibkr, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let c = core_of(bybit, vec![(0.0, ibkr)], CoreConfig::default());
    let symbol = vike_marketdata::Symbol::from("BTCUSDT");
    let none = vike_model::orders::client_id::OrderIdKey::EMPTY;
    assert!(c.closes_in_wait(0, symbol, (-1, 4.0, true), &none), "bybit enforces the flag");
    assert!(!c.closes_in_wait(1, symbol, (-1, 4.0, true), &none), "ibkr drops it");
    assert!(!c.closes_in_wait(0, symbol, (-1, 4.0, false), &none), "no flag, no position");
}

/// **A modify that GROWS its order past a close is refused; a shrink and a price move go** (the spec's rows 14–17, the
/// owner's В3): long 10, a resting sell of 4 at 110. Grown to 8 it still closes and leaves for the venue; grown to 35 it
/// would reverse, and the mount hears `ModifyDenied` `awaiting-first-balance` with nothing sent; shrunk to 2, or moved
/// to 111, it goes. Each case on its own rig, so no modify waits on another's answer.
#[test]
fn a_growing_modify_is_denied_while_the_first_pass_is_owed_and_a_shrink_passes() {
    let modified = |qty: Option<f64>, price: Option<f64>| {
        let mut rig = Rig::waiting();
        set_position(&mut rig.core, 0, "BTCUSDT", 10.0);
        rig.run(vec![Verb::Place(-1, 4.0, OrderPlacement::Limit { price: 110.0 }, false)]);
        assert_eq!(rig.sent(), [(-1, 4.0)], "PREMISE: the covered sell rests");
        rig.accept_last();
        rig.run(vec![Verb::Modify(0, qty, price)]);
        (rig.core.hot.engine.client.modifies.len(), rig.modify_denied())
    };
    assert_eq!(modified(Some(8.0), None), (1, vec![]), "grown inside the long it closes");
    assert_eq!(
        modified(Some(35.0), None),
        (0, vec![RefusalOrderDenial::AwaitingFirstBalance]),
        "grown past the long"
    );
    assert_eq!(modified(Some(2.0), None), (1, vec![]), "a shrink");
    assert_eq!(modified(None, Some(111.0)), (1, vec![]), "a price move");
}

/// **A modify of a RESTORED order no pass has adopted yet is refused by name, not lost** (the spec's row 18, the
/// owner's В3): boot 1 leaves its quote resting; boot 2 owes its first pass, its registry holds no such order, and the
/// strategy's modify of it is heard `ModifyDenied` `awaiting-first-balance` under the order's own id, where it used to
/// reach no order and vanish; nothing reaches the venue. Once the pass adopts the order the modify is not refused so.
#[test]
fn a_modify_of_a_restored_order_before_its_pass_is_denied_not_dropped() {
    let dir = Scratch::reserved("vco-first-pass-modify");
    let (resting, nb, events) = rest_one(&dir);
    let mut config = open(config_on(&dir, vec![spy_mount(&nb, &events)]));
    config.first_pass_owed = vec![vike_execution::testing::account_key("sim")];
    let mut core = assembled(config);
    assert!(core.hot.engine.registry.is_empty(), "PREMISE: nothing adopted yet");
    let modify = |core: &mut Core, ts: i64| {
        core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, ts, |_, b| {
            b.modify(q_id(), Some(2.0), None, None);
        });
        core.dispatch_applied_fills();
    };
    let refused = |events: &Events| -> usize {
        let heard = events.lock().unwrap();
        heard
            .iter()
            .filter(|(kind, id)| {
                kind.starts_with("ModifyDenied")
                    && kind.contains("AwaitingFirstBalance")
                    && *id == Some(q_id())
            })
            .count()
    };

    modify(&mut core, 2);
    assert_eq!(refused(&events), 1, "heard under its id: {:?}", events.lock().unwrap());
    assert!(core.hot.engine.client.modifies.is_empty(), "nothing reached the venue");

    run(&mut core, vec![report(&resting, vike_model::OrderStatus::Accepted)], Vec::new());
    assert!(!core.first_pass_owed(0), "PREMISE: the pass ended the wait");
    modify(&mut core, 3);
    assert_eq!(refused(&events), 1, "adopted: the window refuses it no more");
}

/// **A combo is refused WHOLE in the window** (the spec's row 25, `vike_model::OrderIntentKind::opens_whatever_its_legs`,
/// the door's rule): on deribit, with the first pass owed, a combo is listed `awaiting-first-balance` and sends nothing,
/// where the fold's `Reducing` passes a combo; after the pass the same combo goes out.
#[test]
fn a_combo_is_refused_whole_while_the_first_pass_is_owed() {
    assert!(
        vike_risk::trading_status_admits(&awaiting(), OrderShape::Combo, None).is_ok(),
        "PREMISE: the fold's `Reducing` passes a combo"
    );
    let engine = engine_on(Venue::Deribit, LEG_A, RecordingClient::<OrderSessions>::default());
    let mut rig = Rig::on(engine, LEG_A);
    for leg in [LEG_A, LEG_B] {
        mark(&mut rig.core, 0, leg);
    }
    rig.run(vec![Verb::Combo(1, 2.0)]);
    assert!(rig.sent().is_empty(), "{:?}", rig.core.hot.recent);
    assert_eq!(rig.listed(), [Some(RefusalOrderDenial::AwaitingFirstBalance)]);
    rig.pass();
    rig.run(vec![Verb::Combo(1, 2.0)]);
    assert_eq!(rig.sent(), [(1, 2.0)], "after the pass: {:?}", rig.core.hot.recent);
}

/// **The window is judged apart from the fold** (the spec's row 43): the account is also `Reducing` by its own ladder
/// (an operator's word here; a drawdown latch stands at the same step), so the fold may keep that cause instead of
/// `AwaitingFirstBalance`, and its `Reducing` admits a reversal by direction. The drain reads the wait itself: the
/// reversal is still refused `awaiting-first-balance`.
#[test]
fn the_wait_is_judged_apart_from_the_fold_under_a_drawdown_latch() {
    let mut rig = Rig::waiting();
    set_position(&mut rig.core, 0, "BTCUSDT", 10.0);
    account(&mut rig.core, "sim", Reducing);
    let status = rig.core.engine_status(0).expect("an engine");
    assert_eq!(status.state(), Reducing, "PREMISE: both causes stand at `Reducing`");
    let reversal = OrderShape::Order { side: -1, qty: 35.0, reduce_only: false };
    assert!(
        vike_risk::trading_status_admits(&status, reversal, Some(10.0)).is_ok(),
        "PREMISE: the folded status alone admits the reversal ({:?})",
        status.cause()
    );
    rig.run(vec![market(-1, 35.0)]);
    assert!(rig.sent().is_empty());
    assert_eq!(rig.listed(), [Some(RefusalOrderDenial::AwaitingFirstBalance)]);
}

/// **A hot-started account waits its first pass the same way** (the spec's row 1 for `AccountChange::AddEngine`): the
/// start's `FirstBalancePending` rides the engine's own message, and on the new engine a reversal is refused
/// `awaiting-first-balance` while a covered close goes; after its pass the reversal is the gate's to judge, and goes.
#[test]
fn a_hot_started_account_waits_its_first_pass_the_same_way() {
    let queue = Arc::default();
    let heard = Arc::default();
    let strategy =
        Verbs { queue: Arc::clone(&queue), heard: Arc::clone(&heard), placed: Vec::new() };
    let mount = crate::testkit::mount_of(ALT, "BTCUSDT", "1m", Box::new(strategy));
    let placeholder = crate::runtime::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        "BTCUSDT",
    );
    let not_running = vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            ALT.word(),
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: vike_model::ArmingBlock::NoCredentials.as_str().to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    };
    let config = CoreConfig {
        not_running: vec![not_running],
        strategy: Some(mount),
        ..CoreConfig::default()
    };
    let primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(primary, vec![(0.0, placeholder)], config);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let facts = vec![Fact::FirstBalancePending {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
    }];
    c.apply_account_change(
        AccountChange::AddEngine { seed: 500.0, engine: Box::new(alt_engine()), facts },
        0,
    );
    assert_eq!(c.hot.mount_engine, [2], "the mount follows the started engine");
    assert!(c.first_pass_owed(2), "PREMISE: the start's wait stands");
    c.hot.extra_engines[1].1.collect_applied_fills = true;
    set_position(&mut c, 2, "BTCUSDT", 10.0);
    let mut ts = 0;
    let mut run = |c: &mut Core, verbs: Vec<Verb>| {
        queue.lock().unwrap().extend(verbs);
        ts += 1;
        let q = quote_at("BTCUSDT", ts);
        c.drive_strategy_tick_named(ALT.word(), "BTCUSDT", 100.0, 100.0, ts, |s, b| {
            s.on_tick_quote(b, &q)
        });
        c.dispatch_applied_fills();
    };
    let sent = |c: &Core| -> Vec<(i32, f64)> {
        c.hot.extra_engines[1].1.client.submissions.iter().map(|r| (r.side, r.qty)).collect()
    };
    run(&mut c, vec![market(-1, 35.0)]);
    assert!(sent(&c).is_empty(), "{:?}", c.hot.recent);
    let listed: Vec<_> = c
        .cold
        .denied_orders
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|d| d.event.denial)
        .collect();
    assert_eq!(listed, [Some(RefusalOrderDenial::AwaitingFirstBalance)]);
    run(&mut c, vec![market(-1, 10.0)]);
    assert_eq!(sent(&c), [(-1, 10.0)], "the covered close goes");
    pass(&mut c, ALT.word(), 0);
    assert!(!c.first_pass_owed(2));
    run(&mut c, vec![market(-1, 35.0)]);
    assert_eq!(sent(&c), [(-1, 10.0), (-1, 35.0)], "the window is over: {:?}", c.hot.recent);
}

/// **The first passes owed ride the config and stand at the assembly** (`CoreConfig::first_pass_owed`, folded by
/// `assemble_core`): right after the assembly, before any message and so before any boundary, the account reads
/// `Reducing` with `AwaitingFirstBalance` and the core's window bit is set; its pass clears both.
#[test]
fn the_first_passes_owed_ride_the_config_and_stand_at_the_assembly() {
    let mut c = core_of(
        engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig {
            first_pass_owed: vec![vike_execution::testing::account_key(SIM.word())],
            ..CoreConfig::default()
        },
    );
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingFirstBalance)));
    assert_ne!(c.rare & RARE_FIRST_PASS_OWED, 0, "the window bit is set");
    assert!(c.hot.config.first_pass_owed.is_empty(), "folded once");
    pass(&mut c, SIM.word(), 0);
    assert_eq!(said(&c, 0), (Active, None));
    assert_eq!(c.rare & RARE_FIRST_PASS_OWED, 0, "cleared by the pass");
}
