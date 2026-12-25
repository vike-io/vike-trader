//! Test doubles the unit tests and the integration binaries of this crate share (`test-support` only:
//! this crate's own `tests/` reach it through its self-referential dev-dependency, and the
//! datahub's import tests through theirs).

use std::cell::Cell;
use std::io::Read;

/// Hand-built SEC fixtures in the SEC's documented formats, and a many-member zip of them.
pub mod sec_edgar;

use vike_utility::zip::{Method, ZipWriter};

/// A one-member zip as Binance writes it: one deflated member, its directory entry, the end record.
/// Written by the one zip writer (`vike_utility::zip`).
pub fn zip_of(name: &str, body: &[u8]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Vec::new());
    zip.add(name, body, Method::Deflated).expect("a zip in memory");
    zip.finish().expect("a zip in memory")
}

/// A zip of one local header naming `name` with `method`, then `stream`, then `entries` central
/// entries carrying `crc` and each pointing at that one header, then the end record: the shapes a zip
/// reader must refuse are built with it, by hand, since the writer writes none of them. Everything
/// but the parts given is what a reader expects (the sizes, the offsets, the count), so a refusal is
/// for those parts.
pub fn zip_parts(name: &str, method: u16, stream: &[u8], crc: u32, entries: usize) -> Vec<u8> {
    let mut body = stream.to_vec();
    if method == 8 {
        body.clear();
        flate2::bufread::DeflateDecoder::new(stream)
            .read_to_end(&mut body)
            .expect("a deflate stream");
    }
    let le32 = |n: usize| u32::try_from(n).expect("a small zip").to_le_bytes();
    let name_len = u16::try_from(name.len()).expect("a short name").to_le_bytes();
    let mut fields = method.to_le_bytes().to_vec();
    fields.extend([0u8; 4]); // time and date
    fields.extend(crc.to_le_bytes());
    fields.extend(le32(stream.len()));
    fields.extend(le32(body.len()));
    fields.extend(name_len);
    let mut out = b"PK\x03\x04\x14\x00\x00\x00".to_vec();
    out.extend(&fields);
    out.extend([0u8; 2]);
    out.extend(name.as_bytes());
    out.extend(stream);
    let directory = out.len();
    for _ in 0..entries {
        out.extend(b"PK\x01\x02\x14\x00\x14\x00\x00\x00");
        out.extend(&fields);
        out.extend([0u8; 16]); // extra, comment, disk, attributes, and the header's offset, 0
        out.extend(name.as_bytes());
    }
    let count = u16::try_from(entries).expect("a few entries").to_le_bytes();
    let size = le32(out.len() - directory);
    out.extend(b"PK\x05\x06\x00\x00\x00\x00");
    out.extend(count);
    out.extend(count);
    out.extend(size);
    out.extend(le32(directory));
    out.extend([0u8; 2]);
    out
}

/// A `should_stop` probe that answers `false` to its first `k` asks and `true` from then on: "fires
/// after chunk `k`", since an ingest asks once at the top of every chunk. It counts its asks, and it
/// latches the way the datahub's does: once it has said stop, it keeps saying it.
pub struct FiresAfter {
    k: usize,
    /// How many times the ingest asked.
    pub asked: Cell<usize>,
}

impl FiresAfter {
    /// A probe that fires after chunk `k`.
    pub fn new(k: usize) -> Self {
        FiresAfter { k, asked: Cell::new(0) }
    }

    /// One ask: `true` once more than `k` asks were made.
    pub fn ask(&self) -> bool {
        self.asked.set(self.asked.get() + 1);
        self.asked.get() > self.k
    }
}

