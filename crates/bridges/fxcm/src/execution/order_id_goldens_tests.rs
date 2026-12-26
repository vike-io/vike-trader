//! **The exec thread's order-id goldens** (plan D, N5″-4 phase 1): every place `run` and its helpers turn an order client
//! id into something, or something into an order client id, driven the way `run` drives it and written in full to
//! `tests/fixtures/order_id_goldens/execution.txt` (`crate::golden_transcript`).
//!
//! FXCM never sends our order id to the venue: the shim's `CustomID` is a constant per order kind
//! (`tests/fxcm_shim/fxcm_shim_custom_id.rs`), and every request names venue ids only (order, trade, account, offer). So
//! there is no request golden here; what is pinned is every DECODE that lands on our id and every answer the exec thread
//! builds from it:
//!
//! - the drain (`fold_with_rollover` → `fold_envelope` → `map_drained_event`): fills, replays, the venue's cancel and
//!   rejection, an unrouted envelope, a close's legs, an exit's legs, a split that cuts two exits (in the order the
//!   `OrderModified`s go out), the rollover beside a closing fill;
//! - the reconcile listing's name of a routed venue order (`RouteTable::insert` binds `crate::execution::registry`);
//! - the placement, modify and cancel answers (`map_placement`, `map_modify`, `cancel_resting`, `cancel_exit`,
//!   `modify_exit`), a missed Close Limit (`rest_missed`), a confirm (`serve_confirms`, `confirm_unknown`), the
//!   re-teaching after a restart (`bind_restored`, `adopt_taught`), the dead session's refusals (`refuse_every_command`)
//!   and the stale modify's (`answer_stale_modify`).
//!
//! The ids cover each reading the bridge meets: a v2 strategy id, a v2 engine id, an operator's, two v1 ids whose text
//! order is not their number order (`deadbeef10` < `deadbeef9`), and a legacy text. Every venue id is this file's own
//! (`9170001xx` orders, `2870001xx` trades): `RouteTable::insert` and a split write process-wide tables.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_bridge_core::exec_actor::{MAX_MODIFY_WAIT, OrderKeyed};
use vike_bridge_core::execution_drive::drain_ready;
use vike_bridge_core::exit::ExitKind;
use vike_bridge_core::rest::OrderCancelAck;
use vike_execution::OrderKeyIndex;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{OrderCancelIntent, OrderRequest, RefusalOrderId};

use vike_model::test_support::{key, table};

use super::{ExecutionClientActorCommand, RouteTable, UnknownPlacement, UnknownTable};
use crate::execution::close::{CloseTracker, LimitRest};
use crate::execution::commission::OpenCommissions;
use crate::execution::event_mapper::{map_modify, map_placement, plan_modify};
use crate::execution::exit::ExitLeg;
use crate::execution::exit::group::ExitGroup;
use crate::execution::funding::RolloverBooked;
use crate::exit_script::{Script, accepted};
use crate::golden_transcript::Transcript;
use crate::refusals::RefusalFxcmOrder;
use crate::transport::sys::{FxcmError, OrderSideWire, PendingLookup, PlacedOrder};

const GOLDEN: &str = include_str!("../../tests/fixtures/order_id_goldens/execution.txt");

/// A strategy's v2 id.
const STRATEGY: &str = "S000109lq6ie7tdnopzCL";
/// The engine's own v2 id (a fired close: `close::fired_by_the_engine`).
const ENGINE: &str = "E000009lq6ie7tdnopzCL";
/// The operator's (the CLI's) v2 id.
const OPERATOR: &str = "C000009uwoofvyjgw8qCL";
/// Two v1 ids: as text `deadbeef10` sorts before `deadbeef9`.
const V1_NINE: &str = "deadbeef9";
const V1_TEN: &str = "deadbeef10";
/// A legacy text no reading parses.
const LEGACY: &str = "fxt2fx0801";

/// The exec thread's maps, as `run` holds them.
#[derive(Default)]
struct Desk {
    routes: RouteTable,
    placed: OrderKeyIndex<PlacedOrder>,
    closes: OrderKeyIndex<CloseTracker>,
    exits: OrderKeyIndex<ExitGroup>,
    unbuilt: OrderKeyIndex<String>,
    unknown: UnknownTable,
    opens: OpenCommissions,
    rollover: RolloverBooked,
}

