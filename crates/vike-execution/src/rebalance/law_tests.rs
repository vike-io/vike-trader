//! The machine's transitions (the specification's §3.1 and §3.3) over a recording venue: each act the law asks for
//! is carried out by hand, each child placed takes the mount's next id and is named back to the law, and each fill
//! moves the venue's book as an engine's fill would.

use std::cell::RefCell;

use vike_model::{
    ContractValue, Grid, MarginMode, OrderStrategyIds, RebalanceLeg, RebalanceOptions,
};

use super::super::RebalanceBookLeg;
use super::*;

const ACCOUNT: &str = "binance";

/// The id the broker stamped on every request here, out of the children's range.
const REQUEST_ID: u64 = 100;

fn sym(name: &str) -> Symbol {
    Symbol::new(name)
}

fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("not zero")
}

fn leg(
    name: &str,
    position: f64,
    price: f64,
    lot: f64,
    margin_mode: MarginMode,
) -> RebalanceBookLeg {
    RebalanceBookLeg {
        leg: sym(name),
        account: sym(ACCOUNT),
        weight: 0.0,
        position,
        price,
        value: ContractValue::linear(1.0),
        rate: 1.0,
        grid: Grid { tick_size: None, lot_size: Some(lot), min_notional: None, min_qty: None },
        margin_mode,
        margin_rate: 0.1,
    }
}

/// An order the venue holds: its id, leg and whether it is reduce-only.
#[derive(Clone)]
struct Working {
    id: OrderStrategyId,
    leg: Symbol,
    reduce_only: bool,
}

/// The engine the law runs over: a book (cash, positions, prices), the orders working, a commission charged on each fill,
/// and the mount's id counter every order it places mints from.
struct Venue {
    book: RefCell<RebalanceBook>,
    working: RefCell<Vec<Working>>,
    placed: RefCell<Vec<(OrderStrategyId, RebalanceChild)>>,
    ids: RefCell<OrderStrategyIds>,
}

impl Venue {
    fn new(equity_cash: f64, commission_rate: f64, legs: Vec<RebalanceBookLeg>) -> Self {
        let book = RebalanceBook {
            free_cash: equity_cash,
            commission_rate,
            legs,
            ..RebalanceBook::default()
        };
        let venue = Venue {
            book: RefCell::new(book),
            working: RefCell::new(Vec::new()),
            placed: RefCell::new(Vec::new()),
            ids: RefCell::new(OrderStrategyIds::default()),
        };
        venue.revalue();
        venue
    }

    fn revalue(&self) {
        let mut b = self.book.borrow_mut();
        let held: f64 = b.legs.iter().map(|l| l.position * l.price).sum();
        b.equity = b.free_cash + held;
    }

    /// Carry out `acts` as an engine does: a cancel ends the order, a placed child takes the next id, is named back
    /// to `law`, and works.
    fn carry(&self, law: &mut RebalanceLaw, acts: &[RebalanceAct]) {
        for act in acts {
            match act {
                RebalanceAct::Cancel(order) => self.end(*order),
                RebalanceAct::Place(child) => {
                    let order = self.ids.borrow_mut().mint();
                    law.placed(order);
                    self.placed.borrow_mut().push((order, child.clone()));
                    let (leg, reduce_only) = (child.leg, child.reduce_only);
                    self.working.borrow_mut().push(Working { id: order, leg, reduce_only });
                }
                RebalanceAct::Deny { .. } | RebalanceAct::End(_) => {}
            }
        }
    }

    /// The working child on `leg` fills `qty` at its leg's price, its commission out of the cash, and ends.
    fn fill(&self, leg: &str, qty: f64) {
        let (order, child) = self
            .placed
            .borrow()
            .iter()
            .rev()
            .find(|(order, c)| c.leg == sym(leg) && self.works(*order))
            .cloned()
            .expect("a working child on the leg");
        {
            let mut b = self.book.borrow_mut();
            let commission_rate = b.commission_rate;
            let l = b.legs.iter_mut().find(|l| l.leg == child.leg).expect("a leg");
            let notional = qty * l.price;
            l.position += f64::from(child.side) * qty;
            b.free_cash -= f64::from(child.side) * notional + notional * commission_rate;
        }
        self.end(order);
        self.revalue();
    }

    fn end(&self, order: OrderStrategyId) {
        self.working.borrow_mut().retain(|w| w.id != order);
    }

