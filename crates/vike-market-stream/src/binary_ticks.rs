//! The BINARY tick frames: the per-tick [`StreamDown`] frames as one fixed little-endian body instead of
//! JSON text (`docs/decisions/0167-one-live-data-tube-vike-market-stream-on-a-data-plane-tier.md`'s
//! amendment of 2026-11-19, the owner's yes). The prices still flow gateway -> datahub -> tradehub; only the
//! bytes of one hop change.
//!
//! **Who sends it.** Every sender, on every session (decision 0167's amendment of 2026-12-16: the asks
//! `StreamUp::BinaryTicks` and `StreamUp::KeyedTicks` and their feature words are retired, and the hosting protocols'
//! versions pin both ends to a build that reads these bodies). Only the kinds below are binary; every other frame
//! (control, gaps, bars, the folded book, funding, the seed) is the session's codec form (msgpack between our
//! processes, JSON in a test), its enums as their codes (`crate::wire`).
//!
//! **How a receiver tells them apart: PER FRAME, by the first byte** ([`BINARY_TICKS_MARKER`], a NUL, which no
//! JSON body opens with: the bar-columns rule), so a frame the codec cannot carry may go in the codec form in the
//! same stream ([`decode_stream_down`]).
//!
//! # The body (version 1: the kinds that carry no symbol)
//!
//! Every number little-endian; every `f64` is its eight bits, copied; a string is a `u16` byte length and
//! its UTF-8; a level is `price` then `qty`, bids first, then asks.
//!
//! | bytes | field |
//! |---|---|
//! | 1 | [`BINARY_TICKS_MARKER`] |
//! | 1 | [`BINARY_TICKS_VERSION`] |
//! | 1 | kind: 4 `Mark`, 5 `BarCloseTick`, 6 `Depth` (1 `Quote`, 2 `Trade` and 3 `BookDelta` are version 2's) |
//! | 4 | `k` (`u32`) |
//! | 8 | `sequence` (`u64`) |
//!
//! then, by kind:
//!
//! | kind | fields |
//! |---|---|
//! | `Mark`, `BarCloseTick` | `price` (`f64`); `timestamp` (`i64`) |
//! | `Depth` | `tick_size` (`f64`); `timestamp` (`i64`); bid and ask counts (`u32` each); the levels |
//!
//! Version 1 once carried quotes, trades and book deltas with their symbol's text in every tick; that form was
//! retired on 2026-12-16 and a receiver of this build refuses it (`fixtures/stream_wire/v1_binary_ticks.tsv` keeps its
//! rows as the bytes it refuses).
//!
//! # Version 2: KEYED (quotes, trades and book deltas carry the number, not the name)
//!
//! Decision 0167's amendment of 2026-12-02: our own wire between our processes carries numbers, and a symbol's
//! text crosses ONCE, in its key's `SubscribeOk` or `Key`. The head is version 1's, then one byte: the session
//! venue's stable code (`vike_model::Venue::code`). Then, by kind:
//!
//! | kind | fields |
//! |---|---|
//! | `Quote` | `timestamp`, `local_timestamp` (`i64`); `bid`, `ask`, `bid_size`, `ask_size` (`f64`); the name |
//! | `Trade` | `timestamp`, `local_timestamp` (`i64`); `price`, `size` (`f64`); `is_buyer_maker` (one byte, 0 or 1); the name |
//! | `BookDelta` | `timestamp`, `local_timestamp` (`i64`); the update's own `sequence` (`u64`); `kind` (one byte, `vike_marketdata::L2BookUpdateKind::code`: 0 `Delta`, 1 `Snapshot`, 2 `GapStart`, 3 `Stale`, 4 `LiveResume`); `tick_size` (`f64`); bid and ask counts (`u32` each); the levels; the name |
//!
//! The name is a flag: [`KEY_NAME`] (`0`), the key's own name, nothing after it; or [`OWN_NAME`] (`1`), then the
//! body's own name as a string (a tick whose feed spelled another name than its key's keeps that name: nothing is
//! ever substituted). A session whose venue has no code (a word that is no venue of this build) cannot write it, and
//! its ticks go in the codec form with the same rule for the name (`crate::keyed`).
//!
//! ⚠ **A keyed tick is never guessed.** The receiver refuses one whose venue code is not its session's or whose
//! key its session never bound (`InvalidData`: the session is rebuilt and every key bound afresh), and drops one of
//! a key it unsubscribed ([`KeyBinding::Retired`]). A key id is never handed out twice in a session (the sender's
//! `alloc_k` only counts up) and a reconnect starts both ends' keys afresh, so a key cannot name another
//! instrument. A `BTCUSDT` quote is 76 bytes framed in version 1 and 69 here; a Polymarket token's, 147 and 69.
//!
//! ⚠ **The same values as the JSON frame, bit for bit, which is the contract** (`binary_ticks_tests.rs`
//! decodes both and compares). JSON carries a finite `f64` exactly (`float_roundtrip`) and cannot carry a
//! non-finite one at all, so the QUEUE refuses a non-finite row before any encoder sees it
//! (`crate::queue`'s module doc): a binary session carries exactly the frames a JSON session does. The codec
//! itself keeps any bits it is given.
//!
//! ⚠ **A frame this codec cannot carry goes in the codec form, never as a hole**: an own name over `u16::MAX`
//! bytes, or a body over the session's frame ceiling (a level is 16 bytes here and as few as 5 in JSON).
//! [`encode_keyed_tick_into`] answers `false` and leaves the buffer as it was; the writer then frames the codec
//! form, under its own ceiling rule, with the key's own name left out there too (`crate::keyed::mark`).
//!
//! ⚠ **A malformed body is refused, never read short**: an unknown version or kind (a version-1 quote, trade or book
//! delta included), a body that ends early or runs on, a flag byte that is not 0 or 1, an unknown book kind, a symbol
//! that is not UTF-8, a quote's or trade's own name longer than a serde read admits ([`Symbol::MAX_READ_LEN`],
//! refused before it is interned). The reader
//! treats it as it treats undecodable JSON: the session is rebuilt. A new kind or a new field is a new
//! VERSION, and a receiver of this build refuses it by name, so a sender may write it only to a session
//! that asked for it under a new feature word (decision 0112).

