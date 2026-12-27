//! **A code-holding serde field's one writer** (the refusal frame's spec, §4.6): `#[serde(with =
//! "vike_errors::code_serde")]` on a field that holds an [`crate::ErrorCode`] or a [`crate::KeptError`], and
//! [`option`], [`vec`], [`boxed`] and [`nested`] for the wrappers and a [`crate::NestedError`]. It writes the code's
//! wire form, the bytes its own serde writes, unless a display scope asks for its words
//! ([`crate::display::within_words`]). Not used yet: PR 1b moves the ~81 fields onto it and takes the codes' serde
//! derives away.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::CodeView;

/// `code`: its words in a display scope, else its wire form.
///
/// # Errors
/// The serializer's own.
pub fn serialize<T: CodeView + Serialize, S: Serializer>(
    code: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if let Some(words) =
        crate::display::words_key().and_then(|key| crate::taught_words(key, &code.code()))
    {
        return serializer.serialize_str(&words);
    }
    code.serialize(serializer)
}

/// A code's wire form, read.
///
/// # Errors
/// The deserializer's own.
pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    reader: D,
) -> Result<T, D::Error> {
    T::deserialize(reader)
}

/// One code through [`serialize`], for the wrappers.
struct Scoped<'a, T>(&'a T);

impl<T: CodeView + Serialize> Serialize for Scoped<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}

/// An `Option` of a code.
pub mod option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::CodeView;

    /// `code` through [`super::serialize`], `None` as serde writes it.
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<T: CodeView + Serialize, S: Serializer>(
        code: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        code.as_ref().map(super::Scoped).serialize(serializer)
    }

    /// An optional code's wire form, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Option<T>, D::Error> {
        Option::<T>::deserialize(reader)
    }
}

/// A `Vec` of codes.
pub mod vec {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::CodeView;

    /// Each code through [`super::serialize`].
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<T: CodeView + Serialize, S: Serializer>(
        codes: &[T],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(codes.iter().map(super::Scoped))
    }

    /// The codes' wire forms, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Vec<T>, D::Error> {
        Vec::<T>::deserialize(reader)
    }
}

/// A `Box` of a code.
pub mod boxed {
    use core::ops::Deref;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::CodeView;

    /// The boxed code through [`super::serialize`].
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<B, S>(code: &B, serializer: S) -> Result<S::Ok, S::Error>
    where
        B: Deref,
        B::Target: CodeView + Serialize + Sized,
        S: Serializer,
    {
        super::serialize(&**code, serializer)
    }

    /// A boxed code's wire form, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        reader: D,
    ) -> Result<Box<T>, D::Error> {
        Box::<T>::deserialize(reader)
    }
}

/// A [`crate::NestedError`]: its code through [`serialize`].
pub mod nested {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::NestedError;

    /// The nested code: its words in a display scope, else its wire form.
    ///
    /// # Errors
    /// The serializer's own.
    pub fn serialize<S: Serializer>(code: &NestedError, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(words) =
            crate::display::words_key().and_then(|key| crate::taught_words(key, &code.written()))
        {
            return serializer.serialize_str(&words);
        }
        code.serialize(serializer)
    }

    /// A nested code's wire form, read.
    ///
    /// # Errors
    /// The deserializer's own.
    pub fn deserialize<'de, D: Deserializer<'de>>(reader: D) -> Result<NestedError, D::Error> {
        NestedError::deserialize(reader)
    }
}
