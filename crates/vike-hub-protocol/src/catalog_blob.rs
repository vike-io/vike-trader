//! **The catalog verb's answer** (the refusal frame's spec, §4.2): the blob a hub serves
//! (`vike_errors::served_catalog`, built by `vike-errors-table`), LZ4-packed with its size in front, and its reader,
//! which judges the caps (`crate::limits::CATALOG_PACKED_MAX_LEN`, `CATALOG_UNPACKED_MAX_LEN`) before it unpacks a
//! byte. Answered to a [`crate::handshake::HandshakeFrame::Catalog`] under `crate::features::FEATURE_CATALOG`; no hub
//! wires it yet.

use crate::limits::{CATALOG_PACKED_MAX_LEN, CATALOG_UNPACKED_MAX_LEN};

/// `blob`, packed: LZ4 block, its unpacked size first (4 bytes, little-endian).
#[must_use]
pub fn pack(blob: &[u8]) -> Vec<u8> {
    lz4_flex::block::compress_prepend_size(blob)
}

/// The blob `packed` holds, or `None` past a cap (the packed length, or the size it states, judged first) or for
/// bytes that do not unpack.
#[must_use]
pub fn unpack(packed: &[u8]) -> Option<Vec<u8>> {
    if packed.len() > CATALOG_PACKED_MAX_LEN {
        return None;
    }
    let stated = u32::from_le_bytes(packed.get(..4)?.try_into().ok()?);
    if usize::try_from(stated).ok()? > CATALOG_UNPACKED_MAX_LEN {
        return None;
    }
    lz4_flex::block::decompress_size_prepended(packed).ok()
}

#[cfg(test)]
mod tests {
    use super::{pack, unpack};
    use crate::limits::{CATALOG_PACKED_MAX_LEN, CATALOG_UNPACKED_MAX_LEN};

    #[test]
    fn a_blob_round_trips_and_a_cap_refuses_before_unpacking() {
        let blob = br#"{"entries":[],"vocabularies":[],"sections":[]}"#;
        assert_eq!(unpack(&pack(blob)).as_deref(), Some(&blob[..]));
        let mut too_big = pack(blob);
        let stated = u32::try_from(CATALOG_UNPACKED_MAX_LEN + 1).expect("fits");
        too_big[..4].copy_from_slice(&stated.to_le_bytes());
        assert_eq!(unpack(&too_big), None, "a stated size past the cap");
        assert_eq!(
            unpack(&vec![0; CATALOG_PACKED_MAX_LEN + 1]),
            None,
            "a packed length past the cap"
        );
        assert_eq!(unpack(&[1, 0]), None, "no size");
        assert_eq!(unpack(&[200, 0, 0, 0, 0xff]), None, "bytes that do not unpack");
    }
}