impl Desk {
    /// Drain ONE shim envelope as `drain_events` does (the session's currency is `USD`).
    fn drain(&mut self, v: Value) -> Vec<Event> {
        super::fold_with_rollover(
            v,
            &mut self.routes,
            &mut self.placed,
            &mut self.closes,
            &mut self.exits,
            &mut self.opens,
            &mut self.rollover,
            || Some("USD".to_string()),
        )
    }

    /// What `run`'s `Submit` arm does with an accepted placement: route the venue order, keep its cancel ids.
    fn placed(&mut self, order_client_id: &str, order_id: &str) {
        self.routes.insert(order_id.to_string(), key(order_client_id));
        self.placed.insert(key(order_client_id), resting(order_id));
    }

    /// An exit of `kind` over `legs` held as `run` holds one: every leg routed, the group, the first leg's cancel ids.
    fn exit(&mut self, order_client_id: &str, kind: ExitKind, legs: Vec<ExitLeg>) {
        for leg in &legs {
            self.routes.insert(leg.order_id.clone(), key(order_client_id));
        }
        self.placed.insert(key(order_client_id), legs[0].as_placed());
        self.exits.insert(key(order_client_id), ExitGroup::new(kind, false, "EUR/USD", legs));
    }
}

/// A shim fill envelope, in the grammar `fcshim.cpp`'s `pushFill` writes.
fn fill(order_id: &str, trade_id: &str, side: &str, amount: i64) -> Value {
    json!({"kind":"fill","order_id":order_id,"trade_id":trade_id,"instrument":"EUR/USD","side":side,
        "amount":amount,"rate":1.1,"commission":0.0,"remain_trade_id":"","timestamp":7})
}

/// The venue's removal of an order (`canceled`: Orders Delete status `C`; `rejected`: status `R`).
fn removed(kind: &str, order_id: &str) -> Value {
    json!({"kind":kind,"order_id":order_id,"reason":"removed at the venue","timestamp":8})
}

fn resting(order_id: &str) -> PlacedOrder {
    PlacedOrder {
        order_id: order_id.into(),
        offer_id: "1".into(),
        account_id: "7".into(),
        rate: 1.0925,
    }
}

/// One SELL exit leg on a long trade.
fn leg(order_id: &str, trade_id: &str, units: i64) -> ExitLeg {
    ExitLeg {
        order_id: order_id.into(),
        trade_id: trade_id.into(),
        units,
        rate: 1.085,
        account_id: "7".into(),
        offer_id: "1".into(),
        taken_over: false,
    }
}

/// Long EUR/USD trades of `units`, as `forex_connect_open_trades` writes them.
fn longs(trades: &[(&str, i64)]) -> String {
    let rows: Vec<Value> = trades
        .iter()
        .map(|(trade_id, units)| {
            json!({"trade_id":trade_id,"instrument":"EUR/USD","buysell":"B","amount":units,"open_time":46321.5})
        })
        .collect();
    Value::from(rows).to_string()
}

/// One Orders row as `forex_connect_orders` writes it: a resting BUY limit entry of 1000 EUR/USD.
fn order_row(order_id: &str) -> String {
    format!(
        r#"[{{"order_id":"{order_id}","instrument":"EUR/USD","buysell":"B","amount":1000,"type":"LE","status":"W"}}]"#
    )
}

/// The reconcile listing's report of `order_id`'s row (the process's table, which `RouteTable` binds), its key written as
/// its text through the process's test table it was parsed into.
fn listed(t: &mut Transcript, order_id: &str) {
    let sessions = vike_model::test_support::table();
    for row in
        crate::reconcile::parse_orders(&order_row(order_id), "EURUSD", &sessions).expect("rows")
    {
        t.json("listed", with_order_table(&sessions, || serde_json::to_string(&row)));
    }
}

