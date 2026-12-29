//! A segment written for a TEST out of records it holds: TYPED (journal format 39, decision 0316), each record's new
//! words in ONE dictionary frame right before it, as the writer puts them ([`typed_segment_bytes`], [`retype_segment`]);
//! or NAMED, the msgpack a build of 34..=38 wrote, which this build reads offline and neither restores nor writes
//! ([`name_segment`]). TEST SUPPORT only (`cfg(test)` or the `test-support` feature, which only dev edges turn on).

use std::io;
use std::path::Path;
use std::sync::Arc;

use vike_model::orders::client_id::{
    OrderSessionsRead, OrderSessionsRender, with_order_table_render,
};

use super::dictionary::SegmentDictionary;
use super::records::{encode_dictionary_frame, encode_record};
use crate::format::{BASE_VERSION, HEADER, MAGIC, REBALANCE_ID_VERSION};
use crate::frame::{fnv1a32, walk_frames};
use crate::record::JournalRecord;
use crate::segment::segment_path;

/// The bytes of a typed segment: its header (stamped [`BASE_VERSION`], what this build writes, and `first_sequence`),
/// then every record of `records` behind the dictionary frame its first words need, then zeros up to `len` (when
/// larger). Their order keys are written through `sessions`, the table they belong to.
///
/// # Panics
/// On a record the codec refuses (a retired kind, an `Ingest` the core never journals): a test that plants one
/// states a value no writer could write.
pub fn typed_segment_bytes<S: OrderSessionsRender + ?Sized>(
    first_sequence: u64,
    records: &[JournalRecord],
    len: usize,
    sessions: &S,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(len.max(HEADER));
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&BASE_VERSION.to_le_bytes());
    out.extend_from_slice(&first_sequence.to_le_bytes());
    let mut dict = SegmentDictionary::default();
    let frame = |out: &mut Vec<u8>, payload: &[u8]| {
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&fnv1a32(payload).to_le_bytes());
        out.extend_from_slice(payload);
    };
    for record in records {
        let mut payload = Vec::new();
        encode_record(&mut payload, &record.as_record_ref(), &mut dict, Some(sessions.as_face()))
            .unwrap_or_else(|e| panic!("a typed record encodes ({e}): {record:?}"));
        let mut words = Vec::new();
        if encode_dictionary_frame(&mut words, &mut dict) {
            frame(&mut out, &words);
        }
        frame(&mut out, &payload);
    }
    if out.len() < len {
        out.resize(len, 0);
    }
    out
}

/// Writes segment `index` of `dir` typed ([`typed_segment_bytes`]), replacing any file of that name.
pub fn write_typed_segment<S: OrderSessionsRender + ?Sized>(
    dir: &Path,
    index: u64,
    first_sequence: u64,
    records: &[JournalRecord],
    len: usize,
    sessions: &S,
) -> io::Result<()> {
    std::fs::write(
        segment_path(dir, index),
        typed_segment_bytes(first_sequence, records, len, sessions),
    )
}

/// Rewrites the segment at `path` TYPED: the records its walk reads, in order, behind a header with its own first
/// sequence, at its own file length. What a test turns a named journal a real core wrote into the same journal in
/// this build's format with. Returns how many records it holds. Its order keys are read into a new table of type `S`
/// (the host's, `vike_order_sessions::OrderSessions`).
pub fn retype_segment<S: OrderSessionsRead + Default>(path: &Path) -> io::Result<usize> {
    let (first_sequence, records, len, sessions) = segment_records::<S>(path)?;
    std::fs::write(path, typed_segment_bytes(first_sequence, &records, len, &sessions))?;
    Ok(records.len())
}

/// Rewrites the segment at `path` NAMED: the records its walk reads, in order, each its msgpack (`crate::frame`'s
/// `encode_into`) behind a header stamped 38 (the last named format) with its own first sequence, at its own file
/// length. What a test turns a journal this build wrote (typed) into the journal a build of 34..=38 wrote with, to
/// read or doctor as that one, or to see its restore refused. Returns how many records it holds. Its order keys are
/// read into a new table of type `S` ([`retype_segment`]'s).
pub fn name_segment<S: OrderSessionsRead + Default>(path: &Path) -> io::Result<usize> {
    let (first_sequence, records, len, sessions) = segment_records::<S>(path)?;
    let mut out = Vec::with_capacity(len.max(HEADER));
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&REBALANCE_ID_VERSION.to_le_bytes());
    out.extend_from_slice(&first_sequence.to_le_bytes());
    for record in &records {
        let mut payload = Vec::new();
        with_order_table_render(&sessions, || crate::frame::encode_into(&mut payload, record));
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&fnv1a32(&payload).to_le_bytes());
        out.extend_from_slice(&payload);
    }
    if out.len() < len {
        out.resize(len, 0);
    }
    std::fs::write(path, out)?;
    Ok(records.len())
}

/// The segment at `path`: its header's first sequence, the records its walk reads, its file length, and the table of
/// their order keys (one of this read's own: written back through it, a key is its text again).
fn segment_records<S: OrderSessionsRead + Default>(
    path: &Path,
) -> io::Result<(u64, Vec<JournalRecord>, usize, Arc<S>)> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < HEADER || u32::from_le_bytes(bytes[0..4].try_into().unwrap()) != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a journal segment"));
    }
    let first_sequence = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let (mut records, sessions) = (Vec::new(), Arc::<S>::default());
    let keys = Arc::clone(&sessions).into_reader();
    walk_frames(&bytes, HEADER, Some(&keys), |record| records.push(record));
    Ok((first_sequence, records, bytes.len(), sessions))
}
