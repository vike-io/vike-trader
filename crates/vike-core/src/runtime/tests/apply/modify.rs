//! The unified modify of a resting order (`crate::runtime::apply::modify`, decision 0244), against a fake venue
//! (`RecordingClient` plus the events a test feeds): native where the venue modifies in place, and
//! cancel-then-new where it cannot, in its two orderings (a reduce-only stop NEW-FIRST, a limit
//! CANCEL-FIRST), with the five outcomes each needs — replace ok, the new order refused, the cancel late,
//! the venue silent, a fill in the overlap.

use super::*;
use crate::runtime::apply::modify::OrderStageModify;
use crate::runtime::cold::modify::RESUME_GIVE_UP_MS;
use crate::runtime::refusals::RefusalCoreOrder;
use crate::runtime::unheld_cancel_tests::{pass_on, refusals_of};
use vike_execution::execution_engine::{RefusalExecutionOrder, RefusalExecutionOrderId as RId};
use vike_execution::modify::{CANCEL_GIVE_UP_MS, CANCEL_WAIT_MS, PLACE_WAIT_MS};
use vike_model::OrderStatus;
use vike_model::Venue;
use vike_model::events::{CancelCause, OrderCanceled, OrderRejected, OrderSubmitted};
use vike_order_sessions::OrderSessions;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// A core of one `RecordingClient` engine on `venue`/`symbol`, the default config.
fn core_on(venue: Venue, symbol: &str) -> Core {
    core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig::default(),
    )
}

/// A core on a venue whose perpetual STOP cannot be modified in place (binance's Algo Service).
fn binance_core() -> Core {
    core_on(Venue::Binance, "BTCUSDT.P")
}

/// A core on a venue with no modify at all (a polymarket order is only ever cancelled and placed again).
fn polymarket_core() -> Core {
    core_on(Venue::Polymarket, "TOKEN")
}

pub(super) fn stop(venue: &str, symbol: &str, reduce_only: bool) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(90_000.0),
        reduce_only,
        ..Default::default()
    })
}

fn limit(venue: &str, symbol: &str, price: f64) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        ..Default::default()
    })
}

/// Place `req` and walk it to ACCEPTED, as a venue does: the order client id.
pub(super) fn place(c: &mut Core, req: Box<OrderRequest>) -> OrderClientId {
    let order_client_id = c.apply_intent(OrderIntent::Submit(req), 0).remove(0);
    accept(c, &order_client_id);
    order_client_id
}

fn modify(
    c: &mut Core,
    order_client_id: &OrderClientId,
    new_qty: Option<f64>,
    new_price: Option<f64>,
) {
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(order_client_id.as_str()),
            new_qty,
            new_price,
            new_trigger_price: None,
        },
        10,
    );
}

fn status(c: &Core, order_client_id: &OrderClientId) -> Option<OrderStatus> {
    c.hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .map(|mo| mo.status)
}

pub(super) fn canceled(c: &mut Core, order_client_id: &OrderClientId) {
    canceled_stating(c, order_client_id, None);
}

/// The venue's `Canceled` of `order_client_id`, its answer stating the order's final filled quantity `filled_qty`
/// (binance's `executedQty`, `None` where a venue states none).
fn canceled_stating(c: &mut Core, order_client_id: &OrderClientId, filled_qty: Option<f64>) {
    c.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty,
    })));
}

/// The venue's refusal of `order_client_id`, typed (`RefusalOrder::VenueRefused`): an event carries no words.
fn rejected(c: &mut Core, order_client_id: &OrderClientId) {
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        timestamp: 0,
        error: vike_model::RefusalOrder::VenueRefused
            .checked_error()
            .map(vike_errors::NestedError::new),
    })));
}

/// The error `order_client_id`'s row keeps for its refusal.
fn refusal_of(c: &Core, order_client_id: &OrderClientId) -> Option<vike_errors::ErrorCode> {
    c.hot
        .engine
        .rejection(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .map(vike_errors::KeptError::code)
}

/// What the core says of its modifies under any of the catalog ids `words`, by id and params: its own notes
/// (`CoreThread::say_note`: begun, a cancel not confirmed yet, replaced) and the errors its `OrderModifyRejected`
/// twins carry (a refused or ended modify), the delivered events drained into the ring first, as `handle` does.
fn told(c: &mut Core, words: &[&str]) -> Vec<vike_errors::ErrorCode> {
    c.drain_delivered();
    let ids: Vec<vike_errors::ErrorId> =
        words.iter().map(|w| crate::runtime::test_support::word_id(w)).collect();
    let mut codes = said_notes(c, words);
    codes.extend(
        twin_errors(c, vike_model::events::EventKind::OrderModifyRejected)
            .into_iter()
            .flatten()
            .filter(|code| ids.contains(&code.id)),
    );
    codes
}

/// The words of `ids` ([`told`] takes them).
fn ended(ids: &[RId]) -> Vec<&'static str> {
    ids.iter().map(|id| id.word()).collect()
}

/// A refused replacement, the old order standing.
const STANDS: [RId; 3] = [
    RId::ModifyReplacementRefused,
    RId::ModifyReplacementRefusedBare,
    RId::ModifyReplacementRefusedUnstated,
];

/// A refused replacement after the old order was cancelled: the order is GONE.
const GONE: [RId; 3] = [
    RId::ModifyReplacementRefusedGone,
    RId::ModifyReplacementRefusedBareGone,
    RId::ModifyReplacementRefusedUnstatedGone,
];

/// The old order FILLED during the modify.
const FILLED: [RId; 2] = [RId::ModifyOldFilled, RId::ModifyOldFilledReplacementCancelled];

/// The old order "was cancelled by someone else" during the modify.
const GONE_BY_OTHERS: [RId; 2] = [RId::ModifyOldGone, RId::ModifyOldGoneReplacementCancelled];

/// Every refused replacement, standing or gone.
fn refused_replacement() -> Vec<&'static str> {
    ended(&STANDS).into_iter().chain(ended(&GONE)).collect()
}

/// The note a modify's replacement in force says: `root` replaced by `new`, `old` the order it moved from.
fn replaced(
    root: &OrderClientId,
    old: &OrderClientId,
    new: &OrderClientId,
) -> vike_errors::ErrorCode {
    NoteCoreOrder::ModifyReplaced { root: root.clone(), old: old.clone(), new: new.clone() }
        .error_code()
}

/// The order client id the replacement was placed under: the newest submission that is not `old`.
fn replacement(c: &Core, old: &OrderClientId) -> OrderClientId {
    let old = vike_order_sessions::test_support::key(old.as_str());
    let replacement =
        c.hot.engine.client.submissions.iter().rev().find(|r| r.order_client_id != old);
    vike_order_sessions::test_support::name(
        replacement.expect("a replacement was placed").order_client_id,
    )
}

// ---- the trigger modify -------------------------------------------------------------------------

/// A reduce-only SELL stop-limit of 1 on `venue`'s `symbol`: trigger 90 000, limit 89 500.
fn stop_limit(venue: &str, symbol: &str) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_type: vike_model::OrderType::StopLimit,
        price: Some(89_500.0),
        ..*stop(venue, symbol, true)
    })
}

/// A trigger modify rides the table's TRIGGER answer (`Engine::trigger_modify_mode_of`): in place
/// where it says native (a client that declares its own convention, the paper exchange: the client's
/// `modify_trigger`, no plain `modify`); refused in words, nothing sent, where the adapter modifies the kind
/// in place but its trigger move is unproven (deribit's row); and where the venue cannot modify the kind
/// (binance's Algo Service) a NEW reduce-only stop-limit at the new trigger, placed first, keeping the limit.
#[test]
fn a_trigger_modify_is_sent_in_place_or_placed_again_at_the_new_trigger() {
    let move_trigger = |c: &mut Core, order_client_id: &OrderClientId| {
        c.apply_intent(
            OrderIntent::Modify {
                order_client_id: key(order_client_id.as_str()),
                new_qty: None,
                new_price: None,
                new_trigger_price: Some(91_000.0),
            },
            10,
        );
    };
    let paper = RecordingClient::<OrderSessions> {
        declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut c = core_of(engine_on(Venue::Deribit, "X", paper), vec![], CoreConfig::default());
    let s1 = place(&mut c, stop_limit("deribit", "X"));
    move_trigger(&mut c, &s1);
    assert_eq!(c.hot.engine.client.trigger_modifies, vec![(s1.to_string(), None, None, 91_000.0)]);
    assert!(c.hot.engine.client.modifies.is_empty() && c.cold.modifies.is_empty());

    let mut c = core_on(Venue::Deribit, "X");
    let s1 = place(&mut c, stop_limit("deribit", "X"));
    move_trigger(&mut c, &s1);
    assert!(
        c.hot.engine.client.trigger_modifies.is_empty() && c.hot.engine.client.modifies.is_empty()
    );
    assert!(
        c.cold.modifies.is_empty() && c.hot.engine.client.submissions.len() == 1,
        "nothing was sent"
    );
    let unsupported = RefusalExecutionOrder::TriggerModifyUnsupported { venue: Venue::Deribit };
    assert_eq!(
        told(&mut c, &[RId::TriggerModifyUnsupported.word()]),
        [unsupported.error_code()],
        "refused in words"
    );

    let mut c = binance_core();
    let s1 = place(&mut c, stop_limit("binance", "BTCUSDT.P"));
    move_trigger(&mut c, &s1);
    let new = replacement(&c, &s1);
    let placed = c.hot.engine.client.submissions.last().expect("placed");
    assert_eq!(placed.order_client_id, vike_order_sessions::test_support::key(new.as_str()));
    assert_eq!(
        (placed.order_type.clone(), placed.price, placed.trigger_price, placed.reduce_only),
        (vike_model::OrderType::StopLimit, Some(89_500.0), Some(91_000.0), true)
    );
    assert!(c.hot.engine.client.cancels.is_empty(), "a reduce-only stop-limit is placed new-first");
    assert!(c.hot.engine.client.trigger_modifies.is_empty(), "nothing is modified in place");
}

// ---- native ------------------------------------------------------------------------------------

/// A venue that modifies in place gets today's path, byte for byte: the client's `modify`, no second
/// order, no cancel-then-new in flight.
#[test]
fn a_native_modify_is_sent_as_a_modify_and_starts_no_cancel_then_new() {
    let mut c = binance_core();
    let l1 = place(&mut c, limit("binance", "BTCUSDT.P", 50_000.0));
    modify(&mut c, &l1, None, Some(50_100.0));
    assert_eq!(c.hot.engine.client.modifies.len(), 1, "the limit modifies in place on binance");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "no replacement");
    assert!(c.hot.engine.client.cancels.is_empty());
    assert!(c.cold.modifies.is_empty());
}

/// The paper exchange declares its own convention, so it is judged by it: native for every kind,
/// whatever the venue string it is mounted under says.
#[test]
fn a_paper_client_is_native_for_every_kind_whatever_its_venue_string() {
    let client = RecordingClient::<OrderSessions> {
        declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
        ..Default::default()
    };
    let mut c =
        core_of(engine_on(Venue::Polymarket, "TOKEN", client), vec![], CoreConfig::default());
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    assert_eq!(
        c.hot.engine.client.modifies.len(),
        1,
        "native, although polymarket itself cannot modify"
    );
    assert!(c.cold.modifies.is_empty() && c.hot.engine.client.cancels.is_empty());
}

// ---- new-first: a reduce-only stop on a venue that cannot move it ----------------------------------

/// REPLACE-OK. The new stop is placed FIRST; the old one is cancelled only once the new one is
/// answered, and is gone before the modify ends. At no point is the position without a stop.
#[test]
fn a_reduce_only_stop_is_placed_first_and_the_old_one_cancelled_after() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));

    // the new stop is out with the new trigger; the old one is untouched
    assert_eq!(c.hot.engine.client.submissions.len(), 2);
    let new = &c.hot.engine.client.submissions[1];
    assert_eq!(new.trigger_price, Some(91_000.0), "the modify's price is the TRIGGER of a stop");
    assert!(new.reduce_only && new.order_type == vike_model::OrderType::Stop);
    assert_ne!(
        new.order_client_id,
        vike_order_sessions::test_support::key(s1.as_str()),
        "a fresh order client id, minted by the node"
    );
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "the old stop stands until the new one is answered"
    );
    assert!(c.hot.engine.client.modifies.is_empty(), "no native modify was attempted");
    assert_eq!(c.cold.modifies.len(), 1);
    let n = new.order_client_id;

    // not answered yet: still nothing cancelled
    c.drive_modifies(11);
    assert!(c.hot.engine.client.cancels.is_empty());

    // answered: now the old one is cancelled
    accept(&mut c, &vike_order_sessions::test_support::name(n));
    c.drive_modifies(12);
    assert_eq!(c.hot.engine.client.cancels, vec![s1.clone()]);
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted), "still resting until the venue says");

    // the venue confirms: the modify ends, both orders carry the lineage
    canceled(&mut c, &s1);
    c.drive_modifies(13);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(status(&c, &s1), Some(OrderStatus::Canceled));
    assert_eq!(
        status(&c, &vike_order_sessions::test_support::name(n)),
        Some(OrderStatus::Accepted)
    );
    assert_eq!(
        c.hot.engine.registry[&n].replaces.as_ref(),
        Some(&vike_order_sessions::test_support::key(s1.as_str()))
    );
    assert_eq!(
        c.hot.engine.registry[&vike_order_sessions::test_support::key(s1.as_str())]
            .replaces
            .as_ref(),
        Some(&vike_order_sessions::test_support::key(s1.as_str()))
    );
    assert_eq!(c.hot.engine.registry[&n].request.trigger_price, Some(91_000.0));
    let n = vike_order_sessions::test_support::name(n);
    let notes = told(&mut c, &[NoteCoreOrderId::ModifyReplaced.word()]);
    assert!(notes.contains(&replaced(&s1, &s1, &n)), "{:?}", c.hot.recent);
}

/// **On a SPOT (cash) symbol the new-first replacement is not a second sell.** Over a long of 2, a resting
/// reduce-only stop sell of 2 on binance (whose stop is cancel-then-new) moved to a new trigger: the replacement is
/// placed while the old stop is still live, and the engine's spot rule leaves the order it replaces out of the sells
/// already out (`Engine::replacing`), so it is NOT refused; the old stop is cancelled once the new one is
/// answered. A plain sell of 2 beside the resting stop is still refused in the rule's words.
#[test]
fn on_a_spot_symbol_a_reduce_only_stops_replacement_is_placed_and_a_second_sell_is_refused() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    c.hot.engine.account.admit_margin_mode("BTCUSDT", Some(vike_model::MarginMode::Cash));
    c.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
    c.hot.engine.collect_applied_fills = true;
    let s1 =
        place(&mut c, Box::new(OrderRequest { qty: 2.0, ..*stop("binance", "BTCUSDT", true) }));
    modify(&mut c, &s1, None, Some(91_000.0));

    assert_eq!(
        c.hot.engine.client.submissions.len(),
        2,
        "the replacement was placed: {:?}",
        c.hot.recent
    );
    let n = replacement(&c, &s1);
    assert!(c.hot.engine.client.cancels.is_empty(), "new-first: the old stop still stands");
    assert!(c.hot.engine.replacing.is_none(), "the link is cleared after the submit");
    accept(&mut c, &n);
    c.drive_modifies(12);
    assert_eq!(c.hot.engine.client.cancels, vec![s1.clone()], "the old stop is cancelled after");
    canceled(&mut c, &s1);
    c.drive_modifies(13);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(status(&c, &n), Some(OrderStatus::Accepted));

    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 2.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        20,
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "the second sell never reached the venue");
    let denied: Vec<vike_errors::ErrorCode> = c
        .hot
        .engine
        .order_events
        .iter()
        .filter_map(|e| match &e.event.kind {
            vike_model::OrderEventKind::Denied { error, .. } => Some(error.written()),
            _ => None,
        })
        .collect();
    let oversell = vike_risk::RefusalExecutionRisk::CashOversell { free: 0.0, qty: 2.0 };
    assert_eq!(denied, [oversell.code()], "{oversell}");
}

/// The operator's FIRST order client id keeps naming the logical order: a cancel that names it reaches the live
/// replacement, and a second modify that names it modifies the replacement.
#[test]
fn the_first_order_client_id_still_names_the_order_after_it_was_replaced() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);
    accept(&mut c, &n);
    c.drive_modifies(11);
    canceled(&mut c, &s1);
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty());

    // a second modify naming the FIRST order client id modifies the live one (a second replacement)
    modify(&mut c, &s1, None, Some(92_000.0));
    assert_eq!(c.hot.engine.client.submissions.len(), 3);
    let n2 = replacement(&c, &n);
    assert_eq!(c.hot.engine.client.submissions[2].trigger_price, Some(92_000.0));
    accept(&mut c, &n2);
    c.drive_modifies(13);
    assert_eq!(
        c.hot.engine.client.cancels.last(),
        Some(&n.to_string()),
        "the old member was the live one, `{n}`"
    );
    canceled(&mut c, &n);
    c.drive_modifies(14);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(
        c.hot.engine.registry[&vike_order_sessions::test_support::key(n2.as_str())]
            .replaces
            .as_ref(),
        Some(&vike_order_sessions::test_support::key(s1.as_str())),
        "the chain's root is kept"
    );

    // and a cancel naming the first order client id cancels the live member of the chain
    c.apply_intent(OrderIntent::Cancel(key(s1.as_str())), 20);
    assert_eq!(c.hot.engine.client.cancels.last(), Some(&n2.to_string()));
}

/// Move the stop `id` on engine `at` to `trigger` at `now` and walk the cancel-then-new to its end as the venue answers
/// it: the replacement's id.
pub(super) fn moved(
    c: &mut Core,
    at: usize,
    id: &OrderClientId,
    trigger: f64,
    now: i64,
) -> OrderClientId {
    let order_client_id = key(id.as_str());
    let intent = OrderIntent::Modify {
        order_client_id,
        new_qty: None,
        new_price: Some(trigger),
        new_trigger_price: None,
    };
    c.apply_intent(intent, now);
    let sent = c.engine(at).client.submissions.iter().rev();
    let n = sent.map(|r| r.order_client_id).find(|&k| k != order_client_id);
    let n = vike_order_sessions::test_support::name(n.expect("a replacement was placed"));
    accept(c, &n);
    c.drive_modifies(now + 1);
    canceled(c, id);
    c.drive_modifies(now + 2);
    assert!(c.cold.modifies.is_empty(), "the move of {id} ended");
    n
}

/// A stop on binance's BTCUSDT.P moved twice with no fill, the second time two minutes on, on `live`'s engine `at`:
/// the `Snapshot` keeps the chain's root and its live member and leaves the middle member out
/// (`Engine::journal_snapshot`). The three ids, the root first, and that `Snapshot`.
fn moved_twice(live: &mut Core, at: usize) -> ([OrderClientId; 3], vike_execution::EngineSnapshot) {
    let s1 = place(live, stop("binance", "BTCUSDT.P", true));
    let n = moved(live, at, &s1, 91_000.0, 10);
    let n2 = moved(live, at, &n, 92_000.0, 10 + 2 * vike_execution::ENDED_ORDER_KEEP_MS);
    let snap = live.engine(at).journal_snapshot();
    let kept = |id: &OrderClientId| snap.registry.iter().any(|(c, _)| c == id);
    assert_eq!(
        (kept(&s1), kept(&n), kept(&n2)),
        (true, false, true),
        "PREMISE: the middle member is left out"
    );
    ([s1, n, n2], snap)
}

/// A binance BTCUSDT.P engine under a 12-character broker code: its id shape leaves no room for a generation
/// (`max_gen` 0), so each replacement is a FRESH MINT, whose key names no root.
fn capped_engine() -> vike_execution::Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default());
    e.broker_code_len = 12;
    e
}

/// An operator's cancel of `id`, through the command door (`dispatch`), where an unheld cancel is said.
fn operator_cancel(c: &mut Core, id: &OrderClientId) {
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Cancel(key(id.as_str())))));
}

/// The venue's report of `id`, a resting reduce-only sell stop of 1 on binance's BTCUSDT.P.
fn resting(id: &OrderClientId) -> vike_model::OrderStatusReport {
    vike_model::OrderStatusReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        venue_order_id: "v-1".into(),
        order_client_id: Some(key(id.as_str())),
        side: -1,
        order_type: vike_model::OrderType::Stop,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 1_000,
        price: None,
        trigger_price: Some(92_000.0),
        trail: None,
        trail_percent: None,
    }
}

/// A core over `engines` in order, the primary first, every other beside it on its own unlabelled account (a
/// multi-venue node's shape).
fn core_over(engines: Vec<vike_execution::Engine<RecordingClient<OrderSessions>>>) -> Core {
    let mut engines = engines.into_iter();
    let primary = engines.next().expect("a primary engine");
    core_of(primary, engines.map(|e| (1_000.0, e)).collect(), CoreConfig::default())
}

/// The engines of a node whose chain rests on `chain()`'s engine: alone (`at` 0), or beside an ibkr primary (`at` 1).
fn engines_at(
    at: usize,
    chain: impl Fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
) -> Vec<vike_execution::Engine<RecordingClient<OrderSessions>>> {
    let mut engines = vec![chain()];
    if at == 1 {
        engines
            .insert(0, engine_on(Venue::Ibkr, "AAPL", RecordingClient::<OrderSessions>::default()));
    }
    engines
}

/// `live` BOOTED: each engine a fresh one of [`engines_at`]'s restored from `live`'s `Snapshot` of it
/// (`Engine::restore_runtime_state`: no registry, the rows kept).
fn booted_at(
    live: &Core,
    at: usize,
    chain: impl Fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
) -> Core {
    booted(live, engines_at(at, chain))
}

/// `live` BOOTED onto `engines`, fresh ones of `live`'s in order, each restored from `live`'s `Snapshot` of it.
fn booted(
    live: &Core,
    mut engines: Vec<vike_execution::Engine<RecordingClient<OrderSessions>>>,
) -> Core {
    for (i, e) in engines.iter_mut().enumerate() {
        e.restore_runtime_state(&live.engine(i).journal_snapshot());
    }
    core_over(engines)
}

/// The ownership file's entry of `id`, remembered from before the restart and not judged yet.
pub(super) fn remember(c: &mut Core, id: &OrderClientId) {
    let entry = vike_execution::order_owners::OrderOwnerEntry {
        order_client_id: id.clone(),
        ..Default::default()
    };
    let key = vike_order_sessions::test_support::key(id.as_str());
    c.cold
        .restored_orders
        .with(&mut c.rare, |o| o.insert(key, (entry, OrderStageRestore::Restored)));
}

/// An operator's modify of `id` moving its trigger, through the command door, where an unheld modify is said.
fn operator_modify(c: &mut Core, id: &OrderClientId) {
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Modify {
        order_client_id: key(id.as_str()),
        new_qty: None,
        new_price: Some(93_000.0),
        new_trigger_price: None,
    })));
}

/// The errors the ring's `OrderModifyRejected` lines for `id` carry (`CoreThread::report_unheld_modify`'s, noted).
fn modify_refusals_of(c: &Core, id: &OrderClientId) -> Vec<Option<vike_errors::ErrorCode>> {
    let id = key(id.as_str());
    (c.cold.recent_notes.iter())
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Order {
                kind: vike_model::events::EventKind::OrderModifyRejected,
                order_client_id,
                error,
            } if *order_client_id == id => Some(error.as_deref().map(vike_errors::KeptError::code)),
            _ => None,
        })
        .collect()
}

