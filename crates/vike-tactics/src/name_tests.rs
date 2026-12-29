use std::cell::Cell;

use vike_marketdata::Bar;
use vike_model::OrderSide::{Long, Short};
use vike_model::{OrderBroker, OrderListLeg, OrderPlacement, OrderStrategyId};

use super::{Name, Part};
use crate::book::{Books, NAMES_LOOKED_AT, NameRegistry};
use crate::refusals::RefusalTacticsName;
use vike_model::SymbolId;

crate::names!(Guard, Target);

#[test]
fn a_side_is_a_name_and_its_numbers_are_others() {
    let (long, short) = (Name::from(Long), Name::from(Short));
    assert_ne!(long, short);
    assert_eq!((long.side(), short.side()), (Some(Long), Some(Short)));
    assert_eq!((long.to_string(), Long.part(2).to_string()), ("Long".into(), "Long 2".into()));
    assert_ne!(Long.part(2), long, "a number is another name");
    assert_ne!(Long.part(2), Long.part(3));
    assert_ne!(Long.part(2), Short.part(2));
    assert_eq!(Long.part(2).side(), Some(Long), "a number keeps its side");
    assert_eq!(Long.part(2).part(3), Long.part(3), "numbered again, from its base");
    assert_eq!(Long.part(2).part(3).to_string(), "Long 3");
}

#[test]
fn a_declared_name_is_its_identifier_with_no_side() {
    assert_eq!((Guard.to_string(), Guard.side()), ("Guard".into(), None));
    assert_ne!(Guard, Target);
    assert_eq!(format!("{:?}", Guard.part(4)), "\"Guard 4\"");
    // the id is the label's FNV-1a 64, what `vike_utility::fnv` gives the same bytes
    assert_eq!(Guard.id(), vike_utility::fnv::fnv1a64(b"Guard"));
    assert_eq!(Name::from(Long).id(), vike_utility::fnv::fnv1a64(b"Long"));
}

/// Two texts under one id are refused at the run's first sight of the second, in words naming both, never
/// merged: a collision is made by hand here, as FNV-1a 64 gives none among the few names a rule has.
#[test]
fn a_second_label_of_a_known_id_is_refused() {
    let alpha = Name::declared("Alpha");
    let clash = Name { id: alpha.id, base: "Beta", part: None, side: None };
    let mut books = Books::new("X");
    assert_eq!(books.register(alpha), Ok(()));
    assert_eq!(books.register(alpha), Ok(()));
    let why = books.register(clash).expect_err("a second label of one id");
    let want = RefusalTacticsName::SharedId { known: "Alpha".into(), name: "Beta".into() };
    assert_eq!(why, want);
}

/// The same check passes one text at a second address (a strategy file's own copy of a label), then takes the
/// pointer test for it, and refuses a number that is another label under the same id.
#[test]
fn one_text_at_two_addresses_is_one_name_and_another_number_is_refused() {
    let elsewhere: &'static str = Box::leak(String::from("Guard").into_boxed_str());
    let mut books = Books::new("X");
    assert_eq!(books.register(Guard), Ok(()));
    assert_eq!(books.register(Name::declared(elsewhere)), Ok(()), "one text, another address");
    assert_eq!(books.register(Name::declared(elsewhere)), Ok(()));
    let numbered = Name { id: Guard.id, part: Some(7), ..Guard };
    assert!(books.register(numbered).is_err(), "a number is another label");
}

/// Filing a name looks at its own id's names alone, however many the run has filed: a rule minting a name a signal
/// (`Long.part(n)`, as the shipped simple_rsi and macd files do) made every verb's look grow with the run, and the
/// run's cost with the square of its length.
#[test]
fn a_name_is_filed_by_its_id_whatever_the_run_has_filed() {
    // what 64 more calls look at, half a known name again and half a new one, after the run filed `filed` names
    let looked_at = |filed: u32| {
        let mut books = Books::new("X");
        (0..filed).for_each(|n| assert_eq!(books.register(Long.part(n)), Ok(())));
        let before = NAMES_LOOKED_AT.with(Cell::get);
        for n in 0..32 {
            assert_eq!(books.register(Long.part(n)), Ok(()));
            assert_eq!(books.register(Short.part(filed + n)), Ok(()));
        }
        NAMES_LOOKED_AT.with(Cell::get) - before
    };
    assert_eq!(looked_at(10_000), looked_at(32), "a call's look grew with the names filed");
}

