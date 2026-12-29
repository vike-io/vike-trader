//! An ORDER CLIENT ID in a typed record (journal format 39, decision 0316): our own ids as NUMBERS, the text only at
//! the venue (the owner's rule that text lives at the boundary; the ruling on the spec's Q2, 2026-12-02).
//!
//! Every id our generator mints, and a core's arm id (`<session>a<n>`, the owner's «A да» of 2026-12-02) and its
//! refusal id (`<session>r<n>`, his «yes» of 2026-12-24: no record holds one a core minted), is a fixed
//! text around ONE number, split by vike-model's ONE split and render ([`OrderIdKeyParts`], the parts the core's key
//! holds, decision 0317): the text before the number, the number and its form (`0` canonical decimal, `1..=12`
//! lower-case base36 zero-padded to that width), the text after it. The split, not the key, decides: an arm whose prefix
//! no key holds inline (a v2 session's) is a foreign key in memory and numbers here all the same.
//!
//! So an id is written as one of three shapes, by its first byte:
//!
//! | tag | bytes | what |
//! |---|---|---|
//! | 0 | none | the empty id (only inside a list: a row writes an empty id absent) |
//! | 1 | `prefix:N`, `form:u8`, `value:u`, `suffix:N` | the text before the number and after it as Name words (one entry per session, strategy or intent), the number itself, and its form |
//! | 2 | `len:u` + bytes | every other id, verbatim: a venue's (`0x…` on Hyperliquid), an operator's, a legacy one |
//!
//! ⚠ An id is written as tag 1 only when its parts render back to the SAME bytes ([`OrderIdKeyParts::split`] checks it
//! at every write), so the read is bit-exact by construction and an id the split misreads is simply written as tag 2.
//! The reader renders the text once; nothing past the codec ever sees the numbers.
//!
//! **An order KEY ([`OrderIdKey`]) writes the bytes its text does** ([`put_key`], [`get_key`]), through the table the
//! writer or reader carries (`Enc::sessions`, `Dec::sessions`): a key of ours as its parts with no text
//! ([`OrderSessionsRender::with_parts`], by construction the split of its text), a foreign key as its text by [`put`],
//! the empty key as tag 0. The read takes tag 1's parts as a key ([`OrderSessionsRead::key_of_parts`]) and parses tag
//! 2's text, through the read face the HOST lends the reader (decision 0317's amendment of 2026-12-28); a writer holds
//! the render face alone. With no table either way a key is refused (a key means something only under its table), but
//! for a walk that keeps no record ([`DecKeys::Skipped`]), which reads and checks a key's bytes and drops them.

#[cfg(doc)]
use vike_model::orders::client_id::OrderSessionsRead;
use vike_model::orders::client_id::{FULL_U_WIDTH, OrderIdKey, OrderIdKeyParts, OrderIdSuffix};

use super::dictionary::{DictHandle, DictKind, SegmentDictionary};
use super::wire::{CodecError, CodecResult, Dec, DecKeys, Enc};

/// Writes `id` in its shape (the module doc's table).
pub(crate) fn put(w: &mut Enc<'_>, id: &str) {
    if id.is_empty() {
        w.byte(0);
        return;
    }
    match OrderIdKeyParts::split(id) {
        Some(parts) => {
            put_parts(w, parts, |d| d.id_for(DictKind::Name, parts.suffix));
        }
        None => {
            w.byte(2);
            w.bytes(id.as_bytes());
        }
    }
}

/// Tag 1: `parts` as numbers, the suffix's id given by `suffix` AFTER the prefix's (ids are dense in first use). The
/// prefix's id.
fn put_parts(
    w: &mut Enc<'_>,
    parts: OrderIdKeyParts<'_>,
    suffix: impl FnOnce(&mut SegmentDictionary) -> u32,
) -> u32 {
    let prefix = w.dict.id_for(DictKind::Name, parts.prefix);
    let suffix = suffix(w.dict);
    put_numbers(w, prefix, parts.form, parts.value, suffix);
    prefix
}

/// Tag 1 of the prefix's id `prefix` and the suffix's id `suffix`.
fn put_numbers(w: &mut Enc<'_>, prefix: u32, form: u8, value: u64, suffix: u32) {
    w.byte(1);
    w.u(u64::from(prefix));
    w.byte(form);
    w.u(value);
    w.u(u64::from(suffix));
}

/// The id of a key's suffix: 0 for none (a v1 id, an arm: the empty word), else the word it writes, found by its
/// numbers after its first use (`SegmentDictionary::id_for_handle`): rendered and hashed once a scope.
fn suffix_id(dict: &mut SegmentDictionary, suffix: OrderIdSuffix) -> u32 {
    if suffix == OrderIdSuffix::NONE {
        return 0;
    }
    dict.id_for_handle(DictHandle::suffix(suffix), || suffix.write())
}

