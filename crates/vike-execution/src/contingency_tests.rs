//! The contingency resolver's cases: OTO arms, OCO cancels, OUO spends, the in-pass law, the kind-linked sibling.

use super::*;

/// build_bracket's shape: entry (active, no links needed to hold it), stop + tp held under
/// the entry, cross-linked OCO. Typeless, as a leg recorded before the book knew types.
fn bracket() -> ContingencyBook {
    let mut b = ContingencyBook::new();
    b.insert("entry", None, None, vec!["stop".into(), "tp".into()]);
    b.insert("stop", None, Some("entry".into()), vec!["tp".into()]);
    b.insert("tp", None, Some("entry".into()), vec!["stop".into()]);
    b
}

/// build_ladder's shape: the entry arms a whole-size stop and two targets; the stop and each
/// target are linked OUO.
fn ladder() -> ContingencyBook {
    let ouo = Some(ContingencyType::Ouo);
    let mut b = ContingencyBook::new();
    let exits = ["stop", "t1", "t2"].map(OrderClientId::from).to_vec();
    b.insert("entry", Some(ContingencyType::Oto), None, exits);
    b.insert("stop", ouo, Some("entry".into()), vec!["t1".into(), "t2".into()]);
    b.insert("t1", ouo, Some("entry".into()), vec!["stop".into()]);
    b.insert("t2", ouo, Some("entry".into()), vec!["stop".into()]);
    b
}

/// The spot rule's groups: a ladder's exits are two alternatives, the stop or the targets
/// together; a bracket's exits are two alternatives of one leg each; an entry with children and an
/// unknown leg have no group; and the verdict claims the largest set once.
#[test]
fn linked_exits_sets_a_group_into_alternatives_and_the_spot_rule_claims_the_largest() {
    let s = |v: &[&str]| v.iter().map(|&c| OrderClientId::from(c)).collect::<Vec<_>>();
    let l = ladder().linked_exits(&id("t2")).expect("a ladder's target has a group");
    assert_eq!((l.sets, l.own), (vec![s(&["stop"]), s(&["t1", "t2"])], 1));
    let l = bracket().linked_exits(&id("stop")).expect("a bracket's stop has a group");
    assert_eq!((l.sets, l.own), (vec![s(&["stop"]), s(&["tp"])], 0));
    assert_eq!(ladder().linked_exits(&id("entry")), None, "an entry alone is no group");
    assert_eq!(ladder().linked_exits(&id("nope")), None);
    let refusal = vike_risk::cash_oversell_refusal;
    // the long of 3: the stop of 3 rests, t1 of 1 rests, t2 of 2 is placed: max(3, 1 + 2) = 3
    assert_eq!(refusal(3.0, 0.0, Some((&[3.0, 1.0][..], 1)), 2.0, None), None, "one claim of 3");
    assert_eq!(
        refusal(3.0, 0.0, None, 6.0, None).map(|why| why.to_string()).as_deref(),
        Some(
            "a spot account cannot sell more than it holds: it has 3, this sells 6; nothing was sent"
        )
    );
    assert!(refusal(-1.0, 0.0, None, 0.5, None).is_some(), "a short holds nothing to sell");
    assert_eq!(refusal(3.0, 1.0, None, 2.0, None), None, "within what the sell out leaves");
}

#[test]
fn entry_fill_arms_children_and_cancels_no_sibling() {
    let mut b = bracket();
    assert!(b.is_held(&id("stop")) && b.is_held(&id("tp")), "exits start held");
    let res = b.on_fill(&id("entry"), 2.0);
    // stop and tp are the entry's own children — armed, never canceled
    assert_eq!(res, ContingencyResolution::default(), "children are not OCO siblings");
    assert!(!b.is_held(&id("stop")) && !b.is_held(&id("tp")), "exits armed by the parent fill");
}

