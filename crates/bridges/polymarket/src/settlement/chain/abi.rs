//! `chain`'s pure hex / ABI helpers: 32-byte words, addresses, uint256 token ids and log fields.

use serde_json::Value;
use vike_model::PolymarketTokenId;

// ---------------------------------------------------------------------------------------------
// Pure hex / ABI helpers (no dependency beyond `hex`, already a crate dep)
// ---------------------------------------------------------------------------------------------

/// Strip `0x` and lowercase.
pub(super) fn clean(s: &str) -> String {
    s.strip_prefix("0x").unwrap_or(s).to_ascii_lowercase()
}

/// Split an ABI data blob into 32-byte words (hex, no `0x`). A trailing partial word is dropped —
/// real ABI data is always word-aligned, and a truncated body must not panic.
pub fn data_words(data: &str) -> Vec<String> {
    let d = clean(data);
    d.as_bytes()
        .chunks(64)
        .filter(|c| c.len() == 64)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect()
}

/// One 32-byte word → `u128`. The high 16 bytes MUST be zero: every value this module reads
/// (payouts, 6-decimal token amounts, slot counts, index sets) fits comfortably, and silently
/// truncating a genuinely-256-bit value would fabricate a number. Token IDS are the one true
/// 256-bit field and go through [`u256_word_to_token_id`] instead.
pub fn word_u128(w: &str) -> Result<u128, String> {
    let w = clean(w);
    if w.len() != 64 || !w.is_ascii() {
        return Err(format!("expected a 32-byte word, got {} hex chars", w.len()));
    }
    if w[..32].bytes().any(|b| b != b'0') {
        return Err(format!("word exceeds u128: 0x{w}"));
    }
    u128::from_str_radix(&w[32..], 16).map_err(|e| format!("bad hex word: {e}"))
}

/// One 32-byte word → a lower-case `0x…` 20-byte address (the right-aligned convention every
/// indexed `address` topic uses).
pub fn word_address(w: &str) -> Result<String, String> {
    let w = clean(w);
    if w.len() != 64 || !w.is_ascii() {
        return Err(format!("expected a 32-byte word, got {} hex chars", w.len()));
    }
    Ok(format!("0x{}", &w[24..]))
}

/// One 32-byte word → the ERC-1155 outcome token id it holds: the chain's door. The word's 32 bytes ARE the
/// uint256 ([`PolymarketTokenId::from_be_bytes`]), and its decimal word is exactly how Polymarket spells the id
/// everywhere else in this crate (`/v2/positions` `token_id`, the CLOB `asset_id`, and therefore the vike
/// `symbol`), so nothing here re-spells the hex as text.
pub fn u256_word_to_token_id(w: &str) -> Result<PolymarketTokenId, String> {
    let w = clean(w);
    if w.len() != 64 {
        return Err(format!("expected a 32-byte word, got {} hex chars", w.len()));
    }
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(&w, &mut bytes).map_err(|e| format!("bad hex word: {e}"))?;
    Ok(PolymarketTokenId::from_be_bytes(bytes))
}

/// A dynamic `uint256[]` living at `words[head]`'s offset → its elements. The offset is measured in
/// BYTES from the start of the data section (so `/32` is the word index), which is what makes the
/// decoders self-checking: a wrong layout assumption lands on a nonsense offset and errors instead
/// of returning plausible garbage.
pub(super) fn dyn_array(words: &[String], head: usize) -> Result<Vec<u128>, String> {
    let off = word_u128(words.get(head).ok_or("array head word missing")?)? as usize;
    if !off.is_multiple_of(32) {
        return Err(format!("array offset {off} is not word-aligned"));
    }
    let at = off / 32;
    let len = word_u128(words.get(at).ok_or("array length word missing")?)? as usize;
    let mut out = Vec::new();
    for i in 0..len {
        out.push(word_u128(words.get(at + 1 + i).ok_or("array element word missing")?)?);
    }
    Ok(out)
}

/// The same, for a `uint256[]` whose elements are 256-bit token IDs.
pub(super) fn dyn_array_ids(
    words: &[String],
    head: usize,
) -> Result<Vec<PolymarketTokenId>, String> {
    let off = word_u128(words.get(head).ok_or("array head word missing")?)? as usize;
    if !off.is_multiple_of(32) {
        return Err(format!("array offset {off} is not word-aligned"));
    }
    let at = off / 32;
    let len = word_u128(words.get(at).ok_or("array length word missing")?)? as usize;
    let mut out = Vec::new();
    for i in 0..len {
        out.push(u256_word_to_token_id(
            words.get(at + 1 + i).ok_or("array element word missing")?,
        )?);
    }
    Ok(out)
}

pub(super) fn log_str(l: &Value, key: &str) -> String {
    l.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

pub(super) fn log_topic(l: &Value, i: usize) -> Result<String, String> {
    l.get("topics")
        .and_then(|t| t.as_array())
        .and_then(|t| t.get(i))
        .and_then(|t| t.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("log has no topic[{i}]"))
}

pub(super) fn log_u64(l: &Value, key: &str) -> u64 {
    l.get(key)
        .and_then(|v| v.as_str())
        .and_then(|s| u64::from_str_radix(clean(s).as_str(), 16).ok())
        .unwrap_or(0)
}
