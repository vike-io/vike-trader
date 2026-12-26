//! What a live mount's broker reads per symbol: its universe by id, a declared mount's legs, the empty symbol.

use super::*;

/// A live mount's universe is its own symbol, then its legs: `""` and the own name are id 0, a leg its place, a
/// row's handle its id; a symbol the mount does not trade gets its own id outside the universe, the same at every
/// ask, which a row's handle never finds and whose key and words are its exact text.
#[test]
fn a_live_mount_answers_its_universe_by_id() {
    use vike_marketdata::Symbol;
    use vike_model::SymbolId;
    let mut b = declared_context();
    let b = LiveBroker::new(&mut b);
    let names: Vec<&str> = b.symbols().map(|id| b.symbol_name(id)).collect();
    assert_eq!(names, ["BTCUSDT", "ETHUSDT"]);
    assert_eq!((b.symbol(""), b.symbol("BTCUSDT")), (Some(SymbolId::OWN), Some(SymbolId::OWN)));
    let eth = b.symbol("ETHUSDT").expect("a declared leg has an id");
    assert_eq!((eth.index(), b.symbol_name(eth)), (1, "ETHUSDT"));
    let sol = b.symbol("SOLUSDT").expect("not traded: an id outside the universe");
    assert!(sol.index() >= b.symbols().count() && sol != SymbolId::UNTRADED);
    assert_eq!(b.symbol("SOLUSDT"), Some(sol), "the same id at every ask");
    assert_eq!((b.symbol_name(sol), b.outside_words(sol)), ("", "SOLUSDT".to_string()));
    assert_eq!(b.key_of(sol), Some(Symbol::new("SOLUSDT")));
    assert_eq!(b.outside_words(SymbolId::UNTRADED), "an untraded symbol");
    assert_eq!(b.symbol_id(Symbol::new("ETHUSDT")), Some(eth));
    assert_eq!(b.symbol_id(Symbol::new("SOLUSDT")), None);
}

/// A forecast is journaled under the name its id stands for: the own id under the mount's OWN name whichever series
/// dispatched (the rule an order on it follows; before ids a `""` forecast took the dispatching series', a leg's on
/// a leg's dispatch), a leg's under its name. One outside the universe (decision 0318) is REFUSED: nothing is
/// buffered, and one warn, once per name, names its exact text (the sentinel's as "an untraded symbol").
#[test]
fn a_forecast_names_the_mount_own_symbol_on_a_legs_dispatch_too() {
    use vike_model::{Forecast, SymbolId};
    let mut b = declared_context();
    let ((), logs) = vike_log::capture::captured(|| {
        let mut broker = LiveBroker::new(&mut b);
        let (eth, sol) =
            (broker.symbol("ETHUSDT").expect("a leg"), broker.symbol("SOLUSDT").expect("outside"));
        for (id, value) in
            [(SymbolId::OWN, 1.0), (eth, 2.0), (sol, 3.0), (sol, 4.0), (SymbolId::UNTRADED, 5.0)]
        {
            let forecast = Forecast::new(value, 60_000, None).unwrap();
            OrderBroker::publish_forecast(&mut broker, id, forecast);
        }
    });
    let named: Vec<(Option<&str>, f64)> =
        b.forecasts.iter().map(|(n, f)| (n.as_deref(), f.value())).collect();
    assert_eq!(
        named,
        [(Some("BTCUSDT"), 1.0), (Some("ETHUSDT"), 2.0)],
        "the outside ones are refused"
    );
    let refused: Vec<&str> = logs
        .iter()
        .filter(|e| {
            e.level == tracing::Level::WARN && e.message.contains("declare it to forecast it")
        })
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(
        refused,
        [
            "SOLUSDT is not in this strategy's symbols(); declare it to forecast it",
            "an untraded symbol is not in this strategy's symbols(); declare it to forecast it",
        ],
        "once per name, in words naming it"
    );
}

