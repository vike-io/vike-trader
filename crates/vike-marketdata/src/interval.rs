//! Bar intervals: the words a feed's bars are keyed by (`"1m"`, `"4h"`, `"1d"`, `"60t"`,
//! `"funding"`), the one typed value they name ([`BarInterval`]) and the parsers that give them a width.
//!
//! [`BarInterval`] is the interval: parsed once, EXACTLY, by [`BarInterval::from_word`], and text again
//! only through [`BarInterval::word`] (its serde and `Display` are that word, byte for byte the
//! `String` it stands for). The text items below are answered by it: [`interval_ms`] (an interval
//! string -> epoch-milliseconds), [`measures_bar_step`] (does a string have a measurable width),
//! [`bar_step_ms`] (the width a bar can have: positive and in range), [`canonical_bar_step_ms`] (that
//! width, only under the one spelling a series is written under), [`bar_open`] (the window of a width
//! that holds an instant), [`bar_open_in`] and [`bar_next_open`] (that window cut by a market's trading day,
//! [`MarketDay`]), [`bar_close`] (when a bar of a width ends), [`KLINE_MENU`] (the common kline
//! intervals, in menu order) and [`count_of`] (the trade count of a `<n>t` word). Pure `std` and no
//! calendar: a width is a count times one of `s`/`m`/`h`/`d`, so the calendar units (`w`, `M`) have no
//! width here. A trade-count word (`"60t"`, a bar of every 60 trades) has no width either:
//! [`interval_ms`] answers `None` for it and [`count_of`] gives its count
//! ([`crate::TradeCountFold`] folds trades into those bars).
//
// Engineering notes (not rendered): they lived in `vike-model`'s `time` module, whose civil-calendar
// math they never used, and moved here so a crate that only names a bar interval does not link the
// domain vocabulary. The `[walkforward]` duration grammar (`vike_model::time::parse_span`) is a
// SEPARATE grammar and deliberately stays there; its own doc argues why the two must not merge.
//
// The text doors (`interval_ms`, `bar_step_ms`, `measures_bar_step`) stay LENIENT on the count (a
// leading zero, a zero, any `i64`) because a series already stored under such a spelling must stay
// readable; their unit table is `TimeUnit`'s. The writer's check (`canonical_bar_step_ms`) and the
// trade-count reading (`count_of`) are `BarInterval::from_word` itself. The callers move onto the type
// one PR at a time: one concept, one type, text only at the boundary.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// The unit of a [`BarInterval::Time`] word: one letter, case-sensitive (`m` is a minute, `M` a month).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TimeUnit {
    /// `s`.
    Second,
    /// `m`.
    Minute,
    /// `h`.
    Hour,
    /// `d`.
    Day,
    /// `w`: a calendar step, with no width.
    Week,
    /// `M`: a calendar month, with no width (it is a multiple of nothing).
    Month,
}

impl TimeUnit {
    fn from_letter(letter: u8) -> Option<TimeUnit> {
        Some(match letter {
            b's' => TimeUnit::Second,
            b'm' => TimeUnit::Minute,
            b'h' => TimeUnit::Hour,
            b'd' => TimeUnit::Day,
            b'w' => TimeUnit::Week,
            b'M' => TimeUnit::Month,
            _ => return None,
        })
    }

    fn letter(self) -> char {
        match self {
            TimeUnit::Second => 's',
            TimeUnit::Minute => 'm',
            TimeUnit::Hour => 'h',
            TimeUnit::Day => 'd',
            TimeUnit::Week => 'w',
            TimeUnit::Month => 'M',
        }
    }

    /// One unit's width in milliseconds; `None` for the calendar units.
    fn ms(self) -> Option<i64> {
        match self {
            TimeUnit::Second => Some(1_000),
            TimeUnit::Minute => Some(60_000),
            TimeUnit::Hour => Some(3_600_000),
            TimeUnit::Day => Some(86_400_000),
            TimeUnit::Week | TimeUnit::Month => None,
        }
    }
}

