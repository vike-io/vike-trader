//! The frame walk on a planted workspace (two crates under a `tempfile` tree): what a path resolves to, what a
//! derive would write, and what is listed instead of guessed; then `crate::frame_tables::pin_rows` and the pure
//! halves of `crate::r5_check` on planted text.

use std::collections::BTreeSet;
use std::path::Path;

use crate::errors_table::declarations;
use crate::frame_tables::pin_rows;
use crate::frame_walk::walk_roots;
use crate::r5_check::{Finding, holes, judge, oracle, pins_left};

fn plant(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().expect("a planted file has a directory")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

/// The planted workspace: `wire_crate` (the roots) and `model_crate` (what it names through `use` lines).
fn planted() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = dir.path();
    plant(root, "crates/wire-crate/Cargo.toml", "[package]\nname = \"wire-crate\"\n");
    plant(
        root,
        "crates/wire-crate/src/lib.rs",
        r#"
pub mod proto;
mod inner { pub struct Hidden { pub note: String } }
pub use inner::Hidden;
"#,
    );
    plant(
        root,
        "crates/wire-crate/src/proto.rs",
        r#"
use std::collections::BTreeMap;
use std::path::PathBuf;
use model_crate::{Label, ids::*};
use model_crate::codes as c;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request<T> {
    pub order_label: Label,
    pub tags: BTreeMap<u32, Vec<Option<String>>>,
    #[serde(skip)]
    pub scratch: String,
    #[serde(rename = "where", with = "place_text")]
    pub place: PathBuf,
    pub payload: T,
    pub id: OrderId,
    pub count: u64,
    pub doc: serde_json::Value,
    pub code: c::RefusalPlanted,
    pub kind: c::Coded,
    pub both: c::Both,
    pub hidden: crate::Hidden,
    pub odd: Mystery,
    pub lib: some_lib::Thing,
    pub typed: model_crate::Typed,
    pub event: model_crate::events::Event,
    pub next: Option<Box<Self>>,
}

pub enum Response {
    Done,
    Said(String),
    Failed { why: &'static str, at: u32 },
    #[serde(skip)]
    Never(String),
}
"#,
    );
    plant(root, "crates/model-crate/Cargo.toml", "[package]\nname = \"model-crate\"\n");
    plant(
        root,
        "crates/model-crate/src/lib.rs",
        r#"
pub mod ids;
pub mod codes;
pub mod events;
pub type Label = Wrapped<String>;
#[serde(transparent)]
pub struct Wrapped<T>(pub T);
pub struct Typed { pub inside: String }
"#,
    );
    plant(
        root,
        "crates/model-crate/src/ids.rs",
        "pub struct OrderId(pub String);\nimpl serde::Serialize for OrderId { fn serialize(&self) {} }\n",
    );
    plant(
        root,
        "crates/model-crate/src/events.rs",
        r#"
macro_rules! events { ($($v:ident($p:ident);)+) => { pub enum Event { $($v($p),)+ } }; }
events! { Gone(Missing); Filled(Filled); }
pub struct Filled { pub venue_said: String }
"#,
    );
    plant(
        root,
        "crates/model-crate/src/codes.rs",
        r#"
vike_errors::error_enum! { pub enum RefusalPlanted with ids RefusalPlantedId { A { why: String } => "p.a": "{why}", } }
coded_enum! { pub enum Coded { One = 1 } }
coded_enum!(Both { Said = 0 });
pub enum Both { Said(String) }
"#,
    );
    dir
}

/// Each resolution rule of the module doc, and each thing the walk lists, on one root.
#[test]
fn a_root_is_walked_by_resolved_path() {
    let dir = planted();
    let root = "wire_crate::proto::Request<wire_crate::proto::Response>";
    let reach = walk_roots(dir.path(), &[root], &["Typed"]);
    let words: BTreeSet<(&str, &str)> =
        reach.words.values().map(|word| (word.site.as_str(), word.written.as_str())).collect();
    assert_eq!(
        words,
        BTreeSet::from([
            // An alias of a transparent newtype: the word is the field's own.
            ("Request.orderLabel", "Label"),
            ("Request.tags", "BTreeMap<u32, Vec<Option<String>>>"),
            ("Request.where", "PathBuf"),
            // A glob's type, with a hand `Serialize`: listed, and its inside still walked.
            ("OrderId.0", "String"),
            // The root's own generic argument.
            ("Response::Said.0", "String"),
            ("Response::Failed.why", "&'static str"),
            // A re-export at the crate root.
            ("Hidden.note", "String"),
            // An enum a `macro_rules!` body declares: the types its call names.
            ("Filled.venue_said", "String"),
            // An enum a macro call names before its own declaration: walked as the data it is.
            ("Both::Said.0", "String"),
        ]),
        "unresolved: {:?}",
        reach.unresolved
    );
    assert!(reach.words.values().all(|word| word.roots.contains(root)));
    let handed: Vec<(&str, &str)> = reach
        .words
        .values()
        .filter(|word| !word.codec.is_empty())
        .map(|word| (word.site.as_str(), word.codec.as_str()))
        .collect();
    assert_eq!(
        handed,
        [("Request.where", "place_text")],
        "a field's `serde(with)` function is named"
    );
    assert_eq!(reach.values.keys().collect::<Vec<_>>(), ["wire_crate::proto::Request.doc"]);
    assert_eq!(reach.codes.iter().collect::<Vec<_>>(), ["wire_crate::proto::Request.code"]);
    assert_eq!(
        reach
            .hand_serializers
            .iter()
            .map(|(ty, how)| (ty.as_str(), how.as_str()))
            .collect::<Vec<_>>(),
        [
            ("model_crate::codes::Both", "declared by `coded_enum!`"),
            ("model_crate::codes::Coded", "declared by `coded_enum!`"),
            ("model_crate::ids::OrderId", "a hand `impl Serialize`"),
        ]
    );
    assert_eq!(reach.stopped.iter().collect::<Vec<_>>(), ["model_crate::Typed"]);
    let unresolved: Vec<&str> = reach.unresolved.keys().map(String::as_str).collect();
    assert_eq!(
        unresolved,
        [
            "wire_crate::proto::Request.lib: some_lib::Thing",
            "wire_crate::proto::Request.odd: Mystery"
        ],
        "a name nothing gives and a library type no table holds are listed, never guessed"
    );
    assert_eq!(
        reach.types["wire_crate::proto::Response"].0, "crates/wire-crate/src/proto.rs",
        "a type's file is its module's"
    );
}

/// A pin table's rows are its `(site, reason)` pairs, whatever spells the reason.
#[test]
fn a_pin_tables_rows_are_read_from_its_source() {
    let source = r#"
const OTHER: &[(&str, &str)] = &[("X.y: text", DEBT)];
const WIRE_TEXT: &[(&str, &str)] = {
    use wire_text::{PERSON, USER};
    const OWN: &str = "its own reason";
    &[("A.b: text", USER), ("C::D.0: text", wire_text::PERSON), ("E.f key: text", OWN,)]
};
"#;
    let rows = pin_rows(source, "WIRE_TEXT").expect("the table is there");
    let rows: Vec<(&str, &str)> =
        rows.iter().map(|(site, why)| (site.as_str(), why.as_str())).collect();
    assert_eq!(rows, [("A.b: text", "USER"), ("C::D.0: text", "PERSON"), ("E.f key: text", "OWN")]);
    assert_eq!(pin_rows(source, "MISSING"), None);
    let before = source
        .replace("(\"A.b: text\", USER), ", "(\"A.b: text\", USER), (\"Gone.x: text\", USER), ");
    assert_eq!(
        pins_left(&before, source, "WIRE_TEXT"),
        ["Gone.x: text"],
        "a site that left moved bytes"
    );
    assert!(
        pins_left(source, &before, "WIRE_TEXT").is_empty(),
        "a site that joined is a new sample"
    );
}

/// The oracle's rules, in order: a positional hole, a hole that is no field, another spec, other words, a field
/// whose render is unproven, and the same bytes.
#[test]
fn the_oracle_judges_a_conversion_by_its_literal_and_its_template() {
    let source = "vike_errors::error_enum! { enum X with ids XId { \
                  A { step: u32, why: String } => \"x.a\": \"step {step}: {why:?}\", \
                  B { took: Duration } => \"x.b\": \"took {took:?}\", } }";
    let rows = declarations(source).expect("the table reads").remove(0);
    let (a, b) = (&rows[0], &rows[1]);
    assert_eq!(holes("a {x} {{no}} {y:?} {} {0}").len(), 4);
    let refused = |literal: &str| match judge("site", literal, a) {
        Finding::Refused(_, why) => why,
        other => panic!("{literal}: {other:?}"),
    };
    assert!(refused("step {}: {why:?}").contains("positional"));
    assert!(refused("step {step}: {e:?}").contains("names no field"));
    assert!(refused("step {step}: {why}").contains("is not how the template"));
    assert!(refused("at {step}: {why:?}").contains("the words moved"));
    assert_eq!(judge("site", "step {step}: {why:?}", a), Finding::Same("site".into()));
    assert!(
        matches!(judge("site", "took {took:?}", b), Finding::Unproven(_, why) if why.contains("took: Duration"))
    );
    let diff = "+++ b/crates/k/src/lib.rs\n@@ -3 +3 @@\n-    Err(format!(\"at {step}: {why:?}\"))\n\
                +    Err(X::A { step, why })\n+++ b/crates/k/src/lib_tests.rs\n@@ -1 +1 @@\n\
                -    Err(format!(\"x\"))\n+    Err(X::A { step, why })\n";
    let found = oracle(diff, &rows);
    assert!(
        matches!(found.as_slice(), [Finding::Refused(site, _)] if site.starts_with("crates/k/src/lib.rs")),
        "{found:?}"
    );
}