/// **Yahoo's chart answers with `events=split`, as Yahoo gave them on 2026-11-16** and trimmed to their last two bars
/// (`crate::eod::yahoo::fetch_splits` asks for them): Netflix (three splits, the 10-for-1 of 2025-11-17 last), Apple
/// (five, the 4-for-1 of 2020-08-31 last) and Accenture (none).
pub const YAHOO_NFLX_SPLITS: &str = include_str!("../tests/fixtures/yahoo/NFLX-splits.json");
/// Apple's answer; see [`YAHOO_NFLX_SPLITS`].
pub const YAHOO_AAPL_SPLITS: &str = include_str!("../tests/fixtures/yahoo/AAPL-splits.json");
/// Accenture's answer, which lists no split; see [`YAHOO_NFLX_SPLITS`].
pub const YAHOO_ACN_NO_SPLITS: &str = include_str!("../tests/fixtures/yahoo/ACN-no-splits.json");

/// **NSE's daily cash-market files as NSE served them, measured from the CI box on 2026-12-21.** This one is the WHOLE real
/// zip of the first week's first Monday, 1994-11-07 (`cm07NOV1994bhav.csv.zip`: one member, 85 `EQ` rows).
pub const NSE_CM_19941107_ZIP: &[u8] =
    include_bytes!("../tests/fixtures/nse/cm07NOV1994bhav.csv.zip");
/// 2010-01-04's old-format file, trimmed to its header and three verbatim rows: RELIANCE (`LAST` 1077.3, `CLOSE`
/// 1075.5), a `BE` row (ABHISHEK) and an `N1` row, a series that is kept out. See [`NSE_CM_19941107_ZIP`].
pub const NSE_CM_20100104: &str = include_str!("../tests/fixtures/nse/cm04JAN2010.csv");
/// 2024-07-05's old-format file (the last one), trimmed to eight verbatim rows: the five kept ones (RELIANCE `EQ`,
/// 21STCENMGM `BE`, ANSALAPI `BZ`, ABSLBANETF an ETF in `EQ`, JISLDVREQS an `IN9` partly paid share in `EQ`) and
/// three of series kept out (AATMAJ `SM`, 1018GS2026 `GS`, 0MOFSL27 `N3`).
pub const NSE_CM_20240705: &str = include_str!("../tests/fixtures/nse/cm05JUL2024.csv");
/// The same eight rows of the same day, in the unified shape NSE also published for 2024-07-05.
pub const NSE_UDIFF_20240705: &str = include_str!("../tests/fixtures/nse/udiff_20240705.csv");
/// 2024-07-08, the first day of the unified shape only: RELIANCE, a `BE`, a `BZ` and an `SM` row.
pub const NSE_UDIFF_20240708: &str = include_str!("../tests/fixtures/nse/udiff_20240708.csv");
/// The day before RELIANCE's 1:1 bonus went ex (2024-10-28): RELIANCE and 44 other `EQ` rows both days list.
pub const NSE_UDIFF_20241025: &str = include_str!("../tests/fixtures/nse/udiff_20241025.csv");
/// The ex-bonus day: the same 45 symbols; RELIANCE opens at 1337.00 and states 2655.70 as its previous close, the
/// UNADJUSTED close of 2024-10-25.
pub const NSE_UDIFF_20241028: &str = include_str!("../tests/fixtures/nse/udiff_20241028.csv");
/// The last day ZOMATO was listed (2025-04-08): the header and ZOMATO's `EQ` row alone, the one row the rename test reads.
pub const NSE_UDIFF_20250408: &str = include_str!("../tests/fixtures/nse/udiff_20250408.csv");
/// The first day of the same security as ETERNAL (2025-04-09, ISIN INE758T01015, as ZOMATO's): the header and
/// ETERNAL's `EQ` row alone.
pub const NSE_UDIFF_20250409: &str = include_str!("../tests/fixtures/nse/udiff_20250409.csv");
/// 2026-11-23: RELIANCE, a `BE`, a `BZ`, an ETF and the `IN9` share in `EQ` (the five kept rows), and an `SM`, a `GS`
/// and an `N0` row (three series kept out).
pub const NSE_UDIFF_20261123: &str = include_str!("../tests/fixtures/nse/udiff_20261123.csv");
