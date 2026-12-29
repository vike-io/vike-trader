//! **The account rules of `[risk]` at the drain** (`CoreConfig::account_rules`, `vike_model::AccountRules`; the
//! verb table of 2026-12-18): a strategy's opening verb cut to what the account's open risk to its stops and the mount's
//! own drawdown leave, or refused, before the mint and the journal; every other verb, an operator's order and an account
//! that states no rule untouched. Each test names the verb rows of the table it covers.
//!
//! The rig: a 10 000 account on `sim` `BTCUSDT` at a mark of 100 and a lot of 0.5, so `open_risk_percent_max = 6`
//! leaves 600 to risk: 6 units with no stop. A combo's rig is the same on the one venue whose row takes a combo.

use super::mount_budget::budget_mount;
use super::*;
use crate::runtime::test_support::{core_of, said_note, sim_engine_with};
use vike_model::{
    AccountRules, OrderBroker, OrderEventKind, OrderPeg, OrderPegAnchor, OrderPlacement,
    OrderRelease, RefusalOrderDenial, SymbolId, Venue,
};
use vike_order_sessions::OrderSessions;

/// The two legs of the combos below, on `deribit` (`sim`'s row takes no combo): `LEG_A` against `LEG_B`.
const LEG_A: &str = "BTC-27MAR26-100000-C";
const LEG_B: &str = "BTC-27MAR26-120000-C";

/// What the test strategy does on its next quote tick.
#[derive(Clone)]
enum Verb {
    /// `place(side, qty, placement, reduce_only)`.
    Place(i32, f64, OrderPlacement, bool),
    /// A bracket at market: `(side, qty, stop loss, take profit)`.
    Bracket(i32, f64, f64, f64),
    /// An OTO list: a market entry `(side, qty)` and its reduce-only stop child at `stop`.
    Oto(i32, f64, f64),
    /// A core-held stop-entry arm: `(side, qty, trigger)`.
    Arm(i32, f64, f64),
    /// A modify of the last placed order to `qty`.
    Modify(f64),
    /// A market order the core holds until `at` (`submit_market_at`): `(side, qty, at)`.
    At(i32, f64, i64),
    /// A combo of `qty` units on `side`: `LEG_A` at ratio 1 against `LEG_B` at −1, at their marks.
    Combo(i32, f64),
    /// An OCO pair of opening limit buys at `price` (`submit_oco`): `(qty_a, qty_b, price)`.
    Oco(f64, f64, f64),
}

