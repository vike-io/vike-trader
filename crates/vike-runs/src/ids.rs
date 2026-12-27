//! The IDENTITIES a run keeps as text, held typed in memory: a sha256 ([`Sha256`]) and the input key an identical
//! request is answered by ([`InputKey`]). Each is written by serde as the very text it is read from, so no document's
//! bytes move; a stored text that is not the canonical form is KEPT as it was written (the `Unparsed` arm), so an old
//! or hand-edited run still lists and writes back the same.

use std::fmt;

use serde::de::{Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// **A sha256 digest**: its 32 bytes, written as 64 LOWERCASE hex digits (serde and `Display`), the spelling every
/// producer here writes (`vike_hub_protocol::hash::sha256_hex`). Any other text (upper case, another length, a word
/// a test wrote) is [`Sha256::Unparsed`], written back as it was read. Two values are equal exactly when their texts
/// are: only the lowercase spelling parses, so no two texts share a value.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Sha256 {
    /// The 32 bytes of 64 lowercase hex digits.
    Digest([u8; 32]),
    /// A stored text that is not 64 lowercase hex digits, as it was read.
    Unparsed(Box<str>),
}

impl Sha256 {
    /// `text` as a digest when it is 64 lowercase hex digits, else kept as it is.
    pub fn parse(text: &str) -> Sha256 {
        let digit = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        let bytes = text.as_bytes();
        if bytes.len() != 64 {
            return Sha256::Unparsed(text.into());
        }
        let mut digest = [0_u8; 32];
        for (at, byte) in digest.iter_mut().enumerate() {
            match (digit(bytes[2 * at]), digit(bytes[2 * at + 1])) {
                (Some(high), Some(low)) => *byte = (high << 4) | low,
                _ => return Sha256::Unparsed(text.into()),
            }
        }
        Sha256::Digest(digest)
    }

    /// The sha256 of `bytes`: what a strategy text is kept under (`crate::store`'s module doc).
    pub(crate) fn of(bytes: &[u8]) -> Sha256 {
        Sha256::Digest(<sha2::Sha256 as sha2::Digest>::digest(bytes).into())
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Sha256::Digest(digest) => digest.iter().try_for_each(|byte| write!(f, "{byte:02x}")),
            Sha256::Unparsed(text) => f.write_str(text),
        }
    }
}

impl Serialize for Sha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(Sha256Text)
    }
}

/// [`Sha256`]'s reader: a string, parsed ([`Sha256::parse`]).
struct Sha256Text;

impl Visitor<'_> for Sha256Text {
    type Value = Sha256;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sha256 as text")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Sha256, E> {
        Ok(Sha256::parse(text))
    }
}

/// **The INPUT KEY a saved run answers an identical request by** (`detail.input_key`, [`crate::INPUT_KEY`]): the
/// sha256 the backtesthub computes over a request's inputs
/// (`crates/vike-backtesthub/src/backtesthub_server/answer_from_saved.rs`'s module doc), written as its text.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InputKey(pub Sha256);

impl InputKey {
    /// `text` as an input key ([`Sha256::parse`]: a text that is no lowercase sha256 is kept as it is).
    pub fn parse(text: &str) -> InputKey {
        InputKey(Sha256::parse(text))
    }
}

impl fmt::Display for InputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