#[test]
fn the_exec_threads_order_ids_match_their_golden() {
    let mut t = Transcript::default();
    drain_cases(&mut t);
    close_cases(&mut t);
    exit_cases(&mut t);
    answer_cases(&mut t);
    confirm_cases(&mut t);
    teaching_cases(&mut t);
    actor_cases(&mut t);
    t.assert_matches("execution", GOLDEN);
}

fn drain_cases(t: &mut Transcript) {
    t.case(
        "a placement is accepted, routed and bound; its fill and the replay of it reach the order",
    );
    let mut desk = Desk::default();
    t.events("accept", &map_placement(key(STRATEGY), 1_001, Ok("917000101")));
    desk.placed(STRATEGY, "917000101");
    listed(t, "917000101");
    t.events("fill", &desk.drain(fill("917000101", "287000101", "B", 1000)));
    t.events("replayed fill", &desk.drain(fill("917000101", "287000101", "B", 1000)));
    listed(t, "917000101");

    t.case("the venue cancels one routed order and rejects another: each ends its own order and unbinds it");
    desk.placed(V1_NINE, "917000102");
    desk.placed(LEGACY, "917000103");
    t.events("canceled", &desk.drain(removed("canceled", "917000102")));
    t.events("rejected", &desk.drain(removed("rejected", "917000103")));
    listed(t, "917000102");
    listed(t, "917000103");

    t.case("an envelope of an order this process does not route publishes nothing");
    t.events("fill", &desk.drain(fill("917000199", "287000199", "B", 1000)));
    t.events("canceled", &desk.drain(removed("canceled", "917000199")));
    listed(t, "917000199");

    t.case("a closing fill books its rollover beside it");
    desk.placed(OPERATOR, "917000111");
    let mut closing = fill("917000111", "287000101-close-917000111", "S", 1000);
    closing["rollover"] = json!(-0.14);
    t.events("closing fill", &desk.drain(closing));
}

fn close_cases(t: &mut Transcript) {
    t.case("both legs of a close reach the one order and read as one");
    let mut desk = Desk::default();
    desk.routes.insert("917000121".to_string(), key(ENGINE));
    super::register_close(
        &mut desk.routes,
        &mut desk.closes,
        key(ENGINE),
        vec!["917000122".to_string()],
        CloseTracker::new(2000, None),
    );
    listed(t, "917000122");
    t.events("first leg", &desk.drain(fill("917000121", "287000121-close-917000121", "S", 1000)));
    t.events("second leg", &desk.drain(fill("917000122", "287000122-close-917000122", "S", 1000)));

    t.case("a close that stopped short ends cancelled after the fill of its one sent leg");
    desk.routes.insert("917000123".to_string(), key(OPERATOR));
    super::register_close(
        &mut desk.routes,
        &mut desk.closes,
        key(OPERATOR),
        Vec::new(),
        CloseTracker::new(
            1000,
            Some(crate::refusals::RefusalFxcmOrder::CloseTimeRanOut {
                trade_id: "287000124".into(),
                more: 0,
            }),
        ),
    );
    t.events("leg", &desk.drain(fill("917000123", "287000123-close-917000123", "S", 1000)));

    t.case("a Close Limit the venue removed unfilled rests as the trade's take-profit, whose fill ends the order");
    let limit = |desk: &mut Desk, order_id: &str| {
        desk.routes.insert(order_id.to_string(), key(ENGINE));
        let rest = LimitRest { instrument: "EUR/USD".into(), buy: false, rate: 1.0945 };
        let track = CloseTracker::new(10_000, None)
            .with_legs(vec![(order_id.to_string(), 10_000)])
            .resting_at(rest);
        super::register_close(&mut desk.routes, &mut desk.closes, key(ENGINE), Vec::new(), track);
    };
    let mut desk = Desk::default();
    limit(&mut desk, "917000131");
    t.events("removed", &desk.drain(removed("canceled", "917000131")));
    for (missed_key, missed) in crate::execution::close::take_missed(&mut desk.closes) {
        let mut venue = Script::new(&longs(&[("287000131", 10_000)]), "[]");
        venue.placements.push_back(Ok(accepted("917000132", 1.0945)));
        let evs = super::rest_missed(
            missed_key,
            missed,
            &mut desk.routes,
            &mut desk.placed,
            &mut desk.exits,
            &mut venue,
        );
        t.events("rests", &evs);
        t.say(&format!("venue {:?}", venue.log));
    }
    listed(t, "917000132");
    t.events(
        "take-profit fill",
        &desk.drain(fill("917000132", "287000131-close-917000132", "S", 10_000)),
    );

    t.case("a removed Close Limit whose limit cannot rest ends cancelled in both reasons");
    let mut desk = Desk::default();
    limit(&mut desk, "917000133");
    t.events("removed", &desk.drain(removed("rejected", "917000133")));
    for (missed_key, missed) in crate::execution::close::take_missed(&mut desk.closes) {
        let mut venue = Script::new("[]", "[]");
        let evs = super::rest_missed(
            missed_key,
            missed,
            &mut desk.routes,
            &mut desk.placed,
            &mut desk.exits,
            &mut venue,
        );
        t.events("cannot rest", &evs);
    }
}

