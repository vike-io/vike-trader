//! **A decode failure of our own bytes, typed** (the refusal frame's spec, v7 R3): [`DecodeFailure`], the category
//! a hub's wire, a child pipe or a saved run's JSON failed with, worded by [`DECODE_FAILURES`] (vocabulary
//! [`DECODE_FAILURE_VOCABULARY`], listed in `vike_model::VOCABULARIES`), so a codec's library words never travel; and
//! [`decode_refusal`], the slot a refusing `Deserialize` leaves its own code in for the decode site to nest.

use crate::{AsParam, EnumCode, ParamValue, Vocabulary};

/// [`DECODE_FAILURES`]' number in `vike_model::VOCABULARIES`.
pub const DECODE_FAILURE_VOCABULARY: u16 = 11;

/// What kind of failure a decode of our own bytes was. Its code is its place in [`DecodeFailure::ALL`],
/// append-only; the byte offset, where known, is its user's own field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecodeFailure {
    /// Bytes that are no value of the format (a JSON or msgpack syntax error).
    Syntax,
    /// A value of the format that is not the type read (a missing field, a wrong kind, a refused value).
    Data,
    /// The bytes ended inside a value.
    Eof,
    /// A compressed body that does not decompress.
    Compression,
    /// A value that did not encode.
    Encode,
}

impl DecodeFailure {
    /// Every category, a code being its place here: APPEND-ONLY.
    pub const ALL: [DecodeFailure; 5] = [
        DecodeFailure::Syntax,
        DecodeFailure::Data,
        DecodeFailure::Eof,
        DecodeFailure::Compression,
        DecodeFailure::Encode,
    ];

    /// Its code: its place in [`DecodeFailure::ALL`].
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }

    /// Its words, as [`DECODE_FAILURES`] renders it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            DecodeFailure::Syntax => "malformed bytes",
            DecodeFailure::Data => "a value of the wrong shape",
            DecodeFailure::Eof => "bytes cut short",
            DecodeFailure::Compression => "a body that does not decompress",
            DecodeFailure::Encode => "a value that does not encode",
        }
    }
}

fn decode_failure_word(code: u16) -> Option<String> {
    DecodeFailure::ALL.get(usize::from(code)).map(|failure| failure.word().to_string())
}

/// The words of [`DecodeFailure`]'s codes.
pub static DECODE_FAILURES: Vocabulary =
    Vocabulary::new(DECODE_FAILURE_VOCABULARY, decode_failure_word);

impl AsParam for DecodeFailure {
    fn as_param(&self) -> ParamValue {
        DECODE_FAILURES.teach();
        ParamValue::Enum(EnumCode(DECODE_FAILURE_VOCABULARY, self.code()))
    }
}

/// **The code a refusing `Deserialize` leaves for its decode site** (`vike_model::AccountLabel`'s parse, PR 7): a
/// thread-local slot, armed only inside [`decode_refusal::scope`], so a `Deserialize` that refuses with a code of its
/// own [`decode_refusal::put`]s it there and the site that decoded nests it in its own refusal. Outside a scope a
/// `put` is dropped.
pub mod decode_refusal {
    use std::cell::Cell;

    use crate::ErrorCode;

    thread_local! {
        // `None`: no scope; `Some(None)`: a scope, nothing put; `Some(Some(code))`: a scope, `code` put last.
        static SLOT: Cell<Option<Option<ErrorCode>>> = const { Cell::new(None) };
    }

    /// `decode` run in a scope: its value, or its error with the code a `Deserialize` inside it put last. A code put
    /// by a branch that failed before a later one succeeded (an untagged enum's) goes with the success, unread. The
    /// slot an outer scope armed is restored, even on a panic.
    ///
    /// # Errors
    /// `decode`'s error and the code put inside it, if any, boxed: inline it would make every decode's error 144 bytes
    /// larger (clippy's `result_large_err`).
    pub fn scope<T, E>(
        decode: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, (E, Option<Box<ErrorCode>>)> {
        struct Restore(Option<Option<ErrorCode>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                SLOT.with(|slot| slot.set(self.0));
            }
        }
        let _restore = Restore(SLOT.with(|slot| slot.replace(Some(None))));
        let decoded = decode();
        let put = SLOT.with(Cell::get).flatten();
        decoded.map_err(|error| (error, put.map(Box::new)))
    }

    /// Leaves `code` for the decode site, when a [`scope`] is armed on this thread.
    pub fn put(code: ErrorCode) {
        SLOT.with(|slot| {
            if slot.get().is_some() {
                slot.set(Some(Some(code)));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Deserializer};

    use super::decode_refusal;
    use crate::{ErrorCode, ErrorId};

    const REFUSED: ErrorCode = ErrorCode::of(ErrorId(7), []);

    /// A value whose reader refuses anything but `1`, leaving its own code.
    #[derive(Debug)]
    struct One;
    impl<'de> Deserialize<'de> for One {
        fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
            if u8::deserialize(reader)? == 1 {
                return Ok(One);
            }
            decode_refusal::put(REFUSED);
            Err(serde::de::Error::custom("not one"))
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum OneOrAny {
        One(One),
        Any(u8),
    }

    #[test]
    fn a_refusing_reader_leaves_its_code_for_the_scope() {
        let refused = decode_refusal::scope(|| serde_json::from_str::<One>("2"));
        assert_eq!(refused.map_err(|(_, put)| put).unwrap_err(), Some(Box::new(REFUSED)));
        assert!(decode_refusal::scope(|| serde_json::from_str::<One>("1")).is_ok());
    }

    #[test]
    fn an_untagged_branch_that_failed_before_a_success_leaves_no_code() {
        match decode_refusal::scope(|| serde_json::from_str::<OneOrAny>("2")) {
            Ok(OneOrAny::Any(read)) => assert_eq!(read, 2),
            Ok(OneOrAny::One(one)) => panic!("read {one:?}"),
            Err((_, put)) => panic!("refused, put {put:?}"),
        }
        let failed = decode_refusal::scope(|| serde_json::from_str::<One>("true"));
        assert_eq!(failed.map_err(|(_, put)| put).unwrap_err(), None);
    }

    #[test]
    fn a_put_outside_a_scope_is_dropped() {
        decode_refusal::put(REFUSED);
        let failed = decode_refusal::scope(|| serde_json::from_str::<One>("true"));
        assert_eq!(failed.map_err(|(_, put)| put).unwrap_err(), None);
    }
}
