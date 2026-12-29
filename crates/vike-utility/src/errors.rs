//! The failure and refusal vocabulary every crate above this floor shares: what a failed write DID
//! ([`FailureOutcome`]), the one text a person reads for a refusal ([`render_refusal`]), a value whose id a person
//! reads ([`Declared`]), a refusal handed across a seam that holds no refusal enum, its id kept
//! ([`CarriedRefusal`]), and where in an authored text a check's finding points ([`SourceDiagnostic`], with how much
//! a finding costs, [`DiagnosticSeverity`]).
//!
//! **A decision about an error is made on a type, never on its text.** A refusal enum is declared by
//! `vike_errors::error_enum!` (`crates/vike-errors/src/error_enum.rs`, decision 0319), whose expansion names the
//! three carrier items here: its `rendered()` is [`render_refusal`], its `carried()` a [`CarriedRefusal`], and it
//! implements [`Declared`].
//!
//! # A carrier shows ONE id
//!
//! A refusal variant that only forwards another refusal is marked `carries <field>` in its declaration, its field any
//! [`Declared`] value (a refusal enum, a [`CarriedRefusal`]): it shows the carried refusal's id when that has one, else
//! its own, so a refusal wrapped in carriers at any depth shows its innermost id, once. The marker and the rule are
//! `crates/vike-errors/src/error_enum.rs`'s module doc, "A carrier shows ONE id".

use core::fmt;

/// What a failed write (an order, a cancel, a modify, a hub command) DID, in the four words every
/// caller decides on. A success is not one of them: it is the write's own `Ok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureOutcome {
    /// It never left: nothing reached the other side, so it is safe to send again.
    NotSent,
    /// It may have happened (sent, then the answer was lost). Never reject it and never send it
    /// again: resolve it by a read of what the other side holds.
    OutcomeUnknown,
    /// Transient: the other side answered "not now" (busy, rate limited, starting); nothing
    /// happened, so ask again later.
    NotNow,
    /// Final: the other side answered no, and asking again gets the same answer.
    Refused,
}

/// The one text a person reads for a refusal: `error [<id>]: <text>`. Every surface that shows a
/// refusal (the CLI, MCP, the desktop, Telegram) renders it here, from a typed refusal
/// (`render_refusal(refusal.id().word(), &refusal)`) or an id and a text that crossed a wire.
#[must_use]
pub fn render_refusal(id: &str, text: impl fmt::Display) -> String {
    format!("error [{id}]: {text}")
}

/// [`render_refusal`] for a refusal that crossed a wire or a table with its id OPTIONAL (a [`CarriedRefusal`],
/// `vike_errors_table::shown_of`'s text): the rendered form with an id, the bare `text` without one (a producer that sets
/// none, or an older node), so no surface invents an id.
#[must_use]
pub fn render_refusal_or_text(id: Option<&str>, text: &str) -> String {
    match id {
        Some(id) => render_refusal(id, text),
        None => text.to_owned(),
    }
}

/// A value whose id a person reads: a refusal enum's shown id (`error_enum!`), or a
/// [`CarriedRefusal`]'s own (`None` for free text). What a `carries` field must be, boxed or not.
pub trait Declared {
    /// The one id this value shows, if it has one. Nothing invents one.
    fn declared_id(&self) -> Option<&str>;
}

/// A boxed refusal (a variant that carries its own enum) shows the id of what it boxes.
impl<T: Declared + ?Sized> Declared for Box<T> {
    fn declared_id(&self) -> Option<&str> {
        (**self).declared_id()
    }
}

/// How much a finding costs the thing it describes — the only question a consumer must answer before it can decide
/// whether to proceed. Here, at the floor, because two finding shapes carry it: a configured key's
/// (`vike_model::Diagnostic`) and an authored text's ([`SourceDiagnostic`]), which rides a hub's refusal frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum DiagnosticSeverity {
    /// The thing is REFUSED: whatever it configures does not start, the text does not build or run.
    Error,
    /// The thing is accepted and something in it is still worth saying — a key that parsed but will be read by
    /// nothing, a value whose effect is not what its name suggests, a compiler's warning.
    ///
    /// The variant exists before most producers have one to send, because the alternative is worse than an unused
    /// one — a consumer that cannot tell a refusal from a remark has to treat every remark as fatal. The
    /// `user_data/` run scan emits it (`crates/vike-runs/src/scan.rs`'s `ScanDiagnostic::severity`): a run that still
    /// lists; and a Rust build's warnings (`crates/vike-strategy-builder/src/diagnostics.rs`'s `compile_failure`).
    Warning,
}

