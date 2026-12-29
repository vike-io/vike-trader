//! D6: a flatten takes the resting closes that would reverse it (`crates/vike-core/src/runtime/cold/closes.rs`'s
//! `take_resting_closes`). A take-profit sell resting beside a long fills after the flatten closed the long, and
//! the account is short, wherever the venue does not clip it. Each path that flattens takes such an order before its
//! leg goes, and only when the leg can go: nothing is cancelled for a close the gate refuses or a market that is
//! closed (its venue's calendar, or its symbol's), and a warning names what still rests. What the core held is parked
//! or disarmed and given back if the close ends unfilled, the venue orders it cancelled said lost. The budget latch's
//! own case is `safe_state/mount_budget`'s; the replay is `crates/vike-core/tests/journal/flatten_takes_closes_replay.rs`.

use super::*;
use crate::runtime::test_support::{param, said_note};
use std::sync::Arc;
use vike_model::events::PositionSide;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{InstrumentKey, OrderType};
use vike_order_sessions::OrderSessions;

#[path = "flatten_takes_closes/take_paths.rs"]
#[cfg(test)]
mod take_paths;

#[path = "flatten_takes_closes/take_stages.rs"]
#[cfg(test)]
mod take_stages;

#[path = "flatten_takes_closes/kept_move_cancel_refused.rs"]
#[cfg(test)]
mod kept_move_cancel_refused;

/// Wednesday 2026-12-16 12:00 UTC: the FX week is open.
const WEDNESDAY_NOON: i64 = 1_797_422_400_000;
/// Saturday 2026-12-19 12:00 UTC: the FX week is closed.
const SATURDAY_NOON: i64 = 1_797_681_600_000;

const TAKEN: &str = "core.order.flatten.closes_taken";
const LEFT_REFUSED: &str = "core.order.flatten.closes_left_refused";
const LEFT_CLOSED: &str = "core.order.flatten.closes_left_market_closed";
const LOST: &str = "core.order.flatten.protection_lost";
const STILL_RESTING: &str = "core.order.flatten.closes_still_resting";
const CANCEL_REFUSED: &str = "core.order.flatten.closes_cancel_refused";
const UNCONFIRMED: &str = "core.order.flatten.closes_unconfirmed";
const ACCOUNT_STOPPED: &str = "core.order.flatten.closes_account_stopped";

/// How long a take waits once its close ended at the shipped defaults: the stuck-order watchdog's last resort.
fn bound() -> i64 {
    vike_model::submit_ack_last_resort(
        vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT,
        vike_model::DEFAULT_SUBMIT_ACK_CONFIRM_GRACE,
    )
    .as_millis() as i64
}

/// Every submit and cancel in the order it reached the venue (`submit <id>`, `cancel <id>`), and each submit's
/// request: whether a cancel went before the flatten's leg. `wire`: it names an order on the wire as hyperliquid does,
/// by a hash its rows carry once the gatewayhub restarted (`0x<id>` here). `declared_modify_semantics`: the
/// `ExecutionClient::modify_semantics` it answers, as `vike-execution`'s `RecordingClient` (`None`: the venue's own).
#[derive(Debug, Default)]
struct LogClient {
    log: Vec<String>,
    sent: Vec<OrderRequest>,
    wire: bool,
    declared_modify_semantics: Option<vike_venues::ModifySemantics>,
}

impl vike_execution::ExecutionClient for LogClient {
    type Sessions = OrderSessions;

    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        self.wire.then(|| sessions.parse(&format!("0x{}", sessions.render(key))))
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        self.declared_modify_semantics
    }
    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.log.push(format!("submit {}", sessions.render(request.order_client_id)));
        self.sent.push(request.clone());
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.log.push(format!("cancel {}", sessions.render(key)));
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        _new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        let qty = new_qty.unwrap_or(order.qty);
        self.log.push(format!("modify {} {qty}", sessions.render(order.order_client_id)));
        Ok(())
    }
}

fn core_on(venue: Venue, symbol: &str) -> CoreThread<LogClient> {
    core_of(engine_on(venue, symbol, LogClient::default()), Vec::new(), CoreConfig::default())
}

/// A long `size` on `venue` `symbol`.
fn hold<C: ExecutionClient>(c: &mut CoreThread<C>, venue: Venue, symbol: &str, size: f64) {
    c.hot.engine.account.positions.insert(
        (InstrumentKey::new(venue, symbol), PositionSide::Both),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
}

/// Rest `id`, a sell of `qty` on `venue` `symbol`: a limit at 150 (a take-profit above the market) or a stop at 90 (a
/// stop-loss below it), flagged `reduce_only` or not.
fn rest_sell<C: ExecutionClient>(
    c: &mut CoreThread<C>,
    (venue, symbol): (Venue, &str),
    id: &str,
    (kind, qty, reduce_only): (OrderType, f64, bool),
) {
    let (price, trigger_price) =
        if kind == OrderType::Stop { (None, Some(90.0)) } else { (Some(150.0), None) };
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(id),
            venue,
            symbol: symbol.into(),
            side: -1,
            qty,
            order_type: kind,
            price,
            trigger_price,
            reduce_only,
            ..Default::default()
        })),
        0,
    );
}

fn flatten<C: ExecutionClient>(c: &mut CoreThread<C>, venue: Venue, symbol: &str, now: i64) {
    c.apply_intent(OrderIntent::Flatten { venue, symbol: symbol.into(), account: None }, now);
}

/// The flatten's leg: the last order sent, a reduce-only market sell of `qty`.
fn assert_leg(c: &CoreThread<LogClient>, qty: f64) {
    let leg = c.hot.engine.client.sent.last().expect("the leg was sent");
    assert_eq!(
        (leg.side, leg.qty, &leg.order_type, leg.reduce_only),
        (-1, qty, &OrderType::Market, true),
        "{leg:?}"
    );
}

/// The `orders` the one note `word` named.
fn named(c: &CoreThread<LogClient>, word: &str) -> String {
    let said = said_note(c, word);
    assert_eq!(said.len(), 1, "{word} said once: {:?}", c.hot.recent);
    param(&said[0], "orders")
}

/// **The defect, on binance at `Active`**: an unflagged take-profit sell 5 rests beside a long 5. The flatten's leg
/// closes the long, then the take-profit fills and the account is short 5. It is cancelled BEFORE the leg is sent.
#[test]
fn an_unflagged_take_profit_on_binance_is_cancelled_before_the_flatten_leg() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[..2], ["submit tp", "cancel tp"], "the take-profit goes first: {log:?}");
    assert!(log[2].starts_with("submit "), "then the leg: {log:?}");
    assert_leg(&c, 5.0);
    assert_eq!(named(&c, TAKEN), "tp");
}

/// A take-profit FLAGGED `reduce_only` on binance, which writes the flag on the wire: the venue clips it once the
/// position is flat, so it cannot reverse it and stays.
#[test]
fn a_flagged_take_profit_on_binance_stays_because_the_venue_clips_it() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, true));
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 2, "no cancel: {log:?}");
    assert_eq!(log[0], "submit tp");
    assert_leg(&c, 5.0);
    assert!(said_note(&c, TAKEN).is_empty(), "{:?}", c.hot.recent);
}

/// A FLAGGED take-profit on alpaca, whose adapter never reads the flag (`Venue::clips_reduce_only` is `false`, a plain order
/// goes out): the flag is no clip there, so it is taken like an unflagged one.
#[test]
fn a_flagged_close_on_a_venue_that_drops_the_flag_is_cancelled_before_the_leg() {
    let mut c = core_on(Venue::Alpaca, "AAPL");
    hold(&mut c, Venue::Alpaca, "AAPL", 5.0);
    rest_sell(&mut c, (Venue::Alpaca, "AAPL"), "tp", (OrderType::Limit, 5.0, true));
    flatten(&mut c, Venue::Alpaca, "AAPL", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[..2], ["submit tp", "cancel tp"], "{log:?}");
    assert_leg(&c, 5.0);
    assert_eq!(named(&c, TAKEN), "tp");
}

/// **A closed market**: oanda over a weekend. The close cannot fill until the open, so nothing is cancelled and a
/// warning names the take-profit that still rests; the leg goes to the venue as before.
#[test]
fn a_flatten_in_a_closed_market_cancels_nothing_and_names_what_rests() {
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 5.0);
    rest_sell(&mut c, (Venue::Oanda, "EUR_USD"), "tp", (OrderType::Limit, 5.0, false));
    flatten(&mut c, Venue::Oanda, "EUR_USD", SATURDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 2, "no cancel: {log:?}");
    assert!(!log.iter().any(|l| l.starts_with("cancel")), "{log:?}");
    assert_eq!(named(&c, LEFT_CLOSED), "tp");
    assert!(said_note(&c, TAKEN).is_empty());
}

/// **A gate denial**: the order-rate window is full, so the gate refuses the leg. Nothing is cancelled, a warning
/// names what rests, and the dry run that judged the leg took no slot of the window.
#[test]
fn a_flatten_the_gate_refuses_cancels_nothing_and_takes_no_throttle_slot() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    c.hot.engine.gate.limits.max_orders_per_window = Some(1);
    c.hot.engine.gate.limits.window_ms = 60_000;
    c.hot.engine.gate.set_throttle_times(vec![WEDNESDAY_NOON - 1]);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(c.hot.engine.client.log, ["submit tp"], "no cancel, and the gate refused the leg");
    assert_eq!(named(&c, LEFT_REFUSED), "tp");
    assert_eq!(c.hot.engine.gate.throttle_times(), vec![WEDNESDAY_NOON - 1], "no slot was taken");
}

/// **A stop-loss is protected until the close is certain**: an unflagged stop-loss sell rests under the long. While
/// the gate refuses the close it stays; once the close can go, it is cancelled first and the leg follows.
#[test]
fn a_stop_loss_stays_until_the_close_can_go() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "sl", (OrderType::Stop, 5.0, false));
    c.hot.engine.gate.limits.max_orders_per_window = Some(1);
    c.hot.engine.gate.limits.window_ms = 60_000;
    c.hot.engine.gate.set_throttle_times(vec![WEDNESDAY_NOON - 1]);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(
        c.hot.engine.client.log,
        ["submit sl"],
        "the stop-loss stays while the close is refused"
    );
    assert_eq!(named(&c, LEFT_REFUSED), "sl");
    // the window has passed: the close can go now
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON + 120_000);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[1], "cancel sl", "the stop-loss goes right before the leg: {log:?}");
    assert!(log[2].starts_with("submit "), "{log:?}");
    assert_leg(&c, 5.0);
}

/// **An order the core holds itself**: a PLAIN sell stop armed in the core's book, which on a flat book fires as an
/// opening (`submit_fired`) on any venue, binance included. The flatten disarms it.
#[test]
fn a_plain_arm_the_core_holds_is_disarmed_before_the_flatten_leg() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 5.0,
            price: Some(90.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    let arms = |c: &CoreThread<LogClient>| {
        c.cold.emulated.order_emulation_arms.values().map(|b| b.iter().count()).sum::<usize>()
    };
    assert_eq!(arms(&c), 1, "the stop is armed");
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(arms(&c), 0, "the flatten disarmed it");
    assert_leg(&c, 5.0);
    assert!(!named(&c, TAKEN).is_empty());
}

/// Hold `id` for its release far ahead: an unflagged sell of 5 on `venue` `symbol` the core sends at its time.
fn hold_for_release<C: ExecutionClient>(
    c: &mut CoreThread<C>,
    (venue, symbol): (Venue, &str),
    id: &str,
) {
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(id),
            venue,
            symbol: symbol.into(),
            side: -1,
            qty: 5.0,
            order_type: OrderType::Limit,
            price: Some(150.0),
            release: Some(vike_model::OrderRelease { at: 10 * WEDNESDAY_NOON, price: None }),
            ..Default::default()
        })),
        0,
    );
}

/// Arm a PLAIN sell stop of `qty` at 90 on binance BTCUSDT in the core's book.
fn arm_plain_stop<C: ExecutionClient>(c: &mut CoreThread<C>, qty: f64) {
    arm_plain_stop_on(c, (Venue::Binance, "BTCUSDT"), qty);
}

