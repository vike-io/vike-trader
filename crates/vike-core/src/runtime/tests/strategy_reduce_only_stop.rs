//! A MOUNTED STRATEGY'S REDUCE-ONLY STOP (`LiveBrokerState::submit_stop_reduce`): the strategy's twin of the
//! operator's `--type stop --reduce-only`, through the same capability preflight and the same core-held
//! arm (`hot/conditional.rs`'s `arm_core_held_stop`), differing only in the route (`EngineRoute::Mount`).
//! White-box, driven the way the runtime drives a strategy (`drive_strategy_feed_status` -> the hook ->
//! `drain_broker` -> `apply_strategy_intent`), so the verb, the drain's carry of the trigger, the preflight
//! and the arm are all in the path.
//!
//! What each test pins:
//!
//! * a venue whose row REFUSES a reduce-only stop (no `stop` kind, or `stop` an entry kind only)
//!   has the CORE hold it, as the mount's own (`OrderEmulationArmRoute::mount`); the fire is a reduce-only market capped to
//!   the position, and its order client id is the mount's;
//! * a venue whose row takes it rests a NATIVE reduce-only stop, owned by the mount, and arms
//!   nothing in the core;
//! * a stop that fires after the position was closed another way drops and sends NOTHING (the defect the verb
//!   exists for), and a re-armed stop stays the mount's;
//! * a fired stop is NOT re-armed behind its mount's own `mass_cancel`, its `cancel(id)` or its unmount, and a
//!   strategy's `mass_cancel` leaves an operator's fired stop on the pair watched (decisions 0199 and 0237);
//! * a PAPER engine's stop reaches the simulator, as an operator's does (decision 0201), and says so once;
//! * the close a held stop fires is the stop's order: heard under the id `OrderBroker::place` returned for it, and
//!   by its fill alone for the inherent verb's stop, which has no id (decision 0313);
//! * a stop with no usable trigger is denied by the drain's order-terms rule before anything is minted, on the
//!   mount's order, and the operator's list holds it.

use super::*;
use vike_execution::PositionEntry;
use vike_execution::testing::RecordingClient;
use vike_model::Venue;
use vike_model::events::PositionSide;
use vike_model::{AccountTier, OrderIntent, OrderRequest, OrderStatus, OrderStrategyId, OrderType};
use vike_order_sessions::OrderSessions;

use crate::runtime::test_support::{core_of, said_notes};
use vike_execution::testing::engine_on;
use vike_model::SymbolId;

type Core = CoreThread<RecordingClient<OrderSessions>>;

const SYM: &str = "X";

/// Rests ONE reduce-only SELL stop of `qty` at `trigger` on its first feed-status call, and nothing else.
struct ReduceStop {
    qty: f64,
    trigger: f64,
}

impl Strategy<LiveBroker<'_>> for ReduceStop {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_stop_reduce(-1, self.qty, self.trigger);
    }
}

/// A core whose one engine is `venue`'s, holding `position` of `X` (a ROSTER venue, so its capability row is
/// enforced), with one mount on it running [`ReduceStop`].
fn core(venue: Venue, position: f64, tier: Option<AccountTier>, trigger: f64) -> Core {
    core_running(venue, position, tier, Box::new(ReduceStop { qty: 2.0, trigger }))
}

