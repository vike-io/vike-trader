use super::*;

fn sample(venue: EquitySeries) -> EquitySample {
    EquitySample {
        timestamp: 1_000,
        venue,
        equity: 10_500.0,
        realized: 500.0,
        unrealized: 0.0,
        missing_prices: 0,
    }
}

#[test]
fn equity_sample_roundtrips_serde_and_eq() {
    let s = sample(EquitySeries::from_word("binance").expect("a default account"));
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(
        j,
        r#"{"timestamp":1000,"venue":"binance","equity":10500.0,"realized":500.0,"unrealized":0.0,"missing_prices":0}"#,
        "the bytes the `String` field wrote"
    );
    let back: EquitySample = serde_json::from_str(&j).unwrap();
    assert_eq!(s, back);
    let packed = rmp_serde::to_vec_named(&s).unwrap();
    assert_eq!(rmp_serde::from_slice::<EquitySample>(&packed).unwrap(), s);
}

/// Every series writes the word its `String` wrote (a default account the bare venue word, `TOTAL`,
/// `TOTAL_<code>`), a labelled account its own routing key's word, and each word reads back to its series.
#[test]
fn each_series_writes_its_word_and_reads_it_back() {
    let alt = AccountRef::from_word("binance#PERP").unwrap();
    let cases = [
        (EquitySeries::Account(AccountRef::sole_account_of(crate::Venue::Binance)), "binance"),
        (EquitySeries::Account(alt), "binance#PERP"),
        (EquitySeries::Total, "TOTAL"),
        (EquitySeries::Group(Asset::from_word("EUR").unwrap()), "TOTAL_EUR"),
        (EquitySeries::Group(Asset::USD), "TOTAL_USD"),
        (EquitySeries::Group(Asset::from_word("1000PEPE").unwrap()), "TOTAL_1000PEPE"),
    ];
    for (series, word) in cases {
        assert_eq!(series.to_string(), word);
        assert_eq!(format!("{series:?}"), format!("{word:?}"));
        assert_eq!(serde_json::to_string(&series).unwrap(), format!("{word:?}"));
        assert_eq!(EquitySeries::from_word(word), Some(series), "{word}");
        assert_eq!(serde_json::from_str::<EquitySeries>(&format!("{word:?}")).unwrap(), series);
    }
}

/// A word no series reads is refused, never guessed and never a panic: a currency group with no code or a
/// code no `Asset` holds (past `Asset::MAX_WORD_LEN`), `TOTAL` glued to a word, an unknown venue, a bad label.
#[test]
fn a_word_no_series_reads_is_refused() {
    let past = format!("TOTAL_{}", "A".repeat(Asset::MAX_WORD_LEN + 1));
    for word in [
        "",
        "TOTAL_",
        "TOTALS",
        "TOTAL-EUR",
        "total",
        "nowhere",
        "binance#",
        "binance#lower",
        &past,
    ] {
        assert_eq!(EquitySeries::from_word(word), None, "{word:?}");
        let refused = serde_json::from_str::<EquitySample>(&format!(
            r#"{{"timestamp":1,"venue":{word:?},"equity":0.0,"realized":0.0,"unrealized":0.0,"missing_prices":0}}"#
        ));
        assert!(refused.is_err(), "{word:?} must refuse the read");
    }
}

/// **msgpack carries a series as its kind and numbers** (our own wires; JSON keeps the word): `[0, venue code]` for a
/// venue's default account, `[0, venue code, label]` for a labelled one, `[1]` for `TOTAL`, `[2, currency]` for a
/// group; each reads back, and an older peer's word in msgpack still reads.
#[test]
fn a_series_crosses_msgpack_as_its_kind_and_numbers() {
    let tree = |series: &EquitySeries| -> serde_json::Value {
        rmp_serde::from_slice(&rmp_serde::to_vec_named(series).unwrap()).unwrap()
    };
    let binance = crate::Venue::Binance.code();
    let cases = [
        (EquitySeries::from_word("binance").unwrap(), serde_json::json!([0, binance])),
        (EquitySeries::from_word("binance#PERP").unwrap(), serde_json::json!([0, binance, "PERP"])),
        (EquitySeries::Total, serde_json::json!([1])),
        (EquitySeries::Group(Asset::from_word("EUR").unwrap()), serde_json::json!([2, "EUR"])),
    ];
    for (series, form) in cases {
        assert_eq!(tree(&series), form, "{series}");
        let packed = rmp_serde::to_vec_named(&sample(series)).unwrap();
        assert_eq!(rmp_serde::from_slice::<EquitySample>(&packed).unwrap(), sample(series));
        let older = rmp_serde::to_vec_named(&series.to_string()).unwrap();
        assert_eq!(rmp_serde::from_slice::<EquitySeries>(&older).unwrap(), series, "{series}");
    }
}