/// [`arm_plain_stop`] on `venue` `symbol`.
fn arm_plain_stop_on<C: ExecutionClient>(
    c: &mut CoreThread<C>,
    (venue, symbol): (Venue, &str),
    qty: f64,
) {
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue,
            symbol: symbol.into(),
            side: -1,
            qty,
            price: Some(90.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
}

/// The arms the core's book holds, by id.
fn arm_ids<C: ExecutionClient>(c: &CoreThread<C>) -> Vec<OrderIdKey> {
    c.cold.emulated.order_emulation_arms.values().flat_map(|b| b.iter().map(|(k, _)| k)).collect()
}

/// The sizes of the arms the core's book holds.
fn arm_sizes<C: ExecutionClient>(c: &CoreThread<C>) -> Vec<f64> {
    c.cold
        .emulated
        .order_emulation_arms
        .values()
        .flat_map(|b| b.iter().map(|(_, a)| a.order.size))
        .collect()
}

/// The flatten leg's id (the last order sent).
fn leg_name(c: &CoreThread<LogClient>) -> OrderClientId {
    let leg = c.hot.engine.client.sent.last().expect("the leg was sent");
    vike_order_sessions::test_support::name(leg.order_client_id)
}

/// Fold the venue's first `n` events of a fill of `qty` of `order_client_id` (`fill_events`: submitted, accepted,
/// the fill, its `OrderFilled`).
fn venue_says(
    c: &mut CoreThread<LogClient>,
    order: (&OrderClientId, &str, &str),
    fill: (i32, f64),
    n: usize,
) {
    let (order_client_id, venue, symbol) = order;
    for event in
        fill_events(order_client_id, venue, symbol, fill.0, fill.1, 100.0).into_iter().take(n)
    {
        c.dispatch(Ingest::Event(event));
    }
}

/// The venue fills `qty` of the live `order_client_id` on binance BTCUSDT in part: the fill (trade id `trade`) and its
/// `OrderPartiallyFilled` (`order_list.rs`'s `sell_fill`).
fn part_fill(
    c: &mut CoreThread<LogClient>,
    order_client_id: &OrderClientId,
    (side, qty): (i32, f64),
    trade: &'static str,
) {
    let events = fill_events(order_client_id, "binance", "BTCUSDT", side, qty, 100.0);
    let Some(Event::OrderFilled(mut f)) = events.last().cloned() else { unreachable!() };
    f.fill.trade_id = vike_model::events::TradeId::prefixed(trade, order_client_id);
    c.dispatch(Ingest::Event(Event::Fill(f.fill.clone())));
    c.dispatch(Ingest::Event(Event::OrderPartiallyFilled(
        vike_model::events::OrderPartiallyFilled {
            order_client_id: f.order_client_id,
            fill: f.fill,
            timestamp: 0,
        },
    )));
}

/// The venue cancels `order_client_id`.
fn venue_cancels(c: &mut CoreThread<LogClient>, order_client_id: OrderIdKey) {
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
}

/// The venue refuses the flatten leg.
fn reject_leg(c: &mut CoreThread<LogClient>) {
    let leg = c.hot.engine.client.sent.last().expect("the leg was sent").order_client_id;
    c.dispatch(Ingest::Event(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
        order_client_id: leg,
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderRejected(vike_model::events::OrderRejected {
        cause: None,
        order_client_id: leg,
        timestamp: 0,
        error: None,
    })));
}

/// An order HELD for its release (`held_release.rs`), an unflagged sell the core sends at its time: once sent after
/// the flatten it would open a short. The flatten PARKS it, unsent, while its close is out; once the close fills it is
/// ended for good (a journaled cancel), and nothing is said lost.
#[test]
fn an_order_held_for_its_release_is_parked_by_the_flatten_and_ended_once_it_fills() {
    let mut c = core_on(Venue::Deribit, "X");
    hold(&mut c, Venue::Deribit, "X", 5.0);
    hold_for_release(&mut c, (Venue::Deribit, "X"), "later");
    let (held, _) = c.cold.held_releases.iter().next().expect("the core holds it");
    flatten(&mut c, Venue::Deribit, "X", WEDNESDAY_NOON);
    assert_eq!(c.cold.held_releases.len(), 1, "parked, not ended");
    assert!(
        c.close_parked(held) && c.rare & RARE_WORKS_ORDERS != 0,
        "parked by the close, settled at the boundary"
    );
    assert_leg(&c, 5.0);
    assert_eq!(named(&c, TAKEN), "later");
    // the close fills whole: the position is flat
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "deribit", "X"), (-1, 5.0), 4);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(c.cold.held_releases.is_empty(), "ended once the close filled");
    assert!(c.cold.takes.is_empty());
    assert!(said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
}

/// **A close that ends unfilled gives back what the core held** (the venue refuses the leg, the long 10 stands): the
/// plain stop sell 5 is armed again under its own id and the sell 5 held for its release is held as it was (no longer
/// parked), together no more than the long; the take-profit the flatten cancelled at the venue, which is not placed
/// again, is named in ONE `PROTECTION LOST` note.
#[test]
fn a_flatten_whose_close_is_refused_puts_back_what_the_core_held_and_says_the_venue_orders_lost() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    // accepted at the venue, so its cancel is answered there
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    arm_plain_stop(&mut c, 5.0);
    hold_for_release(&mut c, (Venue::Binance, "BTCUSDT"), "later");
    let armed = arm_ids(&c);
    assert_eq!(armed.len(), 1);
    let (held, _) = c.cold.held_releases.iter().next().expect("the core holds it");
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(arm_ids(&c).is_empty(), "the flatten disarmed the stop");
    assert!(c.close_parked(held));
    assert!(
        c.hot.engine.client.log.contains(&"cancel tp".to_string()),
        "{:?}",
        c.hot.engine.client.log
    );
    // the venue confirms the take-profit's cancel (until then the take waits: the answer says whether it rests)
    venue_cancels(&mut c, key("tp"));
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(arm_ids(&c), armed, "the stop is armed again under its id");
    assert!(c.cold.emulated.cond_engine.get(armed[0]).is_some(), "with its row");
    assert_eq!(c.cold.held_releases.len(), 1, "the held order is held as it was");
    assert!(!c.close_parked(held) && c.cold.takes.is_empty(), "and no longer parked");
    assert_eq!(named(&c, LOST), "tp");
}

/// **The SYMBOL's calendar judges the open** (`CoreConfig::series_calendar`, the host's answer for its market): a
/// binance symbol the host states as an FX week's market, flattened on a Saturday, cancels nothing and says what rests,
/// though binance's own calendar never closes.
#[test]
fn a_flatten_in_a_market_its_symbols_calendar_closes_cancels_nothing() {
    let config = CoreConfig {
        series_calendar: Some(Box::new(|_: vike_model::SeriesKey| {
            Some(vike_venues::session::FX_WEEK)
        })),
        ..CoreConfig::default()
    };
    let mut c =
        core_of(engine_on(Venue::Binance, "BTCUSDT", LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    flatten(&mut c, Venue::Binance, "BTCUSDT", SATURDAY_NOON);
    assert!(
        !c.hot.engine.client.log.iter().any(|l| l.starts_with("cancel")),
        "{:?}",
        c.hot.engine.client.log
    );
    assert_eq!(named(&c, LEFT_CLOSED), "tp");
    assert!(c.cold.takes.is_empty());
}

/// A bracket's entry, a buy of 2 at 100 on binance BTCUSDT, accepted and part-filled 1: the long 1 a flatten closes,
/// its stop-loss and take-profit sells still held for the whole 2. The entry's id.
fn part_filled_bracket(c: &mut CoreThread<LogClient>) -> OrderClientId {
    let spec = vike_model::OrderBracket {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    let entry = ids[0].clone();
    venue_says(c, (&entry, "binance", "BTCUSDT"), (1, 1.0), 2);
    part_fill(c, &entry, (1, 1.0), "t-");
    assert_eq!(c.cold.held_orders.len(), 2, "PREMISE: both exits still held");
    entry
}

/// **A bracket's entry part-filled** (a buy of 2, 1 filled: the long the flatten closes) still holds its stop-loss and
/// take-profit sells for the whole 2: once its remainder fills after the flatten they come out at 2 beside a long 1.
/// The flatten cancels the remainder before its leg and drops the held exits at once. When the venue then refuses the
/// leg, the long 1 still stands without its stop-loss: the `PROTECTION LOST` note names the dropped exits, so the
/// operator learns the stop-loss is gone, and never the entry (an opening, not protection: M3).
#[test]
fn a_flatten_cancels_a_part_filled_brackets_entry_and_drops_its_held_exits() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    let entry = part_filled_bracket(&mut c);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    let cancel =
        log.iter().position(|l| *l == format!("cancel {entry}")).expect("the entry is cancelled");
    assert_eq!(cancel, log.len() - 2, "right before the leg: {log:?}");
    assert_leg(&c, 1.0);
    assert_eq!(named(&c, TAKEN), entry.as_str());
    assert!(c.cold.held_orders.is_empty(), "the take dropped the exits, not the cancel's answer");
    venue_cancels(&mut c, key(entry.as_str()));
    assert!(c.cold.held_orders.is_empty());
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    let said = said_note(&c, LOST);
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    assert_eq!(param(&said[0], "count"), "2", "its two dropped exits: {:?}", c.hot.recent);
}

/// **An entry whose cancel is refused is never a close** (M3): the part-filled bracket's entry (a buy: the other side)
/// still rests after the venue refused its cancel, and the venue refuses the leg. It is cancelled again, never counted
/// against the long 1's room nor said to protect it; the `PROTECTION LOST` note names its two dropped exits.
#[test]
fn a_failed_close_cancels_a_refused_entry_again_and_never_names_it_protection() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    let entry = part_filled_bracket(&mut c);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    venue_refuses_cancel(&mut c, key(entry.as_str()));
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    let cancel = format!("cancel {entry}");
    let log = &c.hot.engine.client.log;
    assert_eq!(log.iter().filter(|l| **l == cancel).count(), 2, "cancelled again: {log:?}");
    for word in [STILL_RESTING, CANCEL_REFUSED, UNCONFIRMED] {
        assert!(said_note(&c, word).is_empty(), "{word}: {:?}", c.hot.recent);
    }
    let lost = said_note(&c, LOST);
    assert!(lost.len() == 1 && param(&lost[0], "count") == "2", "the exits: {:?}", c.hot.recent);
    assert!(c.cold.takes.is_empty());
}

/// **The remainder fills during the cancel** (ruling I1): the entry's last 1 fills before the flatten's cancel of it
/// lands. Its exits were dropped at the take, so none comes out at the entry's whole size of 2.
#[test]
fn an_entrys_remainder_that_fills_during_its_cancel_releases_no_exit() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    let entry = part_filled_bracket(&mut c);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let sent = c.hot.engine.client.log.len();
    // the remainder: a second trade of the entry, and its `OrderFilled`
    let events = fill_events(&entry, "binance", "BTCUSDT", 1, 1.0, 100.0);
    let Some(Event::OrderFilled(mut f)) = events.last().cloned() else { unreachable!() };
    f.fill.trade_id = vike_model::events::TradeId::prefixed("t2-", &entry);
    c.dispatch(Ingest::Event(Event::Fill(f.fill.clone())));
    c.dispatch(Ingest::Event(Event::OrderFilled(f)));
    let log = &c.hot.engine.client.log;
    assert!(!log[sent..].iter().any(|l| l.starts_with("submit")), "no exit came out: {log:?}");
    assert!(c.cold.held_orders.is_empty());
}

/// **A partial close keeps the stops first and cuts down what does not fit** (the margin call's, one mount's share): a
/// long 10 on binance with a stop-loss sell 4 and a take-profit sell 10, both unflagged, and a close of 5. What stays
/// after it is 5: the stop-loss fits whole and stays, and the take-profit is cut to the 1 left by binance's in-place
/// modify, never cancelled.
#[test]
fn a_partial_close_keeps_the_stop_loss_first_and_cuts_the_take_profit_down_to_what_is_left() {
    let c = cut_take_profit();
    let log = &c.hot.engine.client.log;
    assert!(!log.iter().any(|l| l.starts_with("cancel")), "nothing cancelled: {log:?}");
    assert!(log.contains(&"modify tp 1".to_string()), "the take-profit is cut to 1: {log:?}");
    assert_leg(&c, 5.0);
    assert_eq!(named(&c, TAKEN), "tp");
}

/// The partial close above: a long 10 on binance, an unflagged stop-loss sell 4 and take-profit sell 10 accepted, and
/// a close of 5 that cuts the take-profit to 1.
fn cut_take_profit() -> CoreThread<LogClient> {
    cut_take_profit_of(core_on(Venue::Binance, "BTCUSDT"))
}

