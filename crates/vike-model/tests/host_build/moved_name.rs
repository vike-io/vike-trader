//! The "this name moved" hint (`vike_model::host_build::moved_name`): golden messages for the
//! source shapes a user file can take, the shapes that must draw NO hint, and the name list held against `vike_marketdata`'s root.
//!
//! ⚠ Every old-spelling SOURCE below is built from parts through [`old`]: the market-data codemod
//! rewrites the joined spelling wherever it finds it, string literals included, and a rewritten
//! input would make these tests check the new spelling twice.

use vike_model::host_build::moved_name::{
    MOVED_NAMES, ORDER_UNITS_FOR_ANSWER, REMOVED_SIZERS, RENAMED_FIELDS, RENAMED_LANGUAGE_MEMBERS,
    RENAMED_MARKETDATA_NAMES, RENAMED_METHODS, RESHAPED_ORDER_EVENTS, RESIGNED_MEMBERS,
    RULE_DEFAULTS_SIZE, current_marketdata_name, moved_name_hint, renamed_field_hint,
    renamed_language_hint, renamed_marketdata_hint, renamed_method_hint, renamed_name_hint,
    resigned_member_hint, sizing_hint, source_hints,
};

/// `vike_model` joined to `tail` by `::`, never written as one literal (the module doc says why).
fn old(tail: &str) -> String {
    format!("{}::{}", "vike_model", tail)
}

/// The golden message for ONE moved name.
const BAR_HINT: &str = "`Bar` moved from `vike_model` to `vike_marketdata`: write \
     `use vike_marketdata::Bar;`, keep the rest in `use vike_model::{…}`, and start any inline \
     path to it with `vike_marketdata::`";

#[test]
fn the_documented_strategy_line_draws_the_one_name_hint() {
    let src = format!("use {};\n\npub struct S;\n", old("{Bar, OrderBroker, Strategy}"));
    assert_eq!(moved_name_hint(&src).as_deref(), Some(BAR_HINT));
}

#[test]
fn a_single_name_use_and_an_inline_path_each_draw_it() {
    assert_eq!(moved_name_hint(&format!("use {};", old("Bar"))).as_deref(), Some(BAR_HINT));
    let inline = format!("fn f(b: &{}) -> f64 {{ b.close }}", old("Bar"));
    assert_eq!(moved_name_hint(&inline).as_deref(), Some(BAR_HINT));
    // A renamed import still names the moved item.
    assert_eq!(moved_name_hint(&format!("use {} as B;", old("Bar"))).as_deref(), Some(BAR_HINT));
    // `::` with whitespace around it, and a leading `::`, are still the same path.
    let spaced = format!("use ::{} :: Bar;", "vike_model");
    assert_eq!(moved_name_hint(&spaced).as_deref(), Some(BAR_HINT));
}

#[test]
fn nested_multi_line_groups_list_every_name_in_first_mention_order_once() {
    let src = format!(
        "use {}\n    self,\n    params::{{Params, Bar}},\n    {{TradeTick, strategy::{{Strategy}}}},\n    \
         L2Book as Book,\n    Bar,\n    TradeTick,\n}};\n\nfn g(q: {}) {{}}\n",
        old("{"),
        old("QuoteTick"),
    );
    assert_eq!(
        moved_name_hint(&src).as_deref(),
        Some(
            "`TradeTick`, `L2Book`, `Bar`, `QuoteTick` moved from `vike_model` to \
             `vike_marketdata`: write `use vike_marketdata::{TickTrade, L2Book, Bar, TickQuote};`, \
             keep the rest in `use vike_model::{…}`, and start any inline path to them with \
             `vike_marketdata::`"
        ),
        "a sub-module item (`params::{{..}}`) names nothing at the root; `self` is not a name"
    );
}

#[test]
fn functions_are_moved_names_too() {
    let src = format!(
        "let bars = {}(&ticks, 60_000);\nlet b = {}(&t);\n",
        old("consolidate_trades"),
        old("trade_tick_to_bar")
    );
    assert_eq!(
        moved_name_hint(&src).as_deref(),
        Some(
            "`consolidate_trades`, `trade_tick_to_bar` moved from `vike_model` to \
             `vike_marketdata`: write `use vike_marketdata::{consolidate_trades, \
             trade_tick_to_bar};`, keep the rest in `use vike_model::{…}`, and start any inline \
             path to them with `vike_marketdata::`"
        )
    );
}

