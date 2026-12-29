//! **The doors render in the table they are handed** (plan D's N5″-4): each scenario of `crate::order_id_goldens`
//! runs twice over the local venue (`crate::fake_deribit_websocket`) through the doors (`submit_order`,
//! `cancel_order`, `modify_order`), once handed the client's own table (the test's) and once another table that keys
//! the same ids afresh. The venue must receive the same requests, byte for byte, and the doors must answer the same
//! events, each read in its own table. The goldens pin the bytes under the test's table, so this holds every table to
//! them. The id maps file an order by its KEY. A scenario that reads one back (a modify or cancel after the submit, the
//! triggered stop's rebind, the stamp a label row is judged by) sends an extra request when a run misfiles.
//!
//! Then a key the table did not give (a FOREIGN key) is refused with nothing sent, both at each door and through the
//! actor loop. Last, the parse every pumped row goes through (`map_deribit_private` names each event's order by the key
//! its label parses to).

use std::assert_matches;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, OrderKeyed, run_loop};
use vike_bridge_core::execution_drive::{drain_ready, error_of};
use vike_bridge_core::rest::{VenueRest, cancel_rejected, refused};
use vike_deribit::execution::event_mapper::map_deribit_private;
use vike_deribit::execution::rest::{InstrumentRows, VenueRestDeribit};
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::{ORDER_KEY_NOT_IN_TABLE, event_channel};
use vike_model::events::Event;
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix, with_order_table};
use vike_model::{
    MoneyModel, NotionalKind, OrderCancelIntent, OrderCombo, OrderComboLeg, OrderRequest,
    OrderType, SymbolProperties, TriggerBy, Venue, build_combo,
};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, name, table};

use crate::fake_deribit_websocket::{FakeDeribit, SYMBOL, Session, transport_against};

/// `crate::order_id_goldens`' ids: minted-shaped (decision 0270).
const LIMIT_ID: &str = "S00A307k3x9q2m7d1p4OL";
const STOP_ID: &str = "S00A307k3x9q2m7d1p5OL";
const COMBO_ID: &str = "S00A307k3x9q2m7d1p6OL";
const AMBIGUOUS_ID: &str = "S00A307k3x9q2m7d1p7OL";
const ADOPTED_ID: &str = "S00A307k3x9q2m7d1p8OL";
/// Every request's stamp.
const TS: i64 = 1_700_000_000_000;
/// The edit answer every modify below reads.
const EDIT_ANSWER: &str = r#"{"order":{"order_id":"146062","order_state":"open","last_update_timestamp":1700000000500},"trades":[]}"#;

/// `BTC-PERPETUAL`'s grid.
fn perpetual_grid() -> SymbolProperties {
    SymbolProperties { tick_size: 0.5, step_size: 10.0, min_qty: 10.0, ..Default::default() }
}

/// A client mounted on [`SYMBOL`] over `fake`.
fn client(fake: &FakeDeribit) -> VenueRestDeribit {
    VenueRestDeribit::new(transport_against(fake), SYMBOL, perpetual_grid(), "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table())
}

fn order(order_client_id: &str, side: i32, order_type: OrderType) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Deribit,
        symbol: crate::user(SYMBOL).into(),
        side,
        qty: 20.0,
        order_type,
        timestamp: TS,
        ..Default::default()
    }
}

fn limit_buy() -> OrderRequest {
    OrderRequest { price: Some(50_000.5), ..order(LIMIT_ID, 1, OrderType::Limit) }
}

fn stop_sell() -> OrderRequest {
    OrderRequest {
        qty: 10.0,
        trigger_price: Some(49_000.3),
        trigger_by: Some(TriggerBy::Mark),
        reduce_only: true,
        ..order(STOP_ID, -1, OrderType::Stop)
    }
}

/// A key no table here gave: the millionth foreign id of a table that holds none.
fn foreign_key() -> OrderIdKey {
    OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix")
}

