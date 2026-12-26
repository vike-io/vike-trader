//! **[`Asset`]: an asset or currency code as a VALUE** (`USDT`, `BTC`, `BNB`, `EUR`, `FDUSD`): what a commission
//! is charged in, what a contract settles in, what an account keeps its money in. The identity seam's money
//! type: a code becomes an `Asset` ONCE, where it enters (a venue's answer, a catalog fact, a setting), and is
//! text again only at a text door (serde, a log line, a report). No lookup by name inside the core: two codes
//! compare as one word of bytes, never as text (the owner, 2026-11-27).
//!
//! **The word is held inline and exactly**, as the venue wrote it (no trim, no case fold: `usdt` is not
//! `USDT`, as it was not when the field was a `String`), in [`Asset::MAX_LEN`] bytes, zero-padded, after its
//! length. Seven bytes cover every code a commission, a settlement or an account is stated in (MEASURED: the longest
//! commission, settle or margin asset in the tree's venue fixtures is four bytes, `USDC`, `EGLD`, `USD1`; the venues'
//! quote and settle coins run to five, `FDUSD`, `USDT0`; a spot fill's commission in the BASE coin is restated in the
//! quote by the spot bridges, `vike_bridge_core::event_map::spot_base_commission_net`'s callers, so the long tail of
//! coin names reaches a fill only on the arms that keep the base coin as stated: a zero or rebate commission, and a
//! base-fee sell on bybit, okx and hyperliquid). The value is ONE aligned word, eight bytes, and `Option<Asset>` is eight
//! too (the length is never zero): the interned name it replaced was one word, so a fill moves, compares and
//! hashes what it did, and a `FillEvent` is the size it was. MEASURED (F0): a ten-byte unaligned form cost
//! the fill path two moves per copy of a fill.
//!
//! **A longer word is held too, never dropped**: a code past [`Asset::MAX_LEN`] (up to [`Asset::MAX_WORD_LEN`])
//! is kept whole in this process's long-word table (each distinct word once, leaked, never freed, the rule
//! `vike_marketdata::Symbol`'s table keeps for a bounded set of names), and the value names it by its row
//! ([`Asset::is_long`]). It compares, hashes, prints and serializes as its word like any other, so its commission is
//! attributed to it and the bytes it writes are the word; the fold says it once per venue and word, and the table's
//! size is a node's `long_asset_words_held` ([`Asset::long_words_held`]). A row is the process's own: the value never crosses a process or a
//! strategy file as anything but its word.
//!
//! **No `Default`, no `Deref<Target = str>`, no `Borrow<str>`.** An asset that is not stated is
//! `Option::<Asset>::None`, never an empty word; a table keyed by `Asset` is looked up by an `Asset`.
//! [`Asset::word`] is the text, [`Asset::from_word`] the one door in; [`asset_word`] is the text of an
//! `Option<Asset>` field (`""` when unstated, what the field read when it was text).
//!
//! **Serialized as the word, byte for byte, in every format** (JSON and msgpack alike: `serialize_str`), so a
//! journal, a snapshot, a frame and a fixture read and write what they did when the field was text. A plain
//! `Asset` reads only a word it can hold; an `Option<Asset>` field written as the word or nothing
//! ([`asset_stated`]) reads `""` as unstated, and a text past [`Asset::MAX_WORD_LEN`] (no code, a malformed
//! reply) as unstated too, so a record cannot become unreadable over it.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU8;
use std::sync::{Mutex, PoisonError};

use super::currency::{DEFAULT_CURRENCY, USDC, USDT};

/// An asset or currency code: up to [`Asset::MAX_LEN`] bytes held inline, a longer one by its row in the
/// long-word table (the module doc).
#[derive(Clone, Copy)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(with = "String"))]
#[repr(C, align(8))]
pub struct Asset {
    /// The word's length: never zero, which is `Option<Asset>`'s niche; [`LONG`] for a long word.
    len: NonZeroU8,
    /// The word's bytes, zero-padded past `len`; a long word's row, little-endian, in the first four.
    bytes: [u8; Asset::MAX_LEN],
}

/// `Asset::len` of a long word (an inline length is 1 to [`Asset::MAX_LEN`]).
const LONG: NonZeroU8 = NonZeroU8::MAX;

/// The most distinct long words a process holds; one past it reads as unstated (the module doc's table).
const MAX_LONG_WORDS: usize = 4096;

