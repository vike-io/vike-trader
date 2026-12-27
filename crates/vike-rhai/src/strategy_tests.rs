use super::*;
use crate::test_support::{OrderBrokerMock, drive};

fn compile_err(src: &str) -> ScriptError {
    RhaiStrategy::compile(src).err().expect("the script must not compile")
}

/// A parse error carries its line TYPED, and its words without the position suffix, so an editor
/// never parses the rendered text; `Display` is still rhai's full rendering.
#[test]
fn a_parse_error_carries_its_line_and_its_bare_words() {
    let e = compile_err("fn on_bar() {\n  let x = ;\n}");
    assert_eq!(e.line(), Some(2), "{e}");
    assert!(!e.summary().contains("(line"), "{}", e.summary());
    assert!(e.to_string().starts_with(e.summary()), "{e}");
    assert!(e.to_string().contains("(line 2,"), "{e}");
}

/// **A syntax error answers the one row a check of authored text answers** (u29, the shape a Rust build's rows
/// have): its line and column off rhai's own position, rhai's bare words, no file (a script is checked as one text),
/// no code: nothing in it names a place but the line and the column.
#[test]
fn a_syntax_error_answers_the_one_row_at_its_line_and_column() {
    let e = compile_err("fn on_bar() {\n  let x = ;\n}");
    let row = e.diagnostic();
    assert_eq!(
        (row.file.as_deref(), row.line, row.severity, row.code.as_deref()),
        (None, Some(2), vike_utility::errors::DiagnosticSeverity::Error, None),
        "{row:?}"
    );
    assert!(row.column.is_some_and(|column| column > 1), "rhai's column: {row:?}");
    assert_eq!(row.message, e.summary());
}

/// A top-level RUNTIME failure (the compile runs the top level once) carries the line too.
#[test]
fn a_top_level_runtime_error_carries_its_line() {
    let e = compile_err("let a = 1;\nlet b = no_such_fn(a);\nfn on_bar() {}");
    assert_eq!(e.line(), Some(2), "{e}");
    assert!(!e.summary().contains("(line"), "{}", e.summary());
}

/// A failure this crate words itself has no position, and says so rather than inventing one.
#[test]
fn a_plain_error_has_no_line() {
    let e = ScriptError::plain("boom".to_string());
    assert_eq!((e.line(), e.summary(), e.to_string().as_str()), (None, "boom", "boom"));
}