/// Runs the queued verbs on its quote tick and keeps what it heard: each denial its orders' events said, and each cut
/// `Strategy::on_order_resized` told, `(order, asked, sent)`.
struct Verbs {
    queue: std::sync::Arc<std::sync::Mutex<Vec<Verb>>>,
    heard: std::sync::Arc<std::sync::Mutex<Vec<OrderEventKind>>>,
    cuts: std::sync::Arc<std::sync::Mutex<Vec<(vike_model::OrderStrategyId, f64, f64)>>>,
    last: Option<vike_model::OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for Verbs {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        for verb in self.queue.lock().unwrap().drain(..) {
            match verb {
                Verb::Place(side, qty, placement, reduce_only) => {
                    self.last =
                        Some(broker.place(SymbolId::OWN, "", side, qty, placement, reduce_only));
                }
                Verb::Bracket(side, qty, stop, take) => {
                    broker.submit_bracket(side, qty, None, stop, take)
                }
                Verb::Oto(side, qty, stop) => {
                    let leg = |side, qty, order_type, trigger_price, reduce_only, parent| {
                        vike_model::OrderListLeg {
                            side,
                            qty,
                            order_type,
                            price: None,
                            trigger_price,
                            trail: None,
                            reduce_only,
                            time_in_force: vike_model::TimeInForce::Gtc,
                            parent,
                            contingency: None,
                            linked: Vec::new(),
                            order_client_id: None,
                        }
                    };
                    let entry = leg(side, qty, vike_model::OrderType::Market, None, false, None);
                    let exit =
                        leg(-side, qty, vike_model::OrderType::Stop, Some(stop), true, Some(0));
                    broker.place_group(
                        SymbolId::OWN,
                        vec![(String::new(), entry), (String::new(), exit)],
                    );
                }
                Verb::Arm(side, qty, trigger) => broker.submit_stop(side, qty, trigger),
                Verb::Modify(qty) => {
                    if let Some(order) = self.last {
                        broker.modify(order, Some(qty), None, None);
                    }
                }
                Verb::At(side, qty, at) => {
                    let release = OrderRelease { at, price: None };
                    broker.submit_market_at(SymbolId::OWN, side, qty, release);
                }
                Verb::Combo(side, qty) => {
                    let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                        symbol: symbol.into(),
                        ratio,
                        limit: None,
                    };
                    broker.submit_combo(side, qty, vec![leg(LEG_A, 1), leg(LEG_B, -1)], None);
                }
                Verb::Oco(a, b, price) => {
                    let leg = |qty| vike_model::OrderListLeg {
                        side: 1,
                        qty,
                        order_type: vike_model::OrderType::Limit,
                        price: Some(price),
                        trigger_price: None,
                        trail: None,
                        reduce_only: false,
                        time_in_force: vike_model::TimeInForce::Gtc,
                        parent: None,
                        contingency: None,
                        linked: Vec::new(),
                        order_client_id: None,
                    };
                    broker.submit_oco(leg(a), leg(b));
                }
            }
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if matches!(event.kind, OrderEventKind::Denied { .. }) {
            self.heard.lock().unwrap().push(event.kind);
        }
    }
    fn on_order_resized(
        &mut self,
        _broker: &mut LiveBroker,
        order: vike_model::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.cuts.lock().unwrap().push((order, asked, sent));
    }
}

struct Rig {
    core: CoreThread<RecordingClient<OrderSessions>>,
    queue: std::sync::Arc<std::sync::Mutex<Vec<Verb>>>,
    heard: std::sync::Arc<std::sync::Mutex<Vec<OrderEventKind>>>,
    cuts: std::sync::Arc<std::sync::Mutex<Vec<(vike_model::OrderStrategyId, f64, f64)>>>,
    now: i64,
    /// The venue and symbol its quote ticks arrive on, its mount's own.
    on: (Venue, &'static str),
}

impl Rig {
    /// A 10 000 account under `rules`, its one mount on `sim` `BTCUSDT`, marked at 100.
    fn new(rules: Option<AccountRules>) -> Rig {
        Rig::journaled(rules, None)
    }

    /// [`Rig::new`] on a core that journals into `journal` (a live or paper node's lowering, the write-ahead record
    /// first) when it is `Some`, as a history core's without one.
    fn journaled(rules: Option<AccountRules>, journal: Option<JournalConfig>) -> Rig {
        Rig::of(CoreConfig { account_rules: rules, journal, ..CoreConfig::default() })
    }

    /// [`Rig::new`] over `config`: its rules, its journal and what a boot restored into it.
    fn of(config: CoreConfig) -> Rig {
        Rig::on(sim_engine_with(RecordingClient::<OrderSessions>::default()), "BTCUSDT", config)
    }

    /// [`Rig::new`] on `deribit`'s `LEG_A`, both combo legs marked at 100.
    fn on_deribit(rules: Option<AccountRules>) -> Rig {
        let engine = vike_execution::testing::engine_on(
            Venue::Deribit,
            LEG_A,
            RecordingClient::<OrderSessions>::default(),
        );
        let config = CoreConfig { account_rules: rules, ..CoreConfig::default() };
        let mut rig = Rig::on(engine, LEG_A, config);
        for leg in [LEG_A, LEG_B] {
            let e = &mut rig.core.hot.engine;
            e.account.set_mark_from(Venue::Deribit, leg, 100.0, MarkSource::VenueMark, 0);
            e.price_board.set_mark(vike_model::InstrumentKey::new(Venue::Deribit, leg), 100.0, 0);
        }
        rig
    }

