//! The typed payload's BYTES (journal format 39, decision 0316): the writer [`Enc`] and the reader [`Dec`], their
//! varints, and the ROW, the one shape every struct takes.
//!
//! - `u` is an unsigned LEB128 varint, `i` a zigzag one, `f` an `f64`'s 8 bytes little-endian bit for bit (NaN and
//!   `-0.0` kept), `h8` a `u64`'s 8 bytes (a hash: as a varint it is 10).
//! - A ROW is `len:u` (the bytes after it), `n:u` (the positions written), a bitmap of `⌈n/8⌉` bytes (bit `p` set:
//!   position `p` is present), then the present positions in order. A position is ABSENT exactly when its field holds
//!   its EMPTY value (`crate::codec::fields`'s `Put::is_empty`), and the reader fills an absent position, and every
//!   position at or past `n`, with that value, so no field ever shifts another. A row with more positions than this
//!   build knows is skipped to its `len`: the positions a later build added are dropped as an unknown key was.
//!
//! Every read is bounded: a reader never indexes past the payload and never panics on bytes it did not write; what
//! it cannot read is a [`CodecError`], which the frame walk reads as `JournalCorruptCause::ParseFailed`.

use vike_model::orders::client_id::{OrderSessionsRead, OrderSessionsRender};

use super::dictionary::SegmentDictionary;
use super::fields::{Get, Put};

/// Why a typed payload could not be written or read. Every one halts a read as `ParseFailed`; the variants say why,
/// for a test and a log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodecError {
    /// The bytes end inside a value.
    Truncated,
    /// A varint past 64 bits, or a number past the field's type.
    Overflow,
    /// An enum, record or venue code this build does not know.
    UnknownCode,
    /// A value no build journals (an `Ingest` the core never writes, a retired record): the encoder refuses it.
    Refused,
    /// Text that is not UTF-8, or a word its type refuses (an account label, an empty trade id, a strategy code).
    BadText,
    /// A dictionary reference to an id the scope has not defined.
    UndefinedId,
    /// A dictionary reference to an entry of another kind.
    WrongKind,
    /// A dictionary entry whose id is not the next one (a gap, or an id bound twice).
    NotDense,
    /// A row whose positions do not end where its length says, or whose bitmap runs past it.
    BadRow,
    /// A position that has no empty value (a struct, an enum) is absent.
    Missing,
    /// A payload whose first byte is not the typed mark, or that holds bytes after its record.
    NotTyped,
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CodecError::Truncated => "the payload ends inside a value",
            CodecError::Overflow => "a number past its type",
            CodecError::UnknownCode => "a code this build does not know",
            CodecError::Refused => "a value no build journals",
            CodecError::BadText => "text its type refuses",
            CodecError::UndefinedId => "a dictionary id this scope never defined",
            CodecError::WrongKind => "a dictionary id of another kind",
            CodecError::NotDense => "a dictionary entry out of order",
            CodecError::BadRow => "a row whose length disagrees with its positions",
            CodecError::Missing => "a required position is absent",
            CodecError::NotTyped => "not a typed payload",
        })
    }
}

pub(crate) type CodecResult<T> = Result<T, CodecError>;

/// The writer: appends to `out`, naming every word through `dict` (a new word is defined there, pending its
/// dictionary frame).
pub(crate) struct Enc<'a> {
    pub(crate) out: &'a mut Vec<u8>,
    pub(crate) dict: &'a mut SegmentDictionary,
    /// The table an order key is rendered by (the writer's core's, `crate::codec::order_client_id::put_key`): a
    /// parameter, not a thread's, since the writer is on the hot path. Its render face alone: a writer reads no text
    /// (decision 0317's amendment of 2026-12-28). `None`: a key is refused.
    pub(crate) sessions: Option<&'a dyn OrderSessionsRender>,
}

/// How a read takes an order key's bytes (`crate::codec::order_client_id::get_key`).
#[derive(Clone, Copy)]
pub(crate) enum DecKeys<'a> {
    /// Refused: a key means something only under its table.
    Refused,
    /// Into the reader's table, through its read face (lent by the host that reads: decision 0317's amendment of
    /// 2026-12-28).
    Table(&'a dyn OrderSessionsRead),
    /// Read, checked as a table reads them, and dropped, the empty key in their place: what a walk that keeps no
    /// record (its sequences and times alone) reads with no table. It refuses exactly what a table's read refuses,
    /// since a table parses every text.
    Skipped,
}

