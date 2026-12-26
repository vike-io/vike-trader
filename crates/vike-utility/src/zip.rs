//! **A zip archive, written and read by our own code** (decision 0306, verdict 3): the support bundle's
//! file, and the zips the backfill reads (Binance's daily archives, the SEC's 13F data sets). Behind the
//! off-by-default `zip` feature, over `flate2` (deflate and its CRC-32) and nothing else. No `zip`
//! library is linked: the `zip` crate is a dev-dependency, to prove our files open in it and its files
//! open here.
//!
//! - **What it writes** ([`ZipWriter`]): stored or deflated members, each a local header holding its
//!   CRC-32 and both sizes, then its data; then the central directory and the end record. Names are
//!   UTF-8 and say so (flag bit 11); every member is dated 1980-01-01, the format's first day. A member
//!   is read and compressed into memory BEFORE its header is written, so it costs its compressed size
//!   in memory, and a source that fails writes nothing: the archive stays whole.
//! - **What it refuses to write** ([`ZipError::TooLarge`]): a member or an archive reaching 4 GiB, a
//!   name past 65,535 bytes, a 65,536th member. There is no ZIP64, so a file this writes is never one a
//!   32-bit field misstates. After a failed write to its sink the writer is broken and finishes nothing
//!   ([`ZipError::Broken`]).
//! - **What it reads** ([`ZipReader`]): an archive in memory, through its end record and central
//!   directory, so a member written with a data descriptor (sizes after the data) reads the same way.
//!   A stored or deflated member is a stream ([`MemberReader`]) that checks the CRC-32 and the length
//!   at its end, so a large member is scanned without being held whole.
//! - **What it refuses to read**, in words and never with a panic: an encrypted member, a method other
//!   than stored and deflate, a ZIP64 value, a directory or a local header that is not where it is said
//!   to be (or a local header that names another file or method than the directory), a file cut short.
//!   ⚠ One ZIP64 marker is read past: a member's DECODED size, which the reader needs only for its
//!   length check and then skips. The compressed size, the offset and the counts it needs are refused
//!   at the marker, never misread.

use std::fmt;
use std::io::{self, Read, Write};

use flate2::bufread::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc, CrcReader};

const LOCAL: [u8; 4] = *b"PK\x03\x04";
const CENTRAL: [u8; 4] = *b"PK\x01\x02";
const END: [u8; 4] = *b"PK\x05\x06";
/// The ZIP64 end locator, which sits right before the end record of a ZIP64 archive.
const END64_LOCATOR: [u8; 4] = *b"PK\x06\x07";
const LOCAL_BYTES: u64 = 30;
const CENTRAL_BYTES: u64 = 46;
const END_BYTES: u64 = 22;
const FLAG_ENCRYPTED: u16 = 1;
const FLAG_UTF8: u16 = 1 << 11;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// Version 2.0, the one deflate needs; also "made by" MS-DOS, so no host attributes are claimed.
const VERSION: u16 = 20;
/// 1980-01-01 00:00 in MS-DOS form (time 0, date `day | month << 5`).
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = (1 << 5) | 1;

/// How a member's bytes are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// As they are: for bytes that are already compressed.
    Stored,
    /// Deflated, at the default level.
    Deflated,
}

