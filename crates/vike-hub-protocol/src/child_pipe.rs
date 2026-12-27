//! **The pipe between a hub and a child it starts from its OWN executable**: the sandboxed live mount
//! (`vike-tradehub-core`'s `remote_strategy::protocol`) and the sandboxed backtest (`vike-backtesthub`'s
//! `strategy_sandbox::wire`). One codec and one same-build handshake for both, so the two pipes cannot
//! disagree about either.
//!
//! - **The frame** is the node wire's: a big-endian `u32` length, then a body of at most
//!   [`frame::MAX_FRAME_LEN`], written in ONE write ([`frame::write_frame_reserved`], whose doc says why). An
//!   end of stream reads as [`io::ErrorKind::UnexpectedEof`], a body that is not a message (or a length
//!   over the cap) as [`io::ErrorKind::InvalidData`].
//! - ⚠ **A frame from a writer the reader does not trust is read with [`read_message_capped`]**: the tradehub
//!   reading its sandboxed child, which runs a user's code. [`read_message`] allocates the declared length before
//!   it reads a byte, so four bytes would make the reader hold up to [`frame::MAX_FRAME_LEN`]; the capped read
//!   refuses a length over the caller's cap and allocates only as the bytes arrive. Every build frame is read
//!   that way ([`check_build`]).
//! - **The body is msgpack, not JSON**: a pipe carries NaN by design, and `serde_json` writes a non-finite
//!   `f64` as `null`, which reads back as an error or as `None`. Msgpack keeps every bit.
//! - **The body is POSITIONAL** ([`write_message`]: a struct is an array of its fields, no names), which only
//!   two copies of ONE build read alike. So each side's FIRST frame is its build ([`send_build`]) and each
//!   refuses another build in words ([`check_build`]) before it reads a message. This crate names no `vike-*`
//!   crate, so the build is the caller's: both ends pass `vike_buildinfo::summary()`.
//! - ⚠ **A type that leaves a field out while it is at its default** (`skip_serializing_if`) anywhere but as
//!   its LAST field shifts every later field into the wrong slot positional: such a payload crosses NAMED,
//!   either the whole message ([`write_message_named`]) or as an island inside a positional one ([`named`]).
//!   A field left out at the end reads back as its `#[serde(default)]` and needs neither. [`read_message`]
//!   reads both forms: rmp-serde decodes a struct from an array or from a map alike, and an enum variant
//!   by its NAME or by its index.
//! - **A body may instead be FIXED**: a pipe's hot message laid out as records read in place, its first byte
//!   [`FIXED_BODY`], which no msgpack value starts with. The pipe that has one (the sandboxed live mount's per-hook
//!   event and reply) builds it on [`fixed_frame`], writes it with [`write_fixed`] and reads every frame with
//!   [`read_body`], decoding a message body with [`decode`]; its layout is that pipe's own.

use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::frame;

/// The bytes [`write_message`]'s frame starts with room for: a sandboxed mount's bar hook (a few hundred bytes) in
/// ONE allocation the allocator's thread cache serves. Grown from four zeroed bytes instead, it took a `calloc` and
/// five `realloc`s a hook, whose cost moved with the heap's layout (the `sandbox-hook` F0 row, sdk-15: +475
/// instructions a hook in glibc's `_int_malloc` and `_int_free` from a message 5 bytes shorter).
const MESSAGE_START: usize = 512;

/// The most [`read_message_capped`] allocates ahead of the bytes that have ARRIVED: 64 KiB, a pipe's default
/// buffer. A frame no longer than this is one allocation and one read, as [`read_message`] reads it; a longer one
/// grows by this much a read, so a length the writer declares and never sends costs the reader at most this.
const GROW_STEP: usize = 64 << 10;

/// The most a build frame ([`send_build`]) may declare: one line of text (`vike_buildinfo::summary()` is under 100
/// bytes). It is the first frame a hub reads off its child, so it is read under this cap ([`check_build`]).
const BUILD_MAX_LEN: u32 = 4 << 10;

/// Write `msg` as ONE frame, its body POSITIONAL msgpack (the module doc).
///
/// # Errors
/// An encoding failure or a body over [`frame::MAX_FRAME_LEN`] ([`io::ErrorKind::InvalidData`], nothing written);
/// the write's own.
pub fn write_message<W: Write>(w: &mut W, msg: &impl Serialize) -> io::Result<()> {
    frame::write_frame_reserved(w, message_frame(msg)?)
}

