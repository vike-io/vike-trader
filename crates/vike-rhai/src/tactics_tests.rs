//! The `strategy` object's own rules: what a script on the order language sends, what it is refused,
//! and what its defaults and trail maps accept. How its verbs TRADE, against the same rule written in
//! Rust, is `tests/strategy_object.rs` (on the simulator).

use super::*;
use crate::{RhaiStrategy, discover_params};
use rhai::Dynamic;
use vike_marketdata::{Bar, TickQuote};
use vike_model::strategy::OrderBrokerMock;
use vike_model::{OrderBroker, OrderPlacement, Strategy, SymbolId};

/// Mounts `src` and runs it over `n` rising bars on vike-model's recording mock, an entry stating no size taking
/// one unit (`RhaiStrategy::trade_size`), as these probes count.
fn drive(src: &str, n: i64) -> OrderBrokerMock {
    let mut strat =
        RhaiStrategy::compile(src).expect("compiles").trade_size(vike_model::order_units(1.0));
    drive_on(&mut strat, n)
}

/// [`drive`]'s bars, on a strategy the test keeps, on an equity of 10,000 (a starter sizes by a share of it).
fn drive_on(strat: &mut RhaiStrategy, n: i64) -> OrderBrokerMock {
    // the universe a live mount gives a script: its own symbol, then each one `fn trades()` declares
    let symbols =
        std::iter::once(String::new()).chain(Strategy::<OrderBrokerMock>::symbols(strat)).collect();
    let mut broker = OrderBrokerMock { equity: 10_000.0, symbols, ..OrderBrokerMock::default() };
    for i in 0..n {
        let c = 100.0 + i as f64;
        let bar = Bar::ohlcv(60_000 * (i + 1), c, c + 1.0, c - 1.0, c, 1.0);
        broker.price = c;
        strat.on_bar(&mut broker, &bar);
    }
    broker
}

#[test]
fn a_verb_reaches_the_seam_with_its_options() {
    let src = r#"fn on_bar(strategy) { strategy.order(Short).label("o").size(2.5).limit(101.0); }"#;
    let b = drive(src, 1);
    assert_eq!(b.placed.len(), 1, "{:?}", b.placed);
    let (_, label, side, qty, order, reduce_only) = &b.placed[0];
    assert_eq!(label, "o", "an order's label is the rule's name for it");
    assert_eq!(
        (*side, *qty, *order, *reduce_only),
        (-1, 2.5, OrderPlacement::Limit { price: 101.0 }, false)
    );
}

#[test]
fn chase_pegs_an_order_and_iceberg_shows_a_slice_and_a_slice_of_zero_is_refused_by_name() {
    let src = r#"fn on_bar(strategy) {
        strategy.entry(Long).label("c").chase();
        strategy.order(Short).label("i").size(3.0).limit(101.0).iceberg(1.0);
        strategy.order(Short.part(2)).label("h").limit(101.0).iceberg(0.0);
    }"#;
    let b = drive(src, 1);
    let kinds: Vec<_> = b.placed.iter().map(|p| (p.2, p.3, p.4)).collect();
    let best = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 };
    assert_eq!(
        kinds,
        [
            (1, 1.0, OrderPlacement::Pegged { peg: best }),
            (-1, 3.0, OrderPlacement::Iceberg { price: 101.0, display: 1.0 })
        ]
    );
    // the hidden order is the language's refusal, the same one a Rust rule meets: sent nowhere,
    // denied to the broker as its typed refusal, the rest of the hook's orders untouched
    let no_slice = vike_tactics::refusals::RefusalTacticsOrder::IcebergNoSlice {
        name: "h".into(),
        display: 0.0,
    };
    assert_eq!(b.denied, [("h".to_string(), no_slice.error_code())]);
}

