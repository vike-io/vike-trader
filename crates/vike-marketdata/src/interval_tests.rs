use super::*;

/// The trade-count word: digits then `t`, a count of at least 1 that fits a `u32`; never a width.
#[test]
fn count_of_reads_the_trade_count_word_and_nothing_else() {
    assert_eq!(count_of("60t"), Some(60));
    assert_eq!(count_of("1t"), Some(1));
    assert_eq!(count_of("4294967295t"), Some(u32::MAX));
    for word in
        ["0t", "t", "", "60", "+60t", "-1t", "1.5t", "4294967296t", "60T", "5m", "1s", "10v"]
    {
        assert_eq!(count_of(word), None, "{word:?}");
    }
    for word in ["1t", "60t", "1000t"] {
        assert_eq!(interval_ms(word), None, "{word:?} is a count, not a width");
    }
}

#[test]
fn interval_ms_units_and_rejects() {
    assert_eq!(interval_ms("30s"), Some(30_000));
    assert_eq!(interval_ms("1s"), Some(1_000));
    assert_eq!(interval_ms("1m"), Some(60_000));
    assert_eq!(interval_ms("5m"), Some(300_000));
    assert_eq!(interval_ms("15m"), Some(900_000));
    assert_eq!(interval_ms("1h"), Some(3_600_000));
    assert_eq!(interval_ms("4h"), Some(14_400_000));
    assert_eq!(interval_ms("1d"), Some(86_400_000));
    // malformed → None
    assert_eq!(interval_ms("m"), None); // len < 2
    assert_eq!(interval_ms("1x"), None); // unknown unit
    assert_eq!(interval_ms("-1m"), None); // non-digit count
    assert_eq!(interval_ms("1.5m"), None); // non-digit count
    assert_eq!(interval_ms("xm"), None); // empty/non-digit count
}

/// [`measures_bar_step`] is [`interval_ms`] with the value dropped — asserted as an
/// EQUIVALENCE rather than by re-listing the vocabulary, so the predicate can never drift from
/// the parser it names, and then pinned on the three spellings
/// `docs/decisions/0059-bars-and-ticks-for-every-venue-are-two-asks-not-one.md`'s bug B is
/// about.
#[test]
fn the_bar_step_predicate_is_the_parser_with_the_value_dropped() {
    for iv in [
        "1m", "5m", "30s", "1h", "4h", "1d", "7d", "1w", "1M", "1mo", "funding", "", "m", "0m",
        "-1m", "1x", "1.5h",
    ] {
        assert_eq!(
            measures_bar_step(iv),
            interval_ms(iv).is_some(),
            "the predicate and the parser disagree about {iv:?}"
        );
    }
}

/// Every string these tests name, plus the menu: the guard callers wrote by hand,
/// `interval_ms(iv).filter(|ms| *ms > 0)`, equals the home on each. No string here overflows, so the
/// only answers that differ from a bare [`interval_ms`] are the zero counts.
#[test]
fn the_bar_step_is_the_hand_written_guard_on_every_string_that_does_not_overflow() {
    let named = [
        "1m", "5m", "30s", "1s", "15m", "1h", "4h", "1d", "7d", "1w", "1M", "1mo", "funding", "",
        "m", "0m", "00d", "0s", "01m", "-1m", "+1m", "1x", "1.5h", "1.5m", "xm", "1 m", "60s",
        "1440m", "86400s",
    ];
    for iv in named.into_iter().chain(KLINE_MENU) {
        assert_eq!(bar_step_ms(iv), interval_ms(iv).filter(|ms| *ms > 0), "{iv:?}");
    }
    assert_eq!(interval_ms("0m"), Some(0), "the parser still answers zero");
    assert_eq!(bar_step_ms("0m"), None);
}

/// The overflow class: the widest day count that fits, the first that does not, and a count that
/// parses as an `i64` with no width in range under any unit. `interval_ms` is not called on the
/// wide ones: its product panics under this profile's `overflow-checks`, and wraps in release.
#[test]
fn a_width_that_does_not_fit_an_i64_has_no_bar_step() {
    assert_eq!(bar_step_ms("106751991167d"), Some(106_751_991_167 * 86_400_000));
    for wide in ["106751991168d", "213503982335d", "18014398509481984d", "9223372036854775807s"] {
        assert_eq!(bar_step_ms(wide), None, "{wide}");
        assert_eq!(canonical_bar_step_ms(wide), None, "{wide}");
    }
    assert_eq!(bar_step_ms("9223372036854775808s"), None, "past an i64 it never parsed");
}