use std::io;

use vike_hub_protocol::frame::BodyReader;
use vike_marketdata::{L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade};

use crate::keyed::key_name;
use crate::wire::StreamDown;

/// The first byte of a binary tick body. A JSON body opens with `{`, `[`, `"`, a letter, a digit or
/// whitespace, never a NUL.
pub const BINARY_TICKS_MARKER: u8 = 0x00;

/// The layout of the kinds that carry no symbol (the module doc's table).
pub const BINARY_TICKS_VERSION: u8 = 1;

/// The KEYED layout of quotes, trades and book deltas (the module doc's "Version 2").
pub const KEYED_TICKS_VERSION: u8 = 2;

const QUOTE: u8 = 1;
const TRADE: u8 = 2;
const BOOK_DELTA: u8 = 3;
const MARK: u8 = 4;
const BAR_CLOSE_TICK: u8 = 5;
const DEPTH: u8 = 6;

/// Append `frame` to `buffer` as ONE length-prefixed version-1 frame (the `vike_hub_protocol::frame` prefix, a
/// big-endian `u32`, then the module doc's body) and answer `true`; or answer `false` with `buffer` exactly as
/// it was, for a frame of any other kind (a quote, trade or book delta is [`encode_keyed_tick_into`]'s) or one this
/// codec cannot carry (the module doc's second ⚠), which the caller then frames in the codec form.
pub fn encode_binary_tick_into(buffer: &mut Vec<u8>, frame: &StreamDown, ceiling: u32) -> bool {
    let start = buffer.len();
    buffer.extend_from_slice(&[0u8; 4]);
    let encoded = match frame {
        StreamDown::Mark { k, sequence, price, timestamp } => {
            head(buffer, MARK, *k, *sequence);
            words(buffer, &[price.to_bits(), *timestamp as u64]);
            true
        }
        StreamDown::BarCloseTick { k, sequence, price, timestamp } => {
            head(buffer, BAR_CLOSE_TICK, *k, *sequence);
            words(buffer, &[price.to_bits(), *timestamp as u64]);
            true
        }
        StreamDown::Depth { k, sequence, tick_size, bids, asks, timestamp } => {
            head(buffer, DEPTH, *k, *sequence);
            words(buffer, &[tick_size.to_bits(), *timestamp as u64]);
            levels(buffer, bids, asks)
        }
        _ => false,
    };
    let len = buffer.len() - start - 4;
    match u32::try_from(len) {
        Ok(prefix) if encoded && prefix <= ceiling => {
            buffer[start..start + 4].copy_from_slice(&prefix.to_be_bytes());
            true
        }
        _ => {
            buffer.truncate(start);
            false
        }
    }
}

