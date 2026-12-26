//! Tests of the FXCM candle-archive source. NO NETWORK: the wire is a fake, and the files are REAL
//! excerpts of the archive (`tests/fixtures/fxcm_history/`, fetched once on 2026-10-20: the first 360
//! rows of five weekly `m1` files and the whole of an `H1` week and a `D1` year, gzip as served).
//!
//! The README's own example, `m1/EURUSD/2020/1`, answers 404 and is not a fixture here: it is the 404
//! case of `a_week_with_no_file_is_not_available_and_never_an_empty_answer`.

use std::collections::{HashMap, VecDeque};

use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write as _;
use vike_bridge_core::retry::RetryAttempt;
use vike_model::{SeriesOrigin, Venue};
use vike_utility::calendar::days_from_civil;

use super::*;

const FXCM: SeriesOrigin = SeriesOrigin::venue(Venue::Fxcm);

/// The archive base the fake wires below are keyed by: the release's `fxcm live history rest` row,
/// pinned by `the_archive_is_the_live_history_row`.
const ARCHIVE: &str = "https://candledata.fxcorporate.com";

/// The source on the release's addresses: what a fresh box's registry builds.
fn seeded() -> KlineSourceFxcm {
    KlineSourceFxcm::from_urls(&VenueUrls::seed(VENUE.word())).expect("the seed's history row")
}

/// The test base is the seed's row, and the source asks the LIVE history row (a demo box reads the
/// same keyless archive) and names the row when there is none — never a built-in host.
#[test]
fn the_archive_is_the_live_history_row() {
    assert_eq!(seeded(), KlineSourceFxcm { base: ARCHIVE.to_string() });
    let demo_only = VenueUrls::from_rows(
        VENUE.word(),
        [(VENUE.word(), UrlType::Demo, UrlChannel::History, UrlProtocol::Rest, "", "https://x")],
    );
    let why = KlineSourceFxcm::from_urls(&demo_only).expect_err("asks the LIVE row");
    assert!(why.to_string().contains("live history rest"), "{why}");
}

const M1_2012_04_TAIL: &[u8] =
    include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2012_04_tail.csv.gz");
const M1_2025_10: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2025_10.csv.gz");
const M1_2025_11: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2025_11.csv.gz");
const M1_2025_26_TRUNCATED: &[u8] =
    include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2025_26_truncated.csv.gz");
const M1_2025_53: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2025_53.csv.gz");
const M1_2026_40: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2026_40.csv.gz");
const M1_2026_41: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/m1_eurusd_2026_41.csv.gz");
const M1_USDJPY_2025_10: &[u8] =
    include_bytes!("../tests/fixtures/fxcm_history/m1_usdjpy_2025_10.csv.gz");
const H1_2026_40: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/h1_eurusd_2026_40.csv.gz");
const H1_2024_18: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/h1_eurusd_2024_18.csv.gz");
const D1_2020: &[u8] = include_bytes!("../tests/fixtures/fxcm_history/d1_eurusd_2020.csv.gz");
/// The header and first five rows of the real `D1/USDJPY/2019.csv.gz`, whose every price has a leading space.
const D1_2019_PADDED_HEAD: &[u8] =
    include_bytes!("../tests/fixtures/fxcm_history/d1_usdjpy_2019_padded_head.csv.gz");
/// The body of a zero-byte file: `H1/EURUSD/2024/51` and `/52` answer 200 with Content-Length 0.
const ZERO_BYTES: &[u8] = &[];

/// Epoch milliseconds of a UTC instant.
fn at(year: i64, month: u32, day: u32, hour: i64, minute: i64) -> i64 {
    (days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60) * 1000
}

/// The UTC day number of a date.
fn day(year: i64, month: u32, d: u32) -> i64 {
    days_from_civil(year, month, d)
}

/// A `now` after every window a test asks for, so the unfinished-week refusal stays out of the way of
/// the tests that are not about it.
const LATER: i64 = 1 << 50;

/// What an EXCERPT counts as a week with: the fixtures are the first 360 rows of real weeks, six hours
/// long, far under [`Grain::week_floor`], which the truncated-week tests use at full strength.
const EXCERPT: WeekFloor = WeekFloor { min_rows: 1, min_span_ms: 0, whole_week_reaches_ms: 0 };