/// The long-word table: each word longer than [`Asset::MAX_LEN`] once, in the order first met.
static LONG_WORDS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// `word`'s row in the long-word table, entered on the first sight; `None` once the table is full.
#[cold]
#[inline(never)]
fn long_asset(word: &str) -> Option<Asset> {
    let mut table = LONG_WORDS.lock().unwrap_or_else(PoisonError::into_inner);
    let row = match table.iter().position(|held| *held == word) {
        Some(row) => row,
        None if table.len() < MAX_LONG_WORDS => {
            table.push(Box::leak(Box::from(word)));
            table.len() - 1
        }
        None => return None,
    };
    let [a, b, c, d] = u32::try_from(row).ok()?.to_le_bytes();
    Some(Asset { len: LONG, bytes: [a, b, c, d, 0, 0, 0] })
}

/// The long word at `row` (`""` for a row this process never entered, which no value names).
#[cold]
#[inline(never)]
fn long_word(row: [u8; 4]) -> &'static str {
    let table = LONG_WORDS.lock().unwrap_or_else(PoisonError::into_inner);
    usize::try_from(u32::from_le_bytes(row))
        .ok()
        .and_then(|row| table.get(row).copied())
        .unwrap_or_default()
}

// One aligned word, and no bigger as an option: the module doc's size claim.
const _: () = assert!(std::mem::size_of::<Asset>() == 8 && std::mem::align_of::<Asset>() == 8);
const _: () = assert!(std::mem::size_of::<Option<Asset>>() == 8);
// The constants are their words (`Asset::named`'s fallback is never taken).
const _: () = assert!(
    Asset::inline(DEFAULT_CURRENCY).is_some()
        && Asset::inline(USDC).is_some()
        && Asset::inline(USDT).is_some()
);

impl Asset {
    /// The longest code held INLINE, in bytes; a longer one is a long word (the module doc).
    pub const MAX_LEN: usize = 7;

    /// The longest word held at all, in bytes (`vike_marketdata::Symbol::MAX_READ_LEN`'s bound): a longer text is
    /// no code but a malformed reply.
    pub const MAX_WORD_LEN: usize = 256;

    /// US dollars ([`DEFAULT_CURRENCY`]).
    pub const USD: Asset = Asset::named(DEFAULT_CURRENCY);
    /// USD Coin ([`USDC`]).
    pub const USDC: Asset = Asset::named(USDC);
    /// Tether ([`USDT`]).
    pub const USDT: Asset = Asset::named(USDT);

    /// The asset `word`, as written: inline up to [`Self::MAX_LEN`] bytes, a long word up to
    /// [`Self::MAX_WORD_LEN`]; `None` for an empty word, a longer text, or a long word past the table's bound.
    #[inline]
    #[must_use]
    pub fn from_word(word: &str) -> Option<Asset> {
        match Asset::inline(word) {
            Some(asset) => Some(asset),
            None if (Self::MAX_LEN + 1..=Self::MAX_WORD_LEN).contains(&word.len()) => {
                long_asset(word)
            }
            None => None,
        }
    }

    /// The inline asset `word`: `None` for an empty word or one longer than [`Self::MAX_LEN`] bytes.
    const fn inline(word: &str) -> Option<Asset> {
        let text = word.as_bytes();
        if text.len() > Self::MAX_LEN {
            return None;
        }
        let mut bytes = [0u8; Self::MAX_LEN];
        let mut i = 0;
        while i < text.len() {
            bytes[i] = text[i];
            i += 1;
        }
        match NonZeroU8::new(text.len() as u8) {
            Some(len) => Some(Asset { len, bytes }),
            None => None,
        }
    }

    /// A constant's asset: [`Self::inline`] of a word the `const` assertion above holds to be one.
    const fn named(word: &str) -> Asset {
        match Asset::inline(word) {
            Some(asset) => asset,
            None => Asset { len: NonZeroU8::MIN, bytes: [0; Asset::MAX_LEN] },
        }
    }

    /// The whole value as one word, the length its low byte: what `Eq`, `Hash` and [`Self::is_dollar`] read.
    #[inline]
    const fn as_u64(self) -> u64 {
        let b = self.bytes;
        u64::from_le_bytes([self.len.get(), b[0], b[1], b[2], b[3], b[4], b[5], b[6]])
    }

    /// Whether the code is longer than [`Self::MAX_LEN`]: held whole in the long-word table (the module doc).
    #[inline]
    #[must_use]
    pub fn is_long(self) -> bool {
        self.len == LONG
    }