#[test]
fn the_new_spelling_draws_no_hint() {
    let src = format!(
        "use vike_marketdata::Bar;\nuse {};\nfn f(p: &{}) {{}}\n",
        old("{OrderBroker, Strategy, params::Params}"),
        old("params::Params")
    );
    assert_eq!(moved_name_hint(&src), None);
    assert_eq!(moved_name_hint(""), None);
}

#[test]
fn comments_and_literals_supply_no_path() {
    let src = format!(
        "// use {line};\n/// see {doc}\n/* {blk} /* nested {blk} */ still {blk} */\n\
         let s = \"use {line}\";\nlet r = r#\"{line}\"#;\nlet b = b\"{line}\";\n\
         let c = '{{'; let d = '\\''; let e = 'é';\nuse {kept};\n",
        line = old("Bar"),
        doc = old("L2Book"),
        blk = old("TradeTick"),
        kept = old("{OrderBroker, Strategy}"),
    );
    assert_eq!(moved_name_hint(&src), None, "{src}");
}

#[test]
fn a_lifetime_does_not_open_a_char_literal_that_hides_the_path() {
    let src = format!("fn f<'a>(x: &'a str) -> &'a str {{ x }}\nuse {};\n", old("Bar"));
    assert_eq!(moved_name_hint(&src).as_deref(), Some(BAR_HINT));
}

#[test]
fn a_longer_identifier_or_a_glob_is_not_a_moved_name() {
    assert_eq!(moved_name_hint(&format!("use {};", old("Barrel"))), None);
    assert_eq!(moved_name_hint(&format!("use my_{};", old("Bar"))), None);
    assert_eq!(moved_name_hint(&format!("use {};", old("*"))), None, "a glob names nothing");
}

// ── the renamed-name hint (`RENAMED_NAMES`) ─────────────────────────────────────────────────────
//
// ⚠ These sources name the OLD seam names on purpose; the scripted renames leave this file alone
// (`moved_name.rs`'s module doc).

/// The golden message for the one broker interface's rename.
const HFT_HINT: &str = "`HftBroker` is now `OrderBroker` in `vike_model`: write the new name \
     wherever the file names the old one";

#[test]
fn a_renamed_name_draws_the_renamed_hint_in_first_mention_order() {
    let src = format!("use {};\npub fn build<B: HftBroker>() {{}}\n", old("{HftBroker, Strategy}"));
    assert_eq!(renamed_name_hint(&src).as_deref(), Some(HFT_HINT));
    assert_eq!(moved_name_hint(&src), None, "no market-data name moved here");
    let two = format!("use {};\nfn f(o: {}) {{}}\n", old("{TaggedOrder, Broker}"), old("Broker"));
    assert_eq!(
        renamed_name_hint(&two).as_deref(),
        Some(
            "`TaggedOrder` is now `OrderPlacement`, `Broker` is now `OrderBroker` in `vike_model`: \
             write the new name wherever the file names the old one"
        )
    );
}

/// Phase 4's spelled-out names fire per root, roots in table order: a `vike_model` root name and the
/// market maker reached through its OLD crate name (G14). Every old spelling is built from parts.
#[test]
fn a_spelled_out_name_and_the_old_maker_crate_draw_one_clause_per_root() {
    let share = concat!("share", "_qty");
    let maker = concat!("vike", "_mm");
    let rearm = concat!("rearm_", "fee", "_floor");
    let src = format!(
        "use {maker}::{{SpreadMakerPreset, reward}};\nuse {};\nfn f() {{ let _ = {maker}::{rearm}; }}\n",
        old(share)
    );
    assert_eq!(
        renamed_name_hint(&src),
        Some(format!(
            "`{share}` is now `share_quantity` in `vike_model`; `SpreadMakerPreset` is now \
             `vike_market_making::SpreadMakerPreset`, `reward` is now `vike_market_making::reward`, \
             `{rearm}` is now `vike_market_making::commission_floor_rearm` in `{maker}`: write the \
             new name wherever the file names the old one"
        ))
    );
    // the new spellings draw nothing
    let new = "use vike_market_making::SpreadMakerPreset;\nuse vike_model::share_quantity;\n";
    assert_eq!(renamed_name_hint(new), None);
}