// Engineering notes (not rendered): `Copy` and 8 bytes. No `Ord`: a list shown to a person sorts by
// `(step_ms, word)`. No `Deref<Target = str>` and no `FromStr`: text comes in through `from_word` and
// goes out through `word`, so a call site says which side of the boundary it is on.
/// One bar series' interval: the word it is stored, subscribed and keyed by, parsed once.
///
/// Its text is its [`word`](BarInterval::word) (also its `Display` and its serde), byte for byte the
/// `String` it stands for, so nothing stored, sent or set changes spelling. Built from text only by
/// [`BarInterval::from_word`], which keeps a count of at least 1.
///
/// ```
/// use vike_marketdata::interval::{BarInterval, TimeUnit};
///
/// let one_minute = BarInterval::from_word("1m").unwrap();
/// assert_eq!(one_minute, BarInterval::Time { count: 1, unit: TimeUnit::Minute });
/// assert_eq!(one_minute.word().as_str(), "1m");
/// assert_eq!(one_minute.step_ms(), Some(60_000));
/// // One width, two series: `60s` and `1m` are two `interval=` folders, so two values.
/// assert_ne!(BarInterval::from_word("60s"), Some(one_minute));
/// assert_eq!(BarInterval::from_word("60t"), Some(BarInterval::Trades(60)));
/// assert_eq!(BarInterval::from_word("01m"), None);
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(with = "String"))]
pub enum BarInterval {
    /// `<count><unit>` (`1m`, `4h`, `1w`, `1M`). The count AND the unit are kept: `60s` and `1m` are
    /// one width but two series.
    Time {
        /// At least 1.
        count: u32,
        /// The unit letter.
        unit: TimeUnit,
    },
    /// `<count>t`: a bar of every `count` trades (`60t`, at least 1). No width.
    Trades(u32),
    /// `funding`: the reserved label funding-rate points WERE stored under (`kind=bar`,
    /// `interval=funding`) until decision 0328 moved the rate to `kind=perp_metrics`. A READ label now:
    /// the old bars are read (and converted) under it, and a funding backfill request carries the word;
    /// no writer stores a bar under it. No width: it is not a candle.
    Funding,
}

impl BarInterval {
    /// The interval a word names, EXACTLY: `funding`, or a count (ASCII digits, no sign, no leading
    /// zero, 1 to `u32::MAX`) followed by one letter: `t` (trades) or a [`TimeUnit`] letter
    /// (`s` `m` `h` `d` `w` `M`, case-sensitive). Anything else is `None`: `01m`, `0m`, `1H`, `+5m`,
    /// `1mo`, `60`, `""`.
    #[must_use]
    pub fn from_word(word: &str) -> Option<BarInterval> {
        if word == "funding" {
            return Some(BarInterval::Funding);
        }
        let (&letter, digits) = word.as_bytes().split_last()?;
        if digits.first() == Some(&b'0') || !is_count(digits) {
            return None;
        }
        // `digits` is all ASCII, so its length is a char boundary.
        let count = word[..digits.len()].parse().ok()?;
        if letter == b't' {
            return Some(BarInterval::Trades(count));
        }
        Some(BarInterval::Time { count, unit: TimeUnit::from_letter(letter)? })
    }

    /// The word, on the stack: what [`BarInterval::from_word`] reads back to this value.
    #[must_use]
    pub fn word(self) -> BarIntervalWord {
        use std::io::Write as _;
        let mut buf = [0; BarIntervalWord::CAPACITY];
        let mut rest = &mut buf[..];
        // A `u32`'s ten digits and one letter, or `funding`: it always fits.
        let fits = write!(rest, "{self}").is_ok();
        debug_assert!(fits, "{self:?} outgrew its word buffer");
        let len = BarIntervalWord::CAPACITY - rest.len();
        BarIntervalWord { buf, len: len as u8 }
    }

    /// The interval's stable NUMBER on our own wires between our processes (`vike_hub_protocol::wire_code`): the
    /// count above one byte naming the kind, `s` 0, `m` 1, `h` 2, `d` 3, `w` 4, `M` 5, a trade count 6 and
    /// `funding` 7 (its count 0). Fixed for good: a kind's byte is never handed to another.
    #[must_use]
    pub const fn code(self) -> u64 {
        let (count, kind) = match self {
            BarInterval::Time { count, unit } => (
                count,
                match unit {
                    TimeUnit::Second => 0,
                    TimeUnit::Minute => 1,
                    TimeUnit::Hour => 2,
                    TimeUnit::Day => 3,
                    TimeUnit::Week => 4,
                    TimeUnit::Month => 5,
                },
            ),
            BarInterval::Trades(count) => (count, 6),
            BarInterval::Funding => (0, 7),
        };
        ((count as u64) << 8) | kind
    }