/// One SERVER frame body decoded with no session to read it under (a test, a tool): a binary tick body when it opens
/// with [`BINARY_TICKS_MARKER`], else a frame in the hub codec's forms (`vike_hub_protocol::frame::decode_body`: JSON,
/// or msgpack behind its own NUL-led magic, which is told from a tick body first). A keyed tick's venue code is not
/// checked, and a name its key bound (the binary flag, or a field the codec form left out) reads as
/// [`crate::keyed::key_name`]: the receiving engine reads every frame with [`decode_stream_down_bound`] instead. Every
/// failure is `InvalidData`, as an undecodable JSON body always was.
pub fn decode_stream_down(body: &[u8]) -> io::Result<StreamDown> {
    decode_frame(body, Session::None, |_| KeyBinding::Bound(key_name()))
}

/// What a keyed tick of a key the receiver RETIRED reads as ([`decode_stream_down_bound`]): no fault, a frame still
/// in flight when its key was unsubscribed. The reader drops it and reads on ([`is_retired_key_tick`]).
#[derive(Debug)]
pub struct RetiredKeyTick;

impl std::fmt::Display for RetiredKeyTick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a keyed tick of a key this session retired, still in flight: dropped")
    }
}

impl std::error::Error for RetiredKeyTick {}

/// Whether `error` is [`RetiredKeyTick`]: a frame to drop, not a session to rebuild.
pub fn is_retired_key_tick(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<RetiredKeyTick>())
}

/// What a receiver knows of key `k` when it reads a tick of it ([`decode_stream_down_bound`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBinding {
    /// Bound, this session, to this name (its `SubscribeOk` or `Key`).
    Bound(Symbol),
    /// Unsubscribed by this receiver, so a frame of it still in flight is dropped, never resolved: a key id is
    /// never handed out twice in a session.
    Retired,
    /// Never bound this session.
    Unknown,
}

/// [`decode_stream_down`] for a receiver that has bound its keys' names (`key(k)`) and knows its session's venue
/// code (`venue_code`, [`vike_model::Venue::code`]): the receiving engine's one decode.
///
/// - A keyed tick whose venue code is not the session's, or whose key this session never bound, is REFUSED
///   (`InvalidData`: the session is rebuilt and its keys bound afresh), never guessed; one of a key this receiver
///   retired is [`RetiredKeyTick`], dropped. Its name is the key's own unless the body carries its own.
/// - A frame in the codec form whose key is bound has every name it left out resolved to the key's
///   ([`crate::keyed::resolve`]); one of a key not bound keeps [`crate::keyed::key_name`], and the reader drops it as
///   a stray.
pub fn decode_stream_down_bound(
    body: &[u8],
    venue_code: Option<u8>,
    key: impl Fn(u32) -> KeyBinding,
) -> io::Result<StreamDown> {
    decode_frame(body, Session::Venue(venue_code), key)
}

/// The session a frame is read under: its venue code (`None`: a session whose venue has none, which reads no keyed
/// tick), or none at all ([`decode_stream_down`]: the code is not checked).
#[derive(Clone, Copy)]
enum Session {
    Venue(Option<u8>),
    None,
}

fn decode_frame(
    body: &[u8],
    session: Session,
    key: impl Fn(u32) -> KeyBinding,
) -> io::Result<StreamDown> {
    use vike_hub_protocol::frame::{BodyCodec, decode_body};
    if body.first() != Some(&BINARY_TICKS_MARKER) || BodyCodec::of(body) != BodyCodec::Json {
        let mut frame: StreamDown = decode_body(body)?;
        if let Some(k) = named_key(&frame)
            && let KeyBinding::Bound(name) = key(k)
        {
            crate::keyed::resolve(&mut frame, name);
        }
        return Ok(frame);
    }
    let binding = key_of_body(body).map_or(KeyBinding::Unknown, &key);
    if body.get(1) == Some(&KEYED_TICKS_VERSION) && binding == KeyBinding::Retired {
        return Err(io::Error::other(RetiredKeyTick));
    }
    decode_binary(body, session, binding)
}