/// The trade charge's names that moved to «commission» (owner 2026-12-25) draw the same hint: the schedule
/// type and a round-trip function at `vike_model`'s root, the maker's floor re-arm under the crate's own name.
#[test]
fn the_commission_renames_draw_the_renamed_hint() {
    let schedule = concat!("Fee", "Schedule");
    let maker = concat!("maker_round_trip", "_commission");
    let rearm = concat!("rearm_", "fee", "_floor");
    let src = format!(
        "use {};\nfn f(s: {schedule}) {{ let _ = ({maker}(s), vike_market_making::{rearm}); }}\n",
        old(&format!("{{{schedule}, {maker}}}"))
    );
    assert_eq!(
        renamed_name_hint(&src),
        Some(format!(
            "`{schedule}` is now `CommissionSchedule`, `{maker}` is now `commission_round_trip_maker` in \
             `vike_model`; `{rearm}` is now `commission_floor_rearm` in `vike_market_making`: write the new \
             name wherever the file names the old one"
        ))
    );
    let new = format!("use {};\n", old("{CommissionSchedule, commission_round_trip_maker}"));
    assert_eq!(renamed_name_hint(&new), None, "the new names draw nothing");
}

/// The order client id names the abbreviation pass spelled out (owner 2026-11-11) draw the same hint,
/// a type and a function alike.
#[test]
fn the_order_client_id_renames_draw_the_renamed_hint() {
    let src = format!(
        "use {};\nfn ok(id: &str) -> bool {{ {}(id) }}\n",
        old("{InstanceOrigin, OriginError}"),
        old("is_valid_crypto_coid")
    );
    assert_eq!(
        renamed_name_hint(&src).as_deref(),
        Some(
            "`InstanceOrigin` is now `OrderClientIdOrigin`, `OriginError` is now \
             `OrderClientIdOriginError`, `is_valid_crypto_coid` is now \
             `is_valid_crypto_order_client_id` in `vike_model`: write the new name wherever the file \
             names the old one"
        )
    );
    let new = format!("use {};\n", old("{OrderClientIdOrigin, is_valid_crypto_order_client_id}"));
    assert_eq!(renamed_name_hint(&new), None, "the new names draw nothing");
}

#[test]
fn the_new_names_draw_no_renamed_hint() {
    let src = format!("use {};\n", old("{OrderBroker, Strategy, Fill}"));
    assert_eq!(renamed_name_hint(&src), None);
    assert!(source_hints(&src).is_empty());
    // a longer identifier is not the renamed one
    assert_eq!(renamed_name_hint(&format!("use {};", old("BrokerX"))), None);
}

/// `vike_tactics` joined to `tail` by `::`, never one literal (the order-language rename rewrites a
/// joined old word wherever it finds it).
fn tactics(tail: &str) -> String {
    format!("{}::{}", "vike_tactics", tail)
}

/// An order-language row draws a clause naming its own root; a seam row and a language row in one
/// file give one clause each, in the table's order.
#[test]
fn an_old_order_language_word_draws_its_own_clause_naming_the_crate() {
    let src = format!(
        "use {};\nimpl Rule for S {{ fn header(&self) -> Header {{ Header::PLAIN }} }}\n",
        tactics("{Header, Rule, Side, Tactics}")
    );
    assert_eq!(
        renamed_name_hint(&src).as_deref(),
        Some(
            "`Header` is now `RuleDefaults`, `Side` is now `vike_model::OrderSide` in `vike_tactics`: \
             write the new name wherever the file names the old one"
        )
    );
    let both = format!("use {};\nuse {};\n", tactics("Run"), old("HftBroker"));
    assert_eq!(
        renamed_name_hint(&both).as_deref(),
        Some(
            "`HftBroker` is now `OrderBroker` in `vike_model`; `Run` is now `RuleRun` in \
             `vike_tactics`: write the new name wherever the file names the old one"
        )
    );
    // the old word through ANOTHER crate is another name, and the kept words draw nothing
    assert_eq!(renamed_name_hint(&format!("use {};", old("Side"))), None);
    assert_eq!(renamed_name_hint(&format!("use {};", tactics("{Rule, Tactics}"))), None);
}

