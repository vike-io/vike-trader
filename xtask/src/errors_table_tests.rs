//! The declaration reader on planted sources: the macro's grammar in full (attributes, a restricted visibility,
//! generic and borrowed field types, `carries`, raw and escaped literals), what it must NOT read (comments, strings,
//! the macro's own definition), the id's number, the two refusals of [`crate::errors_table::rows`], and the refusal
//! catalog's rows ([`crate::errors_table::render_catalog`]).

use serde_json::{Value, json};

use crate::errors_table::{CATALOG_PATH, declarations, id_of, literal, render_catalog, rows};

const PLANTED: &str = r####"
// vike_errors::error_enum! { this comment is not a table }
/* nor /* this nested */ one: error_enum! { } */
const NOT_A_TABLE: &str = "error_enum! { a string }";
macro_rules! error_enum { ($($t:tt)*) => { $crate::error_enum!(@shown x) }; }
fn lifetimes<'a>(x: &'a str) -> char { let _ = '\''; let _ = '\u{7f}'; 'x' }

vike_errors::error_enum! {
    /// A doc.
    #[derive(Debug, Clone)]
    pub(crate) enum PlantedRefusal with ids PlantedRefusalId {
        /// A unit variant.
        Empty => "planted.empty": "nothing {{here}}",
        #[allow(dead_code)]
        Generic { pairs: Vec<(u32, String)>, name: &'static str, f: fn(u8) -> u8, }
            => "planted.generic": r#"pairs "{pairs:?}" of {name}"#,
        Forwarded { why: CarriedRefusal } => carries why, "planted.forwarded":
            "cannot: \
             {why}\t\"end\"",
    }
}
"####;

#[test]
fn a_table_reads_as_its_ids_templates_and_fields() {
    let tables = declarations(PLANTED).expect("the planted source reads");
    assert_eq!(tables.len(), 1, "comments, strings and the definition are no table");
    let ids: Vec<(&str, &str, Vec<&str>, Option<usize>)> = tables[0]
        .iter()
        .map(|row| {
            (
                row.word.as_str(),
                row.template.as_str(),
                row.params.iter().map(String::as_str).collect(),
                row.carries,
            )
        })
        .collect();
    assert_eq!(
        ids,
        [
            ("planted.empty", "nothing {{here}}", vec![], None),
            ("planted.generic", r#"pairs "{pairs:?}" of {name}"#, vec!["pairs", "name", "f"], None),
            ("planted.forwarded", "cannot: {why}\t\"end\"", vec!["why"], Some(0)),
        ]
    );
}

#[test]
fn a_declaration_it_cannot_follow_is_an_error() {
    let broken =
        "vike_errors::error_enum! { pub enum X with ids XId { A => \"x.a\" \"no colon\", } }";
    assert!(declarations(broken).is_err());
}

/// The `carries` column is the marked field's position among the params, through an `outcome` marker after it; a
/// marker naming no field of its variant is refused, never a row that carries nothing.
#[test]
fn a_carries_marker_is_its_fields_position() {
    let table = |marker: &str| {
        format!(
            "vike_errors::error_enum! {{ enum X with ids XId {{ \
             A {{ step: u32, inner: Y }} => carries {marker}, outcome NotNow, \"x.a\": \"{{step}} {{inner}}\", }} }}"
        )
    };
    let tables = declarations(&table("inner")).expect("the marked table reads");
    assert_eq!(tables[0][0].carries, Some(1));
    assert_eq!(tables[0][0].outcome.as_deref(), Some("NotNow"));
    let refused = declarations(&table("other")).expect_err("a marker naming no field");
    assert!(refused.contains("`carries other` names no field"), "{refused}");
    assert!(!tables[0][0].retired);
}

/// `#[retired]` sits first after the arrow, before the other markers, and is the row's `retired` column; any other
/// word in its brackets is refused.
#[test]
fn a_retired_marker_is_read_first_after_the_arrow() {
    let table = |marker: &str| {
        format!(
            "vike_errors::error_enum! {{ enum X with ids XId {{ \
             A {{ inner: Y }} => #[{marker}] carries inner, outcome NotNow, \"x.a\": \"{{inner}}\", \
             B => \"x.b\": \"b\", }} }}"
        )
    };
    let tables = declarations(&table("retired")).expect("the marked table reads");
    assert!(tables[0][0].retired);
    assert_eq!(tables[0][0].carries, Some(0));
    assert_eq!(tables[0][0].outcome.as_deref(), Some("NotNow"));
    assert!(!tables[0][1].retired);
    let refused = declarations(&table("gone")).expect_err("a marker that is no marker");
    assert!(refused.contains("want `#[retired]`"), "{refused}");
}

/// The number is FNV-1a 64 of the word (`vike_utility::fnv`'s frozen basis and prime).
#[test]
fn an_ids_number_is_the_fnv_of_its_word() {
    assert_eq!(id_of(""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(id_of("a"), 0xaf63_dc4c_8601_ec8c);
}

#[test]
fn a_literal_escapes_what_rust_needs_and_nothing_else() {
    assert_eq!(literal("a \"b\" \\ c\n—"), r#""a \"b\" \\ c\n—""#);
}

#[test]
fn an_id_declared_twice_is_refused() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let dir = root.path().join("crates/a/src");
    std::fs::create_dir_all(&dir).expect("the planted crate");
    let table = |name: &str| {
        format!(
            "vike_errors::error_enum! {{ enum {name} with ids {name}Id {{ A => \"same.id\": \"x\", }} }}"
        )
    };
    std::fs::write(dir.join("one.rs"), table("One")).expect("one");
    std::fs::write(dir.join("two.rs"), table("Two")).expect("two");
    // A test file is not walked: alone, its copy would not be a second declaration.
    std::fs::write(dir.join("one_tests.rs"), table("Three")).expect("three");
    let refused = rows(root.path()).expect_err("an id declared twice");
    assert!(refused.contains("same.id") && refused.contains("declared twice"), "{refused}");
    std::fs::remove_file(dir.join("two.rs")).expect("two goes");
    let (rows, tables) = rows(root.path()).expect("one declaration");
    assert_eq!((rows.len(), tables), (1, 1));
    assert_eq!(rows[0].file, "crates/a/src/one.rs");
}

/// The catalog on a planted tree: a live row's category, crate (its package's name), number (a decimal string) and
/// params in declared order; a retired row with neither category nor params; and a published id the render would
/// drop, refused.
#[test]
fn the_catalog_states_each_ids_fields_and_keeps_a_published_id() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let krate = root.path().join("crates/bridges/a");
    std::fs::create_dir_all(krate.join("src")).expect("the planted crate");
    std::fs::write(krate.join("Cargo.toml"), "[package]\nname = \"vike-a\" # its name\n")
        .expect("its manifest");
    std::fs::write(
        krate.join("src/lib.rs"),
        "vike_errors::error_enum! { enum X with ids XId { \
         A { step: u32, why: String } => outcome NotNow, \"planted.a\": \"{why} at {step}\", } }",
    )
    .expect("its table");
    let text = render_catalog(root.path()).expect("the catalog renders");
    let catalog: Value = serde_json::from_str(&text).expect("the catalog is JSON");
    let entries = catalog["refusals"].as_array().expect("the catalog's rows");
    let planted = entries.iter().find(|row| row["id"] == "planted.a").expect("the planted row");
    assert_eq!(
        *planted,
        json!({
            "category": "not_now",
            "crate": "vike-a",
            "id": "planted.a",
            "number": id_of("planted.a").to_string(),
            "params": ["step", "why"],
            "template": "{why} at {step}",
        })
    );
    let retired = entries.iter().find(|row| row["retired"] == true).expect("a retired row");
    assert!(retired.get("category").is_none() && retired.get("params").is_none(), "{retired}");

    let published = root.path().join(CATALOG_PATH);
    std::fs::create_dir_all(published.parent().expect("its directory"))
        .expect("the planted mcp crate");
    std::fs::write(&published, r#"{"refusals": [{"id": "planted.gone"}]}"#)
        .expect("a published catalog");
    let refused = render_catalog(root.path()).expect_err("a published id would leave");
    assert!(refused.contains("planted.gone") && refused.contains("RETIRED"), "{refused}");
}

/// The gate's columns: a field's type is kept as written, a `Foreign`, a `ListForeign` and a `Result<Venue, Foreign>`
/// are the `foreign` bits, an `f64`, an `f32` and a `TrimmedFloat` the `floats` bits (a list or a borrow of one is
/// neither), and the enum and the variant name the row.
#[test]
fn the_field_types_give_the_foreign_and_the_float_positions() {
    use crate::errors_table::{Framing, float_positions, foreign_positions};
    let source = "vike_errors::error_enum! { enum X with ids XId { \
                  A { a: f64, b: vike_errors::Foreign, c: Vec<f64>, d: Result<Venue, vike_errors::Foreign>, \
                  e: vike_errors::TrimmedFloat, f: ListForeign, g: &'static str } => \"x.a\": \"{a}\", } }";
    let row = &declarations(source).expect("the table reads")[0][0];
    assert_eq!(
        (row.catalog.as_str(), row.variant.as_str(), row.framing),
        ("X", "A", Framing::Framed)
    );
    assert_eq!(
        row.types,
        [
            "f64",
            "vike_errors::Foreign",
            "Vec<f64>",
            "Result<Venue,vike_errors::Foreign>",
            "vike_errors::TrimmedFloat",
            "ListForeign",
            "&'static str"
        ]
    );
    assert_eq!(foreign_positions(row), 0b0010_1010);
    assert_eq!(float_positions(row), 0b0001_0001);
    let planted = &declarations(PLANTED).expect("the planted source reads")[0][1];
    assert_eq!(planted.types, ["Vec<(u32,String)>", "&'static str", "fn(u8)->u8"]);
}
