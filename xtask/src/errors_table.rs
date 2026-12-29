//! `errors-table` — the ONE generator of the two catalog files (decision 0319): every catalog id the workspace
//! declares through `vike_errors::error_enum!`, its ONE template, its param names and its declared outcome, read from
//! SOURCE, written as `vike-errors-table`'s directory ([`render`], [`TABLE_PATH`]) and as the published refusal catalog
//! ([`render_catalog`], [`CATALOG_PATH`], with the ids retired from the code).
//!
//! **Read from source, not from the enums**, because the screens that link the table must not link the crates that
//! refuse (that is the table's reason to exist), and `crates/vike-ops/tests/docs/errors_table_gate.rs`, which
//! re-derives both committed files and fails on a difference, links none of them either. The guard that this reading
//! is right is the enum side: `crates/vike-backend/tests/refusal_catalog.rs`, the one crate that links every crate that
//! refuses, checks the committed catalog against each refusal enum's compiled `ALL`; both walk the same files: every
//! `.rs` under `crates/` but a `tests/` directory, a `tests.rs` or a `*_tests.rs` file.
//!
//! A declaration is read by a small Rust lexer (comments dropped, string literals decoded, raw ones included): the
//! tokens `error_enum ! {`, then the macro's own grammar (`crates/vike-errors/src/error_enum.rs`). A param name is
//! one of the variant's fields, in declaration order; a hole naming anything else (an in-scope const) has no param and
//! the screen shows the text the error carried instead. A variant's `carries <field>` marker is its row's `carries`,
//! that field's position among the params, which `vike_errors_table::shown_of` follows to the innermost id (the macro's
//! `shown_id()`); a marker naming no field is refused. A declaration this reader cannot follow is an ERROR, never a
//! skipped table.
//!
//! **Three more columns, for the refusal frame's gate** (`crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs`), each
//! read from the same declarations and written SPARSE after the rows (one line an id that has the mark, so a pull
//! request that adds an id still moves one line of the entries): `framed`, how a hub's frame reads the id's catalog
//! ([`Framing`]: framed unless a row of `unframed::UNFRAMED` names the catalog or a directory above its file;
//! [`unframed_rows`] says which rows name nothing); `foreign`, the positions of the params whose field type is
//! `vike_errors::Foreign`, `ListForeign` or `Result<Venue, Foreign>`; `floats`, the positions of the `f64`, `f32` and
//! `TrimmedFloat` params (`vike_errors::error_enum!`'s `float_positions`).
//! `crates/vike-errors-table/src/test_support.rs`'s `assert_nested_foreign` reads all three.
//!
//! The rendered file is ONE expression, the table `include!`d by `crates/vike-errors-table/src/lib.rs` (so rustfmt
//! never visits it, as with the ctrader bindings), sorted by `vike_errors::ErrorId` number (the FNV-1a 64 of the id
//! word, `ci::source_hash::fnv1a64_fold`, held equal to `vike_utility::fnv::fnv1a64` by
//! `crates/vike-rust-strategy/tests/source_hash.rs`), so a screen finds an id by binary search. Refused: an id declared
//! twice, and two ids of one number.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use crate::ci::source_hash::{FNV_OFFSET, fnv1a64_fold};

#[path = "errors_table_retired.rs"]
mod retired;
#[path = "errors_table_unframed.rs"]
mod unframed;

/// How a hub's frame reads a catalog (the generated `framed` column): every catalog is [`Framing::Framed`] unless a
/// row of `unframed::UNFRAMED` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Framing {
    /// Its codes may ride a hub's frame, a pipe or the journal: every field is typed, or a row of the gate's ledger.
    Framed,
    /// Its codes never do, for the reason its `UNFRAMED` row gives.
    Unframed,
    /// A bridge's: its codes ride a frame nested in ours, and the bridge errors plan types its fields.
    Bridge,
}

/// The screens' directory this module renders ([`render`]), from the repository root.
pub const TABLE_PATH: &str = "crates/vike-errors-table/src/generated/table.rs";

/// The published refusal catalog this module renders ([`render_catalog`]), from the repository root: `vike-mcp`
/// compiles it in (`vike://refusals`) and the release copies it as `refusals.json`.
pub const CATALOG_PATH: &str = "crates/vike-mcp/src/refusals.json";