/// The reader: reads `buf` from `at`, resolving every word through `dict`.
pub(crate) struct Dec<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) at: usize,
    pub(crate) dict: &'a SegmentDictionary,
    /// How an order key is read ([`DecKeys`]): into the reader's own table (`crate::codec::order_client_id::get_key`),
    /// refused, or dropped.
    pub(crate) keys: DecKeys<'a>,
    /// How many `vike_errors::ErrorCode`s the read is inside (`crate::codec::rows`' codec of one): bounded, so a
    /// payload nested past any error a build writes is refused before it recurses.
    pub(crate) error_depth: usize,
}

/// The LEB128 bytes of `v` into `scratch`, returning how many.
fn varint(mut v: u64, scratch: &mut [u8; 10]) -> usize {
    let mut k = 0;
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            scratch[k] = byte;
            return k + 1;
        }
        scratch[k] = byte | 0x80;
        k += 1;
    }
}

impl Enc<'_> {
    pub(crate) fn byte(&mut self, b: u8) {
        self.out.push(b);
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    pub(crate) fn u(&mut self, v: u64) {
        let mut scratch = [0u8; 10];
        let k = varint(v, &mut scratch);
        self.out.extend_from_slice(&scratch[..k]);
    }

    pub(crate) fn i(&mut self, v: i64) {
        self.u(((v << 1) ^ (v >> 63)) as u64);
    }

    pub(crate) fn f(&mut self, v: f64) {
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    pub(crate) fn h8(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    /// `len:u` then the bytes.
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        self.u(bytes.len() as u64);
        self.raw(bytes);
    }

    /// Opens a row of `n` positions: its `n` and a zeroed bitmap now, its `len` at [`Enc::end_row`].
    pub(crate) fn begin_row(&mut self, n: usize) -> RowW {
        let start = self.out.len();
        self.u(n as u64);
        let bitmap = self.out.len();
        self.out.resize(bitmap + n.div_ceil(8), 0);
        RowW { start, bitmap, n, p: 0 }
    }

    /// Closes `row`: its `len` goes in front of what was written since [`Enc::begin_row`].
    pub(crate) fn end_row(&mut self, row: RowW) {
        debug_assert_eq!(row.p, row.n, "a row writes every position it declares");
        let end = self.out.len();
        let mut scratch = [0u8; 10];
        let k = varint((end - row.start) as u64, &mut scratch);
        // The row moves `k` bytes right and its `len` fills the gap: `Vec::splice`'s bytes without its generic drop,
        // whose codegen moved with this crate's other edits (+14 instructions a call, two calls a journaled fill).
        self.out.extend_from_slice(&scratch[..k]);
        self.out.copy_within(row.start..end, row.start + k);
        self.out[row.start..row.start + k].copy_from_slice(&scratch[..k]);
    }
}

/// An open row on the writer side ([`Enc::begin_row`]).
pub(crate) struct RowW {
    start: usize,
    bitmap: usize,
    n: usize,
    p: usize,
}

impl RowW {
    /// Writes the next position: absent (its bit clear, no bytes) when `v` is its codec's empty value.
    pub(crate) fn put<C: Put<T>, T: ?Sized>(&mut self, w: &mut Enc<'_>, v: &T) -> CodecResult<()> {
        let p = self.p;
        self.p += 1;
        if C::is_empty(v) {
            return Ok(());
        }
        w.out[self.bitmap + p / 8] |= 1 << (p % 8);
        C::put(v, w)
    }
}

impl<'a> Dec<'a> {
    pub(crate) fn new(buf: &'a [u8], dict: &'a SegmentDictionary) -> Self {
        Dec { buf, at: 0, dict, keys: DecKeys::Refused, error_depth: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.at
    }

    pub(crate) fn raw(&mut self, n: usize) -> CodecResult<&'a [u8]> {
        let end =
            self.at.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or(CodecError::Truncated)?;
        let bytes = &self.buf[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    pub(crate) fn byte(&mut self) -> CodecResult<u8> {
        Ok(self.raw(1)?[0])
    }

    pub(crate) fn u(&mut self) -> CodecResult<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            let bits = u64::from(byte & 0x7f);
            if shift == 63 && bits > 1 {
                return Err(CodecError::Overflow);
            }
            v |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(CodecError::Overflow)
    }

    pub(crate) fn i(&mut self) -> CodecResult<i64> {
        let z = self.u()?;
        Ok(((z >> 1) as i64) ^ -((z & 1) as i64))
    }

    pub(crate) fn f(&mut self) -> CodecResult<f64> {
        let bytes: [u8; 8] = self.raw(8)?.try_into().map_err(|_| CodecError::Truncated)?;
        Ok(f64::from_bits(u64::from_le_bytes(bytes)))
    }

    pub(crate) fn h8(&mut self) -> CodecResult<u64> {
        let bytes: [u8; 8] = self.raw(8)?.try_into().map_err(|_| CodecError::Truncated)?;
        Ok(u64::from_le_bytes(bytes))
    }

    /// `len:u` then that many bytes.
    pub(crate) fn bytes(&mut self) -> CodecResult<&'a [u8]> {
        let len = usize::try_from(self.u()?).map_err(|_| CodecError::Overflow)?;
        self.raw(len)
    }

    /// [`Dec::bytes`] read as UTF-8.
    pub(crate) fn text(&mut self) -> CodecResult<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| CodecError::BadText)
    }

    /// A list's count, refused when it could not fit: every element takes at least one byte.
    pub(crate) fn count(&mut self) -> CodecResult<usize> {
        let n = usize::try_from(self.u()?).map_err(|_| CodecError::Overflow)?;
        if n > self.remaining() {
            return Err(CodecError::Truncated);
        }
        Ok(n)
    }

    /// Opens a row ([`Enc::begin_row`]'s shape).
    pub(crate) fn begin_row(&mut self) -> CodecResult<RowR> {
        let len = usize::try_from(self.u()?).map_err(|_| CodecError::Overflow)?;
        let end = self
            .at
            .checked_add(len)
            .filter(|&e| e <= self.buf.len())
            .ok_or(CodecError::Truncated)?;
        let n = usize::try_from(self.u()?).map_err(|_| CodecError::Overflow)?;
        let bitmap = self.at;
        if n.div_ceil(8) > end.saturating_sub(bitmap) {
            return Err(CodecError::BadRow);
        }
        self.at = bitmap + n.div_ceil(8);
        Ok(RowR { end, bitmap, n, p: 0 })
    }
}

