//! **Which series of a symbol judges its stops and paper fills**: decision 0307 item 9 as amended 2026-12-09, the
//! owner's ruling that day ("main is always smaller tf; bigger tf is only as data", backtest AND live) and his
//! fallback. The pure rule; both engines ask it.
//!
//! - The live core asks it for a bar of a symbol with several intervals filed
//!   (`crates/vike-core/src/runtime/cold/dispatch.rs`'s `book_of_siblings`). The core keeps what each series judged to
//!   and says the book's lines (`BOOK MOVED`, `BOOK BACK`, `BOOK SILENT`); this module writes and says nothing.
//! - The backtest asks it for a step whose detail tape has no bar (`crates/vike-simulator/src/engine/construct.rs`'s
//!   `StrategyEngine::new_shared`, through [`run_bar_judges`]). The detail tape is `data.detail_interval`, or the
//!   shortest input of the run's own symbol (`crates/vike-backtest/src/run/data_plan/inputs.rs`'s
//!   `judge_on_own_input`).
//!
//! # The rule
//!
//! The book is the highest-ranked AWAKE series of the symbol. [`book_rank`] ranks a time series by its length, before
//! every trade-count series by its count. [`awake_at`]: a series is awake when its bar is in the moment, or its last
//! bar closed at most `vike_model::run_request::gap::MAX_MISSING_BARS_HELD` (4) of its own lengths before.
//!
//! - While a shorter series of the symbol is awake, a longer bar is data only.
//! - Once every shorter one is asleep, the longer bar takes their place. It does so only when it opens at or after
//!   each one's last close, so it judges no price one of them judged.
//! - A bar of a series a longer one took the place of judges only when it opens at or after the close that one judged
//!   to. The shorter takes back over when it returns.
//! - A trade-count bar takes no time series' place: beside a time series of its symbol it is data only, the time
//!   series asleep or not.

use vike_marketdata::interval::{BarInterval, bar_close};
use vike_model::run_request::gap::MAX_MISSING_BARS_HELD;

/// The rank of a series of `interval`, `bar_ms` long, as its symbol's book: a TIME series by its length before every
/// trade-count series by its count (the owner's ruling of 2026-12-09 on R20's gap 2). The lowest rank is the main.
/// `None` for a series that is neither (a funding series, a calendar interval): it is its own book and no other
/// series'.
pub fn book_rank(interval: BarInterval, bar_ms: i64) -> Option<(bool, i64)> {
    if bar_ms > 0 {
        return Some((false, bar_ms));
    }
    match interval {
        BarInterval::Trades(count) => Some((true, i64::from(count))),
        _ => None,
    }
}

/// Whether a series of `bar_ms` bars, whose last bar opened at `last_open` (`None`: it has none), is AWAKE at `close`.
/// `Ok` when awake: its bar is in the moment (`here`), or its last bar closed at most `MAX_MISSING_BARS_HELD` (4) of
/// its own lengths before `close`. That is the owner's "gone" number, which the live moment's wait counts its misses
/// to too, where `vike-core` closes each strategy's own paper share at the fifth (decision 0307 item 8, as the owner
/// answered on 2026-12-28) unless another series of the symbol is awake by this test. `Err` with its last close when
/// asleep, `Err(None)` when it has no bar. A trade-count
/// series with a bar has no length to miss and never sleeps.
pub fn awake_at(
    last_open: Option<i64>,
    bar_ms: i64,
    close: i64,
    here: bool,
) -> Result<(), Option<i64>> {
    let Some(last) = last_open else { return Err(None) };
    let last = bar_close(last, bar_ms);
    let held = i64::from(MAX_MISSING_BARS_HELD);
    if here || bar_ms <= 0 || close.saturating_sub(last) / bar_ms <= held {
        Ok(())
    } else {
        Err(Some(last))
    }
}

/// Another series of the symbol, as [`book_of`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookSeries {
    /// Its place among the symbol's series (the core's filing index). Of two of one rank, the lower place ranks higher.
    pub place: usize,
    /// Its rank ([`book_rank`]).
    pub rank: (bool, i64),
    /// Its bar length, ms (`0` for a trade-count series).
    pub bar_ms: i64,
    /// The open of its last bar, `None` before its first.
    pub last_open: Option<i64>,
    /// Its bar is in the moment of the bar asked about.
    pub here: bool,
    /// The close it judged to in a shorter series' place, `0` when it judged in none's.
    pub took: i64,
}

/// What [`book_of`] answers for one bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Book {
    /// The bar judges.
    Judges {
        /// The longer series that judged furthest in this one's place: the main takes the book back, and the caller
        /// clears what every longer series judged to and says `BOOK BACK`.
        back: Option<usize>,
        /// The bar judges in the place of a shorter series that is asleep: `(from, last)`, the series whose bars it
        /// takes and that series' last close (`None` before its first bar). The caller keeps the bar's close as what
        /// this series judged to, and says `BOOK MOVED` the first time.
        took: Option<(usize, Option<i64>)>,
    },
    /// The bar is data only: the series at that place holds the book.
    Data(usize),
    /// A trade-count bar beside time series of its symbol that are all asleep: data only, and no bar judges the symbol
    /// (the caller says `BOOK SILENT` once a silence). The place is the series whose bars the book would take.
    Silent(usize),
}