    /// The rig on `engine`, its one mount on the engine's venue and `symbol`, over `config`.
    fn on(
        engine: Engine<RecordingClient<OrderSessions>>,
        symbol: &'static str,
        config: CoreConfig,
    ) -> Rig {
        let queue = std::sync::Arc::default();
        let heard = std::sync::Arc::default();
        let cuts = std::sync::Arc::default();
        let strategy = Verbs {
            queue: std::sync::Arc::clone(&queue),
            heard: std::sync::Arc::clone(&heard),
            cuts: std::sync::Arc::clone(&cuts),
            last: None,
        };
        let venue = engine.venue;
        let mount = Mount { strategy: Box::new(strategy).into(), venue, ..budget_mount(symbol) };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount),
            journal_fence_waits_out_stalls: true,
            ..config
        };
        let mut core = core_of(engine, Vec::new(), config);
        core.hot.engine.collect_applied_fills = true;
        // a lot every figure below sits on, so a cut's float lands on its grid
        core.hot.engine.gate.limits.lot_size = Some(0.5);
        Rig { core, queue, heard, cuts, now: 0, on: (venue, symbol) }
    }

    /// Run `verbs` on one quote tick at 100 and deliver what they raised.
    fn run(&mut self, verbs: Vec<Verb>) {
        self.queue.lock().unwrap().extend(verbs);
        self.now += 1;
        let (venue, symbol) = self.on;
        self.core.drive_strategy_tick_named(
            venue.word(),
            symbol,
            100.0,
            100.0,
            self.now,
            |s, ctx| s.on_tick_quote(ctx, &quote_tick()),
        );
        self.core.dispatch_applied_fills();
        // the drain-loop boundary's tell, as the run loop's (`run_loop.rs`): a cut the drain queued is heard there
        if self.core.rare & RARE_STATUS_TELL != 0 {
            self.core.drive_strategy_trading_status();
        }
    }

    /// Every order sent so far, `(side, qty)`.
    fn sent(&self) -> Vec<(i32, f64)> {
        self.core.hot.engine.client.submissions.iter().map(|r| (r.side, r.qty)).collect()
    }

    /// The sizes the strategy heard its orders cut to (`Strategy::on_order_resized`'s `sent`).
    fn resized(&self) -> Vec<f64> {
        self.cuts.lock().unwrap().iter().map(|&(_, _, sent)| sent).collect()
    }

    /// The denials the strategy heard.
    fn denied(&self) -> Vec<RefusalOrderDenial> {
        let heard = self.heard.lock().unwrap();
        heard
            .iter()
            .filter_map(|k| match k {
                OrderEventKind::Denied { denial, .. } => Some(*denial),
                _ => None,
            })
            .collect()
    }

    /// The denials the core listed (`CoreCold::denied_orders`): a combo's too, which no order event names.
    fn listed(&self) -> Vec<Option<RefusalOrderDenial>> {
        let listed = self.core.cold.denied_orders.as_deref().unwrap_or_default();
        listed.iter().map(|d| d.event.denial).collect()
    }
}

/// The open-risk ceiling alone, at `percent`.
fn ceiling(percent: f64) -> Option<AccountRules> {
    Some(AccountRules { open_risk_percent_max: Some(percent), ..AccountRules::default() })
}

/// The drawdown cut alone: twice the mount's drawdown off the size, never below a quarter of it.
fn drawdown_cut() -> Option<AccountRules> {
    Some(AccountRules {
        drawdown_size_cut: Some(2.0),
        drawdown_size_percent_min: Some(25.0),
        ..AccountRules::default()
    })
}

fn market(side: i32, qty: f64) -> Verb {
    Verb::Place(side, qty, OrderPlacement::Market, false)
}

