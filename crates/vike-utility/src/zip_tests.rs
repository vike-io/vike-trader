use std::io::{Cursor, Read, Write};

use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

use super::*;

const LOG: &str =
    "2026-11-25T10:00:00.000Z  INFO vike_trader: one line of the kind a bundle carries\n";

/// A zip of `members`, written here.
fn ours(members: &[(&str, &[u8], Method)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Vec::new());
    for (name, bytes, method) in members {
        zip.add(name, *bytes, *method).unwrap();
    }
    zip.finish().unwrap()
}

/// Every member of `zip`, read whole here.
fn read_all(zip: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ZipError> {
    let reader = ZipReader::new(zip)?;
    reader
        .members()
        .iter()
        .map(|m| {
            let mut bytes = Vec::new();
            reader.open(m)?.read_to_end(&mut bytes)?;
            Ok((m.name.clone(), bytes))
        })
        .collect()
}

/// The check a member's stream failed at its end, if that is what `e` is.
fn end_check(e: &ZipError) -> Option<&ZipError> {
    match e {
        ZipError::Io(io) => io.get_ref()?.downcast_ref::<ZipError>(),
        _ => None,
    }
}

/// `zip` with `bytes` written over it at `at`.
fn patched(zip: &[u8], at: usize, bytes: &[u8]) -> Vec<u8> {
    let mut out = zip.to_vec();
    out[at..at + bytes.len()].copy_from_slice(bytes);
    out
}

fn central_at(zip: &[u8]) -> usize {
    zip.windows(4).position(|w| w == CENTRAL).unwrap()
}

#[test]
fn what_we_write_we_read_back_deflated_or_stored() {
    let log = LOG.repeat(200);
    let zip = ours(&[
        ("logs/vike-trader.2026-11-25", log.as_bytes(), Method::Deflated),
        ("manifest.json", b"{\"level\":\"info\"}", Method::Stored),
        ("empty", b"", Method::Deflated),
        ("заметка.txt", "слова пользователя".as_bytes(), Method::Stored),
    ]);
    assert_eq!(
        read_all(&zip).unwrap(),
        vec![
            ("logs/vike-trader.2026-11-25".to_string(), log.clone().into_bytes()),
            ("manifest.json".to_string(), b"{\"level\":\"info\"}".to_vec()),
            ("empty".to_string(), Vec::new()),
            ("заметка.txt".to_string(), "слова пользователя".as_bytes().to_vec()),
        ]
    );
    assert!(zip.len() < log.len() / 4, "the log was deflated: {} bytes", zip.len());
    let reader = ZipReader::new(&zip).unwrap();
    let mut manifest = String::new();
    reader
        .open(reader.member("manifest.json").unwrap())
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    assert_eq!(manifest, "{\"level\":\"info\"}", "one member read by its name");
}

#[test]
fn an_empty_archive_is_its_end_record_alone() {
    let zip = ZipWriter::new(Vec::new()).finish().unwrap();
    assert_eq!(zip.len(), 22);
    assert!(ZipReader::new(&zip).unwrap().members().is_empty());
    assert_eq!(::zip::ZipArchive::new(Cursor::new(&zip)).unwrap().len(), 0);
}

#[test]
fn our_file_opens_in_the_zip_crate() {
    let log = LOG.repeat(200);
    let expected = [
        ("logs/a.log", log.as_bytes(), Method::Deflated, ::zip::CompressionMethod::Deflated),
        (
            "notes/ü.txt",
            "stored, UTF-8 named".as_bytes(),
            Method::Stored,
            ::zip::CompressionMethod::Stored,
        ),
    ];
    let members: Vec<_> = expected.iter().map(|(n, b, m, _)| (*n, *b, *m)).collect();
    let zip = ours(&members);
    let mut archive = ::zip::ZipArchive::new(Cursor::new(&zip)).unwrap();
    assert_eq!(archive.len(), 2);
    for (at, (name, bytes, _, method)) in expected.iter().enumerate() {
        let mut file = archive.by_index(at).unwrap();
        assert_eq!(file.name().unwrap(), *name);
        assert_eq!(file.compression(), *method);
        let mut read = Vec::new();
        file.read_to_end(&mut read).unwrap();
        assert_eq!(read, *bytes, "{name}");
    }
}

#[test]
fn the_zip_crates_file_opens_here_seekable_or_streamed() {
    let log = LOG.repeat(200);
    let options = |method| ::zip::write::SimpleFileOptions::default().compression_method(method);
    let mut seekable = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
    seekable.start_file("a.log", options(::zip::CompressionMethod::Deflated)).unwrap();
    seekable.write_all(log.as_bytes()).unwrap();
    seekable.start_file("b.txt", options(::zip::CompressionMethod::Stored)).unwrap();
    seekable.write_all(b"stored").unwrap();
    let seekable = seekable.finish().unwrap().into_inner();
    assert_eq!(
        read_all(&seekable).unwrap(),
        vec![
            ("a.log".to_string(), log.clone().into_bytes()),
            ("b.txt".to_string(), b"stored".to_vec())
        ]
    );

    // No seek: the CRC and the sizes follow the data in a data descriptor, and the directory has them.
    let mut streamed = ::zip::ZipWriter::new_stream(Vec::new());
    streamed.start_file("a.log", options(::zip::CompressionMethod::Deflated)).unwrap();
    streamed.write_all(log.as_bytes()).unwrap();
    let streamed = streamed.finish().unwrap().into_inner();
    assert_ne!(u16::from_le_bytes([streamed[6], streamed[7]]) & 8, 0, "a data descriptor");
    assert_eq!(read_all(&streamed).unwrap(), vec![("a.log".to_string(), log.into_bytes())]);
}

#[test]
fn a_damaged_member_is_refused_by_its_crc_at_the_end_of_its_stream() {
    let zip = ours(&[("note.txt", b"the bytes as written", Method::Stored)]);
    let at = zip.windows(5).position(|w| w == b"bytes").unwrap();
    let err = read_all(&patched(&zip, at, b"B")).unwrap_err();
    assert!(matches!(end_check(&err), Some(ZipError::Crc { .. })), "{err}");
    assert!(err.to_string().contains("note.txt: its bytes' CRC-32 is"), "{err}");

    let zip = ours(&[("a.log", LOG.as_bytes(), Method::Deflated)]);
    let crc = central_at(&zip) + 16;
    let err = read_all(&patched(&zip, crc, &[zip[crc] ^ 1])).unwrap_err();
    assert!(matches!(end_check(&err), Some(ZipError::Crc { .. })), "{err}");

    let size = central_at(&zip) + 24;
    let err = read_all(&patched(&zip, size, &1u32.to_le_bytes())).unwrap_err();
    assert!(matches!(end_check(&err), Some(ZipError::Size { stated: 1, .. })), "{err}");
}

#[test]
fn a_file_cut_short_anywhere_is_refused_never_misread() {
    let zip = ours(&[
        ("a.log", LOG.repeat(50).as_bytes(), Method::Deflated),
        ("b.txt", b"stored", Method::Stored),
    ]);
    let directory = central_at(&zip);
    assert!(matches!(ZipReader::new(&zip[..directory]), Err(ZipError::Truncated)));
    for cut in 0..zip.len() {
        assert!(read_all(&zip[..cut]).is_err(), "cut at {cut} of {}", zip.len());
    }
    assert!(matches!(ZipReader::new(b"not a zip at all, just bytes"), Err(ZipError::NotAZip)));
    assert!(matches!(ZipReader::new(b""), Err(ZipError::NotAZip)));
}

#[test]
fn encryption_another_method_zip64_and_a_misplaced_record_are_refused_in_words() {
    let zip = ours(&[("a.txt", b"x", Method::Stored)]);
    let (central, end) = (central_at(&zip), zip.len() - 22);
    let first = |zip: &[u8]| {
        let reader = ZipReader::new(zip).unwrap();
        reader.open(&reader.members()[0]).err()
    };

    let encrypted = patched(&zip, central + 8, &(FLAG_UTF8 | FLAG_ENCRYPTED).to_le_bytes());
    assert!(matches!(first(&encrypted), Some(ZipError::Encrypted(name)) if name == "a.txt"));
    let bzip2 = first(&patched(&zip, central + 10, &12u16.to_le_bytes())).unwrap();
    assert!(matches!(bzip2, ZipError::Method(_, 12)));
    assert_eq!(
        bzip2.to_string(),
        "a.txt: compression method 12 is neither stored (0) nor deflate (8)"
    );
    let disagrees = first(&patched(&zip, 8, &DEFLATED.to_le_bytes()));
    assert!(matches!(disagrees, Some(ZipError::BadMember(name)) if name == "a.txt"));
    let elsewhere = first(&patched(&zip, central + 42, &1u32.to_le_bytes()));
    assert!(matches!(elsewhere, Some(ZipError::BadMember(_))));

    for zip64 in [
        patched(&zip, end + 16, &u32::MAX.to_le_bytes()),
        patched(&zip, end + 12, &u32::MAX.to_le_bytes()),
        patched(&zip, central + 20, &u32::MAX.to_le_bytes()),
        patched(&zip, central + 42, &u32::MAX.to_le_bytes()),
    ] {
        assert!(matches!(ZipReader::new(&zip64), Err(ZipError::Zip64)));
    }
    // ⚠ The one ZIP64 marker read past: the decoded size, which only the length check needs.
    let marked = patched(&zip, central + 24, &u32::MAX.to_le_bytes());
    assert_eq!(read_all(&marked).unwrap(), vec![("a.txt".to_string(), b"x".to_vec())]);

    let moved = patched(&zip, end + 16, &1u32.to_le_bytes());
    assert!(matches!(ZipReader::new(&moved), Err(ZipError::BadDirectory)));
    let reader = ZipReader::new(&zip).unwrap();
    assert!(matches!(reader.member("b.txt"), Err(ZipError::Missing(name)) if name == "b.txt"));
}

#[test]
fn the_writer_refuses_what_32_bits_cannot_say_and_writes_nothing_for_it() {
    let mut zip = ZipWriter::new(Vec::new());
    let long = "n".repeat(usize::from(u16::MAX) + 1);
    assert!(matches!(zip.add(&long, &b""[..], Method::Stored), Err(ZipError::TooLarge)));
    for n in 0..u16::MAX {
        zip.add(&n.to_string(), &b""[..], Method::Stored).unwrap();
    }
    assert!(matches!(zip.add("one more", &b""[..], Method::Stored), Err(ZipError::TooLarge)));
    let zip = zip.finish().unwrap();
    assert_eq!(ZipReader::new(&zip).unwrap().members().len(), usize::from(u16::MAX));
    assert_eq!(::zip::ZipArchive::new(Cursor::new(&zip)).unwrap().len(), usize::from(u16::MAX));
}

/// A sink that takes `room` bytes, then fails.
struct Full {
    room: usize,
}

impl Write for Full {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.room == 0 {
            return Err(std::io::Error::other("the disk is full"));
        }
        let n = buf.len().min(self.room);
        self.room -= n;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failing_source_writes_nothing_and_a_failing_sink_breaks_the_writer() {
    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the log was rotated away"))
        }
    }
    let mut zip = ZipWriter::new(Vec::new());
    assert!(matches!(zip.add("gone.log", Failing, Method::Deflated), Err(ZipError::Io(_))));
    zip.add("kept.txt", &b"kept"[..], Method::Stored).unwrap();
    let zip = zip.finish().unwrap();
    assert_eq!(read_all(&zip).unwrap(), vec![("kept.txt".to_string(), b"kept".to_vec())]);

    let mut zip = ZipWriter::new(Full { room: 10 });
    assert!(matches!(zip.add("a.txt", &b"abc"[..], Method::Stored), Err(ZipError::Io(_))));
    assert!(matches!(zip.add("b.txt", &b"abc"[..], Method::Stored), Err(ZipError::Broken)));
    assert!(matches!(zip.finish(), Err(ZipError::Broken)));
}