/// [`core`] with its mount running `strategy`.
fn core_running(
    venue: Venue,
    position: f64,
    tier: Option<AccountTier>,
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> Core {
    let mut engine = engine_on(venue, SYM, RecordingClient::<OrderSessions>::default());
    if let Some(tier) = tier {
        engine.set_tier(tier);
    }
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("rs".to_string()),
        underlying_symbol: None,
        venue,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: strategy.into(),
    };
    let mut c =
        core_of(engine, Vec::new(), CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
    set_position(&mut c, venue.word(), position);
    c
}

fn set_position(c: &mut Core, venue: &str, size: f64) {
    let venue = vike_model::Venue::from_word(venue).expect("a venue");
    let key = (vike_model::InstrumentKey::new(venue, SYM), PositionSide::Both);
    if size == 0.0 {
        c.hot.engine.account.positions.shift_remove(&key);
    } else {
        c.hot
            .engine
            .account
            .positions
            .insert(key, PositionEntry { size, average_price: 100.0, ..Default::default() });
    }
}

/// The mount's strategy runs: the hook rests its stop through the real drain.
fn run_strategy(c: &mut Core, venue: &str) {
    let venue = vike_model::Venue::from_word(venue).expect("a venue's word");
    c.drive_strategy_feed_status(venue, SYM.into(), FeedStatus::Disconnected);
}

fn armed(c: &Core) -> usize {
    c.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum()
}

/// **THE ARM, for a venue whose row refuses a reduce-only stop.** The strategy's stop is HELD by the core,
/// with nothing minted, registered or sent, as the MOUNT's own (so its fire is that strategy's order), on the
/// tick lane though the profile's knob is off, and the ring names the mount. Run for both rows the capability
/// map sends down this path.
#[test]
fn a_strategys_reduce_only_stop_the_row_refuses_is_held_by_the_core_as_the_mounts_own() {
    for venue in [Venue::Polymarket, Venue::Ig] {
        let mut c = core(venue, 2.0, None, 95.0);
        let sequence_before = c.hot.order_client_id_gen.state().1;
        assert!(
            c.rare & RARE_TICK_CONDITIONALS == 0,
            "{venue}: precondition: the knob is off and nothing rests"
        );

        run_strategy(&mut c, venue.word());

        assert!(c.hot.engine.client.submissions.is_empty(), "{venue}: nothing reaches the venue");
        assert!(
            c.hot.engine.registry.is_empty(),
            "{venue}: nothing was registered, so nothing was rejected"
        );
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            sequence_before,
            "{venue}: validate-then-mint: no order client id burned"
        );
        assert_eq!(armed(&c), 1, "{venue}");
        let a = c.cold.emulated.cond_engine.values().next().expect("the arm's side record");
        assert!(
            a.reduce_only && a.covered && a.engine == 0 && a.mount == Some(0),
            "{venue}: held as the mount's own, over a position it reduces: {a:?}"
        );
        assert!(
            c.rare & RARE_TICK_CONDITIONALS != 0,
            "{venue}: a stop checked per closed bar is no protection"
        );
        let by_mount =
            NoteCoreHeldStopTerm::CancelByIdMount { mount: c.hot.mount_ids.slot_name(0) };
        let by_mount = vike_errors::ParamValue::error(by_mount.error_code());
        let armed_notes = said_notes(&c, &[NoteCoreHeldStopArmId::Armed.word()]);
        assert_eq!(
            armed_notes.iter().filter(|n| n.params().contains(&by_mount)).count(),
            1,
            "{venue}: the note names the mount: {:?}",
            c.hot.recent
        );

        // The crossing sends a market for the 2 held, reduce-only, and it is the MOUNT's order.
        c.fire_conditionals_at_price(venue.word(), SYM, 94.0, 5);
        let sent = &c.hot.engine.client.submissions;
        assert_eq!(sent.len(), 1, "{venue}: fired once");
        assert_eq!(
            (sent[0].order_type.clone(), sent[0].side, sent[0].qty, sent[0].reduce_only),
            (OrderType::Market, -1, 2.0, true),
            "{venue}: a reduce-only market for the position"
        );
        assert_eq!(
            c.mount_of_name(&vike_order_sessions::test_support::name(sent[0].order_client_id)),
            Some(0),
            "{venue}: the strategy's own order: its fills and events reach it"
        );
    }
}

/// **A venue whose row TAKES a reduce-only stop gets a NATIVE one**: the order reaches the client as a stop
/// with its trigger and the flag, owned by the mount, and the core arms nothing. (`vike-venues`' row is the
/// authority; binance lists `stop` among its `reduce_only_kinds`.)
#[test]
fn on_a_venue_whose_row_takes_it_the_strategys_reduce_only_stop_is_a_native_stop() {
    let mut c = core(Venue::Binance, 2.0, None, 95.0);

    run_strategy(&mut c, "binance");

    assert_eq!(armed(&c), 0, "the core holds nothing: the venue does");
    assert!(c.cold.emulated.cond_engine.is_empty());
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "one native order: {sent:?}");
    assert_eq!(
        (
            sent[0].order_type.clone(),
            sent[0].side,
            sent[0].qty,
            sent[0].trigger_price,
            sent[0].reduce_only
        ),
        (OrderType::Stop, -1, 2.0, Some(95.0), true),
        "a reduce-only stop with its trigger"
    );
    assert_eq!(
        c.mount_of_name(&vike_order_sessions::test_support::name(sent[0].order_client_id)),
        Some(0),
        "the mount's own order"
    );
}