/// One catalog id: its word, its template, its param names and each one's field type as written (`types`, one a
/// param), the enum that declares it and its variant, the param its `carries` marker names (its position in
/// `params`), its `outcome` marker's word (`None` when unmarked), whether its `#[retired]` marker is set, the file
/// that declares it and how a hub's frame reads its catalog ([`rows`] decides; [`declarations`] leaves `Framed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub word: String,
    pub template: String,
    pub params: Vec<String>,
    pub types: Vec<String>,
    pub catalog: String,
    pub variant: String,
    pub framing: Framing,
    pub carries: Option<usize>,
    pub outcome: Option<String>,
    pub retired: bool,
    pub file: String,
}

/// The number an id travels as: FNV-1a 64 of its word.
#[must_use]
pub fn id_of(word: &str) -> u64 {
    fnv1a64_fold(FNV_OFFSET, word.as_bytes())
}

/// Every id the production sources under `root/crates` declare, with the number of declarations they came from,
/// sorted by number.
///
/// # Errors
/// A file that cannot be read, a declaration the reader cannot follow, an id declared twice or two ids of one number.
pub fn rows(root: &Path) -> Result<(Vec<Row>, usize), String> {
    let mut rows = Vec::new();
    let mut tables = 0;
    let mut directories = vec![root.join("crates")];
    while let Some(directory) = directories.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|e| format!("cannot list {}: {e}", directory.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("a directory entry: {e}"))?.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if path.is_dir() {
                if !matches!(name.as_str(), "tests" | "target" | "node_modules") {
                    directories.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let file =
                path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            for table in declarations(&text).map_err(|e| format!("{file}: {e}"))? {
                tables += 1;
                rows.extend(table.into_iter().map(|row| Row { file: file.clone(), ..row }));
            }
        }
    }
    for row in &mut rows {
        row.framing = unframed_row(row).map_or(Framing::Framed, |found| found.framing);
    }
    let mut by_word: BTreeMap<&str, &str> = BTreeMap::new();
    for row in &rows {
        if let Some(first) = by_word.insert(&row.word, &row.file) {
            return Err(format!(
                "the id {} is declared twice ({first} and {}): an id names ONE refusal",
                row.word, row.file
            ));
        }
    }
    rows.sort_by(|a, b| (id_of(&a.word), &a.word).cmp(&(id_of(&b.word), &b.word)));
    for pair in rows.windows(2) {
        if id_of(&pair[0].word) == id_of(&pair[1].word) {
            return Err(format!(
                "the ids {} and {} share the number {:#018x}: rename one",
                pair[0].word,
                pair[1].word,
                id_of(&pair[0].word)
            ));
        }
    }
    Ok((rows, tables))
}

/// The `UNFRAMED` row that names `row`'s catalog: the catalog's own row before its directory's.
fn unframed_row(row: &Row) -> Option<&'static unframed::Unframed> {
    let rows = unframed::UNFRAMED;
    rows.iter()
        .find(|u| u.target == row.catalog)
        .or_else(|| rows.iter().find(|u| u.target.ends_with('/') && row.file.starts_with(u.target)))
}

/// Every `UNFRAMED` row as `(target, reason)`, and whether it names a catalog of `rows`: a row that names none is
/// stale, which the gate fails (a planted tree's [`rows`] could not refuse it: it holds no bridge).
#[must_use]
pub fn unframed_rows(rows: &[Row]) -> Vec<(&'static str, &'static str, bool)> {
    let named: BTreeSet<&str> =
        rows.iter().filter_map(unframed_row).map(|found| found.target).collect();
    unframed::UNFRAMED.iter().map(|u| (u.target, u.reason, named.contains(u.target))).collect()
}

