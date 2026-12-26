//! `vike_model::host_build::source_edits` on planted files: a rename, a removed item with a
//! replacement, a removed item with none, a no-op, and the pre-SDK tables as data; then the same for
//! a `.rhai` script, with its idempotence rule.
//!
//! ⚠ The SDK-table cases use invented names, so no codemod can rewrite them. The pre-SDK case builds
//! its old spelling from parts (`crates/vike-model/src/host_build/moved_name.rs`'s module doc says why).

use vike_model::host_build::moved_name::{RENAMED_LANGUAGE_MEMBERS, commission_hint};
use vike_model::host_build::source_edits::{
    RhaiRename, SdkRename, apply_edits, builtin_renames, builtin_rhai_renames, rhai_edits,
    source_edits,
};

/// A row of any kind but `field`, whose edits its path alone decides.
fn row(old: &str, new: Option<&str>, hint: Option<&str>) -> SdkRename {
    SdkRename {
        kind: "fn".into(),
        old: old.into(),
        new: new.map(Into::into),
        hint: hint.map(Into::into),
    }
}

/// A `field` row, renamed: its edits follow its old name's words too (the module doc).
fn field(old: &str, new: &str) -> SdkRename {
    SdkRename { kind: "field".into(), ..row(old, Some(new), None) }
}

/// The file `renames` turns `source` into.
fn migrated(source: &str, renames: &[SdkRename]) -> String {
    apply_edits(source, &source_edits(source, renames).edits)
}

#[test]
fn a_rename_edits_the_paths_the_group_item_and_every_bare_use_and_nothing_else() {
    let table = [row("vike_indicators::OldMean", Some("vike_indicators::NewMean"), None)];
    let source = "use vike_indicators::OldMean;\n\
                  use vike_indicators::{Other, OldMean as Mean};\n\
                  // OldMean in a comment stays\n\
                  fn f(m: &OldMean) -> f64 {\n\
                  \x20   let s = \"OldMean\";\n\
                  \x20   m.OldMean + other::OldMean + vike_indicators::OldMean::DEFAULT + Mean::ZERO\n\
                  }\n";
    let expected = "use vike_indicators::NewMean;\n\
                    use vike_indicators::{Other, NewMean as Mean};\n\
                    // OldMean in a comment stays\n\
                    fn f(m: &NewMean) -> f64 {\n\
                    \x20   let s = \"OldMean\";\n\
                    \x20   m.OldMean + other::OldMean + vike_indicators::NewMean::DEFAULT + Mean::ZERO\n\
                    }\n";
    assert_eq!(migrated(source, &table), expected);
    let found = source_edits(source, &table);
    assert!(found.hints.is_empty(), "{:?}", found.hints);
    assert!(
        found
            .edits
            .iter()
            .all(|e| e.hint == "`vike_indicators::OldMean` is now `vike_indicators::NewMean`"),
        "{:?}",
        found.edits
    );
}

#[test]
fn a_removed_item_with_a_replacement_moves_the_path_and_renames_the_bare_uses() {
    let table = [row(
        "vike_tactics::GoneSizer",
        Some("vike_model::QuantitySizer"),
        Some("`GoneSizer` is gone: `vike_model::QuantitySizer` replaces it"),
    )];
    let source = "use vike_tactics::GoneSizer;\nfn s() -> GoneSizer { GoneSizer::default() }\n";
    assert_eq!(
        migrated(source, &table),
        "use vike_model::QuantitySizer;\nfn s() -> QuantitySizer { QuantitySizer::default() }\n"
    );
    let found = source_edits(source, &table);
    assert_eq!(found.edits.len(), 3);
    assert_eq!(found.edits[0].hint, "`GoneSizer` is gone: `vike_model::QuantitySizer` replaces it");

    // In a group whose other names stay, the root cannot move: a hint, and the file untouched.
    let grouped = "use vike_tactics::{GoneSizer, RuleRun};\nfn s() -> GoneSizer { todo!() }\n";
    let found = source_edits(grouped, &table);
    assert!(found.edits.is_empty(), "{:?}", found.edits);
    assert_eq!(
        found.hints,
        [
            "`GoneSizer` is gone: `vike_model::QuantitySizer` replaces it: move `GoneSizer` out of its \
          `use vike_tactics::{…}` group into `use vike_model::QuantitySizer;`"
        ]
    );
}