/// R6, the OFF path: a profile with no account rule (`ProfileRisk::account_rules` is `None`) leaves every verb as
/// asked, says nothing, counts nothing and gathers nothing; a rule whose ceiling the order fits leaves it as asked too.
#[test]
fn no_rule_or_room_enough_leaves_every_order_as_asked() {
    assert_eq!(vike_model::ProfileRisk::default().account_rules(), None, "no key, no rule");
    for rules in [None, ceiling(100.0)] {
        let mut rig = Rig::new(rules);
        rig.run(vec![market(1, 10.0), Verb::Bracket(1, 2.0, 95.0, 110.0)]);
        assert_eq!(rig.sent(), vec![(1, 10.0), (1, 2.0)], "{rules:?}");
        assert!(rig.resized().is_empty(), "{rules:?}");
        assert_eq!(rig.core.cold.orders_reduced, 0);
        assert!(said_note(&rig.core, "order.account_rule_reduced").is_empty());
        assert!(rig.core.cold.mount_pnl_peaks.is_empty(), "no drawdown rule gathers no peak");
    }
}

/// Rows 1 and 2 (`Submit` market and stop entries) and R2: an opening order past the ceiling goes out cut to the room,
/// floored to the lot, and the strategy hears the cut by its own hook (`Strategy::on_order_resized`: the order's id, the
/// size asked, the size sent), told at the drain-loop boundary, never inside the drain; a stop entry at its trigger.
/// PARITY: both drains (the fast one and the general one) and both lowerings (a journaling core's, live and paper, its
/// write-ahead record carrying the cut order, and a history core's, the backtest on the core) cut and tell alike.
#[test]
fn an_opening_submit_past_the_ceiling_is_cut_and_heard() {
    for (general, journaled) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = super::mount_budget::budget_journal_dir();
        let journal = journaled.then(|| JournalConfig::at(dir.to_path_buf()));
        let mut rig = Rig::journaled(ceiling(6.0), journal);
        rig.core.cold.drain_general = general;
        rig.run(vec![market(1, 10.0)]);
        assert_eq!(rig.sent(), vec![(1, 6.0)], "general drain: {general}, journaled: {journaled}");
        assert_eq!(rig.resized(), vec![6.0], "the strategy hears its order cut");
        let cuts = rig.cuts.lock().unwrap().clone();
        let first = vike_model::OrderStrategyId::new(1).expect("an id");
        assert_eq!(cuts, vec![(first, 10.0, 6.0)], "its id, the size asked, the size sent");
        assert!(rig.core.cold.resizes_due.is_empty(), "told once");
        assert_eq!(rig.core.cold.orders_reduced, 1);
        assert_eq!(said_note(&rig.core, "order.account_rule_reduced").len(), 1);
    }
    // a buy stop at 200: 5 units risk 1 000 at the trigger, 600 fit
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Place(1, 5.0, OrderPlacement::Stop { trigger: 200.0 }, false)]);
    assert_eq!(rig.sent(), vec![(1, 3.0)]);
}

/// Rows 1, 3 and 21: with no room left an opening order is refused (`open-risk-full`, heard as a denial), while a
/// covered reduce and a reduce-only order pass whole (a position without a stop counts at its whole value, В8).
#[test]
fn no_room_refuses_an_opening_order_and_never_a_reduce() {
    let mut rig = Rig::new(ceiling(6.0));
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", 100.0, 100.0);
    rig.run(vec![
        market(1, 1.0),
        market(-1, 5.0),
        Verb::Place(-1, 5.0, OrderPlacement::Market, true),
    ]);
    assert_eq!(rig.sent(), vec![(-1, 5.0), (-1, 5.0)], "the reduces went whole");
    assert_eq!(rig.denied(), vec![RefusalOrderDenial::OpenRiskFull]);
}