/// A row rooted at a crate's MODULE (`vike_indicators::strategy_kit`) draws on that path only.
#[test]
fn a_module_rooted_row_draws_through_its_whole_path() {
    let kit = |tail: &str| format!("{}::{}::{}", "vike_indicators", "strategy_kit", tail);
    assert_eq!(
        renamed_name_hint(&format!("use {};\n", kit("{Candles, Line}"))).as_deref(),
        Some(
            "`Candles` is now `HeikinAshiCandles` in `vike_indicators::strategy_kit`: write the new \
             name wherever the file names the old one"
        )
    );
    assert!(renamed_name_hint(&format!("let c = {}::default();", kit("Candles"))).is_some());
    // the crate's root, or another module, is not that path
    assert_eq!(renamed_name_hint(&format!("use {}::{};", "vike_indicators", "Candles")), None);
    assert_eq!(
        renamed_name_hint(&format!("use {}::{}::{};", "vike_indicators", "frame", "Candles")),
        None
    );
}

/// Both hints, the moved one first, each its own line: what the builder appends.
#[test]
fn a_file_drawing_both_hints_gets_one_line_for_each() {
    let src = format!("use {};\n", old("{Bar, HftBroker}"));
    assert_eq!(source_hints(&src), [BAR_HINT, HFT_HINT]);
}

/// Each listed name resolves at `vike_marketdata`'s root (the `use` is the check), and the list is
/// exactly the hint's, in its order.
macro_rules! names_at_the_marketdata_root {
    ($($name:ident),+ $(,)?) => {{
        #[expect(unused_imports, reason = "the import IS the check: the name must resolve there")]
        use vike_marketdata::{$($name),+};
        [$(stringify!($name)),+]
    }};
}

#[test]
fn every_moved_name_resolves_at_the_marketdata_root() {
    let resolved = names_at_the_marketdata_root!(
        Bar,
        BarConsolidator,
        L2BookLevel,
        L2BookUpdate,
        L2BookUpdateKind,
        L2BookDeltaDecision,
        L2BookFillSimulation,
        L2Book,
        OptionKind,
        TickQuote,
        L2BookSequencePolicy,
        TickTrade,
        book_taker_price,
        consolidate_quotes,
        consolidate_trades,
        quote_tick_to_bar,
        trade_tick_to_bar,
    );
    assert_eq!(MOVED_NAMES.map(current_marketdata_name), resolved);
}

/// `vike_marketdata` joined to `tail` by `::`, built from parts like [`old`].
fn market(tail: &str) -> String {
    format!("{}::{}", "vike_marketdata", tail)
}

/// A file naming a market-data name by its OLD spelling at `vike_marketdata`'s root draws the
/// renamed hint, and a moved name's hint writes the name that root spells today.
#[test]
fn a_renamed_market_data_name_draws_its_hint_and_a_moved_one_names_the_new_spelling() {
    let src =
        format!("use {};\nfn f(t: &{}) {{}}\n", market("{QuoteTick, Bar}"), market("TradeTick"));
    assert_eq!(
        renamed_marketdata_hint(&src).as_deref(),
        Some(
            "`QuoteTick` is now `TickQuote`, `TradeTick` is now `TickTrade` in `vike_marketdata`: \
             write the new name wherever the file names the old one"
        )
    );
    assert_eq!(source_hints(&src).len(), 1, "no `vike_model` path here, so only that one line");
    assert_eq!(
        moved_name_hint(&format!("use {};", old("BookUpdate"))).as_deref(),
        Some(
            "`BookUpdate` moved from `vike_model` to `vike_marketdata`: write \
             `use vike_marketdata::L2BookUpdate;`, keep the rest in `use vike_model::{…}`, and start \
             any inline path to it with `vike_marketdata::`"
        )
    );
    assert_eq!(renamed_marketdata_hint(&format!("use {};", market("{TickQuote, Bar}"))), None);
    for (old_name, new_name) in RENAMED_MARKETDATA_NAMES {
        assert!(MOVED_NAMES.contains(&old_name), "`{old_name}` is a moved name");
        assert_eq!(current_marketdata_name(old_name), new_name);
    }
}

