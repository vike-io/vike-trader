//! [`UnmountPosition`]: what an operator's stop of a strategy (`vike_execution::Command::UnmountStrategy`) does with
//! the position the strategy holds (decision 0113's verdict 5 as amended 2026-12-22): keep it, the default, or close
//! it.
//!
//! Here, below every sender (the command lane in `vike-execution`, the wire in `vike-tradehub-client`, the verb in
//! `vike-client`, the CLI): one type, one default. A command or a frame that names none means
//! [`UnmountPosition::Keep`], which is what a client from before the field sends, and a `Keep` writes no key on the
//! wire ([`UnmountPosition::is_keep`]), so its bytes are the bytes from before the field.

use serde::{Deserialize, Serialize};

/// What a stop does with the strategy's position.
///
/// Serde writes the variant's NUMBER, its [`Self::code`] (`Keep` 0, `Close` 1), on every wire and in every JSON form:
/// wire, journal and JSON carry typed numbers, words only at a display edge (the owner, 2026-12-02). A code is for
/// good: a variant is appended, never inserted or reordered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnmountPosition {
    /// Stop and KEEP the position: the strategy's orders are cancelled, its share stays open, parked under its id,
    /// the operator's to close by hand, and a mount of the id takes it back. **The default**: a stop never closes a
    /// position nobody asked it to close.
    #[default]
    Keep,
    /// Stop and CLOSE the position, asked for by name: the strategy's orders are cancelled, the core closes exactly
    /// the strategy's own share with reduce-only market orders, and the strategy is removed once that share is flat.
    Close,
}

impl UnmountPosition {
    /// Whether this is the default, [`Self::Keep`]: the wire's `skip_serializing_if`, so a `Keep` command's bytes are
    /// the bytes from before the field.
    #[must_use]
    pub fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }

    /// Its number on the wire.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Keep => 0,
            Self::Close => 1,
        }
    }

    /// The position whose [`Self::code`] is `code`; `None` for a code this build does not know.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Keep),
            1 => Some(Self::Close),
            _ => None,
        }
    }
}

impl Serialize for UnmountPosition {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(self.code())
    }
}

impl<'de> Deserialize<'de> for UnmountPosition {
    /// A code this build does not know is refused, never read as `Keep`: a close must not turn into a keep.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        crate::lease_names::get_code(d, Self::from_code, "an unmount position's code")
    }
}