/// The serde JSON of `events`, each order key as its text in `sessions`.
fn said(sessions: &Arc<OrderSessions>, events: &[Event]) -> String {
    with_order_table(sessions, || serde_json::to_string(events).expect("serializes"))
}

/// The table a run's doors are handed: the client's own (the test's), or another that keys each id afresh.
struct Door(Arc<OrderSessions>);

impl Door {
    /// `request`, its id keyed in this door's table.
    fn keyed(&self, request: &OrderRequest) -> OrderRequest {
        let order_client_id = self.0.parse(name(request.order_client_id).as_str());
        OrderRequest { order_client_id, ..request.clone() }
    }

    fn submit(&self, rest: &VenueRestDeribit, request: &OrderRequest) -> String {
        said(&self.0, &rest.submit_order(&self.keyed(request), &self.0))
    }

    fn cancel(&self, rest: &VenueRestDeribit, order_client_id: &str) -> String {
        format!("{:?}", rest.cancel_order(self.0.parse(order_client_id), &self.0))
    }

    fn modify(
        &self,
        rest: &VenueRestDeribit,
        order: &OrderRequest,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> String {
        said(&self.0, &rest.modify_order(&self.keyed(order), &self.0, new_qty, new_price))
    }
}

/// Every request the venue received, in order: its method and its `params` bytes.
fn wire(fake: &FakeDeribit) -> Vec<(String, String)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    fake.methods()
        .into_iter()
        .map(|method| {
            let at = seen.entry(method.clone()).or_default();
            let params =
                fake.params_of(&method).get(*at).map_or_else(String::new, Value::to_string);
            *at += 1;
            (method, params)
        })
        .collect()
}

/// One scenario through the doors under both tables, each on a fresh venue: the same requests reach it and the doors
/// answer the same. Returns what the venue received.
fn twin(
    script: impl Fn() -> Vec<Session>,
    mount: impl Fn(&FakeDeribit) -> VenueRestDeribit,
    drive: impl Fn(&Door, &VenueRestDeribit) -> Vec<String>,
) -> Vec<(String, String)> {
    let run = |door: Door| {
        let fake = FakeDeribit::spawn(script());
        let rest = mount(&fake);
        let answers = drive(&door, &rest);
        (wire(&fake), answers)
    };
    let (own_wire, own_answers) = run(Door(table()));
    let (other_wire, other_answers) = run(Door(Arc::new(OrderSessions::new())));
    assert_eq!(other_wire, own_wire, "the venue receives the same requests under either table");
    assert_eq!(other_answers, own_answers, "the doors answer the same under either table");
    assert!(!own_wire.is_empty(), "the scenario reached the venue");
    own_wire
}

fn methods(wire: &[(String, String)]) -> Vec<&str> {
    wire.iter().map(|(method, _)| method.as_str()).collect()
}

/// **A limit order, its edit and its cancel**: the edit and the cancel find the venue's id the submit filed, and ask
/// nothing by label.
#[test]
fn a_limit_order_its_edit_and_its_cancel() {
    let sent = twin(
        || vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])],
        client,
        |door, rest| {
            vec![
                door.submit(rest, &limit_buy()),
                door.modify(rest, &limit_buy(), Some(30.0), Some(50_001.0)),
                door.cancel(rest, LIMIT_ID),
            ]
        },
    );
    assert_eq!(methods(&sent), ["private/buy", "private/edit", "private/cancel"]);
}

/// **A stop and its trigger's edit.**
#[test]
fn a_stop_and_its_trigger_edit() {
    let sent = twin(
        || vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])],
        client,
        |door, rest| {
            vec![
                door.submit(rest, &stop_sell()),
                door.modify(rest, &stop_sell(), None, Some(48_500.7)),
            ]
        },
    );
    assert_eq!(methods(&sent), ["private/sell", "private/edit"]);
}