/// The key of a codec-form frame that carries a name its key may have bound (a tick, a bar, a funding row).
fn named_key(frame: &StreamDown) -> Option<u32> {
    match frame {
        StreamDown::Quote { k, .. }
        | StreamDown::Trade { k, .. }
        | StreamDown::BookDelta { k, .. }
        | StreamDown::Seed { k, .. }
        | StreamDown::BarClose { k, .. }
        | StreamDown::BarFill { k, .. }
        | StreamDown::Forming { k, .. }
        | StreamDown::Funding { k, .. } => Some(*k),
        _ => None,
    }
}

/// A body [`decode_binary`] refuses, and why: `InvalidData`. No refusal a person reads: a peer's malformed frame, the
/// session is rebuilt and the text is the log's. Made where it is found, so a decoded frame is returned as it was
/// built, never moved into another result type.
fn malformed(body: &[u8], why: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("a malformed binary tick frame ({} bytes): {why}", body.len()),
    )
}

/// Append `frame` as ONE length-prefixed KEYED body (version 2, the module doc's table) and answer `true`, or
/// answer `false` with `buffer` as it was, as [`encode_binary_tick_into`] does. A quote, trade or book delta
/// carries `venue_code` and, when its symbol is exactly `key_name` (the name its key was bound to), no text;
/// every other kind has no symbol to leave out and goes as version 1. The writer's one tick encode.
pub fn encode_keyed_tick_into(
    buffer: &mut Vec<u8>,
    frame: &StreamDown,
    ceiling: u32,
    venue_code: u8,
    key_name: Option<Symbol>,
) -> bool {
    let (k, sequence, kind) = match frame {
        StreamDown::Quote { k, sequence, .. } => (*k, *sequence, QUOTE),
        StreamDown::Trade { k, sequence, .. } => (*k, *sequence, TRADE),
        StreamDown::BookDelta { k, sequence, .. } => (*k, *sequence, BOOK_DELTA),
        _ => return encode_binary_tick_into(buffer, frame, ceiling),
    };
    let start = buffer.len();
    buffer.extend_from_slice(&[0u8; 4]);
    buffer.extend_from_slice(&[BINARY_TICKS_MARKER, KEYED_TICKS_VERSION, kind]);
    buffer.extend_from_slice(&k.to_le_bytes());
    buffer.extend_from_slice(&sequence.to_le_bytes());
    buffer.push(venue_code);
    let encoded = match frame {
        StreamDown::Quote { quote, .. } => {
            words(
                buffer,
                &[
                    quote.timestamp as u64,
                    quote.local_timestamp as u64,
                    quote.bid.to_bits(),
                    quote.ask.to_bits(),
                    quote.bid_size.to_bits(),
                    quote.ask_size.to_bits(),
                ],
            );
            name(buffer, key_name == Some(quote.symbol), &quote.symbol)
        }
        StreamDown::Trade { trade, .. } => {
            words(
                buffer,
                &[
                    trade.timestamp as u64,
                    trade.local_timestamp as u64,
                    trade.price.to_bits(),
                    trade.size.to_bits(),
                ],
            );
            buffer.push(u8::from(trade.is_buyer_maker));
            name(buffer, key_name == Some(trade.symbol), &trade.symbol)
        }
        StreamDown::BookDelta { update, .. } => {
            words(
                buffer,
                &[update.timestamp as u64, update.local_timestamp as u64, update.sequence],
            );
            buffer.push(update.kind.code());
            words(buffer, &[update.tick_size.to_bits()]);
            let is_key = key_name.is_some_and(|key| key == update.symbol);
            levels(buffer, &update.bids, &update.asks) && name(buffer, is_key, &update.symbol)
        }
        _ => false,
    };
    let len = buffer.len() - start - 4;
    match u32::try_from(len) {
        Ok(prefix) if encoded && prefix <= ceiling => {
            buffer[start..start + 4].copy_from_slice(&prefix.to_be_bytes());
            true
        }
        _ => {
            buffer.truncate(start);
            false
        }
    }
}

/// A keyed tick's name: [`KEY_NAME`] alone when it is the key's own, else [`OWN_NAME`] and the text.
fn name(buffer: &mut Vec<u8>, is_key: bool, own: &str) -> bool {
    if is_key {
        buffer.push(KEY_NAME);
        true
    } else {
        buffer.push(OWN_NAME);
        string(buffer, own)
    }
}

