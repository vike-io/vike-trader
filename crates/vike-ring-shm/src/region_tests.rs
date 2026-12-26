//! The region: what `create` writes passes `attach`, each header field changed alone is refused, the seals hold for
//! every holder, and a descriptor that is no region is refused.

use std::sync::atomic::Ordering;

use super::*;

/// A header written by `create` passes `attach`; each of its fields changed alone is refused by name, and the region
/// the refused child mapped is the host's (one memory, two mappings).
#[test]
fn the_child_attaches_this_builds_header_and_refuses_each_other_field() {
    let host = RingShmHost::create().expect("a region");
    let child = RingShmChild::attach(host.file()).expect("this build's header");
    for (cell, what, want) in HEADER {
        child.raw_cells()[cell].store(want ^ 1, Ordering::Relaxed);
        let refused = RingShmChild::attach(host.file()).err().expect("another header is refused");
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
        assert!(refused.to_string().contains(what), "{what}: {refused}");
        child.raw_cells()[cell].store(want, Ordering::Relaxed);
    }
    RingShmChild::attach(host.file()).expect("the header put back");
}

/// The seals hold for every holder: no one can shrink, grow or re-seal the region, so no page under a mapping can go.
#[test]
fn no_holder_can_resize_the_region() {
    let host = RingShmHost::create().expect("a region");
    let other = host.file().try_clone().expect("a second holder, as the child is");
    assert!(other.set_len(4096).is_err(), "shrink");
    assert!(other.set_len(2 * REGION_BYTES as u64).is_err(), "grow");
    assert_eq!(other.metadata().expect("stat").len(), REGION_BYTES as u64);
    let seal = rustix::fs::fcntl_add_seals(&other, rustix::fs::SealFlags::WRITE);
    assert!(seal.is_err(), "no new seal: the region cannot be made read-only under the host");
}

/// A descriptor that is no region (a pipe, a file of another size) is refused before anything is mapped.
#[test]
fn a_descriptor_that_is_no_region_is_refused() {
    let (reader, _writer) = std::io::pipe().expect("a pipe");
    assert!(RingShmChild::attach(&reader).is_err(), "a pipe");
    let file = tempfile_of(REGION_BYTES as u64 - 4);
    let refused = RingShmChild::attach(&file).err().expect("a short file");
    assert!(refused.to_string().contains("bytes"), "{refused}");
}

/// A plain anonymous file of `len` bytes (a memfd with no seals).
fn tempfile_of(len: u64) -> File {
    let fd = rustix::fs::memfd_create("vike-ring-shm-test", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("a memfd");
    let file = File::from(fd);
    file.set_len(len).expect("its size");
    file
}