/// Everything engine `at` of `c` sent its venue: submissions, cancels and modifies.
fn sent(c: &Core, at: usize) -> usize {
    let client = &c.engine(at).client;
    client.submissions.len()
        + client.cancels.len()
        + client.modifies.len()
        + client.trigger_modifies.len()
}

/// [`resting`] of `id`, under a venue order id of its own (a second order resting beside the first).
fn resting_also(id: &OrderClientId) -> vike_model::OrderStatusReport {
    vike_model::OrderStatusReport { venue_order_id: "v-0".into(), ..resting(id) }
}

/// **Past its shape's cap a chain still reaches its live order across a restart** (journal format 49,
/// `vike_execution::OrderChainMembers`). Each replacement is a fresh mint, and the `Snapshot` that leaves the middle
/// member out carries a row of each. A core REBUILT from it (a refold) cancels the live order for a cancel of the
/// middle member, as the live core does. A core BOOTED from it (`Engine::restore_runtime_state`: no registry) sends
/// nothing and says why, naming the live order the ownership file remembers; once the venue's pass has adopted that
/// order (`Engine::reregister_orders`, no lineage) the same cancel reaches it.
#[test]
fn a_cancel_naming_a_left_out_fresh_mint_reaches_the_live_order_across_a_restart() {
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    assert_eq!(live.hot.order_client_id_plans[0].shape().max_gen, 0, "PREMISE: no generation fits");
    let ([s1, n, n2], snap) = moved_twice(&mut live, 0);
    for id in [&n, &n2] {
        assert_eq!(
            key(id.as_str()).first_generation(),
            key(id.as_str()),
            "PREMISE: {id} is a fresh mint"
        );
    }
    let mut rows = [(n.clone(), s1.clone()), (n2.clone(), s1.clone())];
    rows.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    let rows: Vec<_> = rows.iter().map(|(m, r)| (key(m.as_str()), key(r.as_str()))).collect();
    assert_eq!(snap.chain_members, rows, "the Snapshot names each fresh mint's root");

    let engine = vike_execution::Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    );
    let mut refold = core_of(engine.expect("the snapshot restores"), vec![], CoreConfig::default());
    for (core, c) in [("live", &mut live), ("refold", &mut refold)] {
        c.apply_intent(OrderIntent::Cancel(key(n.as_str())), 300_000);
        assert_eq!(
            c.hot.engine.client.cancels.last(),
            Some(&n2.to_string()),
            "{core}: the live order is cancelled"
        );
    }

    let mut e = capped_engine();
    e.restore_runtime_state(&snap);
    let mut booted = core_of(e, vec![], CoreConfig::default());
    remember(&mut booted, &n2);
    operator_cancel(&mut booted, &n);
    let yet = RefusalCoreOrder::CancelChainNotHeldYet { order: n.clone(), head: n2.clone() };
    assert_eq!(
        refusals_of(&booted, n.as_str()),
        [Some(yet.error_code())],
        "booted: said, naming the live order"
    );
    assert!(booted.hot.engine.client.cancels.is_empty(), "booted: nothing sent");
    assert_eq!(booted.hot.engine.reregister_orders(&[resting(&n2)]), 1, "PREMISE: adopted");
    operator_cancel(&mut booted, &n);
    assert_eq!(
        booted.hot.engine.client.cancels.last(),
        Some(&n2.to_string()),
        "adopted: the live order is cancelled"
    );
}

/// **A booted chain no restore owes is forgotten at its venue's pass** (`CoreThread::forget_unowed_chains`), so it
/// rides no later `Snapshot`; one whose live order the ownership file still remembers is kept for the pass that adopts
/// it.
#[test]
fn a_booted_chain_no_restore_owes_is_forgotten_at_its_pass() {
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    let ([_, _, n2], snap) = moved_twice(&mut live, 0);
    for owed in [false, true] {
        let mut e = capped_engine();
        e.restore_runtime_state(&snap);
        let mut c = core_of(e, vec![], CoreConfig::default());
        assert!(!c.hot.engine.chains().is_empty(), "PREMISE: the boot holds the rows");
        if owed {
            remember(&mut c, &n2);
        }
        c.reconcile_reports(pass_on(Venue::Binance, vec![]));
        let rows = c.hot.engine.journal_snapshot().chain_members;
        assert_eq!(rows.is_empty(), !owed, "owed {owed}: {rows:?}");
    }
}

/// **A cancel naming a member of a chain that has no live order is refused, typed, never dropped in silence**
/// (`CoreThread::order_location`): the chain's order ended (a fresh mint the venue cancelled), so a cancel of either
/// member, the newest one too, says the chain ended, names its last order and sends nothing; and after a boot whose
/// venue's pass holds the live order as an `UnknownOrder` row, a cancel of a member the `Snapshot` left out names that
/// order and its row, while a cancel of that order itself is told its own row.
#[test]
fn a_cancel_of_a_chain_member_whose_chain_has_no_live_order_is_said() {
    let mut c = core_of(capped_engine(), vec![], CoreConfig::default());
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    let n = moved(&mut c, 0, &s1, 91_000.0, 10);
    canceled(&mut c, &n);
    let sent = c.hot.engine.client.cancels.len();
    for id in [&s1, &n] {
        operator_cancel(&mut c, id);
        let ended = RefusalCoreOrder::CancelChainEnded { order: id.clone(), last: n.clone() };
        assert_eq!(refusals_of(&c, id.as_str()), [Some(ended.error_code())], "{id}: said");
    }
    assert_eq!(c.hot.engine.client.cancels.len(), sent, "nothing sent");

    // a chain of generations, whose root a key names: booted, its live order is the pass's held row
    let mut live = binance_core();
    let ([_, n, n2], snap) = moved_twice(&mut live, 0);
    let mut e = engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default());
    e.restore_runtime_state(&snap);
    let mut booted = core_of(e, vec![], CoreConfig::default());
    for _ in 0..2 {
        // a divergence is held on its second pass
        booted.reconcile_reports(pass_on(Venue::Binance, vec![resting(&n2)]));
    }
    let rows: Vec<u64> = (booted.cold.reconcile_alerts.iter())
        .filter(|(_, h)| h.kind == ReconcileDivergenceKind::UnknownOrder)
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(rows.len(), 1, "PREMISE: the live order is held as ONE UnknownOrder row");
    operator_cancel(&mut booted, &n);
    let row = RefusalCoreOrder::CancelChainRow { order: n.clone(), head: n2.clone(), row: rows[0] };
    assert_eq!(
        refusals_of(&booted, n.as_str()),
        [Some(row.error_code())],
        "booted: said, naming the live order and its row"
    );
    operator_cancel(&mut booted, &n2);
    let detail = booted.cold.reconcile_alerts[&rows[0]].detail.clone();
    let own = RefusalCoreOrder::CancelNotHeldRow { row: rows[0], detail };
    assert_eq!(
        refusals_of(&booted, n2.as_str()),
        [Some(own.error_code())],
        "booted: the live order itself is told its own row"
    );
    assert!(booted.hot.engine.client.cancels.is_empty(), "booted: nothing sent");
}

/// **A cancel naming a member the journal `Snapshot` left out reaches the live order, as it does live**
/// (`CoreThread::modify_head`). A stop is moved twice with no fill, the second time two minutes on, so the `Snapshot`
/// keeps the chain's root and its live member and leaves the middle member out (`Engine::journal_snapshot`). A core
/// rebuilt from that `Snapshot`, as a refold of the journal's tail is, cancels the live member for an operator's
/// cancel of the middle one, as the live core does: its key's first generation is the chain's root (decision 0270).
/// Asked on a core of one engine and on one whose chain sits on its second, unlabelled engine (a multi-venue node's
/// shape): the member no registry holds is routed by its chain's root, which one does (`engine_of_chain_member`).
#[test]
fn a_cancel_naming_a_member_the_snapshot_left_out_reaches_the_live_order_as_live() {
    // `at`: the chain's engine, binance's BTCUSDT.P alone (0) or beside an ibkr primary (1)
    for at in [0, 1] {
        let mut live = core_over(engines_at(at, binance_engine));
        let s1 = place(&mut live, stop("binance", "BTCUSDT.P", true));
        assert!(live.engine(at).registry.holds(&key(s1.as_str())), "PREMISE: {s1} on engine {at}");
        let n = moved(&mut live, at, &s1, 91_000.0, 10);
        let later = 10 + 2 * vike_execution::ENDED_ORDER_KEEP_MS;
        let n2 = moved(&mut live, at, &n, 92_000.0, later);
        assert_eq!(
            key(n.as_str()).first_generation(),
            key(s1.as_str()),
            "PREMISE: a generation of {s1}"
        );
        let snap = live.engine(at).journal_snapshot();
        let kept = |id: &OrderClientId| snap.registry.iter().any(|(c, _)| c == id);
        assert_eq!(
            (kept(&s1), kept(&n), kept(&n2)),
            (true, false, true),
            "PREMISE on engine {at}: the middle member is left out"
        );
        let restored = (0..=at).map(|i| {
            let snap = live.engine(i).journal_snapshot();
            let engine = vike_execution::Engine::from_snapshot(
                &snap,
                RecordingClient::<OrderSessions>::default(),
                &vike_order_sessions::test_support::table(),
            );
            engine.expect("the snapshot restores")
        });
        let mut refold = core_over(restored.collect());
        let mut after = Vec::new();
        for (core, c) in [("live", &mut live), ("refold", &mut refold)] {
            c.apply_intent(OrderIntent::Cancel(key(n.as_str())), 300_000);
            assert_eq!(
                c.engine(at).client.cancels.last(),
                Some(&n2.to_string()),
                "{core} on engine {at}: the live member is cancelled"
            );
            after.push(c.engine(at).registry.get(&key(n2.as_str())).map(|mo| mo.status));
        }
        assert_eq!(after[0], after[1], "engine {at}: the live member's status after the cancel");
    }
}

/// A stop on binance's BTCUSDT.P, the chain's engine `at` of [`engines_at`]'s node, moved twice with no fill, the
/// second time two minutes on: each replacement a generation (decision 0270). The node and the three ids, root first.
fn generation_chain(at: usize) -> (Core, [OrderClientId; 3]) {
    let mut live = core_over(engines_at(at, binance_engine));
    let s1 = place(&mut live, stop("binance", "BTCUSDT.P", true));
    let n = moved(&mut live, at, &s1, 91_000.0, 10);
    let n2 = moved(&mut live, at, &n, 92_000.0, 10 + 2 * vike_execution::ENDED_ORDER_KEEP_MS);
    assert_eq!(
        key(n2.as_str()).first_generation(),
        key(s1.as_str()),
        "PREMISE: a generation of {s1}"
    );
    (live, [s1, n, n2])
}

/// binance's BTCUSDT.P on a `RecordingClient`.
fn binance_engine() -> vike_execution::Engine<RecordingClient<OrderSessions>> {
    engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default())
}

/// **After a boot, a cancel naming the ROOT of a generation chain names the live order the ownership file remembers;
/// once the pass has adopted it, the cancel reaches it and no line says it was not sent** (`CoreThread::order_location`,
/// review round 10's I1): the root is the id the operator was given. On a core of one engine and on one whose chain
/// rests on its second, unlabelled engine (`engine_of_chain_root`'s live-member arm, asked before its no-chain answer).
#[test]
fn a_cancel_naming_a_booted_generation_chains_root_names_then_reaches_its_live_order() {
    for at in [0, 1] {
        let (live, [s1, _, n2]) = generation_chain(at);
        let mut booted = booted_at(&live, at, binance_engine);
        remember(&mut booted, &n2);
        operator_cancel(&mut booted, &s1);
        let yet = RefusalCoreOrder::CancelChainNotHeldYet { order: s1.clone(), head: n2.clone() };
        assert_eq!(
            refusals_of(&booted, s1.as_str()),
            [Some(yet.error_code())],
            "engine {at}: said, naming the live order"
        );
        assert_eq!(sent(&booted, at), 0, "engine {at}: nothing sent");
        assert_eq!(booted.engine_mut(at).reregister_orders(&[resting(&n2)]), 1, "PREMISE: adopted");
        let n2_key = vike_order_sessions::test_support::key(n2.as_str());
        booted.cold.restored_orders.with(&mut booted.rare, |o| o.shift_remove(n2_key));
        operator_cancel(&mut booted, &s1);
        assert_eq!(
            booted.engine(at).client.cancels.last(),
            Some(&n2.to_string()),
            "engine {at}: adopted, the live order is cancelled"
        );
        assert_eq!(
            refusals_of(&booted, s1.as_str()).len(),
            1,
            "engine {at}: no line says the cancel it sent was not sent"
        );
    }
}

/// **A booted generation chain's root is walked to the longest id-shape cap of the node's engines**
/// (`CoreThread::chain_keys_cap`, review round 12): no registry holds the root, so it is asked on engine 0, whose
/// shape (a 12-character broker code) has no generation, while the chain was minted on the `ALT` account's engine
/// under its own longer cap. A cancel of the root still names the live order the ownership file remembers.
#[test]
fn a_booted_root_is_walked_to_the_longest_cap_of_the_nodes_engines() {
    let engines = || {
        let mut alt = binance_engine();
        alt.route_key = vike_execution::testing::account_key("binance#ALT");
        vec![capped_engine(), alt]
    };
    let mut live = core_over(engines());
    let mut request = stop("binance", "BTCUSDT.P", true);
    request.account = Some(
        vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label"),
    );
    let s1 = place(&mut live, request);
    assert!(live.engine(1).registry.holds(&key(s1.as_str())), "PREMISE: placed on ALT");
    let n = moved(&mut live, 1, &s1, 91_000.0, 10);
    let n2 = moved(&mut live, 1, &n, 92_000.0, 10 + 2 * vike_execution::ENDED_ORDER_KEEP_MS);
    assert_eq!(key(n2.as_str()).first_generation(), key(s1.as_str()), "PREMISE: a generation");
    let mut booted = booted(&live, engines());
    remember(&mut booted, &n2);
    operator_cancel(&mut booted, &s1);
    let yet = RefusalCoreOrder::CancelChainNotHeldYet { order: s1.clone(), head: n2.clone() };
    assert_eq!(
        refusals_of(&booted, s1.as_str()),
        [Some(yet.error_code())],
        "the live order named, not an unknown id"
    );
}

/// **A restart in the middle of a modify leaves both orders resting, and each is named for what it is** (review
/// round 10's I3): the ownership file remembers the old order first and the new one after. A cancel of the root names
/// the chain's NEWEST order (the highest generation, not the first in the file); a cancel of either order itself is
/// told the true refusal it always was, never that it "was replaced". Once the pass has adopted both, in the venue's
/// order (the old one last), the root's cancel reaches the newest.
#[test]
fn a_restart_mid_modify_names_each_order_for_what_it_is() {
    let (live, [s1, n, n2]) = generation_chain(0);
    let mut booted = booted_at(&live, 0, binance_engine);
    remember(&mut booted, &n);
    remember(&mut booted, &n2);
    operator_cancel(&mut booted, &s1);
    let yet = RefusalCoreOrder::CancelChainNotHeldYet { order: s1.clone(), head: n2.clone() };
    assert_eq!(
        refusals_of(&booted, s1.as_str()),
        [Some(yet.error_code())],
        "the root: the newest named"
    );
    for id in [&n, &n2] {
        operator_cancel(&mut booted, id);
        let own = RefusalCoreOrder::CancelNotHeldYet;
        assert_eq!(
            refusals_of(&booted, id.as_str()),
            [Some(own.error_code())],
            "{id}: its own refusal"
        );
    }
    assert_eq!(sent(&booted, 0), 0, "nothing sent");
    assert_eq!(
        booted.hot.engine.reregister_orders(&[resting(&n2)]),
        1,
        "PREMISE: the new one adopted"
    );
    assert_eq!(
        booted.hot.engine.reregister_orders(&[resting_also(&n)]),
        1,
        "PREMISE: the old one adopted"
    );
    booted.cold.restored_orders.with(&mut booted.rare, |o| *o = Default::default());
    operator_cancel(&mut booted, &s1);
    assert_eq!(booted.hot.engine.client.cancels, [n2.to_string()], "the root reaches the newest");
}

/// **An operator's modify that reaches no live order is said, by the one resolution a cancel asks**
/// (`CoreThread::report_unheld_modify`, review round 10's I2), never dropped in silence. Booted before its venue's
/// pass, a modify of the root or of the member the `Snapshot` left out names the live order the ownership file
/// remembers and sends nothing; once the pass has adopted it, the modify acts on that order
/// (`CoreThread::order_to_act_on`, what the apply asks) and no line says it reached nothing. A modify of an id nothing
/// knows says so, and one of a booted chain nothing remembers names the chain's last order.
#[test]
fn an_operators_modify_that_reaches_no_live_order_is_said() {
    let (live, [s1, n, n2]) = generation_chain(0);
    let mut booted = booted_at(&live, 0, binance_engine);
    remember(&mut booted, &n2);
    for id in [&s1, &n] {
        operator_modify(&mut booted, id);
        let yet = RefusalCoreOrder::ModifyNotAdoptedYet { order: id.clone(), head: n2.clone() };
        assert_eq!(
            modify_refusals_of(&booted, id),
            [Some(yet.error_code())],
            "{id}: names the live order"
        );
    }
    let nope = OrderClientId::new("never-placed-here");
    operator_modify(&mut booted, &nope);
    let never = RefusalCoreOrder::ModifyNeverPlaced;
    assert_eq!(
        modify_refusals_of(&booted, &nope),
        [Some(never.error_code())],
        "an id nothing knows"
    );
    assert_eq!(sent(&booted, 0), 0, "nothing sent");
    assert_eq!(booted.hot.engine.reregister_orders(&[resting(&n2)]), 1, "PREMISE: adopted");
    let n2_key = vike_order_sessions::test_support::key(n2.as_str());
    booted.cold.restored_orders.with(&mut booted.rare, |o| o.shift_remove(n2_key));
    assert_eq!(
        booted.order_to_act_on(key(n.as_str())),
        (0, key(n2.as_str())),
        "the modify acts on the live order"
    );
    operator_modify(&mut booted, &n);
    assert_eq!(
        modify_refusals_of(&booted, &n).len(),
        1,
        "adopted: no line says it reached nothing"
    );

    // a fresh-mint chain booted with its rows, whose live order nothing remembers: its last order is named
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    let ([_, n, n2], snap) = moved_twice(&mut live, 0);
    let mut e = capped_engine();
    e.restore_runtime_state(&snap);
    let mut booted = core_of(e, vec![], CoreConfig::default());
    operator_modify(&mut booted, &n);
    let ended = RefusalCoreOrder::ModifyChainEnded { order: n.clone(), last: n2.clone() };
    assert_eq!(
        modify_refusals_of(&booted, &n),
        [Some(ended.error_code())],
        "the chain's last order named"
    );
    assert_eq!(sent(&booted, 0), 0, "nothing sent");
}

/// **A fresh-mint chain whose live order its venue still reports keeps its rows across the pass, so the order held as
/// an `UnknownOrder` row is named** (`CoreThread::forget_unowed_chains`, review round 10's M2): no restore owes it, but
/// the pass reports it resting (its row is held on the second sighting). A cancel or a modify of the member the
/// `Snapshot` left out names that order and its row; a cancel of that order itself is told its own row (I3).
#[test]
fn a_booted_fresh_mint_chains_live_order_held_as_a_row_is_named() {
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    let ([_, n, n2], snap) = moved_twice(&mut live, 0);
    let mut e = capped_engine();
    e.restore_runtime_state(&snap);
    let mut booted = core_of(e, vec![], CoreConfig::default());
    for _ in 0..2 {
        booted.reconcile_reports(pass_on(Venue::Binance, vec![resting(&n2)]));
    }
    let rows: Vec<u64> = (booted.cold.reconcile_alerts.iter())
        .filter(|(_, h)| h.kind == ReconcileDivergenceKind::UnknownOrder)
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(rows.len(), 1, "PREMISE: the live order is held as ONE UnknownOrder row");
    assert!(!booted.hot.engine.chains().is_empty(), "the rows survive the passes");
    let row = rows[0];
    operator_cancel(&mut booted, &n);
    let named = RefusalCoreOrder::CancelChainRow { order: n.clone(), head: n2.clone(), row };
    assert_eq!(refusals_of(&booted, n.as_str()), [Some(named.error_code())], "the cancel names it");
    operator_modify(&mut booted, &n);
    let named = RefusalCoreOrder::ModifyHeldAsRow { order: n.clone(), head: n2.clone(), row };
    assert_eq!(modify_refusals_of(&booted, &n), [Some(named.error_code())], "the modify names it");
    operator_cancel(&mut booted, &n2);
    let detail = booted.cold.reconcile_alerts[&row].detail.clone();
    let own = RefusalCoreOrder::CancelNotHeldRow { row, detail };
    assert_eq!(refusals_of(&booted, n2.as_str()), [Some(own.error_code())], "its own row");
    assert_eq!(sent(&booted, 0), 0, "nothing sent");
}

/// **A later generation nobody minted, of a live order no modify replaced, reaches nothing** (review round 10's M6):
/// the order is no member of a chain, so neither a cancel nor a modify naming `…R5` of it touches it.
#[test]
fn an_unminted_generation_of_a_live_order_reaches_nothing() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    let mut k = key(s1.as_str());
    for _ in 0..5 {
        k = k.next_generation(u8::MAX).expect("PREMISE: a generation fits");
    }
    let r5 = vike_order_sessions::test_support::name(k);
    let before = sent(&c, 0);
    operator_cancel(&mut c, &r5);
    operator_modify(&mut c, &r5);
    assert_eq!(sent(&c, 0), before, "nothing sent");
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted), "{s1} rests untouched");
    let unknown = RefusalCoreOrder::CancelNotHeldUnknown;
    assert_eq!(
        refusals_of(&c, r5.as_str()),
        [Some(unknown.error_code())],
        "the cancel: never placed"
    );
    let never = RefusalCoreOrder::ModifyNeverPlaced;
    assert_eq!(modify_refusals_of(&c, &r5), [Some(never.error_code())], "the modify: never placed");
}

/// **A replay core ends a reconcile pass with the chain rows the live core kept** (round 11): the live core's restore
/// adopted the chain's live order (insert-only, no record), which the replay core, judging no restore, holds nothing
/// of; the live core keeps the rows because it holds that order unended and its venue reports it, and the replay core
/// forgets none (`CoreThread::forget_unowed_chains` runs on the live core only).
#[test]
fn a_replay_core_ends_a_pass_with_the_chain_rows_the_live_core_kept() {
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    let ([_, _, n2], snap) = moved_twice(&mut live, 0);
    let mut e = capped_engine();
    e.restore_runtime_state(&snap);
    let mut booted = core_of(e, vec![], CoreConfig::default());
    let boot_snapshot = booted.hot.engine.journal_snapshot();
    let engine = vike_execution::Engine::from_snapshot(
        &boot_snapshot,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    );
    let replay_config = CoreConfig { replay_core: true, ..CoreConfig::default() };
    let mut replay = core_of(engine.expect("the boot snapshot restores"), vec![], replay_config);
    assert_eq!(
        booted.hot.engine.reregister_orders(&[resting(&n2)]),
        1,
        "PREMISE: the restore adopted it"
    );
    for c in [&mut booted, &mut replay] {
        c.reconcile_reports(pass_on(Venue::Binance, vec![resting(&n2)]));
    }
    let rows = |c: &Core| c.hot.engine.journal_snapshot().chain_members;
    assert!(!rows(&booted).is_empty(), "PREMISE: the live core kept them");
    assert_eq!(rows(&replay), rows(&booted), "the replay core's rows are the live core's");
}