/// [`cut_take_profit`] on the binance core `c` as it stands.
fn cut_take_profit_of(mut c: CoreThread<LogClient>) -> CoreThread<LogClient> {
    hold(&mut c, Venue::Binance, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 10.0, false));
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "sl", (OrderType::Stop, 4.0, false));
    for id in ["tp", "sl"] {
        let order = vike_order_sessions::test_support::name(key(id));
        venue_says(&mut c, (&order, "binance", "BTCUSDT"), (-1, 0.0), 2);
    }
    let req = OrderRequest {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 5.0,
        order_type: OrderType::Market,
        reduce_only: true,
        timestamp: WEDNESDAY_NOON,
        ..Default::default()
    };
    let route = (EngineRoute::Engine(0), None);
    let _ = c.send_close(0, req, route, vike_model::OrderCancelIntent::Unspecified, WEDNESDAY_NOON);
    c
}

/// **A cut the venue refuses is taken whole** (ruling: a refused cut): the take-profit's cut to 1 is refused, so it
/// rests whole at 10 and would reverse what the close leaves. Not before the venue answers; once it refuses, the
/// take-profit is cancelled, and the take stays with its close.
#[test]
fn a_cut_the_venue_refuses_is_cancelled_whole() {
    let mut c = cut_take_profit();
    c.settle_takes(WEDNESDAY_NOON + 1);
    let cancelled =
        |c: &CoreThread<LogClient>| c.hot.engine.client.log.contains(&"cancel tp".to_string());
    assert!(!cancelled(&c), "the cut is not answered yet: {:?}", c.hot.engine.client.log);
    c.dispatch(Ingest::Event(Event::OrderModifyRejected(
        vike_model::events::OrderModifyRejected {
            order_client_id: key("tp"),
            timestamp: 0,
            denial: None,
            error: None,
        },
    )));
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert!(cancelled(&c), "the refused cut is taken whole: {:?}", c.hot.engine.client.log);
    assert!(!c.hot.engine.client.log.contains(&"cancel sl".to_string()), "the stop-loss stays");
    assert_eq!(c.cold.takes.len(), 1, "kept until its close ends");
}

/// **A cut taken whole is no longer counted as kept** (M4): the partial close above beside a sell 5 held for its release,
/// which the take parks; the venue refuses the cut, so the take-profit is taken whole, and its cancel lands. The leg fills
/// 4.5 and ends: beside the long 5.5 left only the stop-loss 4 rests, so the held sell goes back whole, never cut by the
/// take-profit's 1 that no longer rests.
#[test]
fn a_cut_taken_whole_no_longer_counts_as_kept() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold_for_release(&mut c, (Venue::Binance, "BTCUSDT"), "later");
    let mut c = cut_take_profit_of(c);
    assert!(c.close_parked(c.cold.held_releases.iter().next().expect("held").0), "PREMISE");
    c.dispatch(Ingest::Event(Event::OrderModifyRejected(
        vike_model::events::OrderModifyRejected {
            order_client_id: key("tp"),
            timestamp: 0,
            denial: None,
            error: None,
        },
    )));
    c.settle_takes(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert!(log.contains(&"cancel tp".to_string()), "PREMISE: taken whole: {log:?}");
    venue_cancels(&mut c, key("tp"));
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    part_fill(&mut c, &leg, (-1, 4.5), "t-");
    venue_cancels(&mut c, key(leg.as_str()));
    c.settle_takes(WEDNESDAY_NOON + 2);
    let held: Vec<f64> = c.cold.held_releases.iter().map(|(_, h)| h.request.qty).collect();
    assert_eq!(held, [5.0], "the held sell is back whole: {:?}", c.hot.recent);
    assert_eq!(named(&c, LOST), "tp");
    assert!(c.cold.takes.is_empty());
}

/// **A refused cut beside a close that filled nothing stays as it rests** (M3): the take-profit's cut to 1 is refused
/// and the venue refuses the close too. The long 10 still stands, so the whole take-profit still protects it: it is not
/// cancelled and not said lost.
#[test]
fn a_cut_the_venue_refuses_stays_whole_when_the_close_filled_nothing() {
    let mut c = cut_take_profit();
    c.dispatch(Ingest::Event(Event::OrderModifyRejected(
        vike_model::events::OrderModifyRejected {
            order_client_id: key("tp"),
            timestamp: 0,
            denial: None,
            error: None,
        },
    )));
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert!(!log.contains(&"cancel tp".to_string()), "the take-profit rests whole: {log:?}");
    assert!(said_note(&c, LOST).is_empty(), "nothing is lost: {:?}", c.hot.recent);
    assert!(c.cold.takes.is_empty(), "the take is settled");
}

/// **A part-filled close puts back only what is still open, each class apart** (ruling: put-back after a part fill;
/// I3): a long 5 with a plain stop sell 5 armed and a limit sell 5 held for its release (a take-profit); the flatten
/// takes both, its leg fills 2 and is cancelled. The long 3 left gets the stop back at 3 in the stops' room and the
/// held sell cut to 3 in the take-profits', and `PROTECTION LOST` names both cuts. Never more than the position goes
/// back in either class.
#[test]
fn a_part_filled_close_puts_back_only_what_is_still_open_the_stops_first() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    arm_plain_stop(&mut c, 5.0);
    hold_for_release(&mut c, (Venue::Binance, "BTCUSDT"), "later");
    let armed = arm_ids(&c);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(arm_ids(&c).is_empty() && c.cold.held_releases.len() == 1, "taken, held parked");
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    part_fill(&mut c, &leg, (-1, 2.0), "t-");
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.takes.len(), 1, "a part-filled close keeps what it took");
    venue_cancels(&mut c, key(leg.as_str()));
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert_eq!(arm_ids(&c), armed, "the stop is back under its id");
    let sizes: Vec<f64> = c
        .cold
        .emulated
        .order_emulation_arms
        .values()
        .flat_map(|b| b.iter().map(|(_, a)| a.order.size))
        .collect();
    assert_eq!(sizes, [3.0], "at what is still open");
    let held: Vec<f64> = c.cold.held_releases.iter().map(|(_, h)| h.request.qty).collect();
    assert_eq!(held, [3.0], "the held sell is cut to what is still open: {:?}", c.hot.recent);
    let lost = said_note(&c, LOST);
    assert!(lost.len() == 1 && param(&lost[0], "count") == "2", "both cuts: {:?}", c.hot.recent);
    assert!(param(&lost[0], "orders").contains("later (cut to 3)"), "{:?}", c.hot.recent);
}

/// A take-profit sell `size` accepted at binance beside a long `size`, the flatten sent, and the venue REFUSING the
/// take-profit's cancel: it still rests.
fn refused_cancel_beside_a_flatten(size: f64) -> CoreThread<LogClient> {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", size);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, size, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(
        c.hot.engine.client.log.contains(&"cancel tp".to_string()),
        "{:?}",
        c.hot.engine.client.log
    );
    c.dispatch(Ingest::Event(Event::OrderCancelRejected(
        vike_model::events::OrderCancelRejected {
            order_client_id: key("tp"),
            timestamp: 0,
            error: None,
        },
    )));
    c
}

/// How many cancels of `tp` reached the venue.
fn tp_cancels(c: &CoreThread<LogClient>) -> usize {
    c.hot.engine.client.log.iter().filter(|l| *l == "cancel tp").count()
}

/// **A taken order whose cancel is refused is cancelled again once the close FILLS** (I2): flat now, the take-profit
/// that still rests would open a short. Its cancel goes again, and ONE note names it.
#[test]
fn a_take_profit_whose_cancel_is_refused_is_cancelled_again_once_the_close_fills() {
    let mut c = refused_cancel_beside_a_flatten(5.0);
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 5.0), 4);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(tp_cancels(&c), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
    assert!(c.cold.takes.is_empty());
}

/// **A taken order whose cancel is refused is not called lost when the close fails** (M1): it still rests and still
/// protects the long 5 that stands, so it is named as resting, never in `PROTECTION LOST` (whose advice to place the
/// protection again would place it twice), and it is not cancelled again.
#[test]
fn a_take_profit_whose_cancel_is_refused_is_said_resting_not_lost_when_the_close_fails() {
    let mut c = refused_cancel_beside_a_flatten(5.0);
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(said_note(&c, LOST).is_empty(), "nothing is lost: {:?}", c.hot.recent);
    assert_eq!(named(&c, STILL_RESTING), "tp");
    assert_eq!(tp_cancels(&c), 1, "not cancelled again");
    assert!(c.cold.takes.is_empty());
}

/// **A live core that lost the close's row in a restart waits for the fresh book** (M5): a take restored with a leg its
/// book holds no row of, on an account that owes its first reconcile pass, is neither judged nor put back on the long 5
/// the restored book still shows. Once the pass has landed and the book reads flat (the close filled while the node was
/// down), it ends, and the stop it took is never armed again.
#[test]
fn a_restored_take_whose_close_the_book_lost_waits_for_the_first_pass() {
    let mut first = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut first, Venue::Binance, "BTCUSDT", 5.0);
    arm_plain_stop(&mut first, 5.0);
    flatten(&mut first, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let mut rows = first.takes_for_snap();
    assert!(
        rows.len() == 1 && rows[0].arms.len() == 1,
        "PREMISE: the take holds the stop: {rows:?}"
    );
    rows[0].order = Some(key("gone"));
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Binance);
    let config =
        CoreConfig { takes: rows, first_pass_owed: vec![account], ..CoreConfig::default() };
    let mut c =
        core_of(engine_on(Venue::Binance, "BTCUSDT", LogClient::default()), Vec::new(), config);
    assert!(!c.hot.engine.registry.frees_finished(), "PREMISE: a live core");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(arm_ids(&c).is_empty(), "nothing put back by the stale book");
    assert_eq!(c.cold.takes.len(), 1, "kept until the pass");
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "binance",
        None,
        Vec::new(),
        Vec::new(),
    ));
    hold(&mut c, Venue::Binance, "BTCUSDT", 0.0);
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert!(arm_ids(&c).is_empty(), "the close filled: the stop stays taken");
    assert!(c.cold.takes.is_empty());
}

/// **The put-back cuts an order held for its release down to what is open, and names the cut** (a journaled modify; I3):
/// a long 3 with a plain stop sell 3 armed and a sell 5 held for its release (a take-profit); the flatten takes both and
/// the venue refuses its leg. The stop goes back whole in the stops' room; the held sell is cut to the 3 open in the
/// take-profits', and `PROTECTION LOST` says so.
#[test]
fn a_failed_close_cuts_a_held_order_down_to_what_is_open_and_names_the_cut() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 3.0);
    arm_plain_stop(&mut c, 3.0);
    hold_for_release(&mut c, (Venue::Binance, "BTCUSDT"), "later");
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(arm_ids(&c).is_empty(), "PREMISE: the stop is taken");
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(arm_sizes(&c), [3.0], "the stop is back whole");
    let held: Vec<f64> = c.cold.held_releases.iter().map(|(_, h)| h.request.qty).collect();
    assert_eq!(held, [3.0], "the held sell is cut to what is open: {:?}", c.hot.recent);
    assert_eq!(named(&c, LOST), "later (cut to 3)");
}

/// An emulated PEGGED sell of 3 on bybit (no pegged kind: the core works it, nothing sent before a touch) beside a long
/// `long`, the flatten sent, its leg refused by the venue and the take settled. The parent's id.
fn pegged_sell_beside_a_refused_flatten(long: f64) -> (CoreThread<LogClient>, OrderClientId) {
    let mut c = core_on(Venue::Bybit, "BTCUSDT");
    hold(&mut c, Venue::Bybit, "BTCUSDT", long);
    let pegged = OrderRequest {
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 3.0,
        order_type: OrderType::Pegged,
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 }),
        ..Default::default()
    };
    let parent = c.apply_intent(OrderIntent::Submit(Box::new(pegged)), 0).pop().expect("its id");
    assert_eq!(c.cold.emulated.working.len(), 1, "PREMISE: the core works it");
    flatten(&mut c, Venue::Bybit, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(named(&c, TAKEN), parent.as_str());
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    (c, parent)
}