/// The fixed zip the damage property spoils: a deflated member and a stored one.
fn sample() -> Vec<u8> {
    ours(&[
        ("a.log", LOG.repeat(20).as_bytes(), Method::Deflated),
        ("b.txt", b"stored", Method::Stored),
    ])
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("proptest-regressions"))),
        ..ProptestConfig::default()
    })]

    /// Whatever we write, we read back: every name and every byte, in order.
    #[test]
    fn what_we_write_reads_back(
        members in prop::collection::vec(
            ("[a-z0-9/._-]{1,24}|\\PC{1,8}", prop::collection::vec(any::<u8>(), 0..2048), any::<bool>()),
            0..8,
        ),
    ) {
        let mut zip = ZipWriter::new(Vec::new());
        for (name, bytes, deflate) in &members {
            let method = if *deflate { Method::Deflated } else { Method::Stored };
            zip.add(name, bytes.as_slice(), method).unwrap();
        }
        let zip = zip.finish().unwrap();
        let expected: Vec<_> = members.iter().map(|(name, bytes, _)| (name.clone(), bytes.clone())).collect();
        prop_assert_eq!(read_all(&zip).unwrap(), expected);
    }

    /// A zip with any byte changed and cut anywhere is read without a panic: refused, or read as far as
    /// its checks pass.
    #[test]
    fn a_damaged_zip_never_panics(at in any::<prop::sample::Index>(), byte in any::<u8>(), cut in any::<prop::sample::Index>()) {
        let mut zip = sample();
        let at = at.index(zip.len());
        zip[at] = byte;
        let _ = read_all(&zip[..cut.index(zip.len() + 1)]);
    }
}