/// **A cancel of a chain member asks the ownership file by the chain's members rendered, never by its entries parsed**
/// (the owner's text-to-number-once rule; review round 10's M1): what it parses does not grow with the file. Debug
/// builds only, as the parse count it reads (`vike_order_sessions::parses_on_this_thread`).
#[cfg(debug_assertions)]
#[test]
fn a_cancel_of_a_chain_member_parses_no_entry_of_the_ownership_file() {
    use vike_order_sessions::parses_on_this_thread;
    let mut live = core_of(capped_engine(), vec![], CoreConfig::default());
    let ([_, n, n2], snap) = moved_twice(&mut live, 0);
    let parsed = |others: usize| {
        let mut e = capped_engine();
        e.restore_runtime_state(&snap);
        let mut c = core_of(e, vec![], CoreConfig::default());
        for i in 0..others {
            remember(&mut c, &OrderClientId::new(&format!("other-{i}")));
        }
        remember(&mut c, &n2);
        let k = key(n.as_str());
        let before = parses_on_this_thread();
        c.dispatch(Ingest::Command(Command::Order(OrderIntent::Cancel(k))));
        parses_on_this_thread() - before
    };
    assert_eq!(parsed(20), parsed(0), "the parses do not grow with the ownership file's entries");
}

/// **A leg of an OCO pair sent through `CoreThread::send_live_leg` resolves like any order** (`CoreThread::order_location`):
/// moved twice, new-first, the contingency book re-keyed to each replacement, a cancel naming its first order and a
/// modify naming its middle one each reach its live replacement, and the pair's other leg is untouched.
#[test]
fn a_linked_legs_chain_resolves_to_its_live_replacement() {
    let leg = |id: &str, other: &str, trigger: f64| {
        Box::new(OrderRequest {
            order_client_id: key(id),
            trigger_price: Some(trigger),
            contingency_type: Some(vike_model::ContingencyType::Oco),
            linked_order_ids: vec![key(other)],
            ..*stop("binance", "BTCUSDT.P", true)
        })
    };
    let in_book = |c: &Core, id: &OrderClientId| {
        c.number_of_key(Some(0), key(id.as_str())).is_some_and(|l| c.cold.contingency.contains(l))
    };
    let chain = || {
        let mut c = binance_core();
        let a = place(&mut c, leg("leg-a", "leg-b", 85_000.0));
        let b = place(&mut c, leg("leg-b", "leg-a", 90_000.0));
        assert!(in_book(&c, &a) && in_book(&c, &b), "PREMISE: both legs are the book's");
        let n = moved(&mut c, 0, &b, 91_000.0, 10);
        let n2 = moved(&mut c, 0, &n, 92_000.0, 20);
        assert!(in_book(&c, &n2), "PREMISE: the book follows the live replacement");
        (c, [a, b, n, n2])
    };
    let (mut c, [a, b, _, n2]) = chain();
    operator_cancel(&mut c, &b);
    assert_eq!(
        c.hot.engine.client.cancels.last(),
        Some(&n2.to_string()),
        "the cancel of {b} reaches {n2}"
    );
    assert!(refusals_of(&c, b.as_str()).is_empty(), "no line says nothing was sent");
    assert!(!c.hot.engine.client.cancels.contains(&a.to_string()), "{a} is untouched");
    let (mut c, [a, _, n, n2]) = chain();
    let placed = c.hot.engine.client.submissions.len();
    operator_modify(&mut c, &n);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        placed + 1,
        "the modify of {n} placed a replacement"
    );
    let r = c
        .hot
        .engine
        .client
        .submissions
        .last()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id));
    accept(&mut c, &r.expect("a replacement"));
    c.drive_modifies(31);
    assert_eq!(
        c.hot.engine.client.cancels.last(),
        Some(&n2.to_string()),
        "the modify of {n} replaces {n2}"
    );
    assert!(!c.hot.engine.client.cancels.contains(&a.to_string()), "{a} is untouched");
}

/// The first pass adopts `report`'s order, with the terms the ownership file remembers of it (`restore.rs`'s
/// adoption): its lifetime, and that it is a reduce-only stop.
fn adopted(c: &mut Core, report: vike_model::OrderStatusReport) {
    adopted_on(c, 0, report);
}

/// [`adopted`] on engine `at`, with the row the pass writes for an order of an engine that needs one (`restore.rs`), so
/// its lifecycle routes to that engine.
fn adopted_on(c: &mut Core, at: usize, report: vike_model::OrderStatusReport) {
    let k = report.order_client_id.expect("a keyed report");
    assert_eq!(c.engine_mut(at).reregister_orders(&[report]), 1, "PREMISE: adopted");
    let order = c.engine_mut(at).registry.get_mut(&k).expect("adopted");
    order.lifetime_unknown = false;
    order.request.reduce_only = true;
    if c.order_client_id_row_needed(at) {
        c.set_row_of_key(k, at);
    }
}

/// An operator's move of `id`, whose live order is the reduce-only stop `old`, walked to its end as the venue answers
/// it (new-first): the replacement.
fn moved_by_operator(
    c: &mut Core,
    id: &OrderClientId,
    old: &OrderClientId,
    now: i64,
) -> OrderClientId {
    let placed = c.hot.engine.client.submissions.len();
    operator_modify(c, id);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        placed + 1,
        "PREMISE: {id} moved: {:?}",
        c.hot.recent
    );
    let new = c
        .hot
        .engine
        .client
        .submissions
        .last()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id));
    let new = new.expect("a replacement");
    accept(c, &new);
    c.drive_modifies(now);
    canceled(c, old);
    c.drive_modifies(now + 1);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move of {id} ended");
    new
}

/// **After a restart, a move of an adopted order extends its chain** (review round 11's I-1,
/// `CoreThread::modify_root`): a stop `s` moved to `r1`, a restart, the pass adopts `r1` (no `replaces`), and the
/// operator moves `s` again, which reaches `r1` and places `r2`. `r2` is a member of `s`'s chain, so a cancel and a
/// modify naming `s` each reach it, on a generation chain and on a fresh-mint one (its rows), and nothing says
/// "never placed here".
#[test]
fn a_move_of_an_adopted_order_extends_its_chain() {
    let restarted = |engine: fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>| {
        let mut live = core_over(vec![engine()]);
        let s = place(&mut live, stop("binance", "BTCUSDT.P", true));
        let r1 = moved(&mut live, 0, &s, 91_000.0, 10);
        let mut c = booted_at(&live, 0, engine);
        adopted(&mut c, resting(&r1));
        let r2 = moved_by_operator(&mut c, &s, &r1, 20);
        (c, s, r2)
    };
    for engine in [
        binance_engine as fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
        capped_engine,
    ] {
        let (mut c, s, r2) = restarted(engine);
        operator_cancel(&mut c, &s);
        assert_eq!(
            c.hot.engine.client.cancels.last(),
            Some(&r2.to_string()),
            "the cancel of {s} reaches {r2}"
        );
        assert!(refusals_of(&c, s.as_str()).is_empty(), "no line says nothing was sent");
        let (mut c, s, r2) = restarted(engine);
        moved_by_operator(&mut c, &s, &r2, 30);
        assert!(
            c.hot.engine.client.cancels.contains(&r2.to_string()),
            "the modify of {s} replaces {r2}"
        );
        assert!(modify_refusals_of(&c, &s).is_empty(), "no line says it reached nothing");
    }
}

/// **A move after a restart mid-modify leaves the root reaching the newest order** (review round 11's I-1): `n` and
/// `n2` both rest and are adopted, and the operator moves `n2` to `n3`; a cancel of the root reaches `n3`, never the
/// stale `n`.
#[test]
fn a_move_after_a_restart_mid_modify_leaves_the_root_reaching_the_newest() {
    let (live, [s1, n, n2]) = generation_chain(0);
    let mut c = booted_at(&live, 0, binance_engine);
    adopted(&mut c, resting(&n2));
    adopted(&mut c, resting_also(&n));
    let n3 = moved_by_operator(&mut c, &n2, &n2, 20);
    operator_cancel(&mut c, &s1);
    assert_eq!(
        c.hot.engine.client.cancels.last(),
        Some(&n3.to_string()),
        "{s1} reaches {n3}, not {n}"
    );
}

/// Move the entry stop `id` to `trigger` at `now`, cancel-first, and walk it to its end as the venue answers it: the
/// replacement.
fn moved_cancel_first(c: &mut Core, id: &OrderClientId, trigger: f64, now: i64) -> OrderClientId {
    let placed = c.hot.engine.client.submissions.len();
    let order_client_id = key(id.as_str());
    let intent = OrderIntent::Modify {
        order_client_id,
        new_qty: None,
        new_price: Some(trigger),
        new_trigger_price: None,
    };
    c.apply_intent(intent, now);
    canceled(c, id);
    c.drive_modifies(now + 1);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        placed + 1,
        "PREMISE: placed after {id}'s cancel"
    );
    let n = c
        .hot
        .engine
        .client
        .submissions
        .last()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id));
    let n = n.expect("a replacement");
    accept(c, &n);
    c.drive_modifies(now + 2);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move of {id} ended");
    n
}

/// **A cancel withdraws a modify in flight on the order it reaches** (review round 11's M-2,
/// `CoreThread::withdraw_modifies`): an entry stop `r` moved to `n1`, then `n2`, and a cancel-first move of `n2` in
/// flight. A cancel naming `n1`, or a cancel batch naming it, reaches `n2`, and once `n2`'s cancel lands nothing is
/// placed: no order rests after the operator cancelled it. So too in the window after `n2`'s `Canceled` has folded and
/// before the boundary places the replacement (review round 12's M-2): the chain has no live order then, the cancel
/// reaches `n1` itself, and the move is named by its chain's root. There it is told what it did, the move withdrawn,
/// and never "not sent" (review round 13). Its old order's end is proven either way: `ModifyEnd::OldGone`, never
/// `ModifyEnd::WithdrawnUnproven`.
#[test]
fn a_cancel_naming_any_member_withdraws_the_modify_in_flight_on_its_live_order() {
    for (batch, folded_first) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut c = binance_core();
        let (n1, n2) = a_third_move_in_flight(&mut c);
        if folded_first {
            canceled(&mut c, &n2);
        }
        let placed = c.hot.engine.client.submissions.len();
        let named = key(n1.as_str());
        let cancel =
            if batch { OrderIntent::CancelBatch(vec![named]) } else { OrderIntent::Cancel(named) };
        c.dispatch(Ingest::Command(Command::Order(cancel)));
        if !folded_first {
            canceled(&mut c, &n2);
        }
        c.drive_modifies(40);
        let case = format!("batch {batch}, folded first {folded_first}");
        assert_eq!(
            c.hot.engine.client.submissions.len(),
            placed,
            "{case}: nothing placed after the cancel"
        );
        assert!(c.cold.modifies.is_empty(), "{case}: the modify ended");
        assert!(refusals_of(&c, n1.as_str()).is_empty(), "{case}: never told 'not sent'");
        let withdrew = NoteCoreOrder::CancelWithdrewModify { order: n1.clone(), old: n2.clone() };
        let said = said_notes(&c, &[NoteCoreOrderId::CancelWithdrewModify.word()]);
        let want = if folded_first { vec![withdrew.error_code()] } else { vec![] };
        assert_eq!(said, want, "{case}: the withdrawal said where the cancel reached nothing");
        // a live order's withdrawal is the proven half: its old order's end was seen
        let gone = told(&mut c, &ended(&[RId::ModifyOldGone]));
        assert!(!gone.is_empty(), "{case}: it ended with its old order gone: {:?}", c.hot.recent);
        let unproven = told(&mut c, &ended(&[RId::ModifyWithdrawnUnproven]));
        assert!(unproven.is_empty(), "{case}: never 'end unproven': {unproven:?}");
    }
}

/// An entry stop `r` on binance's BTCUSDT.P moved cancel-first to `n1`, then to `n2`, and a third cancel-first move of
/// `n2` in flight, its cancel sent: `n1` and `n2`.
fn a_third_move_in_flight(c: &mut Core) -> (OrderClientId, OrderClientId) {
    let r = place(c, stop("binance", "BTCUSDT.P", false));
    let n1 = moved_cancel_first(c, &r, 91_000.0, 10);
    let n2 = moved_cancel_first(c, &n1, 92_000.0, 20);
    let order_client_id = key(n2.as_str());
    let intent = OrderIntent::Modify {
        order_client_id,
        new_qty: None,
        new_price: Some(93_000.0),
        new_trigger_price: None,
    };
    c.apply_intent(intent, 30);
    assert!(!c.cold.modifies.is_empty(), "PREMISE: {n2}'s move is in flight");
    (n1, n2)
}

/// **A cancel of a whole scope withdraws a modify in flight in it** (review round 13): in a cancel-first move's window,
/// `n2`'s `Canceled` folded and the replacement not placed yet, a mass cancel of the venue, of the symbol, of every
/// venue, and a market exit of the venue (its cancel leg) each leave nothing placed: no order rests after it. A mass
/// cancel of another symbol leaves the move to place its replacement.
#[test]
fn a_scope_cancel_in_the_window_withdraws_the_modify_in_flight() {
    let binance = Some(Venue::Binance);
    let mass = |symbol: Option<&str>| OrderIntent::MassCancel {
        venue: binance,
        symbol: symbol.map(Into::into),
        account: None,
    };
    let scopes = [
        (mass(None), true),
        (mass(Some("BTCUSDT.P")), true),
        (OrderIntent::MassCancel { venue: None, symbol: None, account: None }, true),
        (OrderIntent::MarketExit { venue: binance, account: None }, true),
        (mass(Some("ETHUSDT.P")), false),
    ];
    for (scope, withdraws) in scopes {
        let mut c = binance_core();
        let (_, n2) = a_third_move_in_flight(&mut c);
        canceled(&mut c, &n2);
        let placed = c.hot.engine.client.submissions.len();
        let case = format!("{scope:?}");
        c.dispatch(Ingest::Command(Command::Order(scope)));
        c.drive_modifies(40);
        let more = usize::from(!withdraws);
        assert_eq!(c.hot.engine.client.submissions.len(), placed + more, "{case}: placed after it");
        assert_eq!(c.cold.modifies.is_empty(), withdraws, "{case}: the modify ended");
    }
}

/// **A mount's cancel-all in the window withdraws its modify in flight** (review round 13): the budget latch and the
/// unmount cancel the mount's orders by name (`cold/risk.rs`'s `latch_mount`, `CoreOrders::names_where`), and a
/// cancelled order's facts outlive its terminal, so the batch names the moved order and withdraws the move. A pin of
/// why neither needed a change, through the real latch and the real unmount: it holds on main too.
#[test]
fn a_mounts_cancel_all_in_the_window_withdraws_its_modify_in_flight() {
    for unmount in [false, true] {
        let (mut c, _) = mounted_core_as(Venue::Binance, "BTCUSDT.P", Some("pin"));
        let r = place(&mut c, stop("binance", "BTCUSDT.P", false));
        file_id(&mut c, 1, &r);
        let n1 = moved_cancel_first(&mut c, &r, 91_000.0, 10);
        modify(&mut c, &n1, None, Some(92_000.0));
        assert!(!c.cold.modifies.is_empty(), "PREMISE: {n1}'s move is in flight");
        canceled(&mut c, &n1);
        let placed = c.hot.engine.client.submissions.len();
        if unmount {
            c.unmount_strategy_runtime("pin", vike_model::UnmountPosition::Keep);
            assert!(c.hot.mounts[0].is_none(), "PREMISE: unmounted");
        } else {
            c.latch_mount(0, 30, 0.0, 0.0);
        }
        c.drive_modifies(40);
        let placed_after = c.hot.engine.client.submissions.len();
        assert_eq!(placed_after, placed, "unmount {unmount}: nothing placed after the cancel-all");
        assert!(c.cold.modifies.is_empty(), "unmount {unmount}: the modify ended");
    }
}

/// **An operator's modify of an ENDED order a registry holds is said once, down either path** (review round 11's
/// M-1): a limit on binance modifies in place, whose native path passes an ended order in silence, so the core says
/// the cancel-then-new path's answer, `ReplaceNotResting`; a stop there is replaced, and that path's own answer is
/// the one line.
#[test]
fn an_operators_modify_of_an_ended_order_is_said_once_down_either_path() {
    let mut c = binance_core();
    let not_resting = RefusalExecutionOrder::ReplaceNotResting.error_code();
    let l = place(&mut c, limit("binance", "BTCUSDT.P", 50_000.0));
    let s = place(&mut c, stop("binance", "BTCUSDT.P", true));
    for id in [&l, &s] {
        canceled(&mut c, id);
        operator_modify(&mut c, id);
        c.drain_delivered();
        assert_eq!(modify_refusals_of(&c, id), [Some(not_resting)], "{id}: said once");
    }
    assert_eq!(sent(&c, 0), 2, "nothing sent but the two placements");
}

/// **A fresh-mint chain on a node's SECOND engine is found by that engine's rows** (`engine_of_chain_root`'s rows arm,
/// then its live-member arm; review round 10's M8): booted, a cancel of the member the `Snapshot` left out names the
/// live order the ownership file remembers, which only the second engine's rows link to it; once adopted there, the
/// cancel reaches it there.
#[test]
fn a_booted_fresh_mint_chain_on_a_second_engine_is_found_by_its_rows() {
    let mut live = core_over(engines_at(1, capped_engine));
    let ([_, n, n2], _) = moved_twice(&mut live, 1);
    let mut booted = booted_at(&live, 1, capped_engine);
    assert!(booted.hot.engine.chains().is_empty(), "PREMISE: the primary holds no row");
    remember(&mut booted, &n2);
    operator_cancel(&mut booted, &n);
    let yet = RefusalCoreOrder::CancelChainNotHeldYet { order: n.clone(), head: n2.clone() };
    assert_eq!(
        refusals_of(&booted, n.as_str()),
        [Some(yet.error_code())],
        "named by engine 1's rows"
    );
    assert_eq!(booted.engine_mut(1).reregister_orders(&[resting(&n2)]), 1, "PREMISE: adopted");
    let n2_key = vike_order_sessions::test_support::key(n2.as_str());
    booted.cold.restored_orders.with(&mut booted.rare, |o| o.shift_remove(n2_key));
    operator_cancel(&mut booted, &n);
    assert_eq!(booted.engine(1).client.cancels, [n2.to_string()], "reached on engine 1");
}

/// REPLACE-NEW-REJECTED. The venue refuses the new stop: the old one is never cancelled and keeps
/// resting, and the words say it STANDS and why.
#[test]
fn a_refused_replacement_stop_leaves_the_old_one_standing_and_says_why() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);

    rejected(&mut c, &n);
    c.drive_modifies(11);

    assert!(c.cold.modifies.is_empty(), "the modify ended");
    assert!(c.hot.engine.client.cancels.is_empty(), "the old stop was never touched");
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted));
    let words = told(&mut c, &ended(&STANDS));
    assert!(!words.is_empty(), "{:?}", c.hot.recent);
    assert_eq!(texts(&words[0])[..2], ["the venue".to_string(), n.to_string()], "{:?}", words[0]);
    assert_eq!(
        refusal_of(&c, &n),
        vike_model::RefusalOrder::VenueRefused.checked_error(),
        "why: the replacement's row keeps the venue's refusal"
    );
}

/// REPLACE-CANCEL-LATE. The venue does not confirm the cancel of the old stop in time: BOTH rest and
/// the words name the one to cancel by hand. Nothing is cancelled again, nothing is lost.
#[test]
fn a_late_cancel_of_the_old_stop_leaves_both_resting_and_says_which_to_cancel() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);
    accept(&mut c, &n);
    c.drive_modifies(11); // cancels the old one
    assert_eq!(c.hot.engine.client.cancels, vec![s1.clone()]);

    c.drive_modifies(11 + CANCEL_WAIT_MS + 1);

    assert!(c.cold.modifies.is_empty());
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted));
    assert_eq!(status(&c, &n), Some(OrderStatus::Accepted));
    let words = told(&mut c, &[RId::ModifyOldNotCancelled.word()]);
    assert!(!words.is_empty(), "{:?}", c.hot.recent);
    assert_eq!(texts(&words[0]), [n.to_string(), s1.to_string()], "cancel {s1} by hand");
}

/// VENUE-DOWN MID-REPLACE. The new stop is never answered: after the wait it is cancelled and the old
/// stop stands.
#[test]
fn a_silent_venue_leaves_the_old_stop_standing() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);

    c.drive_modifies(10 + PLACE_WAIT_MS);
    assert_eq!(c.cold.modifies.len(), 1, "still waiting at the bound");
    c.drive_modifies(10 + PLACE_WAIT_MS + 1);

    assert!(c.cold.modifies.is_empty());
    assert_eq!(c.hot.engine.client.cancels, vec![n], "the unanswered replacement is cancelled");
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted));
    assert!(!told(&mut c, &[RId::ModifyReplacementSilent.word()]).is_empty(), "{:?}", c.hot.recent);
}

/// A FILL of the old stop in the overlap: the first to fill wins, the replacement is cancelled.
#[test]
fn an_old_stop_that_fills_in_the_overlap_cancels_the_replacement() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);
    accept(&mut c, &n);
    // the old stop fires before its cancel lands
    for event in fill_events(&s1, "binance", "BTCUSDT.P", -1, 1.0, 90_000.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    assert_eq!(status(&c, &s1), Some(OrderStatus::Filled));
    c.drive_modifies(11);

    assert!(c.cold.modifies.is_empty());
    assert_eq!(
        c.hot.engine.client.cancels,
        vec![n],
        "the replacement is cancelled, not the filled order"
    );
    assert!(!told(&mut c, &ended(&FILLED)).is_empty(), "{:?}", c.hot.recent);
}

/// The operator cancels the order while its stop is being moved: both halves go, nothing is left.
#[test]
fn cancelling_the_order_during_a_stop_modify_cancels_the_replacement_too() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let n = replacement(&c, &s1);
    accept(&mut c, &n);

    c.apply_intent(OrderIntent::Cancel(key(s1.as_str())), 11);
    c.drive_modifies(12);

    assert!(c.cold.modifies.is_empty());
    assert!(
        c.hot.engine.client.cancels.contains(&s1.to_string())
            && c.hot.engine.client.cancels.contains(&n.to_string())
    );
}

/// A second modify while a cancel-then-new is in flight is refused in words and starts nothing.
#[test]
fn a_second_modify_during_a_cancel_then_new_is_refused_in_words() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    modify(&mut c, &s1, None, Some(92_000.0));
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "no second replacement");
    assert_eq!(c.cold.modifies.len(), 1);
    let in_flight = RefusalCoreOrder::ModifyInFlight { order: s1.clone() };
    let refused = told(&mut c, &[in_flight.id().word()]);
    assert_eq!(refused, [in_flight.error_code()], "{:?}", c.hot.recent);
}