/// **An emulated parent goes back only whole** (`put_back`'s parked branch; it is never modified): beside a long 5 the
/// pegged sell 3 fits and is worked again; beside a long 2 it does not, so it is ended and said lost, never cut.
#[test]
fn a_failed_close_puts_an_emulated_parent_back_only_whole() {
    let (c, _) = pegged_sell_beside_a_refused_flatten(5.0);
    assert_eq!(c.cold.emulated.working.len(), 1, "it fits: back whole");
    assert!(c.cold.takes.is_empty() && said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
    let (c, parent) = pegged_sell_beside_a_refused_flatten(2.0);
    assert!(c.cold.emulated.working.is_empty(), "it does not fit: ended");
    assert_eq!(named(&c, LOST), parent.as_str());
}

/// **The margin-call liquidation** takes the same step: a long 10 on the sim venue (whose row clips nothing) breaches,
/// and its unflagged take-profit of 10 is cancelled before the liquidation's close of 10.
#[test]
fn a_margin_call_liquidation_cancels_the_take_profit_before_its_close() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let mut c = core_of(sim_engine_with(LogClient::default()), Vec::new(), CoreConfig::default());
    c.hot.config.seed_cash = 100.0;
    hold(&mut c, Venue::Sim, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Sim, "BTCUSDT"), "tp", (OrderType::Limit, 10.0, false));
    c.hot.engine.price_board.set_quote(InstrumentKey::new(Venue::Sim, "BTCUSDT"), 40.0, 40.5, 1);
    // equity 100 + 10·(40 − 100) = −500 against a margin of 20: the whole long is liquidated
    c.sweep_margin_call(&config, 3);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[..2], ["submit tp", "cancel tp"], "the take-profit goes first: {log:?}");
    assert_leg(&c, 10.0);
    assert_eq!(named(&c, TAKEN), "tp");
}

/// A long 10 on the sim venue with a take-profit sell 6 resting and a plain stop sell 10 armed, the account breached so
/// that the margin call closes 4 of it: the take keeps the take-profit (the 6 left after the leg) and takes the stop.
fn margin_call_beside_a_kept_take_profit() -> CoreThread<LogClient> {
    let mut c = core_of(sim_engine_with(LogClient::default()), Vec::new(), CoreConfig::default());
    c.hot.config.seed_cash = 300.0;
    hold(&mut c, Venue::Sim, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Sim, "BTCUSDT"), "tp", (OrderType::Limit, 6.0, false));
    arm_plain_stop_on(&mut c, (Venue::Sim, "BTCUSDT"), 10.0);
    c.hot.engine.price_board.set_quote(InstrumentKey::new(Venue::Sim, "BTCUSDT"), 100.0, 100.0, 1);
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.5,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    // equity 300 against a margin of 10·100·0.5 = 500: (500 − 300) / 50 = 4 is closed
    c.sweep_margin_call(&config, 3);
    assert_leg(&c, 4.0);
    assert!(
        arm_ids(&c).is_empty() && tp_cancels(&c) == 0,
        "PREMISE: {:?}",
        c.hot.engine.client.log
    );
    c
}

/// **A restored take puts back what the live core would** (round 7, I3 on a restored take): beside the kept take-profit
/// 6, the failed margin call's stop goes back whole at 10 on the live core, and on a core restarted from the take's row
/// too (the row keeps the stops' part of what the take kept): never cut to the 4 the take-profit's 6 leaves, which only
/// a take-profit's room holds.
#[test]
fn a_restored_take_puts_the_stop_back_as_the_live_core_does_beside_a_kept_take_profit() {
    let mut live = margin_call_beside_a_kept_take_profit();
    let mut rows = live.takes_for_snap();
    assert!(rows.len() == 1 && rows[0].kept == 6.0 && rows[0].arms.len() == 1, "PREMISE: {rows:?}");
    reject_leg(&mut live);
    live.settle_takes(4);
    assert_eq!(arm_sizes(&live), [10.0], "the live core: back whole: {:?}", live.hot.recent);
    // the restart: the leg never reached the venue
    rows[0].order = None;
    let config = CoreConfig { takes: rows, ..CoreConfig::default() };
    let mut c = core_of(sim_engine_with(LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Sim, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Sim, "BTCUSDT"), "tp", (OrderType::Limit, 6.0, false));
    c.settle_takes(4);
    assert_eq!(arm_sizes(&c), [10.0], "restored: back whole too: {:?}", c.hot.recent);
    assert!(said_note(&c, LOST).is_empty(), "nothing lost: {:?}", c.hot.recent);
    assert!(c.cold.takes.is_empty());
}

/// The venue refuses `order_client_id`'s cancel.
fn venue_refuses_cancel(c: &mut CoreThread<LogClient>, order_client_id: OrderIdKey) {
    c.dispatch(Ingest::Event(Event::OrderCancelRejected(
        vike_model::events::OrderCancelRejected { order_client_id, timestamp: 0, error: None },
    )));
}

/// **A part-filled close cancels again a refused order larger than what is still open** (M2): the take-profit sell 10
/// beside a long 10 whose cancel the venue refused rests whole, and the leg fills 6 and ends. The long 4 left would turn
/// into a short 6 once the take-profit fills, so it is cancelled again and named as such, never said to protect.
#[test]
fn a_part_filled_close_cancels_again_a_refused_order_larger_than_what_is_still_open() {
    let mut c = refused_cancel_beside_a_flatten(10.0);
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    part_fill(&mut c, &leg, (-1, 6.0), "t-");
    venue_cancels(&mut c, key(leg.as_str()));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(tp_cancels(&c), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
    assert!(
        said_note(&c, STILL_RESTING).is_empty(),
        "it would reverse, not protect: {:?}",
        c.hot.recent
    );
    assert!(c.cold.takes.is_empty());
}

/// A take restored on a live core whose account owes its first reconcile pass: the flatten took the take-profit sell 5
/// beside a long 5 and its cancel went, then the node died before its leg was minted. The restored book still shows the
/// take-profit accepted, whatever its cancel did while the node was down.
fn restored_take_of_a_cancelled_take_profit() -> CoreThread<LogClient> {
    restored_take_on(Venue::Binance, LogClient::default(), false)
}

/// [`restored_take_of_a_cancelled_take_profit`] on `venue`, the restarted core's client `client`; `stop`: the flatten
/// took a plain stop sell 5 armed beside the take-profit too.
fn restored_take_on(venue: Venue, client: LogClient, stop: bool) -> CoreThread<LogClient> {
    let mut first = core_on(venue, "BTCUSDT");
    hold(&mut first, venue, "BTCUSDT", 5.0);
    rest_sell(&mut first, (venue, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut first, (&tp, venue.word(), "BTCUSDT"), (-1, 0.0), 2);
    if stop {
        arm_plain_stop_on(&mut first, (venue, "BTCUSDT"), 5.0);
    }
    flatten(&mut first, venue, "BTCUSDT", WEDNESDAY_NOON);
    let mut rows = first.takes_for_snap();
    assert!(rows.len() == 1 && rows[0].venue_orders == [key("tp")], "PREMISE: {rows:?}");
    assert_eq!(rows[0].arms.len(), usize::from(stop), "PREMISE: {rows:?}");
    rows[0].order = None;
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(venue);
    let config =
        CoreConfig { takes: rows, first_pass_owed: vec![account], ..CoreConfig::default() };
    let mut c = core_of(engine_on(venue, "BTCUSDT", client), Vec::new(), config);
    hold(&mut c, venue, "BTCUSDT", 5.0);
    rest_sell(&mut c, (venue, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    venue_says(&mut c, (&tp, venue.word(), "BTCUSDT"), (-1, 0.0), 2);
    let live = c
        .hot
        .engine
        .registry
        .live_numbered()
        .any(|(_, k, mo)| k == key("tp") && mo.status.is_live());
    assert!(live, "PREMISE: the restored book shows the take-profit");
    c
}

/// [`restored_take_on`] `venue` after a restart of BOTH hubs, and the first pass that lists the take-profit live as
/// `venue` lists it then (I1): ig's row names no id of ours (its venue order id joins it), hyperliquid's names the
/// order's wire hash (`wire_id_for`).
fn restored_beside_both_hubs(venue: Venue, stop: bool) -> CoreThread<LogClient> {
    let wire = venue == Venue::Hyperliquid;
    let mut c = restored_take_on(venue, LogClient { wire, ..LogClient::default() }, stop);
    let tp = vike_order_sessions::test_support::name(key("tp"));
    let mut row = crate::runtime::restore_tests::report_on(
        venue.word(),
        &tp,
        vike_model::OrderStatus::Accepted,
    );
    row.order_client_id = wire.then(|| key("0xtp"));
    let pass = crate::runtime::restore_tests::pass_for(venue.word(), None, vec![row], Vec::new());
    c.reconcile_reports(pass);
    c
}

/// **A restored take reads an order the pass names without our id** (I1, scenario A): the take-profit whose cancel never
/// reached the venue rests, and the close filled while the node was down (the book reads flat). It is cancelled again and
/// named, never left on the flat book, where it would open a short.
#[test]
fn a_restored_take_cancels_again_what_the_pass_lists_without_our_id_once_the_book_is_flat() {
    for venue in [Venue::Ig, Venue::Hyperliquid] {
        let mut c = restored_beside_both_hubs(venue, false);
        hold(&mut c, venue, "BTCUSDT", 0.0);
        c.settle_takes(WEDNESDAY_NOON + 1);
        assert_eq!(tp_cancels(&c), 1, "{venue}: cancelled again: {:?}", c.hot.engine.client.log);
        assert_eq!(named(&c, CANCEL_REFUSED), "tp", "{venue}");
        assert!(c.cold.takes.is_empty(), "{venue}");
    }
}

/// **…and names it resting when the close failed** (I1, scenario B): the long 5 stands, so the take-profit still protects
/// it: it is said resting, never lost (whose advice would place it twice), and the plain stop goes back whole beside it,
/// in its own class (I3).
#[test]
fn a_restored_take_names_what_the_pass_lists_without_our_id_resting_beside_its_stop() {
    for venue in [Venue::Ig, Venue::Hyperliquid] {
        let mut c = restored_beside_both_hubs(venue, true);
        c.settle_takes(WEDNESDAY_NOON + 1);
        assert_eq!(named(&c, STILL_RESTING), "tp", "{venue}");
        assert!(said_note(&c, LOST).is_empty(), "{venue}: nothing lost: {:?}", c.hot.recent);
        assert_eq!(tp_cancels(&c), 0, "{venue}: not cancelled again");
        assert_eq!(arm_sizes(&c), [5.0], "{venue}: the stop is back: {:?}", c.hot.recent);
        assert!(c.cold.takes.is_empty(), "{venue}");
    }
}

/// **A live row outranks a terminal duplicate** (round 7: the order restore's own join): the first pass lists the
/// take-profit twice, an old canceled row before its live one, as a venue history lists a replaced order beside its
/// live successor. It rests, as the order restore reads it: said resting beside the long 5 that stands, never lost.
#[test]
fn a_restored_take_reads_a_live_row_over_a_terminal_duplicate() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    let tp = vike_order_sessions::test_support::name(key("tp"));
    let row = |status| crate::runtime::restore_tests::report_on("binance", &tp, status);
    let rows = vec![row(vike_model::OrderStatus::Canceled), row(vike_model::OrderStatus::Accepted)];
    c.reconcile_reports(crate::runtime::restore_tests::pass_for("binance", None, rows, Vec::new()));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(named(&c, STILL_RESTING), "tp");
    assert!(said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
}

/// **A venue order id joins only on its own symbol** (round 7: the order restore's own join): after a restart of both
/// hubs the ig pass lists a working order with no id of ours under the take-profit's venue order id, on another
/// symbol. It is another order, so the take-profit stays unconfirmed, never said resting.
#[test]
fn a_restored_take_joins_no_row_of_another_symbol_by_its_venue_order_id() {
    let mut c = restored_take_on(Venue::Ig, LogClient::default(), false);
    let tp = vike_order_sessions::test_support::name(key("tp"));
    let mut row =
        crate::runtime::restore_tests::report_on("ig", &tp, vike_model::OrderStatus::Accepted);
    (row.order_client_id, row.symbol) = (None, "ETHUSDT".into());
    c.reconcile_reports(crate::runtime::restore_tests::pass_for("ig", None, vec![row], Vec::new()));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(named(&c, UNCONFIRMED), "tp");
    assert!(said_note(&c, STILL_RESTING).is_empty(), "{:?}", c.hot.recent);
}

/// **A restored take waits for the first pass, and a cancel that landed is then protection lost** (M1): the stale book
/// says the take-profit rests, so nothing is said by it; once the pass read the venue's orders back and the cancel had
/// landed, the take-profit is named in `PROTECTION LOST`, never "still resting".
#[test]
fn a_restored_take_waits_for_the_first_pass_and_names_a_cancel_that_landed_lost() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(
        said_note(&c, STILL_RESTING).is_empty(),
        "nothing said by the stale book: {:?}",
        c.hot.recent
    );
    assert_eq!(c.cold.takes.len(), 1, "it waits for the pass");
    venue_cancels(&mut c, key("tp"));
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "binance",
        None,
        Vec::new(),
        Vec::new(),
    ));
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert_eq!(named(&c, LOST), "tp");
    assert!(said_note(&c, STILL_RESTING).is_empty() && said_note(&c, UNCONFIRMED).is_empty());
    assert!(c.cold.takes.is_empty());
}

/// **A restored take with no pass by the bound names what rests UNCONFIRMED** (M1, M3): it settles on the stale book,
/// and the take-profit it shows is never said to protect.
#[test]
fn a_restored_take_with_no_pass_by_the_bound_names_what_rests_unconfirmed() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.takes.len(), 1, "it waits for the pass");
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert_eq!(named(&c, UNCONFIRMED), "tp");
    assert!(said_note(&c, STILL_RESTING).is_empty(), "never said to protect: {:?}", c.hot.recent);
    assert!(c.cold.takes.is_empty());
}

