//! **A refused Build as its user reads it** (row 11.4, u29): one shape for what a check of authored text found, and no
//! path of this machine in anything that leaves the builder.
//!
//! - [`CompileFailure`] is what a failed `cargo build` answered: rustc's own text, every message as rustc rendered
//!   it and never a summary, then cargo's lines and the moved-name hints; and its ROWS, each finding at its file,
//!   line and column (`vike_utility::errors::SourceDiagnostic`, the shape a Rhai check answers too). The rows are
//!   read off cargo's JSON (`--message-format=json`, [`compile_failure`]), never off the human text: rustc states
//!   each message's level, code and primary span as fields, so nothing here parses prose for a line number, and
//!   `rendered` is the very text a terminal build prints.
//! - [`UserPaths`] is the ONE rewrite of a path of this machine ([`UserPaths::refusal`]), run where the builder turns
//!   a refusal into the peer's frame (`crate::builder`'s `handle_connection`). The build folder becomes the file as
//!   its user names it; the SDK source root `<sdk>/…`; the cargo home `<registry>/…`; any other absolute path its
//!   last components behind `<server>/`. The operator's journal line is written from the refusal BEFORE the rewrite
//!   (`crate::builder`'s `build_refusal_line`), and the failure record beside an artifact keeps the original too.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};

use crate::render::VECTOR_CALL;

/// The rendered crate's copy of the strategy file, as rustc names it from the crate's directory
/// (`crate::render::build_strategy_file` writes it there byte for byte, no prefix).
const STRATEGY_FILE: &str = "src/strategy.rs";

/// The template's half of a strategy build, which calls the file's entry.
const TEMPLATE_FILE: &str = "src/lib.rs";

/// Where a study's own files sit in its rendered crate (`crate::render::build_study_file`).
const STUDY_DIR: &str = "src/study/";

/// What a failed `cargo build` answered ([`crate::render::RefusalBuilderBuild::Compile`]): `text` is what a person
/// reads, `rows` where each finding sits. Serialized as the failure record beside the artifact
/// (`<sha256>.err`), so a cached failure answers its rows too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileFailure {
    /// cargo's own lines before the compile, every compiler message as rustc rendered it, cargo's closing lines,
    /// then the `hint:` line of a `vector` whose signature does not fit (`VECTOR_HINT`) and one per moved name
    /// the source still reaches (`crate::render`'s `build_artifact`).
    pub text: String,
    /// Each compiler message that names a place, at its primary span, in the order rustc emitted them; a
    /// strategy's error in the template (`src/lib.rs`: an entry or a `vector` whose signature does not fit) is
    /// placed on the line of the file that declares that export. A finding with no place (rustc's
    /// `aborting due to …`, a linker's failure) is in `text` only.
    pub rows: Vec<SourceDiagnostic>,
}

impl fmt::Display for CompileFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<&str> for CompileFailure {
    fn from(text: &str) -> Self {
        CompileFailure { text: text.to_string(), rows: Vec::new() }
    }
}

/// A failed build's [`CompileFailure`], from cargo's captured `stdout` (its JSON lines) and `stderr` (its own
/// lines). `entry_src` is a STRATEGY file's text, whose entry line a template error is placed on (`None` for a
/// study). Lines of `stdout` that are not a compiler message are skipped, so a cargo that failed before compiling
/// (a manifest it could not read) answers its stderr alone.
pub fn compile_failure(stdout: &[u8], stderr: &[u8], entry_src: Option<&str>) -> CompileFailure {
    let mut rendered = String::new();
    let mut rows = Vec::new();
    let mut vector = false;
    for line in String::from_utf8_lossy(stdout).lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if value["reason"] != "compiler-message" {
            continue;
        }
        let message = &value["message"];
        if let Some(text) = message["rendered"].as_str() {
            push_line(&mut rendered, text);
        }
        let row = row_of(message, entry_src);
        let error =
            matches!(row, Some(SourceDiagnostic { severity: DiagnosticSeverity::Error, .. }));
        vector |= error && entry_src.is_some() && calls_vector(message);
        rows.extend(row);
    }
    // cargo's `Compiling …` lines first and its `error: could not compile …` last, as a terminal build reads.
    let stderr = String::from_utf8_lossy(stderr);
    let closing = stderr
        .match_indices("error: could not compile")
        .map(|(at, _)| at)
        .find(|&at| at == 0 || stderr[..at].ends_with('\n'))
        .unwrap_or(stderr.len());
    let mut text = String::new();
    push_line(&mut text, &stderr[..closing]);
    text.push_str(&rendered);
    push_line(&mut text, &stderr[closing..]);
    if vector {
        push_line(&mut text, VECTOR_HINT);
    }
    CompileFailure { text, rows }
}