/// A fetch at full strength (the interval's own floor), with `now` far off.
fn fetch_over(
    wire: &mut impl Wire,
    symbol: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<Vec<Bar>, RefusalFxcmHistory> {
    fetch_with(wire, ARCHIVE, symbol, interval, (start_ms, end_ms), LATER, None)
}

/// The holes a fetch's refusal lists ([`RefusalFxcmHistory::Holes`], or `HolesNotArchived` when every file asked
/// answered 404): how many, the listing, the walk's stop (empty when it reached the end) and the printed pieces.
fn holes(err: &RefusalFxcmHistory) -> (usize, &str, &str, &str) {
    match err {
        RefusalFxcmHistory::Holes { count, listed, not_asked, pieces, .. }
        | RefusalFxcmHistory::HolesNotArchived { count, listed, not_asked, pieces, .. } => {
            (*count, listed, not_asked, pieces)
        }
        other => panic!("not the archive's holes: {other:?}"),
    }
}

/// Why a WEEKLY file of `grain` is no week: the floor's own reason for the rows the walk keeps of it.
fn truncated(file: &[u8], grain: Grain) -> RefusalFxcmArchiveFile {
    grain.week_floor().truncation(&open_rows(parsed(file, grain), grain)).expect("not a week")
}

/// [`fetch_over`] for a test whose files are short excerpts of real weeks.
fn fetch_excerpts(
    wire: &mut impl Wire,
    symbol: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<Vec<Bar>, RefusalFxcmHistory> {
    fetch_with(wire, ARCHIVE, symbol, interval, (start_ms, end_ms), LATER, Some(EXCERPT))
}

/// A full-strength fetch at a given `now`.
fn fetch_at(
    now_ms: i64,
    wire: &mut impl Wire,
    symbol: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<Vec<Bar>, RefusalFxcmHistory> {
    fetch_with(wire, ARCHIVE, symbol, interval, (start_ms, end_ms), now_ms, None)
}

/// A whole synthetic week as a gzip file: a row every `step_ms` from `from_ms` to `to_ms`, with prices
/// that vary row to row and bid below ask. For the floor and hole tests, which need weeks of the right
/// SHAPE (span, row count) and not of the right prices; the real files are the fixtures.
fn synthetic_week(from_ms: i64, to_ms: i64, step_ms: i64) -> Vec<u8> {
    let mut text = format!("{HEADER}\r\n");
    let mut ts = from_ms;
    let mut n = 0u32;
    while ts <= to_ms {
        let bid = 1.1 + f64::from(n % 50) * 0.0001;
        let line = format!(
            "{},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5}\r\n",
            stamp(ts),
            bid,
            bid + 0.0002,
            bid - 0.0002,
            bid + 0.0001,
            bid + 0.0003,
            bid + 0.0005,
            bid + 0.0001,
            bid + 0.0004
        );
        text.push_str(&line);
        ts += step_ms;
        n += 1;
    }
    gz(&text)
}

/// `MM/DD/YYYY HH:MM:SS.000` of a UTC instant, the archive's spelling.
fn stamp(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(MS_PER_DAY));
    let s = ms.rem_euclid(MS_PER_DAY) / 1000;
    format!("{m:02}/{d:02}/{y:04} {:02}:{:02}:{:02}.000", s / 3600, s % 3600 / 60, s % 60)
}

/// The messages' stamp is the UTC minute, to the byte, a pre-1970 instant floored like every other.
#[test]
fn stamp_words_is_the_utc_minute() {
    assert_eq!(stamp_words(1_792_090_980_000), "2026-10-15 19:03");
    assert_eq!(stamp_words(1_792_090_980_000 + 59_999), "2026-10-15 19:03");
    assert_eq!(stamp_words(-1), "1969-12-31 23:59");
}

fn weekly_url(dir: &str, pair: &str, year: i64, number: u32) -> String {
    format!("{ARCHIVE}/{dir}/{pair}/{year}/{number}.csv.gz")
}

fn parsed(gz: &[u8], grain: Grain) -> Vec<Bar> {
    decode(gz, grain).unwrap_or_else(|e| panic!("a committed fixture must decode: {e}"))
}

fn gz(text: &str) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(text.as_bytes()).unwrap();
    enc.finish().unwrap()
}

/// A wire that serves `files` by URL (anything else is a 404) and remembers every request.
#[derive(Default)]
struct FakeWire {
    files: HashMap<String, Vec<u8>>,
    asked: Vec<String>,
}

impl FakeWire {
    fn with(files: &[(String, &[u8])]) -> Self {
        Self {
            files: files.iter().map(|(u, b)| (u.clone(), b.to_vec())).collect(),
            asked: Vec::new(),
        }
    }
}

impl Wire for FakeWire {
    fn pace(&mut self) {}
    fn get(&mut self, url: &str) -> RetryAttempt {
        self.asked.push(url.to_string());
        match self.files.get(url) {
            Some(body) => {
                RetryAttempt::Response { status: 200, body: body.clone(), retry_after: None }
            }
            None => RetryAttempt::Response { status: 404, body: Vec::new(), retry_after: None },
        }
    }
    fn sleep(&mut self, _: Duration) {}
}

/// A wire that answers a script, one answer per attempt, and records every wait.
struct ScriptWire {
    script: VecDeque<RetryAttempt>,
    attempts: usize,
    waits: Vec<Duration>,
}

impl ScriptWire {
    fn new(script: Vec<RetryAttempt>) -> Self {
        Self { script: script.into(), attempts: 0, waits: Vec::new() }
    }
}

impl Wire for ScriptWire {
    fn pace(&mut self) {}
    fn get(&mut self, _: &str) -> RetryAttempt {
        self.attempts += 1;
        self.script.pop_front().expect("the policy attempted more often than the script answers")
    }
    fn sleep(&mut self, wait: Duration) {
        self.waits.push(wait);
    }
}

fn status(status: u16) -> RetryAttempt {
    RetryAttempt::Response { status, body: Vec::new(), retry_after: None }
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// The `--from X --to Y` pieces printed in an error, each bound a date or epoch milliseconds, as the
/// instants `vike-trader data history fetch` reads them as.
fn pieces_in(text: &str) -> Vec<(i64, i64)> {
    let token =
        |s: &str| s.chars().take_while(|c| !c.is_whitespace() && *c != ';').collect::<String>();
    text.split("--from ")
        .skip(1)
        .filter_map(|rest| {
            let from = token(rest);
            let to = token(rest.split_once(" --to ")?.1);
            Some((
                vike_model::parse_date_label(&from).ok()?,
                vike_model::parse_date_label(&to).ok()?,
            ))
        })
        .collect()
}

// ── trap (b): a 404 is not "no candles" ───────────────────────────────────────────────────────

/// **A week with no file is an ERROR naming the week and the URLs tried — never `Ok` with the
/// week left out**, which an ingest would store as an empty answer and seal under a spent key. The
/// README's example URL is the 404 here.
#[test]
fn a_week_with_no_file_is_not_available_and_never_an_empty_answer() {
    // Monday 30 December 2019 is ISO week 1 of 2020: the README's own example, `2020/1`, is among the
    // guesses and answers 404 (the real file is `2019/53`; here the archive has neither).
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2019, 12, 31, 0, 0), at(2019, 12, 31, 1, 0))
        .expect_err("a week with no file must not be an Ok");
    let (count, listed, _, _) = holes(&err);
    assert!(count == 1 && listed.contains("Monday 2019-12-30"), "{err}");
    let readme = Attempt { url: weekly_url("m1", "EURUSD", 2020, 1), answer: Answer::NoFile };
    assert!(listed.contains(&readme.to_string()), "the README example, a 404: {err}");
    assert_eq!(
        wire.asked.len(),
        4,
        "the year-edge number and the ISO week with its two neighbours"
    );
}