fn exit_cases(t: &mut Transcript) {
    t.case("a stop over three trades: a leg's fill, the venue's removal of a leg, then the core's cancel");
    let mut desk = Desk::default();
    let order = key(STRATEGY);
    desk.exit(
        STRATEGY,
        ExitKind::Stop,
        vec![
            leg("917000141", "287000141", 1000),
            leg("917000142", "287000142", 1000),
            leg("917000143", "287000143", 1000),
        ],
    );
    t.events("leg fills", &desk.drain(fill("917000141", "287000141-close-917000141", "S", 1000)));
    t.events("leg removed", &desk.drain(removed("canceled", "917000142")));
    listed(t, "917000142");
    let mut venue = Script::new("[]", "[]");
    let group = desk.exits.get_mut(order).expect("the stop");
    let (evs, gone) = super::cancel_exit(group, &mut desk.routes, order, &mut venue);
    t.events("cancel", &evs);
    t.say(&format!("no leg left {gone}; venue {:?}", venue.log));
    listed(t, "917000143");

    t.case(
        "a cancel the venue refuses for one leg of two: the cover that remains, then the refusal",
    );
    let mut desk = Desk::default();
    let order = key(V1_NINE);
    desk.exit(
        V1_NINE,
        ExitKind::Stop,
        vec![leg("917000144", "287000144", 1000), leg("917000145", "287000145", 1000)],
    );
    let mut venue = Script::new("[]", "[]");
    venue.delete_refused.insert("917000145".to_string());
    let group = desk.exits.get_mut(order).expect("the stop");
    let (evs, gone) = super::cancel_exit(group, &mut desk.routes, order, &mut venue);
    t.events("cancel", &evs);
    t.say(&format!("no leg left {gone}; venue {:?}", venue.log));

    t.case("a modify of an exit's rate moves every leg; one leg refused is said");
    for refused in [None, Some("917000147")] {
        let mut desk = Desk::default();
        desk.exit(
            OPERATOR,
            ExitKind::Limit,
            vec![leg("917000146", "287000146", 1000), leg("917000147", "287000147", 1000)],
        );
        let mut venue = Script::new("[]", "[]");
        venue.edit_refused.extend(refused.map(str::to_string));
        let order =
            OrderRequest { order_client_id: key(OPERATOR), qty: 2000.0, ..Default::default() };
        let group = desk.exits.get_mut(key(OPERATOR)).expect("the exit");
        let evs = super::modify_exit(group, &mut desk.routes, &order, None, Some(1.12), &mut venue);
        t.events("modify", &evs);
        t.say(&format!("venue {:?}", venue.log));
    }

    t.case("a partial close cuts two exits of the trade: one OrderModified each, in order client id order");
    let mut desk = Desk::default();
    desk.exit(V1_NINE, ExitKind::Stop, vec![leg("917000181", "287000181", 2000)]);
    desk.exit(V1_TEN, ExitKind::Limit, vec![leg("917000182", "287000181", 2000)]);
    desk.routes.insert("917000183".to_string(), key(OPERATOR));
    let mut split = fill("917000183", "287000181-close-917000183", "S", 1000);
    split["remain_trade_id"] = json!("287000184");
    t.events("partial close", &desk.drain(split));
}