/// **A combo** goes out under the combo order's label.
#[test]
fn a_combo_order() {
    let spec = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 2.0,
        legs: vec![
            OrderComboLeg { symbol: "BTCUSD_260626".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "BTCUSD_270327".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(0.015),
        time_in_force: Default::default(),
        account: None,
        order_client_id: None,
    };
    let request = OrderRequest {
        timestamp: TS,
        ..build_combo(&spec, key(COMBO_ID)).expect("the spec is valid")
    };
    let sent = twin(
        || vec![Session::OkForever],
        |fake| {
            let grid = SymbolProperties {
                tick_size: 0.0005,
                step_size: 0.1,
                min_qty: 0.1,
                ..Default::default()
            };
            VenueRestDeribit::new(transport_against(fake), "BTC-27MAR26-100000-C", grid, "BTC")
                .with_order_sessions(vike_order_sessions::test_support::table())
        },
        |door, rest| vec![door.submit(rest, &request)],
    );
    assert_eq!(methods(&sent), ["private/create_combo", "public/get_instrument", "private/buy"]);
}

/// **An ambiguous submit** is asked for by its label, and the venue's id that lookup filed serves its cancel.
#[test]
fn an_ambiguous_submit_is_asked_for_by_its_label() {
    let request = OrderRequest { order_client_id: key(AMBIGUOUS_ID), ..limit_buy() };
    let sent = twin(
        || vec![Session::NoAnswerOn { method: "private/buy", absent: false }],
        client,
        |door, rest| vec![door.submit(rest, &request), door.cancel(rest, AMBIGUOUS_ID)],
    );
    assert_eq!(
        methods(&sent),
        ["private/buy", "private/get_order_state_by_label", "private/cancel"]
    );
}

/// **An order this client did not submit**: its cancel and its edit each ask the venue for it by label.
#[test]
fn an_adopted_orders_cancel_and_edit_ask_by_label() {
    let adopted = OrderRequest { order_client_id: key(ADOPTED_ID), ..limit_buy() };
    let sent = twin(
        || vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])],
        client,
        |door, rest| {
            vec![
                door.cancel(rest, ADOPTED_ID),
                door.modify(rest, &adopted, Some(30.0), Some(50_001.0)),
            ]
        },
    );
    assert_eq!(
        methods(&sent),
        [
            "private/get_order_state_by_label",
            "private/cancel",
            "private/get_order_state_by_label",
            "private/edit"
        ]
    );
}

/// **A cancel no currency answers by label** matches the account's open orders by our label.
#[test]
fn a_cancel_matches_the_open_orders_by_label() {
    const OPEN: &str = r#"[
        {"instrument_name":"BTC-PERPETUAL","order_id":"888","label":"hand-placed-1","creation_timestamp":1700000000900},
        {"instrument_name":"ETH_USDC-PERPETUAL","order_id":"USDC-777","label":"S00A307k3x9q2m7d1p8OL","creation_timestamp":1700000000000},
        {"instrument_name":"BTC-PERPETUAL","order_id":"999","label":"","creation_timestamp":1700000000900}
    ]"#;
    let sent = twin(
        || vec![Session::OpenOrdersAnswer(OPEN)],
        |fake| {
            let rows: InstrumentRows = Box::new(|name| {
                Err(vike_deribit::refusals::RefusalDeribitForeign::RowUnread {
                    name: name.to_string(),
                })
            });
            client(fake).with_foreign_instruments(
                MoneyModel {
                    kind: NotionalKind::Inverse,
                    settle: vike_model::currency_asset("BTC").expect("a coin"),
                },
                rows,
            )
        },
        |door, rest| vec![door.cancel(rest, ADOPTED_ID)],
    );
    assert_eq!(
        methods(&sent),
        ["private/get_order_state_by_label", "private/get_open_orders", "private/cancel"]
    );
    assert_eq!(sent[2].1, r#"{"order_id":"USDC-777"}"#);
}