/// What a file whose `vector` does not fit the export's contract is told after rustc's own error, which points into
/// the template's call of it: the contract, and the way out for a function that was never meant as the export.
const VECTOR_HINT: &str = "hint: a strategy file's `pub fn vector` is its vector export, which a `run.engine = \
     \"vector\"` backtest asks for every bar's signal at once: `pub fn vector(bars: &[vike_marketdata::Bar], params: \
     &vike_model::params::Params) -> Vec<vike_tactics::signal::Signal>`, one signal a bar in the bars' order. Give it \
     that signature, or give a function of the file's own another name";

/// Whether a compiler message's primary span is the template's call of the file's `vector`
/// (`crate::render::VECTOR_CALL`, read off the span's own source line, never off rustc's prose): an error of the
/// export's signature, which rustc reports where the template calls it.
fn calls_vector(message: &serde_json::Value) -> bool {
    let primary =
        message["spans"].as_array().and_then(|s| s.iter().find(|span| span["is_primary"] == true));
    primary.is_some_and(|span| {
        span["file_name"] == TEMPLATE_FILE
            && span["text"].as_array().is_some_and(|lines| {
                lines
                    .iter()
                    .filter_map(|line| line["text"].as_str())
                    .any(|line| line.contains(VECTOR_CALL))
            })
    })
}

/// `chunk` appended to `text`, ending in a newline when it is not empty.
fn push_line(text: &mut String, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    text.push_str(chunk);
    if !chunk.ends_with('\n') {
        text.push('\n');
    }
}

/// One compiler message (cargo's `message` object) as a row: an error or a warning at its primary span. A note, a
/// help, or a message with no primary span is none.
fn row_of(message: &serde_json::Value, entry_src: Option<&str>) -> Option<SourceDiagnostic> {
    let severity = match message["level"].as_str()? {
        "error" | "error: internal compiler error" => DiagnosticSeverity::Error,
        "warning" => DiagnosticSeverity::Warning,
        _ => return None,
    };
    let span = message["spans"].as_array()?.iter().find(|span| span["is_primary"] == true)?;
    let number = |field: &str| span[field].as_u64().and_then(|n| u32::try_from(n).ok());
    let (file, line, column) = match (span["file_name"].as_str()?, entry_src) {
        (TEMPLATE_FILE, Some(src)) => {
            let entry = vike_model::host_build::entry_name::ENTRY_NAME;
            let name = if calls_vector(message) { "vector" } else { entry };
            (STRATEGY_FILE, Some(export_line(src, name)), Some(1))
        }
        (file, _) => (file, number("line_start"), number("column_start")),
    };
    Some(SourceDiagnostic {
        file: Some(file.to_string()),
        line,
        column,
        severity,
        message: message["message"].as_str()?.to_string(),
        code: message["code"]["code"].as_str().map(str::to_string),
    })
}

/// The 1-based line declaring the file's export `name` (its entry `events`, its `vector`), else 1: a line that
/// STARTS with `pub fn <name>` then `(` or `<`, the builder's own reading of an export (`crate::render`'s
/// `exported`).
fn export_line(source: &str, name: &str) -> u32 {
    let declares = |text: &str| {
        text.strip_prefix("pub fn ")
            .and_then(|rest| rest.strip_prefix(name))
            .is_some_and(|t| t.starts_with(['<', '(']))
    };
    source.lines().position(declares).map_or(1, |i| u32::try_from(i + 1).unwrap_or(u32::MAX))
}

/// What the rendered crate's own source is to the person who asked ([`UserPaths::source`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserSource {
    /// A strategy file, by its path under the project's `strategies/` folder (`Request::Build`'s `path`).
    Strategy(String),
    /// A study, whose files are named by their own plain names.
    Study,
}