/// The zero-argument hooks run as they always did, each at its own event (a throw is the witness:
/// it counts as that hook's error), on the global reads of the bar; and they place nothing, since
/// the order functions are gone.
#[test]
fn the_zero_argument_hooks_still_run_each_at_its_event_and_place_nothing() {
    let src = r#"fn on_start() { throw "start"; }
                 fn on_bar() { if close() == 100.0 && index() == 0 { throw "bar"; } }
                 fn on_tick() { throw "tick"; }
                 fn on_stop() { throw "stop"; }"#;
    let mut s = RhaiStrategy::compile(src)
        .expect("the zero-argument hooks compile")
        .trade_size(vike_model::order_units(1.0));
    let errors = |s: &RhaiStrategy| s.script.as_ref().expect("no run: no strategy").errors;
    let mut b = OrderBrokerMock::default();
    s.on_start(&mut b);
    assert_eq!(errors(&s), 1, "on_start ran");
    drive(&mut s, &mut b, &[100.0]);
    assert_eq!(errors(&s), 2, "on_bar ran, and read this bar's close and index");
    let q = vike_marketdata::TickQuote {
        timestamp: 1_000,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    s.on_tick_quote(&mut b, &q);
    assert_eq!(errors(&s), 3, "on_tick ran on the quote");
    s.on_stop(&mut b);
    assert_eq!(errors(&s), 4, "on_stop ran");
    assert!(b.seam.is_empty(), "{:?}", b.seam);

    // a hook that returns normally resets the count: the fail-safe is the one it always was
    let mut quiet = RhaiStrategy::compile("fn on_bar() { let x = sma(3); }")
        .unwrap()
        .trade_size(vike_model::order_units(1.0));
    drive(&mut quiet, &mut b, &[100.0, 101.0]);
    assert_eq!(errors(&quiet), 0, "a zero-argument on_bar that computes runs clean");
}

/// The fail-safe's account reaches `Strategy::failures`: a script whose `on_bar` errors on every bar is
/// disabled after 10 in a row and runs nothing after it, so it answers ten failures, the broker's
/// clock at the first (the mock's is 0), one message for one error, and `disabled`. A script that
/// runs clean answers none.
#[test]
fn a_script_disabled_after_ten_errors_says_so_in_its_failures() {
    let mut s = RhaiStrategy::compile("fn on_bar() { throw \"bad bar\"; }")
        .expect("the script compiles")
        .trade_size(vike_model::order_units(1.0));
    let mut b = OrderBrokerMock::default();
    drive(&mut s, &mut b, &[100.0; 12]);
    let failures = Strategy::<OrderBrokerMock>::failures(&s);
    assert_eq!(
        (failures.count, failures.first_at, failures.disabled, failures.messages.len()),
        (10, Some(0), true, 1),
        "{failures:?}"
    );

    let mut quiet = RhaiStrategy::compile("fn on_bar() { let x = sma(3); }")
        .unwrap()
        .trade_size(vike_model::order_units(1.0));
    drive(&mut quiet, &mut b, &[100.0, 101.0]);
    assert!(Strategy::<OrderBrokerMock>::failures(&quiet).is_empty());
}

/// Each removed order function is refused at compile by its name, AT THE CALL'S LINE, wherever it
/// sits: in a zero-argument hook (where every old script called it), beside `strategy`, in a
/// function the script wrote, or at the top level (which `compile` would otherwise run). `discover_params`, the editor's compile dot, refuses it alike.
#[test]
fn a_removed_function_is_refused_by_name_at_its_line() {
    let calls = [
        ("buy", "buy(1.0)", "buy(qty) was removed"),
        ("sell", "sell(1.0)", "sell(qty) was removed"),
        ("market", "market(1, 1.0)", "market(side, qty) was removed"),
        ("limit", "limit(1, 1.0, 99.0)", "limit(side, qty, price) was removed"),
    ];
    for (name, call, words) in calls {
        let (_, why) = REMOVED_FUNCTIONS.iter().find(|(n, _)| *n == name).expect("listed");
        let places = [
            format!("fn on_bar() {{\n    let x = 1;\n    {call};\n}}"),
            format!("fn on_bar(strategy) {{\n    let x = 1;\n    {call};\n}}"),
            format!(
                "fn helper() {{\n    let x = close();\n    if x > 0.0 {{ {call}; }}\n}}\n\
                 fn on_bar(strategy) {{ helper(); }}"
            ),
            format!("let x = 1;\nlet y = 2;\n{call};\nfn on_bar(strategy) {{}}"),
        ];
        for src in places {
            let e = compile_err(&src);
            assert!(e.summary().starts_with(words), "{name}: {e}");
            assert_eq!((e.summary(), e.line()), (*why, Some(3)), "{name}: {e}\n{src}");
            assert!(e.to_string().starts_with(*why) && e.to_string().contains("(line 3,"), "{e}");
            assert_eq!(discover_params(&src).unwrap_err(), e, "discovery refuses {name} alike");
        }
    }
}

/// Each method the trading-names step 2 renamed is refused at compile with its new name, AT THE CALL'S LINE,
/// and `discover_params` refuses it alike; the CONTROL, the same call under the new name, compiles. A script that
/// defines a `fn` of the old name keeps its own.
#[test]
fn a_renamed_method_is_refused_naming_the_new_one_at_its_line() {
    for (old, new) in RENAMED_METHODS {
        let call = |name: &str| match name {
            "stop_pct" | "take_pct" | "percent_stop" | "percent_take" => {
                format!("strategy.exit(Long).{name}(1.0)")
            }
            _ => format!("strategy.{name}()"),
        };
        let src = format!("fn on_bar(strategy) {{\n    let x = 1;\n    {};\n}}", call(old));
        let e = compile_err(&src);
        let why = format!("`.{old}(…)` is now `.{new}(…)`: the same call under its new name");
        assert_eq!((e.summary(), e.line()), (why.as_str(), Some(3)), "{old}: {e}");
        assert_eq!(discover_params(&src).unwrap_err(), e, "discovery refuses {old} alike");
        let renamed = format!("fn on_bar(strategy) {{\n    let x = 1;\n    {};\n}}", call(new));
        assert!(RhaiStrategy::compile(&renamed).is_ok(), "{new} compiles");
    }
    let own = "fn lots() { this * 2.0 }\nfn on_bar(strategy) { let y = 2.0; let z = y.lots(); }";
    assert!(RhaiStrategy::compile(own).is_ok(), "the script's own method lots is its own");
}

/// The refusal reads the GLOBAL function only: a builder's `.limit(price)` is the order language's
/// own method, and a function the script defines under a removed name is the script's own. Both
/// compile and trade.
#[test]
fn a_builders_limit_and_a_function_the_script_defines_are_not_refused() {
    let place = |src: &str| {
        let mut s = RhaiStrategy::compile(src)
            .unwrap_or_else(|e| panic!("must compile: {e}\n{src}"))
            .trade_size(vike_model::order_units(1.0));
        let mut b = OrderBrokerMock::default();
        drive(&mut s, &mut b, &[100.0]);
        b.orders()
    };
    let limit = r#"fn on_bar(strategy) { strategy.order(Long).label("o").limit(99.0); }"#;
    assert_eq!(place(limit), [(1, 1.0)], "a builder's .limit is not limit()");
    let own = r#"fn buy(q) { q * 2.0 }
                 fn on_bar(strategy) { strategy.order(Long).label("o").size(buy(1.5)); }"#;
    assert_eq!(place(own), [(1, 3.0)], "the script's own fn buy runs");
}

/// `on_stop(strategy)` RUNS, on the language's reads as the run ends (a throw is the witness: it
/// counts as the hook's error), and a verb there reaches the broker, whose gate judges it (decision 0305:
/// a stopped mount may close, never open). A run that never met a bar has nothing to read, and its
/// `on_stop` runs nothing.
#[test]
fn on_stop_with_strategy_runs_on_the_languages_reads() {
    let run = |body: &str| {
        let src = format!("fn on_bar(strategy) {{}} fn on_stop(strategy) {{ {body} }}");
        let mut s = RhaiStrategy::compile(&src).unwrap().trade_size(vike_model::order_units(1.0));
        let mut b = OrderBrokerMock::default();
        drive(&mut s, &mut b, &[100.0, 101.0]);
        s.on_stop(&mut b);
        (s.run.as_ref().expect("the run starts at the first bar").rule().errors, b.seam.len())
    };
    let reads = "if strategy.price() != 101.0 || strategy.equity() != 10000.0 { throw \"stale\"; }";
    assert_eq!(run(reads), (0, 0), "the reads are the broker's as the run ends");
    assert_eq!(run("throw \"ran\";"), (1, 0), "the hook runs: its error is counted");
    let (errors, sent) = run("strategy.entry(Long).label(\"L\");");
    assert_eq!(errors, 0, "a verb is no error in on_stop");
    assert!(sent > 0, "its order reaches the broker, whose gate judges it");

    let src = "fn on_bar(strategy) {} fn on_stop(strategy) { throw \"ran\"; }";
    let mut never = RhaiStrategy::compile(src).unwrap().trade_size(vike_model::order_units(1.0));
    never.on_stop(&mut OrderBrokerMock::default());
    assert!(never.run.is_none() && never.script.as_ref().is_some_and(|s| s.errors == 0));
}

/// **A strategy built from a shared parse is the one its text compiles to** (`RhaiStrategyAst`): each reads its OWN
/// `param()` overrides, places the same orders, and a parse error reads as the compile's.
#[test]
fn a_strategy_from_a_shared_parse_is_the_one_its_text_compiles_to() {
    let src = crate::test_support::sized_by("param(\"q\", 1.0)");
    let ast = RhaiStrategyAst::parse(&src).expect("it parses");
    let orders = |s: RhaiStrategy| {
        let (mut s, mut b) = (s, OrderBrokerMock::default());
        drive(&mut s, &mut b, &[100.0, 101.0]);
        b.orders()
    };
    for q in [2.0, 3.0] {
        let overrides = || indexmap::IndexMap::from([("q".to_string(), q)]);
        let compiled = orders(
            RhaiStrategy::compile_with_params(&src, overrides())
                .unwrap()
                .trade_size(vike_model::order_units(1.0)),
        );
        let shared = orders(
            RhaiStrategy::from_ast_with_params(&ast, overrides())
                .unwrap()
                .trade_size(vike_model::order_units(1.0)),
        );
        assert_eq!(shared, compiled, "q = {q}");
        assert!(shared.len() == 2 && shared.iter().all(|&(_, qty)| qty == q), "{shared:?}");
    }
    let broken = "fn on_bar() {\n  let x = ;\n}";
    let parse = RhaiStrategyAst::parse(broken).expect_err("no parse").to_string();
    assert_eq!(parse, compile_err(broken).to_string());
}

/// Each [`Hooks`] flag beside the [`HOOK_FORMS`] entry that sets it. The destructuring is EXHAUSTIVE,
/// so a flag [`hooks`] gains fails to compile here until it names its form.
fn heard(h: Hooks) -> [(bool, (&'static str, &'static [&'static str])); 16] {
    let Hooks {
        has_on_start,
        has_on_bar,
        has_on_stop,
        has_on_tick,
        takes_strategy,
        tick_takes_strategy,
        stop_takes_strategy,
        has_after_fill,
        has_on_feed_status,
        feed_takes_strategy,
        has_on_trading_status,
        trading_takes_strategy,
        has_on_order_resized,
        declares_defaults,
        declares_inputs,
        declares_trades,
    } = h;
    [
        (has_on_start, ("on_start", &[])),
        (has_on_bar, ("on_bar", &[])),
        (has_on_stop, ("on_stop", &[])),
        (has_on_tick, ("on_tick", &[])),
        (takes_strategy, ("on_bar", &["strategy"])),
        (tick_takes_strategy, ("on_tick", &["strategy"])),
        (stop_takes_strategy, ("on_stop", &["strategy"])),
        (has_after_fill, ("after_fill", &["strategy"])),
        (has_on_feed_status, ("on_feed_status", &["status"])),
        (feed_takes_strategy, ("on_feed_status", &["strategy", "status"])),
        (has_on_trading_status, ("on_trading_status", &["status"])),
        (trading_takes_strategy, ("on_trading_status", &["strategy", "status"])),
        (has_on_order_resized, ("on_order_resized", &["order", "asked", "sent"])),
        (declares_defaults, ("defaults", &[])),
        (declares_inputs, ("inputs", &[])),
        (declares_trades, ("trades", &[])),
    ]
}

/// ⚠ **[`HOOK_FORMS`] IS EXACTLY WHAT [`hooks`] HEARS, BOTH DIRECTIONS**: every flag is one listed
/// form, and each listed form, defined (beside `fn on_bar(strategy)` where it needs it), sets its own
/// flag. `vike-trader`'s `script-api` hook rows are held to the roster, so this keeps that listing from
/// naming a hook nothing calls, or omitting one the host does.
#[test]
fn hook_forms_are_exactly_what_hooks_hears() {
    let engine = rhai::Engine::new_raw();
    let heard_in = |src: &str| {
        let ast = engine.compile(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        heard(hooks(&ast).unwrap_or_else(|e| panic!("{e}\n{src}")))
    };
    let flags = heard_in("");
    assert_eq!(flags.len(), HOOK_FORMS.len(), "one roster entry per flag");
    for (_, form) in flags {
        assert!(HOOK_FORMS.contains(&form), "`hooks` hears {form:?} and HOOK_FORMS omits it");
    }
    for &(name, params) in HOOK_FORMS {
        let own = format!("fn {name}({}) {{}}", params.join(", "));
        let beside = (params.first() == Some(&"strategy") && name != "on_bar")
            || matches!(name, "inputs" | "trades");
        let src = if beside { format!("fn on_bar(strategy) {{}}\n{own}") } else { own.clone() };
        assert!(
            heard_in(&src).contains(&(true, (name, params))),
            "`{own}` is in HOOK_FORMS and `hooks` does not hear it"
        );
    }
}

/// **What a Rhai strategy reads of its params** (`param_read_by_script`): a number, integer or float, as a `param()`
/// override; the trade size as a table and a cost param, which the host reads for it. A text, a bool, a list, and a
/// `size` that is no table are read by nothing.
#[test]
fn a_script_reads_a_number_the_size_table_and_the_costs_and_nothing_else() {
    use vike_model::params::{ParamValue, Params};
    let table = || ParamValue::Table(Params::new());
    for (key, value, read) in [
        ("fast", ParamValue::Int(5), true),
        ("band", ParamValue::Float(1.5), true),
        ("size", table(), true),
        ("commission", table(), true),
        ("commission_unit", ParamValue::Str("percent".into()), true),
        ("mode", ParamValue::Str("a".into()), false),
        ("flag", ParamValue::Bool(true), false),
        ("xs", ParamValue::List(vec![ParamValue::Int(1)]), false),
        ("size", ParamValue::Str("x".into()), false),
        ("mode", table(), false),
    ] {
        assert_eq!(param_read_by_script(key, &value), read, "{key} = {value}");
    }
}