/// Why a zip could not be written or read: a type to decide on, its `Display` the words a person reads.
#[derive(Debug)]
pub enum ZipError {
    /// Neither an end record nor a local header: the bytes are not a zip.
    NotAZip,
    /// It opens with a local header and ends before its end record: a partial download or a cut copy.
    Truncated,
    /// The central directory is not where the end record says, or an entry of it is cut short.
    BadDirectory,
    /// This member's local header or data is not where the directory says, or the local header names
    /// another file or method than the directory.
    BadMember(String),
    /// A count, a size or an offset past 32 bits: a ZIP64 archive.
    Zip64,
    /// This member is encrypted.
    Encrypted(String),
    /// This member's compression method (the number) is neither stored nor deflate.
    Method(String, u16),
    /// No member has this name.
    Missing(String),
    /// This member's bytes do not hash to the CRC-32 its directory entry states.
    Crc {
        /// The member's name.
        name: String,
        /// The CRC-32 the directory states.
        stated: u32,
        /// The CRC-32 of the bytes read.
        computed: u32,
    },
    /// This member decodes to another length than its directory entry states.
    Size {
        /// The member's name.
        name: String,
        /// The length the directory states.
        stated: u32,
        /// The length read.
        decoded: u64,
    },
    /// Past the format's 32-bit limits: 4 GiB, 65,535 members, a 65,535-byte name.
    TooLarge,
    /// An earlier write to the sink failed, so the archive is incomplete.
    Broken,
    /// A member's source, or the writer's sink, failed.
    Io(io::Error),
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZipError::NotAZip => {
                write!(f, "it is not a zip: it has no end-of-central-directory record")
            }
            ZipError::Truncated => write!(
                f,
                "the zip ends before its central directory does: a partial download or a cut copy"
            ),
            ZipError::BadDirectory => write!(
                f,
                "the zip's central directory is not where its end record says, or is cut short"
            ),
            ZipError::BadMember(name) => write!(
                f,
                "{name}: its local header or its data is not where the zip's directory says, or names \
                 another file"
            ),
            ZipError::Zip64 => write!(
                f,
                "it is a ZIP64 archive (a count, a size or an offset past 32 bits), which is not read \
                 here"
            ),
            ZipError::Encrypted(name) => write!(f, "{name} is encrypted, which is not read here"),
            ZipError::Method(name, method) => {
                write!(
                    f,
                    "{name}: compression method {method} is neither stored (0) nor deflate (8)"
                )
            }
            ZipError::Missing(name) => write!(f, "it holds no member named {name}"),
            ZipError::Crc { name, stated, computed } => write!(
                f,
                "{name}: its bytes' CRC-32 is {computed:08x} and the zip's directory says {stated:08x}: \
                 the file is damaged"
            ),
            ZipError::Size { name, stated, decoded } => write!(
                f,
                "{name}: it decodes to {decoded} bytes and the zip's directory says {stated}: the file is \
                 damaged"
            ),
            ZipError::TooLarge => write!(
                f,
                "past the zip format's 32-bit limits (4 GiB, 65,535 members, a 65,535-byte name), which \
                 this writer refuses rather than write a ZIP64 archive"
            ),
            ZipError::Broken => {
                write!(f, "an earlier write to the zip failed, so the archive is incomplete")
            }
            ZipError::Io(e) => write!(f, "the zip's input or output failed: {e}"),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<io::Error> for ZipError {
    fn from(e: io::Error) -> Self {
        ZipError::Io(e)
    }
}

/// A zip written member by member into `W`, finished by [`ZipWriter::finish`].
pub struct ZipWriter<W: Write> {
    out: W,
    written: u64,
    directory: Vec<u8>,
    count: u16,
    broken: bool,
}

impl<W: Write> ZipWriter<W> {
    /// An empty archive over `out`.
    pub fn new(out: W) -> Self {
        ZipWriter { out, written: 0, directory: Vec::new(), count: 0, broken: false }
    }

