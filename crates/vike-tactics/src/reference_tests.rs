use std::collections::BTreeSet;

use super::{
    BAR, INDICATORS, KNOBS, LOW_LEVEL, ORDER_LANGUAGE, RULE, ReferenceKind, ReferenceRow, TABLES,
};

/// The files whose methods are the language a rule calls: `Tactics`' verbs and reads, its builders' options,
/// `TacticsInput`'s reads and `Name`'s (with the `names!` macro).
const LANGUAGE_SOURCES: [&str; 4] = [
    include_str!("tactics.rs"),
    include_str!("verbs.rs"),
    include_str!("input.rs"),
    include_str!("name.rs"),
];

/// A row the language declares no method for: a Rhai script's walk of a long history one item at a time, its own
/// because one array of a script holds a capped number of bars or trades (`crates/vike-rhai/src/tactics.rs`'s module
/// doc). A Rust rule indexes the slice `TacticsInput::bars` or `Tactics::closed_trades` answers, so these keep
/// `rust: None`. And `order_units_for`, which a script asks of its `strategy` and a Rust rule of the sizing read
/// (`TacticsSizing::order_units_for`, the `sizing` row's note): one method, on the value the hook reads once.
const RHAI_ONLY: [&str; 4] = ["count", "closed_count", "closed_trade", "order_units_for"];

/// A method of the language no row shows, each because a rule never writes it: `declared` is what `names!` expands to
/// (`#[doc(hidden)]`; the `names` row is the spelling), and `new` builds the `TacticsInput` a front end or a test holds
/// (a rule is handed one by `strategy.input`).
const NOT_SHOWN: [&str; 2] = ["declared", "new"];

/// The `Strategy` hooks [`LOW_LEVEL`] does not show, its rows being a bar strategy's: the feeds below a bar (ticks, the
/// book, marks, flow), the statuses, the live parameters and the restart state, and what an engine reads once
/// before the run. `vike_model::Strategy`'s own docs are their reference.
const LOW_LEVEL_NOT_SHOWN: [&str; 20] = [
    "warmup",
    "commission_stated",
    "stated_slippage",
    "hears_bar_steps",
    "hears_order_events",
    "hears",
    "on_bar_step",
    "on_tick_quote",
    "on_tick_trade",
    "on_l2_book",
    "on_feed_status",
    "on_trading_status",
    "on_tick_mark",
    "on_tick_quote_reference",
    "on_flow_toxicity",
    "on_strategy_params",
    "params",
    "save_state",
    "load_state",
    "failures",
];

/// The methods of `vike_model::params` [`KNOBS`] does not show, each no read a rule makes of the table it is handed:
/// what builds or edits one (the host's), what walks or counts it whole, what names a value's kind for a refusal.
const NOT_A_RULES_READ: [&str; 19] = [
    "new",
    "insert",
    "remove",
    "entry",
    "get_mut",
    "as_array_mut",
    "as_table_mut",
    "empty_table",
    "iter",
    "iter_mut",
    "keys",
    "values",
    "len",
    "is_empty",
    "numeric",
    "contains_key_at_any_depth",
    "type_str",
    "is_table",
    "is_str",
];

/// The text from `opener` to the end of its item (the first line that is a bare `}`).
fn block<'a>(source: &'a str, opener: &str) -> &'a str {
    let (_, rest) =
        source.split_once(opener).unwrap_or_else(|| panic!("the source holds `{opener}`"));
    rest.split_once("\n}\n").map_or(rest, |(body, _)| body)
}

/// The names `text` declares four spaces in after `prefix` (`"    pub fn "`, `"    fn "`), up to `(`, `<` or `:`.
fn declared<'a>(text: &'a str, prefix: &str) -> BTreeSet<&'a str> {
    text.lines()
        .filter_map(|line| line.strip_prefix(prefix)?.split(['(', '<', ':']).next())
        .collect()
}

/// Every public method name those files declare (an impl's `pub fn` / `pub const fn`, four spaces in), and the
/// macro they export.
fn methods() -> BTreeSet<&'static str> {
    LANGUAGE_SOURCES
        .into_iter()
        .flat_map(|source| {
            let mut names = declared(source, "    pub fn ");
            names.extend(declared(source, "    pub const fn "));
            // `macro_rules! names {`: its name ends at the brace
            names.extend(
                declared(source, "macro_rules! ").into_iter().map(|m| m.trim_end_matches(" {")),
            );
            names
        })
        .collect()
}

/// The names of `rows`.
fn names(rows: &[ReferenceRow]) -> BTreeSet<&'static str> {
    rows.iter().map(|row| row.name).collect()
}

/// The names of the rows of `rows` whose Rust call starts with `start`.
fn called(rows: &[ReferenceRow], start: &str) -> BTreeSet<&'static str> {
    rows.iter()
        .filter(|row| row.rust.is_some_and(|s| s.call.starts_with(start)))
        .map(|row| row.name)
        .collect()
}