/// The committed file's text: a header comment, then the `static ENTRIES` item (an item, so the module walk of
/// `crates/vike-ops/tests/architecture/test_surface_gate/source_walk.rs` follows the `include!`), one `Entry` per row
/// in [`rows`]'s order, then `static RETIRED_IDS`, the numbers of the rows marked `#[retired]`, sorted, then the three
/// sparse columns of the module doc, each sorted by number: `static UNFRAMED_IDS` (`true` for a bridge's),
/// `static FOREIGN_POSITIONS` and `static FLOAT_POSITIONS` (bit `n` for the `n`th param).
///
/// # Errors
/// [`rows`]'s.
pub fn render(root: &Path) -> Result<String, String> {
    let (rows, _) = rows(root)?;
    // No id count in the header: every pull request that adds an id would rewrite that one line, and two such
    // pull requests would conflict on it although their rows sit at different numbers.
    let mut out = String::from(
        "// @generated by `just xtask errors-table` (`xtask/src/errors_table.rs`) from every\n\
         // `vike_errors::error_enum!` table of the workspace: do not edit it, re-run that.\n\
         // `crates/vike-ops/tests/docs/errors_table_gate.rs` re-derives it and fails on a difference.\n\
         /// Every catalog id of the workspace, sorted by number.\n\
         static ENTRIES: &[Entry] = &[\n",
    );
    for row in &rows {
        let params: Vec<String> = row.params.iter().map(String::as_str).map(literal).collect();
        let _ = writeln!(
            out,
            "    Entry {{ id: ErrorId({:#018x}), word: {}, template: {}, params: &[{}], carries: {:?} }},",
            id_of(&row.word),
            literal(&row.word),
            literal(&row.template),
            params.join(", "),
            row.carries
        );
    }
    out.push_str("];\n");
    out.push_str("/// The ids declared `#[retired]` (`vike_errors::error_enum!`'s marker), sorted by number.\n");
    out.push_str("static RETIRED_IDS: &[ErrorId] = &[");
    let retired: Vec<String> = rows
        .iter()
        .filter(|row| row.retired)
        .map(|row| format!("ErrorId({:#018x})", id_of(&row.word)))
        .collect();
    out.push_str(&retired.join(", "));
    out.push_str("];\n");
    out.push_str(
        "/// The `framed` column: the ids of a catalog an `UNFRAMED` row of the generator names, `true` for a bridge's;\n\
         /// every other id's catalog is framed.\n\
         static UNFRAMED_IDS: &[(ErrorId, bool)] = &[\n",
    );
    for row in rows.iter().filter(|row| row.framing != Framing::Framed) {
        let bridge = row.framing == Framing::Bridge;
        let _ = writeln!(out, "    (ErrorId({:#018x}), {bridge}),", id_of(&row.word));
    }
    out.push_str("];\n");
    let mut write_column = |column: fn(&Row) -> u8, name: &str, says: &str| {
        let _ = writeln!(out, "/// The {says}; an id with none has no row.");
        let _ = writeln!(out, "static {name}: &[(ErrorId, u8)] = &[");
        for row in rows.iter().filter(|row| column(row) != 0) {
            let _ =
                writeln!(out, "    (ErrorId({:#018x}), {:#010b}),", id_of(&row.word), column(row));
        }
        out.push_str("];\n");
    };
    write_column(
        foreign_positions,
        "FOREIGN_POSITIONS",
        "`foreign` column: bit `n` for an `n`th param whose field is a `Foreign`, a `ListForeign` or a\n\
         /// `Result<Venue, Foreign>`",
    );
    write_column(
        float_positions,
        "FLOAT_POSITIONS",
        "`floats` column: bit `n` for an `n`th param whose field is an `f64`, an `f32` or a `TrimmedFloat`",
    );
    Ok(out)
}

/// A field type's last path segment and what follows it (`vike_errors::Foreign` is `Foreign`), a leading `&` dropped.
#[must_use]
pub fn bare_type(written: &str) -> &str {
    let written = written.trim_start_matches('&');
    let head = written.find('<').unwrap_or(written.len());
    written[..head].rfind("::").map_or(written, |at| &written[at + 2..])
}

/// The bits of the params of `row` whose field type `is` says yes to, bit `n` for the `n`th (a ninth param and
/// later, which `vike_errors::MAX_PARAMS` refuses, has none).
fn positions(row: &Row, is: fn(&str) -> bool) -> u8 {
    row.types.iter().take(8).enumerate().fold(0, |bits, (at, ty)| bits | (u8::from(is(ty)) << at))
}

/// The `foreign` column of `row` (the module doc).
#[must_use]
pub fn foreign_positions(row: &Row) -> u8 {
    positions(row, |ty| {
        let bare = bare_type(ty);
        let venue_or_foreign = || {
            let (ok, err) = bare.strip_prefix("Result<")?.strip_suffix('>')?.split_once(',')?;
            Some(bare_type(ok) == "Venue" && bare_type(err) == "Foreign")
        };
        matches!(bare, "Foreign" | "ListForeign") || venue_or_foreign() == Some(true)
    })
}