/// **A stop that fired**: the id it was accepted under is gone, the label names the child, and the cancel files the
/// child in its place, so a second cancel names the child at once.
#[test]
fn a_fired_stops_child_is_filed_where_the_stop_was() {
    let sent = twin(
        || vec![Session::TriggeredStop],
        client,
        |door, rest| {
            vec![
                door.submit(rest, &stop_sell()),
                door.cancel(rest, STOP_ID),
                door.cancel(rest, STOP_ID),
            ]
        },
    );
    assert_eq!(
        methods(&sent),
        [
            "private/sell",
            "private/cancel",
            "private/get_order_state_by_label",
            "private/cancel",
            "private/cancel"
        ],
        "the stop's id, the lookup, the child's, then the child's at once"
    );
    assert_eq!(sent[4].1, r#"{"order_id":"146099"}"#);
}

/// **The stamp a label row is judged by** is filed by the order too: a row created long before this order's submit
/// is not this order, so the cancel finds nothing to cancel and sends none.
#[test]
fn a_label_row_older_than_the_orders_stamp_is_not_the_order() {
    let sent = twin(
        || {
            vec![Session::Scripted(&[
                // a reply naming no order: the submit's fate is open, and a spent hold asks nothing
                ("private/buy", r#"{"trades":[]}"#),
                (
                    "private/get_order_state_by_label",
                    r#"[{"order_id":"777","creation_timestamp":1699999000000}]"#,
                ),
            ])]
        },
        |fake| client(fake).with_submit_hold_limit(Duration::ZERO),
        |door, rest| vec![door.submit(rest, &limit_buy()), door.cancel(rest, LIMIT_ID)],
    );
    assert_eq!(methods(&sent), ["private/buy", "private/get_order_state_by_label"]);
}

/// **A key this table did not give** is refused at every door with nothing sent: the submit's terminal reject, the
/// cancel's not-sent error (whose advisory says NOT SENT), and the modify's not-sent refusal.
#[test]
fn a_foreign_key_is_refused_at_every_door_and_nothing_is_sent() {
    let fake = FakeDeribit::spawn(vec![Session::OkForever]);
    let rest = client(&fake);
    let sessions = Arc::new(OrderSessions::new());
    let request = OrderRequest { order_client_id: foreign_key(), ..limit_buy() };
    // the not-sent refusal of a key the table did not give
    let not_sent = RefusalExecutionOrder::OrderKeyNotInTable.checked_error();

    let submitted = rest.submit_order(&request, &sessions);
    assert_matches!(submitted.as_slice(), [Event::OrderSubmitted(_), rejected @ Event::OrderRejected(_)] if error_of(rejected) == not_sent);
    assert_eq!(
        said(&sessions, &submitted),
        said(&sessions, &refused(&request, RefusalExecutionOrder::OrderKeyNotInTable))
    );

    let err = rest.cancel_order(foreign_key(), &sessions).expect_err("nothing to cancel");
    assert_eq!((err.code, err.msg.as_str()), (0, ORDER_KEY_NOT_IN_TABLE));
    assert_matches!(
        cancel_rejected(request.order_client_id, &err),
        advisory @ Event::OrderCancelRejected(_) if error_of(&advisory) == not_sent
    );

    let modified = rest.modify_order(&request, &sessions, Some(30.0), None);
    assert_matches!(modified.as_slice(), [refusal @ Event::OrderModifyRejected(_)] if error_of(refusal) == not_sent);

    assert!(fake.methods().is_empty(), "nothing reaches the venue: {:?}", fake.methods());
}

/// **Through the actor loop the client runs** (`run_loop` over the fence): a keyed order's answers name its key; a
/// foreign key's submit is the terminal reject and its cancel the not-sent advisory, each naming that key, and only our
/// order reaches the venue.
#[test]
fn the_actor_loop_answers_by_key_and_refuses_a_foreign_one() {
    let fake = FakeDeribit::spawn(vec![Session::OkForever]);
    let rest = client(&fake);
    let (events, mut ingest) = event_channel(64);
    let fence = Arc::new(SubmitFence::new(events.clone()));
    let sessions = table();
    let ours = key(LIMIT_ID);
    // a request naming a key no table gave
    let theirs = OrderRequest { order_client_id: foreign_key(), ..limit_buy() };

    let (commands, rx) = mpsc::channel();
    for command in [
        ExecutionClientActorCommand::Submit(
            Box::new(limit_buy()),
            Instant::now(),
            Arc::clone(&sessions),
        ),
        ExecutionClientActorCommand::Submit(
            Box::new(theirs),
            Instant::now(),
            Arc::clone(&sessions),
        ),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: foreign_key(), sessions: Arc::clone(&sessions) },
        },
        ExecutionClientActorCommand::Shutdown,
    ] {
        commands.send(command).expect("the loop's channel is open");
    }
    run_loop(
        &VenueRestOrderSubmitFence::new(&rest, &fence),
        &events,
        &rx,
        Vec::new,
        Duration::from_secs(3600),
    );

    let answered = drain_ready(|| ingest.try_recv().ok());
    // the not-sent refusal of a key the table did not give
    let not_sent = RefusalExecutionOrder::OrderKeyNotInTable.checked_error();
    assert_matches!(
        answered.as_slice(),
        [
            Event::OrderSubmitted(a),
            Event::OrderAccepted(b),
            Event::OrderSubmitted(c),
            rejected @ Event::OrderRejected(r),
            advisory @ Event::OrderCancelRejected(v),
        ] if a.order_client_id == ours && b.order_client_id == ours
            && c.order_client_id == foreign_key() && r.order_client_id == foreign_key()
            && v.order_client_id == foreign_key()
            && error_of(rejected) == not_sent && error_of(advisory) == not_sent,
        "{answered:?}"
    );
    assert_eq!(fake.methods(), ["private/buy"], "only our order reaches the venue");
}