/// ⚠ **THE ROWS ARE EXACTLY THE LANGUAGE'S METHODS, BOTH DIRECTIONS, AND SO IS THE RUST COLUMN.** A row naming no
/// method describes a verb a rule cannot call; a method with no row is one a reader is never told about; a method's
/// row with no Rust spelling tells a Rust reader nothing. `RHAI_ONLY` and `NOT_SHOWN` are the two named exceptions,
/// each held to still be one.
#[test]
fn the_rows_are_exactly_the_languages_methods() {
    let methods = methods();
    for row in ORDER_LANGUAGE {
        let rhai_only = RHAI_ONLY.contains(&row.name);
        assert!(
            methods.contains(row.name) != rhai_only,
            "`{}` is a row and {}",
            row.name,
            if rhai_only {
                "a method of the language now: take it off RHAI_ONLY"
            } else {
                "no method of the language: a reader would copy a verb nothing binds"
            }
        );
        assert_eq!(
            row.rust.is_some(),
            !rhai_only,
            "`{}`: a method of the language has a Rust spelling, a Rhai walk none",
            row.name
        );
    }
    for method in &methods {
        let rows = ORDER_LANGUAGE.iter().filter(|row| row.name == *method).count();
        let exempt = NOT_SHOWN.contains(method);
        assert!(
            (rows == 1) != exempt,
            "`{method}` is a method of the language with {rows} row(s){}",
            if exempt { ", and on NOT_SHOWN: take it off" } else { "" }
        );
    }
    for name in NOT_SHOWN {
        assert!(methods.contains(name), "`{name}` is no method of the language now");
    }
}

/// The language's rows are the `strategy` object's, so the Rhai host's rows then these are the listing in print order.
#[test]
fn every_row_is_the_strategy_objects() {
    for row in ORDER_LANGUAGE {
        assert!(
            matches!(
                row.kind,
                ReferenceKind::StrategyVerb
                    | ReferenceKind::StrategyOption
                    | ReferenceKind::StrategyRead
            ),
            "`{}` is a {:?} row: the host's own rows are vike-rhai's",
            row.name,
            row.kind
        );
    }
}