/// The `floats` column of `row` (the module doc): the types `vike_errors::error_enum!`'s `float_positions` probes.
#[must_use]
pub fn float_positions(row: &Row) -> u8 {
    positions(row, |ty| matches!(ty.rsplit("::").next(), Some("f64" | "f32" | "TrimmedFloat")))
}

/// The committed catalog's text: `{"refusals": [..], "schema_version": 1}`, pretty-printed with a closing newline,
/// one row per id, live ([`rows`]) and retired (`retired::RETIRED`), sorted by id, each
/// `{category?, crate, id, number, params?, retired?, template}`: `category` the `outcome` marker as the catalog spells
/// it (`category_of`), `crate` the package that holds the declaring file, `number` the id's number as a DECIMAL
/// STRING (JavaScript's `JSON.parse` rounds an integer above 2^53), `params` the param names in declared order. A
/// retired row states no `category` and no `params`: no code declares it any more. An id once published never leaves:
/// one of the committed catalog this render would drop is refused.
///
/// # Errors
/// [`rows`]'s; an unknown `outcome` word; a declaring file in no package; an id both declared and retired; an
/// unreadable committed catalog, or a published id this render would drop.
pub fn render_catalog(root: &Path) -> Result<String, String> {
    let (rows, _) = rows(root)?;
    let mut packages: BTreeMap<&str, String> = BTreeMap::new();
    let mut refusals: BTreeMap<&str, Value> = BTreeMap::new();
    for row in &rows {
        let krate = match packages.get(row.file.as_str()) {
            Some(krate) => krate.clone(),
            None => {
                let krate = package_of(root, &row.file)?;
                packages.insert(&row.file, krate.clone());
                krate
            }
        };
        let category =
            category_of(row.outcome.as_deref()).map_err(|e| format!("{}: {e}", row.word))?;
        let entry = json!({
            "category": category,
            "crate": krate,
            "id": row.word,
            "number": id_of(&row.word).to_string(),
            "params": row.params,
            "template": row.template,
        });
        refusals.insert(&row.word, entry);
    }
    for &(word, template, krate) in retired::RETIRED {
        let entry = json!({
            "crate": krate,
            "id": word,
            "number": id_of(word).to_string(),
            "retired": true,
            "template": template,
        });
        if refusals.insert(word, entry).is_some() {
            return Err(format!("the id {word} is declared and retired: drop its RETIRED row"));
        }
    }
    let committed = root.join(CATALOG_PATH);
    if committed.exists() {
        let text = std::fs::read_to_string(&committed)
            .map_err(|e| format!("cannot read {CATALOG_PATH}: {e}"))?;
        let published: Value =
            serde_json::from_str(&text).map_err(|e| format!("{CATALOG_PATH}: {e}"))?;
        let left: BTreeSet<&str> = published["refusals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["id"].as_str())
            .filter(|id| !refusals.contains_key(*id))
            .collect();
        if !left.is_empty() {
            return Err(format!(
                "published ids no refusal enum declares and RETIRED does not list: {left:?}. An id is never renamed, \
                 reused or dropped: put each back, or give it a RETIRED row (xtask/src/errors_table_retired.rs) with \
                 its last template and its crate"
            ));
        }
    }
    let document = json!({
        "refusals": refusals.into_values().collect::<Vec<_>>(),
        "schema_version": 1,
    });
    let mut text = serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

/// What a call refused with the id DID, as the catalog spells it: the `outcome` marker's word (a
/// `vike_utility::errors::FailureOutcome` variant), `refused` when unmarked.
fn category_of(outcome: Option<&str>) -> Result<&'static str, String> {
    match outcome {
        None | Some("Refused") => Ok("refused"),
        Some("NotSent") => Ok("not_sent"),
        Some("OutcomeUnknown") => Ok("outcome_unknown"),
        Some("NotNow") => Ok("not_now"),
        Some(other) => Err(format!("`outcome {other}` is no FailureOutcome")),
    }
}

/// The package that holds `file` (repository-relative): the `name` under `[package]` of the nearest `Cargo.toml`
/// above it.
fn package_of(root: &Path, file: &str) -> Result<String, String> {
    let mut directory = root.join(file);
    while directory.pop() && directory.starts_with(root) {
        let Ok(manifest) = std::fs::read_to_string(directory.join("Cargo.toml")) else {
            continue;
        };
        return manifest_package(&manifest)
            .ok_or_else(|| format!("{}/Cargo.toml names no package", directory.display()));
    }
    Err(format!("{file} is in no package"))
}

/// The `name` under `[package]` of a manifest's text.
pub(crate) fn manifest_package(manifest: &str) -> Option<String> {
    manifest
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let value = line.trim().strip_prefix("name")?.trim_start().strip_prefix('=')?;
            value.split('"').nth(1).map(str::to_string)
        })
}