/// **THE DEFECT THE VERB EXISTS FOR.** The position is closed another way while the stop rests; the stop that
/// fires afterwards sends NOTHING (a plain stop would OPEN a position on the far side), says so by name, and is
/// gone.
#[test]
fn a_stop_that_fires_after_the_position_was_closed_another_way_sends_nothing() {
    let mut c = core(Venue::Polymarket, 2.0, None, 95.0);
    run_strategy(&mut c, "polymarket");
    assert_eq!(armed(&c), 1);
    let arm = oid(&c.armed_ids().into_iter().next().expect("armed"));

    set_position(&mut c, "polymarket", 0.0); // closed another way: a take-profit, the strategy's own exit, a flatten
    c.fire_conditionals_at_price("polymarket", SYM, 94.0, 5);

    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "nothing was sent: it would have opened a position"
    );
    let (venue, symbol, trigger) = (Venue::Polymarket, SYM.into(), 94.0);
    let dropped = NoteCoreHeldStopArm::FireDroppedNoPosition { arm, venue, symbol, trigger };
    let either = [dropped.id().word(), NoteCoreHeldStopArmId::FireDroppedClosesCover.word()];
    assert_eq!(said_notes(&c, &either), [dropped.error_code()], "said by name: {:?}", c.hot.recent);
    assert_eq!(armed(&c), 0, "and the arm is spent");
}

/// A stop whose close was refused is armed again, and the re-armed stop is STILL the mount's: its next fire
/// is that strategy's order, not an unowned one.
#[test]
fn a_re_armed_stop_stays_the_mounts_own() {
    let mut c = core(Venue::Polymarket, 2.0, None, 95.0);
    run_strategy(&mut c, "polymarket");
    c.fire_conditionals_at_price("polymarket", SYM, 94.0, 1);
    let close = c.hot.engine.client.submissions[0].order_client_id;
    let mo = c.engine_mut(0).registry.get_mut(&close).expect("registered");
    mo.status = OrderStatus::Rejected; // the venue refused the close; the position is still open

    c.sweep_core_held_stops(30_000);

    assert_eq!(armed(&c), 1, "armed again: {:?}", c.hot.recent);
    let a = c.cold.emulated.cond_engine.values().next().expect("the new arm");
    assert_eq!((a.mount, a.reduce_only, a.rearms), (Some(0), true, 1), "{a:?}");
    assert!(a.id.is_none(), "the inherent verb mints no id, and the re-arm files none: {a:?}");
    c.fire_conditionals_at_price("polymarket", SYM, 94.0, 31);
    let again =
        c.hot.engine.client.submissions.last().expect("the re-armed stop fired").order_client_id;
    assert_ne!(again, close);
    assert_eq!(
        c.mount_of_name(&vike_order_sessions::test_support::name(again)),
        Some(0),
        "the second close is the mount's too"
    );
    let (id, _) = c
        .hot
        .orders
        .strategy_ids(c.hot.orders.id_of(&vike_order_sessions::test_support::name(again)));
    assert!(id.is_none(), "and filed under no id, as the first was: {id:?}");
}

/// What a strategy's `mass_cancel()` on ig lowers to (`drain_broker`): its own venue and symbol, no account.
fn mount_mass_cancel() -> OrderIntent {
    OrderIntent::MassCancel { venue: Some(Venue::Ig), symbol: Some(SYM.into()), account: None }
}

/// The venue ended the first fired close unfilled (`Canceled`) and the sweep judged it: how many arms rest after.
fn sweep_after_cancel(c: &mut Core) -> usize {
    let close = c.hot.engine.client.submissions[0].order_client_id;
    c.engine_mut(0).registry.get_mut(&close).expect("registered").status = OrderStatus::Canceled;
    c.sweep_core_held_stops(30_000);
    armed(c)
}