/// Past its list (`NameRegistry::LISTED_MAX`), its names filed by id, a run answers as it did while they were few: a
/// listed name passes, its second address too, and a second label of a listed id is refused in the same words.
#[test]
fn a_run_past_its_list_answers_as_it_did() {
    let elsewhere: &'static str = Box::leak(String::from("Guard").into_boxed_str());
    let alpha = Name::declared("Alpha");
    let clash = Name { id: alpha.id, base: "Beta", part: None, side: None };
    let mut books = Books::new("X");
    for name in [alpha, Guard, Name::declared(elsewhere)] {
        assert_eq!(books.register(name), Ok(()));
    }
    for n in 0..NameRegistry::LISTED_MAX as u32 {
        assert_eq!(books.register(Long.part(n)), Ok(()));
    }
    for name in [alpha, Guard, Name::declared(elsewhere), Long.part(0)] {
        assert_eq!(books.register(name), Ok(()), "{name} is known as it was");
    }
    let want = RefusalTacticsName::SharedId { known: "Alpha".into(), name: "Beta".into() };
    assert_eq!(books.register(clash), Err(want));
    assert!(books.register(Name { id: Guard.id, part: Some(7), ..Guard }).is_err());
}

/// A broker that records the labels it is asked to place and the orders it is asked to deny.
#[derive(Default)]
struct Seen {
    placed: Vec<String>,
    denied: Vec<(String, vike_errors::ErrorCode)>,
    ids: u64,
}

impl Seen {
    fn next(&mut self) -> OrderStrategyId {
        self.ids += 1;
        OrderStrategyId::new(self.ids).expect("a minted id")
    }
}

impl OrderBroker for Seen {
    fn place(
        &mut self,
        _: SymbolId,
        label: &str,
        _: i32,
        _: f64,
        _: OrderPlacement,
        _: bool,
    ) -> OrderStrategyId {
        self.placed.push(label.to_string());
        self.next()
    }
    fn place_group(
        &mut self,
        _: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        legs.into_iter()
            .map(|(label, _)| {
                self.place(SymbolId::OWN, &label, 0, 0.0, OrderPlacement::Market, false)
            })
            .collect()
    }
    fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
    fn cancel(&mut self, _: OrderStrategyId) {}
    fn deny(
        &mut self,
        _: SymbolId,
        label: &str,
        _: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        self.denied.push((label.to_string(), error));
        self.next()
    }
    fn average_price(&self, _: SymbolId) -> f64 {
        f64::NAN
    }
    fn position(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn price(&self, _: SymbolId) -> f64 {
        100.0
    }
    fn equity(&self) -> f64 {
        1_000.0
    }
    fn bars(&self, _: SymbolId) -> &[Bar] {
        &[]
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        0
    }
}

/// A rule whose second entry is named by `clash`.
struct Clasher(Name);

impl crate::Rule for Clasher {
    fn defaults(&self) -> crate::RuleDefaults {
        crate::RuleDefaults::PLAIN
    }
    fn on_bar(&mut self, strategy: &mut crate::Tactics<'_>, _: &Bar) {
        strategy.entry(Long);
        strategy.entry(self.0);
    }
}

/// End to end: an entry under a name whose id the run knows under another label sends nothing and is
/// refused by name (`OrderBroker::deny`), as terms no kind states are; the first name keeps its order.
#[test]
fn an_entry_under_a_clashing_name_is_denied_and_sends_nothing() {
    let clash = Name { base: "Clash", ..Name::from(Long) };
    let mut run = crate::RuleRun::new(Clasher(clash), vike_marketdata::Symbol::new("X"))
        .trade_size(vike_model::order_units(1.0));
    let mut seen = Seen::default();
    let bar = Bar {
        timestamp: 60_000,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        volume: 1.0,
        symbol: None,
    };
    vike_model::Strategy::on_bar(&mut run, &mut seen, &bar);
    assert_eq!(seen.placed, ["Long"], "the first name's order goes, the clashing one does not");
    let [(label, why)] = seen.denied.as_slice() else { panic!("one refusal: {:?}", seen.denied) };
    assert_eq!(label, "Clash");
    let want = RefusalTacticsName::SharedId { known: "Long".into(), name: "Clash".into() };
    assert_eq!(*why, want.error_code());
}

/// A saved name read back is the name: the same id (`==`) and the same label, side and number.
#[test]
fn a_saved_name_reads_back_as_itself() {
    for name in [Long.part(2), Guard, Name::from(Short)] {
        let back = Name::restored(&name.saved());
        assert_eq!(back, name);
        assert_eq!(
            (back.to_string(), back.side(), back.part),
            (name.to_string(), name.side(), name.part)
        );
    }
    let (one, two) = (Name::restored(&Guard.saved()), Name::restored(&Guard.saved()));
    assert!(std::ptr::eq(one.base, two.base), "one label's text is leaked once");
}

#[test]
fn one_label_is_one_name_at_any_address() {
    let elsewhere: &'static str = Box::leak(String::from("Guard").into_boxed_str());
    let copy = Name::declared(elsewhere);
    assert_eq!(copy, Guard);
    assert!(copy.same_label(Guard) && !copy.same_address(Guard));
    assert!(!Guard.part(1).same_label(Guard), "a number is another label");
}