    /// The interval whose [`BarInterval::code`] is `code`, EXACTLY: `None` for an unknown kind byte, a count of 0
    /// (or past `u32::MAX`) on a counted kind, or a count on `funding`. A reader refuses it, never guesses.
    #[must_use]
    pub fn from_code(code: u64) -> Option<BarInterval> {
        let count = u32::try_from(code >> 8).ok()?;
        let unit = match code & 0xff {
            7 if count == 0 => return Some(BarInterval::Funding),
            _ if count == 0 => return None,
            6 => return Some(BarInterval::Trades(count)),
            0 => TimeUnit::Second,
            1 => TimeUnit::Minute,
            2 => TimeUnit::Hour,
            3 => TimeUnit::Day,
            4 => TimeUnit::Week,
            5 => TimeUnit::Month,
            _ => return None,
        };
        Some(BarInterval::Time { count, unit })
    }

    /// The width of one bar in milliseconds: `Some` only for `s`, `m`, `h` and `d`. A week, a month, a
    /// trade count and `funding` have none (never widen this to them:
    /// `docs/decisions/0059-bars-and-ticks-for-every-venue-are-two-asks-not-one.md`).
    #[must_use]
    pub fn step_ms(self) -> Option<i64> {
        match self {
            // A `u32` count of days is far inside an `i64` of milliseconds.
            BarInterval::Time { count, unit } => {
                unit.ms().map(|ms| i64::from(count) * ms).filter(|ms| *ms > 0)
            }
            BarInterval::Trades(_) | BarInterval::Funding => None,
        }
    }
}

impl std::hash::Hash for BarInterval {
    /// One `u64`, the count above the arm's code: a derived hash writes a discriminant as an `isize` per
    /// level, several steps of a word-at-a-time hasher (`crate::WordHash`) where one does. Equal
    /// values write equal words and unequal ones unequal words.
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let (count, code) = match *self {
            BarInterval::Time { count, unit } => (count, unit as u64),
            BarInterval::Trades(count) => (count, 6),
            BarInterval::Funding => (0, 7),
        };
        state.write_u64((u64::from(count) << 8) | code);
    }
}

impl fmt::Display for BarInterval {
    /// The word.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BarInterval::Time { count, unit } => write!(f, "{count}{}", unit.letter()),
            BarInterval::Trades(count) => write!(f, "{count}t"),
            BarInterval::Funding => f.write_str("funding"),
        }
    }
}

impl Serialize for BarInterval {
    /// The word, as a `String` serializes.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.word().as_str())
    }
}

impl<'de> Deserialize<'de> for BarInterval {
    /// What a `String` reads (a string, or UTF-8 bytes), through [`BarInterval::from_word`]: a word it
    /// refuses is a decode error.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Word;
        impl de::Visitor<'_> for Word {
            type Value = BarInterval;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bar interval word such as `1m`, `60t` or `funding`")
            }
            fn visit_str<E: de::Error>(self, word: &str) -> Result<BarInterval, E> {
                BarInterval::from_word(word)
                    .ok_or_else(|| E::invalid_value(de::Unexpected::Str(word), &self))
            }
            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<BarInterval, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        deserializer.deserialize_str(Word)
    }
}

/// [`BarInterval::word`]'s text, held on the stack.
#[derive(Clone, Copy)]
pub struct BarIntervalWord {
    buf: [u8; BarIntervalWord::CAPACITY],
    len: u8,
}

impl BarIntervalWord {
    /// A `u32`'s ten digits and one letter.
    const CAPACITY: usize = 11;