/// Row 21 on the lot (`CoreThread::opening_part` reads a reduce as the gate does, `vike_model::reduce_on_lot`): with no
/// room left, a full close of a book carrying a fill's float dust (`60.3 - 0.1` is `60.199999999999996` on a 0.1 lot)
/// opens nothing, so it goes whole and is never refused `open-risk-full` for the dust it would read past the position.
#[test]
fn no_room_never_refuses_a_covered_close_of_a_dusty_book() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.core.hot.engine.gate.limits.lot_size = Some(0.1);
    let book = 60.3 - 0.1;
    assert_ne!(book, 60.2, "the dust under test");
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", book, 100.0);
    rig.run(vec![market(1, 0.1)]);
    assert_eq!(rig.denied(), vec![RefusalOrderDenial::OpenRiskFull], "the premise: no room left");
    assert!(rig.sent().is_empty());
    rig.run(vec![market(-1, 60.2)]);
    assert_eq!(rig.denied(), vec![RefusalOrderDenial::OpenRiskFull], "the close is not refused");
    let sent = rig.sent();
    assert!(matches!(sent.as_slice(), [(-1, qty)] if (qty - 60.2).abs() < 1e-9), "{sent:?}");
}

/// Row 4: a reversal's closing part is never cut; its opening part is. Long 2 (200 risked whole), sell 10: 2 close, 8
/// open risking 800 against the 400 left, so half of them go.
#[test]
fn a_reversal_cuts_its_opening_part_only() {
    let mut rig = Rig::new(ceiling(6.0));
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", 2.0, 100.0);
    rig.run(vec![market(-1, 10.0)]);
    assert_eq!(rig.sent(), vec![(-1, 6.0)]);
}

/// R1's protective stop: a reduce-only stop resting on the account covers its position, so the position risks the
/// move to it (10 × 5 = 50), not its whole value; the next entry has the rest of the room.
#[test]
fn a_resting_protective_stop_counts_the_move_to_it() {
    let mut rig = Rig::new(ceiling(6.0));
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    rig.run(vec![Verb::Place(-1, 10.0, OrderPlacement::Stop { trigger: 95.0 }, true)]);
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent(), vec![(-1, 10.0), (1, 5.5)], "550 of room: 5.5 units at 100");
}

/// Rows 12 and 13 (`Bracket`, `OrderList` OTO): the entry is judged with its own stop child as its stop and every leg
/// is cut by one share in one step (В10): 200 at 100 stopped at 95 risks 1 000, 600 fit.
#[test]
fn a_bracket_and_an_oto_list_are_cut_whole_with_their_stop() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Bracket(1, 200.0, 95.0, 110.0)]);
    assert_eq!(rig.sent(), vec![(1, 120.0)], "the bracket's entry");
    let held: Vec<f64> = rig.core.cold.held_orders.iter().map(|(_, r)| r.qty).collect();
    assert_eq!(held, vec![120.0, 120.0], "its exits, held for its fill, cut alike");

    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Oto(1, 200.0, 95.0)]);
    assert_eq!(rig.sent(), vec![(1, 120.0)], "the list's entry");
    let held: Vec<f64> = rig.core.cold.held_orders.iter().map(|(_, r)| r.qty).collect();
    assert_eq!(held, vec![120.0], "its stop child, cut alike");
    assert_eq!(rig.core.cold.orders_reduced, 1, "one verb cut");
}

/// Row 18 (`ArmConditional`): a stop entry the core holds is judged once, at the arm, at its trigger (10 at 150 risk
/// 1 500, 600 fit); its fire is not judged again (В13).
#[test]
fn an_arm_is_cut_at_the_arm() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Arm(1, 10.0, 150.0)]);
    let armed: Vec<f64> = rig
        .core
        .cold
        .emulated
        .order_emulation_arms
        .values()
        .flat_map(|book| book.iter().map(|(_, a)| a.order.size).collect::<Vec<_>>())
        .collect();
    assert_eq!(armed, vec![4.0]);
    assert_eq!(rig.core.cold.orders_reduced, 1);
}