    /// A working order the strategy placed itself, under the mount's next id.
    fn rests(&self, leg: &str, reduce_only: bool) -> OrderStrategyId {
        let order = self.ids.borrow_mut().mint();
        self.working.borrow_mut().push(Working { id: order, leg: sym(leg), reduce_only });
        order
    }
}

impl RebalanceSeam for Venue {
    fn book(&self, request: &RebalanceRequest) -> Result<RebalanceBook, RebalanceBroken> {
        let held = self.book.borrow();
        let mut book = RebalanceBook { legs: Vec::new(), ..held.clone() };
        for want in &request.legs {
            let mut row = held
                .legs
                .iter()
                .find(|l| l.leg == want.leg)
                .cloned()
                .ok_or(RebalanceBroken::Undeclared { leg: want.leg })?;
            row.weight = want.weight;
            book.legs.push(row);
        }
        Ok(book)
    }

    fn works(&self, order: OrderStrategyId) -> bool {
        self.working.borrow().iter().any(|w| w.id == order)
    }

    fn working_on(&self, leg: Symbol, reduce_only: bool) -> Vec<OrderStrategyId> {
        let working = self.working.borrow();
        working
            .iter()
            .filter(|w| w.leg == leg && w.reduce_only == reduce_only)
            .map(|w| w.id)
            .collect()
    }
}

fn request(label: &str, legs: &[(&str, f64)]) -> RebalanceRequest {
    RebalanceRequest {
        label: label.into(),
        id: OrderStrategyId::new(REQUEST_ID),
        legs: legs.iter().map(|(l, w)| RebalanceLeg { leg: sym(l), weight: *w }).collect(),
        options: RebalanceOptions::default(),
    }
}

/// The owner's book of §2.3 on a spot account: 10,000 in BTC 6,000 and ETH 4,000, no cash; SOL declared, not held.
fn owners_venue() -> Venue {
    Venue::new(
        0.0,
        0.001,
        vec![
            leg("BTC", 0.1, 60_000.0, 0.0001, MarginMode::Cash),
            leg("ETH", 1.0, 4_000.0, 0.0001, MarginMode::Cash),
            leg("SOL", 0.0, 200.0, 0.01, MarginMode::Cash),
        ],
    )
}

/// The children `acts` places, as `(label, side, qty, reduce_only)`: the label is the words people read.
fn placed(acts: &[RebalanceAct]) -> Vec<(String, i32, f64, bool)> {
    acts.iter()
        .filter_map(|a| match a {
            RebalanceAct::Place(c) => Some((c.label.clone(), c.side, c.qty, c.reduce_only)),
            _ => None,
        })
        .collect()
}

fn end_of(acts: &[RebalanceAct]) -> Option<RebalanceEnd> {
    acts.iter().find_map(|a| match a {
        RebalanceAct::End(e) => Some(e.clone()),
        _ => None,
    })
}

/// A node's end (`CancelCause::Node`), its error read back as the [`RebalanceEnded`] it was built from: its `Display`
/// is the words a screen renders of it.
fn node_end(end: Option<RebalanceEnd>) -> RebalanceEnded {
    let Some(RebalanceEnd::Canceled { cause: CancelCause::Node, error: Some(error) }) = end else {
        panic!("not the node's end: {end:?}")
    };
    let error = error.written();
    let [vike_errors::ParamValue::Text(name), vike_errors::ParamValue::Text(words)] =
        error.params()
    else {
        panic!("{error:?}")
    };
    let (name, words) = (name.written().to_string(), words.written().to_string());
    [
        RebalanceEnded::Short { name: name.clone(), notes: words.clone() },
        RebalanceEnded::Stopped { name, why: words },
    ]
    .into_iter()
    .find(|ended| ended.error_code() == error)
    .expect("a RebalanceEnded")
}