/// A DECLARED mount answers about the symbol NAMED — including `bars`, which discarded its
/// argument until this method got its table.
#[test]
fn a_declared_mount_answers_per_symbol() {
    let mut b = declared_context();
    let b = LiveBroker::new(&mut b);
    let (btc, eth) = (b.symbol("BTCUSDT").expect("its own"), b.symbol("ETHUSDT").expect("a leg"));
    assert_eq!(OrderBroker::position(&b, eth), -7.0);
    assert_eq!(OrderBroker::price(&b, eth), 50.0);
    assert_eq!(OrderBroker::bars(&b, eth).last().map(|x| x.close), Some(50.0));
    assert_eq!(OrderBroker::bars(&b, btc).last().map(|x| x.close), Some(100.0));
}

/// The seam's average read takes `OrderBroker::position`'s partition (decision 0277): the dispatching
/// series' average for the own id and for its own name's, NaN for another declared leg (the core carries no
/// average for it), `0.0` for an id past the universe; the own id on a single-symbol mount, and `0.0` past it
/// there too (an id names a symbol of the universe, so no name reads the mount's own by licence).
#[test]
fn the_average_price_read_takes_the_positions_partition() {
    use vike_model::OrderBroker;
    let mut b = LiveBrokerState { average_price: 101.5, ..declared_context() };
    let b = LiveBroker::new(&mut b);
    let (btc, eth) = (b.symbol("BTCUSDT").expect("its own"), b.symbol("ETHUSDT").expect("a leg"));
    assert_eq!(OrderBroker::average_price(&b, SymbolId::OWN), 101.5);
    assert_eq!(OrderBroker::average_price(&b, btc), 101.5, "the dispatching series");
    assert!(OrderBroker::average_price(&b, eth).is_nan(), "a leg's average is not carried");
    let past = SymbolId::from_index(2);
    assert_eq!(OrderBroker::average_price(&b, past), 0.0, "not carried: nothing held");
    let mut single = LiveBrokerState { average_price: 101.5, ..ctx() };
    let single = LiveBroker::new(&mut single);
    assert_eq!(OrderBroker::average_price(&single, SymbolId::OWN), 101.5);
    assert_eq!(
        OrderBroker::average_price(&single, SymbolId::from_index(1)),
        0.0,
        "past its universe"
    );
}