/// A bracket's stop-loss is modified new-first and the bracket follows it: the take-profit's sibling is
/// the replacement, so a take-profit fill cancels the replacement.
#[test]
fn a_bracket_stop_is_replaced_without_breaking_its_link() {
    let mut c = binance_core();
    let spec = vike_model::OrderBracket {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    accept(&mut c, &entry);
    for event in fill_events(&entry, "binance", "BTCUSDT.P", 1, 2.0, 100.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    accept(&mut c, &stop_loss);
    accept(&mut c, &take_profit);

    modify(&mut c, &stop_loss, None, Some(96.0));
    let n = replacement(&c, &stop_loss);
    // until the replacement is answered the old stop is still the bracket's leg
    assert!(c.book_named(&stop_loss) && !c.book_named(&n));
    accept(&mut c, &n);
    c.drive_modifies(11);
    assert!(c.book_named(&n) && !c.book_named(&stop_loss), "re-keyed once answered");
    let siblings = c.cold.contingency.siblings_of(c.number_named(&n).expect("numbered"));
    let siblings: Vec<OrderClientId> = siblings.iter().map(|&s| c.name_of_number(s)).collect();
    assert_eq!(siblings, vec![take_profit.clone()]);
    canceled(&mut c, &stop_loss);
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty());

    // the take-profit fills: the bracket cancels the stop that is NOW the leg
    for event in
        fill_events(&take_profit, "binance", "BTCUSDT.P", -1, 2.0, 110.0).into_iter().skip(2)
    {
        c.dispatch(Ingest::Event(event));
    }
    assert!(
        c.hot.engine.client.cancels.contains(&n.to_string()),
        "{:?}",
        c.hot.engine.client.cancels
    );
}

/// **A whole fill of the OLD stop after the re-key cancels the take-profit AT THAT FILL**, on every fold site
/// ([`FoldLane`]). A bracket's stop-loss is moved new first and re-keyed once its replacement is answered
/// (`OrderStageModify::Rekeyed`); the old stop still rests until its cancel is answered, and fills whole there: its
/// sibling is cancelled then, driven through the replacement's leg, and the modify's end (`OldFilled`) cancels the
/// replacement and the sibling no second time.
#[test]
fn a_whole_fill_of_the_old_stop_after_the_re_key_cancels_the_sibling_at_that_fill() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let accepted = |id: &OrderClientId| -> Vec<Event> {
        fill_events(id, v, s, 1, 0.0, 0.0).into_iter().take(2).collect()
    };
    let cancels = |c: &CoreThread<QueuedEventClient>, id: &OrderClientId| {
        c.hot.engine.client.cancels.iter().filter(|x| x.as_str() == id.as_str()).count()
    };
    for lane in FoldLane::ALL {
        let client = QueuedEventClient::default();
        let mut c = core_of(engine_on(Venue::Binance, s, client), vec![], CoreConfig::default());
        let spec = vike_model::OrderBracket {
            venue: Venue::Binance,
            symbol: s.into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        };
        let ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
        let (stop_loss, take_profit) = (ids[1].clone(), ids[2].clone());
        FoldLane::Venue.fold(&mut c, fill_events(&ids[0], v, s, 1, 2.0, 100.0), 0);
        for leg in [&stop_loss, &take_profit] {
            FoldLane::Venue.fold(&mut c, accepted(leg), 0);
        }
        let moved = OrderIntent::Modify {
            order_client_id: key(stop_loss.as_str()),
            new_qty: None,
            new_price: Some(96.0),
            new_trigger_price: None,
        };
        c.apply_intent(moved, 10);
        let placed = c.hot.engine.client.submissions.last().expect("the replacement");
        let n = vike_order_sessions::test_support::name(placed.order_client_id);
        FoldLane::Venue.fold(&mut c, accepted(&n), 10);
        c.drive_modifies(11);
        assert!(c.book_named(&n) && !c.book_named(&stop_loss), "{lane:?}: PREMISE: re-keyed");

        let fill = fill_events(&stop_loss, v, s, -1, 2.0, 95.0).into_iter().skip(2).collect();
        lane.fold(&mut c, fill, 12);
        assert_eq!(
            cancels(&c, &take_profit),
            1,
            "{lane:?}: the take-profit is cancelled at the fill: {:?}",
            c.hot.engine.client.cancels
        );
        c.drive_modifies(13);
        assert!(c.cold.modifies.is_empty(), "{lane:?}: the modify ended: {:?}", c.hot.recent);
        assert_eq!(cancels(&c, &take_profit), 1, "{lane:?}: cancelled once in all");
        assert_eq!(cancels(&c, &n), 1, "{lane:?}: the modify cancels the replacement");
    }
}

/// **A whole fill of the OLD stop after the re-key cancels the take-profit AT THAT FILL even once a cancel WITHDREW the
/// modify**, on every fold site ([`FoldLane`]). The operator cancels the moved stop-loss after its re-key, which
/// withdraws the modify (`OrderStageModify::Withdrawn`, its re-key kept). The old stop, its own cancel still
/// unanswered, fills whole before the next drive: its sibling is cancelled then, driven through the replacement's leg,
/// and the modify's end cancels the replacement once and the sibling no second time.
#[test]
fn a_whole_fill_of_the_old_stop_after_a_withdrawn_re_key_cancels_the_sibling_at_that_fill() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let accepted = |id: &OrderClientId| -> Vec<Event> {
        fill_events(id, v, s, 1, 0.0, 0.0).into_iter().take(2).collect()
    };
    let cancels = |c: &CoreThread<QueuedEventClient>, id: &OrderClientId| {
        c.hot.engine.client.cancels.iter().filter(|x| x.as_str() == id.as_str()).count()
    };
    for lane in FoldLane::ALL {
        let client = QueuedEventClient::default();
        let mut c = core_of(engine_on(Venue::Binance, s, client), vec![], CoreConfig::default());
        let spec = vike_model::OrderBracket {
            venue: Venue::Binance,
            symbol: s.into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        };
        let ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
        let (stop_loss, take_profit) = (ids[1].clone(), ids[2].clone());
        FoldLane::Venue.fold(&mut c, fill_events(&ids[0], v, s, 1, 2.0, 100.0), 0);
        for leg in [&stop_loss, &take_profit] {
            FoldLane::Venue.fold(&mut c, accepted(leg), 0);
        }
        let moved = OrderIntent::Modify {
            order_client_id: key(stop_loss.as_str()),
            new_qty: None,
            new_price: Some(96.0),
            new_trigger_price: None,
        };
        c.apply_intent(moved, 10);
        let placed = c.hot.engine.client.submissions.last().expect("the replacement");
        let n = vike_order_sessions::test_support::name(placed.order_client_id);
        FoldLane::Venue.fold(&mut c, accepted(&n), 10);
        c.drive_modifies(11);
        assert!(c.book_named(&n) && !c.book_named(&stop_loss), "{lane:?}: PREMISE: re-keyed");
        let cancel = OrderIntent::Cancel(key(stop_loss.as_str()));
        c.dispatch(Ingest::Command(Command::Order(cancel)));
        let stage = c.cold.modifies.first().map(|a| a.stage());
        assert!(
            matches!(stage, Some(OrderStageModify::Withdrawn { .. })),
            "{lane:?}: PREMISE: withdrawn, not ended yet: {stage:?}"
        );

        let fill = fill_events(&stop_loss, v, s, -1, 2.0, 95.0).into_iter().skip(2).collect();
        lane.fold(&mut c, fill, 12);
        assert_eq!(
            cancels(&c, &take_profit),
            1,
            "{lane:?}: the take-profit is cancelled at the fill: {:?}",
            c.hot.engine.client.cancels
        );
        c.drive_modifies(13);
        assert!(c.cold.modifies.is_empty(), "{lane:?}: the modify ended: {:?}", c.hot.recent);
        assert_eq!(cancels(&c, &take_profit), 1, "{lane:?}: cancelled once in all");
        assert_eq!(cancels(&c, &n), 1, "{lane:?}: the drive cancels the replacement once");
    }
}

/// **An OTO parent that ends after a modify arms its child for what its WHOLE chain filled.** A reduce-only stop of 3
/// with a held child (the leg a new-first modify re-keys; a cancel-first modify of a leg is refused) fills 1, is moved
/// (its replacement of the unfilled 2 becomes the book's leg), fills 0.5 more and its rest is cancelled. The child of
/// 3 goes at 1.5, what the logical order filled, not at 0.75 off the replacement's own 0.5 of 2.
#[test]
fn a_parent_that_ends_after_a_modify_arms_its_child_for_what_the_whole_chain_filled() {
    let mut c = binance_core();
    let s1 = stop_with_a_held_child(&mut c, 3.0);
    part_fill(&mut c, &s1, 1.0);
    let n = replaced_leg(&mut c, &s1, None);
    assert!(c.held_named("x"), "PREMISE: a partial fill arms nothing");
    part_fill(&mut c, &n, 0.5);
    canceled(&mut c, &n);
    assert_eq!(child_sent(&c), [1.5], "the child goes at what the chain filled");
    assert!(!c.held_named("x") && !c.book_named(&n), "released, and the ended leg left the book");
}

/// **A qty-raising modify never releases a child past its full size** (`release_armed_children`'s `filled.min(size)`):
/// the stop of 3 fills 1 and is replaced by one of 4, which fills 3 and is cancelled. The chain filled 4, past the 3
/// the child was made for, so the child of 3 goes at 3, what the parent's full fill releases, not at 4.
#[test]
fn a_raised_parent_that_ends_releases_its_child_at_no_more_than_its_full_size() {
    let mut c = binance_core();
    let s1 = stop_with_a_held_child(&mut c, 10.0);
    part_fill(&mut c, &s1, 1.0);
    let n = replaced_leg(&mut c, &s1, Some(4.0));
    part_fill(&mut c, &n, 3.0);
    canceled(&mut c, &n);
    assert_eq!(child_sent(&c), [3.0], "capped at the child's full size");
}

/// **Each modify ending that leaves nothing of the order resting arms the child for what filled, once**: the old stop
/// cancelled by someone else while its replacement is placed (`ModifyEnd::OldGone`), the replacement gone on its own
/// while the old stop's cancel is out (`NewGone`), and both gone (`BothGone`). The stop of 3 filled 1, so the child of
/// 3 goes at 1 in each: the ended leg's own terminal drives it (the old stop before the re-key, the replacement after
/// it), and `finish_modify`'s drive of the ending finds it released already.
#[test]
fn a_modify_that_ends_with_nothing_resting_arms_the_child_for_what_filled_once() {
    for ending in [RId::ModifyOldGoneReplacementCancelled, RId::ModifyNewGone, RId::ModifyBothGone]
    {
        let mut c = binance_core();
        let s1 = stop_with_a_held_child(&mut c, 3.0);
        part_fill(&mut c, &s1, 1.0);
        modify(&mut c, &s1, None, Some(91_000.0));
        let n = replacement(&c, &s1);
        if ending == RId::ModifyOldGoneReplacementCancelled {
            canceled(&mut c, &s1);
        } else {
            accept(&mut c, &n);
            c.drive_modifies(11); // answered: the book's leg is the replacement, the old stop's cancel is out
            canceled(&mut c, &n);
            if ending == RId::ModifyBothGone {
                canceled(&mut c, &s1);
            }
        }
        c.drive_modifies(12);
        assert!(c.cold.modifies.is_empty(), "{ending:?}: ended");
        assert!(!told(&mut c, &[ending.word()]).is_empty(), "{ending:?}: {:?}", c.hot.recent);
        assert_eq!(child_sent(&c), [1.0], "{ending:?}: once, at what filled");
        assert!(!c.held_named("x"), "{ending:?}");
    }
}

/// A long `position` on binance's `BTCUSDT.P`, a reduce-only sell stop of 3 on it, and its OTO child `x`, a reduce-only
/// sell limit of 3, held under it: the stop's order client id.
fn stop_with_a_held_child(c: &mut Core, position: f64) -> OrderClientId {
    let long = (
        vike_model::InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        vike_model::events::PositionSide::Both,
    );
    let entry = vike_execution::PositionEntry {
        size: position,
        average_price: 100.0,
        ..Default::default()
    };
    c.hot.engine.account.positions.insert(long, entry);
    let s1 = place(c, Box::new(OrderRequest { qty: 3.0, ..*stop("binance", "BTCUSDT.P", true) }));
    let (parent, child) = (c.numbered(&s1), c.numbered("x"));
    c.cold.contingency.with(&mut c.rare, |b| {
        b.insert(parent, Some(vike_model::ContingencyType::Oto), None, vec![child])
    });
    c.cold.contingency.with(&mut c.rare, |b| b.insert(child, None, Some(parent), Vec::new()));
    let held = OrderRequest {
        order_client_id: key("x"),
        side: -1,
        qty: 3.0,
        reduce_only: true,
        ..*limit("binance", "BTCUSDT.P", 95_000.0)
    };
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(child, held));
    s1
}

/// A partial fill of `qty` of the resting `id` at 90 000: its `[Fill, OrderPartiallyFilled]`.
fn part_fill(c: &mut Core, id: &OrderClientId, qty: f64) {
    let mut events = fill_events(id, "binance", "BTCUSDT.P", -1, qty, 90_000.0).split_off(2);
    let Some(Event::OrderFilled(f)) = events.pop() else { unreachable!("ends filled") };
    events.push(Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
        order_client_id: f.order_client_id,
        fill: f.fill,
        timestamp: 0,
    }));
    for event in events {
        c.dispatch(Ingest::Event(event));
    }
}

/// `old` moved to 91 000 (and to `new_qty`) new-first and replaced: its replacement, now the book's leg.
fn replaced_leg(c: &mut Core, old: &OrderClientId, new_qty: Option<f64>) -> OrderClientId {
    modify(c, old, new_qty, Some(91_000.0));
    let n = replacement(c, old);
    accept(c, &n);
    c.drive_modifies(11);
    canceled(c, old);
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty() && c.book_named(&n), "PREMISE: the replacement is the leg");
    n
}

/// The quantity of each submission of the held child `x`.
fn child_sent(c: &Core) -> Vec<f64> {
    let sent = c.hot.engine.client.submissions.iter().filter(|r| r.order_client_id == key("x"));
    sent.map(|r| r.qty).collect()
}

/// A JOURNALED core over `engine()` whose OTO parent, [`stop_with_a_held_child`]'s stop of 3, filled 1 and was moved
/// new-first (its replacement of the unfilled 2 rests as the book's leg), read back as a boot reads it: the stop, its
/// replacement and what the journal restores.
fn journaled_moved_parent(
    tag: &str,
    engine: fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
) -> (OrderClientId, OrderClientId, crate::replay::RestoredState) {
    let dir = crate::scratch::Scratch::reserved(tag);
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let config = CoreConfig { journal_fence_waits_out_stalls: true, journal, ..Default::default() };
    let mut live = core_of(engine(), vec![], config);
    let s1 = stop_with_a_held_child(&mut live, 3.0);
    part_fill(&mut live, &s1, 1.0);
    let n = replaced_leg(&mut live, &s1, None);
    (s1, n, journaled_state(live, &dir))
}

/// The journaled `c`'s `Snapshot` at 20, flushed to `dir` and read back (`crate::replay::restore_from_journal`).
fn journaled_state(mut c: Core, dir: &crate::scratch::Scratch) -> crate::replay::RestoredState {
    c.write_snap(20);
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    crate::replay::restore_from_journal(dir, &vike_order_sessions::test_support::table())
        .expect("readable")
        .expect("a Snapshot")
}

/// A core BOOTED from `state` onto the fresh `engine` (`assemble_core`'s restore: the account state, no registry, and
/// the contingency book with its held child), journaling to `journal` when one is given.
fn booted_from(
    state: &crate::replay::RestoredState,
    engine: vike_execution::Engine<RecordingClient<OrderSessions>>,
    journal: Option<&crate::scratch::Scratch>,
) -> Core {
    let config = CoreConfig {
        restored_engines: state.engines.clone(),
        contingencies: state.contingencies.clone(),
        journal_fence_waits_out_stalls: true,
        journal: journal.map(|dir| crate::runtime::JournalConfig::at(dir.to_path_buf())),
        ..Default::default()
    };
    core_of(engine, vec![], config)
}

/// **After a restart, a restored member whose root no registry holds arms the child for its whole chain.** A book that
/// rests its journaled orders again (`rest_restored_orders`) rests the replacement, its `replaces` and all, but never
/// the ended stop, whose fill of 1 and size of 3 only the journal holds. The replacement fills 0.5 more and its rest
/// is cancelled: the child of 3 goes at 1.5, not at 0.75 off the replacement's own 0.5 of 2.
#[test]
fn a_restored_member_whose_root_no_registry_holds_arms_the_child_for_the_whole_chain() {
    let (s1, n, state) = journaled_moved_parent("vco-oto-restored-member", binance_engine);
    let rests = RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut b = booted_from(&state, engine_on(Venue::Binance, "BTCUSDT.P", rests), None);
    let (root, member) = (key(s1.as_str()), key(n.as_str()));
    assert!(!b.hot.engine.registry.contains_key(&root), "PREMISE: the ended stop is not rested");
    let lineage = b.hot.engine.registry.get(&member).and_then(|o| o.replaces);
    assert_eq!(lineage, Some(root), "PREMISE: the replacement is rested with its lineage");
    part_fill(&mut b, &n, 0.5);
    canceled(&mut b, &n);
    assert_eq!(child_sent(&b), [1.5], "the child goes at what the chain filled");
}

/// **After a restart, an adopted member arms the child for its whole chain.** A venue's boot rests nothing, and its
/// first pass adopts the replacement with no lineage (`Engine::reregister_orders`): on a generation chain its root is
/// its key's first generation, on a fresh-mint one the `Snapshot`'s chain row names it. The replacement fills 0.5 more
/// and its rest is cancelled: the child of 3 goes at 1.5, the ended stop's 1 read from what the boot kept of it.
#[test]
fn an_adopted_member_arms_the_child_for_the_whole_chain_after_a_restart() {
    for engine in [
        binance_engine as fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
        capped_engine,
    ] {
        let (s1, n, state) = journaled_moved_parent("vco-oto-adopted-member", engine);
        let mut b = booted_from(&state, engine(), None);
        assert!(b.hot.engine.registry.is_empty(), "PREMISE: a venue's boot rests nothing");
        adopted(&mut b, vike_model::OrderStatusReport { qty: 2.0, ..resting(&n) });
        part_fill(&mut b, &n, 0.5);
        canceled(&mut b, &n);
        assert_eq!(child_sent(&b), [1.5], "{s1}: the child goes at what the chain filled");
    }
}

/// **A restored chain survives a second restart and its refold.** The booted core of
/// [`an_adopted_member_arms_the_child_for_the_whole_chain_after_a_restart`] writes its own `Snapshot` once its pass
/// adopted the replacement: the ended stop rides it first, then the registry. A core booted from THAT `Snapshot`, and
/// one rebuilt from it with its registry (`Engine::from_snapshot`, where a refold's replay core starts), each arm
/// the child at 1.5 when the replacement fills 0.5 more and its rest is cancelled.
#[test]
fn a_chain_survives_a_second_restart_and_its_refold() {
    for engine in [
        binance_engine as fn() -> vike_execution::Engine<RecordingClient<OrderSessions>>,
        capped_engine,
    ] {
        let (s1, n, state) = journaled_moved_parent("vco-oto-second-restart", engine);
        let dir = crate::scratch::Scratch::reserved("vco-oto-second-restart-booted");
        let mut b = booted_from(&state, engine(), Some(&dir));
        adopted(&mut b, vike_model::OrderStatusReport { qty: 2.0, ..resting(&n) });
        let again = journaled_state(b, &dir);
        let rows: Vec<&str> = again.engines[0].registry.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            rows,
            [s1.as_str(), n.as_str()],
            "the ended stop rides first, then the registry"
        );

        let mut c = booted_from(&again, engine(), None);
        adopted(&mut c, vike_model::OrderStatusReport { qty: 2.0, ..resting(&n) });
        part_fill(&mut c, &n, 0.5);
        canceled(&mut c, &n);
        assert_eq!(child_sent(&c), [1.5], "{s1}: booted from the second Snapshot");

        let rebuilt = vike_execution::Engine::from_snapshot(
            &again.engines[0],
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        );
        let config =
            CoreConfig { contingencies: again.contingencies.clone(), ..Default::default() };
        let mut r = core_of(rebuilt.expect("the snapshot restores"), vec![], config);
        part_fill(&mut r, &n, 0.5);
        canceled(&mut r, &n);
        assert_eq!(child_sent(&r), [1.5], "{s1}: rebuilt from it with its registry");
    }
}

/// **A restored chain whose root no record holds arms the child at its live member's own share, never past it.** The
/// stop of 3 fills 1 and is moved 4.5 minutes on; its replacement of 2 fills 1.5 and is moved again. A venue's boot
/// writes its `Snapshot` before its pass adopts the live replacement of 0.5: no member it holds keeps the chain open,
/// so the ended stop, older than `ENDED_ORDER_KEEP_MS` beside the middle member, is left out and the middle member alone
/// rides. Booted from that, the replacement is adopted, fills 0.2 and its rest is cancelled: the child of 3 goes at
/// 0.2 of 0.5 (1.2), not at 3.0, the middle member's 1.5 and its 0.2 over its own size of 0.5.
#[test]
fn a_restored_chain_whose_root_no_record_holds_arms_the_child_at_the_members_own_share() {
    let dir = crate::scratch::Scratch::reserved("vco-oto-rootless-chain");
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let config = CoreConfig { journal_fence_waits_out_stalls: true, journal, ..Default::default() };
    let mut live = core_of(binance_engine(), vec![], config);
    // a position the child of 3 still reduces after every fill below, so its release is never cut
    let s1 = stop_with_a_held_child(&mut live, 6.0);
    part_fill(&mut live, &s1, 1.0);
    let x = moved(&mut live, 0, &s1, 91_000.0, 270_000);
    part_fill(&mut live, &x, 1.5);
    let n = moved(&mut live, 0, &x, 92_000.0, 270_100);
    let state = journaled_state(live, &dir);

    let booted_dir = crate::scratch::Scratch::reserved("vco-oto-rootless-chain-booted");
    let b = booted_from(&state, binance_engine(), Some(&booted_dir));
    let again = journaled_state(b, &booted_dir);
    let rows: Vec<&str> = again.engines[0].registry.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(rows, [x.as_str()], "PREMISE: the middle member alone rides");

    let mut c = booted_from(&again, binance_engine(), None);
    adopted(&mut c, vike_model::OrderStatusReport { qty: 0.5, ..resting(&n) });
    part_fill(&mut c, &n, 0.2);
    canceled(&mut c, &n);
    let own_share = 0.2 * (3.0 / 0.5);
    assert_eq!(child_sent(&c), [own_share], "{s1}: its own 0.2 of 0.5");
}

/// **A late-joining account's restored chain arms the child for its whole chain** (`late_join.rs`'s
/// `restore_joining_engine`): the account waited for its venue at the boot, so its journaled book, the ended stop's
/// record in it, is held until the account joins, and the join files that record under the engine's index. Adopted
/// there, the replacement fills 0.5 more and its rest is cancelled: the child of 3 goes at 1.5, as at a boot.
#[test]
fn a_late_joining_accounts_restored_chain_arms_the_child_for_the_whole_chain() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountNamed, AccountRef};
    let (s1, n, state) = journaled_moved_parent("vco-oto-late-join", binance_engine);
    let config = CoreConfig {
        not_running: vec![vike_execution::ArmingNotRunningView {
            account: AccountNamed::of("binance", AccountLabel::Default),
            tier: None,
            reason: "venue unreachable".to_string(),
            block: Some(vike_model::ArmingBlock::VenueUnreachable),
            refusal_id: None,
        }],
        restored_engines: state.engines.clone(),
        contingencies: state.contingencies.clone(),
        ..CoreConfig::default()
    };
    let ibkr = engine_on(Venue::Ibkr, "AAPL", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(ibkr, vec![], config);
    assert!(c.cold.restored_chain_ends.is_empty(), "PREMISE: its book waits for the account");

    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.apply_account_change(vike_execution::AccountChange::add_engine(1_000.0, binance_engine()), 0);
    let binance = AccountRef { venue: Venue::Binance, label: AccountLabel::Default };
    let at = c.engine_index_for_route_key(binance).expect("the account joined");
    adopted_on(&mut c, at, vike_model::OrderStatusReport { qty: 2.0, ..resting(&n) });
    part_fill(&mut c, &n, 0.5);
    canceled(&mut c, &n);
    let sent = c.engine(at).client.submissions.iter().filter(|r| r.order_client_id == key("x"));
    assert_eq!(sent.map(|r| r.qty).collect::<Vec<_>>(), [1.5], "{s1}: what the chain filled");
}