/// An order function beside the `strategy` object is refused at compile, at its line, where it
/// used to fail the hook on every bar and send nothing.
#[test]
fn an_order_function_beside_strategy_is_refused_at_compile() {
    let src = "fn on_bar(strategy) {\n    strategy.order(Long).label(\"o\");\n    buy(1.0);\n}";
    let err = RhaiStrategy::compile(src).err().expect("refused");
    assert!(err.summary().starts_with("buy(qty) was removed"), "{err}");
    assert_eq!(err.line(), Some(3), "{err}");
    // the control: the same verb alone is sent
    let alone = drive(r#"fn on_bar(strategy) { strategy.order(Long).label("o"); }"#, 1);
    assert_eq!(alone.placed.len(), 1);
}

#[test]
fn an_option_chained_after_a_later_verb_is_an_error_not_a_quiet_edit() {
    let src = r#"fn on_bar(strategy) {
        let e = strategy.order(Long).label("a");
        strategy.order(Long.part(2)).label("b");
        e.size(2.0);
    }"#;
    assert!(drive(src, 1).placed.is_empty(), "the hook errored, so it sends nothing");
}

#[test]
fn a_bare_exit_is_an_error_not_rhais_exit() {
    let src = r#"fn on_bar(strategy) { strategy.order(Long).label("o"); strategy.exit(); }"#;
    assert!(drive(src, 1).placed.is_empty(), "rhai's own exit() would have ended the hook quietly");
}

#[test]
fn on_bar_is_defined_once() {
    let err =
        RhaiStrategy::compile("fn on_bar() {} fn on_bar(strategy) {}").err().expect("refused");
    assert!(err.summary().contains("on_bar once"), "{err}");
}