/// `msg` as [`write_message`]'s frame, not written: its four length bytes reserved, then its POSITIONAL msgpack body.
/// For a pipe that carries a body somewhere else too (the sandboxed live mount's shared ring carries the bytes after
/// the four), so the two cannot disagree about a body.
///
/// # Errors
/// An encoding failure ([`io::ErrorKind::InvalidData`]).
pub fn message_frame(msg: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut frame = Vec::with_capacity(MESSAGE_START);
    frame.extend_from_slice(&[0u8; 4]);
    rmp_serde::encode::write(&mut frame, msg).map_err(invalid)?;
    Ok(frame)
}

/// Write `msg` as ONE frame, its body msgpack WITH field names: a message whose type leaves a field out
/// before its last one (the module doc), which [`read_message`] reads as it reads a positional one.
///
/// # Errors
/// [`write_message`]'s.
pub fn write_message_named<W: Write>(w: &mut W, msg: &impl Serialize) -> io::Result<()> {
    let mut frame = vec![0u8; 4];
    rmp_serde::encode::write_named(&mut frame, msg).map_err(invalid)?;
    frame::write_frame_reserved(w, frame)
}

/// Read ONE frame and decode it, positional or named.
///
/// # Errors
/// The read's own (an end of stream is [`io::ErrorKind::UnexpectedEof`]); [`io::ErrorKind::InvalidData`]
/// for a length over [`frame::MAX_FRAME_LEN`] or a body that is not a `T`.
pub fn read_message<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<T> {
    decode(&read_body(r)?)
}

/// The first byte of a FIXED body (the module doc): `0xc1`, the one marker msgpack never uses, so no message starts
/// with it and a reader tells the two forms apart by the first byte alone.
pub const FIXED_BODY: u8 = 0xc1;

/// An empty frame to build a fixed body in, after its four reserved length bytes ([`write_fixed`]), with the room
/// [`write_message`]'s has. The body's first byte, [`FIXED_BODY`], is the caller's to write.
#[must_use]
pub fn fixed_frame() -> Vec<u8> {
    let mut frame = Vec::with_capacity(MESSAGE_START);
    frame.extend_from_slice(&[0u8; 4]);
    frame
}

/// Write a fixed body built on [`fixed_frame`] as ONE frame.
///
/// # Errors
/// A body over [`frame::MAX_FRAME_LEN`] ([`io::ErrorKind::InvalidData`], nothing written); the write's own.
pub fn write_fixed<W: Write>(w: &mut W, frame: Vec<u8>) -> io::Result<()> {
    frame::write_frame_reserved(w, frame)
}

/// Read ONE frame's body as it came: a fixed one (its first byte [`FIXED_BODY`]) or a message for [`decode`].
///
/// # Errors
/// [`read_message`]'s read.
pub fn read_body<R: Read>(r: &mut R) -> io::Result<Vec<u8>> {
    frame::read_frame_raw(r)
}

/// Decode a message body ([`read_body`]'s), positional or named.
///
/// # Errors
/// [`io::ErrorKind::InvalidData`] for a body that is not a `T` (a fixed one is not).
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    rmp_serde::from_slice(body).map_err(invalid)
}

/// [`read_message`] for a frame from a writer this side does not trust (the module doc): a declared length over
/// `max_len` (clamped to [`frame::MAX_FRAME_LEN`]) is refused before anything is allocated, and the body is
/// allocated only as its bytes arrive (at most `GROW_STEP`, 64 KiB, ahead of them).
///
/// # Errors
/// [`read_message`]'s, a length over `max_len` included ([`io::ErrorKind::InvalidData`]).
pub fn read_message_capped<R: Read, T: DeserializeOwned>(r: &mut R, max_len: u32) -> io::Result<T> {
    let mut body = Vec::new();
    read_body_capped(r, max_len, &mut body)?;
    rmp_serde::from_slice(&body).map_err(invalid)
}