/// **Which bar a symbol with several series hands its book**: the bar of the series at `place` of rank `rank`
/// ([`book_rank`]), opened at `open` and closing at `close`, beside the symbol's `others` (every OTHER series of the
/// symbol with a rank). The module doc states the rule.
///
/// `#[inline]`: generic over its callers' iterators, a plain generic compiles into the calling crate's codegen unit of
/// this module, so whether a detail run's step had it in line hung on how that crate's units regrouped: a merge of main
/// into the share-reads stack left it out of `vike_core`'s `run_book_here` (callgrind of `core-detail 100000 --idle`:
/// +307 instructions a bar, the out-of-line walk over `others` dearer than its inlined twin).
///
/// How often: once per member of each step of a detail run (`vike_core`'s `book_of_held`) while its plans are plain, and
/// once per member of a moment whose symbol has several intervals filed (`book_of_siblings`).
#[inline]
pub fn book_of(
    place: usize,
    rank: (bool, i64),
    open: i64,
    close: i64,
    others: impl IntoIterator<Item = BookSeries>,
) -> Book {
    // above this series: the highest-ranked one, the highest-ranked awake one, the asleep one that closed last, and
    // whether a time series is among them; below it: the one that judged furthest past this bar's open in its place,
    // and the one that judged furthest in its place at all
    let mut top: Option<((bool, i64), usize)> = None;
    let mut awake: Option<((bool, i64), usize)> = None;
    let mut quiet: Option<(i64, usize)> = None;
    let mut timed = false;
    let mut overlap: Option<(i64, usize)> = None;
    let mut back: Option<(i64, usize)> = None;
    for s in others {
        let (r, j) = (s.rank, s.place);
        if (r, j) > (rank, place) {
            if s.took > open && overlap.is_none_or(|(o, _)| s.took > o) {
                overlap = Some((s.took, j));
            }
            if s.took != 0 && back.is_none_or(|(b, _)| s.took > b) {
                back = Some((s.took, j));
            }
            continue;
        }
        top = top.filter(|&t| t < (r, j)).or(Some((r, j)));
        timed |= !r.0;
        match awake_at(s.last_open, s.bar_ms, close, s.here) {
            Ok(()) => awake = awake.filter(|&a| a < (r, j)).or(Some((r, j))),
            Err(Some(last)) => quiet = quiet.filter(|&(q, _)| q >= last).or(Some((last, j))),
            Err(None) => {}
        }
    }
    let Some((_, top)) = top else {
        // the symbol's main series: its bar judges unless it overlaps a span a longer one judged in its place
        if let Some((_, j)) = overlap {
            return Book::Data(j);
        }
        return Book::Judges { back: back.map(|(_, j)| j), took: None };
    };
    if let Some((_, j)) = awake {
        return Book::Data(j);
    }
    if rank.0 && timed {
        return Book::Silent(quiet.map_or(top, |(_, j)| j));
    }
    // this bar would judge again a span the silent one judged
    if let Some((_, j)) = quiet.filter(|&(last, _)| last > open) {
        return Book::Data(j);
    }
    if let Some((_, j)) = overlap {
        return Book::Data(j);
    }
    let took = match quiet {
        Some((last, j)) => (j, Some(last)),
        None => (top, None),
    };
    Book::Judges { back: back.map(|(_, j)| j), took: Some(took) }
}