    /// The word.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only ASCII is ever written, so this never takes the default.
        std::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl fmt::Debug for BarIntervalWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

// Engineering notes (not rendered): the ONE list behind the desktop title bar's interval menu
// (`crates/vike-desktop/src/chart_window.rs`'s `title_bar`). Every member is an exact
// `BarInterval::Time` word, which is how `vike_orderflow::tickvol::BarKind::parse` reads it (`"1s"`
// is one second's bars, never a would-be tick count).
//
// ⚠ `4h` and `1d` joined on 2026-09-15 — the owner's own worked example ("i open same ethusdt
// daily") named an interval the menu could not produce at all. They need nothing from the
// venues: [`interval_ms`] parses both, and the collectors already write them.
//
// ⚠ `1s` STAYS, and it is the one row that cannot paint everywhere: **bybit's kline minimum is
// 1m**, so no `1s` rows exist in the store for it (or for okx). Whether to keep offering a row
// two of the three collector venues can never answer is a product call, deliberately not taken
// here.
/// The kline intervals a chart typically offers, in menu order: `1s`, `1m`, `5m`, `15m`, `1h`, `4h`
/// and `1d`. Every entry parses with [`interval_ms`].
///
/// `"1s"` is the one entry not every venue serves: some venues' kline minimum is one minute.
pub const KLINE_MENU: [&str; 7] = ["1s", "1m", "5m", "15m", "1h", "4h", "1d"];

// Engineering notes (not rendered): the single home for the interval vocabulary that was re-parsed
// — divergently — in three places (`vike-backtest`'s timeframe parser rejected seconds,
// `vike-data`'s took `s`/`m`/`h`/`d`, `vike-ibkr`'s live feed took a fixed five-word whitelist and
// silently streamed one-minute bars for any other interval), so a `"30s"` series that loaded fine
// from the hist store could not be named as a backtest timeframe. Every previously-accepted string
// maps to the exact same value here, so delegating is a safe monotonic widening; a caller narrows
// the answer to what it can serve (`vike-ibkr` refuses an interval its 5-second realtime stream
// cannot build) and refuses the rest, never defaults it.
/// Parse an interval string (`"30s"`, `"1m"`, `"5m"`, `"4h"`, `"1d"`) into its width in
/// epoch-**milliseconds**: an integer count followed by exactly one unit character, `s`, `m`, `h`
/// or `d` (seconds, minutes, hours, days). Returns `None` for anything malformed (fewer than 2
/// characters, an empty or non-digit count, an unknown unit) and for the calendar units `w` and `M`,
/// which have no width.
///
/// ```
/// use vike_marketdata::interval::interval_ms;
///
/// assert_eq!(interval_ms("5m"), Some(300_000));
/// assert_eq!(interval_ms("1d"), Some(86_400_000));
/// assert_eq!(interval_ms("1w"), None);
/// ```
pub fn interval_ms(interval: &str) -> Option<i64> {
    let (n, mult) = count_and_unit_ms(interval)?;
    Some(n * mult)
}

/// The lenient grammar of the text doors: a count (ASCII digits; a leading zero, a zero and any `i64`
/// allowed) then one [`TimeUnit`] letter that has a width. The count and that width in milliseconds.
fn count_and_unit_ms(interval: &str) -> Option<(i64, i64)> {
    let (&letter, digits) = interval.as_bytes().split_last()?;
    let unit_ms = TimeUnit::from_letter(letter)?.ms()?;
    if !is_count(digits) {
        return None;
    }
    // `digits` is all ASCII, so its length is a char boundary.
    Some((interval[..digits.len()].parse().ok()?, unit_ms))
}

/// Whether `number` is a count: one or more ASCII digits (no sign, no point).
fn is_count(number: &[u8]) -> bool {
    !number.is_empty() && number.iter().all(u8::is_ascii_digit)
}

// Engineering notes (not rendered): the ONE reading of the trade-count word is
// `BarInterval::from_word`'s `Trades` arm. A count word is never a width: `interval_ms("60t")` stays
// `None`, so no caller that divides by a width can take it.
/// The trade count of a trade-count word: `"60t"` (a bar of every 60 trades) is `Some(60)`. The word
/// is [`BarInterval::Trades`]' (digits with no leading zero, then `t`, a count of at least 1 that fits
/// a `u32`); anything else is `None` (`"0t"`, `"060t"`, `"+60t"`, `"-1t"`, `"60"`, `"5m"`).
///
/// ```
/// use vike_marketdata::interval::{count_of, interval_ms};
///
/// assert_eq!(count_of("60t"), Some(60));
/// assert_eq!(count_of("0t"), None);
/// assert_eq!(count_of("5m"), None);
/// assert_eq!(interval_ms("60t"), None);
/// ```
#[must_use]
pub fn count_of(word: &str) -> Option<u32> {
    match BarInterval::from_word(word)? {
        BarInterval::Trades(count) => Some(count),
        BarInterval::Time { .. } | BarInterval::Funding => None,
    }
}

// Engineering notes (not rendered): [`interval_ms`] answers `Some(0)` for `0m`, and its product wraps
// in a release build (no `overflow-checks`), to a negative width at `106751991168d`. Every caller that
// divides by a width, or writes a series, asks here instead of guarding that answer by hand.
/// The width of one bar of `interval` in milliseconds: [`interval_ms`]'s grammar, `None` for a zero
/// count and for a count whose width does not fit an `i64`.
///
/// ```
/// use vike_marketdata::interval::bar_step_ms;
///
/// assert_eq!(bar_step_ms("5m"), Some(300_000));
/// assert_eq!(bar_step_ms("0m"), None);
/// assert_eq!(bar_step_ms("106751991168d"), None);
/// assert_eq!(bar_step_ms("1w"), None);
/// ```
#[must_use]
pub fn bar_step_ms(interval: &str) -> Option<i64> {
    let (n, mult) = count_and_unit_ms(interval)?;
    n.checked_mul(mult).filter(|ms| *ms > 0)
}

/// The open of the bar of width `step_ms` that holds `timestamp`: the epoch-aligned window
/// [`crate::resample`] files a bar under, a floor that holds before the epoch too. `step_ms` is a
/// positive width ([`bar_step_ms`]'s answer).
///
/// ```
/// use vike_marketdata::interval::bar_open;
///
/// assert_eq!(bar_open(125_000, 60_000), 120_000);
/// assert_eq!(bar_open(120_000, 60_000), 120_000);
/// assert_eq!(bar_open(-1, 60_000), -60_000);
/// ```
#[must_use]
pub fn bar_open(timestamp: i64, step_ms: i64) -> i64 {
    timestamp - timestamp.rem_euclid(step_ms)
}

const HOUR_MS: i64 = 3_600_000;
// From the hour, so the day keeps its one spelling in this crate (`TimeUnit::Day`'s arm).
const DAY_MS: i64 = 24 * HOUR_MS;

// Engineering notes (not rendered): a trait and not the calendar itself because this crate names no
// `vike-*` crate (its CLAUDE.md), and the market's rows and New York's daylight rule live in `vike-venues`
// (`crates/vike-venues/src/session.rs`'s `SessionCalendar`, the one implementation a market has). Decision
// 0329 is the rule: every bar WE cut is cut by its market's day; a venue's own bar keeps its stamp (0194).
/// A market's TRADING DAY, what a cut anchored on the market reads ([`bar_open_in`]): the date the day holding an
/// instant is named by, when a dated day starts and when the market next trades. `vike_venues::SessionCalendar`
/// implements it (the FX day from 17:00 New York, a US share's from 00:00 New York); [`MarketDayUtc`] is a day
/// from 00:00 UTC that always trades, the epoch grid's.
pub trait MarketDay: fmt::Debug + Sync {
    /// The date of the trading day holding `timestamp` (epoch ms), in days since 1970-01-01: the FX day that
    /// starts on a Sunday at 17:00 New York is Monday's.
    fn trading_date(&self, timestamp: i64) -> i64;