/// Only a parameter NAMED `strategy` puts a script on the language, so a script with some other
/// one-parameter `on_bar` (never run before this wave) behaves as it did: its hook is not run, so
/// the order it would place through that parameter, were it handed the object, never lands.
#[test]
fn a_one_parameter_on_bar_of_another_name_is_not_the_language() {
    let b = drive(r#"fn on_bar(bar) { bar.order(Long); }"#, 2);
    assert!(b.placed.is_empty(), "the hook is not run, as before");
}

#[test]
fn the_defaults_state_entries_max_and_the_costs_and_nothing_else() {
    let mut map = rhai::Map::new();
    map.insert("size".into(), Dynamic::from_int(2));
    let moved = defaults_of(&map).unwrap_err();
    assert!(moved.contains("[params.size]"), "the size is the strategy's setting: {moved}");
    map.remove("size");
    map.insert("entries_max".into(), Dynamic::from_int(3));
    let h = defaults_of(&map).unwrap();
    assert_eq!(h.entries_max, 3);
    assert_eq!(
        (h.commission, h.slippage),
        (vike_model::Commission::None, vike_model::Slippage::None),
        "none stated"
    );
    map.insert("entries_max".into(), Dynamic::from_float(1.5));
    assert!(defaults_of(&map).is_err(), "a fractional entries_max");
    map.remove("entries_max");
    map.insert("slipage".into(), Dynamic::from_float(1.0));
    assert_eq!(
        defaults_of(&map).unwrap_err(),
        crate::refusals::RefusalRhaiDefaults::UnknownKey { key: "slipage".into() }.rendered()
    );
    map.remove("slipage");

    // The costs, written as a strategy file's params are (the trading-names step 2): a map of ONE kind key.
    let costs = |key: &str, pairs: &[(&str, Dynamic)]| {
        let cost: rhai::Map = pairs.iter().map(|(k, v)| ((*k).into(), v.clone())).collect();
        let mut map = rhai::Map::new();
        map.insert(key.into(), Dynamic::from_map(cost));
        defaults_of(&map).map(|d| (d.commission, d.slippage))
    };
    let (f, i) = (Dynamic::from_float, Dynamic::from_int);
    use vike_model::{Commission, CommissionUnit, Slippage};
    let unit = CommissionUnit::ProbabilityScaled;
    for (pairs, want) in [
        (vec![("percent", f(0.05))], Commission::percent(0.05)),
        (vec![("per_contract", f(0.5))], Commission::per_contract(0.5)),
        (vec![("per_order", i(1))], Commission::per_order(1.0)),
        (vec![("probability_scaled", f(0.07))], Commission::Counted { amount: 0.07, unit }),
    ] {
        assert_eq!(costs("commission", &pairs), Ok((want, Slippage::None)), "{pairs:?}");
    }
    for bad in [
        vec![],
        vec![("percent", f(0.05)), ("per_order", i(1))],
        vec![("percent", f(-0.05))],
        vec![("fee", f(0.05))],
        vec![("percent", f(0.05)), ("tick_size", f(0.5))],
    ] {
        assert!(costs("commission", &bad).is_err(), "{bad:?} is no commission");
    }
    assert_eq!(
        costs("slippage", &[("percent", f(0.05))]),
        Ok((Commission::None, Slippage::percent(0.05)))
    );
    assert_eq!(
        costs("slippage", &[("ticks", i(2)), ("tick_size", f(0.25))]),
        Ok((Commission::None, Slippage::ticks(2.0, 0.25)))
    );
    assert!(
        costs("slippage", &[("ticks", i(2))]).unwrap_err().contains("needs `tick_size`"),
        "ticks without the price of one"
    );
    for bad in [
        vec![("ticks", i(2)), ("tick_size", f(0.0))],
        vec![("percent", f(0.05)), ("tick_size", f(0.5))],
        vec![("percent", f(0.05)), ("ticks", i(2))],
        vec![("tick_size", f(0.5))],
    ] {
        assert!(costs("slippage", &bad).is_err(), "{bad:?} is no slippage");
    }
    map.insert("commission".into(), f(0.05));
    assert!(defaults_of(&map).unwrap_err().contains("commission: #{ percent: 0.05 }"), "bare");
    map.remove("commission");

    // The keys the step renamed are refused with the new spelling, never read.
    for (old, now) in RENAMED_DEFAULTS {
        map.insert(old.into(), f(1.0));
        let renamed =
            crate::refusals::RefusalRhaiDefaults::Renamed { key: old.into(), now: now.into() };
        assert_eq!(defaults_of(&map).unwrap_err(), renamed.rendered());
        map.remove(old);
    }

    let src = r#"fn defaults() { #{ commission: #{ per_contract: 0.5 }, slippage: #{ ticks: 2, tick_size: 0.25 } } }
                 fn on_bar(strategy) {}"#;
    let script = RhaiStrategy::compile(src).expect("compiles");
    let stated = Strategy::<OrderBrokerMock>::stated_slippage(&script).expect("stated");
    assert_eq!(
        (stated.model, stated.ticks, stated.tick),
        (vike_model::SlippageModel::Ticks, Some(2.0), Some(0.25))
    );
    assert_eq!(
        Strategy::<OrderBrokerMock>::commission_stated(&script),
        Commission::per_contract(0.5).schedule(),
        "a defaults() commission is the commission the script states, before its first bar"
    );

    let src = r#"fn defaults() { #{ size: 2.0 } }
                 fn on_bar(strategy) { strategy.order(Long).label("o"); }"#;
    let moved = RhaiStrategy::compile(src).err().expect("the size is no default now");
    assert!(moved.summary().contains("[params.size]"), "{}", moved.summary());
    let src = r#"fn on_bar(strategy) { strategy.order(Long).label("o"); }"#;
    let mut sized =
        RhaiStrategy::compile(src).expect("compiles").trade_size(vike_model::order_units(2.0));
    assert_eq!(drive_on(&mut sized, 1).placed[0].3, 2.0, "the run's size is the order's");
    let bad = r#"fn defaults() { #{ sise: 2.0 } } fn on_bar(strategy) {}"#;
    assert!(RhaiStrategy::compile(bad).is_err(), "a misspelt field is a compile error");
}

/// The defaults hook's OLD name is refused at compile with the new one, never read and never
/// ignored (owner 2026-11-13). The old name is built from parts: plan 2b's word script rewrites
/// the joined spelling in every string it reads.
#[test]
fn the_old_defaults_hook_is_refused_naming_the_new_one() {
    let old = "header";
    let src = format!(
        "fn {old}() {{ #{{ entries_max: 2 }} }}\n\
         fn on_bar(strategy) {{ strategy.order(Long).label(\"o\"); }}"
    );
    let Err(e) = RhaiStrategy::compile(&src) else {
        panic!("a script defining the old hook must not compile");
    };
    assert_eq!(
        e.summary(),
        format!(
            "`fn {old}()` is now `fn defaults()`: the same map (entries_max, commission, slippage) under its new name"
        )
    );
    let dot = discover_params(&src).expect_err("the editor's compile dot refuses it too");
    assert_eq!(dot.summary(), e.summary());
    // the CONTROL: the same script under the new name compiles and places its order
    let renamed = src.replacen(&format!("fn {old}()"), "fn defaults()", 1);
    assert_eq!(drive(&renamed, 1).placed[0].3, 1.0, "the order the renamed hook's script places");
    assert!(discover_params(&renamed).is_ok(), "and its compile dot is clean");
}

#[test]
fn a_trail_names_both_distances() {
    let mut map = rhai::Map::new();
    map.insert("after_ticks".into(), Dynamic::from_int(4));
    assert!(trail_of(&map).is_err());
    map.insert("by_ticks".into(), Dynamic::from_float(2.0));
    assert_eq!(trail_of(&map).unwrap(), TacticsTrail { after_ticks: 4.0, by_ticks: 2.0 });
    let bad = r#"fn on_bar(strategy) {
        strategy.order(Long).label("o");
        strategy.exit(Long).label("L").trail(#{ after_ticks: 4 });
    }"#;
    assert!(drive(bad, 1).placed.is_empty(), "a half-stated trail errors the hook");
}

/// The editor's compile dot and the sweep UI read a script with no broker (`discover_params`).
#[test]
fn discovery_reads_the_starter_on_the_language_without_a_broker() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../strategies/trend/sma_cross_exits.rhai");
    let starter = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("the library's starter with exits, {}: {e}", file.display()));
    let names: Vec<String> = discover_params(&starter).unwrap().into_iter().map(|p| p.0).collect();
    assert_eq!(names, ["fast", "slow", "stop_pct", "take_pct"]);
    let b = drive(&starter, 40);
    assert!(!b.groups.is_empty() || !b.placed.is_empty(), "rising bars cross, so it trades");
}