// ── the renamed-field hint (`RENAMED_FIELDS`) ───────────────────────────────────────────────────
//
// ⚠ The old field names are built from parts (`RENAMED_FIELDS`' own needles), never spelled.

/// The two old field names, as a file would read them.
fn old_fields() -> (&'static str, &'static str) {
    (RENAMED_FIELDS[0].0, RENAMED_FIELDS[1].0)
}

#[test]
fn a_file_that_reads_a_renamed_field_draws_the_one_line_fix() {
    let (ts, seq) = old_fields();
    let src = format!(
        "fn f(bar: &Bar, u: &BookUpdate) -> i64 {{ bar.{ts} + u.{seq} as i64 + bar.{ts} }}"
    );
    let want = format!(
        "`.{ts}` is now `.timestamp`, `.{seq}` is now `.sequence` on vike's types: write the new name wherever the file reads the old one"
    );
    assert_eq!(renamed_field_hint(&src, None).as_deref(), Some(want.as_str()));
    assert_eq!(source_hints(&src), [want]);
}

#[test]
fn a_call_a_string_a_comment_and_another_receiver_draw_no_field_hint() {
    let (ts, _) = old_fields();
    let src = format!(
        "// bar.{ts}
fn f(x: &X) {{ x.{ts}(); let s = \"bar.{ts}\"; }}"
    );
    assert_eq!(
        renamed_field_hint(&src, None),
        None,
        "a call, a comment and a string read no field"
    );
    let other = format!("fn on_bar(bar) {{ this.{ts} = 1; }}");
    assert!(renamed_field_hint(&other, None).is_some(), "every receiver, unnarrowed");
    assert_eq!(
        renamed_field_hint(&other, Some("bar")),
        None,
        "narrowed to `bar`, `this` is not it"
    );
    let read = format!("fn on_bar(bar) {{ bar.{ts} }}");
    assert!(renamed_field_hint(&read, Some("bar")).is_some(), "narrowed, `bar`'s own read");
}

/// A Rust file that still reads a fill's charge, an open lot's or a mount fact's rate by its name before the
/// commission rename draws the fix; a script's bar draws none (no script reads these types: `RENAMED_FIELDS_RHAI`).
#[test]
fn a_file_that_reads_a_fills_old_commission_field_draws_the_one_line_fix() {
    let [_, _, (charge, _), (per_unit, _), _, (static_rate, _), ..] = RENAMED_FIELDS;
    let src = format!(
        "fn paid(fill: &Fill, lot: &TradeClosedOpenLot, facts: &MountFacts) -> f64 {{ fill.{charge} + lot.{per_unit} + facts.{static_rate}.unwrap_or(0.0) }}"
    );
    let want = format!(
        "`.{charge}` is now `.commission`, `.{per_unit}` is now `.commission_per_unit`, `.{static_rate}` is now `.commission_round_trip_rate_static` on vike's types: write the new name wherever the file reads the old one"
    );
    assert_eq!(source_hints(&src), [want], "the builder prints it after rustc's text");
    let script = format!("fn on_bar(bar) {{ bar.{charge} }}");
    assert_eq!(renamed_field_hint(&script, Some("bar")), None, "no script reads a fill");
}

// ── the renamed-method hint (`RENAMED_METHODS`) ─────────────────────────────────────────────────
//
// ⚠ The old method name is `RENAMED_METHODS`' own needle, never spelled whole.

#[test]
fn a_file_that_calls_a_renamed_method_draws_the_one_line_fix_once() {
    let (old, new) = RENAMED_METHODS[0];
    let src = format!(
        "fn on_quote(b: &mut B) {{ b.{old}(\"bid\", None, Some(1.0), None); b.{old}(\"ask\", None, None, None); }}"
    );
    let want = format!(
        "`.{old}(` is now `.{new}(` on `vike_model::OrderBroker`: write the new name wherever the file calls the old one"
    );
    assert_eq!(renamed_method_hint(&src).as_deref(), Some(want.as_str()));
    assert_eq!(source_hints(&src), [want], "the builder prints it after rustc's text");
}

#[test]
fn a_field_read_a_comment_a_string_and_the_new_name_draw_no_method_hint() {
    let (old, new) = RENAMED_METHODS[0];
    let src = format!(
        "// b.{old}(\nfn f(x: &mut X) {{ let v = x.{old}; let s = \"b.{old}(\"; x.{new}(\"t\", None, None, None); }}"
    );
    assert_eq!(renamed_method_hint(&src), None, "nothing here calls the old name");
}

// ── the trading-names step's members (`RENAMED_LANGUAGE_MEMBERS`) ───────────────────────────────
//
// ⚠ Each old name is the row's own needle, never spelled whole.

/// A call of a renamed order-language method and a renamed `RuleDefaults` field in a literal draw ONE line, each row
/// once, in the order the file reaches them; a comment, a string, another type's field and the new names draw none.
#[test]
fn a_rule_on_the_old_names_draws_each_members_fix_once() {
    let [stop, _, open, _, commission, _] = RENAMED_LANGUAGE_MEMBERS.map(|(_, old, _)| old);
    let src = format!(
        "fn defaults(&self) -> RuleDefaults {{ RuleDefaults {{ {commission}: Commission::percent(0.1), ..RuleDefaults::PLAIN }} }}\n\
         fn on_bar(s: &mut Tactics<'_>) {{ s.exit(Long).{stop}(1.0); s.exit(Short).{stop}(2.0); let n = s.{open}().len(); }}"
    );
    let want = format!(
        "`{commission}` is now `commission` on `vike_tactics::RuleDefaults`, `{stop}` is now `percent_stop` on \
         `vike_tactics::TacticsExit`, `{open}` is now `open_trades` on `vike_tactics::Tactics`: write the new name \
         wherever the file names the old one"
    );
    assert_eq!(renamed_language_hint(&src).as_deref(), Some(want.as_str()));
    assert_eq!(source_hints(&src), [want], "the builder prints it after rustc's text");
    let quiet = format!(
        "// s.{stop}(1.0)\nfn f(s: &mut Tactics<'_>, f: Fill) {{ let t = \"{open}()\"; let x = f.{commission}; \
         let o = Other {{ {commission}: 1.0 }}; s.exit(Long).percent_stop(1.0); }}"
    );
    assert_eq!(renamed_language_hint(&quiet), None, "nothing here reaches an old member");
}

// ── the re-signed-member hint (`RESIGNED_MEMBERS`) ──────────────────────────────────────────────

#[test]
fn a_file_on_the_old_seam_draws_each_re_signed_members_fix_once() {
    let src = "fn on_tick_quote_reference(&mut self, b: &mut B, venue: &str, q: &TickQuote) {}\n\
               fn on_bar(&mut self, b: &mut B, bar: &Bar) { b.input_bars(\"htf\"); b.input_bars(\"htf\"); }\n\
               fn on_schedule(&mut self, b: &mut B, tag: &str) {}";
    let fix = |name: &str| RESIGNED_MEMBERS.iter().find(|(m, _)| *m == name).expect(name).1;
    let want = format!(
        "`on_tick_quote_reference` {}; `input_bars` {}; `on_schedule` {}",
        fix("on_tick_quote_reference"),
        fix("input_bars"),
        fix("on_schedule")
    );
    assert_eq!(resigned_member_hint(src).as_deref(), Some(want.as_str()));
    assert_eq!(source_hints(src), [want], "the builder prints it after rustc's text");
}

/// A test broker's `fn deny(.., reason: &str)` and a kind built with its old words (SPEC_NO_TEXT §2) draw their fixes;
/// a kind matched with `{ .. }` builds as it is and draws none.
#[test]
fn a_file_on_the_worded_order_events_draws_the_typed_fix() {
    let src = "fn deny(&mut self, s: SymbolId, l: &str, q: f64, reason: &str) -> OrderStrategyId { todo!() }\n\
               let k = OrderEventKind::Canceled { reason: \"x\".into() };\n\
               let ok = matches!(k, OrderEventKind::Rejected { .. });";
    let deny = RESIGNED_MEMBERS.iter().find(|(m, _)| *m == "deny").expect("deny").1;
    let canceled = RESHAPED_ORDER_EVENTS.iter().find(|(v, _)| *v == "Canceled").expect("row").1;
    let want = format!("`deny` {deny}; `Canceled` {canceled}");
    assert_eq!(resigned_member_hint(src).as_deref(), Some(want.as_str()));
}

#[test]
fn a_field_a_comment_a_string_and_tactics_reads_draw_no_member_hint() {
    let src = "// b.input_bars(\nfn f(t: &Tactics) { let v = x.schedules; let s = \"b.on_schedule(\"; \
               t.input(\"htf\"); t.input_whole(\"htf\"); }";
    assert_eq!(resigned_member_hint(src), None, "nothing here names a re-signed member");
}

// ── the trade-size hint (`REMOVED_SIZERS`, `RULE_DEFAULTS_SIZE`) ────────────────────────────────
//
// ⚠ The old helper names are `REMOVED_SIZERS`' own needles, never spelled whole.

/// `vike_tactics::sizing` joined to `tail` by `::`, built from parts like [`old`].
fn sizing(tail: &str) -> String {
    format!("{}::{}::{}", "vike_tactics", "sizing", tail)
}

/// The free functions through `vike_tactics::sizing` (in the order the file names them) and then the methods each
/// draw their row once, each naming its import; the new call and a kept helper (`floor_share`) draw nothing.
#[test]
fn a_file_on_the_removed_sizing_helpers_draws_each_ones_new_call_once() {
    let [(share, share_fix), (cash, cash_fix), (fraction, fraction_fix), _] = REMOVED_SIZERS;
    let src = format!(
        "use {};\nfn f(s: &TacticsSizing, p: f64) {{ let a = s.{fraction}(0.1, p); \
         let b = {share}(s, 10.0, p); let c = {cash}(s, 500.0, p); let d = s.{fraction}(0.2, p); }}\n",
        sizing(&format!("{{floor_share, {cash}, {share}}}"))
    );
    let want = format!("{cash_fix}; {share_fix}; {fraction_fix}; {ORDER_UNITS_FOR_ANSWER}");
    assert_eq!(sizing_hint(&src).as_deref(), Some(want.as_str()));
    assert_eq!(source_hints(&src), [want], "the builder prints it after rustc's text");
    let new = format!(
        "use {};\nuse vike_model::percent_of_equity;\n\
         fn f(s: &TacticsSizing, p: f64) -> f64 {{ s.order_units_for(percent_of_equity(10.0), p) }}\n",
        sizing("floor_share")
    );
    assert_eq!(sizing_hint(&new), None, "the new call and a kept helper draw nothing");
}

/// A `RuleDefaults` built or matched naming `size`, first or after another field, draws the moved size's line;
/// one that names none, with a `size` only inside another item's value, draws nothing.
#[test]
fn a_rule_defaults_naming_its_size_draws_the_size_param_line() {
    let built = "fn defaults(&self) -> RuleDefaults {\n    \
                 RuleDefaults { entries_max: 2, size: 0.5, ..RuleDefaults::PLAIN }\n}\n";
    assert_eq!(sizing_hint(built).as_deref(), Some(RULE_DEFAULTS_SIZE));
    assert_eq!(source_hints(built), [RULE_DEFAULTS_SIZE]);
    let matched = "let RuleDefaults { size, .. } = d;";
    assert_eq!(sizing_hint(matched).as_deref(), Some(RULE_DEFAULTS_SIZE));
    let kept = "fn defaults(&self) -> RuleDefaults {\n    let size = 2.0;\n    \
                RuleDefaults { commission: Commission::percent(size), ..RuleDefaults::PLAIN }\n}\n";
    assert_eq!(sizing_hint(kept), None, "no item of a `RuleDefaults` is its `size`");
}