fn answer_cases(t: &mut Transcript) {
    t.case("a placement refused, by the venue and before the send");
    t.events(
        "venue refused",
        &map_placement(
            key(STRATEGY),
            3,
            Err((
                &RefusalFxcmOrder::Native { code: -6, message: "ORA-20115".into() },
                RefusalOrderId::VenueRefused,
            )),
        ),
    );
    t.events(
        "not sent",
        &map_placement(
            key(V1_NINE),
            4,
            Err((
                &RefusalFxcmOrder::KeptName { why: "no such instrument".into() },
                RefusalOrderId::NotSent,
            )),
        ),
    );

    t.case(
        "a cancel of a resting order: no row, unbuilt, cancelled, already gone, unknown, refused",
    );
    let mut desk = Desk::default();
    desk.unbuilt.insert(key(LEGACY), "the session names no account".to_string());
    for order_client_id in [OPERATOR, LEGACY] {
        let event = super::cancel_resting(
            &mut desk.placed,
            &mut desk.routes,
            &desk.unbuilt,
            key(order_client_id),
            |_| unreachable!("nothing is sent for an order held nowhere"),
        );
        t.events("held nowhere", &[event]);
    }
    let answers: [(&str, &str, Result<OrderCancelAck, FxcmError>); 4] = [
        (STRATEGY, "917000151", Ok(OrderCancelAck::Canceled)),
        (ENGINE, "917000152", Ok(OrderCancelAck::AlreadyGone)),
        (
            V1_NINE,
            "917000153",
            Err(FxcmError::SentUnknown {
                code: -8,
                message: "sent, no answer".into(),
                lookup: None,
            }),
        ),
        (
            V1_TEN,
            "917000154",
            Err(FxcmError::Native { code: -6, message: "ORA-20103: order not found".into() }),
        ),
    ];
    for (order_client_id, order_id, answer) in answers {
        desk.placed(order_client_id, order_id);
        let mut asked = Vec::new();
        let event = super::cancel_resting(
            &mut desk.placed,
            &mut desk.routes,
            &desk.unbuilt,
            key(order_client_id),
            |p| {
                asked.push(format!("delete {} {} {}", p.order_id, p.account_id, p.offer_id));
                answer
            },
        );
        t.events("cancel", &[event]);
        t.say(&format!("venue {asked:?}"));
        listed(t, order_id);
    }

    t.case("a modify of a resting order: a size change, no row, accepted, refused");
    let size = plan_modify(1000.0, Some(2000.0), None).expect_err("a size change");
    t.events("size", &[map_modify(key(STRATEGY), None, 9, 0.0, Err((&size.0, size.1)))]);
    let why = super::nothing_to_act_on(&desk.unbuilt, key(LEGACY), &table());
    t.events(
        "no row",
        &[map_modify(key(LEGACY), None, 9, 1.08, Err((&why, RefusalOrderId::NotSent)))],
    );
    t.events("accepted", &[map_modify(key(ENGINE), Some("917000161"), 9, 1.08, Ok(()))]);
    t.events(
        "refused",
        &[map_modify(
            key(V1_TEN),
            Some("917000162"),
            9,
            1.08,
            Err((
                &RefusalFxcmOrder::Native {
                    code: -6,
                    message: "ORA-20115: Stop/Limit price did not pass validation".into(),
                },
                RefusalOrderId::VenueRefused,
            )),
        )],
    );
}

/// The terms a lost placement was sent with.
fn lost() -> UnknownPlacement {
    UnknownPlacement {
        lookup: PendingLookup {
            request_id: "R-1".into(),
            account_id: "7".into(),
            offer_id: "1".into(),
            side: OrderSideWire::Buy,
            amount: 1000,
            limit: true,
            rate: 1.0925,
        },
        timestamp: 42,
    }
}