/// Every [`STRATEGY_FN_NAMES`] entry is bound: one hook calls each, and a stale entry would be a
/// function-not-found error, so the hook would send nothing at all.
#[test]
fn every_strategy_fn_name_is_callable() {
    // short chains: a debug build's rhai caps an expression's depth inside a function (16)
    let src = r#"names G, H;
    fn on_bar(strategy) {
        strategy.position(); strategy.avg_entry_price(); strategy.equity(); strategy.price();
        strategy.trading_status();
        strategy.open_trades(); strategy.snap_stop(OrderSide::Long, 99.0); strategy.snap_limit(OrderSide::Long, 99.0);
        strategy.order_units_for(percent_of_equity(10), 100.0); strategy.order_units_for(strategy.size(), 100.0);
        let i = strategy.input("1d");
        i.close(); i.open(); i.high(); i.low(); i.volume(); i.time(); i.bars(2); i.since(0);
        i.count(); i.bar(0);
        strategy.closed_trades(); strategy.closed_net(); strategy.closed_count(); strategy.closed_trade(0);
        strategy.entry(Long).size(1.0).stop(99.0).label("e");
        strategy.entry(Long.part(2)).limit(98.0).group(G);
        strategy.order(Short).size(1.0).stop(101.0).label("o");
        strategy.order(Short.part(2)).limit(102.0).group(H);
        strategy.entry(Long.part(3)).chase();
        strategy.order(Short.part(3)).limit(102.0).iceberg(0.5);
        strategy.exit(Long.part(4)).from(Long).size(1.0).label("x");
        strategy.exit(Long.part(5)).stop(90.0).take(110.0);
        strategy.exit(Long.part(6)).percent_stop(1.0);
        strategy.exit(Long.part(7)).percent_take(2.0).group(G);
        strategy.exit(Long.part(8)).trail(#{ after_ticks: 1.0, by_ticks: 1.0 });
        strategy.close(Long).size(1.0).here();
        strategy.close_all();
        strategy.cancel(Short);
        strategy.cancel_all();
        strategy.forecast(0.01, 60000); strategy.forecast(0.01, 60000, 0.5);
        strategy.position_of(""); strategy.price_of("");
        strategy.on("").order(Long.part(9)).label("last").size(1.0);
    }"#;
    for name in STRATEGY_FN_NAMES {
        assert!(src.contains(&format!(".{name}(")), "the probe does not call `{name}`");
    }
    let b = drive(src, 1);
    assert!(b.placed.iter().any(|p| p.1 == "last"), "a call errored: {:?}", b.placed);
}

/// Book W35: `strategy.forecast` reaches the broker's `publish_forecast` with its terms, on the current
/// symbol, beside the orders; a term the rule refuses is the hook's error, so that hook sends nothing.
#[test]
fn a_forecast_reaches_the_broker_and_a_refused_one_errors_the_hook() {
    let src = r#"fn trades() { ["Y"] }
                 fn on_bar(strategy) {
                     strategy.forecast(0.02, 3600000);
                     strategy.on("Y").forecast(-0.5, 60000, 0.25);
                     strategy.order(Long).label("a");
                 }"#;
    let b = drive(src, 1);
    let y = b.symbol("Y").expect("a declared symbol is in the universe");
    let got: Vec<_> =
        b.forecasts.iter().map(|(s, f)| (*s, f.value(), f.horizon_ms(), f.confidence())).collect();
    assert_eq!(got, [(SymbolId::OWN, 0.02, 3_600_000, None), (y, -0.5, 60_000, Some(0.25))]);
    assert_eq!(b.placed.len(), 1, "the order beside it is sent as before");

    let bad =
        r#"fn on_bar(strategy) { strategy.order(Long).label("a"); strategy.forecast(0.1, 0); }"#;
    let b = drive(bad, 1);
    assert!(b.placed.is_empty() && b.forecasts.is_empty(), "the hook errored, so it sends nothing");
}

/// `fn trades()` declares the symbols a script trades beside its own: `strategy.on(symbol)` sends
/// the verbs after it on that symbol, until the hook ends. A symbol
/// it does not declare is an error of the hook, by name, as is a `fn trades()` it cannot read.
#[test]
fn on_trades_a_symbol_fn_trades_declares_and_refuses_one_it_does_not() {
    let src = r#"fn trades() { ["Y"] }
                 fn on_bar(strategy) {
                     strategy.order(Long).label("a");
                     strategy.on("Y").order(Short).label("b").limit(101.0);
                     strategy.order(Long.part(2)).label("c");
                 }"#;
    let b = drive(src, 1);
    let y = b.symbol("Y").expect("a declared symbol is in the universe");
    let placed: Vec<_> = b.placed.into_iter().map(|p| (p.0, p.1, p.4)).collect();
    let on = |symbol: SymbolId, label: &str, order| (symbol, label.to_string(), order);
    assert_eq!(
        placed,
        [
            on(SymbolId::OWN, "a", OrderPlacement::Market),
            on(y, "b", OrderPlacement::Limit { price: 101.0 }),
            on(y, "c", OrderPlacement::Market),
        ],
        "the run's own symbol is the first bar's (none here); on holds until the hook ends"
    );

    let bad = r#"fn on_bar(strategy) { strategy.order(Long).label("a"); strategy.on("Z"); }"#;
    assert!(drive(bad, 1).placed.is_empty(), "the hook errored, so it sends nothing");
    let ctx = crate::context::ScriptContext::new();
    let engine = crate::engine::host::build_engine(&ctx);
    let ast = engine.compile(r#"fn f(s) { s.on("Z") } fn g(s) { s.price_of("Z") }"#).unwrap();
    for name in ["f", "g"] {
        let handle = Handle(ctx.clone());
        let err = engine.call_fn::<Dynamic>(&mut rhai::Scope::new(), &ast, name, (handle,));
        let err = err.unwrap_err().to_string();
        assert!(err.contains("(\"Z\")") && err.contains("fn trades()"), "{err}");
    }

    for (src, words) in [
        ("fn trades() { [\"Y\"] } fn on_bar() {}", "`fn trades()` needs `fn on_bar(strategy)`"),
        ("fn trades() { [1] } fn on_bar(strategy) {}", "trades: entry 1 is"),
    ] {
        let err = RhaiStrategy::compile(src).err().expect("refused");
        assert!(err.to_string().contains(words), "{err}");
    }
}

/// **A script mounted on a symbol trades it as its own, whichever bar comes first** (one broker plan,
/// step 12's leftover): on a live mount that declares legs the first bar may be a leg's, and the run took
/// that bar's symbol as its own, so its own orders went to the leg. `RhaiStrategy::mounted_on` names the
/// mount's; without it (a backtest) the first bar's symbol is still the run's own.
#[test]
fn a_mounted_script_trades_the_mounts_symbol_whichever_bar_comes_first() {
    let src = r#"fn trades() { ["Y"] } fn on_bar(strategy) { strategy.order(Long).label("a"); }"#;
    // `universe`: the broker's, its own symbol first; each order is read back by its id's name
    let on_a_legs_bar = |mut strat: RhaiStrategy, universe: &[&str]| {
        let symbols = universe.iter().map(|s| s.to_string()).collect();
        let mut broker = OrderBrokerMock { price: 100.0, symbols, ..OrderBrokerMock::default() };
        let bar =
            Bar { symbol: Some("Y".into()), ..Bar::ohlcv(60_000, 100.0, 101.0, 99.0, 100.0, 1.0) };
        strat.on_bar(&mut broker, &bar);
        let placed = broker.placed.iter();
        placed.map(|p| (broker.symbol_name(p.0).to_string(), p.1.clone())).collect::<Vec<_>>()
    };
    let compile =
        || RhaiStrategy::compile(src).expect("compiles").trade_size(vike_model::order_units(1.0));
    assert_eq!(
        on_a_legs_bar(compile().mounted_on("X"), &["X", "Y"]),
        [("X".to_string(), "a".to_string())],
        "the mount's symbol is the run's own, its orders sent on it"
    );
    assert_eq!(
        on_a_legs_bar(compile(), &["Y"]),
        [("Y".to_string(), "a".to_string())],
        "unmounted, the first bar's symbol is the run's own, as before"
    );
}

/// A restart keeps the script's order book (`vike_tactics::RuleRun`'s `Strategy::save_state`): the mount loads it
/// before its first bar, so an order's end heard before that bar reaches it (here a modify refused as naming no order,
/// which a script hears with its orders' ends), and the entry it holds is not sent again.
#[test]
fn a_restarted_script_keeps_its_order_book() {
    let src = r#"fn on_bar(strategy) {
        strategy.entry(Long).label("L");
        strategy.exit(Long).label("X").stop(95.0);
    }"#;
    let mount = || {
        let strat = RhaiStrategy::compile(src).expect("compiles").mounted_on("X");
        strat.trade_size(vike_model::order_units(1.0))
    };
    let symbols = vec!["X".to_string()];
    let mut broker = OrderBrokerMock { price: 100.0, symbols, ..OrderBrokerMock::default() };
    let bar = |k: i64| Bar {
        symbol: Some("X".into()),
        ..Bar::ohlcv(60_000 * k, 100.0, 101.0, 99.0, 100.0, 1.0)
    };
    let id = |n: u64| vike_model::OrderStrategyId::new(n).expect("an id the broker minted");
    let mut before = mount();
    before.on_bar(&mut broker, &bar(1));
    assert_eq!(broker.groups.len(), 1, "the entry and its stop as one list, ids 1 and 2");
    broker.pos = 1.0;
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 100.0,
        commission: 0.0,
        timestamp: 90_000,
        is_maker: false,
        symbol: "X".into(),
        mode: vike_model::FillMode::NextOpen,
        order_strategy_id: Some(id(1)),
        rebalance_strategy_id: None,
    };
    before.on_fill(&mut broker, &fill);
    let state = Strategy::<OrderBrokerMock>::save_state(&before).expect("the run saves its book");

    let mut after = mount();
    Strategy::<OrderBrokerMock>::load_state(&mut after, &state).expect("the book loads");
    let hears = Strategy::<OrderBrokerMock>::hears(&after);
    let (updates, ends) =
        (vike_model::StrategyHears::ORDER_UPDATES, vike_model::StrategyHears::ORDER_ENDS);
    assert!(!hears.any(updates) && hears.any(ends), "its ends, no update: {hears:?}");
    // the stop's end, as a restart hears it of a stop that ended after the save: its modify refused, under the ends
    let gone = vike_model::RefusalOrderDenial::NoSuchOrder;
    let kind = vike_model::OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(gone.error_code()),
        denial: gone,
    };
    assert!(kind.is_heard_with_ends());
    let ended = vike_model::OrderEvent {
        order_strategy_id: Some(id(2)),
        rebalance_strategy_id: None,
        kind,
    };
    after.on_order_event(&mut broker, &ended);
    after.on_bar(&mut broker, &bar(2));
    let sent: Vec<_> = broker.placed.iter().map(|p| (p.1.as_str(), p.2, p.4, p.5)).collect();
    assert_eq!(
        sent,
        [("X", -1, OrderPlacement::Stop { trigger: 95.0 }, true)],
        "the entry is held, and the stop that ended before the first bar is placed again"
    );
}