/// A writer's check: one spelling per count, the same refusals as the width, and nothing else.
#[test]
fn a_leading_zero_is_a_second_spelling_and_nothing_else_is() {
    for iv in ["01m", "005m", "01d", "00d", "0m"] {
        assert_eq!(canonical_bar_step_ms(iv), None, "{iv}");
    }
    assert_eq!(bar_step_ms("01m"), Some(60_000), "a reader of a stored `01m` keeps its width");
    for iv in KLINE_MENU.into_iter().chain(["3m", "2h", "12h", "7d", "10s", "60s", "1440m"]) {
        assert_eq!(canonical_bar_step_ms(iv), bar_step_ms(iv), "{iv}");
        assert!(canonical_bar_step_ms(iv).is_some(), "{iv}");
    }
}

/// The three spellings bug B is about, named one at a time — a fold over a list would pass over
/// an empty one, and these three are the claim.
///
/// `1w`, `1M` and `1mo` are REAL intervals that three dispatched venues serve, which is why the
/// answer "the guard declines" was right for a garbage string and wrong for these. `7d` is here
/// as the contrast: a week the vocabulary CAN measure, and the step an operator who wants
/// weekly bars from a measurable window should ask for.
#[test]
fn a_week_and_a_month_have_no_bar_width_but_seven_days_does() {
    assert!(!measures_bar_step("1w"), "a week is outside the s/m/h/d vocabulary");
    assert!(!measures_bar_step("1M"), "a calendar month is not a multiple of anything");
    assert!(!measures_bar_step("1mo"), "the two-character month spelling is outside it too");
    assert!(measures_bar_step("7d"), "seven days is a plain multiple and measures fine");
    assert!(
        !measures_bar_step("funding"),
        "the reserved funding-rate label is not a step and must never be read as one"
    );
}

/// Every `interval=` word the production store holds (its census of 2026-12-02: 837 leaves, all under
/// `kind=bar`), every kline menu word, the desktop's tick menu and the calendar steps: each is a
/// [`BarInterval`] whose word, `Display` and JSON are the text's own, byte for byte, and whose width is
/// the text door's.
#[test]
fn every_stored_and_menu_word_round_trips_exactly() {
    const STORED: [&str; 10] = ["1h", "4h", "1m", "5m", "funding", "1d", "15m", "30m", "5s", "3m"];
    let others = ["60t", "60s", "100t", "500t", "1000t", "1w", "1M", "1440m", "86400s"];
    for word in STORED.into_iter().chain(KLINE_MENU).chain(others) {
        let typed = BarInterval::from_word(word).unwrap_or_else(|| panic!("{word:?} is refused"));
        assert_eq!(typed.word().as_str(), word);
        assert_eq!(typed.to_string(), word);
        let json = serde_json::to_string(&typed).unwrap();
        assert_eq!(json, serde_json::to_string(word).unwrap(), "{word:?}: the String's bytes");
        assert_eq!(serde_json::from_str::<BarInterval>(&json).unwrap(), typed, "{word:?}");
        assert_eq!(bar_step_ms(word), typed.step_ms(), "{word:?}");
        assert_eq!(canonical_bar_step_ms(word), typed.step_ms(), "{word:?}");
    }
}

/// One width, two series: `60s` and `1m` are two `interval=` folders, so they are two values.
#[test]
fn sixty_seconds_and_one_minute_are_one_width_and_two_values() {
    let sixty_seconds = BarInterval::from_word("60s").unwrap();
    let one_minute = BarInterval::from_word("1m").unwrap();
    assert_eq!(sixty_seconds, BarInterval::Time { count: 60, unit: TimeUnit::Second });
    assert_eq!(one_minute, BarInterval::Time { count: 1, unit: TimeUnit::Minute });
    assert_ne!(sixty_seconds, one_minute);
    assert_eq!(sixty_seconds.step_ms(), Some(60_000));
    assert_eq!(one_minute.step_ms(), Some(60_000));
}