/// **One finding of a check of AUTHORED TEXT, at its place** (u29): what a Rhai check and a Rust strategy build both
/// answer, so every surface (the Studio's editor, MCP, the CLI) puts it on the same line the same way and none parses
/// the words for a line number. The words stay the checker's own (rustc's, rhai's), never a summary; the full text
/// travels beside the rows (a refusal's text).
///
/// ⚠ **No field holds a path of the machine that checked.** `file` is the file as its author knows it
/// (`trend/momentum.rs`), or a placeholder root (`<sdk>/crates/…`, `<registry>/…`, `<server>/…`): the builder's
/// one rewrite (`crates/vike-strategy-builder/src/diagnostics.rs`'s `UserPaths`) runs before a row leaves it.
///
/// Every field is always written (an absent one as `null`), never skipped: a row also rides a POSITIONAL msgpack
/// frame (the strategy builder's), where a skipped field would shift the next into its place.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct SourceDiagnostic {
    /// The file the finding is in, as its author names it; `None` for the one text a check was handed with no name
    /// (a Rhai check of a script).
    pub file: Option<String>,
    /// 1-based, as the checker and an editor's gutter count. `None` when the checker names no place.
    pub line: Option<u32>,
    /// 1-based, in characters as the checker counts them.
    pub column: Option<u32>,
    pub severity: DiagnosticSeverity,
    /// The checker's own words for the finding, without its place or code (`cannot find value `x` in this scope`).
    pub message: String,
    /// The checker's code when it has one (rustc's `E0425`).
    pub code: Option<String>,
}

/// A refusal handed across a seam that holds no refusal enum (a bridge's error, a child's answer): its
/// declared id, or `None` for free text (a producer with no `error_enum!`, a venue's own words), and
/// its BARE text, never a `rendered()` one. A producer of a refusal enum hands `refusal.carried()`; one
/// of free text adds `.into()`, so `?` on a `Result<_, String>` converts by itself. A refused check of
/// authored text (a strategy file's Build) carries its rows too ([`Self::with_diagnostics`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedRefusal {
    id: Option<String>,
    text: String,
    diagnostics: Vec<SourceDiagnostic>,
}

impl CarriedRefusal {
    /// `text` (bare) under `id`.
    #[must_use]
    pub fn new(id: Option<String>, text: String) -> Self {
        // A rendered text in a carrier would show its id twice once the carrier is rendered.
        debug_assert!(
            !text.starts_with("error ["),
            "a carried refusal holds the BARE text: {text}"
        );
        Self { id, text, diagnostics: Vec::new() }
    }

    /// This refusal with the rows of the text it refused.
    #[must_use]
    pub fn with_diagnostics(self, diagnostics: Vec<SourceDiagnostic>) -> Self {
        Self { diagnostics, ..self }
    }

    /// The rows of the text it refused: empty for any refusal but a check's.
    #[must_use]
    pub fn diagnostics(&self) -> &[SourceDiagnostic] {
        &self.diagnostics
    }

    /// The one text a person reads for it ([`render_refusal_or_text`]): the bare text when it has no id.
    #[must_use]
    pub fn rendered(&self) -> String {
        render_refusal_or_text(self.id.as_deref(), &self.text)
    }

    /// Its BARE text, what `Display` writes, borrowed: what a wire that keeps its own text bytes writes.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl Declared for CarriedRefusal {
    fn declared_id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

impl fmt::Display for CarriedRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl From<String> for CarriedRefusal {
    fn from(text: String) -> Self {
        Self::new(None, text)
    }
}

impl From<&str> for CarriedRefusal {
    fn from(text: &str) -> Self {
        Self::new(None, text.to_owned())
    }
}

#[path = "errors_tests.rs"]
#[cfg(test)]
mod errors_tests;