/// A hole in the MIDDLE of a window fails the whole window; nothing partial comes back.
#[test]
fn a_hole_between_two_good_weeks_fails_the_window() {
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 10), M1_2025_10)]);
    let err =
        fetch_excerpts(&mut wire, "EURUSD", "1m", at(2025, 3, 2, 22, 0), at(2025, 3, 10, 3, 9))
            .unwrap_err();
    let (_, listed, _, pieces) = holes(&err);
    assert!(listed.contains("Monday 2025-03-10") && listed.contains("2025/11.csv.gz"), "{err}");
    // The window starts at the Sunday open, not at midnight, so its start is printed in milliseconds
    // (a date would round it down to the Sunday midnight, before the open, which is harmless here
    // but would be a different instant).
    let piece = format!("--from {} --to 2025-03-08", at(2025, 3, 2, 22, 0));
    assert!(pieces.contains(&piece), "the piece before it: {err}");
}

#[test]
fn a_d1_year_with_no_file_is_not_available() {
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2019, 1, 3, 0, 0), at(2019, 6, 1, 0, 0))
        .unwrap_err();
    let (_, listed, _, pieces) = holes(&err);
    assert!(listed.contains("year 2019") && listed.contains("D1/EURUSD/2019.csv.gz"), "{err}");
    assert!(pieces_in(pieces).is_empty(), "no piece of this window is in the archive: {err}");
}

#[path = "history_tests/file.rs"]
#[cfg(test)]
mod file;

#[path = "history_tests/windows.rs"]
#[cfg(test)]
mod windows;

#[path = "history_tests/weeks.rs"]
#[cfg(test)]
mod weeks;

#[path = "history_tests/refused.rs"]
#[cfg(test)]
mod refused;

#[path = "history_tests/retry.rs"]
#[cfg(test)]
mod retry;

#[path = "history_tests/live.rs"]
#[cfg(test)]
mod live;