/// A trade count, `funding` and the calendar steps are intervals with no width.
#[test]
fn a_trade_count_funding_a_week_and_a_month_have_no_width() {
    assert_eq!(BarInterval::from_word("60t"), Some(BarInterval::Trades(60)));
    assert_eq!(BarInterval::from_word("4294967295t"), Some(BarInterval::Trades(u32::MAX)));
    assert_eq!(BarInterval::from_word("funding"), Some(BarInterval::Funding));
    assert_eq!(
        BarInterval::from_word("1w"),
        Some(BarInterval::Time { count: 1, unit: TimeUnit::Week })
    );
    assert_eq!(
        BarInterval::from_word("1M"),
        Some(BarInterval::Time { count: 1, unit: TimeUnit::Month })
    );
    for word in ["60t", "funding", "1w", "1M"] {
        assert_eq!(BarInterval::from_word(word).unwrap().step_ms(), None, "{word:?}");
    }
    let zero = BarInterval::Time { count: 0, unit: TimeUnit::Minute };
    assert_eq!(zero.step_ms(), None, "a hand-built zero count has no width either");
}

/// Every other spelling is refused, by the type and by its serde: a leading zero, a zero count, an
/// upper-case unit, a sign, a two-letter unit, no unit, a count past a `u32`, padding, a word in the
/// wrong case.
#[test]
fn every_other_spelling_is_refused() {
    for word in [
        "",
        "01m",
        "005m",
        "0m",
        "00d",
        "0t",
        "060t",
        "1H",
        "1D",
        "+5m",
        "-1m",
        "1mo",
        "60",
        "m",
        "t",
        "1x",
        "1.5h",
        "1 m",
        " 1m",
        "1m ",
        "Funding",
        "funding ",
        "4294967296m",
        "4294967296t",
        "1é",
        "é",
    ] {
        assert_eq!(BarInterval::from_word(word), None, "{word:?}");
        let json = serde_json::to_string(word).unwrap();
        assert!(serde_json::from_str::<BarInterval>(&json).is_err(), "{word:?}");
    }
}

/// A word that ends in a multi-byte character is malformed, never a panic: the text doors once split
/// it at its last BYTE, inside the character.
#[test]
fn a_word_ending_in_a_multibyte_character_is_refused_not_a_panic() {
    for word in ["1é", "é", "5分"] {
        assert_eq!(interval_ms(word), None, "{word:?}");
        assert_eq!(bar_step_ms(word), None, "{word:?}");
        assert_eq!(canonical_bar_step_ms(word), None, "{word:?}");
        assert_eq!(count_of(word), None, "{word:?}");
    }
}

/// The grammar swept: every unit and the trade count, for every count from 1 to 3000 and at the
/// `u32` edge. Each word reads back to its value, and the text doors answer what the type answers.
#[test]
fn every_word_of_the_grammar_round_trips_and_the_text_doors_agree() {
    let units = [
        TimeUnit::Second,
        TimeUnit::Minute,
        TimeUnit::Hour,
        TimeUnit::Day,
        TimeUnit::Week,
        TimeUnit::Month,
    ];
    for count in (1..=3000).chain([u32::MAX - 1, u32::MAX]) {
        let times = units.map(|unit| BarInterval::Time { count, unit });
        for typed in times.into_iter().chain([BarInterval::Trades(count)]) {
            let buf = typed.word();
            let word = buf.as_str();
            assert_eq!(BarInterval::from_word(word), Some(typed), "{word}");
            assert_eq!(bar_step_ms(word), typed.step_ms(), "{word}");
            assert_eq!(canonical_bar_step_ms(word), typed.step_ms(), "{word}");
            assert_eq!(measures_bar_step(word), typed.step_ms().is_some(), "{word}");
            let trades = matches!(typed, BarInterval::Trades(_)).then_some(count);
            assert_eq!(count_of(word), trades, "{word}");
        }
    }
}

/// `Copy` and 8 bytes, so a key that holds one stays small.
#[test]
fn a_bar_interval_is_eight_bytes() {
    assert_eq!(std::mem::size_of::<BarInterval>(), 8);
}

/// A market whose trading day starts at 22:00 UTC every day (no daylight rule): the shape of the FX day in winter,
/// for the cut's own arithmetic. The real calendars are `vike-venues`' (their tests).
#[derive(Debug)]
struct DayFrom22;

const H: i64 = 3_600_000;
const D: i64 = 86_400_000;

