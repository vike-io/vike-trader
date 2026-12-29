//! The words' two forms: a code in msgpack, the word in JSON, and a word no vocabulary holds crossing as its text.

use chrono::{Datelike, NaiveDate};

use super::*;
use vike_model::Venue;

/// A probe message: each field one of the forms this module gives the wire.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Words {
    #[serde(with = "origin::text")]
    venue: String,
    #[serde(with = "origin::text")]
    lane: String,
    #[serde(with = "day::text")]
    day: String,
    #[serde(with = "day::text")]
    not_a_day: String,
    #[serde(with = "backfill_lane::text")]
    backfill: String,
    #[serde(with = "import_format::text")]
    format: String,
    #[serde(with = "kept_stamps")]
    known: BTreeMap<String, String>,
    #[serde(with = "series_id")]
    id: SeriesId,
}

/// What the msgpack of [`Words`] carries, read with plain types.
#[derive(Deserialize)]
struct Seen {
    venue: u64,
    lane: String,
    day: u64,
    not_a_day: String,
    backfill: u64,
    format: u64,
    known: BTreeMap<u64, StampSeen>,
    id: IdSeen,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum StampSeen {
    Words([u64; 4]),
    Text(String),
}

#[derive(Deserialize)]
struct IdSeen {
    kind: u64,
    venue: u64,
    interval: Option<u64>,
}

fn sample() -> Words {
    Words {
        venue: "binance".into(),
        lane: "user-coinbase".into(),
        day: "2026-10-12".into(),
        not_a_day: "2026-1-5".into(),
        backfill: "TickBars".into(),
        format: "dukascopy-bi5".into(),
        known: [
            ("binance".to_string(), "0123456789abcdef".repeat(4)),
            ("okx".to_string(), "not a hash".to_string()),
        ]
        .into(),
        id: SeriesId::per_symbol(
            StoreKindId::Bar,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::from_word("1h"),
        ),
    }
}

/// msgpack carries numbers where a word is known and the text where it is not, and reads back the same value.
#[test]
fn a_known_word_crosses_msgpack_as_its_code_and_any_other_as_its_text() {
    let words = sample();
    let packed = rmp_serde::to_vec_named(&words).expect("msgpack");
    assert_eq!(rmp_serde::from_slice::<Words>(&packed).expect("reads back"), words);
    let seen: Seen = rmp_serde::from_slice(&packed).expect("plain types");
    assert_eq!(seen.venue, u64::from(Venue::Binance.code()));
    assert_eq!(seen.lane, "user-coinbase", "a user's lane is its text");
    let day = NaiveDate::from_ymd_opt(2026, 10, 12).expect("a date").num_days_from_ce();
    assert_eq!(
        seen.day,
        u64::try_from(day).expect("positive"),
        "a canonical date is its day number"
    );
    assert_eq!(seen.not_a_day, "2026-1-5", "a date that is no canonical spelling is its text");
    assert_eq!(seen.backfill, u64::from(HistoryChannelLane::TickBars.code()));
    assert_eq!(seen.format, 1, "dukascopy-bi5 is its format code");
    let binance = u64::from(Venue::Binance.code());
    assert_eq!(
        seen.known.get(&binance),
        Some(&StampSeen::Words([0x0123_4567_89ab_cdef; 4])),
        "a hex stamp is four words"
    );
    let okx = u64::from(Venue::Okx.code());
    assert_eq!(seen.known.get(&okx), Some(&StampSeen::Text("not a hash".into())));
    assert_eq!(seen.id.kind, u64::from(StoreKindId::Bar.code()));
    assert_eq!(seen.id.venue, binance);
    assert_eq!(seen.id.interval, BarInterval::from_word("1h").map(BarInterval::code));
}

/// JSON keeps every word: the twin of a `SeriesId` writes the id's own JSON, byte for byte.
#[test]
fn json_keeps_the_words() {
    let words = sample();
    let json = serde_json::to_value(&words).expect("json");
    assert_eq!(json["venue"], "binance");
    assert_eq!(json["day"], "2026-10-12");
    assert_eq!(json["known"]["binance"], "0123456789abcdef".repeat(4));
    assert_eq!(json["id"], serde_json::to_value(&words.id).expect("the id's own JSON"));
    assert_eq!(serde_json::from_value::<Words>(json).expect("reads back"), words);
}

/// **A day's number on this wire is chrono's `num_days_from_ce`, as it was before the law went down to
/// `vike_model::time`**: across the four-digit years (every thirteenth day, and the last) a canonical date crosses
/// msgpack as that number and the number reads back as the date, so the datahub's bytes did not move.
#[test]
fn a_days_code_is_chronos_day_number() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Day {
        #[serde(with = "day::text")]
        day: String,
    }
    #[derive(Deserialize)]
    struct DaySeen {
        day: u64,
    }
    let ce = |date: NaiveDate| u64::try_from(date.num_days_from_ce()).expect("of the era");
    let (first, last) = (
        ce(NaiveDate::from_ymd_opt(1, 1, 1).expect("a date")),
        ce(NaiveDate::from_ymd_opt(9999, 12, 31).expect("a date")),
    );
    assert_eq!(first, 1);
    for number in (first..=last).step_by(13).chain([last]) {
        let date = NaiveDate::from_num_days_from_ce_opt(i32::try_from(number).expect("small"))
            .expect("a date");
        let word = Day { day: date.format("%Y-%m-%d").to_string() };
        let packed = rmp_serde::to_vec_named(&word).expect("msgpack");
        let seen: DaySeen = rmp_serde::from_slice(&packed).expect("a number");
        assert_eq!(seen.day, number, "{word:?}");
        assert_eq!(rmp_serde::from_slice::<Day>(&packed).expect("reads back"), word);
    }
}
