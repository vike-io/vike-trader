//! **The codegen fence over the COLD rules** (decision 0322): `drawdown`, `basis`, `margin_call` (checked once its
//! file exists) and `account_rules` are read at run time and must keep the shape that lets an edit inside them move no
//! caller's codegen.
//!
//! Why a fence: cold code compiled inside `vike-core` reshuffles that crate's codegen units, and a function whose source
//! did not change can still lose a register (`5311e7a58b`: `LiveBroker::position` +1 instruction from a latch fix that
//! added only cold code). Compiled HERE, behind non-generic out-of-line calls, the rule's machine code lives in this
//! crate, and the caller sees a call, a fat pointer and a few plain rows. The rules, each a check below:
//!
//! 1. every `fn` with a body is `#[inline(never)]` and non-generic (no type parameter, no `impl` trait, no `where`);
//!    no `#[inline]` or `#[inline(always)]`, no generic `impl<..>` block, no `macro_rules!`;
//! 2. no closure type, `impl Trait`, `dyn Fn` or generic in a signature (rule 1 covers them all);
//! 3. state is opaque: a pub struct's only private field is its boxed state, an `Option<Box<dyn … + Send>>` of a
//!    private trait, so its vtable and its drop glue are made here and a new field moves no caller's layout;
//! 4. a stateful struct's only pub field is `publishes: bool` (`DrawdownLatch::publishes`, the one field a caller reads);
//! 5. the interface rows are plain pub fields with no methods: an inherent `impl` belongs to a stateful struct only.
//!
//! The gate (`crates/vike-risk/CLAUDE.md`'s "The codegen fence") does not cover the pre-trade gate at the crate root:
//! that code is hot, moved with its attributes, and an edit to it is an F0 event.
//!
//! What it cannot see, declared: it reads lines, not a syntax tree. A `//` inside a string literal ends the line early
//! (no fenced file has one), a signature is read up to its first `{` or `;`, and a field is one line.

use std::path::Path;

/// The fenced files, by crate-relative path.
const FENCED: [&str; 4] =
    ["src/drawdown.rs", "src/basis.rs", "src/margin_call.rs", "src/account_rules.rs"];

/// The fenced files that must exist: `margin_call.rs` is checked from the PR that adds it.
const REQUIRED: [&str; 3] = ["src/drawdown.rs", "src/basis.rs", "src/account_rules.rs"];

/// The source of `rel`, `None` when the file does not exist.
fn source(rel: &str) -> Option<String> {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).ok()
}

#[test]
fn the_cold_rules_keep_the_codegen_fence() {
    let mut checked = Vec::new();
    for rel in FENCED {
        let Some(text) = source(rel) else {
            assert!(!REQUIRED.contains(&rel), "{rel} is fenced and could not be read");
            continue;
        };
        let report = fence(&text);
        assert!(
            report.findings.is_empty(),
            "{rel} breaks the codegen fence:\n  {}",
            report.findings.join("\n  ")
        );
        assert!(report.fns > 0, "{rel}: the walk found no fn, so it checked nothing");
        checked.push((rel, report.stateful));
    }
    // The walk reached the two stateful types the callers hold, so rules 3 and 4 were applied to something.
    let stateful: Vec<&str> =
        checked.iter().flat_map(|(_, s)| s.iter().map(String::as_str)).collect();
    assert!(stateful.contains(&"DrawdownLatch"), "{stateful:?}");
    assert!(stateful.contains(&"SkipEpisodes"), "{stateful:?}");
}

/// What one file's walk found.
#[derive(Debug, Default)]
struct Report {
    findings: Vec<String>,
    /// How many `fn` items it judged.
    fns: usize,
    /// The pub structs holding a boxed state.
    stateful: Vec<String>,
}