/// A long 5 on binance with its take-profit sell 2 accepted and a plain stop sell 5 armed, flattened at noon under
/// `config`: the venue has not answered the take-profit's cancel, and it refuses the leg.
fn unanswered_take_beside_a_refused_flatten(config: CoreConfig) -> CoreThread<LogClient> {
    let mut c =
        core_of(engine_on(Venue::Binance, "BTCUSDT", LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 2.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    arm_plain_stop(&mut c, 5.0);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(arm_ids(&c).is_empty() && tp_cancels(&c) == 1, "PREMISE: both taken");
    reject_leg(&mut c);
    c
}

/// The take above waits while the take-profit's end is not known, the stop off the long, and no longer than the bound
/// counted from the first look once the close ended: then the take-profit, which may still rest, is named UNCONFIRMED
/// (its cancel not sent again: it fits its class), and the stop is back whole on the long 5 beside it: a stop is never
/// cut for a take-profit (I3).
fn waits_no_longer_than_the_bound(c: &mut CoreThread<LogClient>) {
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(arm_ids(&*c).is_empty(), "it waits: {:?}", c.hot.recent);
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert_eq!(c.cold.takes.len(), 1, "until the bound");
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert_eq!(arm_sizes(&*c), [5.0], "the stop is back whole: {:?}", c.hot.recent);
    assert!(said_note(c, LOST).is_empty(), "{:?}", c.hot.recent);
    assert_eq!(named(c, UNCONFIRMED), "tp");
    assert_eq!(param(&said_note(c, UNCONFIRMED)[0], "again"), "0", "nothing cancelled again");
    assert_eq!(tp_cancels(c), 1);
    assert!(c.cold.takes.is_empty());
}

/// **The wait for an order the venue holds at `PendingCancel` is bounded** (M3): the stuck-order watchdog leaves such an
/// order be (the venue's own word), so nothing answers its cancel.
#[test]
fn a_take_waits_no_longer_than_the_bound_for_an_order_the_venue_holds_at_pending_cancel() {
    let config = CoreConfig {
        submit_ack_timeout: Some(vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT),
        ..CoreConfig::default()
    };
    let mut c = unanswered_take_beside_a_refused_flatten(config);
    let tp = c.hot.engine.registry.get_mut(&key("tp")).expect("the take-profit");
    tp.status = vike_model::OrderStatus::PendingCancel;
    waits_no_longer_than_the_bound(&mut c);
}

/// **The wait on a core with no ack timeout is bounded** (M3): no stuck-order watchdog answers the cancel there.
#[test]
fn a_take_waits_no_longer_than_the_bound_on_a_core_with_no_ack_timeout() {
    let mut c = unanswered_take_beside_a_refused_flatten(CoreConfig::default());
    assert!(c.hot.config.submit_ack_timeout.is_none(), "PREMISE: no stuck-order watchdog");
    waits_no_longer_than_the_bound(&mut c);
}

/// **The wait of an account stopped meanwhile is bounded** (M3): the stuck-order watchdog skips a stopped engine. Its
/// orders went with the stop, and nothing put back could leave it, so the stop is never armed again, and ONE note of its
/// own names the take-profit and the stop: never "would open the opposite side", never "place the protection again".
#[test]
fn a_take_whose_account_stops_while_it_waits_names_what_it_held_lost_at_the_bound() {
    let mut c = unanswered_take_beside_a_refused_flatten(CoreConfig::default());
    c.settle_takes(WEDNESDAY_NOON + 1);
    c.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    Venue::Binance.word(),
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        WEDNESDAY_NOON + 2,
    );
    assert!(c.is_retired(0), "PREMISE: the account is stopped");
    c.settle_takes(WEDNESDAY_NOON + 3);
    assert_eq!(c.cold.takes.len(), 1, "it still waits");
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert!(arm_ids(&c).is_empty(), "nothing armed on a stopped account: {:?}", c.hot.recent);
    let said = said_note(&c, ACCOUNT_STOPPED);
    assert!(
        said.len() == 1 && param(&said[0], "count") == "2",
        "tp and the stop: {:?}",
        c.hot.recent
    );
    for word in [LOST, CANCEL_REFUSED, UNCONFIRMED] {
        assert!(said_note(&c, word).is_empty(), "{word}: {:?}", c.hot.recent);
    }
    assert!(c.cold.takes.is_empty());
}

/// **A live core's close still out is waited for until it ends, and said once past the bound** (I2, round 7): the trade
/// link to binance is down past the bound (a gatewayhub restart), and the stuck-order watchdog answers no acknowledged
/// order, so the leg stays out. The take keeps the stop off the long 5; past the bound ONE `closes_unconfirmed` names
/// the leg still out, nothing it took back (no other note says so), and nothing is lost. Once the restarted gatewayhub
/// says the leg was cancelled unfilled, the stop is armed again.
#[test]
fn a_live_close_still_out_past_the_bound_is_said_once_and_its_end_puts_the_stop_back() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    arm_plain_stop(&mut c, 5.0);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert!(arm_ids(&c).is_empty(), "PREMISE: the stop is taken");
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    c.settle_takes(WEDNESDAY_NOON + 1);
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert!(said_note(&c, UNCONFIRMED).is_empty(), "within the bound: {:?}", c.hot.recent);
    let late = WEDNESDAY_NOON + 1 + bound() + 30_000;
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    c.settle_takes(late);
    assert_eq!(c.cold.takes.len(), 1, "it waits for the leg: {:?}", c.hot.recent);
    let said = named(&c, UNCONFIRMED);
    assert!(said.starts_with(leg.as_str()) && said.contains("still out"), "{said}");
    assert!(said_note(&c, LOST).is_empty() && arm_ids(&c).is_empty(), "{:?}", c.hot.recent);
    venue_cancels(&mut c, key(leg.as_str()));
    c.settle_takes(late + 1);
    assert_eq!(arm_sizes(&c), [5.0], "the stop is back: {:?}", c.hot.recent);
    assert!(said_note(&c, LOST).is_empty() && c.cold.takes.is_empty(), "{:?}", c.hot.recent);
    assert_eq!(said_note(&c, UNCONFIRMED).len(), 1, "said once: {:?}", c.hot.recent);
}

/// **A stop is never dropped for its own take-profit** (I3, the pair a strategy placed): on ig, a long 10 with a
/// take-profit sell 10 at the venue and a plain stop sell 10 armed in the core. The flatten takes both; IG refuses the
/// take-profit's cancel, then the leg. The position stands as before the flatten, and so does its pair: the take-profit
/// rests (named, so nobody places it twice) and the stop is back whole; nothing is said lost.
#[test]
fn a_failed_close_puts_the_stop_back_whole_beside_its_resting_take_profit() {
    let mut c = core_on(Venue::Ig, "X");
    hold(&mut c, Venue::Ig, "X", 10.0);
    rest_sell(&mut c, (Venue::Ig, "X"), "tp", (OrderType::Limit, 10.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "ig", "X"), (-1, 0.0), 2);
    arm_plain_stop_on(&mut c, (Venue::Ig, "X"), 10.0);
    assert_eq!(arm_sizes(&c), [10.0], "PREMISE: the stop is armed");
    flatten(&mut c, Venue::Ig, "X", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert!(arm_ids(&c).is_empty() && tp_cancels(&c) == 1, "PREMISE: both taken: {log:?}");
    venue_refuses_cancel(&mut c, key("tp"));
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(named(&c, STILL_RESTING), "tp");
    assert_eq!(arm_sizes(&c), [10.0], "the stop is back whole: {:?}", c.hot.recent);
    assert!(said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
    assert_eq!(tp_cancels(&c), 1, "not cancelled again");
}

/// **A failed close puts back nothing another close in flight will close** (M5): the first flatten's leg is refused
/// while the take-profit's cancel is unanswered, and the operator flattens again meanwhile. Once the first take settles
/// the second leg is still out, and it leaves the book flat: a stop armed again there would open a short when it fires.
#[test]
fn a_failed_close_puts_back_nothing_another_close_in_flight_will_close() {
    let mut c = unanswered_take_beside_a_refused_flatten(CoreConfig::default());
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.takes.len(), 1, "PREMISE: it waits for the take-profit's cancel");
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON + 2);
    assert_leg(&c, 5.0);
    venue_cancels(&mut c, key("tp"));
    c.settle_takes(WEDNESDAY_NOON + 3);
    assert!(arm_ids(&c).is_empty(), "not armed beside the close in flight: {:?}", c.hot.recent);
    let lost = said_note(&c, LOST);
    assert!(
        lost.len() == 1 && param(&lost[0], "count") == "2",
        "the tp and the stop: {:?}",
        c.hot.recent
    );
}

/// **An order whose cancel was already out is watched** (M6): its owner cancels the take-profit and the operator
/// flattens before the venue answers. The take sends no second cancel; the leg fills and the venue then refuses the
/// owner's cancel, so the take-profit rests beside a flat book: it is cancelled again and named.
#[test]
fn an_order_whose_cancel_was_out_is_cancelled_again_when_that_cancel_is_refused() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    c.apply_intent(OrderIntent::Cancel(key("tp")), WEDNESDAY_NOON);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(tp_cancels(&c), 1, "never cancelled twice: {:?}", c.hot.engine.client.log);
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 5.0), 4);
    venue_refuses_cancel(&mut c, key("tp"));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(tp_cancels(&c), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
}

/// **A cut that landed beside a close that filled nothing is named** (M7): the take-profit sell 10 is cut to 1 and the
/// cut lands, then the venue refuses the close. The long 10 stands with a take-profit of 1: `PROTECTION LOST` names it
/// with the size it rests at.
#[test]
fn a_cut_that_landed_beside_a_close_that_filled_nothing_is_named_lost() {
    let mut c = cut_take_profit();
    c.dispatch(Ingest::Event(Event::OrderModified(vike_model::events::OrderModified {
        order_client_id: key("tp"),
        venue_order_id: None,
        new_qty: Some(1.0),
        new_price: None,
        new_trigger_price: None,
        timestamp: 0,
    })));
    reject_leg(&mut c);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(named(&c, LOST), "tp (cut to 1)");
    assert!(!c.hot.engine.client.log.contains(&"cancel tp".to_string()), "it still rests, cut");
    assert!(c.cold.takes.is_empty());
}

