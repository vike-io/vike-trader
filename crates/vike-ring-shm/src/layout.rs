//! **The region's map**: every offset as a `u32` CELL index (byte offset / 4), little-endian, one build's. Lines that two
//! sides write are 128 bytes apart (x86-64's adjacent-line prefetcher pairs 64-byte lines).
//!
//! | byte | cell | what | written by |
//! |---|---|---|---|
//! | 0 | 0 | magic `VRS1` | host, before the spawn |
//! | 4 | 1 | layout 1 | host |
//! | 8 | 2 | slot bytes, 16384 | host |
//! | 12 | 3 | slot count, 8 | host |
//! | 16 | 4 | region bytes, 266240 | host |
//! | 128 | 32 | to-child head | host |
//! | 256 | 64 | to-child tail | child |
//! | 260 | 65 | to-child wait (the child's futex word) | child sets 1; host stores 0 |
//! | 384 | 96 | from-child head | child |
//! | 512 | 128 | from-child tail | host |
//! | 516 | 129 | from-child wait (the host's futex word) | host sets 1; child and the host's waker store 0 |
//! | 4096 | 1024 | to-child slots | host |
//! | 135168 | 33792 | from-child slots | child |
//!
//! The host never reads the header back: it holds these constants. The child refuses one that is not this build's.

// Off Linux no region is made, so only the public sizes are read (`src/off_linux.rs`).
#![cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "the map is read only by the Linux modules")
)]

/// The header's first cell: `VRS1`.
pub(crate) const MAGIC: u32 = u32::from_le_bytes(*b"VRS1");
/// The header's second cell: this map's version.
pub(crate) const LAYOUT: u32 = 1;
/// The header's page.
pub(crate) const HEADER_BYTES: usize = 4096;
/// One slot: its head words, padding to a cache line, then the payload.
pub const SLOT_BYTES: usize = 16 << 10;
/// Slots per ring. A power of two: a position's slot is its low bits.
pub const SLOT_COUNT: usize = 8;
/// A slot's head and padding: the payload starts on its own cache line.
pub(crate) const SLOT_HEAD_BYTES: usize = 64;
/// The most bytes one slot carries; a longer message crosses the caller's socket ([`crate::SlotKind::OnSocket`]).
pub const SLOT_PAYLOAD: usize = SLOT_BYTES - SLOT_HEAD_BYTES;
/// The whole region: the header page and both rings.
pub(crate) const REGION_BYTES: usize = HEADER_BYTES + 2 * SLOT_BYTES * SLOT_COUNT;
/// The region in cells.
pub(crate) const REGION_CELLS: usize = REGION_BYTES / 4;
/// A slot in cells.
pub(crate) const SLOT_CELLS: usize = SLOT_BYTES / 4;
/// A slot's head and padding in cells.
pub(crate) const SLOT_HEAD_CELLS: usize = SLOT_HEAD_BYTES / 4;
/// The most wake-ups with no progress one wait takes before it is [`crate::RingShmFault::Spurious`]: an honest wait sees
/// one only on a signal (`EINTR`) or a late wake of a slot it already took.
pub const SPURIOUS_WAKES_MAX: u32 = 64;

/// The header's cells.
pub(crate) const HEADER_MAGIC: usize = 0;
pub(crate) const HEADER_LAYOUT: usize = 1;
pub(crate) const HEADER_SLOT_BYTES: usize = 2;
pub(crate) const HEADER_SLOT_COUNT: usize = 3;
pub(crate) const HEADER_REGION_BYTES: usize = 4;

/// The to-child ring's cells.
pub(crate) const TO_CHILD_HEAD: usize = 128 / 4;
pub(crate) const TO_CHILD_TAIL: usize = 256 / 4;
pub(crate) const TO_CHILD_WAIT: usize = 260 / 4;
pub(crate) const TO_CHILD_SLOTS: usize = HEADER_BYTES / 4;
/// The from-child ring's cells.
pub(crate) const FROM_CHILD_HEAD: usize = 384 / 4;
pub(crate) const FROM_CHILD_TAIL: usize = 512 / 4;
pub(crate) const FROM_CHILD_WAIT: usize = 516 / 4;
pub(crate) const FROM_CHILD_SLOTS: usize = (HEADER_BYTES + SLOT_BYTES * SLOT_COUNT) / 4;

/// Which of the two rings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ring {
    /// The host's events: the host produces, the child consumes.
    ToChild,
    /// The child's replies: the child produces, the host consumes.
    FromChild,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every offset of the module doc's table, the 128-byte spacing of what two sides write, and the sizes.
    #[test]
    fn the_map_is_the_tables() {
        let bytes = |cell: usize| cell * 4;
        assert_eq!(MAGIC.to_le_bytes(), *b"VRS1");
        let header = [
            HEADER_MAGIC,
            HEADER_LAYOUT,
            HEADER_SLOT_BYTES,
            HEADER_SLOT_COUNT,
            HEADER_REGION_BYTES,
        ];
        assert_eq!(header.map(bytes), [0, 4, 8, 12, 16]);
        assert_eq!(
            [TO_CHILD_HEAD, TO_CHILD_TAIL, TO_CHILD_WAIT].map(bytes),
            [128, 256, 260],
            "to-child"
        );
        assert_eq!(
            [FROM_CHILD_HEAD, FROM_CHILD_TAIL, FROM_CHILD_WAIT].map(bytes),
            [384, 512, 516],
            "from-child"
        );
        assert_eq!((bytes(TO_CHILD_SLOTS), bytes(FROM_CHILD_SLOTS)), (4096, 135_168));
        // what the host writes and what the child writes never share a 128-byte pair of lines
        let line = |cell: usize| bytes(cell) / 128;
        for (host, child) in [(TO_CHILD_HEAD, TO_CHILD_TAIL), (FROM_CHILD_TAIL, FROM_CHILD_HEAD)] {
            assert_ne!(line(host), line(child));
        }
        assert_eq!(line(TO_CHILD_TAIL), line(TO_CHILD_WAIT), "the child's tail and its futex word");
        assert_eq!(REGION_BYTES, 266_240);
        assert_eq!(SLOT_PAYLOAD, 16_320);
        assert!(SLOT_COUNT.is_power_of_two() && REGION_BYTES.is_multiple_of(4096));
        assert_eq!(
            FROM_CHILD_SLOTS + SLOT_COUNT * SLOT_CELLS,
            REGION_CELLS,
            "the rings fill the region"
        );
    }
}