/// **A mount's own `mass_cancel` takes its fired stop out of the re-arm watch** (decisions 0199 and 0237: the follow-up
/// the operator's mass-cancel has, `a_mass_cancel_takes_a_fired_stop_out_of_the_re_arm_watch`). IG holds the mount's
/// stop of 2 at 95; it fires at 94 and the strategy empties its book: the close it cancelled is not sent again.
#[test]
fn a_mounts_own_mass_cancel_takes_its_fired_stop_out_of_the_re_arm_watch() {
    let mut c = core(Venue::Ig, 2.0, None, 95.0);
    run_strategy(&mut c, "ig");
    c.fire_conditionals_at_price("ig", SYM, 94.0, 1);
    assert_eq!(c.cold.fired_stops.len(), 1, "premise: the fired stop is watched");

    c.apply_strategy_intent(mount_mass_cancel(), 2, 0);

    assert!(c.cold.fired_stops.is_empty(), "forgotten with the mount's book");
    assert_eq!(sweep_after_cancel(&mut c), 0, "nothing came back behind its mass cancel");
}

/// …and ONLY the mount's: an operator's core-held stop that fired on the same pair stays watched through a strategy's
/// `mass_cancel` (which cancels every live order of its engine, the operator's close too), and the sweep arms it again,
/// still the operator's. ⚠ KILL PROOF of `forget_fired_stops`' owner filter: without it this goes red.
#[test]
fn a_mounts_mass_cancel_leaves_the_operators_fired_stop_watched() {
    let mut c = core(Venue::Ig, 2.0, None, 95.0);
    let stop = OrderRequest {
        venue: Venue::Ig,
        symbol: SYM.into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Stop,
        trigger_price: Some(95.0),
        reduce_only: true,
        ..Default::default()
    };
    c.apply_intent(OrderIntent::Submit(Box::new(stop)), 0);
    assert_eq!(armed(&c), 1, "premise: the core holds the operator's stop");
    c.fire_conditionals_at_price("ig", SYM, 94.0, 1);
    assert_eq!(c.cold.fired_stops.len(), 1, "premise: the operator's fired stop is watched");

    c.apply_strategy_intent(mount_mass_cancel(), 2, 0);

    assert_eq!(c.cold.fired_stops.len(), 1, "a strategy's mass cancel forgets no operator's stop");
    assert_eq!(sweep_after_cancel(&mut c), 1, "the operator's stop is armed again");
    let a = c.cold.emulated.cond_engine.values().next().expect("the re-arm");
    assert_eq!(a.mount, None, "still the operator's: {a:?}");
}

/// Rests ONE reduce-only SELL stop of 2 at 95 through `OrderBroker::place` on its first feed status, and cancels it BY
/// THE ID `place` returned on its second.
struct PlaceThenCancel {
    placed: Option<OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for PlaceThenCancel {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        match self.placed {
            None => {
                let stop = vike_model::OrderPlacement::Stop { trigger: 95.0 };
                let id =
                    vike_model::OrderBroker::place(broker, SymbolId::OWN, "", -1, 2.0, stop, true);
                self.placed = Some(id);
            }
            Some(id) => vike_model::OrderBroker::cancel(broker, id),
        }
    }
}

/// **A strategy's `cancel(id)` of its stop AFTER the fire withdraws the re-arm**: once it fired the id names its close
/// (decision 0313), the drain cancels that close by its key, and a mount's fired stop is named by its close's key too.
#[test]
fn a_mounts_cancel_of_its_fired_stops_id_withdraws_the_re_arm() {
    let mut c = core_running(Venue::Ig, 2.0, None, Box::new(PlaceThenCancel { placed: None }));
    run_strategy(&mut c, "ig");
    assert_eq!(armed(&c), 1, "premise: held by the core");
    c.fire_conditionals_at_price("ig", SYM, 94.0, 1);
    assert_eq!(c.cold.fired_stops.len(), 1, "premise: the fired stop is watched");

    run_strategy(&mut c, "ig"); // the strategy cancels its stop by its id

    let cancels = &c.hot.engine.client.cancels;
    assert!(!cancels.is_empty(), "the close itself is cancelled: {cancels:?}");
    assert!(c.cold.fired_stops.is_empty(), "and its re-arm is withdrawn");
    assert_eq!(sweep_after_cancel(&mut c), 0, "nothing came back behind the strategy's cancel");
}