/// **What goes back nets every order that still rests** (the one sizing, `closes_room`): a long 10 on binance with an
/// unflagged stop-loss sell 4 at the venue and a plain stop sell 6 armed in the core, both taken by the flatten. The
/// venue refuses the stop-loss's cancel, and the leg fills 6 and ends. The long 4 left carries the stop-loss 4 that still
/// rests, so the armed stop does not go back: beside it, a fall through both would turn the long 4 into a short 4.
#[test]
fn a_part_filled_close_puts_back_nothing_beside_a_refused_stop_that_still_rests() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 10.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "sl", (OrderType::Stop, 4.0, false));
    let sl = vike_order_sessions::test_support::name(key("sl"));
    venue_says(&mut c, (&sl, "binance", "BTCUSDT"), (-1, 0.0), 2);
    arm_plain_stop(&mut c, 6.0);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert!(arm_ids(&c).is_empty() && log.contains(&"cancel sl".to_string()), "PREMISE: {log:?}");
    venue_refuses_cancel(&mut c, key("sl"));
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    part_fill(&mut c, &leg, (-1, 6.0), "t-");
    venue_cancels(&mut c, key(leg.as_str()));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert!(
        arm_ids(&c).is_empty(),
        "nothing armed beside the resting stop-loss: {:?}",
        c.hot.recent
    );
    assert_eq!(named(&c, STILL_RESTING), "sl");
    let lost = said_note(&c, LOST);
    assert!(
        lost.len() == 1 && param(&lost[0], "count") == "1",
        "the armed stop: {:?}",
        c.hot.recent
    );
    assert!(c.cold.takes.is_empty());
}

/// **One pass's silence proves nothing** (I1, the house rule `RESTORE_QUIET_PASSES`): both hubs restarted, so the venue's
/// answer to the take-profit's cancel is lost, and the first pass lists no open order. The take-profit may still rest
/// (a row the pass could not name as ours), so it is named UNCONFIRMED, never lost (whose advice would place it twice),
/// and it counts as resting: it fits beside the long 5, so it is not cancelled again.
#[test]
fn a_restored_takes_order_no_row_of_the_first_pass_names_is_unconfirmed_never_lost() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.takes.len(), 1, "PREMISE: it waits for the pass");
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "binance",
        None,
        Vec::new(),
        Vec::new(),
    ));
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert_eq!(named(&c, UNCONFIRMED), "tp");
    assert_eq!(param(&said_note(&c, UNCONFIRMED)[0], "again"), "0", "it fits: not cancelled again");
    assert!(said_note(&c, LOST).is_empty(), "never said lost: {:?}", c.hot.recent);
    assert!(said_note(&c, STILL_RESTING).is_empty(), "never said to protect: {:?}", c.hot.recent);
    assert!(c.cold.takes.is_empty());
}

/// The control: the first pass LISTS the take-profit, so it still rests and still protects.
#[test]
fn a_restored_takes_order_the_first_pass_lists_is_said_resting() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    let tp = vike_order_sessions::test_support::name(key("tp"));
    let listed =
        crate::runtime::restore_tests::report_on("binance", &tp, vike_model::OrderStatus::Accepted);
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "binance",
        None,
        vec![listed],
        Vec::new(),
    ));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(named(&c, STILL_RESTING), "tp");
    assert!(said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
}

/// **A restored close whose end was lost ends at the bound** (a restored take is bounded from the new core's first look,
/// its close still out included): the restored book holds the flatten's leg live, its end never reached the node, and
/// the plain stop it took waits off the long 5. At the bound the take settles: the leg still counts in flight, so
/// nothing goes back that could open a short beside it; the stop is named lost and the leg UNCONFIRMED.
#[test]
fn a_restored_close_whose_end_was_lost_ends_at_the_bound() {
    let mut c = restored_take_beside_a_live_leg();
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.takes.len(), 1, "it waits while the leg reads live");
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert!(arm_ids(&c).is_empty(), "nothing armed beside the close in flight: {:?}", c.hot.recent);
    let lost = said_note(&c, LOST);
    assert!(lost.len() == 1 && param(&lost[0], "count") == "1", "the stop: {:?}", c.hot.recent);
    assert_eq!(named(&c, UNCONFIRMED), "leg");
    assert!(c.cold.takes.is_empty());
}

/// A restarted binance core, long 5, whose restored take holds the plain stop a flatten took, its close `leg` live in
/// the restored book (its end never folded), with no first pass owed.
fn restored_take_beside_a_live_leg() -> CoreThread<LogClient> {
    let mut first = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut first, Venue::Binance, "BTCUSDT", 5.0);
    arm_plain_stop(&mut first, 5.0);
    flatten(&mut first, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    let mut rows = first.takes_for_snap();
    assert!(
        rows.len() == 1 && rows[0].arms.len() == 1,
        "PREMISE: the take holds the stop: {rows:?}"
    );
    rows[0].order = Some(key("leg"));
    let config = CoreConfig { takes: rows, ..CoreConfig::default() };
    let mut c =
        core_of(engine_on(Venue::Binance, "BTCUSDT", LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    // the restored book's leg: live, its end never folded
    let leg = OrderRequest {
        order_client_id: key("leg"),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 5.0,
        order_type: OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    c.hot.engine.registry.insert(key("leg"), vike_model::OrderRecord::new(leg));
    let out = c.closes_in_flight(0, "BTCUSDT", -1, None);
    assert!((out - 5.0).abs() < 1e-9, "PREMISE: the restored leg reads live: {out}");
    c
}

/// Oanda, long 10 000 EUR_USD beside an unflagged take-profit sell `qty` (trigger 150, limit 149.9), accepted, that
/// the operator moves to 149.5. Oanda moves no take-profit in place (`NO_NATIVE_KIND`) and has no reduce-only on the
/// wire, so the move is CANCEL-FIRST: its cancel goes out, and its replacement waits for the venue's answer.
fn oanda_take_profit_moving(qty: f64) -> CoreThread<LogClient> {
    let c = oanda_take_profit_moved(qty, false, None);
    assert_eq!(c.hot.engine.client.log, ["submit tp", "cancel tp"], "PREMISE: cancel-first");
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: the move is in flight");
    assert!(c.rare & crate::runtime::core_thread::RARE_MODIFIES != 0, "the move sets its bit");
    c
}

/// The long and the take-profit sell `qty` above, flagged `reduce_only` or not, accepted and moved to 149.5 (and to
/// `new_qty`, when one is given).
fn oanda_take_profit_moved(
    qty: f64,
    reduce_only: bool,
    new_qty: Option<f64>,
) -> CoreThread<LogClient> {
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    let tp = OrderRequest {
        order_client_id: key("tp"),
        venue: Venue::Oanda,
        symbol: "EUR_USD".into(),
        side: -1,
        qty,
        order_type: OrderType::TakeProfit,
        trigger_price: Some(150.0),
        price: Some(149.9),
        reduce_only,
        ..Default::default()
    };
    c.apply_intent(OrderIntent::Submit(Box::new(tp)), 0);
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "oanda", "EUR_USD"), (-1, qty), 2);
    let modify = OrderIntent::Modify {
        order_client_id: key("tp"),
        new_qty,
        new_price: Some(149.5),
        new_trigger_price: None,
    };
    c.apply_intent(modify, WEDNESDAY_NOON - 1);
    c
}

/// **A cancel-first move in flight of a take-profit** (#4644's re-review): the operator moves it, then flattens. Its
/// cancel is out, so the take only watches the old order, and its replacement would go once that cancel lands: after
/// the leg sold the 10 000, it rests and fills, and the account is short 10 000 while the take says the take-profit
/// was not placed again. The take withdraws the move (`withdraw_modifies_where`): nothing goes after the leg.
#[test]
fn cancel_first_to_place_is_withdrawn_by_a_flatten() {
    let mut c = oanda_take_profit_moving(10_000.0);
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    assert_eq!(
        c.hot.engine.client.log.len(),
        3,
        "its cancel is not sent twice: {:?}",
        c.hot.engine.client.log
    );
    venue_cancels(&mut c, key("tp"));
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        c.hot.engine.client.log.len(),
        3,
        "no replacement after the leg: {:?}",
        c.hot.engine.client.log
    );
    assert_eq!(named(&c, TAKEN), "tp");
}

/// The same move one step on: the venue has answered its cancel and the replacement waits for the boundary, so no live
/// order is left for the take to find. The take still withdraws it, and names it.
#[test]
fn cancel_first_to_place_with_its_old_order_gone_is_withdrawn_by_a_flatten() {
    let mut c = oanda_take_profit_moving(10_000.0);
    venue_cancels(&mut c, key("tp"));
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        c.hot.engine.client.log.len(),
        3,
        "no replacement after the leg: {:?}",
        c.hot.engine.client.log
    );
    assert_eq!(named(&c, TAKEN), "tp");
}

/// **A partial close keeps a move the rest absorbs** (#4677's review): the same move, of a take-profit sell 3 000
/// beside the long 10 000, and a close of 5 000 (a margin call's, which closes only the excess). The 5 000 left absorbs
/// the 3 000, so the move goes on as a resting take-profit would stay: its replacement is placed once the old order's
/// cancel lands, and nothing is taken.
#[test]
fn cancel_first_to_place_is_kept_by_a_partial_close_the_rest_absorbs() {
    let mut c = oanda_take_profit_moving(3_000.0);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    venue_cancels(&mut c, key("tp"));
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 4, "the replacement goes after the leg: {log:?}");
    assert!(log[3].starts_with("submit"), "{log:?}");
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
}

/// A close of `qty` of the oanda long (a margin call's, which closes only the excess), sent at noon.
fn oanda_close(c: &mut CoreThread<LogClient>, qty: f64) {
    let req = OrderRequest {
        venue: Venue::Oanda,
        symbol: "EUR_USD".into(),
        side: -1,
        qty,
        order_type: OrderType::Market,
        reduce_only: true,
        timestamp: WEDNESDAY_NOON,
        ..Default::default()
    };
    let route = (EngineRoute::Engine(0), None);
    let _ = c.send_close(0, req, route, vike_model::OrderCancelIntent::Unspecified, WEDNESDAY_NOON);
}

/// The move of a take-profit sell `qty` one step further: the venue answered the old order's cancel and the
/// replacement is placed, its answer awaited, so the move is still in flight beside a live replacement. Its name.
fn oanda_replacement_placed(qty: f64) -> (CoreThread<LogClient>, String) {
    let mut c = oanda_take_profit_moving(qty);
    venue_cancels(&mut c, key("tp"));
    c.drive_modifies(WEDNESDAY_NOON - 1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "PREMISE: the replacement is placed: {log:?}");
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: its answer is awaited");
    let new = log[2].strip_prefix("submit ").expect("the replacement").to_string();
    (c, new)
}

/// **A placed replacement counts once** (#4677's review): the walk finds it live, so its move is not counted beside
/// it. A close of 5 000 keeps it as D6 keeps a resting take-profit the 5 000 left absorbs: the move goes on, and the
/// one cancel ever sent is the move's own, of the old order.
#[test]
fn cancel_first_placed_is_kept_by_a_partial_close_the_rest_absorbs() {
    let (mut c, _) = oanda_replacement_placed(3_000.0);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    let cancels = log.iter().filter(|l| l.starts_with("cancel")).count();
    assert_eq!(cancels, 1, "the old order's alone: {log:?}");
    assert_eq!(c.cold.modifies.len(), 1, "the move goes on");
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
}