fn head(buffer: &mut Vec<u8>, kind: u8, k: u32, sequence: u64) {
    buffer.extend_from_slice(&[BINARY_TICKS_MARKER, BINARY_TICKS_VERSION, kind]);
    buffer.extend_from_slice(&k.to_le_bytes());
    buffer.extend_from_slice(&sequence.to_le_bytes());
}

fn words(buffer: &mut Vec<u8>, words: &[u64]) {
    for word in words {
        buffer.extend_from_slice(&word.to_le_bytes());
    }
}

/// `false` (and nothing written) for a string longer than a `u16` can count.
fn string(buffer: &mut Vec<u8>, s: &str) -> bool {
    let Ok(len) = u16::try_from(s.len()) else { return false };
    buffer.extend_from_slice(&len.to_le_bytes());
    buffer.extend_from_slice(s.as_bytes());
    true
}

/// The two counts, then every level. `false` for a side longer than a `u32` can count.
fn levels(buffer: &mut Vec<u8>, bids: &[L2BookLevel], asks: &[L2BookLevel]) -> bool {
    let (Ok(b), Ok(a)) = (u32::try_from(bids.len()), u32::try_from(asks.len())) else {
        return false;
    };
    buffer.extend_from_slice(&b.to_le_bytes());
    buffer.extend_from_slice(&a.to_le_bytes());
    for level in bids.iter().chain(asks) {
        words(buffer, &[level.price.to_bits(), level.qty.to_bits()]);
    }
    true
}

/// The body's key, from its head, before anything else is read: what the caller resolves ONCE.
fn key_of_body(body: &[u8]) -> Option<u32> {
    body.get(3..7).and_then(|k| <[u8; 4]>::try_from(k).ok()).map(u32::from_le_bytes)
}

/// `binding`: what the session bound the body's key to (looked up once, by the caller); a keyed tick of a
/// [`KeyBinding::Retired`] key never reaches here.
fn decode_binary(body: &[u8], session: Session, binding: KeyBinding) -> io::Result<StreamDown> {
    let mut r = BodyReader::new(body);
    let (Some(_marker), Some(version), Some(kind), Some(k), Some(sequence)) =
        (r.u8(), r.u8(), r.u8(), r.u32(), r.u64())
    else {
        return Err(malformed(body, "it ends inside its head"));
    };
    let name = match version {
        BINARY_TICKS_VERSION => {
            if !matches!(kind, MARK | BAR_CLOSE_TICK | DEPTH) {
                let why = format!(
                    "a version-1 body of kind {kind}: a tick's symbol text, retired; this build reads a quote, a \
                     trade or a book delta keyed (version {KEYED_TICKS_VERSION}) only"
                );
                return Err(malformed(body, why));
            }
            None
        }
        KEYED_TICKS_VERSION => {
            let Some(code) = r.u8() else {
                return Err(malformed(body, "it ends inside its head"));
            };
            if let Session::Venue(venue_code) = session
                && venue_code != Some(code)
            {
                let session =
                    venue_code.map_or("no venue code".to_string(), |c| format!("venue code {c}"));
                let why = format!("a keyed tick of venue code {code} on a session of {session}");
                return Err(malformed(body, why));
            }
            if !matches!(kind, QUOTE | TRADE | BOOK_DELTA) {
                return Err(malformed(body, format!("kind {kind} is never keyed")));
            }
            match binding {
                KeyBinding::Bound(name) => Some(name),
                // A key the session never bound: it is rebuilt, never guessed.
                KeyBinding::Retired | KeyBinding::Unknown => {
                    let why = format!("it names key {k}, which this session never bound");
                    return Err(malformed(body, why));
                }
            }
        }
        other => {
            let why = format!(
                "version {other}, and this build reads versions {BINARY_TICKS_VERSION} and \
                 {KEYED_TICKS_VERSION} only"
            );
            return Err(malformed(body, why));
        }
    };
    match fields(&mut r, kind, k, sequence, name) {
        Some(frame) if r.is_done() => Ok(frame),
        Some(_) => Err(malformed(body, format!("bytes follow its kind-{kind} fields"))),
        None => Err(malformed(body, format!("its kind-{kind} fields do not decode"))),
    }
}