/// A bracket's stop-loss that has not reached the venue yet (held until the entry fills) is modified in
/// place, and what is modified is its TRIGGER: it used to take the price as a limit price and was
/// released at the trigger it was placed with.
#[test]
fn a_held_bracket_stop_takes_the_new_trigger_and_is_released_with_it() {
    let mut c = binance_core();
    let spec = vike_model::OrderBracket {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    let (entry, stop_loss) = (order_client_ids[0].clone(), order_client_ids[1].clone());
    modify(&mut c, &stop_loss, None, Some(93.0));
    let held = c.held_leg_named(&stop_loss).expect("still held");
    assert_eq!(held.trigger_price, Some(93.0), "the trigger moved");
    assert_eq!(held.price, None, "no limit price appeared on a stop");
    accept(&mut c, &entry);
    for event in fill_events(&entry, "binance", "BTCUSDT.P", 1, 2.0, 100.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    let released = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .find(|r| r.order_client_id == vike_order_sessions::test_support::key(stop_loss.as_str()))
        .expect("the stop-loss was released");
    assert_eq!(released.trigger_price, Some(93.0), "released at the modified trigger");
    assert_eq!(released.price, None);
}

/// A replacement the venue refuses leaves the bracket as it was: the old stop is still the leg, and the
/// refusal is not read as "the protective exit died unfilled".
#[test]
fn a_refused_bracket_stop_replacement_leaves_the_bracket_untouched() {
    let mut c = binance_core();
    let spec = vike_model::OrderBracket {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    let (entry, stop_loss) = (order_client_ids[0].clone(), order_client_ids[1].clone());
    accept(&mut c, &entry);
    for event in fill_events(&entry, "binance", "BTCUSDT.P", 1, 2.0, 100.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    accept(&mut c, &stop_loss);
    modify(&mut c, &stop_loss, None, Some(96.0));
    let n = replacement(&c, &stop_loss);
    rejected(&mut c, &n);
    c.drive_modifies(11);
    assert!(
        c.book_named(&stop_loss) && !c.book_named(&n),
        "the old stop is still the bracket's leg"
    );
    let dead_exit = crate::runtime::test_support::dead_exit_notes();
    assert!(said_notes(&c, &dead_exit).is_empty(), "no false alarm: {:?}", c.hot.recent);
    assert_eq!(status(&c, &stop_loss), Some(OrderStatus::Accepted));
}

/// A mount's order is replaced through the mount: the route carries the mount and the id its strategy holds for
/// the order, read off the order's own facts (decision 0313), and an order no mount minted is an engine's.
#[test]
fn the_route_of_a_mounts_order_carries_the_id_it_is_filed_under() {
    use crate::runtime::apply::modify::ModifyRoute;
    let mut c = binance_core();
    c.file_id_named(3, sid(7), "c-9");
    match c.modify_route_of(key("c-9")) {
        ModifyRoute::Mount { index, id, rebalance } => {
            assert_eq!((index, id, rebalance), (3, Some(sid(7)), None));
        }
        other => panic!("expected a mount route, got {other:?}"),
    }
    // minted by a mount but by no placing verb: still the mount's, with no id to move
    c.set_mount_of_name(&oid("c-10"), 2);
    assert!(matches!(
        c.modify_route_of(key("c-10")),
        ModifyRoute::Mount { index: 2, id: None, rebalance: None }
    ));
    assert!(matches!(c.modify_route_of(key("operators-own")), ModifyRoute::Engine));
}

// ---- cancel-first: a limit order on a venue with no modify --------------------------------------

/// REPLACE-OK. The old limit is cancelled first; only when the venue says it is gone is the new one
/// placed, and the words say the place in the queue is lost.
#[test]
fn a_limit_is_cancelled_first_and_placed_when_the_old_one_is_gone() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));

    assert_eq!(c.hot.engine.client.cancels, vec![l1.clone()], "cancel first");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing placed yet");
    let begun = NoteCoreOrder::ModifyBegunLimit {
        root: l1.clone(),
        price: NoteCoreFigure::Set { value: 0.45 },
        qty: 2.0,
        mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode::CancelThenNewLimit,
    };
    let notes = told(&mut c, &[NoteCoreOrderId::ModifyBegunLimit.word()]);
    assert_eq!(notes, [begun.error_code()], "it LOSES ITS PLACE IN THE QUEUE: {:?}", c.hot.recent);

    c.drive_modifies(11); // the cancel is not confirmed: still nothing placed
    assert_eq!(c.hot.engine.client.submissions.len(), 1);

    canceled(&mut c, &l1);
    c.drive_modifies(12);
    assert_eq!(c.hot.engine.client.submissions.len(), 2);
    let new = c.hot.engine.client.submissions[1].clone();
    assert_eq!(new.price, Some(0.45));
    assert_eq!(new.qty, 2.0, "the same size");
    assert_ne!(new.order_client_id, vike_order_sessions::test_support::key(l1.as_str()));

    accept(&mut c, &vike_order_sessions::test_support::name(new.order_client_id));
    c.drive_modifies(13);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(
        c.hot.engine.registry[&new.order_client_id].replaces.as_ref(),
        Some(&vike_order_sessions::test_support::key(l1.as_str()))
    );
    let new = vike_order_sessions::test_support::name(new.order_client_id);
    let notes = told(&mut c, &[NoteCoreOrderId::ModifyReplaced.word()]);
    assert!(notes.contains(&replaced(&l1, &l1, &new)), "{:?}", c.hot.recent);
}

/// An operator's order through the core's one door for it (`dispatch`'s `Command::Order` arm), at a core clock of `at`.
fn enter_at(c: &mut Core, at: i64, req: Box<OrderRequest>) {
    c.hot.config.clock = Box::new(move || at);
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(req))));
}

/// THE ORDER'S BIRTH IS THE CORE'S CLOCK (the operator's entry stamp, `CoreThread::enter_operator_order`, T2): whatever
/// the sender stamped, an unstamped `0` or a SECONDS clock, the venue gets the core's `now`, which a paper book anchors
/// a `day` order on; and a modify's replacement, placed an hour later, is stamped at its placement, so the events its
/// venue dates by the stamp carry their own time (its day stays its chain's:
/// [`a_replacements_day_is_its_chains_in_the_day_sweep`]).
#[test]
fn an_order_is_stamped_at_the_cores_clock_and_its_replacement_at_its_placement() {
    let born = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000; // a Friday, 20:00 UTC
    let mut c = polymarket_core();
    enter_at(&mut c, born, limit("polymarket", "TOKEN", 0.40));
    let seconds =
        Box::new(OrderRequest { timestamp: born / 1_000, ..*limit("polymarket", "TOKEN", 0.30) });
    enter_at(&mut c, born + 1, seconds);
    let stamps: Vec<i64> = c.hot.engine.client.submissions.iter().map(|r| r.timestamp).collect();
    assert_eq!(stamps, vec![born, born + 1], "the sender's stamps are replaced");
    let l2 =
        vike_order_sessions::test_support::name(c.hot.engine.client.submissions[1].order_client_id);

    accept(&mut c, &l2);
    let later = born + 3_600_000;
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(l2.as_str()),
            new_qty: None,
            new_price: Some(0.35),
            new_trigger_price: None,
        },
        later,
    );
    canceled(&mut c, &l2);
    c.drive_modifies(later + 1);
    let placed = c.hot.engine.client.submissions.last().expect("the replacement was placed");
    assert_ne!(placed.order_client_id, vike_order_sessions::test_support::key(l2.as_str()));
    assert_eq!(
        (placed.price, placed.timestamp),
        (Some(0.35), later + 1),
        "stamped at its placement, once the old order's cancel landed"
    );
}

/// A NEW-FIRST replacement is stamped at its placement too (`place_replacement`): a reduce-only stop on binance, placed
/// through the operator's door, moved an hour later, goes out again stamped at the modify.
#[test]
fn a_new_first_replacement_is_stamped_at_its_placement() {
    let born = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000;
    let mut c = binance_core();
    enter_at(&mut c, born, stop("binance", "BTCUSDT.P", true));
    let s1 =
        vike_order_sessions::test_support::name(c.hot.engine.client.submissions[0].order_client_id);
    accept(&mut c, &s1);
    let later = born + 3_600_000;
    let modify = OrderIntent::Modify {
        order_client_id: key(s1.as_str()),
        new_qty: None,
        new_price: Some(91_000.0),
        new_trigger_price: None,
    };
    c.apply_intent(modify, later);
    let sent: Vec<(Option<f64>, i64)> =
        c.hot.engine.client.submissions.iter().map(|r| (r.trigger_price, r.timestamp)).collect();
    assert_eq!(sent, [(Some(90_000.0), born), (Some(91_000.0), later)], "{:?}", c.hot.recent);
}

/// The entry stamp reaches every leg of an operator's BATCH (`stamp_at_entry`'s `SubmitBatch` arm): each is born at the
/// core's `now`, whatever its sender wrote.
#[test]
fn every_leg_of_an_operators_batch_is_stamped_at_the_cores_clock() {
    let born = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000;
    let mut c = polymarket_core();
    let leg = |id: &str, timestamp: i64| OrderRequest {
        order_client_id: key(id),
        timestamp,
        ..*limit("polymarket", "TOKEN", 0.40)
    };
    c.hot.config.clock = Box::new(move || born);
    let batch = OrderIntent::SubmitBatch(vec![leg("b1", born / 1_000), leg("b2", 0)]);
    c.dispatch(Ingest::Command(Command::Order(batch)));
    let stamps: Vec<i64> = c.hot.engine.client.submissions.iter().map(|r| r.timestamp).collect();
    assert_eq!(stamps, [born, born], "{:?}", c.hot.recent);
}

/// **A replacement's DAY is its chain's in the core's day sweep** (`sweep_gtd_expiry`, T2: a modify does not move an
/// order's day): a `day` limit born Friday 20:00, ended, and its replacement placed Saturday 01:00 (the lineage a
/// cancel-then-new writes, `OrderRecord::replaces` naming the root on both) is cancelled by a Saturday sweep, its day
/// counted from its root's creation; a `day` limit simply placed Saturday 01:00 is left resting.
#[test]
fn a_replacements_day_is_its_chains_in_the_day_sweep() {
    let friday = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000;
    let saturday = friday + 5 * 3_600_000;
    let day_limit = |price: f64| {
        Box::new(OrderRequest {
            time_in_force: vike_model::TimeInForce::Day,
            ..*limit("deribit", "X", price)
        })
    };
    let mut c = core_on(Venue::Deribit, "X");
    let root = c.apply_intent(OrderIntent::Submit(day_limit(100.0)), friday).remove(0);
    accept(&mut c, &root);
    canceled(&mut c, &root);
    let replacement = c.apply_intent(OrderIntent::Submit(day_limit(101.0)), saturday).remove(0);
    accept(&mut c, &replacement);
    let plain = c.apply_intent(OrderIntent::Submit(day_limit(99.0)), saturday).remove(0);
    accept(&mut c, &plain);
    for member in [&root, &replacement] {
        c.hot.engine.registry.get_mut(&key(member.as_str())).expect("registered").replaces =
            Some(key(root.as_str()));
    }
    c.sweep_gtd_expiry(saturday + 3_600_000);
    assert_eq!(
        c.hot.engine.client.cancels,
        [replacement.to_string()],
        "the replacement's day ended with its root's; the plain order's goes on"
    );
}

/// **The GTD sweep walks the book only when a deadline is due or a registry moved** (`CoreCold::gtd_next`, the owner's
/// «are you checking it on every bar?», 2026-12-22), and decides exactly what a walk at every tick decided: the
/// nearest deadline is the earliest live order's; once that order is cancelled, the walk its deadline brings sends
/// nothing and moves it to the next (an order that leaves its registry moves no write count, so the kept nearest is
/// only ever early); a later order due sooner lowers it; each is cancelled exactly at its deadline, once. (Sent
/// through the engine, as the sweep's other tests do: deribit's row refuses `gtd` at the core's preflight, which this
/// sweep is the managed twin of.)
#[test]
fn the_gtd_sweeps_nearest_deadline_follows_the_book() {
    let mut c = core_on(Venue::Deribit, "X");
    let place = |c: &mut Core, id: &str, deadline: i64, now: i64| {
        let request = OrderRequest {
            order_client_id: key(id),
            time_in_force: vike_model::TimeInForce::Gtd,
            gtd_expiry: Some(deadline),
            ..*limit("deribit", "X", 100.0)
        };
        c.hot.engine.submit_order(&request, now, &mut vike_execution::EventBusOutbox::default());
        accept(c, &OrderClientId::from(id));
    };
    place(&mut c, "early", 2_000, 0);
    place(&mut c, "late", 5_000, 0);
    c.sweep_gtd_expiry(1_000);
    assert_eq!(c.cold.gtd_next, 2_000, "the earliest live order's");
    canceled(&mut c, &OrderClientId::from("early"));
    c.sweep_gtd_expiry(2_000);
    assert!(c.hot.engine.client.cancels.is_empty(), "a cancelled order is not swept");
    assert_eq!(c.cold.gtd_next, 5_000, "the earliest cancelled: the next");
    place(&mut c, "soon", 3_000, 2_100);
    c.sweep_gtd_expiry(2_999);
    assert!(c.hot.engine.client.cancels.is_empty(), "nothing is due before the nearest");
    assert_eq!(c.cold.gtd_next, 3_000, "a later order due sooner lowers it");
    c.sweep_gtd_expiry(3_000);
    assert_eq!(c.hot.engine.client.cancels, ["soon"], "cancelled exactly at its deadline");
    c.sweep_gtd_expiry(4_999);
    c.sweep_gtd_expiry(5_000);
    assert_eq!(c.hot.engine.client.cancels, ["soon", "late"], "each once");
}

/// A fill that beat the cancel: the order is done, nothing is placed twice, the words say it filled.
#[test]
fn a_limit_that_fills_before_its_cancel_lands_is_not_placed_again() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    for event in fill_events(&l1, "polymarket", "TOKEN", 1, 2.0, 0.40).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing was placed");
    let filled = RefusalExecutionOrder::ModifyOldFilled { old: l1.as_str().into() };
    assert_eq!(told(&mut c, &ended(&FILLED)), [filled.error_code()], "{:?}", c.hot.recent);
}

/// REPLACE-NEW-REJECTED, cancel-first: the old order IS gone and the words say so in capitals.
#[test]
fn a_refused_new_limit_after_the_cancel_says_the_order_is_gone() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    canceled(&mut c, &l1);
    c.drive_modifies(11);
    let n = replacement(&c, &l1);
    rejected(&mut c, &n);
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty());
    let words = told(&mut c, &ended(&GONE));
    assert!(!words.is_empty(), "{:?}", c.hot.recent);
    assert_eq!(texts(&words[0])[..3], [l1.to_string(), "the venue".to_string(), n.to_string()]);
    assert_eq!(refusal_of(&c, &n), vike_model::RefusalOrder::VenueRefused.checked_error());
}

/// The same replacement refused TYPED (its `error` alone, as every producer and the lease's relay send it): the
/// modify's refusal carries that error inside its own (`ModifyEnd::refusal`), alone, and a screen says it in the words
/// an untyped refusal always had, `(<its words>)`; the replacement's row keeps its own error.
#[test]
fn a_typed_refusal_of_the_new_limit_is_said_in_the_old_words() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    canceled(&mut c, &l1);
    c.drive_modifies(11);
    let n = replacement(&c, &l1);
    let error =
        vike_execution::execution_engine::RefusalExecutionOrder::JournalCannotWrite.error_code();
    let key = vike_order_sessions::test_support::key(n.as_str());
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id: key,
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key,
        timestamp: 0,
        error: Some(vike_errors::NestedError::new(error)),
    })));
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty());
    assert!(!told(&mut c, &refused_replacement()).is_empty(), "{:?}", c.hot.recent);
    assert_eq!(
        c.hot.engine.rejection(&key).map(vike_errors::KeptError::code),
        Some(error),
        "the refusal is the replacement's row"
    );
    // the modify's refusal, as a screen renders its typed twin (noted when the delivered events drain, as `handle` does)
    c.drain_delivered();
    let twin = c
        .cold
        .recent_notes
        .iter()
        .rev()
        .find_map(|t| match &t.line {
            vike_execution::RecentLine::Order {
                kind: vike_model::events::EventKind::OrderModifyRejected,
                error,
                ..
            } => Some(error.clone()),
            _ => None,
        })
        .expect("the modify's refusal has a twin");
    let inner = vike_execution::testing::said(Some(&error), "");
    let old = format!(
        "the old order {l1} was cancelled but the venue REFUSED the replacement {n} ({inner}): the order \
         is GONE, place it again"
    );
    assert_eq!(
        vike_execution::testing::said(twin.as_deref().map(|kept| kept.code()).as_ref(), ""),
        old
    );
}

/// Every order event a mount hears.
type Heard = std::sync::Arc<std::sync::Mutex<Vec<vike_model::OrderEvent>>>;

/// A core of one `RecordingClient` engine on `venue`/`symbol` with ONE mount there that records every order event it
/// hears, its events collected as `spawn` collects a mounted core's.
fn mounted_core(venue: Venue, symbol: &str) -> (Core, Heard) {
    mounted_core_as(venue, symbol, None)
}

/// [`mounted_core`], its mount named by `controller_id` (an unmount names it).
fn mounted_core_as(venue: Venue, symbol: &str, controller_id: Option<&str>) -> (Core, Heard) {
    let (mount, heard) = ears_mount(venue, symbol, controller_id);
    let config = CoreConfig { strategy: Some(mount), ..CoreConfig::default() };
    let mut c = core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        vec![],
        config,
    );
    c.hot.engine.collect_applied_fills = true;
    (c, heard)
}

/// A mount on `venue`/`symbol` named by `controller_id`, whose strategy records every order event it hears.
fn ears_mount(venue: Venue, symbol: &str, controller_id: Option<&str>) -> (crate::Mount, Heard) {
    struct Ears(Heard);
    impl vike_model::Strategy<crate::runtime::LiveBroker<'_>> for Ears {
        fn on_order_event(
            &mut self,
            _: &mut crate::runtime::LiveBroker,
            e: &vike_model::OrderEvent,
        ) {
            self.0.lock().unwrap().push(*e);
        }
    }
    let heard = Heard::default();
    let ears = Box::new(Ears(std::sync::Arc::clone(&heard)));
    let mount = crate::testkit::mount_of(venue, symbol, "1m", ears);
    (crate::Mount { controller_id: controller_id.map(Into::into), ..mount }, heard)
}

/// The id `n` (decision 0313).
fn sid(n: u64) -> vike_model::OrderStrategyId {
    vike_model::OrderStrategyId::new(n).expect("an id is above zero")
}

/// Files `order_client_id` under mount 0's id `n`, as a strategy's placed submit files it; the id.
fn file_id(c: &mut Core, n: u64, order_client_id: &OrderClientId) -> vike_model::OrderStrategyId {
    c.file_id_named(0, sid(n), order_client_id.as_str());
    c.set_mount_of_name(order_client_id, 0);
    sid(n)
}

fn taken(heard: &Heard) -> Vec<vike_model::OrderEvent> {
    std::mem::take(&mut *heard.lock().unwrap())
}

fn is_modify_refusal(e: &vike_model::OrderEvent) -> bool {
    matches!(
        e.kind,
        vike_model::OrderEventKind::ModifyDenied { .. }
            | vike_model::OrderEventKind::ModifyRejected { .. }
    )
}

/// A mount's cancel-first replacement our risk gate refuses (`OverMaxNotional`) ENDS the modify at once: the mount
/// hears the typed refusal in the same drain, under the id it placed the order by (`place_replacement` files the
/// id under the replacement, which the engine's refusal is stamped from at delivery), hears no modify refusal
/// about the gone order (`ModifyDenied` would say it keeps its terms), and no place timeout fires later to report a
/// silent venue (decision 0305, verdict 7; 0303: never a silent loss).
#[test]
fn a_replacement_the_gate_refuses_ends_the_modify_at_once_heard_typed_under_its_id() {
    let (mut c, heard) = mounted_core(Venue::Polymarket, "TOKEN");
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    let bid = file_id(&mut c, 1, &l1);
    modify(&mut c, &l1, None, Some(0.45));
    canceled(&mut c, &l1);
    // the gate moved while the cancel was in flight: the replacement is refused when it is placed
    c.hot.engine.gate =
        RiskGate::new(RiskLimits { max_notional_per_order: Some(0.1), ..RiskLimits::new() });
    c.drive_modifies(11);
    // it ENDS in this pass, refused in words: never left waiting for an answer no venue will give
    assert!(c.cold.modifies.is_empty(), "the modify ended with the refusal");
    // ...in words that name OUR gate as the judge, with the denial's id, never the venue
    let words = told(&mut c, &refused_replacement());
    let named = |code: &vike_errors::ErrorCode, text: &str| texts(code).iter().any(|t| t == text);
    assert!(
        words
            .iter()
            .any(|w| named(w, "our risk gate") && named(w, " [order.risk.over_max_notional]")),
        "{words:?}"
    );
    assert!(!words.iter().any(|w| named(w, "the venue")), "{words:?}");
    c.dispatch_applied_fills();
    let first = taken(&heard);
    assert!(
        first.iter().any(|e| e.order_strategy_id == Some(bid)
            && matches!(e.kind, vike_model::OrderEventKind::Denied { denial, .. }
                if denial == vike_model::RefusalOrderDenial::OverMaxNotional)),
        "{first:?}"
    );
    assert!(!first.iter().any(is_modify_refusal), "the order is gone, not kept: {first:?}");
    // ...and nothing fires later: no place timeout reporting a silent venue, no second word to the mount
    c.drive_modifies(11 + PLACE_WAIT_MS + 1);
    c.dispatch_applied_fills();
    let silent = ended(&[RId::ModifyReplacementSilent, RId::ModifyReplacementSilentGone]);
    assert!(told(&mut c, &silent).is_empty(), "{:?}", c.hot.recent);
    assert!(taken(&heard).is_empty());
}

/// **A replacement whose `gtd` lifetime ended before it is placed EXPIRES instead of resting** (review round 14): a
/// cancel-first move of a `gtd` limit whose cancel lands past its expiry. The replacement keeps the old order's
/// expiry and goes through the one expiry law a held order's release does (`lower_submit`'s
/// `time_in_force_expired`): it is not sent, its refusal names the expiry, and the modify ends in the words of a
/// replacement refused after the old order was cancelled.
#[test]
fn a_replacement_past_its_gtd_expiry_is_not_placed_and_the_modify_ends() {
    let mut c = polymarket_core();
    let mut gtd = limit("polymarket", "TOKEN", 0.40);
    (gtd.time_in_force, gtd.gtd_expiry) = (vike_model::TimeInForce::Gtd, Some(20));
    let l1 = place(&mut c, gtd);
    modify(&mut c, &l1, None, Some(0.45));
    canceled(&mut c, &l1);
    let placed = c.hot.engine.client.submissions.len();
    c.drive_modifies(30);
    c.drive_modifies(31);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        placed,
        "the expired replacement is not sent"
    );
    assert!(c.cold.modifies.is_empty(), "the modify ended");
    let gone = told(&mut c, &ended(&GONE));
    assert_eq!(gone.len(), 1, "the order is gone, said once: {:?}", c.hot.recent);
    let expiry = crate::runtime::refusals::RefusalCoreOrderId::ExpiredBeforeRelease;
    let expired = crate::runtime::test_support::word_id(expiry.word());
    let rejected = twin_errors(&c, vike_model::events::EventKind::OrderRejected);
    let named = rejected.iter().flatten().filter(|e| e.id == expired);
    assert_eq!(named.count(), 1, "EXPIRED_BEFORE_RELEASE: gtd_expiry=20: {rejected:?}");
}