/// `text` as a Rust string literal: a quote, a backslash and a control character escaped, everything else as it is.
pub(crate) fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One token of Rust source, as much of it as a declaration needs.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    /// A string literal, decoded.
    Str(String),
    /// Punctuation: one character, or `=>`, `->` or `::`.
    Punct(&'static str),
    /// Anything else (a number, a char literal, another punctuation character).
    Other,
}

/// The tables of every `error_enum! { .. }` in `text`: per table, each id's row, its `file` left empty.
pub(crate) fn declarations(text: &str) -> Result<Vec<Vec<Row>>, String> {
    let tokens = lex(text)?;
    let mut tables = Vec::new();
    let mut at = 0;
    while at + 2 < tokens.len() {
        let opens = matches!(&tokens[at], Token::Ident(name) if name == "error_enum")
            && tokens[at + 1] == Token::Punct("!")
            && tokens[at + 2] == Token::Punct("{");
        if opens {
            let mut cursor = Cursor { tokens: &tokens, at: at + 3 };
            tables.push(cursor.table()?);
            at = cursor.at;
        } else {
            at += 1;
        }
    }
    Ok(tables)
}

/// A reader over one declaration's tokens.
struct Cursor<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Cursor<'_> {
    fn next(&mut self) -> Result<&Token, String> {
        let token = self.tokens.get(self.at).ok_or("a declaration ends early")?;
        self.at += 1;
        Ok(token)
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn expect(&mut self, punct: &'static str) -> Result<(), String> {
        match self.next()? {
            Token::Punct(p) if *p == punct => Ok(()),
            other => Err(format!("expected `{punct}`, found {other:?}")),
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.next()? {
            Token::Ident(name) => Ok(name.clone()),
            other => Err(format!("expected a name, found {other:?}")),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        match self.next()? {
            Token::Str(text) => Ok(text.clone()),
            other => Err(format!("expected a string literal, found {other:?}")),
        }
    }

    /// Past every `#[..]` at the cursor.
    fn attributes(&mut self) -> Result<(), String> {
        while self.peek() == Some(&Token::Punct("#")) {
            self.at += 1;
            self.expect("[")?;
            self.through("[", "]")?;
        }
        Ok(())
    }

    /// Past the close that balances an open already read.
    fn through(&mut self, open: &'static str, close: &'static str) -> Result<(), String> {
        let mut depth = 1;
        while depth > 0 {
            match self.next()? {
                Token::Punct(p) if *p == open => depth += 1,
                Token::Punct(p) if *p == close => depth -= 1,
                _ => {}
            }
        }
        Ok(())
    }

    /// One table, from after its `{` through its closing `}`.
    fn table(&mut self) -> Result<Vec<Row>, String> {
        self.attributes()?;
        while !matches!(self.next()?, Token::Ident(word) if word == "enum") {}
        let name = self.ident()?;
        for word in ["with", "ids"] {
            if self.ident()? != word {
                return Err(format!("{name}: expected `with ids`"));
            }
        }
        self.ident()?;
        self.expect("{")?;
        let mut ids = Vec::new();
        loop {
            self.attributes()?;
            if self.peek() == Some(&Token::Punct("}")) {
                self.at += 1;
                break;
            }
            let variant = self.ident()?;
            let (params, types): (Vec<String>, Vec<String>) =
                if self.peek() == Some(&Token::Punct("{")) {
                    self.at += 1;
                    let fields = self.fields().map_err(|e| format!("{name}::{variant}: {e}"))?;
                    fields.into_iter().unzip()
                } else {
                    Default::default()
                };
            self.expect("=>")?;
            // `#[retired]`, first after the arrow (`vike_errors::error_enum!`'s doc, "A retired id").
            let retired = self.peek() == Some(&Token::Punct("#"));
            if retired {
                self.at += 1;
                self.expect("[")?;
                let marker = self.ident()?;
                if marker != "retired" {
                    return Err(format!(
                        "{name}::{variant}: `#[{marker}]` after `=>` is no marker; want `#[retired]`"
                    ));
                }
                self.expect("]")?;
            }
            // The two markers before the id, each `<marker> <word>,`: what it carries and what it means for asking again.
            let (mut carried, mut outcome) = (None, None);
            for marker in ["carries", "outcome"] {
                if matches!(self.peek(), Some(Token::Ident(word)) if word == marker) {
                    self.at += 1;
                    let word = self.ident()?;
                    if marker == "carries" {
                        carried = Some(word);
                    } else {
                        outcome = Some(word);
                    }
                    self.expect(",")?;
                }
            }
            let carries = carried
                .map(|field| {
                    params.iter().position(|param| *param == field).ok_or_else(|| {
                        format!("{name}::{variant}: `carries {field}` names no field of it")
                    })
                })
                .transpose()?;
            let word = self.string()?;
            self.expect(":")?;
            let template = self.string()?;
            self.expect(",")?;
            ids.push(Row {
                word,
                template,
                params,
                types,
                catalog: name.clone(),
                variant,
                framing: Framing::Framed,
                carries,
                outcome,
                retired,
                file: String::new(),
            });
        }
        self.expect("}")?;
        Ok(ids)
    }

    /// A variant's fields, from after its `{` through its `}`: each name before its `:` and its type as written
    /// ([`spelled`]), read to the next comma outside `<>`, `()` and `[]`.
    fn fields(&mut self) -> Result<Vec<(String, String)>, String> {
        let mut fields = Vec::new();
        loop {
            if self.peek() == Some(&Token::Punct("}")) {
                self.at += 1;
                return Ok(fields);
            }
            let name = self.ident()?;
            self.expect(":")?;
            let from = self.at;
            let mut depth = 0_i32;
            loop {
                match self.peek().ok_or("a field's type ends early")? {
                    Token::Punct("<" | "(" | "[") => depth += 1,
                    Token::Punct(">" | ")" | "]") => depth -= 1,
                    Token::Punct("," | "}") if depth == 0 => break,
                    _ => {}
                }
                self.at += 1;
            }
            fields.push((name, spelled(&self.tokens[from..self.at])));
            if self.peek() == Some(&Token::Punct(",")) {
                self.at += 1;
            }
        }
    }
}

/// A type's tokens as one word: names and punctuation as written, one space between two names (`dyn Error`) and
/// none anywhere else, `'` for the quote of a reference's lifetime (`&'static str`) and `?` for any other token
/// the lexer keeps no text of (a number).
fn spelled(tokens: &[Token]) -> String {
    let mut out = String::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            Token::Ident(name) => {
                if at > 0 && matches!(tokens[at - 1], Token::Ident(_)) {
                    out.push(' ');
                }
                out.push_str(name);
            }
            Token::Punct(punct) => out.push_str(punct),
            Token::Str(text) => out.push_str(&literal(text)),
            Token::Other if out.ends_with('&') => out.push('\''),
            Token::Other => out.push('?'),
        }
    }
    out
}

