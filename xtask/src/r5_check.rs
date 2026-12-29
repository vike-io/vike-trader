//! `r5-check <base>` — **"no bytes" checked mechanically** (the refusal frame's R5), over the difference between
//! `<base>` and the working tree. Three checks, each read from git and from source, none compiled:
//!
//!   1. **The oracle** ([`oracle`]). A hunk that removes a string literal and adds the build of a catalog variant
//!      converted a text into a code. The removed literal must be the variant's template byte for byte, with every
//!      hole a field of the variant by NAME (a positional hole is refused: a person converts it) and under the same
//!      format spec (`{x:?}` only where the template's hole says `?`). A hole whose field is not one of
//!      [`SAME_BYTES`] is UNPROVEN and listed: the kit renders a list past its cap, a `Duration` and a float that is
//!      not finite in its own way, and only running both sides says whether the bytes agree.
//!      shortcut: the literal and the template are compared as text, never evaluated over the adversarial set (an
//!      empty string, a quote, a backslash, a newline, non-ASCII, a 33-item list, `Duration::ZERO`, a sub-millisecond
//!      `Duration`, NaN); upgrade to a generated test when the first conversion of an unproven type needs it.
//!   2. **The probe** ([`pins_left`]). A `wire_text` pin table is the committed record of the probe over a wire's
//!      samples (`crate::frame_tables::PIN_SETS`): a site that left a table between `<base>` and now is text the wire
//!      stopped writing, so bytes moved. A site that joined is a new sample or a newly pinned wire and moves none.
//!   3. **The bump check** ([`bumps`], `crate::frame_tables::BUMP_TABLE`). A hub whose pins or golden files moved
//!      must have moved its version constant in the same difference. A batch runs it member by member, in order,
//!      each against the batch's base: a member passes once it or an earlier member moved the constant.

use std::collections::BTreeSet;
use std::path::Path;

use crate::errors_table::{Row, string_literals};
use crate::frame_tables::{BUMP_TABLE, PIN_SETS, pin_rows};

/// The field types whose `{}` and `{:?}` the kit's template writes as `std::format!` does for every value: text is
/// carried whole and an integer is its digits.
pub const SAME_BYTES: &[&str] = &[
    "String",
    "&str",
    "&'static str",
    "u8",
    "u16",
    "u32",
    "u64",
    "usize",
    "i8",
    "i16",
    "i32",
    "i64",
    "isize",
];

/// One finding of the oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The conversion moves bytes, or cannot be read: the site and why.
    Refused(String, String),
    /// The conversion's words agree as text and a field's render is not known to (the module doc).
    Unproven(String, String),
    /// The conversion's words agree and every hole is a [`SAME_BYTES`] field.
    Same(String),
}

/// `git <args>` in `root`, its stdout.
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The holes of a format literal as `(name, spec)`: `{a}` is `("a", "")`, `{a:?}` is `("a", "?")`, `{}` and `{0}`
/// have a name that is empty or a number. `{{` and `}}` are no hole.
#[must_use]
pub fn holes(literal: &str) -> Vec<(String, String)> {
    let (mut out, mut rest) = (Vec::new(), literal);
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        if let Some(escaped) = rest.strip_prefix('{') {
            rest = escaped;
            continue;
        }
        let Some(close) = rest.find('}') else { break };
        let (name, spec) = rest[..close].split_once(':').unwrap_or((&rest[..close], ""));
        out.push((name.trim().to_string(), spec.to_string()));
        rest = &rest[close + 1..];
    }
    out
}

/// The oracle over one conversion: `literal` the text the difference removed at `site`, `row` the variant it now
/// builds (the module doc's rules, in order).
#[must_use]
pub fn judge(site: &str, literal: &str, row: &Row) -> Finding {
    let refused = |why: String| Finding::Refused(site.to_string(), why);
    let template = holes(&row.template);
    for (name, spec) in holes(literal) {
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return refused(format!(
                "`{literal}` has a positional hole: a person converts it to {}::{} by hand, with a review note",
                row.catalog, row.variant
            ));
        }
        if !row.params.contains(&name) {
            return refused(format!(
                "`{{{name}}}` names no field of {}::{}",
                row.catalog, row.variant
            ));
        }
        if !template.contains(&(name.clone(), spec.clone())) {
            return refused(format!(
                "`{{{name}:{spec}}}` is not how the template of {} writes `{name}` ({:?})",
                row.word, row.template
            ));
        }
    }
    if literal != row.template {
        return refused(format!(
            "the words moved: was {literal:?}, {} says {:?}",
            row.word, row.template
        ));
    }
    let unproven: Vec<String> = row
        .params
        .iter()
        .zip(&row.types)
        .filter(|(name, ty)| {
            template.iter().any(|(hole, _)| hole == *name) && !SAME_BYTES.contains(&ty.as_str())
        })
        .map(|(name, ty)| format!("{name}: {ty}"))
        .collect();
    if unproven.is_empty() {
        Finding::Same(site.to_string())
    } else {
        Finding::Unproven(site.to_string(), format!("{} renders {}", row.word, unproven.join(", ")))
    }
}