/// A keyed name flag: the key's own name (bound once), or the body's own text after it.
const KEY_NAME: u8 = 0;
const OWN_NAME: u8 = 1;

/// A keyed tick's name: `key`, the name its key bound, or the body's own after [`OWN_NAME`].
fn read_name(r: &mut BodyReader<'_>, key: Option<Symbol>) -> Option<Symbol> {
    match r.u8()? {
        KEY_NAME => key,
        OWN_NAME => read_symbol(r),
        _ => None,
    }
}

/// The fields after the head; `None` for an unknown kind, a short body, a bad flag, book kind or symbol (not
/// UTF-8, or a tick's over [`Symbol::MAX_READ_LEN`]). `key`: the name a keyed tick's key bound ([`read_name`]).
fn fields(
    r: &mut BodyReader<'_>,
    kind: u8,
    k: u32,
    sequence: u64,
    key: Option<Symbol>,
) -> Option<StreamDown> {
    Some(match kind {
        QUOTE => StreamDown::Quote {
            k,
            sequence,
            quote: TickQuote {
                timestamp: r.i64()?,
                local_timestamp: r.i64()?,
                bid: r.f64()?,
                ask: r.f64()?,
                bid_size: r.f64()?,
                ask_size: r.f64()?,
                symbol: read_name(r, key)?,
            },
        },
        TRADE => StreamDown::Trade {
            k,
            sequence,
            trade: TickTrade {
                timestamp: r.i64()?,
                local_timestamp: r.i64()?,
                price: r.f64()?,
                size: r.f64()?,
                is_buyer_maker: match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                },
                symbol: read_name(r, key)?,
            },
        },
        BOOK_DELTA => {
            let (timestamp, local_timestamp, update_sequence) = (r.i64()?, r.i64()?, r.u64()?);
            let (update_kind, tick_size) =
                (L2BookUpdateKind::from_code(u64::from(r.u8()?))?, r.f64()?);
            let (bids, asks) = read_levels(r)?;
            StreamDown::BookDelta {
                k,
                sequence,
                update: Box::new(L2BookUpdate {
                    timestamp,
                    local_timestamp,
                    sequence: update_sequence,
                    kind: update_kind,
                    tick_size,
                    bids,
                    asks,
                    symbol: read_name(r, key)?,
                }),
            }
        }
        MARK => StreamDown::Mark { k, sequence, price: r.f64()?, timestamp: r.i64()? },
        BAR_CLOSE_TICK => {
            StreamDown::BarCloseTick { k, sequence, price: r.f64()?, timestamp: r.i64()? }
        }
        DEPTH => {
            let (tick_size, timestamp) = (r.f64()?, r.i64()?);
            let (bids, asks) = read_levels(r)?;
            StreamDown::Depth { k, sequence, tick_size, bids, asks, timestamp }
        }
        _ => return None,
    })
}

/// A tick's own name, interned: a `u16` length and UTF-8, no allocation, and the cap a serde read applies: a text
/// over [`Symbol::MAX_READ_LEN`] refuses the body and is never interned (an interned text is kept for the process's
/// life).
fn read_symbol(r: &mut BodyReader<'_>) -> Option<Symbol> {
    let len = usize::from(r.u16()?);
    if len > Symbol::MAX_READ_LEN {
        return None;
    }
    std::str::from_utf8(r.take(len)?).ok().map(Symbol::new)
}

/// The two counts and the levels; the counts are checked against the body BEFORE anything is allocated.
fn read_levels(r: &mut BodyReader<'_>) -> Option<(Vec<L2BookLevel>, Vec<L2BookLevel>)> {
    let (bids, asks) = (r.u32()? as usize, r.u32()? as usize);
    let bytes = r.take(bids.checked_add(asks)?.checked_mul(16)?)?;
    let (levels, _) = bytes.as_chunks::<16>();
    let mut all = levels.iter().map(|level| {
        let (price, qty) = level.split_at(8);
        L2BookLevel::new(
            f64::from_le_bytes(price.try_into().expect("eight bytes")),
            f64::from_le_bytes(qty.try_into().expect("eight bytes")),
        )
    });
    let bid_levels = all.by_ref().take(bids).collect();
    Some((bid_levels, all.collect()))
}

#[cfg(test)]
#[path = "binary_ticks_tests.rs"]
mod binary_ticks_tests;