/// The snapshot follows a history that grows at its end, and copies one that does not whole.
#[test]
fn follow_appends_what_is_new_and_copies_a_history_that_moved_whole() {
    let mut held: Vec<i32> = Vec::new();
    assert!(!follow(&mut held, &[]), "nothing new");
    assert!(follow(&mut held, &[1, 2]));
    assert!(!follow(&mut held, &[1, 2]), "the same history");
    assert!(follow(&mut held, &[1, 2, 3]));
    assert_eq!(held, [1, 2, 3]);
    assert!(follow(&mut held, &[7, 8, 9, 10]), "not this one extended");
    assert_eq!(held, [7, 8, 9, 10]);
    assert!(follow(&mut held, &[7]), "shorter");
    assert_eq!(held, [7]);
}

fn quote(ts: i64) -> TickQuote {
    let symbol = Default::default();
    TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol,
    }
}

/// `on_start` is refused the object by name: before the first bar the run has no symbol to trade
/// and no price.
#[test]
fn on_start_is_refused_the_strategy_object_by_name() {
    let src = "fn on_bar(strategy) {} fn on_start(strategy) {}";
    let err = RhaiStrategy::compile(src).err().expect("refused");
    assert!(err.summary().starts_with("on_start takes no `strategy`"), "{err}");
}

