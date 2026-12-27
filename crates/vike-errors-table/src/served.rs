//! **The catalog this process SERVES** (the refusal frame's spec, §4.2): its own table, the words of every vocabulary
//! of `vike_model::VOCABULARIES`, and one section per relayed producer (none until a hub fetches an upstream's, PR 1b
//! on), as JSON. Its digest is the FNV-1a 64 of that blob, so a reader at the same build holds the same digest and
//! fetches nothing. Built once per process, on its first read (a hub's first `Welcome`); `teach_catalog` hands
//! [`served`] to the kit (`vike_errors::served_catalog`).
//!
//! A row is `[id, word, template, params, carries, retired]`, a vocabulary `[number, [[code, word], ..]]`, a section
//! `[producer, [row, ..]]`: arrays, not objects, to keep the blob under a quarter of the verb's caps
//! (`vike_hub_protocol::limits`'s `CATALOG_UNPACKED_MAX_LEN`).

use std::sync::OnceLock;

use serde::Serialize;
use vike_errors::Producer;

use crate::{ENTRIES, Entry, retired};

#[derive(Serialize)]
struct Row<'a>(u64, &'a str, &'a str, &'a [&'a str], Option<usize>, bool);

#[derive(Serialize)]
struct Blob<'a> {
    entries: Vec<Row<'a>>,
    vocabularies: Vec<(u16, Vec<(u16, String)>)>,
    sections: Vec<(u8, Vec<Row<'a>>)>,
}

static SERVED: OnceLock<(u64, Vec<u8>)> = OnceLock::new();

/// This process's served digest and blob.
pub(crate) fn served() -> (u64, &'static [u8]) {
    let (digest, blob) = SERVED.get_or_init(|| {
        let blob = blob_of(&[]);
        (vike_utility::fnv::fnv1a64(&blob), blob)
    });
    (*digest, blob)
}

/// The blob of this build's table with `sections`.
pub(crate) fn blob_of(sections: &[(Producer, &[Entry])]) -> Vec<u8> {
    fn rows(entries: &[Entry]) -> Vec<Row<'_>> {
        entries
            .iter()
            .map(|entry| {
                Row(
                    entry.id.0,
                    entry.word,
                    entry.template,
                    entry.params,
                    entry.carries,
                    retired(entry.id),
                )
            })
            .collect()
    }
    let vocabularies = vike_model::VOCABULARIES
        .iter()
        .map(|vocabulary| {
            let words: Vec<(u16, String)> =
                (0..=u16::MAX).filter_map(|code| Some((code, vocabulary.word(code)?))).collect();
            (vocabulary.ty(), words)
        })
        .collect();
    let blob = Blob {
        entries: rows(ENTRIES),
        vocabularies,
        sections: sections
            .iter()
            .map(|(producer, entries)| (producer.code(), rows(entries)))
            .collect(),
    };
    // numbers, strings and arrays only: nothing in it can fail to write
    serde_json::to_vec(&blob).unwrap_or_default()
}
