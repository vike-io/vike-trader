//! **A code-holding serde field's one writer** (the refusal frame's spec, §4.6): `#[serde(with =
//! "vike_errors::code_serde")]` on a field that holds an [`crate::ErrorCode`] or a [`crate::KeptError`], and
//! [`option`], [`mod@vec`], [`boxed::option`] and [`nested`] (with [`nested::option`]) for the wrappers and a
//! [`crate::NestedError`]. It writes the code's wire form (`crate::CodeView::write_wire`, the bytes the codes' own serde
//! wrote before they lost it) unless a display scope asks for its words ([`crate::display::within_words`]). The codes
//! have no serde of their own, so a holder cannot write one around this door; [`Bare`] is the door for a lone code.
//!
//! A field read with `vike_errors::error_or_none` (an error this build cannot read is no error) takes only the
//! writer: `serialize_with = "vike_errors::code_serde::option::serialize"` (`nested::option::serialize`,
//! `boxed::option::serialize` for those). A holder that derives `schemars::JsonSchema`
//! names the field's own type beside it (`schemars(with = "..")`), since schemars reads a serde `with` as a type.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::CodeView;

/// `code`: its words in a display scope, else its wire form.
///
/// # Errors
/// The serializer's own.
pub fn serialize<T: CodeView, S: Serializer>(code: &T, serializer: S) -> Result<S::Ok, S::Error> {
    if let Some(words) =
        crate::display::words_key().and_then(|key| crate::taught_words(key, &code.code()))
    {
        return serializer.serialize_str(&words);
    }
    code.write_wire(serializer)
}

/// A code's wire form, read.
///
/// # Errors
/// The deserializer's own.
pub fn deserialize<'de, T: CodeView, D: Deserializer<'de>>(reader: D) -> Result<T, D::Error> {
    T::read_wire(reader)
}

/// **A lone code as a serde value**, written through [`serialize`] and read through [`deserialize`]: what a writer
/// or a reader of one code that is no struct's field holds (`serde_json::to_string(&Bare(&code))`). Transparent: its
/// bytes are the code's.
pub struct Bare<T>(pub T);

impl<T: CodeView> Serialize for Bare<&T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}

impl<'de, T: CodeView> Deserialize<'de> for Bare<T> {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        T::read_wire(reader).map(Bare)
    }
}

/// A code written as a value of its own in its wire form, with no display scope asked: a code a param carries
/// (`crate::param_wire`), whose holder already chose words or numbers.
pub(crate) struct WireWrite<'a, T>(pub(crate) &'a T);

impl<T: CodeView> Serialize for WireWrite<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.write_wire(serializer)
    }
}

/// An `Option` of a code.
pub mod option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Bare;
    use crate::CodeView;

    /// `code` through [`super::serialize`], `None` as serde writes it.
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<T: CodeView, S: Serializer>(
        code: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        code.as_ref().map(Bare).serialize(serializer)
    }

    /// An optional code's wire form, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, T: CodeView, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Option<T>, D::Error> {
        Ok(Option::<Bare<T>>::deserialize(reader)?.map(|code| code.0))
    }
}

/// A `Vec` of codes.
pub mod vec {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Bare;
    use crate::CodeView;

    /// Each code through [`super::serialize`].
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<T: CodeView, S: Serializer>(
        codes: &[T],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(codes.iter().map(Bare))
    }

    /// The codes' wire forms, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, T: CodeView, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Vec<T>, D::Error> {
        Ok(Vec::<Bare<T>>::deserialize(reader)?.into_iter().map(|code| code.0).collect())
    }
}

/// A `Box` of a code.
pub mod boxed {
    /// An `Option` of a boxed code (a frame that rides an `Err`, `vike_hub_protocol::HubRefusal`'s `error`), read with
    /// `vike_errors::error_or_none`: the writer alone.
    pub mod option {
        use serde::{Serialize, Serializer};

        use crate::CodeView;
        use crate::code_serde::Bare;

        /// The boxed code through [`crate::code_serde::serialize`], `None` as serde writes it.
        ///
        /// # Errors
        /// The serializer's own.
        pub fn serialize<T: CodeView, S: Serializer>(
            code: &Option<Box<T>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            code.as_deref().map(Bare).serialize(serializer)
        }
    }
}

/// A [`crate::NestedError`]: its code through [`serialize`].
pub mod nested {
    use serde::{Deserializer, Serializer};

    use crate::NestedError;

    /// The nested code: its words in a display scope, else its wire form.
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<S: Serializer>(code: &NestedError, serializer: S) -> Result<S::Ok, S::Error> {
        super::serialize(&code.written(), serializer)
    }

    /// A nested code's wire form, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, D: Deserializer<'de>>(reader: D) -> Result<NestedError, D::Error> {
        NestedError::read_wire(reader)
    }

    /// An `Option` of a [`crate::NestedError`] (an event's `error`, read with `vike_errors::error_or_none`).
    pub mod option {
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        use crate::NestedError;
        use crate::code_serde::Bare;
        use crate::interned::NestedRead;

        /// The nested code through [`crate::code_serde::serialize`], `None` as serde writes it.
        ///
        /// # Errors
        /// The serializer's own.
        pub fn serialize<S: Serializer>(
            code: &Option<NestedError>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            code.map(NestedError::written).as_ref().map(Bare).serialize(serializer)
        }

        /// An optional nested code's wire form, read.
        ///
        /// # Errors
        /// The deserializer's own.
        pub fn deserialize<'de, D: Deserializer<'de>>(
            reader: D,
        ) -> Result<Option<NestedError>, D::Error> {
            Ok(Option::<NestedRead>::deserialize(reader)?.map(|code| code.0))
        }
    }
}