/// Rows 9 and 10 (`Modify`): a modify that GROWS an opening order has its growth cut to the room (the ceiling alone,
/// В11), one that shrinks it passes as asked. A limit buy of 5 at 100 rests (500 risked), grown to 10: 100 of room
/// is 1 unit more.
#[test]
fn a_growing_modify_is_cut_and_a_shrinking_one_passes() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Place(1, 5.0, OrderPlacement::Limit { price: 100.0 }, false)]);
    assert_eq!(rig.sent(), vec![(1, 5.0)]);
    rig.run(vec![Verb::Modify(10.0)]);
    assert_eq!(rig.resized(), vec![6.0], "the growth cut to 1: the modify goes out at 6");
    assert_eq!(said_note(&rig.core, "order.account_rule_reduced").len(), 1);
    assert!(rig.denied().is_empty());
    rig.run(vec![Verb::Modify(3.0)]);
    assert_eq!(rig.resized(), vec![6.0], "a decrease passes as asked, unsaid");
    assert_eq!(rig.core.cold.orders_reduced, 1);
}

/// R3 to R5: the drawdown cut is the MOUNT's own. A mount 1 000 under its peak on a 10 000 account is 1 000 / 11 000
/// down, so `drawdown_size_cut = 2` sends 1 − 2 × 0.0909 of the asked size, floored to the 0.5 lot: 8 of 10. A
/// covered reduce is never cut (R4).
#[test]
fn the_drawdown_cut_is_the_mounts_own() {
    let mut rig = Rig::new(drawdown_cut());
    let mount = rig.core.hot.mount_ids.slot(0);
    rig.core.cold.mount_pnl_peaks = vec![Some((mount, 1_000.0))];
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent(), vec![(1, 8.0)]);
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    rig.run(vec![market(-1, 4.0)]);
    assert_eq!(rig.sent(), vec![(1, 8.0), (-1, 4.0)], "a covered reduce goes whole");
}

/// В2 (row 8): an OPERATOR's order passes no drain, so no account rule cuts or refuses it, though the account is full.
#[test]
fn an_operator_order_is_never_cut() {
    let mut rig = Rig::new(ceiling(6.0));
    set_position(&mut rig.core.hot.engine, "sim", "BTCUSDT", 100.0, 100.0);
    let request = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    rig.core.apply_intent(vike_model::OrderIntent::Submit(Box::new(request)), 1);
    assert_eq!(rig.sent(), vec![(1, 10.0)]);
    assert_eq!(rig.core.cold.orders_reduced, 0);
}

/// R1 counts a resting MARKET order at the mark whatever number it names (`vike_model::OrderRequest::stated_price`: a
/// market order states none, it fills at the market): an operator's market buy of 4 "at 1" (the node's door lowers a
/// market order's price as it came) risks 400, not 4, so the next entry has the 200 left.
#[test]
fn a_resting_market_order_counts_at_the_mark_whatever_it_names() {
    let mut rig = Rig::new(ceiling(6.0));
    let request = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 4.0,
        order_type: vike_model::OrderType::Market,
        price: Some(1.0),
        ..Default::default()
    };
    rig.core.apply_intent(vike_model::OrderIntent::Submit(Box::new(request)), 1);
    assert_eq!(rig.sent(), vec![(1, 4.0)], "PREMISE: it rests, the recording client fills none");
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent(), vec![(1, 4.0), (1, 2.0)], "{:?}", rig.core.hot.recent);
}

