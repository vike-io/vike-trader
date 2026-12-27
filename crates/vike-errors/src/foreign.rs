//! **The one wire reader of [`crate::Foreign`] words** (the refusal frame's spec, v8 I7): for a catalog that crosses
//! serde as itself (`vike_model`'s `RefusalOrderGroup`), used only inside a `deserialize_with` in a codec file (the
//! gate's `CODEC_FILES`, PR 1c). A receiver decodes the words its sender read as foreign and never builds one;
//! [`crate::Foreign`] has no `Deserialize` of its own.

use serde::{Deserialize, Deserializer};

use crate::Foreign;

/// The [`Foreign`] words a wire carries as a string.
///
/// # Errors
/// The deserializer's own, for a value that is no string.
pub fn read_wire<'de, D: Deserializer<'de>>(reader: D) -> Result<Foreign, D::Error> {
    Ok(Foreign::said(String::deserialize(reader)?))
}