impl MarketDay for DayFrom22 {
    fn trading_date(&self, timestamp: i64) -> i64 {
        (timestamp + 2 * H).div_euclid(D)
    }
    fn date_start(&self, date: i64) -> i64 {
        date * D - 2 * H
    }
    fn next_open(&self, timestamp: i64) -> Option<i64> {
        Some(timestamp)
    }
    fn starts_at_utc_midnight(&self) -> bool {
        false
    }
}

/// A market whose days start at 00:00 UTC cuts EXACTLY as [`bar_open`] does, call by call, at every step a series
/// takes and over instants before and after the epoch; so does every market at a step of an hour or less.
#[test]
fn a_utc_market_and_a_step_of_an_hour_or_less_cut_as_bar_open_does() {
    let steps = [1_000, 60_000, 300_000, 900_000, H, 2 * H, 4 * H, 6 * H, 12 * H, D, 2 * D, 7 * D];
    let mut ts = -3 * D - 7;
    while ts < 40 * D {
        for step in steps {
            let open = bar_open(ts, step);
            assert_eq!(bar_open_in(ts, step, &MarketDayUtc), open, "{ts} {step}");
            assert_eq!(bar_next_open(open, step, &MarketDayUtc), open + step, "{ts} {step}");
            if step <= H {
                assert_eq!(bar_open_in(ts, step, &DayFrom22), open, "{ts} {step}");
            }
        }
        ts += 1_234_567;
    }
}

/// Anchored on a day from 22:00 UTC: a `4h` bar opens at 22, 02, 06, 10, 14 and 18 UTC, a day at 22:00, two days on
/// every second date from the epoch's; `bar_next_open` walks each grid one bar at a time.
#[test]
fn a_day_from_22_utc_anchors_every_step_longer_than_an_hour() {
    let monday = 20_458 * D; // 2026-01-05, a Monday
    assert_eq!(bar_open_in(monday, 4 * H, &DayFrom22), monday - 2 * H);
    assert_eq!(bar_open_in(monday + 2 * H, 4 * H, &DayFrom22), monday + 2 * H);
    assert_eq!(bar_open_in(monday + 21 * H, 4 * H, &DayFrom22), monday + 18 * H);
    assert_eq!(bar_open_in(monday + 22 * H, 4 * H, &DayFrom22), monday + 22 * H, "the next day's");
    assert_eq!(bar_open_in(monday + 12 * H, D, &DayFrom22), monday - 2 * H);
    assert_eq!(bar_open_in(monday + 23 * H, D, &DayFrom22), monday + 22 * H);
    // Day 20 458 is an even date: a two-day bar starts on it.
    assert_eq!(bar_open_in(monday + 30 * H, 2 * D, &DayFrom22), monday - 2 * H);
    assert_eq!(bar_open_in(monday + 47 * H, 2 * D, &DayFrom22), monday + 46 * H);
    let opens: Vec<i64> =
        std::iter::successors(Some(monday - 2 * H), |&o| Some(bar_next_open(o, 4 * H, &DayFrom22)))
            .take(7)
            .map(|o| (o - monday) / H)
            .collect();
    assert_eq!(opens, [-2, 2, 6, 10, 14, 18, 22]);
    assert_eq!(bar_next_open(monday - 2 * H, D, &DayFrom22), monday + 22 * H);
    assert_eq!(bar_next_open(monday - 2 * H, 2 * D, &DayFrom22), monday + 46 * H);
    assert_eq!(DayFrom22.day_start(monday + 21 * H), monday - 2 * H);
}

/// The wire code: pinned for the words a feed uses, read back exactly, and refused for what no interval is.
#[test]
fn an_interval_code_is_pinned_and_reads_back_exactly() {
    for (word, code) in [
        ("1s", 0x100),
        ("1m", 0x101),
        ("5m", 0x501),
        ("4h", 0x402),
        ("1d", 0x103),
        ("1w", 0x104),
        ("1M", 0x105),
        ("60t", 0x3c06),
        ("funding", 7),
    ] {
        let interval = BarInterval::from_word(word).expect(word);
        assert_eq!(interval.code(), code, "{word}");
        assert_eq!(BarInterval::from_code(code), Some(interval), "{word}");
    }
    let widest = BarInterval::Trades(u32::MAX);
    assert_eq!(BarInterval::from_code(widest.code()), Some(widest));
    for refused in [0, 1, 6, 0x107, 0x108, 0x1ff, (u64::from(u32::MAX) + 1) << 8 | 1] {
        assert_eq!(BarInterval::from_code(refused), None, "{refused:#x}");
    }
}