    /// Add the member `name` holding everything `source` reads (a `&[u8]` is a reader), kept by
    /// `method`. A refusal or a failing source writes nothing; a failing sink breaks the writer.
    pub fn add(&mut self, name: &str, source: impl Read, method: Method) -> Result<(), ZipError> {
        if self.broken {
            return Err(ZipError::Broken);
        }
        let name_len = u16::try_from(name.len()).map_err(|_| ZipError::TooLarge)?;
        if self.count == u16::MAX {
            return Err(ZipError::TooLarge);
        }
        // `u32::MAX` bytes at most: a source that long is refused below, never read on to its end.
        let mut source = CrcReader::new(source.take(u64::from(u32::MAX)));
        let (size, data) = match method {
            Method::Stored => {
                let mut data = Vec::new();
                (io::copy(&mut source, &mut data)?, data)
            }
            Method::Deflated => {
                let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
                (io::copy(&mut source, &mut deflate)?, deflate.finish()?)
            }
        };
        let next = self.written + LOCAL_BYTES + u64::from(name_len) + data.len() as u64;
        let (offset, compressed, size) = (fit(self.written)?, fit(data.len() as u64)?, fit(size)?);
        fit(next)?;
        let code = match method {
            Method::Stored => STORED,
            Method::Deflated => DEFLATED,
        };
        let mut common = Vec::with_capacity(24);
        for half in [VERSION, FLAG_UTF8, code, DOS_TIME, DOS_DATE] {
            common.extend(half.to_le_bytes());
        }
        for word in [source.crc().sum(), compressed, size] {
            common.extend(word.to_le_bytes());
        }
        common.extend(name_len.to_le_bytes());

        let mut header = Vec::with_capacity(32 + name.len());
        header.extend(LOCAL);
        header.extend(&common);
        header.extend([0; 2]); // no extra field
        header.extend(name.as_bytes());
        let wrote = self.out.write_all(&header).and_then(|()| self.out.write_all(&data));
        if let Err(e) = wrote {
            self.broken = true;
            return Err(ZipError::Io(e));
        }
        self.written = next;
        self.directory.extend(CENTRAL);
        self.directory.extend(VERSION.to_le_bytes());
        self.directory.extend(&common);
        self.directory.extend([0; 12]); // extra, comment, disk, internal and external attributes
        self.directory.extend(offset.to_le_bytes());
        self.directory.extend(name.as_bytes());
        self.count += 1;
        Ok(())
    }

    /// Write the central directory and the end record, and hand the sink back.
    pub fn finish(mut self) -> Result<W, ZipError> {
        if self.broken {
            return Err(ZipError::Broken);
        }
        let (offset, size) = (fit(self.written)?, fit(self.directory.len() as u64)?);
        let mut end = Vec::with_capacity(22);
        end.extend(END);
        end.extend([0; 4]); // this disk, the directory's disk
        end.extend(self.count.to_le_bytes());
        end.extend(self.count.to_le_bytes());
        end.extend(size.to_le_bytes());
        end.extend(offset.to_le_bytes());
        end.extend([0; 2]); // no comment
        self.out.write_all(&self.directory)?;
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// One member, as the central directory lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipMember {
    /// Its name, as stored (a name that is not UTF-8 is read lossily).
    pub name: String,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u32,
    size: u32,
    offset: u32,
}

/// A zip in memory, its directory read.
#[derive(Debug)]
pub struct ZipReader<'z> {
    bytes: &'z [u8],
    members: Vec<ZipMember>,
}

impl<'z> ZipReader<'z> {
    /// Read the end record and the central directory of `bytes`.
    pub fn new(bytes: &'z [u8]) -> Result<Self, ZipError> {
        let cut =
            || if bytes.starts_with(&LOCAL) { ZipError::Truncated } else { ZipError::NotAZip };
        let last = (bytes.len() as u64).checked_sub(END_BYTES).ok_or_else(cut)?;
        let end = (last.saturating_sub(u64::from(u16::MAX))..=last)
            .rev()
            .find(|&at| span(bytes, at, 4) == Some(&END[..]))
            .ok_or_else(cut)?;
        let record = span(bytes, end, END_BYTES).ok_or(ZipError::BadDirectory)?;
        let (count, size, offset) = (le16(record, 10), le32(record, 12), le32(record, 16));
        let zip64 =
            end.checked_sub(20).and_then(|at| span(bytes, at, 4)) == Some(&END64_LOCATOR[..]);
        if size == u32::MAX || offset == u32::MAX || (zip64 && count == u16::MAX) {
            return Err(ZipError::Zip64);
        }
        let mut members = Vec::new();
        let mut at = u64::from(offset);
        for _ in 0..count {
            let entry = span(bytes, at, CENTRAL_BYTES).ok_or(ZipError::BadDirectory)?;
            if entry[..4] != CENTRAL {
                return Err(ZipError::BadDirectory);
            }
            let name_len = u64::from(le16(entry, 28));
            let name = span(bytes, at + CENTRAL_BYTES, name_len).ok_or(ZipError::BadDirectory)?;
            let member = ZipMember {
                name: String::from_utf8_lossy(name).into_owned(),
                flags: le16(entry, 8),
                method: le16(entry, 10),
                crc: le32(entry, 16),
                compressed: le32(entry, 20),
                size: le32(entry, 24),
                offset: le32(entry, 42),
            };
            if member.compressed == u32::MAX || member.offset == u32::MAX {
                return Err(ZipError::Zip64);
            }
            members.push(member);
            at +=
                CENTRAL_BYTES + name_len + u64::from(le16(entry, 30)) + u64::from(le16(entry, 32));
        }
        Ok(ZipReader { bytes, members })
    }

