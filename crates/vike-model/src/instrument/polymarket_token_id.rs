//! **A Polymarket outcome token's id** ([`PolymarketTokenId`]): the ERC-1155 id of one outcome of one market, a
//! uint256, which the venue writes as DECIMAL text everywhere it names one (the CLOB's `token_id` and `asset_id`, Gamma's
//! `clobTokenIds`, the data-api's `asset`, the user and market channels), and the chain as a 32-byte word.
//!
//! Text becomes this value once, at the door it enters by, and is text again only at a boundary (a request, a wire, a
//! store, a log). The word rules:
//!
//! - [`PolymarketTokenId::from_word`] reads the canonical decimal EXACTLY: ASCII digits, no sign, no whitespace, no
//!   leading zero (`0` alone is zero), at most 2^256 − 1. Anything else is refused, never trimmed or wrapped.
//! - [`PolymarketTokenId::word`] (and `Display`) writes that decimal back, so `word(from_word(s)) == s` for every
//!   word the venue sends. Serde writes and reads the word as a string, so a field that turns from text into this
//!   type keeps its bytes in JSON and msgpack alike.
//! - The 32 bytes are the uint256 BIG-ENDIAN ([`PolymarketTokenId::to_be_bytes`]): what an EIP-712 order field and an
//!   on-chain log word hold, so neither re-reads the text. `Ord` is therefore the NUMERIC order, which is not the
//!   text order of the decimals (`9` < `10`): a site that sorts token ids as text sorts by [`PolymarketTokenId::word`].
//!
//! There is no `FromStr`, no `From<&str>` and no `Deref<Target = str>`: a parse is spelled `from_word` at its door.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One Polymarket outcome token's id: a uint256, its 32 bytes big-endian. The module doc has the word rules.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(with = "String"))]
pub struct PolymarketTokenId([u8; 32]);

/// Why a text is no [`PolymarketTokenId`] word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolymarketTokenIdError {
    /// The text is empty.
    Empty,
    /// The text holds something other than ASCII digits (a sign, a space, a `0x`, a letter).
    NotDecimal,
    /// The text starts with `0` and is longer than `0`: not the venue's spelling of any id.
    LeadingZero,
    /// The number is larger than 2^256 − 1.
    TooLarge,
}

impl fmt::Display for PolymarketTokenIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "a Polymarket token id is a decimal number, and the text is empty",
            Self::NotDecimal => "a Polymarket token id is written in decimal digits only",
            Self::LeadingZero => "a Polymarket token id is written with no leading zero",
            Self::TooLarge => "a Polymarket token id is at most 2^256 - 1",
        })
    }
}

impl std::error::Error for PolymarketTokenIdError {}

/// The most digits one `u64` limb takes in one step: 10^19 < 2^64.
const CHUNK_DIGITS: usize = 19;
const CHUNK: u64 = 10_000_000_000_000_000_000;
/// 2^256 − 1 has 78 decimal digits.
const MAX_DIGITS: usize = 78;

impl PolymarketTokenId {
    /// The id whose uint256 is `bytes`, big-endian (an on-chain word, an EIP-712 field).
    #[must_use]
    pub const fn from_be_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The uint256, big-endian.
    #[must_use]
    pub const fn to_be_bytes(self) -> [u8; 32] {
        self.0
    }

    /// The id the venue's decimal `word` names (the module doc's rules: exact, canonical, at most 2^256 − 1).
    ///
    /// # Errors
    /// Why `word` is no token id.
    pub fn from_word(word: &str) -> Result<Self, PolymarketTokenIdError> {
        let digits = word.as_bytes();
        match digits {
            [] => return Err(PolymarketTokenIdError::Empty),
            _ if !digits.iter().all(u8::is_ascii_digit) => {
                return Err(PolymarketTokenIdError::NotDecimal);
            }
            [b'0'] => return Ok(Self([0; 32])),
            [b'0', ..] => return Err(PolymarketTokenIdError::LeadingZero),
            _ if digits.len() > MAX_DIGITS => return Err(PolymarketTokenIdError::TooLarge),
            _ => {}
        }
        // Little-endian u64 limbs; each chunk of up to 19 digits is one multiply-and-add over the four.
        let mut limbs = [0u64; 4];
        for chunk in digits.chunks(CHUNK_DIGITS) {
            let value = chunk.iter().fold(0u64, |v, d| v * 10 + u64::from(d - b'0'));
            let scale = 10u64.pow(chunk.len() as u32);
            let mut carry = u128::from(value);
            for limb in &mut limbs {
                let wide = u128::from(*limb) * u128::from(scale) + carry;
                *limb = wide as u64;
                carry = wide >> 64;
            }
            if carry != 0 {
                return Err(PolymarketTokenIdError::TooLarge);
            }
        }
        let mut bytes = [0u8; 32];
        for (at, limb) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(limbs.iter().rev()) {
            *at = limb.to_be_bytes();
        }
        Ok(Self(bytes))
    }

    /// The venue's decimal word: canonical, no leading zero. Allocates (a boundary); `Display` writes the same text
    /// without allocating.
    #[must_use]
    pub fn word(&self) -> String {
        self.to_string()
    }

    /// The decimal in chunks of 19 digits, least significant first, and how many chunks are used (at least one).
    fn decimal_chunks(&self) -> ([u64; 5], usize) {
        let mut limbs = [0u64; 4];
        for (limb, at) in limbs.iter_mut().rev().zip(self.0.as_chunks::<8>().0) {
            *limb = u64::from_be_bytes(*at);
        }
        let mut chunks = [0u64; 5];
        let mut used = 0;
        loop {
            let mut rem = 0u128;
            for limb in limbs.iter_mut().rev() {
                let current = (rem << 64) | u128::from(*limb);
                *limb = (current / u128::from(CHUNK)) as u64;
                rem = current % u128::from(CHUNK);
            }
            chunks[used] = rem as u64;
            used += 1;
            if limbs == [0; 4] {
                return (chunks, used);
            }
        }
    }
}

impl fmt::Display for PolymarketTokenId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (chunks, used) = self.decimal_chunks();
        write!(f, "{}", chunks[used - 1])?;
        chunks[..used - 1].iter().rev().try_for_each(|chunk| write!(f, "{chunk:019}"))
    }
}

impl fmt::Debug for PolymarketTokenId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PolymarketTokenId({self})")
    }
}

impl Serialize for PolymarketTokenId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PolymarketTokenId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Word;
        impl serde::de::Visitor<'_> for Word {
            type Value = PolymarketTokenId;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Polymarket token id, its decimal word as a string")
            }
            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Self::Value, E> {
                PolymarketTokenId::from_word(word)
                    .map_err(|why| E::custom(format_args!("`{word}`: {why}")))
            }
        }
        deserializer.deserialize_str(Word)
    }
}
