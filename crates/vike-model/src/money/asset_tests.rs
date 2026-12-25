use super::*;

/// `from_word` keeps the word as written (no trim, no case fold), inline up to `MAX_LEN` and as a long word
/// past it, refuses an empty one and one past `MAX_WORD_LEN`, and `word` gives it back. Red on a mutant that
/// cuts a long word, or drops it, instead of holding it.
#[test]
fn a_word_is_kept_exactly_and_bounded() {
    for word in ["USDT", "BTC", "usdt", " USD", "FDUSD", "USDT0", "1234567"] {
        let asset = Asset::from_word(word).expect("an inline asset");
        assert_eq!((asset.word(), asset.is_long()), (word, false));
    }
    for word in ["12345678", "1000PEPE", "1MBABYDOGE", "币安人生", "BROCCOLI714"] {
        let asset = Asset::from_word(word).expect("a long asset");
        assert_eq!((asset.word(), asset.is_long()), (word, true), "held whole");
    }
    let longest = "A".repeat(Asset::MAX_WORD_LEN);
    assert_eq!(Asset::from_word(&longest).map(|a| a.word().len()), Some(Asset::MAX_WORD_LEN));
    assert_eq!(
        Asset::from_word(&"A".repeat(Asset::MAX_WORD_LEN + 1)),
        None,
        "no code, a malformed reply"
    );
    assert_eq!(Asset::from_word(""), None);
    assert_eq!(
        Asset::from_word("币安").map(|a| a.word().len()),
        Some(6),
        "a whole word of six bytes"
    );
    assert_ne!(Asset::from_word("usdt"), Some(Asset::USDT), "the case is the venue's");
    assert_ne!(Asset::from_word("US"), Asset::from_word("US\0"), "the length is part of the word");
    assert_eq!(NOT_AN_ASSET, format!("an asset code of 1 to {} bytes", Asset::MAX_WORD_LEN));
}

/// A long word is one value per text: the same word met twice is the same asset and hashes alike, two long words
/// are two assets, none is a dollar, and it is still the one aligned word.
#[test]
fn a_long_word_is_one_value_per_text() {
    use std::hash::BuildHasher;
    let hasher = std::hash::BuildHasherDefault::<vike_marketdata::WordHash>::default();
    let a = Asset::from_word("1000CHEEMS").expect("held");
    let again = Asset::from_word(&String::from("1000CHEEMS")).expect("held");
    let b = Asset::from_word("1000SATSX").expect("held");
    assert_eq!(a, again);
    assert_eq!(hasher.hash_one(a), hasher.hash_one(again));
    assert_ne!(a, b);
    assert_ne!(
        a,
        Asset::from_word("1000CHE").expect("inline"),
        "a long word is never its inline prefix"
    );
    assert!(!a.is_dollar() && !Asset::from_word("USDTUSDTX").expect("held").is_dollar());
    assert_eq!(
        (format!("{a}"), format!("{a:?}")),
        ("1000CHEEMS".to_string(), "\"1000CHEEMS\"".to_string())
    );
}

/// The three dollar labels, compared as written, and nothing else.
#[test]
fn is_dollar_is_the_three_labels() {
    for dollar in crate::DOLLAR_LABELS {
        assert!(Asset::from_word(dollar).is_some_and(Asset::is_dollar), "{dollar}");
    }
    for other in ["usdt", "USD1", "BUSD", "FDUSD", "BTC", "USDT0", "US", "USDTX", "USD\0"] {
        assert!(!Asset::from_word(other).is_some_and(Asset::is_dollar), "{other}");
    }
    assert_eq!(Asset::USD.word(), crate::DEFAULT_CURRENCY);
    assert_eq!((Asset::USDC.word(), Asset::USDT.word()), (crate::USDC, crate::USDT));
}