/// The punctuation [`Token::Punct`] holds, longest first.
const PUNCTS: [&str; 22] = [
    "=>", "->", "::", "!", "#", "{", "}", "[", "]", "(", ")", "<", ">", ",", ":", ";", "=", "&",
    "*", "+", "-", ".",
];

/// `text` as tokens: comments dropped (nested block comments too), every string literal decoded.
fn lex(text: &str) -> Result<Vec<Token>, String> {
    // rustc reads a CRLF checkout as LF, so a literal spanning lines decodes the same on Windows.
    let chars: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                if i >= chars.len() {
                    return Err("an unclosed block comment".into());
                }
                if chars[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some(hashes) = raw_string_start(&chars, i) {
            // `r"..."`, `r#"..."#`, `br".."`, `cr".."`: through the quote and as many hashes.
            let open = i + chars[i..].iter().position(|&c| c == '"').unwrap_or(0) + 1;
            let mut j = open;
            loop {
                if j >= chars.len() {
                    return Err("an unclosed raw string".into());
                }
                if chars[j] == '"' && (1..=hashes).all(|k| at(j + k) == '#') {
                    break;
                }
                j += 1;
            }
            tokens.push(Token::Str(chars[open..j].iter().collect()));
            i = j + 1 + hashes;
        } else if c == '"' || (matches!(c, 'b' | 'c') && at(i + 1) == '"') {
            let (decoded, next) = quoted(&chars, if c == '"' { i + 1 } else { i + 2 })?;
            tokens.push(Token::Str(decoded));
            i = next;
        } else if c == '\'' || (c == 'b' && at(i + 1) == '\'') {
            let start = if c == '\'' { i + 1 } else { i + 2 };
            if at(start) == '\\' {
                // An escaped char literal: past the escaped character, then through its closing quote.
                let close =
                    chars[start + 2..].iter().position(|&c| c == '\'').ok_or("an unclosed char")?;
                i = start + 2 + close + 1;
                tokens.push(Token::Other);
            } else if at(start + 1) == '\'' {
                i = start + 2;
                tokens.push(Token::Other);
            } else {
                // A lifetime: the quote alone, its name lexes as a name.
                i = start;
                tokens.push(Token::Other);
            }
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Token::Other);
        } else if let Some(punct) =
            PUNCTS.iter().copied().find(|p| p.chars().enumerate().all(|(k, pc)| at(i + k) == pc))
        {
            i += punct.chars().count();
            tokens.push(Token::Punct(punct));
        } else {
            i += 1;
            tokens.push(Token::Other);
        }
    }
    Ok(tokens)
}

