//! `vike_model::host_build::entry_name` on planted files: a file's entry `rule` or `build` becomes `events`,
//! every other `rule` and `build` of the file stays (a method, another shape, a word in a comment or a string,
//! the SDK's own names), a file that exports `events` already is left whole, and a second pass finds nothing.
//! Whether the result BUILDS is the builder's lane test (`crates/vike-strategy-builder/tests/build_errors.rs`'s
//! `a_file_with_an_old_entry_name_is_refused_and_its_migration_builds`).

use vike_model::host_build::entry_name::{ENTRY_NAME, entry_edits, old_entry_name};
use vike_model::host_build::source_edits::apply_edits;

/// The file `entry_edits` turns `source` into.
fn migrated(source: &str) -> String {
    apply_edits(source, &entry_edits(source).edits)
}

/// An order-language file as the library wrote one, with every `rule` that is not its entry.
const RULE_FILE: &str = r##"//! Long when the fast average crosses up. The `rule` entry builds it.
//!
//! ```toml
//! [strategy]
//! ```

use vike_tactics::Rule;
use vike_tactics::signal::SignalRule;

struct S;

/* a block comment whose line starts at column 0:
pub fn rule(_params: &Params) {}
*/
const TEXT: &str = r#"
pub fn rule(_params: &Params) {}
"#;

pub fn rule(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(S))
}

impl S {
    fn rule(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        self.rule(strategy, bar);
    }

    pub fn rule(&self) {}
}
"##;

/// A `Strategy` file as the library wrote one, with every `build` that is not its entry.
const BUILD_FILE: &str = r#"//! See `build.rs`; `refuse` refuses this table before `build` runs.
use vike_model::{OrderBroker, Strategy};

pub fn build<B: OrderBroker + 'static>(params: &Params) -> Box<dyn Strategy<B> + Send> {
    let entry = ::vike_rust_strategy::guest::build_entry;
    let script = "build.rs";
    Box::new(Maker::new(params))
}

fn build(bag: &Bag) -> Maker {
    Maker::default()
}
"#;

#[test]
fn a_rule_entry_becomes_events_and_no_other_rule_moves() {
    let moved = migrated(RULE_FILE);
    assert_eq!(
        moved,
        RULE_FILE.replacen(
            "\npub fn rule(_params: &Params) ->",
            "\npub fn events(_params: &Params) ->",
            1
        )
    );
    assert_eq!(moved.matches(ENTRY_NAME).count(), 1, "one edit, the entry's: {moved}");
    assert_eq!(old_entry_name(RULE_FILE), Some("rule"));
}

#[test]
fn a_build_entry_becomes_events_and_no_other_build_moves() {
    let moved = migrated(BUILD_FILE);
    assert_eq!(moved, BUILD_FILE.replacen("pub fn build<B:", "pub fn events<B:", 1));
    assert_eq!(moved.matches(ENTRY_NAME).count(), 1, "one edit, the entry's: {moved}");
    assert_eq!(old_entry_name(BUILD_FILE), Some("build"));
}

#[test]
fn a_second_pass_finds_nothing() {
    for file in [RULE_FILE, BUILD_FILE] {
        let moved = migrated(file);
        assert!(entry_edits(&moved).edits.is_empty(), "{moved}");
        assert_eq!(old_entry_name(&moved), None);
        assert_eq!(migrated(&moved), moved);
    }
}

/// A file that exports `events` keeps a top-level `rule` or `build` of its own: it is no entry.
#[test]
fn a_file_that_exports_events_keeps_its_own_rule_and_build() {
    for file in [
        "pub fn events(_p: &Params) {}\npub fn rule(_p: &Params) {}\n",
        "pub fn events<B>(_p: &Params) {}\npub fn build<T>(_t: T) {}\n",
    ] {
        assert!(entry_edits(file).edits.is_empty(), "{file}");
        assert_eq!(old_entry_name(file), None, "{file}");
    }
}

/// What is no entry: another shape of either name, the SDK's names, a longer name, an indented item.
#[test]
fn a_rule_or_build_that_is_no_entry_is_left() {
    for file in [
        "pub fn build(_p: &Params) {}\n",
        "pub fn rule<'a>(_p: &'a Params) {}\n",
        "pub fn ruler(_p: &Params) {}\npub fn builder<B>() {}\n",
        "use vike_tactics::Rule;\nfn rule(_p: &Params) {}\nfn build<B>() {}\n",
        "mod inner {\n    pub fn rule(_p: &Params) {}\n    pub fn build<B>() {}\n}\n",
        "// pub fn rule(\n/// pub fn build<\n",
        "",
    ] {
        assert!(entry_edits(file).edits.is_empty(), "{file}");
        assert_eq!(old_entry_name(file), None, "{file}");
    }
}