#[test]
fn a_removed_item_with_no_replacement_is_a_hint_and_no_edit() {
    let table =
        [row("vike_tactics::Retired", None, Some("`Retired` is gone: write the rule by hand"))];
    let source = "use vike_tactics::Retired;\n";
    let found = source_edits(source, &table);
    assert!(found.edits.is_empty());
    assert_eq!(found.hints, ["`Retired` is gone: write the rule by hand"]);
}

/// **A renamed member of a type or trait is reached by no whole path**: its method calls and its
/// `Type::name` take the new name; a field read, another type's member and a comment do not; and a
/// file that defines a `fn` of that name of its own is left to its build.
#[test]
fn a_renamed_member_edits_its_method_calls_and_its_type_path() {
    let table = [row(
        "vike_tactics::orders::Pager::old_verb",
        Some("vike_tactics::orders::Pager::new_verb"),
        None,
    )];
    let source = "fn f<P: Pager>(p: &mut P) {\n    p.old_verb(1); // p.old_verb(1)\n    \
                  Pager::old_verb(p, 2);\n    let _ = p.old_verb;\n    Other::old_verb(p);\n}\n";
    let expected = "fn f<P: Pager>(p: &mut P) {\n    p.new_verb(1); // p.old_verb(1)\n    \
                    Pager::new_verb(p, 2);\n    let _ = p.old_verb;\n    Other::old_verb(p);\n}\n";
    assert_eq!(migrated(source, &table), expected);
    let own = format!("{source}fn old_verb() {{}}\n");
    assert_eq!(migrated(&own, &table), own, "its own `old_verb` is the file's to judge");
}

/// A renamed trait member the file IMPLEMENTS (a strategy's hook) is renamed where the file's `impl … Trait … for`
/// defines it, and its calls with it; a `fn` of that name outside such an impl is the file's own and stays.
#[test]
fn a_renamed_trait_member_renames_the_files_impl_of_it_and_its_calls() {
    let table = [row(
        "vike_tactics::hooks::Hooked::old_hook",
        Some("vike_tactics::hooks::Hooked::new_hook"),
        None,
    )];
    let source = "impl<B: Broker> vike_tactics::Hooked<B> for S {\n    fn old_hook(&mut self, b: &mut B) {\n        \
                  self.inner.old_hook(b);\n    }\n}\n";
    let expected = "impl<B: Broker> vike_tactics::Hooked<B> for S {\n    fn new_hook(&mut self, b: &mut B) {\n        \
                    self.inner.new_hook(b);\n    }\n}\n";
    assert_eq!(migrated(source, &table), expected);
    let own = "impl Other for S {\n    fn old_hook(&self) {}\n}\n";
    let half = "impl<B: Broker> vike_tactics::Hooked<B> for S {\n    fn new_hook(&mut self, b: &mut B) {\n        \
                self.inner.old_hook(b);\n    }\n}\n";
    assert_eq!(
        migrated(&format!("{source}{own}"), &table),
        format!("{half}{own}"),
        "the impl follows the trait; a call is the file's to judge beside its own `old_hook`"
    );
}

/// A renamed one-word FIELD of a type is edited where a `Type { … }` literal or pattern names it, a shorthand keeping
/// the local it reads or binds (`new: old`); a field read, another type's field, a value's own tokens and `..base` are
/// not.
#[test]
fn a_renamed_field_edits_its_literals_and_patterns() {
    let table = [field("vike_tactics::header::Knobs::cap", "vike_tactics::header::Knobs::ceiling")];
    let source = "fn d() -> Knobs {\n    Knobs { cap: 2, size: f(1, cap), ..Knobs::PLAIN }\n}\n\
                  fn r(k: Knobs, cap: usize) -> usize {\n    let Knobs { cap, .. } = k;\n    \
                  let o = Other { cap: 1 };\n    k.cap + Knobs { cap }.cap\n}\n";
    let expected = "fn d() -> Knobs {\n    Knobs { ceiling: 2, size: f(1, cap), ..Knobs::PLAIN }\n}\n\
                    fn r(k: Knobs, cap: usize) -> usize {\n    let Knobs { ceiling: cap, .. } = k;\n    \
                    let o = Other { cap: 1 };\n    k.cap + Knobs { ceiling: cap }.cap\n}\n";
    assert_eq!(migrated(source, &table), expected);
}