/// **An UNMOUNT takes its mount's fired stop out of the re-arm watch**: it cancels every order the mount owns, the fired
/// stop's close among them (`unmount_strategy_runtime`'s `CancelBatch`), and a stop armed again behind it would send a
/// close for a slot no strategy runs.
#[test]
fn an_unmount_takes_its_mounts_fired_stop_out_of_the_re_arm_watch() {
    let mut c = core(Venue::Ig, 2.0, None, 95.0);
    run_strategy(&mut c, "ig");
    c.fire_conditionals_at_price("ig", SYM, 94.0, 1);
    assert_eq!(c.cold.fired_stops.len(), 1, "premise: the fired stop is watched");

    c.unmount_strategy_runtime("rs", vike_model::UnmountPosition::Keep);

    assert!(c.cold.fired_stops.is_empty(), "forgotten with its mount");
    assert_eq!(sweep_after_cancel(&mut c), 0, "no stop of an unmounted slot is armed");
}

/// The ids of what a strategy heard: `(order events, fills)`.
type HeardIds = Arc<Mutex<(Vec<Option<OrderStrategyId>>, Vec<Option<OrderStrategyId>>)>>;

/// Rests ONE reduce-only SELL stop of 2 at 95 on its first feed status: through `OrderBroker::place` under `label`,
/// or with none through the inherent `LiveBrokerState::submit_stop_reduce`; records the id each order event and each
/// fill it hears carries.
struct PlacedStop {
    label: Option<&'static str>,
    placed: bool,
    heard: HeardIds,
}

impl Strategy<LiveBroker<'_>> for PlacedStop {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        if !std::mem::replace(&mut self.placed, true) {
            match self.label {
                Some(label) => {
                    let stop = vike_model::OrderPlacement::Stop { trigger: 95.0 };
                    vike_model::OrderBroker::place(
                        broker,
                        SymbolId::OWN,
                        label,
                        -1,
                        2.0,
                        stop,
                        true,
                    );
                }
                None => broker.submit_stop_reduce(-1, 2.0, 95.0),
            }
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.heard.lock().unwrap().0.push(event.order_strategy_id);
    }
    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().1.push(fill.order_strategy_id);
    }
}

/// **The close a held stop fires is the stop's order** (decision 0313): a stop placed through `OrderBroker::place`
/// (any label, the empty one too) is filed under the id `place` returned, and the close its fire mints later is
/// filed under that id (`OrderEmulationArmRoute::id`), so the close's events and its fill reach the strategy as the
/// stop's. The inherent verb's stop has no id: its close's events reach no strategy, its fill does, carrying none.
#[test]
fn the_close_a_held_stop_fires_is_heard_under_the_stops_id() {
    let first = OrderStrategyId::new(1).expect("an id is above zero");
    for (label, id) in [(Some(""), Some(first)), (Some("s"), Some(first)), (None, None)] {
        let heard = HeardIds::default();
        let strategy = PlacedStop { label, placed: false, heard: Arc::clone(&heard) };
        let mut c = core_running(Venue::Polymarket, 2.0, None, Box::new(strategy));
        c.hot.engine.collect_applied_fills = true;
        run_strategy(&mut c, "polymarket");
        assert_eq!(armed(&c), 1, "{label:?}: held by the core");
        c.fire_conditionals_at_price("polymarket", SYM, 94.0, 5);
        let close = c.hot.engine.client.submissions.last().expect("fired").order_client_id;
        let accepted = vike_model::events::OrderAccepted {
            order_client_id: close,
            venue_order_id: Some(String::from("v-close").into()),
            timestamp: 6,
        };
        c.hot.bus.publish(Event::OrderAccepted(accepted), &mut c.hot.engine);
        let fill = vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::prefixed("t-", "close"),
            order_client_id: close,
            venue: Venue::Polymarket,
            symbol: SYM.into(),
            side: -1,
            last_qty: 2.0,
            last_price: 94.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: 7,
            mark_price: None,
            position_side: PositionSide::Both,
        };
        c.hot.bus.publish(Event::Fill(fill), &mut c.hot.engine);
        c.dispatch_applied_fills();
        let heard = heard.lock().unwrap();
        let (events, fills) = &*heard;
        assert_eq!(
            fills,
            &[id],
            "{label:?}: the close's fill reaches the strategy under the stop's id"
        );
        if id.is_some() {
            assert!(!events.is_empty(), "{label:?}: the close's events are heard");
            assert!(events.iter().all(|e| *e == id), "{label:?}: under the stop's id: {events:?}");
        } else {
            assert!(
                events.is_empty(),
                "{label:?}: an order with no id is heard by no event: {events:?}"
            );
        }
    }
}