    /// When the trading day dated `date` (days since 1970-01-01) starts, epoch ms.
    fn date_start(&self, date: i64) -> i64;

    /// The earliest instant `>= timestamp` at which the market trades: `Some(timestamp)` while it trades, `None`
    /// when it never does.
    fn next_open(&self, timestamp: i64) -> Option<i64>;

    /// Whether every trading day starts at 00:00 UTC, so a cut anchored on the market IS the epoch grid
    /// ([`bar_open`], [`crate::resample`]) and takes it, bit for bit.
    fn starts_at_utc_midnight(&self) -> bool;

    /// When the trading day holding `timestamp` starts.
    fn day_start(&self, timestamp: i64) -> i64 {
        self.date_start(self.trading_date(timestamp))
    }
}

/// Days from 00:00 UTC, every one traded: the market of a series no calendar states (a coin, an unknown class).
///
/// ```
/// use vike_marketdata::interval::{MarketDay, MarketDayUtc, bar_open, bar_open_in};
///
/// assert_eq!(MarketDayUtc.day_start(90_000_000), 86_400_000);
/// assert_eq!(bar_open_in(90_000_000, 14_400_000, &MarketDayUtc), bar_open(90_000_000, 14_400_000));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarketDayUtc;

impl MarketDay for MarketDayUtc {
    fn trading_date(&self, timestamp: i64) -> i64 {
        timestamp.div_euclid(DAY_MS)
    }

