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

/// A walk of `len` bars; every third opens in the millisecond of the one before it, as a trade-count series' burst does.
fn walk(len: usize) -> Vec<Bar> {
    let mut close = 100.0;
    let mut open_at = 0i64;
    (0..len)
        .map(|i| {
            let step = ((i * 7919) % 13) as f64 - 6.0;
            let open = close;
            close += step * 0.25;
            if i % 3 != 2 {
                open_at += 60_000;
            }
            Bar {
                timestamp: open_at,
                open,
                high: open.max(close) + 0.5,
                low: open.min(close) - 0.5,
                close,
                volume: 1.0,
                symbol: None,
            }
        })
        .collect()
}

/// The ATR a fresh indicator gives over `bars`.
fn fresh_atr(length: u32, bars: &[Bar]) -> f64 {
    let mut atr = vike_indicators::indicators::Atr::new(f64::from(length)).unwrap();
    let mut value = f64::NAN;
    for bar in bars {
        value = atr.next(bar);
    }
    value
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

#[test]
fn the_size_atr_takes_every_bar_by_its_place_one_millisecond_bursts_too() {
    let bars = walk(60);
    for gap in [1, 2, 5] {
        let mut atr = super::TacticsBookAtr::new(SymbolId::OWN, 5);
        for end in (gap..=bars.len()).step_by(gap) {
            let got = atr.feed(&bars[..end]);
            assert!(same(got, fresh_atr(5, &bars[..end])), "gap {gap}, {end} bars: {got}");
        }
    }
}

#[test]
fn a_re_closed_last_bar_is_taken_again_from_the_atr_before_it() {
    let mut bars = walk(30);
    let mut atr = super::TacticsBookAtr::new(SymbolId::OWN, 5);
    atr.feed(&bars);
    let last = bars.last_mut().unwrap();
    (last.high, last.close) = (last.high + 3.0, last.close + 2.0);
    assert!(same(atr.feed(&bars), fresh_atr(5, &bars)), "the re-close alone");
    // re-closed again, then two more bars before the next ask
    bars.last_mut().unwrap().low -= 1.0;
    bars.extend(walk(32)[30..].iter().cloned().map(|mut bar| {
        bar.timestamp += 10_000_000;
        bar
    }));
    assert!(same(atr.feed(&bars), fresh_atr(5, &bars)), "the re-close and the bars after it");
}

#[test]
fn a_replaced_history_is_taken_again_from_its_first_bar() {
    let bars = walk(40);
    let mut atr = super::TacticsBookAtr::new(SymbolId::OWN, 5);
    atr.feed(&bars);
    // shorter
    assert!(same(atr.feed(&bars[..25]), fresh_atr(5, &bars[..25])), "a shorter history");
    // the same length, other open times (a backfill)
    let moved: Vec<Bar> = walk(25)
        .into_iter()
        .map(|mut bar| {
            bar.timestamp += 1;
            bar
        })
        .collect();
    assert!(same(atr.feed(&moved), fresh_atr(5, &moved)), "a reseeded history");
    // empty, then growing again
    assert!(atr.feed(&[]).is_nan(), "no bars, no ATR");
    assert!(same(atr.feed(&bars[..10]), fresh_atr(5, &bars[..10])), "after an empty history");
}