/// A NEW-FIRST replacement our risk gate refuses at its placement (the throttle: a modify's check takes no slot, the
/// placement does) ends the modify at once: the old stop STANDS, its id names it again, and the mount hears
/// `ModifyDenied` with the typed denial under its id (decision 0305, verdict 7).
#[test]
fn a_new_first_replacement_the_gate_refuses_is_heard_modify_denied_typed() {
    let (mut c, heard) = mounted_core(Venue::Binance, "BTCUSDT.P");
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    let guard = file_id(&mut c, 1, &s1);
    let throttle =
        RiskLimits { max_orders_per_window: Some(1), window_ms: 60_000, ..RiskLimits::new() };
    c.hot.engine.gate = RiskGate::new(throttle);
    c.hot.engine.gate.set_throttle_times(vec![9]); // the window is full
    modify(&mut c, &s1, None, Some(91_000.0));
    assert!(c.cold.modifies.is_empty(), "ended at once");
    assert_eq!(status(&c, &s1), Some(OrderStatus::Accepted), "the old stop stands");
    assert_eq!(c.id_named(0, guard).as_deref(), Some(s1.as_str()), "its id names it again");
    let words = told(&mut c, &refused_replacement());
    assert!(words.iter().any(|w| texts(w).iter().any(|t| t == "our risk gate")), "{words:?}");
    c.dispatch_applied_fills();
    let heard = taken(&heard);
    assert!(
        heard.iter().any(|e| e.order_strategy_id == Some(guard)
            && matches!(e.kind, vike_model::OrderEventKind::ModifyDenied { denial, .. }
                if denial == vike_model::RefusalOrderDenial::RateLimited)),
        "{heard:?}"
    );
}

/// A modify the node refuses before any gate (it names neither a quantity nor a price) is heard `ModifyRejected` on
/// the order, under its id: non-terminal, the order keeps its terms (decision 0305, verdict 7).
#[test]
fn a_modify_refused_in_words_is_heard_modify_rejected_under_its_id() {
    let (mut c, heard) = mounted_core(Venue::Polymarket, "TOKEN");
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    let bid = file_id(&mut c, 1, &l1);
    modify(&mut c, &l1, None, None);
    c.dispatch_applied_fills();
    let heard = taken(&heard);
    assert!(
        heard.iter().any(|e| e.order_strategy_id == Some(bid)
            && matches!(e.kind, vike_model::OrderEventKind::ModifyRejected { .. })),
        "{heard:?}"
    );
    assert_eq!(status(&c, &l1), Some(OrderStatus::Accepted), "it keeps its terms");
}

/// **A strategy's modify whose id names no order the core holds is heard `ModifyDenied`, `NoSuchOrder`, under its
/// id** (decisions 0303 and 0305 verdict 7; bybit#DEMO 2026-11-25: the maker re-priced a bid that had filled while
/// the node was down, and every modify vanished). Both shapes: an id no order was filed under (`ghost`, 1), and an
/// id filed under an order no registry holds (`stale`, 2). The id of a live order (`bid`, 3) takes the modify path
/// as before. The simulator answers its unknown id in the same words, the parity half:
/// `crates/vike-simulator/tests/laws/order_broker_law.rs`'s `a_modify_of_an_id_naming_no_order_is_heard_denied`.
#[test]
fn a_strategy_modify_naming_no_order_is_heard_modify_denied_no_such_order() {
    struct Reprices(Heard);
    impl vike_model::Strategy<crate::runtime::LiveBroker<'_>> for Reprices {
        fn on_feed_status(
            &mut self,
            b: &mut crate::runtime::LiveBroker,
            _: vike_model::FeedStatus,
        ) {
            for id in [1, 2, 3] {
                vike_model::OrderBroker::modify(b, sid(id), None, Some(0.45), None);
            }
        }
        fn on_order_event(
            &mut self,
            _: &mut crate::runtime::LiveBroker,
            e: &vike_model::OrderEvent,
        ) {
            self.0.lock().unwrap().push(*e);
        }
    }
    let heard = Heard::default();
    let mount = crate::testkit::mount_of(
        vike_model::Venue::Polymarket,
        "TOKEN",
        "1m",
        Box::new(Reprices(std::sync::Arc::clone(&heard))),
    );
    let config = CoreConfig { strategy: Some(mount), ..CoreConfig::default() };
    let mut c = core_of(
        engine_on(Venue::Polymarket, "TOKEN", RecordingClient::<OrderSessions>::default()),
        vec![],
        config,
    );
    c.hot.engine.collect_applied_fills = true;
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    let (ghost, stale) = (sid(1), file_id(&mut c, 2, &oid("an-order-no-registry-holds")));
    file_id(&mut c, 3, &l1);

    c.drive_strategy_feed_status(
        vike_model::Venue::Polymarket,
        "TOKEN".into(),
        vike_model::FeedStatus::Live,
    );
    c.dispatch_applied_fills();

    let denial = vike_model::RefusalOrderDenial::NoSuchOrder;
    let kind = vike_model::OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let denied: Vec<Option<vike_model::OrderStrategyId>> =
        taken(&heard).into_iter().filter(|e| e.kind == kind).map(|e| e.order_strategy_id).collect();
    assert_eq!(denied, [Some(ghost), Some(stale)], "each heard once, under its own id");
    assert_eq!(
        c.cold.modifies.len(),
        1,
        "the live order's modify took its path: {:?}",
        c.hot.recent
    );
}

/// REPLACE-CANCEL-LATE, cancel-first: the cancel is slow. The order is placed anyway when the cancel
/// finally lands; before that, nothing is placed and the modify says it is still waiting.
#[test]
fn a_slow_cancel_still_places_the_new_limit_when_it_lands() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    c.drive_modifies(10 + CANCEL_WAIT_MS + 1);
    assert_eq!(c.cold.modifies.len(), 1, "still waiting for the venue");
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    let waiting = NoteCoreOrder::ModifyCancelUnconfirmedYet { root: l1.clone(), old: l1.clone() };
    let notes = told(&mut c, &[NoteCoreOrderId::ModifyCancelUnconfirmedYet.word()]);
    assert_eq!(notes, [waiting.error_code()], "not confirmed yet: {:?}", c.hot.recent);
    canceled(&mut c, &l1);
    c.drive_modifies(10 + CANCEL_WAIT_MS + 2);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "placed when the cancel landed");
}

/// VENUE-DOWN MID-REPLACE, cancel-first: the cancel landed, the new limit is never answered. Reported,
/// not retried (a second copy is the thing that must not happen).
#[test]
fn a_silent_venue_after_the_cancel_is_reported_and_not_retried() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    canceled(&mut c, &l1);
    c.drive_modifies(11);
    c.drive_modifies(11 + PLACE_WAIT_MS + 1);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "one replacement, never a second");
    let silent = told(&mut c, &[RId::ModifyReplacementSilentGone.word()]);
    assert!(!silent.is_empty(), "check the open orders: {:?}", c.hot.recent);
}

/// The operator cancels a limit while it is being moved: it is not placed again.
#[test]
fn cancelling_a_limit_during_its_modify_places_nothing() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    c.apply_intent(OrderIntent::Cancel(key(l1.as_str())), 11);
    canceled(&mut c, &l1);
    c.drive_modifies(12);
    assert!(c.cold.modifies.is_empty());
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "nothing was placed after the operator's cancel"
    );
}

/// A cancel-first modify of a bracket's leg would break the group's link, so it is refused in words.
#[test]
fn a_bracket_limit_exit_on_a_venue_with_no_modify_is_refused_in_words() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    // a recorded leg of a contingency group (a bracket's take-profit looks like this to the book)
    let (leg, x) = (c.numbered(&l1), c.numbered("x"));
    c.cold.contingency.with(&mut c.rare, |b| b.insert(leg, None, None, vec![x]));
    modify(&mut c, &l1, None, Some(0.45));
    assert!(c.cold.modifies.is_empty() && c.hot.engine.client.cancels.is_empty());
    let leg = crate::runtime::refusals::RefusalCoreOrderId::ModifyBracketLeg.word();
    assert!(!told(&mut c, &[leg]).is_empty(), "a leg of a bracket: {:?}", c.hot.recent);
}

/// A stop the NODE holds (the venue rests none) is named by its arm id and has no order in the registry:
/// a modify of it used to vanish without a word. It is refused, saying how to move it.
#[test]
fn a_modify_of_a_core_held_stop_is_refused_in_words_not_swallowed() {
    let mut c = polymarket_core();
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: vike_model::Venue::Polymarket,
            symbol: "TOKEN".into(),
            side: -1,
            qty: 2.0,
            order_type: vike_model::OrderType::Stop,
            trigger_price: Some(0.30),
            reduce_only: true,
            ..Default::default()
        })),
        0,
    );
    let arm_id = c.armed_ids().into_iter().next().expect("the stop was armed by the core");
    modify(&mut c, &oid(&arm_id), None, Some(0.25));
    let held = RefusalCoreOrder::ModifyCoreHeldStop { id: arm_id.clone() };
    assert_eq!(told(&mut c, &[held.id().word()]), [held.error_code()], "{:?}", c.hot.recent);
    assert!(c.hot.engine.client.modifies.is_empty() && c.cold.modifies.is_empty());
    assert!(c.arm_route(&arm_id).is_some(), "the stop is still armed");
}

/// A modify naming neither a quantity nor a price is refused in words, on a cancel-then-new venue.
#[test]
fn a_modify_that_names_nothing_is_refused_in_words() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, None);
    assert!(c.cold.modifies.is_empty() && c.hot.engine.client.cancels.is_empty());
    let nothing = RefusalCoreOrder::ModifyNamesNothing;
    assert_eq!(told(&mut c, &[nothing.id().word()]), [nothing.error_code()], "{:?}", c.hot.recent);
}

/// The new order is judged by the RiskGate like any modify: a veto is a non-terminal refusal and the
/// old order is never cancelled.
#[test]
fn a_replacement_the_gate_vetoes_leaves_the_old_order_alone() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    c.hot.engine.gate =
        RiskGate::new(RiskLimits { max_notional_per_order: Some(1.0), ..RiskLimits::new() });
    modify(&mut c, &l1, Some(1000.0), None);
    assert!(c.cold.modifies.is_empty());
    assert!(c.hot.engine.client.cancels.is_empty(), "a vetoed modify cancels nothing");
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    assert_eq!(status(&c, &l1), Some(OrderStatus::Accepted));
}

// ---- cancel-first: a replacement sized when it is placed ------------------------------------------

/// A long of 8 on binance's `BTCUSDT.P`.
fn long_8(c: &mut Core) {
    let long = (
        vike_model::InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
        vike_model::events::PositionSide::Both,
    );
    let entry =
        vike_execution::PositionEntry { size: 8.0, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(long, entry);
}

/// An UNFLAGGED take-profit sell of 8 on binance's `BTCUSDT.P`, trigger 91 000, limit 90 900: binance moves no
/// take-profit in place (`NO_NATIVE_KIND`), and an unflagged order is replaced CANCEL-FIRST.
fn take_profit_sell_8() -> Box<OrderRequest> {
    Box::new(OrderRequest {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: -1,
        qty: 8.0,
        order_type: vike_model::OrderType::TakeProfit,
        trigger_price: Some(91_000.0),
        price: Some(90_900.0),
        ..Default::default()
    })
}

/// A partial fill of `qty` of the resting sell `id` at 90 900 under its own trade id `tid`: `[Fill, OrderPartiallyFilled]`.
fn fill_some(c: &mut Core, id: &OrderClientId, qty: f64, tid: &str) {
    let events = fill_events(id, "binance", "BTCUSDT.P", -1, qty, 90_900.0);
    let Some(Event::Fill(mut fill)) = events.into_iter().nth(2) else { unreachable!("a fill") };
    fill.trade_id = vike_model::events::TradeId::new(tid).expect("a trade id");
    c.dispatch(Ingest::Event(Event::Fill(fill.clone())));
    c.dispatch(Ingest::Event(Event::OrderPartiallyFilled(
        vike_model::events::OrderPartiallyFilled {
            order_client_id: fill.order_client_id,
            fill,
            timestamp: 0,
        },
    )));
}

/// **A cancel-first replacement is placed at what the modify asked for LESS every fill the old order took during its
/// cancel** (`left_to_place`; it used to be placed as planned). Over a long of 8, binance's unflagged take-profit
/// sell of 8 fills 3 and is re-priced: the plan is the plain limit sell of the 5 left. 2 more fill before the cancel
/// lands. Placed at the planned 5 it closed 3 + 2 + 5 = 10 of the long 8, SHORT 2; it goes at 3, flat.
#[test]
fn a_cancel_first_replacement_is_placed_less_what_filled_during_its_cancel() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    assert_eq!(c.hot.engine.client.cancels, vec![tp.clone()], "PREMISE: cancel-first");
    fill_some(&mut c, &tp, 2.0, "t2");
    canceled(&mut c, &tp);
    c.drive_modifies(11);
    let new = replacement(&c, &tp);
    let placed = c.hot.engine.client.submissions.last().expect("placed");
    assert_eq!(placed.order_client_id, vike_order_sessions::test_support::key(new.as_str()));
    assert_eq!(
        (placed.order_type.clone(), placed.price, placed.side, placed.qty),
        (vike_model::OrderType::Limit, Some(90_800.0), -1, 3.0),
        "the plain limit it released, at the 3 the long still holds"
    );
}

/// **The gate judges the size PLACED, not the planned one.** As above, and our gate's order notional moves while the
/// cancel is in flight to 4 lots at the new limit: the planned 5 it would refuse (the order GONE), the 3 left it
/// admits.
#[test]
fn a_cancel_first_replacement_is_judged_by_the_gate_at_the_size_placed() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    fill_some(&mut c, &tp, 2.0, "t2");
    canceled(&mut c, &tp);
    let cap = RiskLimits { max_notional_per_order: Some(4.0 * 90_800.0), ..RiskLimits::new() };
    c.hot.engine.gate = RiskGate::new(cap);
    c.drive_modifies(11);
    assert!(told(&mut c, &refused_replacement()).is_empty(), "{:?}", c.hot.recent);
    let new = replacement(&c, &tp);
    assert_eq!(c.hot.engine.client.submissions.last().map(|r| r.qty), Some(3.0), "{new} admitted");
}

/// **A cancel-first modify whose WHOLE remainder filled during its cancel places nothing, and says the order is gone
/// with what filled, typed.** The take-profit of 8 filled 3 and is moved to a fresh 2 (a cancel-replace size,
/// `vike_venues::ModifySemantics`); those 2 fill before the cancel lands. Nothing is placed (2 more would have been
/// past what the modify asked), the operator's line hears the modify end in `ModifyGoneNothingLeft` (5 filled,
/// never "FILLED": the order ended canceled), and the mount that placed it hears the order's own end, its `Canceled`,
/// last (no replacement is accepted after it): nothing vanishes silently. The mount hears no `ModifyRejected` here, as
/// with every cancel-first modify whose old order is already terminal: the registry takes no modify rejection on an
/// ended order.
#[test]
fn a_cancel_first_modify_whose_remainder_filled_in_its_cancel_places_nothing_and_says_gone() {
    let (mut c, heard) = mounted_core(Venue::Binance, "BTCUSDT.P");
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    let id = file_id(&mut c, 1, &tp);
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, Some(2.0), Some(90_800.0));
    fill_some(&mut c, &tp, 2.0, "t2");
    canceled(&mut c, &tp);
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the modify ended");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing was placed: {:?}", c.hot.recent);
    let nothing_left =
        RefusalExecutionOrder::ModifyGoneNothingLeft { old: tp.as_str().into(), filled: 5.0 };
    let words = ended(&[FILLED[0], FILLED[1], RId::ModifyGoneNothingLeft]);
    assert_eq!(told(&mut c, &words), [nothing_left.error_code()], "{:?}", c.hot.recent);
    c.dispatch_applied_fills();
    let heard = taken(&heard);
    assert!(heard.iter().all(|e| e.order_strategy_id == Some(id)), "{heard:?}");
    assert!(
        matches!(heard.last().map(|e| e.kind), Some(vike_model::OrderEventKind::Canceled { .. })),
        "{heard:?}"
    );
    let accepted = heard.iter().filter(|e| matches!(e.kind, vike_model::OrderEventKind::Accepted));
    assert_eq!(accepted.count(), 1, "no replacement: {heard:?}");
}

/// **A fill folded AFTER the venue's `Canceled` in the same batch is not placed again**: the registry drops it (the
/// order is terminal), and the replacement is sized from the final filled quantity the cancel answer states
/// (`OrderCanceled::filled_qty`, binance's `executedQty`). As above: 3 filled, moved, the cancel answer says 5
/// filled, the stream's fill of 2 folds after it. Placed off the registry's 3 it went at 5, SHORT 2; it goes at 3.
#[test]
fn a_fill_after_the_cancel_in_the_same_batch_is_sized_from_the_venues_final_count() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    canceled_stating(&mut c, &tp, Some(5.0));
    fill_some(&mut c, &tp, 2.0, "t2");
    let folded = c.hot.engine.registry.get(&key(tp.as_str())).map(|mo| mo.filled_qty);
    assert_eq!(folded, Some(3.0), "PREMISE: the registry dropped the fill after the Canceled");
    c.drive_modifies(11);
    assert_eq!(
        c.hot.engine.client.submissions.last().map(|r| r.qty),
        Some(3.0),
        "{:?}",
        c.hot.recent
    );
}

/// **binance's shape: the cancel's REST answer lands a batch before the stream's fill.** The replacement is placed at
/// once, sized from the answer's final count, and the late fill changes nothing sent: one replacement, at 3, and the
/// modify ends replaced when it is answered. The residual beside it: a cancel that states NO count (oanda's,
/// polymarket's) is sized from the folded fills alone, so the same late fill is placed again (at 5; the `shortcut:` on
/// `left_to_place`).
#[test]
fn a_fill_a_batch_after_the_cancel_is_sized_from_the_venues_final_count() {
    let run = |stated: Option<f64>| {
        let mut c = binance_core();
        long_8(&mut c);
        let tp = place(&mut c, take_profit_sell_8());
        fill_some(&mut c, &tp, 3.0, "t1");
        modify(&mut c, &tp, None, Some(90_800.0));
        canceled_stating(&mut c, &tp, stated);
        c.drive_modifies(11);
        fill_some(&mut c, &tp, 2.0, "t2");
        let new = replacement(&c, &tp);
        accept(&mut c, &new);
        c.drive_modifies(12);
        assert!(c.cold.modifies.is_empty(), "the modify ended: {:?}", c.hot.recent);
        assert_eq!(c.hot.engine.client.submissions.len(), 2, "one replacement: {:?}", c.hot.recent);
        c.hot.engine.client.submissions.last().map(|r| r.qty)
    };
    assert_eq!(run(Some(5.0)), Some(3.0), "sized from the venue's final count");
    assert_eq!(
        run(None),
        Some(5.0),
        "the residual: no count stated, the late fill is placed again"
    );
}

/// **The read-back of a lost cancel answer sizes the replacement too** (decision 0303; binance's and aster's found
/// `CANCELED` states its `executedQty`): the `DELETE` timed out while the stream lagged, the read-back says CANCELED
/// with 5 filled, the stream's own CANCELED (its `z` 5) folds after it as a repeat, and the 2 late fills after both.
/// Placed off the registry's 3 it went at 5, SHORT 2; it goes at 3, once.
#[test]
fn a_cancel_read_back_stating_the_count_sizes_the_replacement_and_its_repeat_changes_nothing() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    canceled_stating(&mut c, &tp, Some(5.0)); // the read-back's
    canceled_stating(&mut c, &tp, Some(5.0)); // the stream's, a repeat
    fill_some(&mut c, &tp, 2.0, "t2");
    c.drive_modifies(11);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "one replacement: {:?}", c.hot.recent);
    assert_eq!(
        c.hot.engine.client.submissions.last().map(|r| r.qty),
        Some(3.0),
        "{:?}",
        c.hot.recent
    );
}

/// **A reused order client id reads no count an earlier order under it left** (`Engine::forget_filled_at_cancel`, at
/// the modify's start): an operator's `tp-1` is cancelled stating 2 filled and leaves the registry; a second `tp-1`, the
/// take-profit of 8 over a long of 8, is moved cancel-first and its cancel states nothing (it filled nothing). Read
/// with the first one's 2 it went at 6; it goes at the 8 asked.
#[test]
fn a_reused_order_client_id_reads_no_count_an_earlier_order_under_it_left() {
    let mut c = binance_core();
    long_8(&mut c);
    let named = || Box::new(OrderRequest { order_client_id: key("tp-1"), ..*take_profit_sell_8() });
    let first = place(&mut c, named());
    assert_eq!(first.as_str(), "tp-1", "PREMISE: the operator's id");
    canceled_stating(&mut c, &first, Some(2.0));
    assert_eq!(
        c.hot.engine.filled_at_cancel(&key("tp-1")),
        Some(2.0),
        "PREMISE: the first count is kept"
    );
    c.hot.engine.registry.shift_remove(&key("tp-1"));
    let second = place(&mut c, named());
    modify(&mut c, &second, None, Some(90_800.0));
    canceled(&mut c, &second);
    c.drive_modifies(11);
    assert_eq!(
        c.hot.engine.client.submissions.last().map(|r| r.qty),
        Some(8.0),
        "{:?}",
        c.hot.recent
    );
}

/// The symbol's grid in the three tests below: a lot of 0.5 and a minimum quantity of 2.
fn lot_half_min_2(c: &mut Core) {
    let grid = RiskLimits { lot_size: Some(0.5), min_qty: Some(2.0), ..RiskLimits::new() };
    c.hot.engine.gate = RiskGate::new(grid);
}

/// **A remainder under the venue's minimum size that only REDUCES is placed**: the minimum is the gate's law, which
/// lets a pure reduce through below it (`crates/vike-risk/src/tests/halt_and_notional.rs`'s
/// `pure_reduce_dust_flatten_passes_min_quantity_gate`), so the exit keeps its protection. Over a long of 8 the
/// take-profit of 8 fills 3 and is moved (the plan: 5); 3.5 more fill during the cancel. The 1.5 left (3 lots, under
/// the minimum of 2) closes the 1.5 the long still holds: placed at 1.5.
#[test]
fn a_reducing_remainder_under_the_venues_minimum_is_placed_as_the_gate_allows() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    fill_some(&mut c, &tp, 3.5, "t2");
    canceled(&mut c, &tp);
    lot_half_min_2(&mut c);
    c.drive_modifies(11);
    assert!(told(&mut c, &refused_replacement()).is_empty(), "{:?}", c.hot.recent);
    let new = replacement(&c, &tp);
    let placed = c.hot.engine.client.submissions.last().map(|r| (r.order_client_id, r.qty));
    assert_eq!(placed, Some((key(new.as_str()), 1.5)), "{:?}", c.hot.recent);
}