/// The number of `#` of a raw string literal opening at `i` (`r`, `br` or `cr`, the hashes, a quote), or `None`.
fn raw_string_start(chars: &[char], i: usize) -> Option<usize> {
    let after_prefix = match chars.get(i..i + 2) {
        Some(['b' | 'c', 'r']) => i + 2,
        _ if chars.get(i) == Some(&'r') => i + 1,
        _ => return None,
    };
    // `r` must open a token, not end a name (`for"` cannot happen; `bar#` is not a literal).
    if i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_') {
        return None;
    }
    let hashes = chars[after_prefix..].iter().take_while(|&&c| c == '#').count();
    (chars.get(after_prefix + hashes) == Some(&'"')).then_some(hashes)
}

/// A quoted literal's decoded text from just after its opening quote, and the index after its closing quote.
fn quoted(chars: &[char], mut i: usize) -> Result<(String, usize), String> {
    let mut out = String::new();
    loop {
        let c = *chars.get(i).ok_or("an unclosed string")?;
        i += 1;
        match c {
            '"' => return Ok((out, i)),
            '\\' => {
                let e = *chars.get(i).ok_or("an unclosed string")?;
                i += 1;
                match e {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '0' => out.push('\0'),
                    '\\' | '"' | '\'' => out.push(e),
                    'x' => {
                        let hex: String =
                            chars.get(i..i + 2).ok_or("a short \\x")?.iter().collect();
                        out.push(char::from(
                            u8::from_str_radix(&hex, 16).map_err(|e| e.to_string())?,
                        ));
                        i += 2;
                    }
                    'u' => {
                        let close =
                            chars[i..].iter().position(|&c| c == '}').ok_or("an open \\u")?;
                        let hex: String =
                            chars[i + 1..i + close].iter().filter(|&&c| c != '_').collect();
                        let code = u32::from_str_radix(&hex, 16).map_err(|e| e.to_string())?;
                        out.push(char::from_u32(code).ok_or("a bad \\u")?);
                        i += close + 1;
                    }
                    // A line continuation: the newline and the next line's leading whitespace go.
                    '\n' | '\r' => {
                        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                            i += 1;
                        }
                    }
                    other => return Err(format!("an unknown escape \\{other}")),
                }
            }
            c => out.push(c),
        }
    }
}

/// Every string literal of `text` (Rust source, or a piece of it), decoded, in order; none when it does not lex.
pub(crate) fn string_literals(text: &str) -> Vec<String> {
    let tokens = lex(text).unwrap_or_default();
    tokens
        .into_iter()
        .filter_map(|token| match token {
            Token::Str(literal) => Some(literal),
            _ => None,
        })
        .collect()
}