/// OUO: a target's fill reduces the stop by what it filled and cancels nothing; the stop's fill
/// reduces every target; the entry's fill arms all three and resolves no sibling.
#[test]
fn an_ouo_fill_reduces_its_siblings_by_the_filled_quantity() {
    let mut b = ladder();
    assert_eq!(b.on_fill(&id("entry"), 3.0), ContingencyResolution::default());
    assert!(["stop", "t1", "t2"].iter().all(|c| !b.is_held(&id(c))), "every exit armed");
    let res = b.on_fill(&id("t1"), 1.0);
    assert_eq!(res, ContingencyResolution { cancel: vec![], reduce: vec![("stop".into(), 1.0)] });
    let res = b.on_fill(&id("stop"), 2.0);
    assert_eq!(res.reduce, vec![(id("t1"), 2.0), (id("t2"), 2.0)]);
    assert!(res.cancel.is_empty());
    assert_eq!(reduced_quantity(3.0, 1.0), Some(2.0));
    assert_eq!(reduced_quantity(1.0, 2.0), None, "reduced past nothing: cancelled");
    assert_eq!(reduced_quantity(0.3, 0.1 + 0.2), None, "a float residue is nothing");
}

fn legs(rows: &[(&str, f64, f64)]) -> Vec<(OrderClientId, f64, f64)> {
    rows.iter().map(|&(c, px, q)| (id(c), px, q)).collect()
}

fn id(text: &str) -> OrderClientId {
    OrderClientId::from(text)
}

/// Ruling 2: a long ladder's stop filling 1.5 at 90 takes 1.5 off its targets IN TOTAL, the
/// farthest (120) first, and a short ladder's farthest target is its lowest; never every target
/// by 1.5. A target's fill takes its quantity off its one sibling, the stop.
#[test]
fn an_ouo_spend_takes_the_total_from_the_farthest_leg_first() {
    let long = legs(&[("t1", 110.0, 1.0), ("t3", 130.0, 1.0), ("t2", 120.0, 1.0)]);
    assert_eq!(
        spend_ouo_reduce(1.5, 90.0, long),
        vec![(id("t3"), None), (id("t2"), Some(0.5))],
        "t1, the nearest, is not reached"
    );
    let short = legs(&[("t1", 90.0, 1.0), ("t2", 80.0, 1.0)]);
    assert_eq!(spend_ouo_reduce(0.25, 110.0, short), vec![(id("t2"), Some(0.75))]);
    let stop = legs(&[("stop", 90.0, 3.0)]);
    assert_eq!(spend_ouo_reduce(1.0, 110.0, stop), vec![(id("stop"), Some(2.0))]);
}

/// A `by` past every leg cancels every leg, farthest first; a `by` of nothing (zero, negative,
/// NaN) changes nothing; equal distances spend in the order the legs came in, never by id (`a9` before `a10`).
#[test]
fn an_ouo_spend_past_every_leg_cancels_all_and_nothing_spends_nothing() {
    let rows = legs(&[("t1", 110.0, 1.0), ("t2", 120.0, 2.0)]);
    assert_eq!(spend_ouo_reduce(5.0, 90.0, rows.clone()), vec![(id("t2"), None), (id("t1"), None)]);
    assert_eq!(
        spend_ouo_reduce(f64::INFINITY, 90.0, rows.clone()).len(),
        2,
        "an unbounded fill reaches every leg"
    );
    for by in [0.0, -1.0, f64::NAN, 1e-13] {
        assert!(spend_ouo_reduce(by, 90.0, rows.clone()).is_empty(), "{by} spends nothing");
    }
    let tie = legs(&[("b", 110.0, 1.0), ("a", 70.0, 1.0)]);
    assert_eq!(spend_ouo_reduce(1.0, 90.0, tie), vec![(id("b"), None)]);
    let tie = legs(&[("a", 70.0, 1.0), ("b", 110.0, 1.0)]);
    assert_eq!(spend_ouo_reduce(1.0, 90.0, tie), vec![(id("a"), None)]);
    let tie = legs(&[("a9", 110.0, 1.5), ("a10", 110.0, 1.5)]);
    assert_eq!(spend_ouo_reduce(1.0, 95.0, tie), vec![(id("a9"), Some(0.5))], "not text order");
    // the core's numbers have no order at all (`OrderCoreId` derives no `Ord`)
    let (seven, three) = (OrderCoreId::new(7, 1), OrderCoreId::new(3, 1));
    let spent = spend_ouo_reduce(1.0, 95.0, vec![(seven, 110.0, 1.0), (three, 110.0, 1.0)]);
    assert_eq!(spent, vec![(seven, None)], "nor by number");
    assert!(spend_ouo_reduce::<OrderClientId>(1.0, 90.0, vec![]).is_empty(), "no leg, no spend");
}