/// Row 1, the owner's example over the machine: the sale goes first, the buy waits for its END and is sized on what
/// it raised (9.84 SOL, every increase cut by one scale), and the end says what was cut.
#[test]
fn the_owners_example_sells_first_then_buys_on_what_the_sale_raised() {
    let venue = owners_venue();
    let basket = request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);
    let (mut law, acts) = RebalanceLaw::accept(basket, &venue, Vec::new()).unwrap();
    assert_eq!(placed(&acts), vec![("BTC/basket".to_string(), -1, 0.0333, true)]);
    assert_eq!(law.phase, RebalancePhase::Reducing);
    venue.carry(&mut law, &acts);
    assert!(law.drive(&venue).is_empty(), "no increase before the sale ends");
    venue.fill("BTC", 0.0333);
    let acts = law.drive(&venue);
    assert_eq!(placed(&acts), vec![("SOL/basket".to_string(), 1, 9.84, false)]);
    assert_eq!(law.phase, RebalancePhase::Increasing);
    venue.carry(&mut law, &acts);
    assert!(law.drive(&venue).is_empty(), "the buy works");
    venue.fill("SOL", 9.84);
    let ended = node_end(end_of(&law.drive(&venue)));
    assert!(matches!(ended, RebalanceEnded::Short { .. }), "a cut is no Filled: {ended:?}");
    let words = ended.to_string();
    assert!(words.starts_with("rebalance 100 (basket) ended short"), "{words}");
    assert!(words.contains("every increase cut to s = 0.9845"), "{words}");
    let cash = venue.book.borrow().free_cash;
    assert!((cash - 26.034).abs() < 1e-6, "{cash}");
}

/// A book already at its targets plans nothing and ends `Filled` at once.
#[test]
fn a_book_at_its_targets_ends_filled_at_once() {
    let venue = owners_venue();
    let at = request("same", &[("BTC", 0.6), ("ETH", 0.4)]);
    let (_, acts) = RebalanceLaw::accept(at, &venue, Vec::new()).unwrap();
    assert!(placed(&acts).is_empty());
    assert_eq!(end_of(&acts), Some(RebalanceEnd::Filled));
}

/// Row 6, wave 0: a working opening order on a leg is cancelled by its id before the plan, and the plan waits for it
/// to end; a reduce-only exit is left alone.
#[test]
fn wave_zero_cancels_the_opening_orders_on_the_legs_and_waits_for_them() {
    let venue = owners_venue();
    let sol_entry = venue.rests("SOL", false);
    let btc_stop = venue.rests("BTC", true);
    let basket = request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);
    let (mut law, acts) = RebalanceLaw::accept(basket, &venue, Vec::new()).unwrap();
    assert_eq!(acts, vec![RebalanceAct::Cancel(sol_entry)]);
    assert_eq!(law.phase, RebalancePhase::Clearing);
    assert!(law.drive(&venue).is_empty(), "the cancel has not ended yet");
    venue.end(sol_entry);
    let acts = law.drive(&venue);
    assert_eq!(placed(&acts), vec![("BTC/basket".to_string(), -1, 0.0333, true)]);
    assert!(venue.works(btc_stop), "a partial reduction keeps its exit");
}