/// A PAPER engine is not judged by the row's reduce-only axis (decision 0201): the simulator gets the stop,
/// the core holds nothing, and the ring says once that the live adapter would refuse it.
#[test]
fn a_paper_engines_strategy_stop_reaches_the_simulator_and_says_so() {
    let mut c = core(Venue::Ig, 2.0, Some(AccountTier::Paper), 95.0);

    run_strategy(&mut c, "ig");

    assert_eq!(armed(&c), 0, "the simulator holds it, not the core");
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!((sent[0].order_type.clone(), sent[0].reduce_only), (OrderType::Stop, true));
    let ig = vike_model::Venue::Ig;
    let live = vike_venues::PreflightDeny::ReduceOnly { kind: "stop".into(), venue: ig };
    let confessed = NoteCoreOrder::PaperLiveWouldRefuse { venue: ig, kind: "stop".into(), live };
    let said = crate::runtime::test_support::said(&c);
    assert_eq!(
        said.iter().filter(|n| **n == confessed.error_code()).count(),
        1,
        "the live ig adapter would refuse this (stop): {:?}",
        c.hot.recent
    );

    // A demo engine of the same venue is judged by the whole row: the core holds it.
    let mut demo = core(Venue::Ig, 2.0, Some(AccountTier::Demo), 95.0);
    run_strategy(&mut demo, "ig");
    assert_eq!((armed(&demo), demo.hot.engine.client.submissions.len()), (1, 0));
}

/// A stop with no usable trigger (0.0) is not armed and is not silent. It is DENIED by the drain before anything
/// is minted: a trigger at or below zero is broken order terms on every row, not a kind the venue lacks, so
/// `drain_broker` refuses it by `vike_model::order_terms_refusal` (the rule the node's door applies to an
/// operator's order) instead of letting it fall through to the mint and the capability refusal as it used to.
/// Nothing is registered, sent or armed, no order client id is used, and the core records a `Denied` in the rule's
/// words, the mount's; the stop is an inherent verb's and has no id, so the mount hears no order event of it
/// (decision 0313).
#[test]
fn a_stop_with_no_usable_trigger_is_refused_in_words_on_the_mounts_order() {
    let mut c = core(Venue::Polymarket, 2.0, None, 0.0);
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not: the lifecycle buffer.
    c.hot.engine.collect_applied_fills = true;
    let sequence_before = c.hot.order_client_id_gen.state().1;

    run_strategy(&mut c, "polymarket");

    assert_eq!(armed(&c), 0, "nothing was armed");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing was sent");
    assert!(c.hot.engine.registry.is_empty(), "nothing was registered");
    assert_eq!(c.hot.order_client_id_gen.state().1, sequence_before, "no order client id was used");
    let words =
        vike_model::order_terms_refusal(&OrderType::Stop, None, Some(0.0), None, None, None, None)
            .expect("the rule refuses a trigger of zero")
            .to_string();
    assert!(
        c.hot.engine.order_events.is_empty(),
        "no lifecycle event: {:?}",
        c.hot.engine.order_events
    );
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let [denied] = listed else { panic!("one refusal: {listed:?}") };
    assert_eq!(
        vike_execution::testing::said(
            denied.event.error.map(vike_errors::NestedError::written).as_ref(),
            ""
        ),
        words
    );
    assert_eq!(denied.event.denial, Some(vike_model::RefusalOrderDenial::BrokenTerms));
    assert_eq!(
        c.mount_of_name(&vike_order_sessions::test_support::name(denied.event.order_client_id)),
        Some(0),
        "and it is the mount's"
    );
}