/// **A remainder under the venue's minimum size that does NOT reduce is the gate's to refuse**, with the gate's own
/// code, on the refused-replacement path: the operator hears our gate's `below_min_qty`, and the mount the
/// replacement's `Denied` under its id. As above with no long: the take-profit's fills open a short, so the 1.5 left
/// adds to it.
#[test]
fn a_remainder_under_the_venues_minimum_that_opens_is_refused_by_the_gate() {
    let (mut c, heard) = mounted_core(Venue::Binance, "BTCUSDT.P");
    let tp = place(&mut c, take_profit_sell_8());
    let id = file_id(&mut c, 1, &tp);
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    fill_some(&mut c, &tp, 3.5, "t2");
    canceled(&mut c, &tp);
    lot_half_min_2(&mut c);
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the modify ended with the refusal");
    let words = told(&mut c, &refused_replacement());
    let named = |code: &vike_errors::ErrorCode, text: &str| texts(code).iter().any(|t| t == text);
    assert!(
        words.iter().any(|w| named(w, "our risk gate") && named(w, " [order.risk.below_min_qty]")),
        "{words:?} {:?}",
        c.hot.recent
    );
    c.dispatch_applied_fills();
    let heard = taken(&heard);
    assert!(
        heard.iter().any(|e| e.order_strategy_id == Some(id)
            && matches!(e.kind, vike_model::OrderEventKind::Denied { denial, .. }
                if denial == vike_model::RefusalOrderDenial::BelowMinQty)),
        "{heard:?}"
    );
}

/// **A remainder that floors to no whole lot places nothing** (`NothingLeft`): the lot floor is sizing, not a gate.
/// As above, over a long of 8, with 4.7 more filled during the cancel: the 0.3 left is under one lot of 0.5.
#[test]
fn a_remainder_under_one_lot_places_nothing() {
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    fill_some(&mut c, &tp, 3.0, "t1");
    modify(&mut c, &tp, None, Some(90_800.0));
    fill_some(&mut c, &tp, 4.7, "t2");
    canceled(&mut c, &tp);
    lot_half_min_2(&mut c);
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the modify ended");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing was placed: {:?}", c.hot.recent);
    let nothing_left =
        RefusalExecutionOrder::ModifyGoneNothingLeft { old: tp.as_str().into(), filled: 7.7 };
    let words: Vec<_> =
        refused_replacement().into_iter().chain(ended(&[RId::ModifyGoneNothingLeft])).collect();
    assert_eq!(told(&mut c, &words), [nothing_left.error_code()], "{:?}", c.hot.recent);
}

/// **A venue that modifies IN PLACE is untouched**: binance moves a limit natively, keeping its executions (an
/// in-place TOTAL). A partial fill while the modify is out sends nothing more: the client's one `modify` at the size
/// asked, no cancel, no second order, nothing in flight.
#[test]
fn a_partial_fill_during_an_in_place_modify_changes_nothing_sent() {
    let mut c = binance_core();
    long_8(&mut c);
    let l1 = place(
        &mut c,
        Box::new(OrderRequest { side: -1, qty: 8.0, ..*limit("binance", "BTCUSDT.P", 90_900.0) }),
    );
    fill_some(&mut c, &l1, 3.0, "t1");
    modify(&mut c, &l1, Some(6.0), Some(90_800.0));
    fill_some(&mut c, &l1, 2.0, "t2");
    c.drive_modifies(11);
    assert_eq!(c.hot.engine.client.modifies, vec![(l1.to_string(), Some(6.0), Some(90_800.0))]);
    assert!(c.hot.engine.client.cancels.is_empty() && c.cold.modifies.is_empty());
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "no replacement");
}

/// **An OCO or OTO leg re-priced on a cancel-first kind keeps its links**: its modify is refused in words before
/// anything is sent (`refuse_cancel_first_leg`), so the group stands as it was. The OCO's sibling still cancels it
/// when it fills; the OTO's held child still waits for its parent, and its parent's fill releases it.
#[test]
fn a_linked_order_re_priced_cancel_first_keeps_its_links() {
    let leg = crate::runtime::refusals::RefusalCoreOrderId::ModifyBracketLeg.word();

    // OCO: the take-profit and a reduce-only stop, each the other's sibling
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    let sl =
        place(&mut c, Box::new(OrderRequest { qty: 8.0, ..*stop("binance", "BTCUSDT.P", true) }));
    let (tp_n, sl_n) = (c.numbered(&tp), c.numbered(&sl));
    c.cold.contingency.with(&mut c.rare, |b| {
        b.insert(tp_n, Some(vike_model::ContingencyType::Oco), None, vec![sl_n])
    });
    c.cold.contingency.with(&mut c.rare, |b| {
        b.insert(sl_n, Some(vike_model::ContingencyType::Oco), None, vec![tp_n])
    });
    modify(&mut c, &tp, None, Some(90_800.0));
    assert!(!told(&mut c, &[leg]).is_empty(), "{:?}", c.hot.recent);
    assert!(c.cold.modifies.is_empty() && c.hot.engine.client.cancels.is_empty(), "nothing sent");
    assert_eq!(c.cold.contingency.siblings_of(tp_n), [sl_n], "the link stands");
    for event in fill_events(&sl, "binance", "BTCUSDT.P", -1, 8.0, 90_000.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    assert_eq!(
        c.hot.engine.client.cancels,
        vec![tp.clone()],
        "the stop's fill cancels its sibling"
    );

    // OTO: the take-profit is a parent whose child `x` is held until it fills
    let mut c = binance_core();
    long_8(&mut c);
    let tp = place(&mut c, take_profit_sell_8());
    let (parent, child) = (c.numbered(&tp), c.numbered("x"));
    c.cold.contingency.with(&mut c.rare, |b| {
        b.insert(parent, Some(vike_model::ContingencyType::Oto), None, vec![child])
    });
    c.cold.contingency.with(&mut c.rare, |b| b.insert(child, None, Some(parent), Vec::new()));
    let held = OrderRequest {
        order_client_id: key("x"),
        side: 1,
        qty: 8.0,
        ..*limit("binance", "BTCUSDT.P", 80_000.0)
    };
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(child, held));
    modify(&mut c, &tp, None, Some(90_800.0));
    assert!(!told(&mut c, &[leg]).is_empty(), "{:?}", c.hot.recent);
    assert!(c.cold.modifies.is_empty() && c.hot.engine.client.cancels.is_empty(), "nothing sent");
    assert!(c.held_named("x") && c.book_held_named("x"), "the child still waits for its parent");
    for event in fill_events(&tp, "binance", "BTCUSDT.P", -1, 8.0, 90_900.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    let x = vike_order_sessions::test_support::key("x");
    assert!(c.hot.engine.client.submissions.iter().any(|r| r.order_client_id == x), "released");
}

/// A cancel-first modify a restart cut, put back on a LIVE boot (`CoreThread::restore_modifies`): `old` the order it
/// moves, the replacement a binance sell stop at trigger 91 000.
fn resumed(c: &mut Core, old: &str) {
    let request =
        OrderRequest { trigger_price: Some(91_000.0), ..*stop("binance", "BTCUSDT.P", false) };
    let route_key = c.hot.engine.route_key;
    c.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: None,
        root: key(old),
        old: key(old),
        request,
        since_ms: 0,
        filled_at_plan: 0.0,
    }]);
}

/// [`binance_core`] on a DEMO book: a paper book holds no venue order, so only here does a resumed modify send the
/// cancel of an order no registry holds.
fn demo_binance() -> Core {
    let mut c = binance_core();
    c.hot.engine.set_tier(vike_model::AccountTier::Demo);
    c
}

/// [`resumed`] of a LIMIT, a kind every client lists: the replacement a buy limit at 99.
fn resumed_limit(c: &mut Core, old: &str) {
    let route_key = c.hot.engine.route_key;
    c.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: None,
        root: key(old),
        old: key(old),
        request: *limit("binance", "BTCUSDT.P", 99.0),
        since_ms: 0,
        filled_at_plan: 0.0,
    }]);
}

/// RESTART MID-REPLACE, cancel-first, on the boot that resumes it (`CoreThread::resume_told`): the old order's restore
/// decides. Back in the registry and resting: its cancel goes out again, and the replacement once the venue says it is
/// gone. Spent as filled while down on a paper book (no answer comes): nothing sizes what is left, so the modify ends
/// `ResumeUnconfirmed` past the proof window, nothing sent, never in a whole fill's words. Never told: its cancel goes out again,
/// nothing is placed, and the modify waits out the restore's whole proof window (`RESUME_GIVE_UP_MS`, never the
/// shorter `CANCEL_GIVE_UP_MS`), then ends `ResumeUnconfirmed`.
#[test]
fn a_resumed_modify_waits_for_its_old_orders_restore_and_never_places_beside_or_after_a_fill() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", false));
    resumed(&mut c, s1.as_str());
    c.drive_modifies(10);
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "the cancel goes out again");
    assert_eq!(
        (c.hot.engine.client.submissions.len(), c.cold.modifies.len()),
        (1, 1),
        "nothing placed yet"
    );
    canceled(&mut c, &s1);
    c.drive_modifies(11);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "placed once the stop is gone");
    assert_eq!(c.hot.engine.client.submissions[1].trigger_price, Some(91_000.0));

    let mut c = binance_core();
    let filled = vike_order_sessions::test_support::key("s-filled");
    let spent = OrderStageRestore::FilledWhileDown { left: None, told: false };
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(filled, (Default::default(), spent)));
    resumed(&mut c, "s-filled");
    c.drive_modifies(10);
    assert_eq!(c.cold.modifies.len(), 1, "it waits for a count that would size what is left");
    c.drive_modifies(10 + RESUME_GIVE_UP_MS + 1);
    assert!(c.cold.modifies.is_empty(), "the modify ended");
    assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.client.cancels.is_empty());
    assert!(
        told(&mut c, &ended(&FILLED)).is_empty(),
        "never a whole fill's words: {:?}",
        c.hot.recent
    );
    assert!(!told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]).is_empty(), "{:?}", c.hot.recent);

    let mut c = demo_binance();
    resumed(&mut c, "s-silent");
    c.drive_modifies(10);
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "its cancel goes out again");
    c.drive_modifies(10 + CANCEL_GIVE_UP_MS + 1);
    c.drive_modifies(10 + RESUME_GIVE_UP_MS);
    assert_eq!(c.cold.modifies.len(), 1, "it waits out the restore's whole proof window");
    c.drive_modifies(10 + RESUME_GIVE_UP_MS + 1);
    assert!(c.cold.modifies.is_empty(), "it gave up");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing placed");
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "one cancel");
    let gave_up = told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]);
    assert!(!gave_up.is_empty(), "{:?}", c.hot.recent);
}

/// A RESUMED modify whose old order no registry holds, and the VENUE's answer to its cancel sent again: an answer that
/// states the order's final count proves it ended, so the replacement is placed at once, before any pass. One that
/// states none ("no such order" settled by the bridge into a cancel reads so even for an order that filled while down)
/// proves nothing on its own: with no restore verdict owed, the modify ends unconfirmed at once, a limit's and a stop's
/// alike; and one a pass found absent on a client that cannot list its kind ends unconfirmed at once, its cancel sent
/// again and nothing placed.
#[test]
fn a_resumed_modify_places_on_an_answer_stating_the_old_orders_count_and_on_no_countless_one() {
    let mut c = demo_binance();
    resumed_limit(&mut c, "l-gone");
    c.drive_modifies(10);
    assert_eq!((c.hot.engine.client.cancels.len(), c.hot.engine.client.submissions.len()), (1, 0));
    canceled_stating(&mut c, &oid("l-gone"), Some(0.0));
    c.drive_modifies(11);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "placed on the venue's answer: {:?}",
        c.hot.recent
    );
    assert_eq!(c.hot.engine.client.submissions[0].price, Some(99.0));

    for (old, limit) in [("l-countless", true), ("s-answered", false)] {
        let mut c = demo_binance();
        if limit {
            resumed_limit(&mut c, old)
        } else {
            resumed(&mut c, old)
        }
        c.drive_modifies(10);
        canceled(&mut c, &oid(old));
        c.drive_modifies(11);
        assert!(c.cold.modifies.is_empty(), "{old}: an answer stating no count proves nothing");
        assert!(c.hot.engine.client.submissions.is_empty(), "{old}: nothing placed");
        let unconfirmed = told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]);
        assert!(!unconfirmed.is_empty(), "{old}: {:?}", c.hot.recent);
    }

    let mut c = demo_binance();
    let unlisted = vike_order_sessions::test_support::key("s-unlisted");
    let held = OrderStageRestore::Unproven { first_ms: 0, quiet: 0, kind_listed: false };
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(unlisted, (Default::default(), held)));
    resumed(&mut c, "s-unlisted");
    c.drive_modifies(10);
    assert!(c.cold.modifies.is_empty(), "nothing can prove it ended");
    let sent = (c.hot.engine.client.cancels.len(), c.hot.engine.client.submissions.len());
    assert_eq!(sent, (1, 0), "its cancel sent again, nothing placed");
    let unconfirmed = told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]);
    assert!(!unconfirmed.is_empty(), "{:?}", c.hot.recent);
}

/// A modify a restart cut whose ACCOUNT joins late (its venue was unreachable at the boot) waits in every `Snapshot`,
/// and the join puts it back in flight: its cancel goes out again on the joined book, nothing placed yet.
#[test]
fn a_late_joining_accounts_modify_waits_for_the_join_and_resumes_there() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountNamed, AccountRef};
    let mut c = core_of(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig {
            not_running: vec![vike_execution::ArmingNotRunningView {
                account: AccountNamed::of("user", AccountLabel::Default),
                tier: None,
                reason: "venue unreachable".to_string(),
                block: Some(vike_model::ArmingBlock::VenueUnreachable),
                refusal_id: None,
            }],
            ..CoreConfig::default()
        },
    );
    let route_key = AccountRef { venue: Venue::User, label: AccountLabel::Default };
    let row = vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: None,
        root: key("u-old"),
        old: key("u-old"),
        request: *limit("user", "ETHUSDT", 99.0),
        since_ms: 0,
        filled_at_plan: 0.0,
    };
    c.restore_modifies(vec![row.clone()]);
    assert!(c.cold.modifies.is_empty(), "its account runs no engine yet");
    assert_eq!(c.modify_snap(), vec![row], "it rides every Snapshot meanwhile");

    let mut user = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
    user.set_tier(vike_model::AccountTier::Live);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.apply_account_change(vike_execution::AccountChange::add_engine(500.0, user), 0);
    assert_eq!(c.cold.modifies.len(), 1, "resumed at the join");
    assert!(c.cold.pending_modifies.is_empty());
    c.drive_modifies(10);
    let joined = c.engine(c.engine_index_for_route_key(route_key).expect("the account joined"));
    let sent = (joined.client.cancels.len(), joined.client.submissions.len());
    assert_eq!(sent, (1, 0), "its cancel sent again, nothing placed yet");
}

/// A modify left waiting for its account is DROPPED in words when its mount is unmounted
/// (`NoteCoreRestore::ModifyDropped`): nothing will place it, and a later mount of that id must not. Another mount's
/// stays. The answer awaited for an unheld cancel of its old order (a flatten's take may have sent one) is forgotten
/// with it: a later partial fill of that id notes nothing.
#[test]
fn a_waiting_modify_of_an_unmounted_mount_is_dropped_in_words() {
    let mut c = binance_core();
    let route_key = c.hot.engine.route_key;
    let row = vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: Some(vike_model::MountId::new("gone_m")),
        root: key("s-wait"),
        old: key("s-wait"),
        request: *stop("binance", "BTCUSDT.P", false),
        since_ms: 0,
        filled_at_plan: 0.0,
    };
    let waits = OrderStageModify::Restored { gone: false };
    c.cold.pending_modifies.with(&mut c.rare, |p| p.push((row, waits)));
    c.hot.engine.await_unheld_cancel(key("s-wait"));
    c.drop_pending_modifies_of(vike_model::MountId::new("other_m"));
    assert_eq!(c.cold.pending_modifies.len(), 1, "another mount's stays");
    c.drop_pending_modifies_of(vike_model::MountId::new("gone_m"));
    assert!(c.cold.pending_modifies.is_empty() && c.modify_snap().is_empty());
    let dropped = said_notes(&c, &[crate::runtime::NoteCoreRestoreId::ModifyDropped.word()]);
    assert_eq!(dropped.len(), 1, "{:?}", c.cold.recent_notes);
    unheld_part_fill(&mut c, &oid("s-wait"), 0.5);
    assert!(!c.hot.engine.unheld_cancel(&key("s-wait")).traded, "its awaited answer is forgotten");
}

/// The venue's partial fill of `qty` of `order_client_id`, an order no registry holds: its lifecycle event alone, which
/// the fold drops and only a resumed modify's unheld cancel keeps (`vike_execution::Engine::unheld_cancel`).
fn unheld_part_fill(c: &mut Core, order_client_id: &OrderClientId, qty: f64) {
    let events = fill_events(order_client_id, "binance", "BTCUSDT.P", 1, qty, 99.0);
    let Some(Event::Fill(fill)) = events.into_iter().nth(2) else { unreachable!("a fill") };
    c.dispatch(Ingest::Event(Event::OrderPartiallyFilled(
        vike_model::events::OrderPartiallyFilled {
            order_client_id: fill.order_client_id,
            fill,
            timestamp: 0,
        },
    )));
}

/// I1 — **A RESUMED modify places only what is LEFT of its old order** (`left_to_place`): the venue's answer to the
/// cancel sent again states the order's final filled quantity (`OrderCanceled::filled_qty`), kept for an order no
/// registry holds. The limit of 2 filled 0.5 while the node was down, told by the answer alone or first by its partial
/// fill, and the replacement goes at 1.5, never at the 2 planned. A partial fill whose end states no count sizes
/// nothing: the modify ends `ResumeUnconfirmed` and nothing is placed.
#[test]
fn a_resumed_modify_places_only_what_the_venues_final_count_leaves() {
    for part_fill_first in [false, true] {
        let mut c = demo_binance();
        resumed_limit(&mut c, "l-part");
        c.drive_modifies(10);
        if part_fill_first {
            unheld_part_fill(&mut c, &oid("l-part"), 0.5);
            c.drive_modifies(11);
            assert_eq!(c.cold.modifies.len(), 1, "a fill is no end: it waits for the count");
            assert!(c.hot.engine.client.submissions.is_empty(), "{:?}", c.hot.recent);
        }
        canceled_stating(&mut c, &oid("l-part"), Some(0.5));
        c.drive_modifies(12);
        let placed = c.hot.engine.client.submissions.last().map(|r| r.qty);
        assert_eq!(placed, Some(1.5), "part fill first {part_fill_first}: {:?}", c.hot.recent);
    }

    let mut c = demo_binance();
    resumed_limit(&mut c, "l-unsized");
    c.drive_modifies(10);
    unheld_part_fill(&mut c, &oid("l-unsized"), 0.5);
    canceled(&mut c, &oid("l-unsized"));
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the modify ended: {:?}", c.hot.recent);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing placed: {:?}", c.hot.recent);
    let unconfirmed = told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]);
    assert!(!unconfirmed.is_empty(), "{:?}", c.hot.recent);
}

/// I3 — **A modify the live core GAVE UP on stays given up after a crash**: the give-up is journaled before any later
/// record (a `Snapshot` at the boundary that decided it, `CoreThread::drive_modifies`), so a refold never re-derives it
/// from its own clock. Live gives up at a boundary no journaled record drove (past `CANCEL_GIVE_UP_MS`); the venue's late
/// `Canceled` is the next record, then the node crashes. Refolded from the `Snapshot` before the give-up, that cancel
/// read the old order GONE and kept the modify, and the next boot placed the replacement live had abandoned.
#[test]
fn a_modify_the_live_core_gave_up_on_is_not_resumed_after_a_crash() {
    let dir = crate::scratch::Scratch::reserved("vco-modify-gave-up-crash");
    let at = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(10));
    let read = at.clone();
    let config = CoreConfig {
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        clock: Box::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        vec![],
        config,
    );
    // binance moves an unflagged take-profit cancel-first (`take_profit_sell_8`)
    long_8(&mut c);
    let l = place(&mut c, take_profit_sell_8());
    modify(&mut c, &l, None, Some(90_800.0));
    assert_eq!(c.hot.engine.client.cancels, vec![l.clone()], "PREMISE: cancel-first");
    c.write_snap(20); // a cadence `Snapshot` holds the modify
    at.store(10 + CANCEL_GIVE_UP_MS + 1, std::sync::atomic::Ordering::SeqCst);
    c.drive_modifies(10 + CANCEL_GIVE_UP_MS + 1);
    assert!(c.cold.modifies.is_empty(), "PREMISE: live gave up: {:?}", c.hot.recent);
    at.store(650_000, std::sync::atomic::Ordering::SeqCst);
    canceled(&mut c, &l); // the venue's late answer, journaled
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    drop(c); // a crash: no exit `Snapshot`

    let tmp = crate::scratch::Scratch::created("vco-modify-gave-up-crash-tmp");
    let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
    let restore =
        crate::replay::restore_for_boot::<OrderSessions>(Some(&journal), &tmp, 700_000, &[])
            .expect("readable");
    let mut next = CoreConfig::default();
    restore.apply_to(&mut next);
    assert!(next.restored_modifies.is_empty(), "nothing to place: {:?}", next.restored_modifies);
}

/// I1 on a REPLAY core — **the refold places a resumed modify's replacement at its record's size, over the answer it
/// holds**: its old order is in no registry there either, the journaled answer to the cancel live sent again states 0.5
/// filled (its own count would place 1.5), its own boundary places nothing, and the journal's `MintedSubmit` places it
/// (`place_journaled_replacement`) at the 1 its record states, the size live placed off a count the refold never saw.
#[test]
fn a_replay_core_places_a_resumed_modify_at_its_records_size_over_the_journaled_answer() {
    let mut c = demo_binance();
    c.hot.config.replay_core = true;
    resumed_limit(&mut c, "l-replay");
    c.drive_modifies(10);
    assert!(c.hot.engine.client.cancels.is_empty(), "PREMISE: a replay core sends nothing");
    canceled_stating(&mut c, &oid("l-replay"), Some(0.5));
    c.drive_modifies(11);
    assert!(c.hot.engine.client.submissions.is_empty(), "PREMISE: its own boundary places nothing");
    let placed = c.place_journaled_replacement(key("l-replay"), 12, 1.0);
    assert!(placed, "the journal's record places it");
    assert_eq!(
        c.hot.engine.client.submissions.last().map(|r| r.qty),
        Some(1.0),
        "{:?}",
        c.hot.recent
    );
}

/// The venue's WHOLE fill of `order_client_id`, an order no registry holds: its lifecycle event alone, which the fold
/// drops and only a resumed modify's unheld cancel keeps (`vike_execution::Engine::unheld_cancel`).
fn unheld_fill(c: &mut Core, order_client_id: &OrderClientId) {
    let events = fill_events(order_client_id, "binance", "BTCUSDT.P", 1, 2.0, 99.0);
    let Some(Event::Fill(fill)) = events.into_iter().nth(2) else { unreachable!("a fill") };
    c.dispatch(Ingest::Event(Event::OrderFilled(vike_model::events::OrderFilled {
        order_client_id: fill.order_client_id,
        fill,
        timestamp: 0,
    })));
}