/// The line with its `//` comment cut off (a `"` string is skipped; a doc comment leaves an empty line).
fn code(line: &str) -> &str {
    let bytes = line.as_bytes();
    let (mut in_string, mut i) = (false, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_string => i += 1,
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

/// The name of the `fn` item `line` opens, if it opens one.
fn fn_item(line: &str) -> Option<&str> {
    let mut rest = line.trim_start();
    for prefix in ["pub(crate) ", "pub(super) ", "pub ", "const ", "unsafe "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest);
    }
    let rest = rest.strip_prefix("fn ")?;
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// The type an `impl` line opens an inherent block for (`impl Name {`), `None` for a trait impl or no impl.
fn inherent_impl(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("impl ")?;
    if rest.contains(" for ") {
        return None;
    }
    Some(rest.trim_end_matches('{').trim())
}

/// Every finding of the fence over one file's text (the module doc's five rules).
fn fence(text: &str) -> Report {
    let lines: Vec<&str> = text.lines().map(code).collect();
    let mut report = Report::default();
    let mut rows: Vec<String> = Vec::new();
    let mut impls: Vec<(usize, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let n = i + 1;
        let t = line.trim();
        if t.starts_with("#[inline") && t != "#[inline(never)]" {
            report.findings.push(format!("line {n}: `{t}`: only `#[inline(never)]` (rule 1)"));
        }
        if t.starts_with("impl<") || t.contains("macro_rules!") {
            report.findings.push(format!("line {n}: `{t}`: no generic impl, no macro (rule 1)"));
        }
        if t.starts_with("pub trait ") {
            report.findings.push(format!("line {n}: `{t}`: the state's trait is private (rule 3)"));
        }
        if let Some(name) = inherent_impl(t) {
            impls.push((n, name.to_string()));
        }
        if let Some(name) = fn_item(t) {
            report.fns += 1;
            judge_fn(&lines, i, name, &mut report.findings);
        }
        if let Some(rest) = t.strip_prefix("pub struct ") {
            let name: String =
                rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if rest[name.len()..].trim_start().starts_with('<') {
                report.findings.push(format!("line {n}: `{t}`: no generic type (rule 1)"));
            }
            if judge_struct(&lines, i, &name, &mut report.findings) {
                report.stateful.push(name);
            } else {
                rows.push(name);
            }
        }
        if t.starts_with("pub enum ") && t.contains('<') {
            report.findings.push(format!("line {n}: `{t}`: no generic type (rule 1)"));
        }
    }
    for (n, name) in impls {
        if !report.stateful.contains(&name) {
            report.findings.push(format!(
                "line {n}: `impl {name}`: an inherent impl belongs to a stateful struct only; a row has no \
                 methods (rule 5)"
            ));
        }
    }
    report
}

/// Rule 1 for the `fn` `name` opened at `lines[i]`: a body needs `#[inline(never)]` among the attributes above it, and
/// no signature is generic.
fn judge_fn(lines: &[&str], i: usize, name: &str, findings: &mut Vec<String>) {
    let n = i + 1;
    let mut signature = String::new();
    for line in &lines[i..] {
        signature.push_str(line.trim());
        signature.push(' ');
        if line.contains('{') || line.trim_end().ends_with(';') {
            break;
        }
    }
    let head = signature.split('{').next().unwrap_or("");
    let after_name = head.split_once(&format!("fn {name}")).map_or("", |(_, rest)| rest);
    if after_name.trim_start().starts_with('<')
        || head.contains("impl ")
        || head.contains("dyn Fn")
        || head.contains(" where ")
    {
        findings.push(format!(
            "line {n}: `fn {name}` is generic or takes a trait in its signature (rules 1, 2)"
        ));
    }
    let declaration = !signature.contains('{') && head.trim_end().ends_with(';');
    if declaration {
        return; // a trait's method declaration: its impl carries the attribute
    }
    let mut attributes = lines[..i]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.is_empty() || l.starts_with("#["));
    if !attributes.any(|a| a == "#[inline(never)]") {
        findings.push(format!("line {n}: `fn {name}` is not `#[inline(never)]` (rule 1)"));
    }
}

/// Rules 3 to 5 for the pub struct `name` opened at `lines[i]`; `true` when it holds a boxed state.
fn judge_struct(lines: &[&str], i: usize, name: &str, findings: &mut Vec<String>) -> bool {
    let n = i + 1;
    if !lines[i].trim_end().ends_with('{') {
        findings.push(format!("line {n}: `pub struct {name}`: named fields, one per line"));
        return false;
    }
    let fields: Vec<&str> = lines[i + 1..]
        .iter()
        .map(|l| l.trim())
        .take_while(|l| *l != "}")
        .filter(|l| !l.is_empty() && !l.starts_with("#["))
        .collect();
    let boxed =
        |f: &str| f.contains(": Option<Box<dyn ") && f.trim_end_matches(',').ends_with("+ Send>>");
    let stateful = fields.iter().any(|&f| !f.starts_with("pub ") && boxed(f));
    for &f in &fields {
        let private = !f.starts_with("pub ");
        if private && !boxed(f) {
            findings.push(format!(
                "`{name}`: `{f}` is private and not the boxed state: a row is plain pub fields, a state is boxed \
                 (rule 3)"
            ));
        }
        if stateful && !private && f != "pub publishes: bool," {
            findings.push(format!(
                "`{name}`: `{f}`: a stateful struct shows no field but `publishes: bool` (rule 4)"
            ));
        }
    }
    stateful
}

/// The fence finds every rule's breach in planted text, and nothing in a clean file.
#[test]
fn the_fence_refuses_each_planted_breach() {
    let clean = "\
pub struct Row {
    pub a: f64,
}
trait State {
    fn get(&self) -> &Inner;
}
pub struct Latch {
    pub publishes: bool,
    state: Option<Box<dyn State + Send>>,
}
impl Latch {
    /// Doc.
    #[inline(never)]
    pub fn new() -> Self {
        Latch { publishes: false, state: None } // a comment: fn ignored() {
    }
}
impl std::fmt::Display for Row {
    #[inline(never)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(\"// not a comment\")
    }
}
#[inline(never)]
pub fn rule(rows: &[Row], out: &mut Vec<(usize, f64)>) -> bool {
    rows.iter().any(|r| r.a > 0.0)
}
";
    let report = fence(clean);
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.fns, 4, "get, new, fmt and rule (a declaration is counted, not judged)");
    assert_eq!(report.stateful, ["Latch"]);

    let planted = [
        ("pub fn rule() -> bool {\n    true\n}\n", "not `#[inline(never)]`"),
        ("#[inline]\npub fn rule() -> bool {\n    true\n}\n", "only `#[inline(never)]`"),
        ("#[inline(always)]\nfn rule() {}\n", "only `#[inline(never)]`"),
        ("#[inline(never)]\npub fn rule<T>(t: T) {}\n", "generic"),
        ("#[inline(never)]\npub fn rule(f: impl Fn() -> bool) {}\n", "generic"),
        ("#[inline(never)]\npub fn rule(f: &dyn Fn() -> bool) {}\n", "generic"),
        ("pub struct Row {\n    a: f64,\n}\n", "rule 3"),
        ("pub struct Row<T> {\n    pub a: T,\n}\n", "no generic type"),
        ("pub trait State {}\n", "private"),
        (
            "pub struct L {\n    pub publishes: bool,\n    pub peak: f64,\n    state: Option<Box<dyn S + Send>>,\n}\n",
            "rule 4",
        ),
        ("pub struct Row {\n    pub a: f64,\n}\nimpl Row {\n}\n", "rule 5"),
        ("impl<T> Trait for T {}\n", "no generic impl"),
    ];
    for (text, want) in planted {
        let report = fence(text);
        assert!(
            report.findings.iter().any(|f| f.contains(want)),
            "planted:\n{text}\nexpected a finding with {want:?}, got {:?}",
            report.findings
        );
    }
}