/// The CHOICE: a fill that shares spends its total over the legs, farthest first; any other takes the
/// fill off EACH leg, every leg spent alone by the same step, in the legs' order. A `by` at or under `1e-12`
/// (NaN and a negative included) touches no leg either way, where `reduced_quantity` alone would cancel on NaN
/// and grow a leg on a negative fill.
#[test]
fn an_ouo_fill_shares_its_spend_or_spends_each_leg_alone() {
    let rows = legs(&[("t1", 110.0, 1.0), ("t2", 120.0, 2.0), ("dust", 130.0, 1e-13)]);
    assert_eq!(
        ouo_sibling_sizes(true, 1.5, 90.0, rows.clone()),
        spend_ouo_reduce(1.5, 90.0, rows.clone())
    );
    let each = ouo_sibling_sizes(false, 0.5, 90.0, rows.clone());
    assert_eq!(each, vec![(id("t1"), Some(0.5)), (id("t2"), Some(1.5)), (id("dust"), None)]);
    let alone: Vec<_> =
        rows.iter().cloned().flat_map(|l| spend_ouo_reduce(0.5, 90.0, vec![l])).collect();
    assert_eq!(each, alone, "each leg as a spend over it alone");
    for by in [0.0, -1.0, f64::NAN, 1e-13] {
        for shares in [true, false] {
            assert!(ouo_sibling_sizes(shares, by, 90.0, rows.clone()).is_empty(), "{by}");
        }
        assert_eq!(
            ouo_leg_left_alone(by, 1.0),
            Some(1.0),
            "{by} reaches no leg: it keeps its size"
        );
    }
    assert_eq!(ouo_leg_left_alone(2.0, 1.0), None, "spent past its size: cancelled");
    assert_eq!(ouo_leg_left_alone(0.25, 1.0), Some(0.75));
}

/// A ladder's stop SHARES its fill over its targets (each links the stop alone); a target's fill
/// has one sibling; an OUO group whose legs all link one another reduces each by the fill.
#[test]
fn only_a_ladders_stop_shares_its_fill_over_its_siblings() {
    let mut b = ladder();
    assert!(b.ouo_shares_its_fill(&id("stop")));
    assert!(!b.ouo_shares_its_fill(&id("t1")), "one sibling: alike either way");
    b.remove(&id("t1"));
    assert!(!b.ouo_shares_its_fill(&id("stop")), "t1 filled and left: one target is left");
    let ouo = Some(ContingencyType::Ouo);
    let mut g = ContingencyBook::new();
    g.insert("a", ouo, None, vec!["b".into(), "c".into()]);
    g.insert("b", ouo, None, vec!["a".into(), "c".into()]);
    g.insert("c", ouo, None, vec!["a".into(), "b".into()]);
    assert!(!g.ouo_shares_its_fill(&id("a")), "every leg covers the same size");
    assert_eq!(g.kind_of(&id("a")), ouo);
    assert_eq!(b.kind_of(&id("entry")), Some(ContingencyType::Oto));
    assert_eq!(b.kind_of(&id("nope")), None);
}

/// The snapshot writes a type only where the shape does not give it, and a restore reads every
/// leg back to the same type: a bracket's Snapshot keeps its bytes, an OUO ladder its law.
#[test]
fn the_snapshot_states_a_type_only_where_the_shape_does_not_give_it() {
    assert!(bracket().snapshot().iter().all(|l| l.kind.is_none()), "a bracket states none");
    let mut oco = ContingencyBook::new();
    oco.insert("a", Some(ContingencyType::Oco), None, vec!["b".into()]);
    assert_eq!(oco.snapshot()[0].kind, Some(ContingencyType::Oco), "an entry's OCO is stated");
    let snap = ladder().snapshot();
    assert_eq!(snap[0].kind, None, "the ladder's entry is OTO by its shape");
    assert!(snap[1..].iter().all(|l| l.kind == Some(ContingencyType::Ouo)));
    let mut restored = ContingencyBook::new();
    for l in snap.clone() {
        restored.insert_active(l.order_client_id, l.kind, l.parent, l.linked, l.active);
    }
    assert_eq!(restored.snapshot(), snap);
    restored.on_fill(&id("entry"), 3.0);
    assert_eq!(restored.on_fill(&id("t2"), 1.0).reduce, vec![(id("stop"), 1.0)]);
}

