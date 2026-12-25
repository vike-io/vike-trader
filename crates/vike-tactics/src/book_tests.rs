use vike_marketdata::{Bar, Symbol};
use vike_model::{
    OrderBroker, OrderListLeg, OrderPlacement, OrderStrategyId, OrderStrategyIds, SymbolId,
    SymbolIds,
};

use super::{Books, TacticsBook};

/// A broker that answers only its universe, by text; every verb mints an id and moves nothing.
struct Universe {
    names: Vec<String>,
    ids: OrderStrategyIds,
}

impl OrderBroker for Universe {
    fn place(
        &mut self,
        _: SymbolId,
        _: &str,
        _: i32,
        _: f64,
        _: OrderPlacement,
        _: bool,
    ) -> OrderStrategyId {
        self.ids.mint()
    }
    fn place_group(
        &mut self,
        _: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        legs.iter().map(|_| self.ids.mint()).collect()
    }
    fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
    fn cancel(&mut self, _: OrderStrategyId) {}
    fn deny(&mut self, _: SymbolId, _: &str, _: f64, _: vike_errors::ErrorCode) -> OrderStrategyId {
        self.ids.mint()
    }
    fn average_price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.names.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.names.get(id.index()).map_or("", String::as_str)
    }
    fn position(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn equity(&self) -> f64 {
        0.0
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

#[test]
fn a_symbol_finds_its_book_by_its_id_and_a_new_one_gets_its_own() {
    let mut books = Books::new("BTCUSDT");
    assert_eq!(books.add(SymbolId::OWN), 0, "the run's own symbol is its own book");
    let eth = SymbolId::from_index(1);
    assert_eq!((books.add(eth), books.add(eth), books.all.len()), (1, 1, 2));
}

/// Before ids, `""` own plus a declared own name gave two books for one symbol (own-book fills went to the
/// declared book by text); now book 0 takes the symbol and the declared slot stays, unused.
#[test]
fn a_run_whose_own_text_is_empty_and_declares_its_own_symbol_keeps_one_book_for_it() {
    let mut books = Books::new("");
    books.declare("BTCUSDT");
    books.declare("ETHUSDT");
    let names = vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()];
    let broker = Universe { names, ids: OrderStrategyIds::default() };
    books.resolve(&broker);
    assert_eq!(
        books.all.len(),
        3,
        "the declared slot is kept: the order of the books is unchanged"
    );
    assert_eq!(books.all[1].symbol, SymbolId::OWN, "the declared own name resolves to the own id");
    assert_eq!(books.all[2].symbol, SymbolId::from_index(1));
    assert_eq!(books.add(SymbolId::OWN), 0, "book 0 takes the own symbol");
    assert_eq!(books.of_fill(&broker, Symbol::new("BTCUSDT")), Some(0), "not the declared book 1");
    assert_eq!(books.of_fill(&broker, Symbol::new("ETHUSDT")), Some(2));
}

#[test]
fn a_book_stays_the_size_it_was_on_64_bit() {
    // the run's names ride in a box on the own book: a larger book moves the heap (the bench's idle folio rows)
    #[cfg(target_pointer_width = "64")]
    assert_eq!(std::mem::size_of::<TacticsBook>(), 248);
}