/// **A `field` row whose old name is several words renames it wherever the file's CODE writes it** (the module doc): a
/// read off vike's type, and the file's OWN struct of that name mirroring it (its definition, literal, pattern and reads,
/// the locals a shorthand binds with them), so the file stays one name. ⚠ Real names, each old one built from parts.
#[test]
fn a_several_word_field_is_renamed_in_its_reads_and_in_the_files_own_mirror_of_it() {
    let (old, new) =
        (concat!("static_round_trip", "_fee_rate"), "commission_round_trip_rate_static");
    let path = |leaf: &str| format!("vike_model::params::MountFacts::{leaf}");
    let table = [field(&path(old), &path(new))];
    let read = |leaf: &str| {
        format!(
            "fn rate(facts: &vike_model::params::MountFacts) -> f64 {{\n    \
             facts.{leaf}.unwrap_or(0.0)\n}}\n"
        )
    };
    assert_eq!(migrated(&read(old), &table), read(new), "a read off vike's type");
    let mirror = |leaf: &str| {
        format!(
            "struct MountFacts {{\n    pub {leaf}: Option<f64>,\n}}\n\
             fn mirror(facts: &vike_model::params::MountFacts) -> MountFacts {{\n    \
             let own = MountFacts {{ {leaf}: facts.{leaf} }};\n    \
             let MountFacts {{ {leaf} }} = own;\n    \
             MountFacts {{ {leaf} }}\n}}\n"
        )
    };
    assert_eq!(
        migrated(&mirror(old), &table),
        mirror(new),
        "the definition, the literal, the reads and the shorthand's local, all one name"
    );
}

/// A `field` row of ONE word (`Fill`'s charge) keeps the literal-and-pattern rule: a read off any value is the build's
/// to name, the word being too common to rename everywhere.
#[test]
fn a_one_word_field_is_renamed_only_in_its_types_literal_or_pattern() {
    let old = concat!("fe", "e");
    let path = |leaf: &str| format!("vike_model::money::position::Fill::{leaf}");
    let table = [field(&path(old), &path("commission"))];
    let source = |pattern: &str| {
        format!(
            "fn paid(fill: &Fill, own: &Own) -> f64 {{\n    \
             let Fill {{ {pattern}, .. }} = fill;\n    \
             {old} + fill.{old} + own.{old}\n}}\n"
        )
    };
    assert_eq!(migrated(&source(old), &table), source(&format!("commission: {old}")));
}

/// A several-word `field` row edits CODE only: a string literal and a comment keep the old word, and a longer name
/// holding it as a part (`static_` + it) is another word.
#[test]
fn a_several_word_field_leaves_literals_comments_and_longer_names_alone() {
    let old = concat!("round_trip", "_fee_rate");
    let longer = concat!("static_round_trip", "_fee_rate");
    let path =
        |leaf: &str| format!("vike_model::strategy::maker_params::as_params::AsParams::{leaf}");
    let table = [field(&path(old), &path("commission_round_trip_rate"))];
    let source = |leaf: &str| {
        format!(
            "// the {old} knob\n\
             fn knob(p: &AsParams, f: &Facts) -> (Option<f64>, Option<f64>, &'static str) {{\n    \
             (p.{leaf}, f.{longer}, \"{old}\")\n}}\n"
        )
    };
    assert_eq!(migrated(&source(old), &table), source("commission_round_trip_rate"));
}