/// The serde is the WORD: the bytes a `String` and an interned `Symbol` of it write, in JSON and in msgpack,
/// read back; a plain `Asset` refuses a word it cannot hold.
#[test]
fn an_asset_crosses_as_its_word() {
    for word in ["USDT", "BNB", "1234567", "1000CHEEMS", "币安人生"] {
        let asset = Asset::from_word(word).expect("an asset");
        let symbol = vike_marketdata::Symbol::new(word);
        let json = serde_json::to_string(&asset).expect("json");
        assert_eq!(json, serde_json::to_string(&symbol).expect("json"), "{word}");
        assert_eq!(serde_json::from_str::<Asset>(&json).expect("reads back"), asset);
        let packed = rmp_serde::to_vec(&asset).expect("msgpack");
        assert_eq!(packed, rmp_serde::to_vec(word).expect("msgpack"), "{word}");
        assert_eq!(rmp_serde::from_slice::<Asset>(&packed).expect("reads back"), asset);
    }
    let too_long = serde_json::to_string(&"A".repeat(Asset::MAX_WORD_LEN + 1)).expect("json");
    for refused in ["\"\"", too_long.as_str(), "3"] {
        assert!(serde_json::from_str::<Asset>(refused).is_err(), "{refused}");
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Row {
    #[serde(default, skip_serializing_if = "Option::is_none", with = "asset_stated")]
    skipped: Option<Asset>,
    #[serde(default, with = "asset_stated")]
    written: Option<Asset>,
}

/// An `Option<Asset>` field crosses as the word or nothing: skipped or `""` when unstated, as the text field
/// was; `""`, an absent key and a word no `Asset` holds read as unstated, never as an error.
#[test]
fn a_stated_field_reads_and_writes_what_the_text_field_did() {
    let none = Row { skipped: None, written: None };
    assert_eq!(serde_json::to_string(&none).expect("json"), r#"{"written":""}"#);
    let some = Row { skipped: Some(Asset::USDT), written: Asset::from_word("1000CHEEMS") };
    let json = serde_json::to_string(&some).expect("json");
    assert_eq!(json, r#"{"skipped":"USDT","written":"1000CHEEMS"}"#, "a long word writes itself");
    assert_eq!(serde_json::from_str::<Row>(&json).expect("reads"), some);
    let packed = rmp_serde::to_vec_named(&some).expect("msgpack");
    assert_eq!(rmp_serde::from_slice::<Row>(&packed).expect("reads"), some);
    let malformed = format!(r#"{{"skipped":"{}"}}"#, "A".repeat(Asset::MAX_WORD_LEN + 1));
    for unstated in [r#"{}"#, r#"{"skipped":"","written":""}"#, malformed.as_str()] {
        assert_eq!(serde_json::from_str::<Row>(unstated).expect("reads"), none, "{unstated}");
    }
}

/// `Debug` quotes the word as a `String` does, `Display` is the bare word with padding, and the text of an
/// unstated field is `""`.
#[test]
fn it_prints_as_its_word() {
    assert_eq!(format!("{:?}", Asset::USDC), "\"USDC\"");
    assert_eq!(format!("{:?}", Some(Asset::USD)), "Some(\"USD\")");
    assert_eq!(format!("{:>5}|", Asset::USD), "  USD|");
    assert_eq!(asset_word(&Some(Asset::USDT)), "USDT");
    assert_eq!(asset_word(&None), "");
}

/// Equal assets hash alike, as one word, and two that differ only in their last byte are two assets.
#[test]
fn equal_assets_hash_alike() {
    use std::hash::BuildHasher;
    let hasher = std::hash::BuildHasherDefault::<vike_marketdata::WordHash>::default();
    let a = Asset::from_word("1234567").expect("an asset");
    assert_eq!(hasher.hash_one(a), hasher.hash_one(Asset::from_word("1234567").expect("one")));
    let b = Asset::from_word("1234568").expect("an asset");
    assert_ne!(a, b);
    assert_ne!(hasher.hash_one(a), hasher.hash_one(b));
}