/// The oracle over a unified difference (`git diff -U0`) of Rust sources: every hunk of a file that is no test
/// which removes a string literal and adds `Catalog::Variant` of exactly one row of `rows` is one conversion, its
/// literal the longest one removed and not added back.
#[must_use]
pub fn oracle(diff: &str, rows: &[Row]) -> Vec<Finding> {
    let mut findings = Vec::new();
    let (mut file, mut removed, mut added, mut hunk) =
        (String::new(), String::new(), String::new(), String::new());
    let mut close = |file: &str, hunk: &str, removed: &mut String, added: &mut String| {
        let test =
            file.contains("/tests/") || file.ends_with("_tests.rs") || file.ends_with("/tests.rs");
        let built: Vec<&Row> = rows
            .iter()
            .filter(|row| added.contains(&format!("{}::{}", row.catalog, row.variant)))
            // `Catalog::Variant` also opens `Catalog::VariantLonger`: the longest name wins below.
            .collect();
        let longest = built.iter().map(|row| row.variant.len()).max();
        let built: Vec<&&Row> =
            built.iter().filter(|row| Some(row.variant.len()) == longest).collect();
        let kept = string_literals(added);
        let literal = string_literals(removed)
            .into_iter()
            .filter(|literal| !kept.contains(literal) && !literal.is_empty())
            .max_by_key(String::len);
        if let (false, [row], Some(literal)) = (test, built.as_slice(), literal) {
            findings.push(judge(&format!("{file} {hunk}"), &literal, row));
        }
        removed.clear();
        added.clear();
    };
    for line in diff.lines() {
        if let Some(path) = line.strip_prefix("+++ ") {
            close(&file, &hunk, &mut removed, &mut added);
            file = path.trim_start_matches("b/").to_string();
        } else if line.starts_with("@@") {
            close(&file, &hunk, &mut removed, &mut added);
            hunk = line.split("@@").nth(1).unwrap_or_default().trim().to_string();
        } else if line.starts_with("--- ")
            || line.starts_with("diff ")
            || line.starts_with("index ")
        {
        } else if let Some(text) = line.strip_prefix('-') {
            removed.push_str(text);
            removed.push('\n');
        } else if let Some(text) = line.strip_prefix('+') {
            added.push_str(text);
            added.push('\n');
        }
    }
    close(&file, &hunk, &mut removed, &mut added);
    findings
}

/// The probe: the sites `before` (a pin table's file at the base) holds for `table` and `now` holds no more.
#[must_use]
pub fn pins_left(before: &str, now: &str, table: &str) -> Vec<String> {
    let sites = |source: &str| -> BTreeSet<String> {
        pin_rows(source, table).unwrap_or_default().into_iter().map(|(site, _)| site).collect()
    };
    let now = sites(now);
    sites(before).into_iter().filter(|site| !now.contains(site)).collect()
}

/// The line that declares the constant `name` in `source`.
fn constant_line<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let declares = format!("const {name}:");
    source.lines().find(|line| line.contains(&declares))
}

/// The bump check over the difference between `base` and the working tree of `root`: per hub what moved, and an
/// `Err` line for each hub that moved bytes and not its constant.
///
/// # Errors
/// A git call that fails.
pub fn bumps(root: &Path, base: &str) -> Result<Vec<Result<String, String>>, String> {
    let status = git(root, &["diff", "--name-status", base])?;
    let read_now = |file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default();
    // A file the base does not hold is a new one: nothing of it moved.
    let read_base =
        |file: &str| git(root, &["show", &format!("{base}:{file}")]).unwrap_or_default();
    let mut out = Vec::new();
    for bump in BUMP_TABLE {
        let mut moved: Vec<String> = Vec::new();
        for line in status.lines() {
            let mut parts = line.split('\t');
            let (Some(kind), Some(path)) = (parts.next(), parts.next()) else { continue };
            let golden = bump.goldens.iter().any(|(directory, prefix)| {
                path.strip_prefix(directory).is_some_and(|name| name.starts_with(prefix))
            });
            if golden && !kind.starts_with('A') {
                moved.push(format!("the golden {path} ({kind})"));
            }
        }
        for pins in PIN_SETS.iter().filter(|pins| pins.hub == bump.hub) {
            for site in pins_left(&read_base(pins.file), &read_now(pins.file), pins.table) {
                moved.push(format!("{}'s {} lost {site:?}", pins.file, pins.table));
            }
        }
        let (file, name) = bump.version;
        let (was, is) = (read_base(file), read_now(file));
        let bumped = constant_line(&was, name) != constant_line(&is, name);
        out.push(match (moved.is_empty(), bumped) {
            (true, _) => Ok(format!("{}: no pin and no golden moved", bump.hub)),
            (false, true) => Ok(format!("{}: {} moved, under a new {name}", bump.hub, moved.len())),
            (false, false) => Err(format!(
                "{}: its bytes moved and {file}'s {name} did not:\n    {}",
                bump.hub,
                moved.join("\n    ")
            )),
        });
    }
    Ok(out)
}

/// The whole check: its report, or the report with what failed.
///
/// # Errors
/// A git call that fails, the errors table's, a refused conversion or a hub that moved without its bump.
pub fn run(root: &Path, base: &str) -> Result<String, String> {
    let (rows, _) = crate::errors_table::rows(root)?;
    let diff = git(root, &["diff", "-U0", base, "--", "*.rs"])?;
    let mut report = format!("r5-check against {base}\n");
    let mut failed = false;
    let findings = oracle(&diff, &rows);
    report.push_str(&format!("the oracle: {} conversions\n", findings.len()));
    for finding in &findings {
        match finding {
            Finding::Same(site) => report.push_str(&format!("  same bytes: {site}\n")),
            Finding::Unproven(site, why) => {
                report.push_str(&format!("  UNPROVEN: {site}: {why}\n"))
            }
            Finding::Refused(site, why) => {
                failed = true;
                report.push_str(&format!("  REFUSED: {site}: {why}\n"));
            }
        }
    }
    report.push_str("the probe and the bump check:\n");
    for hub in bumps(root, base)? {
        failed |= hub.is_err();
        let (Ok(line) | Err(line)) = hub;
        report.push_str(&format!("  {line}\n"));
    }
    if failed { Err(report) } else { Ok(report) }
}