/// `on_tick` and `on_stop` take the object only beside `on_bar(strategy)`, and are defined one way.
#[test]
fn on_tick_and_on_stop_take_it_once_and_beside_on_bar_strategy() {
    for hook in ["on_tick", "on_stop"] {
        let alone = format!("fn on_bar() {{}} fn {hook}(strategy) {{}}");
        let err = RhaiStrategy::compile(&alone).err().expect("refused");
        assert!(err.summary().contains("needs `fn on_bar(strategy)`"), "{err}");
        let twice = format!("fn on_bar(strategy) {{}} fn {hook}() {{}} fn {hook}(strategy) {{}}");
        let err = RhaiStrategy::compile(&twice).err().expect("refused");
        assert!(err.summary().contains(&format!("defines {hook} once")), "{err}");
    }
}

/// `on_tick(strategy)` runs from the run's first bar on, sampled as `on_tick()` is, and its verbs
/// reach the seam at the quote. A quote before the first bar runs nothing and spends no sample.
#[test]
fn on_tick_writes_through_the_seam_from_the_first_bar() {
    let src = r#"fn on_bar(strategy) {}
                 fn on_tick(strategy) { strategy.order(Long).label("t").size(1.5); }"#;
    let mut strat = RhaiStrategy::compile(src).unwrap();
    let mut b = OrderBrokerMock::default();
    strat.on_tick_quote(&mut b, &quote(59_990));
    assert!(b.placed.is_empty(), "no bar yet: the run has no symbol, nothing runs");
    strat.on_bar(&mut b, &Bar::ohlcv(60_000, 100.0, 101.0, 99.0, 100.0, 1.0));
    assert!(b.placed.is_empty(), "the bar hook sends nothing");
    strat.on_tick_quote(&mut b, &quote(60_000));
    strat.on_tick_quote(&mut b, &quote(60_000 + crate::TICK_HOOK_MIN_MS - 1));
    assert_eq!(b.placed.len(), 1, "one run: the second quote is inside the bound: {:?}", b.placed);
    let (_, label, side, qty, order, reduce_only) = &b.placed[0];
    assert_eq!(label, "t");
    assert_eq!((*side, *qty, *order, *reduce_only), (1, 1.5, OrderPlacement::Market, false));
}