    fn date_start(&self, date: i64) -> i64 {
        date.saturating_mul(DAY_MS)
    }

    fn next_open(&self, timestamp: i64) -> Option<i64> {
        Some(timestamp)
    }

    fn starts_at_utc_midnight(&self) -> bool {
        true
    }
}

/// The open of the bar of width `step_ms` that holds `timestamp`, CUT BY `market`'s TRADING DAY:
///
/// - a market whose days start at 00:00 UTC, and a step of an hour or less: [`bar_open`], the epoch grid (a market's
///   day starts on a whole hour, so the hour grid is every market's);
/// - a step of whole days: whole trading days counted on the market's dates from 1970-01-01, from the day's start
///   (`1d` is the trading day holding `timestamp`);
/// - any other step (`2h` to `12h`): a grid from the start of the trading day holding `timestamp`, so no bar crosses
///   a day's start (the FX `4h` in winter opens at 22, 02, 06, 10, 14 and 18 UTC, as OANDA's `H4` does).
///
/// `step_ms` is a positive width ([`bar_step_ms`]'s answer).
#[must_use]
pub fn bar_open_in(timestamp: i64, step_ms: i64, market: &dyn MarketDay) -> i64 {
    if market.starts_at_utc_midnight() || step_ms <= HOUR_MS {
        return bar_open(timestamp, step_ms);
    }
    let date = market.trading_date(timestamp);
    if step_ms % DAY_MS == 0 {
        return market.date_start(date - date.rem_euclid(step_ms / DAY_MS));
    }
    let start = market.date_start(date);
    start + (timestamp - start).div_euclid(step_ms) * step_ms
}

/// The open of the bar after the one of width `step_ms` opened at `open` on [`bar_open_in`]'s grid: `open + step_ms`
/// on the epoch grid; the next trading day's start (or `step_ms` of days on) for a step of whole days, which holds
/// the day's own length across a change of the clocks; for a grid within the day, the next point of it, which is the
/// next day's start after a day's short last bar. `open` is a bar's open on that grid.
#[must_use]
pub fn bar_next_open(open: i64, step_ms: i64, market: &dyn MarketDay) -> i64 {
    if market.starts_at_utc_midnight() || step_ms <= HOUR_MS {
        return open.saturating_add(step_ms);
    }
    if step_ms % DAY_MS == 0 {
        return market.date_start(market.trading_date(open) + step_ms / DAY_MS);
    }
    bar_open_in(open.saturating_add(step_ms), step_ms, market)
}

/// The CLOSE of the bar opened at `open_ms` and `step_ms` wide: `open_ms + step_ms`, saturating. The one law of
/// when a bar ends: `Bar::closed_at` judges by it, and a bar step decides there, in the simulator and in the live
/// core alike (what `OrderBroker::now` answers through `on_bar`). A `step_ms` of `0` (a length nobody stated)
/// answers the open.
///
/// ```
/// use vike_marketdata::interval::bar_close;
///
/// assert_eq!(bar_close(120_000, 60_000), 180_000);
/// assert_eq!(bar_close(120_000, 0), 120_000);
/// assert_eq!(bar_close(i64::MAX, 60_000), i64::MAX);
/// ```
#[must_use]
pub fn bar_close(open_ms: i64, step_ms: i64) -> i64 {
    open_ms.saturating_add(step_ms)
}

// Engineering notes (not rendered): the check a WRITER makes. The string becomes the series'
// `interval=` partition and its commit keys, so `01m` beside `1m` is a second series of identical
// bars that a reader of `1m` never sees. Readers keep [`bar_step_ms`]: a series already stored under
// another spelling must stay readable.
//
// ⚠ `60s` and `1440m` pass, deliberately: they are one spelling of a count each, and
// `crates/vike-datahub-client/src/archive_tests.rs` pins `86400s` and `1440m` as accepted imports.
/// The width of `interval` read as an exact [`BarInterval`] word ([`BarInterval::from_word`], then
/// [`BarInterval::step_ms`]): [`bar_step_ms`], and `None` as well for a count with a leading zero or
/// past a `u32`.
///
/// ```
/// use vike_marketdata::interval::canonical_bar_step_ms;
///
/// assert_eq!(canonical_bar_step_ms("1m"), Some(60_000));
/// assert_eq!(canonical_bar_step_ms("01m"), None);
/// assert_eq!(canonical_bar_step_ms("0m"), None);
/// ```
#[must_use]
pub fn canonical_bar_step_ms(interval: &str) -> Option<i64> {
    BarInterval::from_word(interval)?.step_ms()
}

// Engineering notes (not rendered): this question is asked by four separate REFUSALS in this
// workspace and the answer is the whole of
// `docs/decisions/0059-bars-and-ticks-for-every-venue-are-two-asks-not-one.md`'s bug B.
//
// The argument, once, here, rather than re-derived at each caller:
//
// * A kline collector drops the venue's still-forming last candle by comparing `bar.ts + step`
//   against "now", and the step comes from [`interval_ms`], which reads a count plus ONE of
//   `s`/`m`/`h`/`d`. `1w`, `1M` and `1mo` have no width there.
// * The guard therefore DECLINES on those spellings rather than acting — deliberately, since a
//   defensive filter must never panic or drop data on a string it does not understand
//   (`crates/vike-backfill/src/klines.rs`'s `unparseable_interval_leaves_bars_untouched` pins
//   exactly that).
// * So the DECISION belongs to whoever is about to write, and what it costs if nobody makes it is
//   permanent: the venue's open candle is stored as a closed bar AND the window spends its commit
//   key, so `vike_store::HistoryStoreDataFusion`'s `commit_rows` answers a corrective re-fetch with `Ok(0)`
//   — a silent success over the wrong row, with no verb in this workspace that retires a single
//   key.
//
// ⚠ **Widening [`interval_ms`] is NOT the fix and is argued against in-tree**: that parser is also
// a resample step and a page-span estimate (and was a cadence validator for the collector
// supervisor docs/decisions/0094 deleted), and a calendar month is not a multiple of anything. 0059 records both reasons. This predicate exists so the four
// callers name one question instead of four spellings of `interval_ms(..).is_none()`, and so a
// gate can SEE which writers consult it — `crates/vike-ops/tests/venues/kline_ingest_gate.rs` derives the
// bar producers from `crates/vike-data/src/store/store_kind.rs` and demands every one of them either
// name this function or carry a written row saying why it need not.
//
// ⚠ It answers about the STEP VOCABULARY, never about a venue: a step that measures here can still
// be one a venue does not serve (the deleted one-shot `hyperliquid_backfill` program's own
// allow-list refused `4h` all the same), and `interval=funding` (the reserved label the old funding
// bars sit under, which nothing writes since decision 0328) does not measure and is not a candle at all.
/// Whether `interval` has a measurable width, i.e. whether [`interval_ms`] returns `Some` for it.
///
/// Useful as a guard before treating a bar series' interval string as a step: `"1m"`, `"30s"` and
/// `"4h"` measure; calendar spellings such as `"1w"`, `"1M"` and `"1mo"` do not.
#[must_use]
pub fn measures_bar_step(interval: &str) -> bool {
    interval_ms(interval).is_some()
}

#[path = "interval_tests.rs"]
#[cfg(test)]
mod interval_tests;