#[test]
fn exit_fill_cancels_the_oco_sibling() {
    let mut b = bracket();
    b.on_fill(&id("entry"), 2.0);
    let cancels = b.on_fill(&id("stop"), 2.0).cancel;
    assert_eq!(cancels, vec!["tp".to_string()], "the stop's fill cancels the take-profit");
    // the caller then removes both the filled leg and the canceled sibling
    b.remove(&id("stop"));
    b.remove(&id("tp"));
    assert!(!b.is_empty(), "entry link may remain until its order terminates");
}

/// `is_sibling` is `siblings_of(a).contains(b)` for every pair of a bracket's and a ladder's legs and an unknown id.
#[test]
fn is_sibling_agrees_with_the_sibling_list_for_every_pair() {
    for book in [bracket(), ladder()] {
        let ids = ["entry", "stop", "tp", "t1", "t2", "nope"].map(id);
        for a in &ids {
            for b in &ids {
                assert_eq!(
                    book.0.is_sibling(a, b),
                    book.siblings_of(a).contains(b),
                    "{a:?} -> {b:?}"
                );
            }
        }
    }
}

#[test]
fn siblings_of_reads_linkage_without_arming() {
    let mut b = bracket();
    b.on_fill(&id("entry"), 2.0); // arm sl + tp so both are active/resting exits
    // a dying stop's OCO sibling is the take-profit (and vice-versa) — read-only, arms nothing
    assert_eq!(b.siblings_of(&id("stop")), vec!["tp".to_string()]);
    assert_eq!(b.siblings_of(&id("tp")), vec!["stop".to_string()]);
    let held = |c: &str| b.is_held(&id(c));
    assert!(!held("stop") && !held("tp"), "siblings_of did not re-hold anything");
    // the entry's linked ids are its own CHILDREN, never siblings
    assert!(b.siblings_of(&id("entry")).is_empty(), "children are not OCO siblings");
    // unknown id => empty
    assert!(b.siblings_of(&id("nope")).is_empty());
}

#[test]
fn plain_fill_is_a_noop() {
    let mut b = bracket();
    assert_eq!(b.on_fill(&id("unrelated"), 1.0), ContingencyResolution::default());
    assert!(b.is_held(&id("stop")), "unrelated fill arms nothing");
}

#[test]
fn children_walk_supports_the_cascade() {
    let mut b = ContingencyBook::new();
    b.insert("a", None, None, vec![]);
    b.insert("b", None, Some("a".into()), vec![]);
    b.insert("c", None, Some("b".into()), vec![]);
    assert_eq!(b.children_of(&id("a")), vec!["b".to_string()]);
    assert_eq!(b.children_of(&id("b")), vec!["c".to_string()]);
    b.remove(&id("b"));
    assert!(b.children_of(&id("a")).is_empty());
}

fn key(n: u64) -> OrderIdKey {
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
    OrderIdKey::from_numbers(FOREIGN_SESSION, n, OrderIdSuffix::NONE).expect("a key")
}

/// A straddle's two legs are entries; a reduce-only leg, a bracket's exit (it has a parent) and a plain order
/// (in no list) are not.
#[test]
fn a_list_leg_with_no_parent_that_is_not_reduce_only_is_an_entry() {
    let (a, b, stop, plain) = (key(1), key(2), key(3), key(4));
    let mut book = ContingencyKeyBook::default();
    book.insert(a, Some(ContingencyType::Oco), None, vec![b]);
    book.insert(b, Some(ContingencyType::Oco), None, vec![a]);
    book.insert(stop, None, Some(a), vec![]);
    assert!(book.is_list_entry(a, false) && book.is_list_entry(b, false));
    assert!(!book.is_list_entry(a, true), "a reduce-only leg is no entry");
    assert!(!book.is_list_entry(stop, false), "an exit has a parent");
    assert!(!book.is_list_entry(plain, false), "a plain order is in no list");
}