/// Writes `key` as [`put`] writes its text (the module doc): a non-empty key is refused with no table (the empty key
/// is `""` under every table, as its serde is). A key of ours whose session row the scope met is written from the
/// row's noted prefix id and form (`SegmentDictionary::session_row`) and its suffix's id ([`suffix_id`]): no lock
/// taken, no text rendered, nothing hashed.
pub(crate) fn put_key(w: &mut Enc<'_>, key: OrderIdKey) -> CodecResult<()> {
    if key.is_empty() {
        w.byte(0);
        return Ok(());
    }
    let sessions = w.sessions.ok_or(CodecError::Refused)?;
    if key.is_ours()
        && let Some((prefix, form)) = w.dict.session_row(sessions, key.session())
    {
        let suffix = suffix_id(w.dict, key.suffix());
        put_numbers(w, prefix, form, key.number(), suffix);
        return Ok(());
    }
    // the parts are lent under the table's lock: a foreign key renders after it is let go
    let mut ours = false;
    sessions.with_parts_lent(key, &mut |parts| {
        if let Some(parts) = parts {
            let prefix = put_parts(w, parts, |d| suffix_id(d, key.suffix()));
            w.dict.note_session_row(key.session(), prefix, parts.form);
            ours = true;
        }
    });
    if !ours {
        put(w, sessions.render(key).as_str());
    }
    Ok(())
}

/// Reads an id [`put`] wrote, built by `from` out of its text.
pub(crate) fn get<X>(r: &mut Dec<'_>, from: impl FnOnce(&str) -> X) -> CodecResult<X> {
    match r.byte()? {
        0 => Ok(from("")),
        1 => {
            let id = get_parts(r)?.render().ok_or(CodecError::BadText)?;
            Ok(from(id.as_str()))
        }
        2 => Ok(from(r.text()?)),
        _ => Err(CodecError::UnknownCode),
    }
}

/// Tag 1's parts.
fn get_parts<'a>(r: &mut Dec<'a>) -> CodecResult<OrderIdKeyParts<'a>> {
    let prefix = r.u()?;
    let prefix = r.dict.word(DictKind::Name, prefix)?;
    let form = r.byte()?;
    let value = r.u()?;
    let suffix = r.u()?;
    let suffix = r.dict.word(DictKind::Name, suffix)?;
    if form > FULL_U_WIDTH {
        return Err(CodecError::UnknownCode);
    }
    Ok(OrderIdKeyParts { prefix, form, value, suffix })
}

/// Reads a key [`put_key`] (or [`put`], the same bytes) wrote: the key of its text (the module doc), a non-empty one
/// refused with no table, and the empty key for one a walk that keeps no record reads ([`DecKeys::Skipped`]).
pub(crate) fn get_key(r: &mut Dec<'_>) -> CodecResult<OrderIdKey> {
    let tag = r.byte()?;
    if tag == 0 {
        return Ok(OrderIdKey::EMPTY);
    }
    let sessions = match r.keys {
        DecKeys::Table(sessions) => Some(sessions),
        DecKeys::Skipped => None,
        DecKeys::Refused => return Err(CodecError::Refused),
    };
    match tag {
        1 => {
            let parts = get_parts(r)?;
            // parts no text has are refused as `get` refuses them: past the form `get_parts` checks, the render
            // refuses only a number its base36 width cannot hold (so a dropped key's render could refuse nothing)
            if parts.form != 0 && parts.value >= 36u64.pow(u32::from(parts.form)) {
                return Err(CodecError::BadText);
            }
            let Some(sessions) = sessions else { return Ok(OrderIdKey::EMPTY) };
            match sessions.key_of_parts(parts) {
                Some(key) => Ok(key),
                // a suffix no mint writes is a foreign id's: only then is the text rendered
                None => Ok(sessions.parse(parts.render().ok_or(CodecError::BadText)?.as_str())),
            }
        }
        2 => {
            let text = r.text()?;
            Ok(sessions.map_or(OrderIdKey::EMPTY, |sessions| sessions.parse(text)))
        }
        _ => Err(CodecError::UnknownCode),
    }
}

/// Reads a bracket's group STEM ([`get_key`]'s bytes), TYPED (journal format 51): a stem written as its parts is the
/// key its row and `U` make, and one written as its TEXT (format 50 and before, the sender's stem a foreign key then)
/// is keyed as a stem ([`OrderSessionsRead::key_of_stem`]), so an old journal replays the bracket it placed.
pub(crate) fn get_stem_key(r: &mut Dec<'_>) -> CodecResult<OrderIdKey> {
    let key = get_key(r)?;
    match r.keys {
        DecKeys::Table(sessions) if !key.is_ours() && !key.is_empty() => {
            Ok(sessions.key_of_stem(sessions.render(key).as_str()))
        }
        DecKeys::Table(_) | DecKeys::Skipped | DecKeys::Refused => Ok(key),
    }
}