/// **`on_stop`'s verbs reach the broker** (decision 0305): the gate judges them there, as it judges a Rust
/// strategy's `on_stop` (a stopped mount may close, never open), so the language refuses none itself; a read
/// still answers.
#[test]
fn on_stop_sends_its_verbs_to_the_broker_and_reads() {
    let ctx = crate::context::ScriptContext::new();
    ctx.write().unwrap().reads.symbols[0].1.position = 2.0;
    let engine = crate::engine::host::build_engine(&ctx);
    let ast = engine.compile("fn f(s) { s.position() } fn g(s) { s.close_all() }").unwrap();
    let call = |name: &str| {
        let handle = Handle(ctx.clone());
        engine.call_fn::<Dynamic>(&mut rhai::Scope::new(), &ast, name, (handle,))
    };
    assert_eq!(call("f").unwrap().as_float(), Ok(2.0), "a read answers in on_stop");
    assert!(call("g").is_ok(), "a verb is recorded in on_stop");
    assert_eq!(ctx.read().unwrap().calls.len(), 1, "the verb recorded");

    let src = r#"fn on_bar(strategy) {} fn on_stop(strategy) { strategy.entry(Long).label("L"); }"#;
    let mut strat = RhaiStrategy::compile(src).unwrap();
    let mut b = drive_on(&mut strat, 3);
    strat.on_stop(&mut b);
    assert_eq!(b.placed.len(), 1, "the entry reaches the broker: {:?}", b.placed);
}