/// **The parse of a pumped row**: each event names its order by the key its label parses to in the host's table, and
/// that key renders the label back; a hand-placed order's label is a foreign key; an empty or absent label is the
/// empty key.
#[test]
fn a_pumped_row_names_the_key_its_label_parses_to() {
    let frame: Value = serde_json::from_str(r#"{"jsonrpc":"2.0","method":"subscription","params":{
        "channel":"user.trades.any.any.raw","data":[
        {"trade_id":"t-1","label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50000.5,"fee":0.0002,"fee_currency":"BTC","liquidity":"M","timestamp":1700000000100,"state":"open"},
        {"trade_id":"t-3","label":"hand-placed-1","order_id":"146070","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000300,"state":"filled"},
        {"trade_id":"t-4","label":"","order_id":"146071","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000400,"state":"filled"},
        {"trade_id":"t-5","order_id":"146072","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000500,"state":"open"}
    ]}}"#).expect("JSON");
    let sessions = OrderSessions::new();
    let events = map_deribit_private(&frame, Venue::Deribit, SYMBOL, &sessions);
    let mut labels = Vec::new();
    for event in &events {
        let key = *event.order_client_id().expect("every row names its order");
        let label = sessions.render(key);
        assert_eq!(
            label.as_str().is_empty(),
            key.is_empty(),
            "only the empty key renders empty: {event:?}"
        );
        labels.push((label.as_str().to_string(), key.is_ours()));
    }
    assert!(labels.iter().any(|(label, _)| label == LIMIT_ID), "{labels:?}");
    assert!(labels.contains(&("hand-placed-1".to_string(), false)), "{labels:?}");
    assert!(
        events.iter().any(|e| e.order_client_id().is_some_and(OrderIdKey::is_empty)),
        "the empty labels name the empty key"
    );
}