    /// How many distinct long words this process holds: each a code past [`Self::MAX_LEN`] that a door (a venue's
    /// answer, a journal, a snapshot) met. A node's frame shows it as `long_asset_words_held`; nothing in the fold reads it.
    #[must_use]
    pub fn long_words_held() -> usize {
        LONG_WORDS.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The word, as it was written.
    #[inline]
    #[must_use]
    pub fn word(&self) -> &str {
        if self.is_long() {
            let [a, b, c, d, ..] = self.bytes;
            return long_word([a, b, c, d]);
        }
        // The bytes are a whole `&str` (`inline` never cuts one), so this never answers the fallback.
        std::str::from_utf8(&self.bytes[..usize::from(self.len.get())]).unwrap_or_default()
    }

    /// Whether the code is one of the three dollar labels a venue states its money in, compared as written
    /// ([`crate::DOLLAR_LABELS`]: `USD`, `USDC`, `USDT`): a commission or a balance in one of them is in dollars.
    #[inline]
    #[must_use]
    pub fn is_dollar(self) -> bool {
        const DOLLARS: [u64; 3] = [Asset::USD.as_u64(), Asset::USDC.as_u64(), Asset::USDT.as_u64()];
        let word = self.as_u64();
        word == DOLLARS[0] || word == DOLLARS[1] || word == DOLLARS[2]
    }
}

impl PartialEq for Asset {
    /// One word compare (the bytes past the length are zero, so the word is the text; a long word has one row).
    #[inline]
    fn eq(&self, other: &Asset) -> bool {
        self.as_u64() == other.as_u64()
    }
}

impl Eq for Asset {}

/// The text of an `Option<Asset>` field: its word, or `""` when no asset is stated (what the field read when it
/// was text). A text door only: a log line, a report, a store column, a venue's wire.
#[inline]
#[must_use]
pub fn asset_word(asset: &Option<Asset>) -> &str {
    asset.as_ref().map_or("", Asset::word)
}

impl Hash for Asset {
    /// The value as one word (a word-at-a-time hasher takes one step, as an interned name's stored hash did).
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.as_u64());
    }
}

impl fmt::Display for Asset {
    /// The bare word, padding honoured.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.word())
    }
}

impl fmt::Debug for Asset {
    /// The word QUOTED, as a `String` prints, so a `{:?}` of a row reads as it did when the field was text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.word(), f)
    }
}

impl serde::Serialize for Asset {
    /// The word; on a lease that numbers names, its number there (`crate::lease_names`).
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::put(
                crate::lease_names::asset_number(Some(*self)),
                serializer,
            );
        }
        serializer.serialize_str(self.word())
    }
}

/// What a refused word was expected to be ([`Asset::MAX_WORD_LEN`] spelled out: a test holds the two equal).
const NOT_AN_ASSET: &str = "an asset code of 1 to 256 bytes";

/// Reads a word as text, from a string or msgpack bytes; `Value` is what a word becomes.
struct WordVisitor<F>(F);

impl<'de, T, F: FnOnce(&str) -> Option<T>> serde::de::Visitor<'de> for WordVisitor<F> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(NOT_AN_ASSET)
    }

    fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<T, E> {
        (self.0)(word)
            .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(word), &NOT_AN_ASSET))
    }

    fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<T, E> {
        let word = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &"utf-8 text"))?;
        self.visit_str(word)
    }
}

impl<'de> serde::Deserialize<'de> for Asset {
    /// Only a word it can hold: an empty or over-long one is refused. On a lease that numbers names, the asset its
    /// number was declared as.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Asset, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get(deserializer, |n| {
                // not-a-refusal: `0` is no asset, which a plain `Asset` never is: a peer program's bug
                crate::lease_names::asset_of(n)?.ok_or_else(|| "an asset of number 0".to_string())
            });
        }
        deserializer.deserialize_str(WordVisitor(Asset::from_word))
    }
}

/// serde of an `Option<Asset>` field that crosses as the WORD, `""` when unstated (`#[serde(with = ..)]`; with
/// `skip_serializing_if = "Option::is_none"` where the field was skipped when empty). Reads `""`, and a word no
/// `Asset` can hold, as unstated (the module doc).
pub mod asset_stated {
    use super::{Asset, WordVisitor, asset_word};

    /// The word, or `""`; on a lease that numbers names, its number there, `0` when unstated (`crate::lease_names`).
    pub fn serialize<S: serde::Serializer>(
        asset: &Option<Asset>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::put(crate::lease_names::asset_number(*asset), serializer);
        }
        serializer.serialize_str(asset_word(asset))
    }

    /// `None` for `""` and for a word no `Asset` holds; on a lease that numbers names, `None` for `0`.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Asset>, D::Error> {
        if crate::orders::client_id::names_numbered() {
            return crate::lease_names::get(deserializer, crate::lease_names::asset_of);
        }
        deserializer.deserialize_str(WordVisitor(|word: &str| Some(Asset::from_word(word))))
    }
}

#[path = "asset_tests.rs"]
#[cfg(test)]
mod asset_tests;