/// ...and one the rest does not absorb (a close of 8 000 leaves 2 000) is taken by the walk as the live order it is:
/// cancelled ONCE, by the take, and its move withdrawn without a second cancel.
#[test]
fn cancel_first_placed_taken_is_cancelled_once() {
    let (mut c, new) = oanda_replacement_placed(3_000.0);
    oanda_close(&mut c, 8_000.0);
    assert_leg(&c, 8_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    let cancels = log.iter().filter(|l| **l == format!("cancel {new}")).count();
    assert_eq!(cancels, 1, "{log:?}");
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(c.rare & crate::runtime::core_thread::RARE_MODIFIES, 0, "and its bit cleared");
    assert_eq!(named(&c, TAKEN), new);
}

/// The take-profit sell `qty` FLAGGED reduce-only (oanda drops the flag, so it reverses as an unflagged one), moved: a
/// reduce-only trigger order moves REPLACE-FIRST, so the replacement is placed at once and both orders rest until the
/// venue answers it. The replacement's name and key.
fn oanda_take_profit_replacing(qty: f64) -> (CoreThread<LogClient>, String, OrderIdKey) {
    oanda_take_profit_replacing_at(qty, None)
}

/// [`oanda_take_profit_replacing`], the move resizing it to `new_qty` when one is given.
fn oanda_take_profit_replacing_at(
    qty: f64,
    new_qty: Option<f64>,
) -> (CoreThread<LogClient>, String, OrderIdKey) {
    let c = oanda_take_profit_moved(qty, true, new_qty);
    let log = &c.hot.engine.client.log;
    assert!(log.len() == 2 && log[1].starts_with("submit"), "PREMISE: replace-first: {log:?}");
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: the move is in flight");
    let new = log[1].strip_prefix("submit ").expect("the replacement").to_string();
    let key_new = c.hot.engine.client.sent.last().expect("the replacement").order_client_id;
    (c, new, key_new)
}

/// **A replace-first move counts once** (#4677's review): its old order and its replacement both rest, and the take
/// counts the replacement alone, the old order being the move's to cancel. A close of 5 000 keeps it as D6 keeps a
/// resting take-profit the 5 000 left absorbs: nothing is cancelled, the move goes on, and once the venue answers the
/// replacement the move cancels the old order and the replacement rests.
#[test]
fn new_first_pair_is_kept_by_a_partial_close_the_rest_absorbs() {
    let (mut c, _, key_new) = oanda_take_profit_replacing(3_000.0);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    let log = &c.hot.engine.client.log;
    assert!(!log.iter().any(|l| l.starts_with("cancel")), "nothing cancelled: {log:?}");
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    let new = vike_order_sessions::test_support::name(key_new);
    venue_says(&mut c, (&new, "oanda", "EUR_USD"), (-1, 3_000.0), 2);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    let cancels: Vec<&String> = log.iter().filter(|l| l.starts_with("cancel")).collect();
    assert_eq!(cancels, ["cancel tp"], "the move's own, of the old order: {log:?}");
    let live = c.hot.engine.registry.status_of(&key_new).is_some_and(|s| s.is_live());
    assert!(live, "the replacement rests");
}

/// **A replacement counted at its old order's left is never cut** (`take_resting_closes`'s cut arm): the move of a
/// flagged take-profit sell 6 000 down to 3 000, replace-first, its replacement unanswered, and a close of 5 000. The
/// take counts the replacement at the 6 000 its standing old order has left (`at_old`), which does not fit. Were the
/// client to say it resizes in place (a stub: no venue row makes a replace-first move's kind `Native`), a cut would
/// RAISE the 3 000 to 5 000 and cancel neither order. It is taken whole: the replacement and `tp` cancelled once
/// each, and no cut asked.
#[test]
fn a_replacement_counted_at_its_old_orders_left_is_taken_whole_never_cut() {
    let (mut c, new, _) = oanda_take_profit_replacing_at(6_000.0, Some(3_000.0));
    c.hot.engine.client.declared_modify_semantics =
        Some(vike_venues::ModifySemantics::InPlaceRemaining);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    let log = &c.hot.engine.client.log;
    assert!(!log.iter().any(|l| l.starts_with("modify")), "no cut asked: {log:?}");
    assert_eq!((cancels_of(&c, &new), cancels_of(&c, "tp")), (1, 1), "{log:?}");
}

/// **A kept pair's replaced order is not named lost** (#4677's round-7 re-review): the same move, its replacement
/// answered and the move's cancel of the old order out (`new_first_pair`, the old order leaving). A close of 5 000
/// keeps the pair and watches the old order. The venue refuses the close and cancels the old order, and the move ends
/// `Replaced`: the old order's chain holds its live replacement, which still protects, so `PROTECTION LOST` does not
/// name it.
#[test]
fn a_kept_pairs_replaced_order_is_not_named_lost_when_the_close_fails() {
    let (mut c, new, key_new) = oanda_take_profit_replacing(3_000.0);
    let named_new = vike_order_sessions::test_support::name(key_new);
    venue_says(&mut c, (&named_new, "oanda", "EUR_USD"), (-1, 3_000.0), 2);
    c.drive_modifies(WEDNESDAY_NOON - 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the move cancels the old order");
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    assert!(said_note(&c, TAKEN).is_empty(), "PREMISE: nothing taken: {:?}", c.hot.recent);
    assert_eq!(c.cold.takes.len(), 1, "PREMISE: the old order is watched");
    reject_leg(&mut c);
    venue_cancels(&mut c, key("tp"));
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move ended");
    let live = c.hot.engine.registry.status_of(&key_new).is_some_and(|s| s.is_live());
    assert!(live, "PREMISE: the replacement {new} rests");
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert!(c.cold.takes.is_empty(), "PREMISE: the take settled");
    assert!(said_note(&c, LOST).is_empty(), "the replaced order is not lost: {:?}", c.hot.recent);
}

/// ...and one the rest does not absorb (a close of 8 000 leaves 2 000): the take takes the replacement, cancels it and
/// the old order ONCE each, and withdraws the move, which sends neither a second cancel.
#[test]
fn new_first_pair_taken_cancels_each_order_once() {
    let (mut c, new, _) = oanda_take_profit_replacing(3_000.0);
    oanda_close(&mut c, 8_000.0);
    assert_leg(&c, 8_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    for id in ["tp", new.as_str()] {
        let cancels = log.iter().filter(|l| **l == format!("cancel {id}")).count();
        assert_eq!(cancels, 1, "{id}: {log:?}");
    }
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), new, "the replacement names the order once");
}

/// **`new_first_pair` while its replacement is unanswered counts the larger order** (#4677's round-5/6 re-review): a
/// take-profit sell 6 000 moved DOWN to 3 000 replace-first. The venue may still refuse the replacement, and then the
/// old 6 000 rests, so a close of 5 000 (a margin call's) cannot keep the pair at 3 000: the 6 000 would fill after it
/// and leave the account short 1 000. The take counts the pair at 6 000 and takes it, each order cancelled once.
#[test]
fn new_first_pair_unanswered_counts_the_larger_order() {
    let (mut c, new, _) = oanda_take_profit_replacing_at(6_000.0, Some(3_000.0));
    let placed = c.hot.engine.client.sent.last().expect("the replacement").qty;
    assert_eq!(placed, 3_000.0, "PREMISE: the replacement is the smaller");
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        (cancels_of(&c, "tp"), cancels_of(&c, &new)),
        (1, 1),
        "{:?}",
        c.hot.engine.client.log
    );
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), new);
}

/// **`new_first_pair` with its old order cancelled by key** (`contingency.rs`'s `cancel_fill_sibling` cancels a
/// bracket leg so, withdrawing no modify): the replacement is still unanswered and may be answered before that cancel
/// lands, and then it rests on the flat book. A flatten counts it and takes it: cancelled once, the move withdrawn, the
/// old order watched (its cancel is out).
#[test]
fn new_first_pair_with_its_old_order_cancelled_by_key_is_taken() {
    let (mut c, new, _) = oanda_take_profit_replacing(3_000.0);
    let out = c.hot.engine.cancel_order_with_intent(
        key("tp"),
        vike_model::OrderCancelIntent::Unspecified,
        vike_model::events::CancelCause::User,
    );
    assert!(out, "PREMISE: the old order's cancel is out");
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        (cancels_of(&c, "tp"), cancels_of(&c, &new)),
        (1, 1),
        "{:?}",
        c.hot.engine.client.log
    );
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), new);
}

/// **A replace-first move whose replacement ends during the old order's cancel sends that cancel ONCE** (#4677's
/// round-5/6 re-review): the venue answers the replacement, the move cancels the old take-profit, and the replacement
/// then ends on its own while that cancel is unanswered (`NewGone` from `Cancelling`): no second cancel goes.
#[test]
fn new_first_replacement_ended_during_the_old_orders_cancel_sends_no_second_cancel() {
    let (mut c, _, key_new) = oanda_take_profit_replacing(3_000.0);
    let new = vike_order_sessions::test_support::name(key_new);
    venue_says(&mut c, (&new, "oanda", "EUR_USD"), (-1, 3_000.0), 2);
    c.drive_modifies(WEDNESDAY_NOON - 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the move cancels the old order");
    venue_cancels(&mut c, key_new);
    c.drive_modifies(WEDNESDAY_NOON);
    assert_eq!(cancels_of(&c, "tp"), 1, "{:?}", c.hot.engine.client.log);
    assert!(c.cold.modifies.is_empty(), "the move ended");
}

/// **An operator's cancel of a placed replacement sends it ONE cancel**: it withdraws the move (`withdraw_modifies`),
/// and the withdrawn modify sends no second beside the cancel already out (`drive_one`).
#[test]
fn an_operators_cancel_of_a_placed_replacement_sends_it_one_cancel() {
    let (mut c, new) = oanda_replacement_placed(10_000.0);
    let key_new = c.hot.engine.client.sent.last().expect("the replacement").order_client_id;
    c.apply_intent(OrderIntent::Cancel(key_new), WEDNESDAY_NOON);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    let cancels = log.iter().filter(|l| **l == format!("cancel {new}")).count();
    assert_eq!(cancels, 1, "{log:?}");
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
}

/// The venue refuses the order keyed `key` (its submit answered, then refused).
fn venue_rejects(c: &mut CoreThread<LogClient>, order_client_id: OrderIdKey) {
    c.dispatch(Ingest::Event(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
        order_client_id,
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderRejected(vike_model::events::OrderRejected {
        cause: None,
        order_client_id,
        timestamp: 0,
        error: None,
    })));
}

/// Rest `id`, an oanda take-profit sell `qty` at 150 (a limit above the market), accepted.
fn oanda_rest_take_profit(c: &mut CoreThread<LogClient>, id: &str, qty: f64) {
    rest_sell(c, (Venue::Oanda, "EUR_USD"), id, (OrderType::Limit, qty, false));
    let order = vike_order_sessions::test_support::name(key(id));
    venue_says(c, (&order, "oanda", "EUR_USD"), (-1, qty), 2);
}

/// How many cancels of `id` the venue was sent.
fn cancels_of(c: &CoreThread<LogClient>, id: &str) -> usize {
    c.hot.engine.client.log.iter().filter(|l| **l == format!("cancel {id}")).count()
}

/// **`cancel_first_cancel_not_out`** (`order_take_modify`'s table): the venue refused the move's cancel, so its old
/// order stands and is counted ONCE, never again as the replacement it would place. A take-profit sell 2 000 moving beside a
/// take-profit sell 3 000 and a close of 5 000: the 5 000 left absorbs both, nothing is taken, and the move runs on.
#[test]
fn cancel_first_cancel_not_out_counts_the_old_order_once() {
    let mut c = oanda_take_profit_moving(2_000.0);
    venue_refuses_cancel(&mut c, key("tp"));
    oanda_rest_take_profit(&mut c, "tp2", 3_000.0);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    assert_eq!(
        (cancels_of(&c, "tp"), cancels_of(&c, "tp2")),
        (1, 0),
        "{:?}",
        c.hot.engine.client.log
    );
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(c.cold.modifies.len(), 1, "the move runs on");
}

/// **`cancel_first_ended`**: the old order FILLED before its cancel landed, so the move places nothing and the take
/// counts nothing of it: a flatten names nothing taken.
#[test]
fn cancel_first_ended_counts_nothing() {
    let mut c = oanda_take_profit_moving(4_000.0);
    let tp = vike_order_sessions::test_support::name(key("tp"));
    for event in fill_events(&tp, "oanda", "EUR_USD", -1, 4_000.0, 100.0).into_iter().skip(2) {
        c.dispatch(Ingest::Event(event));
    }
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing of the move taken: {:?}", c.hot.recent);
}

/// **`cancel_first_ended`'s other half**: the replacement is placed and LEAVING (a cancel by key, withdrawing no
/// modify, is out), so the move leaves nothing and the take counts nothing of it, but WATCHES it (round-5/6
/// re-review): no second cancel, and once the leg has filled and the venue refused that cancel, the settle cancels the
/// replacement again and names it.
#[test]
fn cancel_first_ended_keeps_a_leaving_replacement_watched() {
    let (mut c, new) = oanda_replacement_placed(3_000.0);
    let key_new = c.hot.engine.client.sent.last().expect("the replacement").order_client_id;
    venue_says(
        &mut c,
        (&vike_order_sessions::test_support::name(key_new), "oanda", "EUR_USD"),
        (-1, 3_000.0),
        2,
    );
    let out = c.hot.engine.cancel_order_with_intent(
        key_new,
        vike_model::OrderCancelIntent::Unspecified,
        vike_model::events::CancelCause::User,
    );
    assert!(out, "PREMISE: the replacement's cancel is out");
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    assert_eq!(cancels_of(&c, &new), 1, "no second cancel: {:?}", c.hot.engine.client.log);
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "oanda", "EUR_USD"), (-1, 10_000.0), 4);
    venue_refuses_cancel(&mut c, key_new);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, &new), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), new);
}