/// An open row on the reader side ([`Dec::begin_row`]).
pub(crate) struct RowR {
    end: usize,
    bitmap: usize,
    n: usize,
    p: usize,
}

impl RowR {
    /// Reads the next position, or its codec's empty value when it is absent or past the row's `n`.
    pub(crate) fn get<C: Get<T>, T>(&mut self, r: &mut Dec<'_>) -> CodecResult<T> {
        let p = self.p;
        self.p += 1;
        if p < self.n && r.buf[self.bitmap + p / 8] & (1 << (p % 8)) != 0 {
            let v = C::get(r)?;
            if r.at > self.end {
                return Err(CodecError::BadRow);
            }
            return Ok(v);
        }
        C::empty().ok_or(CodecError::Missing)
    }

    /// Closes the row: a row of exactly the positions read ends here, one with more (a later build's) is skipped to
    /// its `len`.
    pub(crate) fn end(self, r: &mut Dec<'_>) -> CodecResult<()> {
        if self.n > self.p {
            r.at = self.end;
            return Ok(());
        }
        if r.at == self.end { Ok(()) } else { Err(CodecError::BadRow) }
    }
}

/// Writes one row of positions, each `codec => value` (a `&T` the codec puts).
macro_rules! put_row {
    ($w:expr; $($codec:ty => $v:expr),* $(,)?) => {{
        let mut row = $w.begin_row(0usize $(+ { let _ = stringify!($codec); 1usize })*);
        $(row.put::<$codec, _>($w, $v)?;)*
        $w.end_row(row);
    }};
}

/// Reads one row of positions, each by its codec, into a tuple in order.
macro_rules! get_row {
    ($r:expr; $($codec:ty),* $(,)?) => {{
        let mut row = $r.begin_row()?;
        let values = ($(row.get::<$codec, _>($r)?,)*);
        row.end($r)?;
        values
    }};
}

pub(crate) use {get_row, put_row};