/// I2 — **A resumed modify whose old order a pass spent as FILLED while down, with no count stated, waits for its
/// cancel's answer**: a stating venue's answer gives the final count, and the replacement goes at what is left (the
/// limit of 2 filled 0.5: 1.5). An answer that states none cannot size it, so the modify ends `ResumeUnconfirmed`, and
/// never in the words of a whole fill ("FILLED, nothing left to move") for what may be a part fill.
#[test]
fn a_resumed_modify_spent_as_filled_while_down_waits_for_its_count_and_never_reads_filled() {
    for stated in [Some(0.5), None] {
        let mut c = demo_binance();
        let spent = vike_order_sessions::test_support::key("l-spent");
        let stage = OrderStageRestore::FilledWhileDown { left: None, told: false };
        c.cold.restored_orders.with(&mut c.rare, |o| o.insert(spent, (Default::default(), stage)));
        resumed_limit(&mut c, "l-spent");
        c.drive_modifies(10);
        assert_eq!(c.hot.engine.client.cancels.len(), 1, "{stated:?}: its cancel goes out again");
        assert_eq!(
            c.cold.modifies.len(),
            1,
            "{stated:?}: it waits for the answer: {:?}",
            c.hot.recent
        );
        canceled_stating(&mut c, &oid("l-spent"), stated);
        c.drive_modifies(11);
        let placed = c.hot.engine.client.submissions.last().map(|r| r.qty);
        assert_eq!(placed, stated.map(|f| 2.0 - f), "{stated:?}: {:?}", c.hot.recent);
        assert!(
            told(&mut c, &ended(&FILLED)).is_empty(),
            "{stated:?}: never FILLED: {:?}",
            c.hot.recent
        );
        if stated.is_none() {
            assert!(c.cold.modifies.is_empty(), "the modify ended");
            assert!(
                !told(&mut c, &[RId::ModifyResumeUnconfirmed.word()]).is_empty(),
                "{:?}",
                c.hot.recent
            );
        }
    }
}

/// I1 on a REPLAY core — **the refold places the replacement at the size its record states**, the size live placed:
/// live sized it off counts a replay core may not see (a row the restore translated, an order a pass adopted part
/// filled into live's registry alone). Here the plan kept 0.5 filled of the limit of 2 and live placed 1, its registry
/// holding the old order 1 filled; the replay core holds no such order, so its own count would place 2.
#[test]
fn a_replay_core_places_the_size_its_journal_record_states() {
    let mut c = demo_binance();
    c.hot.config.replay_core = true;
    let route_key = c.hot.engine.route_key;
    c.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        route_key,
        mount_id: None,
        root: key("l-adopted"),
        old: key("l-adopted"),
        request: *limit("binance", "BTCUSDT.P", 99.0),
        since_ms: 0,
        filled_at_plan: 0.5,
    }]);
    c.drive_modifies(10);
    assert!(c.hot.engine.client.submissions.is_empty(), "PREMISE: its own boundary places nothing");
    let record = OrderRequest { qty: 1.0, ..*limit("binance", "BTCUSDT.P", 99.0) };
    c.apply_routed_order(vike_execution::RoutedOrder {
        route_key: vike_execution::RoutedOrderRoute::Replaces(key("l-adopted")),
        intent: OrderIntent::Submit(Box::new(record)),
    });
    assert_eq!(
        c.hot.engine.client.submissions.last().map(|r| r.qty),
        Some(1.0),
        "{:?}",
        c.hot.recent
    );
}

/// A live core with a journal at `dir` and a clock the caller steps (at 10), on binance's DEMO book, mounting
/// `strategy` when one is given: the core and its clock.
fn journaled_binance(
    dir: &crate::scratch::Scratch,
    strategy: Option<crate::Mount>,
) -> (Core, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let at = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(10));
    let read = at.clone();
    let config = CoreConfig {
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        clock: Box::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
        strategy,
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(Venue::Binance, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
        vec![],
        config,
    );
    c.hot.engine.set_tier(vike_model::AccountTier::Demo);
    (c, at)
}

/// [`journaled_binance`] holding a RESUMED modify of the limit `old` whose cancel went out again at 10, and a cadence
/// `Snapshot` holding it: the core and its clock.
fn journaled_resumed(
    dir: &crate::scratch::Scratch,
    old: &str,
) -> (Core, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let (mut c, at) = journaled_binance(dir, None);
    resumed_limit(&mut c, old);
    c.drive_modifies(10);
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "PREMISE: its cancel goes out again");
    c.write_snap(20);
    (c, at)
}

/// What the next boot restores of the modifies after `c` crashes: its records flushed, no exit `Snapshot`.
fn restored_after_a_crash(
    mut c: Core,
    dir: &crate::scratch::Scratch,
    tag: &str,
) -> Vec<vike_journal::JournalSnapshotOrderModify> {
    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    drop(c);
    let tmp = crate::scratch::Scratch::created(tag);
    let journal = crate::runtime::JournalConfig::at(dir.to_path_buf());
    let restore =
        crate::replay::restore_for_boot::<OrderSessions>(Some(&journal), &tmp, 700_000, &[])
            .expect("readable");
    let mut next = CoreConfig::default();
    restore.apply_to(&mut next);
    next.restored_modifies
}

/// I3 — **A resumed modify that ENDED (here `OldFilled`: the venue answered its cancel with a whole fill) stays ended
/// after a crash**: every end a resumed modify reaches is journaled at once (a `Snapshot` without it), so a refold, whose
/// replay core holds no such order and read it as still to place, never hands it to the next boot, which would send its
/// cancel again, hear "no such order" and place the whole size.
#[test]
fn a_resumed_modify_that_ended_old_filled_is_not_resumed_after_a_crash() {
    let dir = crate::scratch::Scratch::reserved("vco-modify-resumed-filled-crash");
    let (mut c, at) = journaled_resumed(&dir, "l-filled");
    at.store(30, std::sync::atomic::Ordering::SeqCst);
    unheld_fill(&mut c, &oid("l-filled"));
    c.drive_modifies(30);
    assert!(c.cold.modifies.is_empty(), "PREMISE: it ended: {:?}", c.hot.recent);
    assert!(
        !told(&mut c, &ended(&FILLED)).is_empty(),
        "PREMISE: it ended OldFilled: {:?}",
        c.hot.recent
    );
    canceled(&mut c, &oid("l-other")); // a later record
    let kept = restored_after_a_crash(c, &dir, "vco-modify-resumed-filled-crash-tmp");
    assert!(kept.is_empty(), "nothing to place: {kept:?}");
}

/// I3 — the same of a resumed modify that ended `ResumeUnconfirmed` (it traded by a size its cancel's answer states no
/// count of).
#[test]
fn a_resumed_modify_that_ended_unconfirmed_is_not_resumed_after_a_crash() {
    let dir = crate::scratch::Scratch::reserved("vco-modify-resumed-unconfirmed-crash");
    let (mut c, at) = journaled_resumed(&dir, "l-unsized");
    at.store(30, std::sync::atomic::Ordering::SeqCst);
    unheld_part_fill(&mut c, &oid("l-unsized"), 0.5);
    canceled(&mut c, &oid("l-unsized"));
    c.drive_modifies(30);
    assert!(c.cold.modifies.is_empty(), "PREMISE: it ended: {:?}", c.hot.recent);
    canceled(&mut c, &oid("l-other")); // a later record
    let kept = restored_after_a_crash(c, &dir, "vco-modify-resumed-unconfirmed-crash-tmp");
    assert!(kept.is_empty(), "nothing to place: {kept:?}");
}

/// **A modify waiting for its account stays dropped after a crash once the operator UNMOUNTS its mount**
/// (`Command::UnmountStrategy`, which journals no record of its own): the unmount drops the modify as its last step and
/// journals a `Snapshot` without it, as every end of a kept modify is. A refold from the cadence `Snapshot` before it
/// would hand the row to the next boot, which would place the replacement for a strategy that was taken down.
#[test]
fn a_waiting_modify_whose_mount_the_operator_unmounts_is_not_resumed_after_a_crash() {
    let dir = crate::scratch::Scratch::reserved("vco-modify-unmounted-crash");
    let (mount, _heard) = ears_mount(Venue::Binance, "BTCUSDT.P", Some("pin"));
    let (mut c, _at) = journaled_binance(&dir, Some(mount));
    c.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        // an account that runs no engine here: the modify waits for it, its mount up
        route_key: vike_execution::testing::account_key("bybit"),
        mount_id: Some(vike_model::MountId::new("pin")),
        root: key("l-unmounted"),
        old: key("l-unmounted"),
        request: *limit("binance", "BTCUSDT.P", 99.0),
        since_ms: 0,
        filled_at_plan: 0.0,
    }]);
    assert_eq!(c.cold.pending_modifies.len(), 1, "PREMISE: it waits for its account");
    c.write_snap(20);
    canceled(&mut c, &oid("l-first")); // frames that Snapshot
    c.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: "pin".into(),
        position: vike_model::UnmountPosition::Keep,
    }));
    assert!(c.hot.mounts[0].is_none(), "PREMISE: unmounted");
    assert!(c.modify_snap().is_empty(), "PREMISE: the unmount dropped it");
    canceled(&mut c, &oid("l-other")); // a later record
    let kept = restored_after_a_crash(c, &dir, "vco-modify-unmounted-crash-tmp");
    assert!(kept.is_empty(), "nothing to place: {kept:?}");
}

/// **An operator's cancel of the old order of a resumed modify still waiting for proof is said NOT sent, and the modify
/// ends withdrawn with its old order's end unproven** (the in-flight half of an unproven withdrawal,
/// `OrderStageModify::Resumed`): no registry holds that order, so the cancel sent nothing to it and it may still
/// rest. Never "nothing of this order rests" (`NoteCoreOrder::CancelWithdrewModify`), and never "cancelled by someone
/// else" (`ModifyEnd::OldGone`): a reconcile pass will tell. A pass's GONE verdict landing before the boundary that
/// ends it is forgotten with it (its stage keeps it, `prove_old_gone`).
#[test]
fn a_cancel_of_a_resumed_modifys_unheld_old_order_is_said_not_sent_and_ends_unproven() {
    let mut c = demo_binance();
    resumed_limit(&mut c, "l-wait");
    c.drive_modifies(10);
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: it waits for proof: {:?}", c.hot.recent);
    operator_cancel(&mut c, &oid("l-wait"));
    c.drain_delivered();
    assert!(
        !refusals_of(&c, "l-wait").is_empty(),
        "the cancel is said NOT sent: {:?}",
        c.hot.recent
    );
    let withdrew = said_notes(&c, &[NoteCoreOrderId::CancelWithdrewModify.word()]);
    assert!(withdrew.is_empty(), "never 'nothing of this order rests': {withdrew:?}");
    let placed = c.hot.engine.client.submissions.len();
    // a pass's GONE verdict lands after the cancel and before the boundary: the withdrawal ends the modify first
    c.prove_old_gone(key("l-wait"));
    // the proof lives in a waiting stage alone (`OrderStageModify::Resumed`'s `gone`): the withdrawn stage holds
    // none, so it is forgotten with the modify, and the end stays unproven
    let stage = c.cold.modifies[0].stage();
    let forgotten = OrderStageModify::Withdrawn { new: None, unproven: true, rekeyed: None };
    assert_eq!(stage, forgotten, "its proof forgotten with it");
    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the modify ended: {:?}", c.hot.recent);
    assert_eq!(c.hot.engine.client.submissions.len(), placed, "nothing placed");
    assert!(told(&mut c, &ended(&GONE_BY_OTHERS)).is_empty(), "never OldGone: {:?}", c.hot.recent);
    let unproven = told(&mut c, &ended(&[RId::ModifyWithdrawnUnproven]));
    assert!(!unproven.is_empty(), "it ended withdrawn, its end unproven: {:?}", c.hot.recent);
}

// ---- the steps (`OrderStageModify`), one test each, in the enum's order ----------------------------

/// The `Snapshot` row of a cancel-first modify of `old` on [`binance_core`]'s engine, kept for the mount `m` this core
/// does not mount, its replacement a buy limit at `price`.
fn kept_for_mount(c: &Core, old: &str, price: f64) -> vike_journal::JournalSnapshotOrderModify {
    vike_journal::JournalSnapshotOrderModify {
        route_key: c.hot.engine.route_key,
        mount_id: Some(vike_model::MountId::new("m")),
        root: key(old),
        old: key(old),
        request: *limit("binance", "BTCUSDT.P", price),
        since_ms: 0,
        filled_at_plan: 0.0,
    }
}

/// **`Restored`**: a `Snapshot` brought two modifies back whose mount is not bound. They wait, sending nothing and
/// placing nothing, ride every `Snapshot`, and a cancel may still withdraw them. A pass's proof that ONE old order is
/// gone stays with that one's row alone, and rides into its resume at the bind: it places at the first boundary,
/// the other waits for its own proof.
#[test]
fn stage_restored() {
    let mut c = demo_binance();
    let rows = vec![kept_for_mount(&c, "r-gone", 99.0), kept_for_mount(&c, "r-open", 98.0)];
    c.restore_modifies(rows);
    let restored = OrderStageModify::Restored { gone: false };
    let stages = |c: &Core| c.cold.pending_modifies.iter().map(|(_, s)| *s).collect::<Vec<_>>();
    assert_eq!(stages(&c), [restored, restored], "both wait for their mount");
    assert!(c.cold.modifies.is_empty(), "nothing in flight");
    let sent = (c.hot.engine.client.cancels.len(), c.hot.engine.client.submissions.len());
    assert_eq!(sent, (0, 0), "it sends nothing while it waits");
    assert_eq!(c.modify_snap().len(), 2, "both ride every Snapshot");
    assert!(c.modifies_open(), "a cancel may withdraw them");

    c.prove_old_gone(key("r-gone"));
    let proven = OrderStageModify::Restored { gone: true };
    assert_eq!(stages(&c), [proven, restored], "the proof stays with its own row");

    // the bind (here the engine's own door: this core mounts nothing)
    for (row, _) in c.cold.pending_modifies.as_mut_slice() {
        row.mount_id = None;
    }
    c.resume_pending_modifies();
    assert!(c.cold.pending_modifies.is_empty() && c.cold.modifies.len() == 2, "both resumed");
    let gone = |c: &Core, i: usize| match c.cold.modifies[i].stage() {
        OrderStageModify::Resumed { gone, .. } => gone,
        stage => panic!("{i}: resumed, not {stage:?}"),
    };
    assert!(gone(&c, 0) && !gone(&c, 1), "the proof rides into its own modify's resume");
    c.drive_modifies(10);
    let placed: Vec<_> = c.hot.engine.client.submissions.iter().map(|r| r.price).collect();
    assert_eq!(placed, [Some(99.0)], "the proven one places; the other waits: {:?}", c.hot.recent);
}

/// **`RestoredWithdrawn`**: a cancel withdraws a modify waiting for its mount. It rides no `Snapshot` from then on and
/// sends nothing; the bind that puts it in flight ends it in words, placing nothing, its old order's end unproven.
#[test]
fn stage_restored_withdrawn() {
    let mut c = demo_binance();
    let row = kept_for_mount(&c, "r-taken", 99.0);
    c.restore_modifies(vec![row]);
    assert_eq!(c.withdraw_modifies_where(|_, _, _, _| true), 1, "PREMISE: withdrawn");
    let stages: Vec<_> = c.cold.pending_modifies.iter().map(|(_, s)| *s).collect();
    assert_eq!(stages, [OrderStageModify::RestoredWithdrawn]);
    assert!(c.modify_snap().is_empty(), "it rides no Snapshot");
    assert_eq!(c.withdraw_modifies_where(|_, _, _, _| true), 0, "withdrawn once");

    c.cold.pending_modifies.as_mut_slice()[0].0.mount_id = None;
    c.resume_pending_modifies();
    let stage = c.cold.modifies[0].stage();
    assert_eq!(
        stage,
        OrderStageModify::Withdrawn { new: None, unproven: true, rekeyed: None },
        "in flight, withdrawn"
    );
    c.drive_modifies(10);
    assert!(c.cold.modifies.is_empty(), "the bind's drive ends it: {:?}", c.hot.recent);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing placed");
    let unproven = told(&mut c, &ended(&[RId::ModifyWithdrawnUnproven]));
    assert!(!unproven.is_empty(), "ended withdrawn, its end unproven: {:?}", c.hot.recent);
}

/// **`Resumed`**: a LIVE boot resumes a cancel-first modify a restart cut. Its first boundary sends its old order's
/// cancel again and places nothing, and so does every later one until a pass proves that order gone; then the
/// replacement is placed.
#[test]
fn stage_resumed() {
    let mut c = demo_binance();
    resumed_limit(&mut c, "l-res");
    let waits = |c: &Core| match c.cold.modifies[0].stage() {
        OrderStageModify::Resumed { owed, since, gone } => (owed, since, gone),
        stage => panic!("resumed, not {stage:?}"),
    };
    assert_eq!(waits(&c), (false, None, false), "it waits for proof, asked by no boundary yet");
    c.drive_modifies(10);
    assert_eq!(waits(&c), (false, Some(10), false), "the first boundary asked");
    let sent = (c.hot.engine.client.cancels.len(), c.hot.engine.client.submissions.len());
    assert_eq!(sent, (1, 0), "its cancel sent again, nothing placed");
    c.drive_modifies(11);
    assert_eq!(c.hot.engine.client.submissions.len(), 0, "no proof, nothing placed");

    c.prove_old_gone(key("l-res"));
    assert_eq!(waits(&c), (false, Some(10), true), "the proof is its stage's");
    c.drive_modifies(12);
    let placed: Vec<_> = c.hot.engine.client.submissions.iter().map(|r| r.price).collect();
    assert_eq!(placed, [Some(99.0)], "placed on the proof: {:?}", c.hot.recent);
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "no second cancel");
}

/// **`Started`**: a cancel-first modify of a limit sends its old order's cancel and places nothing until that order is
/// gone; meanwhile it rides every `Snapshot` (a restart must not lose the replacement). Once the old order is gone the
/// replacement is placed.
#[test]
fn stage_started() {
    let mut c = polymarket_core();
    let l1 = place(&mut c, limit("polymarket", "TOKEN", 0.40));
    modify(&mut c, &l1, None, Some(0.45));
    assert_eq!(c.cold.modifies[0].stage(), OrderStageModify::Started);
    assert_eq!(c.hot.engine.client.cancels, vec![l1.clone()], "its old order's cancel out");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing placed");
    assert_eq!(c.modify_snap().len(), 1, "it rides every Snapshot");
    c.drive_modifies(11);
    assert_eq!(c.cold.modifies[0].stage(), OrderStageModify::Started, "the cancel unanswered");

    canceled(&mut c, &l1);
    c.drive_modifies(12);
    let new = c.hot.engine.client.submissions[1].order_client_id;
    assert_eq!(
        c.cold.modifies[0].stage(),
        OrderStageModify::Placed { new },
        "placed once it is gone"
    );
    assert!(c.modify_snap().is_empty(), "placed, no Snapshot keeps it");
}

/// **`Placed`**: a new-first modify of a reduce-only stop places its replacement beside the old stop, which stands
/// until the replacement is answered; both are the modify's, and no `Snapshot` keeps it (a restart reads both back
/// from the venue). Answered, the old stop is cancelled; off any bracket nothing is re-keyed.
#[test]
fn stage_placed() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let new = c.hot.engine.client.submissions[1].order_client_id;
    assert_eq!(c.cold.modifies[0].stage(), OrderStageModify::Placed { new });
    assert!(c.hot.engine.client.cancels.is_empty(), "the old stop stands");
    assert!(
        c.modify_in_flight(key(s1.as_str())) && c.modify_in_flight(new),
        "both orders are the modify's"
    );
    assert!(c.modify_snap().is_empty(), "no Snapshot keeps a new-first modify");

    accept(&mut c, &vike_order_sessions::test_support::name(new));
    c.drive_modifies(12);
    assert_eq!(c.hot.engine.client.cancels, vec![s1.clone()], "answered: the old stop's cancel");
    assert_eq!(
        c.cold.modifies[0].stage(),
        OrderStageModify::Placed { new },
        "no book: never re-keyed"
    );
}

/// **`Rekeyed`**: a bracket's stop-loss moved new first. Once its replacement is answered the book keys the leg by
/// the replacement and the old stop's cancel goes out; the old stop still rests, and its whole fill there cancels
/// the take-profit at that fill (part 3's law: the fill drives the replacement's leg).
#[test]
fn stage_rekeyed() {
    let (v, s) = ("binance", "BTCUSDT.P");
    let mut c = binance_core();
    let spec = vike_model::OrderBracket {
        venue: Venue::Binance,
        symbol: s.into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    let (stop_loss, take_profit) = (ids[1].clone(), ids[2].clone());
    for event in fill_events(&ids[0], v, s, 1, 2.0, 100.0) {
        c.dispatch(Ingest::Event(event));
    }
    for leg in [&stop_loss, &take_profit] {
        accept(&mut c, leg);
    }
    let moved = OrderIntent::Modify {
        order_client_id: key(stop_loss.as_str()),
        new_qty: None,
        new_price: Some(96.0),
        new_trigger_price: None,
    };
    c.apply_intent(moved, 10);
    let n = replacement(&c, &stop_loss);
    let placed = OrderStageModify::Placed { new: key(n.as_str()) };
    assert_eq!(c.cold.modifies[0].stage(), placed, "PREMISE: placed, unanswered");
    assert!(
        c.book_named(&stop_loss) && !c.book_named(&n),
        "unanswered, the book keeps the old stop"
    );

    accept(&mut c, &n);
    c.drive_modifies(11);
    let stage = c.cold.modifies[0].stage();
    let rekeyed = matches!(stage, OrderStageModify::Rekeyed { new, .. } if new == key(n.as_str()));
    assert!(rekeyed, "{stage:?}");
    assert!(
        c.book_named(&n) && !c.book_named(&stop_loss),
        "the book keys the stop by its replacement"
    );
    let cancelled = |c: &Core, id: &OrderClientId| {
        c.hot.engine.client.cancels.iter().any(|sent| sent.as_str() == id.as_str())
    };
    assert!(cancelled(&c, &stop_loss), "the old stop's cancel is out");
    assert!(!cancelled(&c, &take_profit), "PREMISE: the take-profit rests");

    for event in fill_events(&stop_loss, v, s, -1, 2.0, 95.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    let cancels = &c.hot.engine.client.cancels;
    assert!(cancelled(&c, &take_profit), "cancelled at the old stop's fill: {cancels:?}");
}

/// **`Withdrawn`**: a scope's withdrawal takes a new-first modify whose replacement is placed. The stage keeps the
/// replacement's key, and the next drive cancels that replacement once, places nothing more and ends the modify; its
/// old order's end was seen live, so never unproven.
#[test]
fn stage_withdrawn() {
    let mut c = binance_core();
    let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
    modify(&mut c, &s1, None, Some(91_000.0));
    let new = c.hot.engine.client.submissions[1].order_client_id;
    assert_eq!(c.withdraw_modifies_where(|_, _, _, _| true), 1, "PREMISE: withdrawn");
    let stage = c.cold.modifies[0].stage();
    let withdrawn = OrderStageModify::Withdrawn { new: Some(new), unproven: false, rekeyed: None };
    assert_eq!(stage, withdrawn);
    assert_eq!(c.withdraw_modifies_where(|_, _, _, _| true), 0, "withdrawn once");

    c.drive_modifies(11);
    assert!(c.cold.modifies.is_empty(), "the drive ends it: {:?}", c.hot.recent);
    let n = vike_order_sessions::test_support::name(new);
    assert_eq!(
        c.hot.engine.client.cancels,
        vec![n],
        "its replacement cancelled once, the old stop left"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "nothing more placed");
    let unproven = told(&mut c, &ended(&[RId::ModifyWithdrawnUnproven]));
    assert!(unproven.is_empty(), "never 'end unproven': {unproven:?}");
}