/// Inside one pass: a leg no sibling filled before fills whole; an OCO sibling of an earlier fill ends; an OUO leg
/// fills what every earlier sibling's fill left, or ends with nothing left; any leg after a fill that shares its
/// quantity (a ladder's target after its stop) ends.
#[test]
fn in_pass_resolves_a_leg_by_the_fills_of_its_earlier_siblings() {
    use ContingencyInPass::{EndsOco, EndsOuo, Reduced, Whole};
    let (a, b, c, other) = (key(1), key(2), key(3), key(9));
    let mut oco = ContingencyKeyBook::default();
    oco.insert(a, Some(ContingencyType::Oco), None, vec![b]);
    oco.insert(b, Some(ContingencyType::Oco), None, vec![a]);
    assert_eq!(oco.in_pass(b, 2.0, &[]), Whole, "nothing filled before it");
    assert_eq!(oco.in_pass(b, 2.0, &[(other, 1.0, false)]), Whole, "only a sibling counts");
    assert_eq!(oco.in_pass(b, 2.0, &[(a, 0.5, false)]), EndsOco);
    let ouo = Some(ContingencyType::Ouo);
    let mut group = ContingencyKeyBook::default();
    group.insert(a, ouo, None, vec![b, c]);
    group.insert(b, ouo, None, vec![a, c]);
    group.insert(c, ouo, None, vec![a, b]);
    assert_eq!(group.in_pass(c, 2.0, &[(a, 0.5, false)]), Reduced(1.5));
    let both = [(a, 0.5, false), (other, 9.0, false), (b, 0.25, false)];
    assert_eq!(group.in_pass(c, 2.0, &both), Reduced(1.25), "every earlier sibling's fill");
    assert_eq!(group.in_pass(c, 2.0, &[(a, 2.0, false)]), EndsOuo, "nothing left");
    // a fill the spend does not reach (dust at or under 1e-12, NaN, a negative) takes nothing off the leg, as the
    // core's `resize_ouo_siblings` (`ouo_sibling_sizes`) touches no sibling of it: the leg fills whole
    for by in [1e-13, f64::NAN, -1.0] {
        assert_eq!(group.in_pass(c, 2.0, &[(a, by, false)]), Whole, "{by} reaches no leg");
    }
    assert_eq!(group.in_pass(c, 2.0, &[(a, 0.5, true)]), EndsOco, "after a shared fill");
}

#[test]
fn kind_linked_law_matches_closing_side_limits_only() {
    // long stopped out => closing side -1: sell limits cancel, everything else stays
    assert!(is_protective_exit_sibling(OrderKind::Limit, -1, -1));
    assert!(is_protective_exit_sibling(OrderKind::LimitClose, -1, -1));
    assert!(is_protective_exit_sibling(OrderKind::TakeProfit, -1, -1), "an if-touched exit");
    let trailing_take_profit = OrderKind::TrailingTakeProfit;
    assert!(is_protective_exit_sibling(trailing_take_profit, -1, -1), "a trailing if-touched exit");
    assert!(
        !is_protective_exit_sibling(trailing_take_profit, 1, -1),
        "a trailing if-touched entry"
    );
    assert!(!is_protective_exit_sibling(OrderKind::Limit, 1, -1), "re-entry buy limit stays");
    assert!(!is_protective_exit_sibling(OrderKind::TakeProfit, 1, -1), "an if-touched entry");
    assert!(!is_protective_exit_sibling(OrderKind::Stop, -1, -1), "a second stop stays");
    assert!(!is_protective_exit_sibling(OrderKind::StopLimit, -1, -1), "so does a stop-limit");
    assert!(!is_protective_exit_sibling(OrderKind::Trailing, -1, -1));
    assert!(!is_protective_exit_sibling(OrderKind::Market, -1, -1));
    // short stopped out => closing side +1
    assert!(is_protective_exit_sibling(OrderKind::Limit, 1, 1));
    assert!(!is_protective_exit_sibling(OrderKind::Limit, -1, 1));
}