    /// Every member, in directory order.
    pub fn members(&self) -> &[ZipMember] {
        &self.members
    }

    /// The member named exactly `name`.
    pub fn member(&self, name: &str) -> Result<&ZipMember, ZipError> {
        self.members.iter().find(|m| m.name == name).ok_or_else(|| ZipError::Missing(name.into()))
    }

    /// A stream of `member`'s bytes, decoded. Its read at the end fails with an `InvalidData` error
    /// wrapping [`ZipError::Crc`] or [`ZipError::Size`] when the bytes are not what the directory states.
    pub fn open(&self, member: &ZipMember) -> Result<MemberReader<'z>, ZipError> {
        let bad = || ZipError::BadMember(member.name.clone());
        if member.flags & FLAG_ENCRYPTED != 0 {
            return Err(ZipError::Encrypted(member.name.clone()));
        }
        if member.method != STORED && member.method != DEFLATED {
            return Err(ZipError::Method(member.name.clone(), member.method));
        }
        let at = u64::from(member.offset);
        let local = span(self.bytes, at, LOCAL_BYTES).ok_or_else(bad)?;
        let name_len = u64::from(le16(local, 26));
        let named = span(self.bytes, at + LOCAL_BYTES, name_len)
            .is_some_and(|name| String::from_utf8_lossy(name) == member.name);
        if local[..4] != LOCAL || le16(local, 8) != member.method || !named {
            return Err(bad());
        }
        let start = at + LOCAL_BYTES + name_len + u64::from(le16(local, 28));
        let data = span(self.bytes, start, u64::from(member.compressed)).ok_or_else(bad)?;
        let inner: Box<dyn Read + 'z> = if member.method == STORED {
            Box::new(data)
        } else {
            Box::new(DeflateDecoder::new(data))
        };
        Ok(MemberReader { inner, crc: Crc::new(), decoded: 0, member: member.clone() })
    }
}

/// One member's decoded bytes, checked against its directory entry when the stream ends.
pub struct MemberReader<'z> {
    inner: Box<dyn Read + 'z>,
    crc: Crc,
    decoded: u64,
    member: ZipMember,
}

impl Read for MemberReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.crc.update(&buf[..n]);
        self.decoded += n as u64;
        if n > 0 || buf.is_empty() {
            return Ok(n);
        }
        let m = &self.member;
        let error = if self.crc.sum() != m.crc {
            ZipError::Crc { name: m.name.clone(), stated: m.crc, computed: self.crc.sum() }
        } else if m.size != u32::MAX && u64::from(m.size) != self.decoded {
            ZipError::Size { name: m.name.clone(), stated: m.size, decoded: self.decoded }
        } else {
            return Ok(0);
        };
        Err(io::Error::new(io::ErrorKind::InvalidData, error))
    }
}

/// `value` as a 32-bit field: `u32::MAX` is ZIP64's marker, so it and anything past it are refused.
fn fit(value: u64) -> Result<u32, ZipError> {
    u32::try_from(value).ok().filter(|&v| v != u32::MAX).ok_or(ZipError::TooLarge)
}

/// `len` bytes of `bytes` at `at`, or `None` when they run past its end.
fn span(bytes: &[u8], at: u64, len: u64) -> Option<&[u8]> {
    let start = usize::try_from(at).ok()?;
    let end = usize::try_from(at.checked_add(len)?).ok()?;
    bytes.get(start..end)
}

/// The little-endian `u16` at `at` of a record [`span`] already cut to its fixed size.
fn le16(record: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([record[at], record[at + 1]])
}

/// The little-endian `u32` at `at` of a record [`span`] already cut to its fixed size.
fn le32(record: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
}

#[cfg(test)]
#[path = "zip_tests.rs"]
mod tests;