/// **The backtest's question**: whether the run's bar of `bar_ms`, opened at `open`, judges its symbol's stops and
/// paper fills at a step its detail tape of `detail_ms` bars has no bar in, the tape's last bar having opened at
/// `last_open` (`None`: none yet). [`book_of`] over the two time series of the symbol, the tape the main. While the
/// tape is awake the run's bar is data only and its orders wait for the tape's next bar; once it stalled (more than
/// `MAX_MISSING_BARS_HELD` of its bars missed) the run's bar judges, if it opens at or after the tape's last close.
pub fn run_bar_judges(detail_ms: i64, last_open: Option<i64>, bar_ms: i64, open: i64) -> bool {
    let tape = BookSeries {
        place: 0,
        rank: (false, detail_ms),
        bar_ms: detail_ms,
        last_open,
        here: false,
        took: 0,
    };
    matches!(
        book_of(1, (false, bar_ms), open, bar_close(open, bar_ms), [tape]),
        Book::Judges { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    /// A time series of `bar_ms` at `place`, its last bar opened at `last_open`.
    fn timed(place: usize, bar_ms: i64, last_open: Option<i64>) -> BookSeries {
        BookSeries { place, rank: (false, bar_ms), bar_ms, last_open, here: false, took: 0 }
    }

    #[test]
    fn a_time_series_ranks_by_length_before_every_count_series() {
        assert_eq!(book_rank(BarInterval::Trades(100), 0), Some((true, 100)));
        assert_eq!(book_rank(BarInterval::Trades(100), MIN), Some((false, MIN)));
        assert!(book_rank(BarInterval::Trades(1), 0) > book_rank(BarInterval::Trades(1), 15 * MIN));
    }

    #[test]
    fn four_missed_bars_keep_a_series_awake_five_put_it_to_sleep() {
        // last 1m bar 10:00-10:01; at 10:05 four of its bars are missing, at 10:06 five
        let last = 600 * MIN;
        assert_eq!(awake_at(Some(last), MIN, last + 5 * MIN, false), Ok(()));
        assert_eq!(awake_at(Some(last), MIN, last + 6 * MIN, false), Err(Some(last + MIN)));
        assert_eq!(awake_at(Some(last), MIN, last + 6 * MIN, true), Ok(()));
        assert_eq!(awake_at(None, MIN, last, true), Err(None));
        assert_eq!(awake_at(Some(last), 0, last + 1_000 * MIN, false), Ok(()));
    }

    #[test]
    fn a_longer_bar_is_data_while_the_shorter_is_awake() {
        let t = 600 * MIN;
        // the 1m bar of 10:14 is here: the 15m bar of 10:00 is data, the 1m holds the book
        let one = BookSeries { here: true, ..timed(0, MIN, Some(t + 14 * MIN)) };
        assert_eq!(book_of(1, (false, 15 * MIN), t, t + 15 * MIN, [one]), Book::Data(0));
        // the 1m alone is the main and judges
        let fifteen = timed(1, 15 * MIN, Some(t));
        assert_eq!(
            book_of(0, (false, MIN), t + 14 * MIN, t + 15 * MIN, [fifteen]),
            Book::Judges { back: None, took: None }
        );
    }

    #[test]
    fn a_longer_bar_judges_once_the_shorter_stalled_from_its_last_close_on() {
        let t = 600 * MIN;
        // the 1m's last bar opened at 09:58 (closed 09:59): at the 15m close 10:15 it missed 16 bars
        let one = timed(0, MIN, Some(t - 2 * MIN));
        assert_eq!(
            book_of(1, (false, 15 * MIN), t, t + 15 * MIN, [one]),
            Book::Judges { back: None, took: Some((0, Some(t - MIN))) }
        );
        // a 15m bar that opens before the 1m's last close would judge again what the 1m judged
        let one = timed(0, MIN, Some(t + 2 * MIN));
        assert_eq!(book_of(1, (false, 15 * MIN), t, t + 15 * MIN, [one]), Book::Data(0));
    }

    #[test]
    fn the_main_takes_the_book_back_and_a_bar_inside_what_the_longer_judged_is_data() {
        let t = 600 * MIN;
        let fifteen = BookSeries { took: t + 15 * MIN, ..timed(1, 15 * MIN, Some(t)) };
        assert_eq!(
            book_of(0, (false, MIN), t + 15 * MIN, t + 16 * MIN, [fifteen]),
            Book::Judges { back: Some(1), took: None }
        );
        assert_eq!(book_of(0, (false, MIN), t + 10 * MIN, t + 11 * MIN, [fifteen]), Book::Data(1));
    }

    #[test]
    fn a_count_bar_beside_sleeping_time_series_is_silent() {
        let t = 600 * MIN;
        let one = timed(0, MIN, Some(t - 60 * MIN));
        assert_eq!(book_of(1, (true, 100), t, t + MIN, [one]), Book::Silent(0));
    }

    #[test]
    fn the_run_bar_waits_while_its_tape_is_awake_and_judges_once_it_stalled() {
        let h = 60 * MIN;
        let t = 10 * h;
        // a 1h run over a 15m tape whose last bar is 09:45: at the 11:00 close the tape missed exactly 4
        assert!(!run_bar_judges(15 * MIN, Some(t - 15 * MIN), h, t));
        // ...its last bar 09:30 (closed 09:45): 5 missed, and the hour opens after that close, so it judges
        assert!(run_bar_judges(15 * MIN, Some(t - 30 * MIN), h, t));
        // a 15m run over a 1m tape: a step with no 1m bar always means more than 4 missed
        assert!(run_bar_judges(MIN, Some(t - MIN), 15 * MIN, t));
        // no tape bar yet: the run's bar judges
        assert!(run_bar_judges(MIN, None, 15 * MIN, t));
        // a stalled tape's last bar straddles the run bar's open: the run's bar would judge what the tape judged
        assert!(!run_bar_judges(MIN, Some(t - MIN / 2), 15 * MIN, t));
    }
}