/// **The ONE rewrite of a path of this machine into what a user may read** (row 11.4): every directory it knows, each
/// shown as a placeholder root. A path under two of them is shown by the longer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPaths {
    /// The source the build was asked for; its rendered copy (`src/strategy.rs`, `src/study/<f>.rs`) is shown as
    /// the user names it.
    pub source: UserSource,
    /// Directories builds run in: the builds directory and the scratch root (`crate::render::scratch_root`). A path
    /// under one is shown from inside its `work-…` directory: the user's file as they name it, anything else of the
    /// build as `<build>/…`.
    pub builds: Vec<PathBuf>,
    /// SDK source trees (a checkout, one installed SDK): a path under one is `<sdk>/…`.
    pub sdk_trees: Vec<PathBuf>,
    /// Directories holding one SDK tree per child (`--sdk-root`'s `sdk-N/`): a path under one is `<sdk>/…` from
    /// inside its SDK's directory.
    pub sdk_shelves: Vec<PathBuf>,
    /// The cargo home the builds read crates from: a path under it is `<registry>/…`, from inside the registry
    /// index's directory when it is under `registry/src/`.
    pub cargo_home: Option<PathBuf>,
}

/// Which root a path was found under ([`UserPaths::path`]).
#[derive(Clone, Copy)]
enum Root {
    Build,
    SdkTree,
    SdkShelf,
    CargoHome,
}

impl UserPaths {
    /// `refusal` with every path of this machine in its words rewritten ([`Self::text`]), and a compile's rows'
    /// files and messages. A peer's own string (an invalid path, a header's reason) is left as it came.
    #[must_use]
    pub fn refusal(
        &self,
        refusal: crate::render::RefusalBuilderBuild,
    ) -> crate::render::RefusalBuilderBuild {
        use crate::render::RefusalBuilderBuild as R;
        match refusal {
            R::Compile { diagnostics: CompileFailure { text, rows } } => {
                let rows = rows
                    .into_iter()
                    .map(|row| SourceDiagnostic {
                        file: row.file.map(|file| self.path(&file)),
                        message: self.text(&row.message),
                        ..row
                    })
                    .collect();
                R::Compile { diagnostics: CompileFailure { text: self.text(&text), rows } }
            }
            R::Io { why } => R::Io { why: self.text(&why) },
            R::Toolchain { why } => R::Toolchain { why: self.text(&why) },
            R::Sdk { why } => R::Sdk { why: self.text(&why) },
            R::Unsandboxed { why } => R::Unsandboxed { why: self.text(&why) },
            R::ArtifactUnnamed { artifact } => {
                R::ArtifactUnnamed { artifact: self.text(&artifact) }
            }
            R::NoArtifact { crate_name, dir } => R::NoArtifact { crate_name, dir: self.text(&dir) },
            other => other,
        }
    }

    /// `text` with each absolute path in it shown as [`Self::path`] shows it, and a relative location rustc prints
    /// (`--> src/strategy.rs`, then its line and column) as the user names the file. A snippet line (`12 |     let …`)
    /// quoting the USER's own file is their words, left as it is; one quoting any other file (the SDK's source, the
    /// rendered `Cargo.toml` whose `path =` lines name this machine's folders) is rewritten like any other line.
    #[must_use]
    pub fn text(&self, text: &str) -> String {
        let mut quoting_own = false;
        text.split_inclusive('\n')
            .map(|line| {
                if quoting_own && is_snippet(line) {
                    return line.to_string();
                }
                if let Some(file) = located(line) {
                    quoting_own = self.relative(file).is_some();
                }
                self.line(line)
            })
            .collect()
    }

