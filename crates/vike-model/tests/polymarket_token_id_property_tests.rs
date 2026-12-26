//! `vike_model::PolymarketTokenId`: the decimal word reads and writes back EXACTLY, the 32 bytes are the uint256
//! big-endian, `Ord` is the numeric order, and serde carries the same string the field held while it was text.
//!
//! A counterexample's seed is committed BESIDE this file as `polymarket_token_id_property_tests.proptest-regressions`.

use proptest::prelude::*;
use vike_model::{PolymarketTokenId, PolymarketTokenIdError};

/// 2^256 − 1, the largest id.
const MAX: &str = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
/// 2^256, one past it.
const PAST_MAX: &str =
    "115792089237316195423570985008687907853269984665640564039457584007913129639936";
/// Token ids the venue sent (the bridge's captured frames and Gamma rows).
const VENUE_WORDS: [&str; 4] = [
    "93005850938352995663334573245996733794924636935158112548608169054144721737755",
    "71321045679252212594626385532706912750332728571942532289631379312455583992563",
    "7589880081658059374445882095611024032084645048848237404312287942463647821549",
    "32338220190071351435772801779725302244575775216413325951443816017994629993401",
];

fn id(word: &str) -> PolymarketTokenId {
    PolymarketTokenId::from_word(word).unwrap()
}

#[test]
fn the_venue_words_read_back_byte_for_byte() {
    for word in VENUE_WORDS {
        assert_eq!(id(word).word(), word);
        assert_eq!(id(word).to_string(), word, "Display is the word");
    }
}

#[test]
fn zero_one_and_the_largest_id() {
    assert_eq!(id("0").to_be_bytes(), [0; 32]);
    assert_eq!(id("0").word(), "0");
    let mut one = [0; 32];
    one[31] = 1;
    assert_eq!(id("1").to_be_bytes(), one);
    assert_eq!(id(MAX).to_be_bytes(), [0xff; 32]);
    assert_eq!(PolymarketTokenId::from_be_bytes([0xff; 32]).word(), MAX);
}

/// Big-endian: 256 is `0x0100` in the last two bytes, 2^128 a one in byte 15 (the uint256 an EIP-712 field holds).
#[test]
fn the_bytes_are_the_uint256_big_endian() {
    let b = id("256").to_be_bytes();
    assert_eq!((b[30], b[31]), (1, 0));
    assert!(b[..30].iter().all(|x| *x == 0));
    let mut two_128 = [0; 32];
    two_128[15] = 1;
    assert_eq!(id("340282366920938463463374607431768211456").to_be_bytes(), two_128);
}

#[test]
fn every_other_spelling_is_refused() {
    use PolymarketTokenIdError::{Empty, LeadingZero, NotDecimal, TooLarge};
    for (text, why) in [
        ("", Empty),
        ("+1", NotDecimal),
        ("-1", NotDecimal),
        (" 1", NotDecimal),
        ("1 ", NotDecimal),
        ("1\n", NotDecimal),
        ("0x1f", NotDecimal),
        ("1.0", NotDecimal),
        ("1e3", NotDecimal),
        ("\u{0661}", NotDecimal),
        ("tok", NotDecimal),
        ("01", LeadingZero),
        ("00", LeadingZero),
        (PAST_MAX, TooLarge),
        (&"9".repeat(78), TooLarge),
        (&format!("1{}", "0".repeat(78)), TooLarge),
    ] {
        assert_eq!(PolymarketTokenId::from_word(text), Err(why), "{text:?}");
    }
}

/// Numeric order, not text order: `9` < `10` as ids while `"9"` > `"10"` as text.
#[test]
fn the_order_is_numeric() {
    assert!(id("9") < id("10"));
    assert!("9" > "10");
    assert!(id(MAX) > id(VENUE_WORDS[0]));
}

/// The serde form is the word as a string, in JSON and in msgpack alike: the bytes the field held as a `String`.
#[test]
fn serde_writes_the_word_the_text_field_wrote() {
    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct Typed {
        token_id: PolymarketTokenId,
    }
    #[derive(serde::Serialize)]
    struct Text {
        token_id: String,
    }
    for word in VENUE_WORDS.into_iter().chain(["0", MAX]) {
        let typed = Typed { token_id: id(word) };
        let text = Text { token_id: word.to_string() };
        let json = serde_json::to_string(&typed).unwrap();
        assert_eq!(json, serde_json::to_string(&text).unwrap());
        assert_eq!(serde_json::from_str::<Typed>(&json).unwrap(), typed);
        let packed = rmp_serde::to_vec_named(&typed).unwrap();
        assert_eq!(packed, rmp_serde::to_vec_named(&text).unwrap());
        assert_eq!(rmp_serde::from_slice::<Typed>(&packed).unwrap(), typed);
    }
    for refused in [r#"{"token_id":"0123"}"#, r#"{"token_id":123}"#, r#"{"token_id":"x"}"#] {
        assert!(serde_json::from_str::<Typed>(refused).is_err(), "{refused}");
    }
}

proptest! {
    /// Every uint256 writes a canonical word that reads back to it.
    #[test]
    fn any_id_round_trips_through_its_word(bytes in any::<[u8; 32]>()) {
        let x = PolymarketTokenId::from_be_bytes(bytes);
        let word = x.word();
        prop_assert!(word == "0" || !word.starts_with('0'), "{word}");
        prop_assert_eq!(PolymarketTokenId::from_word(&word), Ok(x));
    }

    /// Every canonical word of at most 77 digits (always below 2^256) reads and writes back unchanged.
    #[test]
    fn any_canonical_word_round_trips(word in "0|[1-9][0-9]{0,76}") {
        prop_assert_eq!(PolymarketTokenId::from_word(&word).map(|x| x.word()), Ok(word));
    }

    /// A 78-digit word is an id exactly when it is at most 2^256 − 1 (equal widths compare as numbers).
    #[test]
    fn a_seventy_eight_digit_word_is_an_id_iff_it_fits(word in "[1-9][0-9]{77}") {
        let read = PolymarketTokenId::from_word(&word);
        if word.as_str() <= MAX {
            prop_assert_eq!(read.map(|x| x.word()), Ok(word));
        } else {
            prop_assert_eq!(read, Err(PolymarketTokenIdError::TooLarge));
        }
    }

    /// The bytes agree with a `u128` reference, and so does the order.
    #[test]
    fn the_bytes_and_the_order_agree_with_u128(a in any::<u128>(), b in any::<u128>()) {
        let x = PolymarketTokenId::from_word(&a.to_string()).unwrap();
        let mut expected = [0u8; 32];
        expected[16..].copy_from_slice(&a.to_be_bytes());
        prop_assert_eq!(x.to_be_bytes(), expected);
        let y = PolymarketTokenId::from_word(&b.to_string()).unwrap();
        prop_assert_eq!(x.cmp(&y), a.cmp(&b));
    }
}