/// The gate's grid reaches a strategy whole, for the mount's own symbol: the own id and its own name's id on
/// any mount; a declared LEG answers its own row from the leg table
/// (one broker plan, step 12: it answered `None`), none when the gate holds no row of its own for it, nor past the
/// universe; a gate with no grid at all answers `None`, not an all-empty grid.
#[test]
fn the_instrument_grid_is_the_gates_own_for_the_mounts_symbol() {
    let gridded = |b: LiveBrokerState| LiveBrokerState {
        tick_size: 0.01,
        lot_size: 0.001,
        min_qty: 0.002,
        min_notional: 5.0,
        ..b
    };
    let want = vike_model::Grid {
        tick_size: Some(0.01),
        lot_size: Some(0.001),
        min_notional: Some(5.0),
        min_qty: Some(0.002),
    };
    // each name through the mount's door (`OrderBroker::symbol`), an id past the universe as it is
    let grid = |s: &mut LiveBrokerState, symbol: Result<&str, SymbolId>| {
        let b = LiveBroker::new(s);
        let id = symbol.map_or_else(|id| id, |name| b.symbol(name).expect("a traded name"));
        OrderBroker::instrument_grid(&b, id)
    };
    assert_eq!(grid(&mut ctx(), Ok("")), None, "no grid at all");
    assert_eq!(grid(&mut gridded(ctx()), Ok("")), Some(want));
    assert_eq!(grid(&mut gridded(ctx()), Ok("BTCUSDT")), Some(want));
    let mut declared = gridded(declared_context());
    assert_eq!(grid(&mut declared, Ok("")), Some(want));
    assert_eq!(grid(&mut declared, Ok("BTCUSDT")), Some(want), "the own name");
    assert_eq!(grid(&mut declared, Ok("ETHUSDT")), None, "no leg table");
    let leg = vike_model::Grid {
        tick_size: Some(0.05),
        lot_size: Some(0.01),
        min_notional: None,
        min_qty: None,
    };
    let legs = Arc::from(vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), vike_model::ContractValue::default(), None, None),
        (
            vike_marketdata::Symbol::new("ETHUSDT"),
            vike_model::ContractValue::default(),
            Some(leg),
            None,
        ),
        (vike_marketdata::Symbol::new("SOLUSDT"), vike_model::ContractValue::default(), None, None),
    ]);
    let mut declared = LiveBrokerState { leg_values: Some(legs), ..declared };
    declared.set_universe_names(&["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
    assert_eq!(grid(&mut declared, Ok("ETHUSDT")), Some(leg), "the leg's own row");
    assert_eq!(grid(&mut declared, Ok("SOLUSDT")), None, "no row of its own");
    assert_eq!(grid(&mut declared, Err(SymbolId::from_index(3))), None, "past the universe");
    assert_eq!(grid(&mut declared, Ok("")), Some(want), "the own grid stays the gate's");
}

/// A declared mount answers a NAMED symbol's contract value from its leg table (the account's own
/// value for that leg), the own id on a single-symbol mount from the mount's own field, and
/// an id past the universe `None`.
#[test]
fn a_declared_mount_answers_each_legs_contract_value() {
    use crate::runtime::broker::state::LegFacts;
    use vike_model::ContractValue;
    let own = ContractValue::linear(2.0);
    let legs: Arc<[LegFacts]> = Arc::from(vec![
        (vike_marketdata::Symbol::new("BTCUSDT"), own, None, None),
        (vike_marketdata::Symbol::new("ETHUSDT"), ContractValue::inverse(100.0), None, None),
    ]);
    let mut b =
        LiveBrokerState { contract_value: own, leg_values: Some(legs), ..declared_context() };
    let b = LiveBroker::new(&mut b);
    let (btc, eth) = (b.symbol("BTCUSDT").expect("its own"), b.symbol("ETHUSDT").expect("a leg"));
    assert_eq!(OrderBroker::contract_value(&b, SymbolId::OWN), Some(own));
    assert_eq!(OrderBroker::contract_value(&b, btc), Some(own));
    assert_eq!(OrderBroker::contract_value(&b, eth), Some(ContractValue::inverse(100.0)));
    let past = SymbolId::from_index(2);
    assert_eq!(OrderBroker::contract_value(&b, past), None, "past the universe");
    let mut single = LiveBrokerState { contract_value: own, ..ctx() };
    let single = LiveBroker::new(&mut single);
    assert_eq!(
        OrderBroker::contract_value(&single, SymbolId::OWN),
        Some(own),
        "a single mount: its own"
    );
    assert_eq!(
        OrderBroker::contract_value(&single, SymbolId::from_index(1)),
        None,
        "past its universe"
    );
}

/// **THE DECISION.** A symbol a DECLARED mount does not carry (an id past its universe) reads EMPTY — never the
/// dispatching series' numbers, which is the defect, and never the account's, which this broker
/// cannot see. `0.0` / `0.0` / `&[]` is the literal truth about a mount whose order path REFUSES
/// that same symbol. `OrderBroker::position`'s doc argues it against the alternatives.
#[test]
fn an_uncarried_symbol_reads_empty_on_a_declared_mount() {
    let mut b = declared_context();
    let b = LiveBroker::new(&mut b);
    // The fixture's scalars are the dispatching series' — 5.0 and 100.0. Neither may leak out.
    let outside = b.symbol("SOMETHING_ELSE").expect("its own id outside the universe");
    for past in [outside, SymbolId::from_index(2)] {
        assert_eq!(OrderBroker::position(&b, past), 0.0);
        assert_eq!(OrderBroker::price(&b, past), 0.0);
        assert!(OrderBroker::bars(&b, past).is_empty());
    }
}

/// The other half of the partition, and every mount whose strategy declares no
/// `vike_model::Strategy::symbols` (its `MountSpec::legs` is empty): an UNDECLARED mount's universe is its own
/// symbol alone, so `""` and its own name are its own id and every read answers about the mount; a name it never
/// heard of gets its own id outside the universe (`OrderBroker::symbol`), and every id past the universe reads empty.
#[test]
fn an_undeclared_mount_reads_the_mount_for_its_own_id() {
    let mut b = ctx();
    let mut b = LiveBroker::new(&mut b);
    b.bars = BarHistory::from(vec![flat_bar_unit_volume(1, 100.0)]);
    for name in ["", "BTCUSDT"] {
        let symbol = b.symbol(name).expect("the mount's own");
        assert_eq!(OrderBroker::position(&b, symbol), 5.0, "position({name:?})");
        assert_eq!(OrderBroker::price(&b, symbol), 100.0, "price({name:?})");
        assert_eq!(OrderBroker::bars(&b, symbol).len(), 1, "bars({name:?})");
    }
    let outside = b.symbol("SOMETHING_ELSE").expect("its own id outside the universe");
    for past in [outside, SymbolId::from_index(1)] {
        assert_eq!(OrderBroker::position(&b, past), 0.0);
        assert_eq!(OrderBroker::price(&b, past), 0.0);
        assert!(OrderBroker::bars(&b, past).is_empty());
    }
}

/// The own id means "my mount" on a DECLARED mount too, which live bars depend on (`Bar::symbol` is `None`, so a
/// strategy reads its own id). Reading it as an uncarried symbol would answer flat to every strategy written against
/// a live bar.
#[test]
fn the_empty_symbol_is_the_mount_even_when_declared() {
    let mut b = declared_context();
    let b = LiveBroker::new(&mut b);
    assert_eq!(OrderBroker::position(&b, SymbolId::OWN), 5.0);
    assert_eq!(OrderBroker::price(&b, SymbolId::OWN), 100.0);
    assert_eq!(
        OrderBroker::bars(&b, SymbolId::OWN),
        OrderBroker::bars(&b, b.symbol("BTCUSDT").expect("its own")),
        "the mount's own history"
    );
}

/// **On a LEG's dispatch `""` is still the MOUNT's own symbol** (decision 0277's rule 1, one broker
/// plan step 12): the scalars describe the dispatching LEG there, so answering `""` from them read the
/// leg's position, price, history and value as the mount's own. The own symbol's rows answer instead,
/// exactly as naming it does.
#[test]
fn the_empty_symbol_is_the_mount_on_a_legs_dispatch() {
    use vike_model::ContractValue;
    let own = ContractValue::linear(2.0);
    // Dispatched by ETHUSDT (the scalars: 5.0 at 100.0, one bar); the mount's own BTCUSDT has rows.
    let mut b = LiveBrokerState {
        positions: vec![("BTCUSDT".into(), -3.0)],
        prices: vec![("BTCUSDT".into(), 200.0)],
        bar_views: vec![
            ("BTCUSDT".into(), BarHistory::from(vec![flat_bar_unit_volume(1, 200.0); 2])),
            ("ETHUSDT".into(), BarHistory::from(vec![flat_bar_unit_volume(1, 100.0)])),
        ],
        leg_values: Some(Arc::from(vec![
            (vike_marketdata::Symbol::new("BTCUSDT"), own, None, None),
            (vike_marketdata::Symbol::new("ETHUSDT"), ContractValue::inverse(100.0), None, None),
        ])),
        contract_value: ContractValue::inverse(100.0),
        ..ctx()
    };
    b.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    let b = LiveBroker::new(&mut b);
    assert_eq!(OrderBroker::position(&b, SymbolId::OWN), -3.0, "not the leg's 5.0");
    assert_eq!(OrderBroker::price(&b, SymbolId::OWN), 200.0, "not the leg's 100.0");
    assert_eq!(
        OrderBroker::bars(&b, SymbolId::OWN).len(),
        2,
        "the mount's own history, not the leg's"
    );
    assert_eq!(OrderBroker::contract_value(&b, SymbolId::OWN), Some(own), "the mount's own value");
    assert_eq!(
        OrderBroker::position(&b, SymbolId::OWN),
        OrderBroker::position(&b, b.symbol("BTCUSDT").expect("its own")),
        "the own id is the own name's"
    );
    // The leg itself still reads the scalars it dispatched with.
    assert_eq!(OrderBroker::position(&b, b.symbol("ETHUSDT").expect("a leg")), 5.0);
}