/// **The step into the SDK cut after sdk-22 moves a file of every old commission name** (a trade's charge named
/// «commission», the owner's «yes» of 2026-12-25). The rows are that step's own: what `xtask sdk-report --renames`
/// pairs from sdk-22 (the schedule type, the two round-trip functions, the strategy's hook) and
/// `xtask/src/sdk/report.rs`'s `DECLARED_RENAMES` into 23 (the maker's floor re-arm, the preset's floor switch, its
/// state's refusal read and the seven fields). A READ of a several-word field (`facts.<old>`) moves with the rest; one
/// of the fill's one-word field (`fill.<old>`) is no edit (the module doc): the step's build names its line.
///
/// ⚠ Unlike the cases above these are REAL names, so every old word is derived from its new one (`old_of`), never
/// spelled: the scripted rename rewrites a spelled one, and the test would then move nothing.
#[test]
fn the_commission_names_step_moves_a_file_of_every_old_name() {
    const NOW: &str = "use vike_model::params::MountFacts;\n\
        use vike_model::{CommissionSchedule, Fill, Strategy, commission_round_trip_maker};\n\
        use vike_portfolio::sizing::PositionSizerPercentEquity;\n\
        struct S;\n\
        impl<B: vike_model::OrderBroker> Strategy<B> for S {\n\
        \x20   fn commission_stated(&self) -> Option<CommissionSchedule> {\n\
        \x20       None\n\
        \x20   }\n\
        }\n\
        fn f(s: CommissionSchedule, fill: &Fill, facts: &MountFacts, lot: &vike_model::TradeClosedOpenLot) -> f64 {\n\
        \x20   let Fill { commission: paid, .. } = fill;\n\
        \x20   let MountFacts { commission_round_trip_rate_static: a, commission_round_trip_rate_account: b, .. } = facts;\n\
        \x20   let vike_model::TradeClosedOpenLot { commission_per_unit: unit, .. } = lot;\n\
        \x20   let sizer = PositionSizerPercentEquity { commission_per_unit: 0.0, commission_per_order: 0.0, ..d() };\n\
        \x20   let tuned = vike_model::AsParams { commission_round_trip_rate: *a, ..d() };\n\
        \x20   let _ = (b, unit, sizer, tuned.commission_round_trip_rate, facts.commission_round_trip_rate_static, vike_market_making::commission_floor_rearm);\n\
        \x20   paid + commission_round_trip_maker(s).unwrap_or(0.0) + vike_model::commission_round_trip_xemm(s, s).unwrap_or(0.0)\n\
        }\n\
        fn refusing(state: &vike_market_making::AsState) -> bool {\n\
        \x20   state.is_commission_floor_refusing()\n\
        }\n\
        fn arms(preset: vike_market_making::SpreadMakerPreset) -> bool {\n\
        \x20   preset.commission_floor_arms()\n\
        }\n";
    let old_field = concat!("fe", "e");
    let leaves: [(&str, &str); 12] = [
        ("CommissionSchedule", concat!("Fee", "Schedule")),
        ("commission_round_trip_maker", concat!("maker_round_trip", "_commission")),
        ("commission_round_trip_xemm", concat!("xemm_round_trip", "_commission")),
        ("commission_stated", concat!("stated", "_fee")),
        ("commission_floor_rearm", concat!("rearm_", "fee", "_floor")),
        ("commission_floor_arms", concat!("arms_fee", "_floor")),
        ("commission_round_trip_rate_static", concat!("static_round_trip", "_fee_rate")),
        ("commission_round_trip_rate_account", concat!("account_round_trip", "_fee_rate")),
        ("commission_round_trip_rate", concat!("round_trip", "_fee_rate")),
        ("commission_per_unit", concat!("fee", "_per_unit")),
        ("commission_per_order", concat!("fee", "_per_order")),
        ("is_commission_floor_refusing", concat!("is_fee", "_floor_refusing")),
    ];
    // `text` as SDK 22 spelled it: the fill's bare field first, then each leaf (no old word holds a later new one)
    let old_of = |text: &str| {
        let text = text.replace("Fill { commission:", &format!("Fill {{ {old_field}:"));
        leaves.iter().fold(text, |text, (new, old)| text.replace(new, old))
    };
    let renamed = |path: &str| row(&old_of(path), Some(path), None);
    let field_renamed = |path: &str| field(&old_of(path), path);
    let table = [
        renamed("vike_model::money::commissions::CommissionSchedule"),
        renamed("vike_model::CommissionSchedule"),
        renamed("vike_model::money::commissions::commission_round_trip_maker"),
        renamed("vike_model::commission_round_trip_maker"),
        renamed("vike_model::money::commissions::commission_round_trip_xemm"),
        renamed("vike_model::commission_round_trip_xemm"),
        renamed("vike_model::strategy::Strategy::commission_stated"),
        renamed("vike_market_making::commission_floor_rearm"),
        renamed("vike_market_making::preset::SpreadMakerPreset::commission_floor_arms"),
        renamed("vike_market_making::avellaneda::AsState::is_commission_floor_refusing"),
        field(
            &format!("vike_model::money::position::Fill::{old_field}"),
            "vike_model::money::position::Fill::commission",
        ),
        field_renamed("vike_model::money::trade_closed::TradeClosedOpenLot::commission_per_unit"),
        field_renamed("vike_model::params::MountFacts::commission_round_trip_rate_static"),
        field_renamed("vike_model::params::MountFacts::commission_round_trip_rate_account"),
        field_renamed(
            "vike_model::strategy::maker_params::as_params::AsParams::commission_round_trip_rate",
        ),
        field_renamed("vike_portfolio::sizing::PositionSizerPercentEquity::commission_per_unit"),
        field_renamed("vike_portfolio::sizing::PositionSizerPercentEquity::commission_per_order"),
    ];
    let before = old_of(NOW);
    for (new, old) in leaves {
        assert!(
            before.contains(old) && !before.contains(new),
            "the SDK 22 file spells `{new}` its old way"
        );
    }
    assert_eq!(migrated(&before, &table), NOW);
    assert_eq!(migrated(NOW, &table), NOW, "a file already on the new names is left alone");
    let read = format!("fn g(fill: &Fill) -> f64 {{\n    fill.{old_field}\n}}\n");
    assert_eq!(migrated(&read, &table), read, "a field read is the build's to name, never an edit");
}