/// Row 5 and the coordinator's decision: a flip is a reduce-only close then the open; when the close ended short of
/// zero, the open is not sent and the end says why.
#[test]
fn a_flip_opens_only_once_its_close_reached_zero() {
    let margin =
        || Venue::new(6_000.0, 0.0, vec![leg("ETH", 1.0, 4_000.0, 0.01, MarginMode::Cross)]);
    let flip = || request("flip", &[("ETH", -0.2)]);

    let venue = margin();
    let (mut law, acts) = RebalanceLaw::accept(flip(), &venue, Vec::new()).unwrap();
    assert_eq!(placed(&acts), vec![("ETH/flip".to_string(), -1, 1.0, true)]);
    venue.carry(&mut law, &acts);
    venue.fill("ETH", 1.0);
    let acts = law.drive(&venue);
    assert_eq!(placed(&acts), vec![("ETH/flip".to_string(), -1, 0.5, false)]);

    let venue = margin();
    let (mut law, acts) = RebalanceLaw::accept(flip(), &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    venue.fill("ETH", 0.4);
    let acts = law.drive(&venue);
    assert!(placed(&acts).is_empty(), "no open on a close that left 0.6");
    let words = node_end(end_of(&acts)).to_string();
    assert!(words.contains("not flat: the open was not sent"), "{words}");
}

/// Row 7: a leg its close left flat sheds its reduce-only exits before the increases go.
#[test]
fn a_leg_left_flat_has_its_reduce_only_exits_cancelled() {
    let venue = owners_venue();
    let eth_stop = venue.rests("ETH", true);
    let out = request("out", &[("ETH", 0.0), ("SOL", 0.2)]);
    let (mut law, acts) = RebalanceLaw::accept(out, &venue, Vec::new()).unwrap();
    assert_eq!(placed(&acts), vec![("ETH/out".to_string(), -1, 1.0, true)]);
    venue.carry(&mut law, &acts);
    venue.fill("ETH", 1.0);
    let acts = law.drive(&venue);
    assert_eq!(acts.first(), Some(&RebalanceAct::Cancel(eth_stop)));
    assert_eq!(placed(&acts).len(), 1, "then SOL: {acts:?}");
}

/// Rows 11 and 17: an interruption cancels every child still working, by its id, and ends `Canceled` by its user
/// with no error (SPEC_NO_TEXT §3.4: no words); nothing more is sent.
#[test]
fn an_interruption_cancels_the_working_children_and_ends() {
    let venue = owners_venue();
    let basket = request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);
    let (mut law, acts) = RebalanceLaw::accept(basket, &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    let btc = law.children[0].id.expect("named by the engine");
    assert!(law.names_child(btc));
    let acts = law.end_by(&venue);
    assert_eq!(acts[0], RebalanceAct::Cancel(btc));
    assert_eq!(
        end_of(&acts),
        Some(RebalanceEnd::Canceled { cause: CancelCause::User, error: None })
    );
    // the new one waits for the old one's child while it still works, and plans at once once it ended
    let next = || request("next", &[("BTC", 0.5), ("ETH", 0.5)]);
    let (law, acts) = RebalanceLaw::accept(next(), &venue, vec![btc]).unwrap();
    assert!(acts.is_empty());
    assert_eq!(law.phase, RebalancePhase::Clearing, "the old child still works");
    venue.end(btc);
    let (law, acts) = RebalanceLaw::accept(next(), &venue, vec![btc]).unwrap();
    assert_eq!(law.phase, RebalancePhase::Reducing, "the old child ended: it plans at once");
    assert_eq!(placed(&acts), vec![("BTC/next".to_string(), -1, 0.0166, true)]);
}

/// §3.3 / ruling 2: a restart before the plan ends it at once; one between the waves waits for its reductions and
/// sends no increase; one while the increases work ends as usual.
#[test]
fn a_restart_sends_no_order_on_a_plan_made_before_it() {
    let basket = || request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);

    let venue = owners_venue();
    venue.rests("SOL", false);
    let (mut law, _) = RebalanceLaw::accept(basket(), &venue, Vec::new()).unwrap();
    let words = node_end(end_of(&law.restored())).to_string();
    assert!(words.contains("restart before planning"), "{words}");

    let venue = owners_venue();
    let (mut law, acts) = RebalanceLaw::accept(basket(), &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    assert!(law.restored().is_empty());
    assert!(law.drive(&venue).is_empty(), "the restored sale still works");
    venue.fill("BTC", 0.0333);
    let acts = law.drive(&venue);
    assert!(placed(&acts).is_empty(), "no increase after the restart");
    let words = node_end(end_of(&acts)).to_string();
    assert!(words.contains("restart: increases not sent"), "{words}");

    let venue = owners_venue();
    let (mut law, acts) = RebalanceLaw::accept(basket(), &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    venue.fill("BTC", 0.0333);
    let acts = law.drive(&venue);
    venue.carry(&mut law, &acts);
    assert!(law.restored().is_empty());
    venue.fill("SOL", 9.84);
    assert!(end_of(&law.drive(&venue)).is_some(), "it ends as usual");
}

/// The engine names each child in the order it placed them; naming one again (a restore naming every child its
/// journal holds) is nothing. A child never named counts as ended: a law restored from a state saved before its
/// children were named ends with no increase sent, never waiting on an order it cannot ask about.
#[test]
fn the_engine_names_each_child_and_a_child_never_named_counts_as_ended() {
    let venue = Venue::new(
        6_000.0,
        0.0,
        vec![
            leg("BTC", 1.0, 100.0, 0.01, MarginMode::Cross),
            leg("ETH", 1.0, 100.0, 0.01, MarginMode::Cross),
        ],
    );
    let out = || request("out", &[("BTC", 0.0), ("ETH", 0.0)]);
    let (mut law, acts) = RebalanceLaw::accept(out(), &venue, Vec::new()).unwrap();
    assert_eq!(placed(&acts).len(), 2, "two reductions");
    let saved = law.clone();
    venue.carry(&mut law, &acts);
    let named: Vec<_> = law.children.iter().map(|c| c.id).collect();
    assert_eq!(named, vec![Some(id(1)), Some(id(2))], "in the order they were placed");
    law.placed(id(1));
    law.placed(id(2));
    law.placed(id(9));
    assert_eq!(
        law.children.iter().map(|c| c.id).collect::<Vec<_>>(),
        named,
        "naming again is nothing"
    );
    assert!(law.names_child(id(2)) && !law.names_child(id(9)));
    assert!(!law.names_child(OrderStrategyId::new(REQUEST_ID).unwrap()), "the request is no child");

    // restored from the state saved before the engine named them: nothing to ask about, so it ends at once
    let mut restored = saved.clone();
    assert!(restored.restored().is_empty());
    let words = node_end(end_of(&restored.drive(&venue))).to_string();
    assert!(words.contains("restart: increases not sent"), "{words}");
    // ...unless the engine names them again from its journal: then it waits for them
    let mut restored = saved;
    restored.placed(id(1));
    restored.placed(id(2));
    assert!(restored.restored().is_empty());
    assert!(restored.drive(&venue).is_empty(), "its reductions still work");
}

/// Refused whole, nothing sent: a leg named twice, an undeclared leg, a short on a spot leg.
#[test]
fn a_request_the_plan_cannot_work_is_refused_whole() {
    let venue = owners_venue();
    let twice = request("x", &[("BTC", 0.4), ("BTC", 0.2)]);
    assert_eq!(
        RebalanceLaw::accept(twice, &venue, Vec::new()).err(),
        Some(RebalanceBroken::DuplicateLeg { leg: sym("BTC") })
    );
    let unknown = request("x", &[("DOGE", 0.4)]);
    let refused = RebalanceLaw::accept(unknown, &venue, Vec::new()).err().unwrap();
    assert_eq!(refused, RebalanceBroken::Undeclared { leg: sym("DOGE") });
    assert_eq!(refused.to_string(), "DOGE is not a symbol this mount declared");
    let short = request("x", &[("SOL", -0.2)]);
    assert_eq!(
        RebalanceLaw::accept(short, &venue, Vec::new()).err(),
        Some(RebalanceBroken::ShortCashLeg { leg: sym("SOL") })
    );
}

/// Row 2: a reduction that filled part of its size, the rest ended by its venue, releases the increases on what it
/// raised, and the end lists the shortfall.
#[test]
fn a_partly_filled_reduction_releases_on_what_it_raised_and_says_so() {
    let venue = owners_venue();
    let basket = request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);
    let (mut law, acts) = RebalanceLaw::accept(basket, &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    venue.fill("BTC", 0.02);
    let acts = law.drive(&venue);
    assert_eq!(placed(&acts), vec![("SOL/basket".to_string(), 1, 5.86, false)]);
    venue.carry(&mut law, &acts);
    venue.fill("SOL", 5.86);
    let words = node_end(end_of(&law.drive(&venue))).to_string();
    assert!(words.contains("BTC: 0.02") && words.contains("of 0.0333"), "{words}");
}

/// A rebalance is named by its id and its label; an empty label is just empty.
#[test]
fn a_rebalance_is_named_by_its_id_and_its_label() {
    assert_eq!(rebalance_name(&request("basket", &[])), "rebalance 100 (basket)");
    assert_eq!(rebalance_name(&request("", &[])), "rebalance 100");
    let unstamped = RebalanceRequest { id: None, ..request("basket", &[]) };
    assert_eq!(rebalance_name(&unstamped), "rebalance basket");
    assert_eq!(child_label(sym("BTC"), "basket"), "BTC/basket");
}

/// The law's state round-trips through serde (the core journals it and keeps it in its `Snapshot`), its children's
/// ids included; a state saved before the ids (its waits by tag) does not read.
#[test]
fn the_law_round_trips_through_serde() {
    let venue = owners_venue();
    venue.rests("SOL", false);
    let basket = request("basket", &[("BTC", 0.4), ("ETH", 0.4), ("SOL", 0.2)]);
    let (law, _) = RebalanceLaw::accept(basket.clone(), &venue, Vec::new()).unwrap();
    let json = serde_json::to_string(&law).unwrap();
    let back: RebalanceLaw = serde_json::from_str(&json).unwrap();
    assert_eq!(back, law);

    let venue = owners_venue();
    let (mut law, acts) = RebalanceLaw::accept(basket, &venue, Vec::new()).unwrap();
    venue.carry(&mut law, &acts);
    let json = serde_json::to_value(&law).unwrap();
    assert_eq!(json["children"][0]["id"], serde_json::json!(1), "a plain number");
    let back: RebalanceLaw = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back, law);

    let mut old = json;
    old["waiting"] = serde_json::json!(["sol-entry"]);
    assert!(serde_json::from_value::<RebalanceLaw>(old).is_err(), "a wait by tag does not read");
}