/// **`new_first_cancel_refused`**: a replace-first move whose replacement is answered and whose old order's cancel the
/// venue refused leaves BOTH resting (`OldNotCancelled`), so both count. A close of 5 000 keeps the old take-profit sell
/// 3 000 and takes the replacement: cancelled once, the move withdrawn, the old one resting.
#[test]
fn new_first_cancel_refused_counts_both_orders() {
    let (mut c, new, key_new) = oanda_take_profit_replacing(3_000.0);
    venue_says(
        &mut c,
        (&vike_order_sessions::test_support::name(key_new), "oanda", "EUR_USD"),
        (-1, 3_000.0),
        2,
    );
    c.drive_modifies(WEDNESDAY_NOON - 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the move cancels the old order");
    venue_refuses_cancel(&mut c, key("tp"));
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        (cancels_of(&c, "tp"), cancels_of(&c, &new)),
        (1, 1),
        "{:?}",
        c.hot.engine.client.log
    );
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), new);
    let live = c.hot.engine.registry.status_of(&key("tp")).is_some_and(|s| s.is_live());
    assert!(live, "the old take-profit rests");
}

/// **`new_first_old_stands`**: the venue refused a replace-first move's replacement, so its old order stands (`NewRefused`)
/// and is counted. A flatten takes it, cancelled once, and the move ends on its own, placing nothing. It pins what the
/// take did before the table (never red: the walk always counted a standing order the move does not cancel).
#[test]
fn new_first_old_stands_counts_the_old_order() {
    let (mut c, _, key_new) = oanda_take_profit_replacing(3_000.0);
    venue_rejects(&mut c, key_new);
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    let sent = c.hot.engine.client.log.len();
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        c.hot.engine.client.log.len(),
        sent,
        "nothing after the leg: {:?}",
        c.hot.engine.client.log
    );
    assert_eq!(cancels_of(&c, "tp"), 1);
    assert_eq!(named(&c, TAKEN), "tp");
}

/// The replace-first move of a take-profit sell 3 000 whose replacement the venue accepted and then ended on its own
/// (expired), both answers in one batch: the move is about to cancel the old order too (`NewGone`), so nothing of it
/// will rest. (Accepted first: `Submitted -> Canceled` is no lifecycle edge, and a refused event leaves it pending.)
fn new_first_replacement_gone() -> CoreThread<LogClient> {
    let (mut c, new, key_new) = oanda_take_profit_replacing(3_000.0);
    venue_says(
        &mut c,
        (&vike_order_sessions::test_support::name(key_new), "oanda", "EUR_USD"),
        (-1, 3_000.0),
        2,
    );
    venue_cancels(&mut c, key_new);
    let gone = c.hot.engine.registry.status_of(&key_new).is_some_and(|s| !s.is_live());
    assert!(gone, "PREMISE: the replacement {new} ended");
    c
}

/// **`new_first_ended`**: what the move is about to cancel counts as nothing, so it spends none of what stays. Beside
/// a take-profit sell 3 000 (B) and a close of 5 000, B is kept; the move then cancels the old order, once.
#[test]
fn new_first_ended_counts_nothing_beside_a_close_the_rest_absorbs() {
    let mut c = new_first_replacement_gone();
    oanda_rest_take_profit(&mut c, "tpb", 3_000.0);
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        (cancels_of(&c, "tp"), cancels_of(&c, "tpb")),
        (1, 0),
        "{:?}",
        c.hot.engine.client.log
    );
}

/// ...and on a flatten the old order gets ONE cancel, the move's own: the take does not send it a second.
#[test]
fn new_first_ended_cancels_the_old_order_once_on_a_flatten() {
    let mut c = new_first_replacement_gone();
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "{:?}", c.hot.engine.client.log);
}

/// ...and the take WATCHES that old order (round-5/6 re-review): the move's cancel of it goes after the leg, and the
/// venue refuses it once the leg has filled, so it rests on the flat book. The settle cancels it again and names it.
#[test]
fn new_first_ended_keeps_the_old_order_watched() {
    let mut c = new_first_replacement_gone();
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the move's one cancel");
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "oanda", "EUR_USD"), (-1, 10_000.0), 4);
    venue_refuses_cancel(&mut c, key("tp"));
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert_eq!(cancels_of(&c, "tp"), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
}

/// A cancel-first move of `tp` to 149.5 at `qty` a `Snapshot` kept, as its row reads (`JournalSnapshotOrderModify`), waiting
/// for mount `mount` (`None`: on the engine's own door).
fn kept_move(
    c: &CoreThread<LogClient>,
    qty: f64,
    mount: Option<&str>,
) -> vike_journal::JournalSnapshotOrderModify {
    let request = OrderRequest {
        venue: Venue::Oanda,
        symbol: "EUR_USD".into(),
        side: -1,
        qty,
        order_type: OrderType::TakeProfit,
        trigger_price: Some(150.0),
        price: Some(149.5),
        ..Default::default()
    };
    vike_journal::JournalSnapshotOrderModify {
        route_key: c.hot.engine.route_key,
        mount_id: mount.map(vike_model::MountId::new),
        root: key("tp"),
        old: key("tp"),
        request,
        since_ms: WEDNESDAY_NOON - 10,
        filled_at_plan: 0.0,
    }
}

/// Whether the ring holds an order line on `id` whose kind passes `kind`.
fn said_on(
    c: &CoreThread<LogClient>,
    id: &str,
    kind: fn(&vike_model::events::EventKind) -> bool,
) -> bool {
    c.cold.recent_notes.iter().any(|n| {
        matches!(&n.line, vike_execution::RecentLine::Order { kind: k, order_client_id, .. }
            if kind(k) && *order_client_id == key(id))
    })
}

/// **`waiting_for_its_mount`** (#4668): a cancel-first move of a take-profit sell 10 000 that a `Snapshot` kept, WAITING
/// for its mount (`CoreCold::pending_modifies`) on a demo account: nothing of it rests here, and its mount's bind would
/// place the replacement after the leg, short 10 000. The flatten counts it at its planned size and withdraws it. No
/// registry holds its old order and its end is unproven, and the withdrawn move will never send its cancel again
/// (#4677's round-7 re-review: on oanda that take-profit may still rest on the flat book), so the take sends that
/// cancel ONCE through its account's client, as its resume would have, and names it taken. The bind then sends and
/// places nothing, and the move's end is said.
#[test]
fn waiting_for_its_mount_is_withdrawn_by_a_flatten() {
    use crate::runtime::apply::modify::OrderStageModify;
    use vike_model::events::EventKind;
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    c.hot.engine.set_tier(vike_model::AccountTier::Demo);
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    let row = kept_move(&c, 10_000.0, Some("rt_m"));
    let waits = OrderStageModify::Restored { gone: false };
    c.cold.pending_modifies.with(&mut c.rare, |p| p.push((row, waits)));
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    assert_eq!(cancels_of(&c, "tp"), 1, "its cancel goes once: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, TAKEN), "tp");
    let withdrawn = (c.cold.pending_modifies.iter())
        .all(|(_, stage)| *stage == OrderStageModify::RestoredWithdrawn);
    assert!(withdrawn, "PREMISE: the waiting move is withdrawn");
    // the bind (`resume_pending_modifies`): its door is found (here the engine's own, this core mounts nothing)
    let sent = c.hot.engine.client.log.len();
    c.cold.pending_modifies.as_mut_slice()[0].0.mount_id = None;
    c.resume_pending_modifies();
    c.drive_modifies(WEDNESDAY_NOON + 1);
    c.drain_delivered();
    assert_eq!(
        c.hot.engine.client.log.len(),
        sent,
        "the bind sends and places nothing: {:?}",
        c.hot.engine.client.log
    );
    assert!(c.cold.modifies.is_empty() && c.cold.pending_modifies.is_empty(), "the move ended");
    let ended = said_on(&c, "tp", |k| matches!(k, EventKind::OrderModifyRejected));
    assert!(ended, "its end is said: {:?}", c.hot.recent);
}

/// A demo account's long 10 000 EUR_USD beside the cancel-first move of `tp`, a take-profit sell 10 000, that a restart
/// RESUMED (`restore_modifies`) while no pass has adopted its old order: it waits for proof that order ended, and its
/// first boundary sends that order's cancel through its account's client (`resume_told`).
fn resumed_move_of_an_unheld_take_profit() -> CoreThread<LogClient> {
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    c.hot.engine.set_tier(vike_model::AccountTier::Demo);
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    let row = kept_move(&c, 10_000.0, None);
    c.restore_modifies(vec![row]);
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: resumed in flight");
    assert!(c.hot.engine.registry.get(&key("tp")).is_none(), "PREMISE: no registry holds tp");
    c
}

/// **A resumed move withdrawn before its first boundary** (#4677's round-7 re-review): its old order's cancel has not
/// gone yet, and the withdrawn move will never send it, so the take sends it ONCE, as the resume would have; the
/// withdrawn move then sends no second.
#[test]
fn a_resumed_move_withdrawn_before_its_first_boundary_gets_its_old_orders_cancel_once() {
    let mut c = resumed_move_of_an_unheld_take_profit();
    assert_eq!(cancels_of(&c, "tp"), 0, "PREMISE: no boundary yet");
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    assert_eq!(cancels_of(&c, "tp"), 1, "the take sends it: {:?}", c.hot.engine.client.log);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "no second: {:?}", c.hot.engine.client.log);
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), "tp");
}

/// ...and one withdrawn AFTER its first boundary, whose resume already sent that cancel: the take sends no second.
#[test]
fn a_resumed_move_whose_resume_sent_its_cancel_gets_no_second_from_the_take() {
    let mut c = resumed_move_of_an_unheld_take_profit();
    c.drive_modifies(WEDNESDAY_NOON - 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the resume sent it");
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: it still waits for proof");
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "no second: {:?}", c.hot.engine.client.log);
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), "tp");
}

/// ...and one whose old order a pass adopted after the resume sent that cancel, before the next boundary read it
/// (#4677's round-8 re-review): the walk finds it standing, the move's row does not count it, and the take still sends
/// it no second cancel. It stays among the take's venue orders as a moved one, so the settle sees to it if it rests.
#[test]
fn a_resumed_move_whose_old_order_a_pass_adopted_after_its_cancel_gets_no_second_from_the_take() {
    let mut c = resumed_move_of_an_unheld_take_profit();
    c.drive_modifies(WEDNESDAY_NOON - 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the resume sent it");
    // the pass's adoption: the registry holds `tp` live, its cancel not out
    oanda_rest_take_profit(&mut c, "tp", 10_000.0);
    let live = c.hot.engine.registry.status_of(&key("tp")).is_some_and(|s| s.is_live());
    assert!(
        live && c.cold.modifies.len() == 1,
        "PREMISE: tp held and live, the move still waiting"
    );
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    assert_leg(&c, 10_000.0);
    assert_eq!(cancels_of(&c, "tp"), 1, "no second: {:?}", c.hot.engine.client.log);
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(cancels_of(&c, "tp"), 1, "no second: {:?}", c.hot.engine.client.log);
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), "tp");
}

/// **A resumed move still waiting for proof counts its planned replacement** (`order_take_modify`'s
/// `waiting_for_its_mount` row, round-5/6 re-review): a restart resumed the move of a take-profit sell 6 000 down to 3 000, and a pass adopted
/// the old order, which still stands. The next boundary sends its cancel again and places what is left
/// (`resume_told`), so a close of 5 000 keeps the move as the 3 000 it will leave: nothing is taken, the take sends the
/// old order nothing, and the move runs on.
#[test]
fn a_resumed_move_whose_old_order_stands_counts_its_planned_replacement() {
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    oanda_rest_take_profit(&mut c, "tp", 6_000.0);
    let row = kept_move(&c, 3_000.0, None);
    c.restore_modifies(vec![row]);
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: resumed in flight");
    oanda_close(&mut c, 5_000.0);
    assert_leg(&c, 5_000.0);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    assert_eq!(cancels_of(&c, "tp"), 0, "the take sends the old order nothing");
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        cancels_of(&c, "tp"),
        1,
        "the move sends its cancel again: {:?}",
        c.hot.engine.client.log
    );
    assert_eq!(c.cold.modifies.len(), 1, "the move runs on");
}