/// В5: the drawdown peak SURVIVES a restart, so a restart never relaxes the cut. The core's `Snapshot` carries each
/// live mount's peak (`vike_journal::JournalRecord::Snapshot`'s `mount_pnl_peaks`), the boot restore hands it on
/// (`crate::replay::RestoreReport::apply_to`, `CoreConfig::mount_pnl_peaks`) and the assembly puts it back on its
/// mount's slot: the restarted core cuts 10 to 8, as the core before it did. A journal written before the field reads
/// with no peak (`vike_journal`'s `a_snapshot_from_before_format_40_reads_its_stand_ins_and_its_hash_fences`).
#[test]
fn the_drawdown_peak_survives_a_restart() {
    let dir = super::mount_budget::budget_journal_dir();
    let tmp = crate::scratch::Scratch::created("account-rules-peak-tmp");
    let journal = || Some(JournalConfig::at(dir.to_path_buf()));
    let mut rig = Rig::journaled(drawdown_cut(), journal());
    let mount = rig.core.hot.mount_ids.slot(0);
    rig.core.cold.mount_pnl_peaks = vec![Some((mount, 1_000.0))];
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent(), vec![(1, 8.0)], "PREMISE: the cut before the restart");
    rig.core.write_exit_snap(rig.now);
    drop(rig);

    let restore =
        crate::replay::restore_for_boot::<OrderSessions>(journal().as_ref(), &tmp, 7, &[])
            .expect("read");
    let mut config =
        CoreConfig { account_rules: drawdown_cut(), journal: journal(), ..CoreConfig::default() };
    restore.apply_to(&mut config);
    assert_eq!(config.mount_pnl_peaks, vec![(mount, 1_000.0)], "the `Snapshot` carried it");
    let mut rig = Rig::of(config);
    assert_eq!(rig.core.cold.mount_pnl_peaks, vec![Some((mount, 1_000.0))], "on its slot again");
    rig.now = 10;
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent().last(), Some(&(1, 8.0)), "the same cut: {:?}", rig.core.hot.recent);
}

/// R1 counts an order the core HOLDS until its release (`held_release.rs`: in no registry until it goes): a market buy
/// of 4 held until 5 000 risks 400 at the mark, so the next entry has the 200 left.
#[test]
fn an_order_held_for_its_release_counts() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::At(1, 4.0, 5_000)]);
    assert_eq!(rig.core.cold.held_releases.len(), 1, "PREMISE: held");
    assert!(rig.sent().is_empty(), "PREMISE: nothing sent");
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent(), vec![(1, 2.0)]);
}

/// R1 counts an emulated parent's UNSENT remainder (`emulated.rs`; its live child is in the registry, counted there):
/// a pegged buy of 4 the core chases on `sim` (no book there holds a peg) risks 400 at the mark, so the next entry has
/// the 200 left.
#[test]
fn an_emulated_parents_unsent_remainder_counts() {
    let mut rig = Rig::new(ceiling(6.0));
    let peg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };
    rig.run(vec![Verb::Place(1, 4.0, OrderPlacement::Pegged { peg }, false)]);
    assert!(!rig.core.cold.emulated.working.is_empty(), "PREMISE: the core works it");
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent().last(), Some(&(1, 2.0)), "{:?}", rig.core.hot.recent);
}

/// R1 counts a RESTING combo leg by leg, each at its mark with no stop of its own (В8): a combo of 2 rests, 2 × 100 on
/// each leg, 400; a limit buy of 10 at 100 then has the 200 left.
#[test]
fn a_resting_combo_counts_leg_by_leg() {
    let mut rig = Rig::on_deribit(ceiling(6.0));
    rig.run(vec![Verb::Combo(1, 2.0)]);
    assert_eq!(rig.sent(), vec![(1, 2.0)], "PREMISE: the combo rests: {:?}", rig.core.hot.recent);
    rig.run(vec![Verb::Place(1, 10.0, OrderPlacement::Limit { price: 100.0 }, false)]);
    assert_eq!(rig.sent(), vec![(1, 2.0), (1, 2.0)], "{:?}", rig.core.hot.recent);
}

