//! The market's three arms, its words and bytes, and its vocabularies kept apart from the others.

use super::*;
use crate::{DataProvider, Feed};

/// Every bridge venue, every exchange and a MIC read back as themselves; `user`, `sim`, a wrong case, a
/// provider's own exchange word and a malformed MIC are no market.
#[test]
fn a_word_reads_as_its_one_arm() {
    for venue in Venue::ALL.into_iter().filter(|v| v.has_bridge()) {
        assert_eq!(Market::from_word(venue.word()), Some(Market::Venue(venue)));
    }
    for exchange in Exchange::ALL {
        assert_eq!(Market::from_word(exchange.word()), Some(Market::Exchange(exchange)));
    }
    let xnas = Mic::from_word("XNAS").expect("a MIC");
    assert_eq!(Market::from_word("XNAS"), Some(Market::Mic(xnas)));
    assert_eq!(Market::from_word("XNAS").map(|m| m.word().to_string()).as_deref(), Some("XNAS"));
    for word in
        ["user", "sim", "Binance", "binance-futures", "xnas", "XNA", "XNASD", "XN-S", "", "tardis"]
    {
        assert_eq!(Market::from_word(word), None, "{word:?}");
    }
}

/// A MIC is four characters of `A`-`Z` and `0`-`9`, checked by format only.
#[test]
fn a_mic_is_checked_by_format() {
    for word in ["XNAS", "GLBX", "OPRA", "IFEU", "XS2A", "1234"] {
        assert_eq!(Mic::from_word(word).map(|m| m.word().to_string()).as_deref(), Some(word));
    }
    for word in ["xnas", "XNA", "XNASX", "XN S", "XNÄS", "", "X.AS"] {
        assert_eq!(Mic::from_word(word), None, "{word:?}");
    }
}

/// `venue()` answers the venue arm alone: the one way from a market to a venue.
#[test]
fn only_the_venue_arm_names_a_venue() {
    assert_eq!(Market::Venue(Venue::Binance).venue(), Some(Venue::Binance));
    assert_eq!(Market::Exchange(Exchange::Coinbase).venue(), None);
    assert_eq!(Market::from_word("XNYS").and_then(Market::venue), None);
}

/// An exchange's word is lowercase ASCII (a folder name), and no word is in two vocabularies: a market
/// word means one market, and never a provider or a feed.
#[test]
fn the_exchange_words_are_lowercase_and_in_no_other_vocabulary() {
    for word in Exchange::WORDS {
        assert!(!word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()), "{word}");
        assert_eq!(Venue::from_word(word), None, "{word} is a venue and an exchange");
        assert_eq!(DataProvider::from_word(word), None, "{word} is a provider and an exchange");
        assert_eq!(Feed::from_word(word), None, "{word} is a feed and an exchange");
    }
    let mut words = Exchange::WORDS.to_vec();
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), Exchange::WORDS.len(), "an exchange word is listed once");
    for word in DataProvider::WORDS.iter().chain(Feed::WORDS.iter()) {
        let market = Market::from_word(word);
        assert!(
            market.is_none() || market.and_then(Market::venue).is_some(),
            "{word}: only a bridge venue's word is a provider's and a market's"
        );
    }
}

/// The serde is the WORD, the bytes a `String` of it writes, in JSON and msgpack alike; a word that is
/// no market is refused naming the known words and the MIC format.
#[test]
fn every_market_crosses_as_its_word() {
    let markets = Venue::ALL
        .into_iter()
        .filter(|v| v.has_bridge())
        .map(Market::Venue)
        .chain(Exchange::ALL.into_iter().map(Market::Exchange))
        .chain(["XNAS", "GLBX"].into_iter().filter_map(Mic::from_word).map(Market::Mic));
    for market in markets {
        let word = market.word().to_string();
        let json = serde_json::to_string(&market).expect("json");
        assert_eq!(json, serde_json::to_string(&word).expect("json"), "{word}: JSON bytes");
        assert_eq!(serde_json::from_str::<Market>(&json).expect("reads back"), market);
        let packed = rmp_serde::to_vec(&market).expect("msgpack");
        assert_eq!(packed, rmp_serde::to_vec(&word).expect("msgpack"), "{word}: msgpack bytes");
        assert_eq!(rmp_serde::from_slice::<Market>(&packed).expect("reads back"), market);
    }
    let unknown = serde_json::from_str::<Market>("\"user\"").expect_err("refused");
    assert!(unknown.to_string().contains("unknown variant `user`"), "{unknown}");
    assert!(unknown.to_string().contains("`binance`"), "{unknown}");
    assert!(unknown.to_string().contains("`coinbase`"), "{unknown}");
    assert!(unknown.to_string().contains("ISO 10383 MIC"), "{unknown}");
    assert!(serde_json::from_str::<Mic>("\"xnas\"").is_err(), "a lower-case MIC");
    assert!(serde_json::from_str::<Exchange>("\"Coinbase\"").is_err(), "a wrong case");
}

/// `Debug` is the word quoted and `Display` the bare word, as `Venue`'s; the order is the words'; five
/// bytes, and an absent one costs nothing more.
#[test]
fn it_prints_and_sorts_as_its_word_and_is_five_bytes() {
    let xnas = Market::from_word("XNAS").expect("a MIC");
    assert_eq!(format!("{xnas:?}"), "\"XNAS\"");
    assert_eq!(Market::Exchange(Exchange::Kraken).to_string(), "kraken");
    assert_eq!(format!("{:>8}|", Market::Venue(Venue::Okx)), "     okx|");
    let mut sorted = [Market::Venue(Venue::Okx), xnas, Market::Exchange(Exchange::Coinbase)];
    sorted.sort();
    let words: Vec<&str> = sorted.iter().map(Market::word).collect();
    assert_eq!(words, ["XNAS", "coinbase", "okx"]);
    assert_eq!(size_of::<Market>(), 5);
    assert_eq!(size_of::<Option<Market>>(), 5);
}