#[test]
fn a_file_that_reaches_no_row_draws_nothing_and_comes_back_byte_identical() {
    let table = [
        row("vike_indicators::OldMean", Some("vike_indicators::NewMean"), None),
        row("vike_tactics::Retired", None, None),
    ];
    // Every mention is a comment, a literal, a field, another root's item or a glob.
    let source = "//! OldMean\nuse vike_indicators::*;\nuse other::OldMean;\n\
                  fn f(x: X) -> &str { let _ = x.Retired; \"vike_tactics::Retired\" }\n";
    let found = source_edits(source, &table);
    assert!(found.edits.is_empty(), "{:?}", found.edits);
    assert!(found.hints.is_empty(), "{:?}", found.hints);
    assert_eq!(migrated(source, &table), source);
    // An empty table changes nothing either.
    assert_eq!(migrated(source, &[]), source);
}

#[test]
fn the_pre_sdk_tables_ride_as_data() {
    let rows = builtin_renames();
    let moved = format!("use {}::{};\nfn f(b: &Bar) {{}}\n", "vike_model", "Bar");
    assert_eq!(migrated(&moved, &rows), "use vike_marketdata::Bar;\nfn f(b: &Bar) {}\n");
    // The order language's old commission is a hint only, in `commission_hint`'s own words.
    let cost = format!("use {}::{};\n", "vike_tactics", "Commission");
    let found = source_edits(&cost, &rows);
    assert!(found.edits.is_empty(), "{:?}", found.edits);
    assert_eq!(found.hints, [commission_hint(&cost).expect("the hint draws")]);
    // The trading-names step's members (each old name its row's own needle, never spelled whole).
    let [stop, take, open, avg, commission, cap] = RENAMED_LANGUAGE_MEMBERS.map(|(_, old, _)| old);
    let rule = format!(
        "fn defaults(&self) -> RuleDefaults {{\n    RuleDefaults {{ {commission}: Commission::percent(0.1), {cap}: 2, \
         ..RuleDefaults::PLAIN }}\n}}\nfn on_bar(s: &mut Tactics<'_>) {{\n    s.exit(Long).{stop}(1.0).{take}(2.0);\n    \
         let n = s.{open}().len() as f64 * s.{avg}();\n}}\n"
    );
    let want = "fn defaults(&self) -> RuleDefaults {\n    RuleDefaults { commission: Commission::percent(0.1), \
                entries_max: 2, ..RuleDefaults::PLAIN }\n}\nfn on_bar(s: &mut Tactics<'_>) {\n    \
                s.exit(Long).percent_stop(1.0).percent_take(2.0);\n    \
                let n = s.open_trades().len() as f64 * s.avg_entry_price();\n}\n";
    assert_eq!(migrated(&rule, &rows), want);
}

// ================================ a `.rhai` script (`rhai_edits`) ================================

fn rhai_row(kind: &str, old: &str, new: Option<&str>) -> RhaiRename {
    RhaiRename { kind: kind.into(), old: old.into(), new: new.map(Into::into) }
}

