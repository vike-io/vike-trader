//! **The display edges' ONE helper** (the refusal frame's spec, §4.6): the door, the CLI's `--json`, vike-mcp and
//! vike-telegram write a code a person reads through this module and nothing else. [`json`] serializes a value in the
//! display scope, so every code it holds through `vike_errors::code_serde` is written as its words; [`Rendered`] is
//! one code as its words, for a hand-built `json!` answer. Both render through [`crate::words_of`]. No edge calls it
//! yet: each converts in its own PR (`vike_errors::display_edge`'s doc).

use serde::Serialize;
use vike_errors::{CodeView, HubKey};

/// `value` as JSON, every code it holds through `vike_errors::code_serde` written as its words under `key`. The
/// process is a display edge (`vike_errors::display_edge`); in one that is not, the codes are written as numbers.
///
/// # Errors
/// `serde_json`'s, for a value JSON cannot hold (a map whose keys are not strings).
pub fn json<T: Serialize + ?Sized>(
    key: HubKey,
    value: &T,
) -> serde_json::Result<serde_json::Value> {
    vike_errors::display::within_words(key, || serde_json::to_value(value))
}

/// One code as its words ([`crate::words_of`]): written as that string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Rendered(String);

impl Rendered {
    /// `error`'s words under `key`.
    #[must_use]
    pub fn of(key: HubKey, error: &impl CodeView) -> Self {
        Rendered(crate::words_of(key, error))
    }

    /// The words.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