    /// One line of [`Self::text`].
    fn line(&self, line: &str) -> String {
        let bytes = line.as_bytes();
        let mut shown = String::with_capacity(line.len());
        let mut at = 0;
        let mut copied = 0;
        while at < bytes.len() {
            let starts_absolute = bytes[at] == b'/'
                && (at == 0 || !(is_path_byte(bytes[at - 1]) || bytes[at - 1] == b':'))
                && bytes.get(at + 1).is_some_and(|&b| is_path_byte(b) && b != b'/');
            let starts_located = (bytes[at..].starts_with(b"--> ")
                || bytes[at..].starts_with(b"::: "))
                && bytes.get(at + 4).is_some_and(|&b| is_path_byte(b) && b != b'/');
            let start = match (starts_absolute, starts_located) {
                (true, _) => at,
                (false, true) => at + 4,
                (false, false) => {
                    at += 1;
                    continue;
                }
            };
            let end = start + bytes[start..].iter().take_while(|&&b| is_path_byte(b)).count();
            shown.push_str(&line[copied..start]);
            shown.push_str(&self.path(&line[start..end]));
            (at, copied) = (end, end);
        }
        shown.push_str(&line[copied..]);
        shown
    }

    /// One path as a user may read it: relative ones the rendered crate's own are as the user names the file
    /// (any other relative one is left as it is: it names nothing of this machine); an absolute one under a root
    /// this knows behind that root's placeholder, else its last two components behind `<server>/`.
    #[must_use]
    pub fn path(&self, raw: &str) -> String {
        let path = Path::new(raw);
        if !path.has_root() {
            return self.relative(raw).unwrap_or_else(|| raw.to_string());
        }
        let roots = self
            .builds
            .iter()
            .map(|dir| (dir, Root::Build))
            .chain(self.sdk_trees.iter().map(|dir| (dir, Root::SdkTree)))
            .chain(self.sdk_shelves.iter().map(|dir| (dir, Root::SdkShelf)))
            .chain(self.cargo_home.iter().map(|dir| (dir, Root::CargoHome)));
        let found = roots
            .filter_map(|(dir, root)| {
                path.strip_prefix(dir).ok().map(|rest| (dir.components().count(), root, rest))
            })
            .max_by_key(|(depth, ..)| *depth);
        let Some((_, root, rest)) = found else {
            let names = names(path);
            return placed("<server>", &names[names.len().saturating_sub(2)..]);
        };
        let rest = names(rest);
        match root {
            Root::Build => {
                let inside = rest.iter().position(|name| name.starts_with("work-"));
                let rest = inside.map_or(&rest[..], |at| &rest[at + 1..]);
                self.relative(&rest.join("/")).unwrap_or_else(|| placed("<build>", rest))
            }
            Root::SdkTree => placed("<sdk>", &rest),
            Root::SdkShelf => placed("<sdk>", rest.get(1..).unwrap_or_default()),
            Root::CargoHome => {
                let indexed = rest.len() > 2 && rest[0] == "registry" && rest[1] == "src";
                placed("<registry>", &rest[if indexed { 3 } else { 0 }..])
            }
        }
    }

    /// A path inside the rendered crate as the user names it, `None` when it is not their own file.
    fn relative(&self, path: &str) -> Option<String> {
        match &self.source {
            UserSource::Strategy(file) => (path == STRATEGY_FILE).then(|| file.clone()),
            UserSource::Study => path.strip_prefix(STUDY_DIR).map(str::to_string),
        }
    }
}

/// `root`, then `rest` joined with `/`.
fn placed(root: &str, rest: &[String]) -> String {
    std::iter::once(root.to_string()).chain(rest.iter().cloned()).collect::<Vec<_>>().join("/")
}

/// A path's normal components, as text.
fn names(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// A byte of a path as this rewrite reads one: ASCII letters, digits, `._-+@/`, and any byte of a non-ASCII character.
fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"._-+@/".contains(&b) || !b.is_ascii()
}

/// The file a location line names (`  --> src/strategy.rs` or `  ::: /…/params.rs`, each then its line and
/// column), as written.
fn located(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let rest = rest.strip_prefix("--> ").or_else(|| rest.strip_prefix("::: "))?;
    let end = rest.bytes().take_while(|&b| is_path_byte(b)).count();
    (end > 0).then_some(&rest[..end])
}

/// Whether `line` is a line of rustc's source snippet: optional spaces, an optional line number, then `|`.
fn is_snippet(line: &str) -> bool {
    line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().starts_with('|')
}

#[path = "diagnostics_tests.rs"]
#[cfg(test)]
mod diagnostics_tests;