/// R1 counts a resting OCO pair of entries by its LARGER leg (`vike_risk::account_rules::OpenRiskRow::set`: only one leg
/// can fill): limit buys of 3 and 2 at 100 risk 300, not 500, so a market buy of 10 has the 300 left. The legs' links
/// were stripped from their requests when they were sent, so the pair is read off the contingency book.
#[test]
fn a_resting_oco_pair_of_entries_counts_its_larger_leg() {
    let mut rig = Rig::new(ceiling(6.0));
    rig.run(vec![Verb::Oco(3.0, 2.0, 100.0)]);
    assert_eq!(
        rig.sent(),
        vec![(1, 3.0), (1, 2.0)],
        "PREMISE: the pair rests: {:?}",
        rig.core.hot.recent
    );
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent().last(), Some(&(1, 3.0)), "{:?}", rig.core.hot.recent);
}

/// R1 meets NO emulated OCO pair: a leg of a list is never emulated (`vike_venues::emulation_of`), so pegged buys the
/// core would chase on `sim` alone (`an_emulated_parents_unsent_remainder_counts`) go, as an OCO pair, as plain orders,
/// their links in the contingency book, and count there by the larger leg: 3 and 2 at the mark risk 300, not 500, so a
/// market buy of 10 has the 300 left.
#[test]
fn an_oco_pair_of_pegged_entries_is_never_emulated_and_counts_its_larger_leg() {
    let mut rig = Rig::new(ceiling(6.0));
    let peg = Some(OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 });
    let leg = |(id, other): (&str, &str), qty| vike_model::OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Pegged,
        peg,
        contingency_type: Some(vike_model::ContingencyType::Oco),
        linked_order_ids: vec![key(other)],
        ..Default::default()
    };
    for (ids, qty) in [(("peg-a", "peg-b"), 3.0), (("peg-b", "peg-a"), 2.0)] {
        rig.core.apply_intent(vike_model::OrderIntent::Submit(Box::new(leg(ids, qty))), 1);
    }
    assert!(rig.core.cold.emulated.working.is_empty(), "never emulated: {:?}", rig.core.hot.recent);
    assert_eq!(
        rig.sent(),
        vec![(1, 3.0), (1, 2.0)],
        "PREMISE: the pair rests: {:?}",
        rig.core.hot.recent
    );
    rig.run(vec![market(1, 10.0)]);
    assert_eq!(rig.sent().last(), Some(&(1, 3.0)), "{:?}", rig.core.hot.recent);
}

/// Row 16 (`Combo`) end to end, REFUSE-ONLY (В12): with room a combo goes out whole (2 units, 400 of the 600); one a
/// rule would cut (4 units, 800) is refused whole, never cut to the 3 that fit; with the account full (a position of
/// 100 risking 10 000) one is refused too. Each refusal is listed as `open-risk-full`, and nothing counts as cut.
#[test]
fn a_combo_goes_whole_with_room_and_is_refused_when_full() {
    let mut rig = Rig::on_deribit(ceiling(6.0));
    rig.run(vec![Verb::Combo(1, 2.0)]);
    assert_eq!(rig.sent(), vec![(1, 2.0)], "room: whole: {:?}", rig.core.hot.recent);
    assert!(rig.listed().is_empty());

    let mut rig = Rig::on_deribit(ceiling(6.0));
    rig.run(vec![Verb::Combo(1, 4.0)]);
    assert!(rig.sent().is_empty(), "never cut");
    assert_eq!(rig.listed(), vec![Some(RefusalOrderDenial::OpenRiskFull)]);

    let mut rig = Rig::on_deribit(ceiling(6.0));
    set_position(&mut rig.core.hot.engine, "deribit", LEG_A, 100.0, 100.0);
    rig.run(vec![Verb::Combo(1, 2.0)]);
    assert!(rig.sent().is_empty(), "full: refused");
    assert_eq!(rig.listed(), vec![Some(RefusalOrderDenial::OpenRiskFull)]);
    assert_eq!(rig.core.cold.orders_reduced, 0, "a combo is never cut");
}