fn confirm_cases(t: &mut Transcript) {
    t.case("a confirm finds the lost placement: the accept, the route, then its fill");
    let mut desk = Desk::default();
    desk.unknown.insert_key(key(STRATEGY), lost());
    let (tx, confirms) = channel();
    let (reply, _ack) = channel();
    tx.send(super::ConfirmRequest { key: key(STRATEGY), reply }).expect("queued");
    let (mut asked, mut found) = (Vec::new(), Vec::new());
    super::serve_confirms(
        &confirms,
        Duration::from_secs(10),
        &mut desk.unknown,
        &mut desk.placed,
        &mut desk.routes,
        |l| {
            asked.push(l.request_id.clone());
            Ok(Some("917000171".to_string()))
        },
        |event| found.push(event),
    );
    t.say(&format!("looked up {asked:?}"));
    t.events("confirm", &found);
    listed(t, "917000171");
    t.events("fill", &desk.drain(fill("917000171", "287000171", "B", 1000)));

    t.case("a confirm whose lookup names another order's venue id, and one never left unknown, say nothing");
    desk.unknown.insert_key(key(ENGINE), lost());
    desk.routes.insert("917000172".to_string(), key(OPERATOR));
    let evs = super::confirm_unknown(
        &mut desk.unknown,
        &mut desk.placed,
        &mut desk.routes,
        key(ENGINE),
        |_| Ok(Some("917000172".to_string())),
    );
    t.events("collision", &evs);
    let evs = super::confirm_unknown(
        &mut desk.unknown,
        &mut desk.placed,
        &mut desk.routes,
        key(LEGACY),
        |_| unreachable!("an id never left unknown is not looked up"),
    );
    t.events("never unknown", &evs);
}

/// The Offers table as `forex_connect_offers` writes it: EUR/USD under offer id `1`.
const OFFERS: &str = r#"[{"instrument":"EUR/USD","offer_id":"1","bid":1.1,"ask":1.1002,"digits":5,"instrument_type":1,
    "contract_currency":"EUR","contract_multiplier":1.0,"subscription":"T","trading_status":"O","bid_tradable":"T",
    "ask_tradable":"T","base_unit":1000,"quote_age_ms":0}]"#;

fn teaching_cases(t: &mut Transcript) {
    t.case("a restart's re-teaching: bound for the listing, routed, rebuilt where it can be");
    let restored: Vec<vike_execution::RestoredOrder> = [
        // a stop the venue lists on trade 287000191
        (Some("917000191"), STRATEGY, "EURUSD"),
        // a resting entry of EURUSD
        (Some("917000192"), ENGINE, "EURUSD"),
        // an entry of a symbol the Offers table has no row of
        (Some("917000193"), LEGACY, "USDZAR"),
        // no venue id: it teaches nothing
        (None, V1_NINE, "EURUSD"),
        (Some(""), V1_TEN, "EURUSD"),
    ]
    .into_iter()
    .map(|(venue_order_id, order_client_id, symbol)| vike_execution::RestoredOrder {
        venue_order_id: venue_order_id.map(str::to_string),
        ..vike_execution::RestoredOrder::new(key(order_client_id), symbol)
    })
    .collect();
    let mut ours = crate::execution::registry::OrderClientIdLookup::default();
    let taught = super::bind_restored(&restored, &table(), &mut ours);
    t.say(&format!("taught {} of {}", taught.len(), restored.len()));
    let sessions = vike_model::test_support::table();
    for order_id in ["917000191", "917000192", "917000193", ""] {
        let rows =
            crate::reconcile::parse_orders_with(&order_row(order_id), "EURUSD", &ours, &sessions)
                .expect("rows");
        for row in rows {
            t.json("listed", with_order_table(&sessions, || serde_json::to_string(&row)));
        }
    }

    let mut desk = Desk::default();
    let (tx, rx) = channel();
    tx.send(taught).expect("the session thread's lane");
    let trades = longs(&[("287000191", 1000)]);
    let exits = r#"[{"order_id":"917000191","trade_id":"287000191","type":"S","buysell":"S","amount":1000,
        "rate":1.085,"account_id":"7","offer_id":"1"}]"#;
    super::adopt_taught(
        &rx,
        &mut desk.routes,
        &mut desk.placed,
        &mut desk.exits,
        &mut desk.unbuilt,
        || {
            Ok((
                crate::execution::close::parse_open_trades(&trades)?,
                crate::execution::exit::parse_open_exits(exits)?,
            ))
        },
        || {
            let offers =
                crate::account::quote_rate::parse_offers(OFFERS).map_err(|why| why.to_string())?;
            Ok(("7".to_string(), offers))
        },
    );
    for order_client_id in [STRATEGY, ENGINE, LEGACY, V1_NINE] {
        t.say(&format!(
            "{order_client_id}: {}",
            super::nothing_to_act_on(&desk.unbuilt, key(order_client_id), &table())
        ));
    }
    for order_client_id in [ENGINE, LEGACY] {
        let mut asked = Vec::new();
        let event = super::cancel_resting(
            &mut desk.placed,
            &mut desk.routes,
            &desk.unbuilt,
            key(order_client_id),
            |p| {
                asked.push(format!("delete {} {} {}", p.order_id, p.account_id, p.offer_id));
                Ok(OrderCancelAck::Canceled)
            },
        );
        t.events("cancel", &[event]);
        t.say(&format!("venue {asked:?}"));
    }
    t.events(
        "the stop fires",
        &desk.drain(fill("917000191", "287000191-close-917000191", "S", 1000)),
    );
    t.events("the venue removes the entry", &desk.drain(removed("canceled", "917000193")));
}