/// The script `rows` turn `source` into, `bound` being the names this vike binds.
fn rhai_migrated(source: &str, rows: &[RhaiRename], bound: &[&str]) -> String {
    apply_edits(source, &rhai_edits(source, rows, &|name| bound.contains(&name)).edits)
}

#[test]
fn a_rhai_function_and_an_indicator_are_edited_and_no_comment_or_string_is() {
    let rows = [
        rhai_row("fn", "old_signal", Some("new_signal")),
        rhai_row("indicator", "oldosc", Some("new_osc")),
    ];
    let source = "// old_signal()\nlet a = old_signal(1) + x.old_signal(2);\n\
                  let d = oldosc(3) + oldosc_k(3) + oldoscillate(3);\nlet e = \"old_signal(1)\" + `old_signal`;\n";
    assert_eq!(
        rhai_migrated(source, &rows, &[]),
        "// old_signal()\nlet a = new_signal(1) + x.new_signal(2);\n\
         let d = new_osc(3) + new_osc_k(3) + oldoscillate(3);\nlet e = \"old_signal(1)\" + `old_signal`;\n"
    );
}

/// **A property or a type is a hint, never an edit**: no list says whether this vike still has one,
/// so the script's own map field (`state.size`), range (`0..size`) or variable of that name would be
/// rewritten with it. Each place is named by its line.
#[test]
fn a_rhai_property_or_type_row_is_a_hint_per_line_and_the_script_is_untouched() {
    let rows = [rhai_row("get", "size", Some("quantity")), rhai_row("type", "OldSide", None)];
    let source = "let state = #{ size: 1 };\nlet a = state.size;\nfor i in 0..size {}\nlet c = OldSide::Long;\n";
    let found = rhai_edits(source, &rows, &|_| false);
    assert!(found.edits.is_empty(), "{:?}", found.edits);
    assert_eq!(
        found.hints,
        [
            "line 2: `size` (a get) is now `quantity` in this vike: rewrite it by hand where it is \
             vike's, not where it is the script's own",
            "line 3: `size` (a get) is now `quantity` in this vike: rewrite it by hand where it is \
             vike's, not where it is the script's own",
            "line 4: `OldSide` (a type) is gone in this vike: rewrite it by hand where it is vike's, \
             not where it is the script's own",
        ]
    );
}

/// **The idempotence rule**: an old name is rewritten only while it resolves to nothing, so a name
/// the engine binds, or one the script defines, is left alone, and a second pass finds nothing.
#[test]
fn a_rhai_name_that_still_resolves_is_left_alone_and_a_second_pass_changes_nothing() {
    let rows = [
        rhai_row("fn", "old_signal", Some("new_signal")),
        rhai_row("fn", "close", Some("flatten")),
    ];
    let source = "let a = old_signal(1) + close();\n";
    let once = rhai_migrated(source, &rows, &["close"]);
    assert_eq!(once, "let a = new_signal(1) + close();\n");
    assert_eq!(rhai_migrated(&once, &rows, &["close"]), once, "a second pass changes nothing");
    let defines = "fn old_signal(x) { x }\nlet a = old_signal(1);\n";
    assert_eq!(rhai_migrated(defines, &rows, &[]), defines, "the script's own function stays");
}

#[test]
fn a_removed_rhai_name_with_no_replacement_is_a_hint_and_no_edit() {
    let rows = [rhai_row("fn", "retired_fn", None)];
    let found = rhai_edits("retired_fn(1);\n", &rows, &|_| false);
    assert!(found.edits.is_empty());
    assert_eq!(found.hints, ["`retired_fn` is gone in this vike: rewrite what calls it by hand"]);
}

/// The pre-SDK Rhai rows are the renamed FIELDS, read as properties; the old spelling is built from
/// parts (the scripted rename rewrites it wherever it is whole).
#[test]
fn the_pre_sdk_rhai_rows_are_the_renamed_fields_as_hints() {
    let old = concat!("t", "s");
    let source = format!("let t = bar.{old};\n");
    let found = rhai_edits(&source, &builtin_rhai_renames(), &|_| false);
    assert!(found.edits.is_empty(), "{:?}", found.edits);
    assert_eq!(found.hints.len(), 1, "{:?}", found.hints);
    assert!(found.hints[0].starts_with("line 1: `") && found.hints[0].contains("`timestamp`"));
}