/// Every Rust spelling names its row and says what comes back; a row a Rust rule alone writes says what it means; a
/// Rust spelling that borrows the Rhai note borrows none of Rhai's own words (a unit `()`, a map `#{ }`, a script's
/// `fn`, an array's cap), which would tell a Rust reader something false. Every row is spelled in some language, and
/// no table names a row twice.
#[test]
fn every_rust_spelling_names_its_row_and_says_what_it_returns() {
    let rhai_words = |note: &str| {
        let unit = note
            .match_indices("()")
            .any(|(at, _)| !note[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
        unit || ["#{", "fn ", "682", "315"].iter().any(|word| note.contains(word))
    };
    for table in TABLES {
        for row in table {
            assert!(row.rhai.is_some() || row.rust.is_some(), "`{}` is spelled nowhere", row.name);
            let Some(rust) = row.rust else { continue };
            assert!(rust.call.contains(row.name), "{}'s Rust call does not name it", row.name);
            assert!(!rust.returns.is_empty(), "{} says nothing about what it returns", row.name);
            match row.rhai {
                None => {
                    assert!(!rust.note.is_empty(), "{} is Rust's alone and says nothing", row.name)
                }
                Some(rhai) if rust.note.is_empty() => assert!(
                    !rhai_words(rhai.note),
                    "{}'s Rust spelling borrows a Rhai note in Rhai's words: say it in Rust's",
                    row.name
                ),
                Some(_) => {}
            }
        }
        assert_eq!(names(table).len(), table.len(), "a table names a row twice");
    }
}

/// [`RULE`] is the `Rule` trait's methods and the entries a FILE exports, both ways: a trait method with no row (or a
/// row naming none), and an entry the strategy builder looks for with no row (or a row naming one it never calls),
/// are what a Rust author is told wrong. The entries are `vike_model::host_build::entry_name::ENTRY_NAME` (a rule's
/// `events(` in [`RULE`], the low level's `events<` in [`LOW_LEVEL`]) and the ones
/// `crates/vike-strategy-builder/src/render.rs` asks `exports` about. The `defaults` row names every `RuleDefaults`
/// field.
#[test]
fn the_rule_rows_are_the_traits_methods_and_the_files_entries() {
    assert!(RULE.iter().all(|row| row.kind == ReferenceKind::Hook && row.rhai.is_none()));
    let trait_methods = declared(block(include_str!("rule.rs"), "pub trait Rule {"), "    fn ");
    assert_eq!(called(RULE, "fn "), trait_methods, "the Rule trait's methods");
    let builder = include_str!("../../vike-strategy-builder/src/render.rs");
    let mut entries: BTreeSet<&str> = builder
        .split("exports(text, \"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert!(
        builder.contains("exported(text, ENTRY_NAME)"),
        "the builder finds the entry by its name"
    );
    entries.insert(vike_model::host_build::entry_name::ENTRY_NAME);
    let mut rows = called(RULE, "pub fn ");
    rows.extend(called(LOW_LEVEL, "pub fn "));
    assert_eq!(rows, entries, "the entries the strategy builder looks for");
    assert_eq!(called(RULE, ""), names(RULE), "every RULE row is a method or an entry");

    let defaults = RULE.iter().find(|row| row.name == "defaults").and_then(|row| row.rust);
    let note = defaults.expect("the defaults row").note;
    let header = block(include_str!("header.rs"), "pub struct RuleDefaults {");
    for field in declared(header, "    pub ").into_iter().chain(["PLAIN"]) {
        assert!(note.contains(field), "the defaults row does not name RuleDefaults' `{field}`");
    }
}

/// [`BAR`] is `vike_marketdata::Bar`'s fields, in declaration order, each read as `bar.<field>`: a field added to the
/// SDK boundary row reddens here until a Rust author is told about it.
#[test]
fn the_bar_rows_are_the_bars_fields() {
    let bar = block(include_str!("../../vike-marketdata/src/bar.rs"), "pub struct Bar {");
    let fields: Vec<&str> =
        bar.lines().filter_map(|line| line.strip_prefix("    pub ")?.split(':').next()).collect();
    let rows: Vec<&str> = BAR.iter().map(|row| row.name).collect();
    assert_eq!(rows, fields, "the Bar's fields, in order");
    for row in BAR {
        assert_eq!(row.kind, ReferenceKind::Read);
        let call = row.rust.map(|s| s.call);
        assert_eq!(call, Some(format!("bar.{}", row.name)).as_deref(), "{}", row.name);
    }
}

/// [`KNOBS`] is the reads a rule makes of its `vike_model::params::Params` and their values, both ways: every method
/// of `crates/vike-model/src/params.rs` is a row or on `NOT_A_RULES_READ`, and every row names one.
#[test]
fn the_knob_rows_are_the_params_reads() {
    let source = include_str!("../../vike-model/src/params.rs");
    let methods = declared(source, "    pub fn ");
    for row in KNOBS {
        assert_eq!(row.kind, ReferenceKind::Knob);
        assert!(methods.contains(row.name), "`{}` is no method of vike_model::params", row.name);
    }
    for method in &methods {
        assert!(
            names(KNOBS).contains(method) != NOT_A_RULES_READ.contains(method),
            "`{method}` is a method of vike_model::params: a KNOBS row or a NOT_A_RULES_READ entry, never both"
        );
    }
    for name in NOT_A_RULES_READ {
        assert!(methods.contains(name), "`{name}` is no method of vike_model::params now");
    }
}

/// [`INDICATORS`] is `vike_indicators::strategy_kit::IndicatorLine`'s methods, both ways.
#[test]
fn the_indicator_rows_are_indicator_lines_methods() {
    let kit = include_str!("../../vike-indicators/src/strategy_kit.rs");
    let methods = declared(block(kit, "impl IndicatorLine {"), "    pub fn ");
    assert_eq!(names(INDICATORS), methods, "IndicatorLine's methods");
    assert!(INDICATORS.iter().all(|row| row.kind == ReferenceKind::Indicator));
}

/// [`LOW_LEVEL`] is the `Strategy` hooks a bar strategy implements (every other one on `LOW_LEVEL_NOT_SHOWN`) and
/// EVERY order verb of `OrderBroker` (a method taking `&mut self`; its reads take `&self`), both ways.
#[test]
fn the_low_level_rows_are_the_strategy_hooks_and_the_brokers_order_verbs() {
    let source = include_str!("../../vike-model/src/strategy/mod.rs");
    let broker = block(source, "pub trait OrderBroker {");
    let verbs: BTreeSet<&str> = broker
        .split("\n    fn ")
        .skip(1)
        .filter(|signature| {
            signature.split(')').next().is_some_and(|args| args.contains("&mut self"))
        })
        .filter_map(|signature| signature.split(['(', '<']).next())
        .collect();
    assert_eq!(called(LOW_LEVEL, "broker."), verbs, "OrderBroker's order verbs");
    let hooks = declared(block(source, "pub trait Strategy<B: OrderBroker> {"), "    fn ");
    let mut shown = called(LOW_LEVEL, "fn ");
    assert!(shown.is_subset(&hooks), "a LOW_LEVEL row names no Strategy hook: {shown:?}");
    shown.extend(LOW_LEVEL_NOT_SHOWN);
    assert_eq!(shown, hooks, "every Strategy hook is a row or on LOW_LEVEL_NOT_SHOWN");
    assert_eq!(called(LOW_LEVEL, "").len(), LOW_LEVEL.len());
    assert!(LOW_LEVEL.iter().all(|row| row.kind == ReferenceKind::LowLevel && row.rhai.is_none()));
}