/// One frame's body into `body` (emptied first) under `max_len`, grown only as its bytes arrive: the read of
/// [`read_message_capped`]. The prefix is the frame's (`frame::read_frame_raw`'s big-endian `u32`). Public for a pipe
/// that tells a fixed body from a message ([`FIXED_BODY`]): it reads every frame from an untrusted writer with it, so
/// both forms pass the one cap.
///
/// # Errors
/// [`read_message_capped`]'s, but for the decode.
pub fn read_body_capped<R: Read>(r: &mut R, max_len: u32, body: &mut Vec<u8>) -> io::Result<()> {
    let cap = max_len.min(frame::MAX_FRAME_LEN);
    let mut prefix = [0u8; 4];
    r.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix);
    if len > cap {
        return Err(invalid(format!(
            "a frame of {len} bytes declared, over this pipe's {cap}-byte cap"
        )));
    }
    body.clear();
    let len = len as usize;
    while body.len() < len {
        let at = body.len();
        body.resize(len.min(at + GROW_STEP), 0);
        r.read_exact(&mut body[at..])?;
    }
    Ok(())
}

/// Write this side's build (`vike_buildinfo::summary()`, the caller's) as its FIRST frame: a plain string, the
/// one body whose layout never changes. The other side reads it with [`check_build`].
///
/// # Errors
/// [`write_message`]'s.
pub fn send_build<W: Write>(w: &mut W, build: &str) -> io::Result<()> {
    write_message(w, &build)
}

/// Read the other side's first frame and refuse, in words, a build that is not `ours`: the messages after it
/// are positional, and another build's could read into the wrong fields. `other` names that side in the
/// words ("the tradehub", "the strategy sandbox").
///
/// # Errors
/// Another build, or a first frame that is no build (a build from before the check, or a frame declared longer than
/// `BUILD_MAX_LEN`, never allocated): [`io::ErrorKind::Unsupported`], naming both builds. The read's own (an end
/// of stream is [`io::ErrorKind::UnexpectedEof`]).
pub fn check_build<R: Read>(r: &mut R, ours: &str, other: &str) -> io::Result<()> {
    let refused = |why: String| io::Error::new(io::ErrorKind::Unsupported, why);
    let theirs: String = match read_message_capped(r, BUILD_MAX_LEN) {
        Ok(theirs) => theirs,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            return Err(refused(format!(
                "refused: {other} opened with no build ({e}), an older build; this process is build `{ours}`"
            )));
        }
        Err(e) => return Err(e),
    };
    if theirs == ours {
        return Ok(());
    }
    Err(refused(format!(
        "refused: {other} is build `{theirs}`, this process is build `{ours}`: the pipe's messages are \
         positional, so both ends must be one build (a deploy replaced the binary under a running hub: \
         restart it)"
    )))
}

/// A codec's error as the frame's refusal.
fn invalid(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// **A NAMED island inside a positional message** (`#[serde(with = "vike_hub_protocol::child_pipe::named")]` on
/// the field): the payload crosses as the bytes of a msgpack body of its own, with field names, so a type
/// that leaves a field out before its last one (the module doc) keeps every later field in its slot.
pub mod named {
    use std::marker::PhantomData;

    use serde::de::{DeserializeOwned, Deserializer, Visitor};
    use serde::ser::{Serialize, Serializer};

    /// `value` as the bytes of its named msgpack body.
    ///
    /// # Errors
    /// The encoding's, as the serializer's own error.
    pub fn serialize<T: Serialize, S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        let body =
            rmp_serde::to_vec_named(value).map_err(<S::Error as serde::ser::Error>::custom)?;
        s.serialize_bytes(&body)
    }

    /// The value the bytes of a named msgpack body hold.
    ///
    /// # Errors
    /// Bytes that are not a `T`'s body, as the deserializer's own error.
    pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(
        d: D,
    ) -> Result<T, D::Error> {
        struct Body<T>(PhantomData<T>);
        impl<T: DeserializeOwned> Visitor<'_> for Body<T> {
            type Value = T;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the bytes of a named msgpack body")
            }
            fn visit_bytes<E: serde::de::Error>(self, body: &[u8]) -> Result<T, E> {
                rmp_serde::from_slice(body).map_err(E::custom)
            }
        }
        d.deserialize_bytes(Body(PhantomData))
    }
}

#[cfg(test)]
#[path = "child_pipe_tests.rs"]
mod child_pipe_tests;