/// `strategy.order_units_for(size, price)` answers the units of a size a price alone works out, and hands a
/// `percent_risk` size BACK (never a NaN): `.size` takes it, and the entry works it out from its exit's stop. On an
/// equity of 10,000 at 100: 500 of money is 5 units; 1% risked to a stop 10 away is 10.
#[test]
fn order_units_for_answers_units_or_hands_a_risk_size_back() {
    let src = r#"fn on_bar(strategy) {
        let v = strategy.order_units_for(order_value(500), close());
        strategy.order(Long).label("v").size(v);
        let r = strategy.order_units_for(percent_risk(1), close());
        strategy.entry(Short).label(type_of(r)).size(r);
        strategy.exit(Short).stop(close() + 10.0);
    }"#;
    let b = drive(src, 1);
    // an entry issued with its exit goes as their group, each leg labelled
    let legs = b.groups.iter().flatten().map(|(label, leg)| (label.as_str(), leg.qty));
    let sizes: Vec<(&str, f64)> =
        b.placed.iter().map(|p| (p.1.as_str(), p.3)).chain(legs).collect();
    assert!(sizes.contains(&("v", 5.0)), "{sizes:?}");
    // an entry's label carries its lot's number (`TradeSize#1`)
    let risk = sizes.iter().find(|(label, _)| label.starts_with("TradeSize"));
    assert_eq!(
        risk.map(|(_, qty)| *qty),
        Some(10.0),
        "the entry sized the size handed back: {sizes:?}, denied {:?}",
        b.denied
    );
}