fn actor_cases(t: &mut Transcript) {
    t.case("a dead session refuses every command in the login's words");
    let (events, mut ingest) = vike_execution::event_channel(64);
    let (tx, rx) = channel();
    let commands = [
        ExecutionClientActorCommand::Submit(
            Box::new(OrderRequest {
                order_client_id: key(STRATEGY),
                venue: vike_model::Venue::Fxcm,
                symbol: "EURUSD".into(),
                side: 1,
                qty: 1000.0,
                order_type: vike_model::OrderType::Limit,
                timestamp: 7,
                ..Default::default()
            }),
            Instant::now(),
            table(),
        ),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: key(STRATEGY), sessions: table() },
        },
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: key(LEGACY), sessions: table() },
        },
        ExecutionClientActorCommand::Modify {
            order: Box::new(OrderRequest {
                order_client_id: key(V1_NINE),
                timestamp: 9,
                ..Default::default()
            }),
            new_qty: None,
            new_price: Some(1.09),
            new_trigger_price: None,
            queued_at: Instant::now(),
            sessions: table(),
        },
        ExecutionClientActorCommand::Shutdown,
    ];
    for command in commands {
        tx.send(command).expect("the loop holds the receiver");
    }
    let spell = super::refuse_every_command(
        &events,
        &rx,
        "FXCM login failed",
        Instant::now() + Duration::from_secs(3600),
        || {},
    );
    t.say(&format!("spell {spell:?}"));
    t.events("refused", &drain_ready(|| ingest.try_recv().ok()));

    t.case("a modify that waited too long is answered unsent");
    let stale = ExecutionClientActorCommand::Modify {
        order: Box::new(OrderRequest { order_client_id: key(ENGINE), ..Default::default() }),
        new_qty: None,
        new_price: Some(1.09),
        new_trigger_price: None,
        queued_at: Instant::now() - MAX_MODIFY_WAIT - Duration::from_secs(1),
        sessions: table(),
    };
    let handed_back = super::answer_stale_modify(&events, Ok(stale)).is_ok();
    t.say(&format!("handed back {handed_back}"));
    for event in drain_ready(|| ingest.try_recv().ok()) {
        // The wait it states is the run's clock (6.0 s, more on a slow runner): only that figure is not pinned.
        let json = crate::golden_transcript::serialized(&event).expect("serializes");
        let json = match (json.find("It waited "), json.find(" s behind")) {
            (Some(at), Some(end)) if at < end => {
                format!("{}<wait>{}", &json[..at + "It waited ".len()], &json[end..])
            }
            _ => json,
        };
        // ...and the same figure as the error's first param
        let json = match json.find(r#"{"float":"#).map(|at| at + r#"{"float":"#.len()) {
            Some(at) => match json[at..].find('}') {
                Some(end) => format!("{}\"<wait>\"{}", &json[..at], &json[at + end..]),
                None => json,
            },
            None => json,
        };
        t.json("stale", Ok(json));
    }
}
