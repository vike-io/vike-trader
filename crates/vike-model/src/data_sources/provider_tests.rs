//! The provider's words, the venue arm, the serde bytes, the three vocabularies kept apart, and the
//! `SeriesOrigin` that holds a provider or a feed.

use super::*;
use crate::{Feed, SeriesOrigin, StoreKindId};

/// The providers that are no venue, pinned: `expected` is a `match` with no `_` arm, so a new one does
/// not compile here until its word is written down.
#[test]
fn the_providers_that_are_no_venue_are_pinned() {
    fn expected(provider: DataProvider) -> &'static str {
        match provider {
            DataProvider::Venue(venue) => venue.word(),
            DataProvider::Yahoo => "yahoo",
            DataProvider::Tardis => "tardis",
            DataProvider::Databento => "databento",
            DataProvider::Sec => "sec",
            DataProvider::Synthetic => "synthetic",
            DataProvider::Nse => "nse",
        }
    }
    let others: Vec<&str> = DataProvider::OTHERS.iter().map(|p| p.word()).collect();
    assert_eq!(others, ["yahoo", "tardis", "databento", "sec", "synthetic", "nse"]);
    for provider in DataProvider::ALL {
        assert_eq!(provider.word(), expected(provider), "{provider:?}");
    }
}

/// A venue's word is that venue's own data, for every venue (the bridges, `user`, `sim`), and `ALL` is
/// the venues in their order, then the others; `WORDS` is `ALL`'s words.
#[test]
fn a_venues_word_is_its_own_data() {
    for venue in Venue::ALL {
        assert_eq!(DataProvider::from_word(venue.word()), Some(DataProvider::Venue(venue)));
    }
    let (venues, others) = DataProvider::ALL.split_at(Venue::ALL.len());
    assert!(venues.iter().zip(Venue::ALL).all(|(p, v)| *p == DataProvider::Venue(v)));
    assert_eq!(others, DataProvider::OTHERS);
    for (provider, word) in DataProvider::ALL.iter().zip(DataProvider::WORDS) {
        assert_eq!(provider.word(), word);
        assert_eq!(DataProvider::from_word(word), Some(*provider), "every word finds itself");
    }
}

/// `from_word` is exact and case-SENSITIVE, and a word that is neither a venue nor a provider is none:
/// `index` (an old doc example of a free store label), `demo` (the test tape's word until it moved to
/// `synthetic`) and `spot` (a hand-built research store's) included.
#[test]
fn the_word_lookup_is_exact() {
    for word in ["Yahoo", "TARDIS", "yahoo ", "", "index", "demo", "spot", "portfolio", "news"] {
        assert_eq!(DataProvider::from_word(word), None, "{word:?}");
    }
}

/// Every word is lowercase ASCII (it is a folder name) and the three vocabularies never share one, so a
/// stored `venue=` word means one thing: a venue, a provider that is no venue, or a feed.
#[test]
fn the_words_are_lowercase_and_the_vocabularies_are_disjoint() {
    let mut words: Vec<&str> =
        DataProvider::WORDS.iter().chain(Feed::WORDS.iter()).copied().collect();
    for word in &words {
        assert!(
            !word.is_empty()
                && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        );
    }
    let n = words.len();
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), n, "a word is in at most one of Venue, DataProvider's others and Feed");
    for feed in Feed::ALL {
        assert_eq!(DataProvider::from_word(feed.word()), None, "{feed} is no provider");
    }
    for provider in DataProvider::ALL {
        assert_eq!(Feed::from_word(provider.word()), None, "{provider} is no feed");
    }
    // `SeriesOrigin`, the `venue=` word, is the two vocabularies side by side: its words are theirs, in
    // order, each reads back to the ONE arm it came from, and a word of neither is none.
    let origins: Vec<&str> =
        DataProvider::WORDS.iter().chain(Feed::WORDS.iter()).copied().collect();
    assert_eq!(SeriesOrigin::WORDS.as_slice(), origins.as_slice());
    for provider in DataProvider::ALL {
        assert_eq!(SeriesOrigin::from_word(provider.word()), Some(SeriesOrigin::Data(provider)));
        assert_eq!(SeriesOrigin::Data(provider).word(), provider.word());
    }
    for feed in Feed::ALL {
        assert_eq!(SeriesOrigin::from_word(feed.word()), Some(SeriesOrigin::Feed(feed)));
        assert_eq!(SeriesOrigin::Feed(feed).word(), feed.word());
    }
    for word in ["Binance", "index", "demo", "portfolio", "spot", "vike-archive", ""] {
        assert_eq!(SeriesOrigin::from_word(word), None, "{word:?}");
    }
}

/// The kind decides the arm: a text kind is kept under a feed and every other kind under a provider, so
/// a provider's word under `kind=text` (or a feed's under `kind=bar`) is no origin of that kind.
#[test]
fn the_kind_decides_the_origins_arm() {
    for kind in StoreKindId::ALL {
        let text = matches!(kind, StoreKindId::Text | StoreKindId::TextScore);
        for provider in DataProvider::ALL {
            let want = (!text).then_some(SeriesOrigin::Data(provider));
            assert_eq!(SeriesOrigin::of_kind(kind, provider.word()), want, "{kind} {provider}");
        }
        for feed in Feed::ALL {
            let want = text.then_some(SeriesOrigin::Feed(feed));
            assert_eq!(SeriesOrigin::of_kind(kind, feed.word()), want, "{kind} {feed}");
        }
        assert_eq!(SeriesOrigin::of_kind(kind, "portfolio"), None, "{kind}");
    }
    let binance = SeriesOrigin::Data(DataProvider::Venue(Venue::Binance));
    assert_eq!(SeriesOrigin::venue(Venue::Binance), binance);
}

/// An origin crosses as its WORD, the bytes a `String` of it writes in JSON and msgpack, and reads back
/// to its arm; a word of neither vocabulary is refused, naming the known words. `Debug` and `Display`
/// are the word, as `DataProvider`'s.
#[test]
fn every_origin_crosses_as_its_word() {
    let all = DataProvider::ALL
        .into_iter()
        .map(SeriesOrigin::Data)
        .chain(Feed::ALL.into_iter().map(SeriesOrigin::Feed));
    for origin in all {
        let word = origin.word();
        let json = serde_json::to_string(&origin).expect("json");
        assert_eq!(json, serde_json::to_string(word).expect("json"), "{word}: JSON bytes");
        assert_eq!(serde_json::from_str::<SeriesOrigin>(&json).expect("reads back"), origin);
        let packed = rmp_serde::to_vec(&origin).expect("msgpack");
        assert_eq!(packed, rmp_serde::to_vec(word).expect("msgpack"), "{word}: msgpack bytes");
        assert_eq!(rmp_serde::from_slice::<SeriesOrigin>(&packed).expect("reads back"), origin);
        assert_eq!(origin.to_string(), word);
        assert_eq!(format!("{origin:?}"), format!("{word:?}"));
    }
    let unknown = serde_json::from_str::<SeriesOrigin>("\"index\"").expect_err("refused");
    assert!(unknown.to_string().contains("unknown variant `index`"), "{unknown}");
    assert!(unknown.to_string().contains("`synthetic`, `nse`, `news`"), "{unknown}");
}

/// Every origin's wire code, pinned row by row (`SeriesOrigin::code`): a venue's own data is the venue's code, every
/// code is distinct and reads back to its origin, and `0` and an unheld code read as none.
#[test]
fn every_origin_has_its_pinned_code() {
    let pinned: &[(&str, u16)] = &[
        ("yahoo", 0x101),
        ("tardis", 0x102),
        ("databento", 0x103),
        ("sec", 0x104),
        ("synthetic", 0x105),
        ("nse", 0x106),
        ("news", 0x201),
        ("economic_calendar", 0x202),
        ("polymarket_rules", 0x203),
        ("sec_10k", 0x204),
        ("sec_10q", 0x205),
        ("sec_8k", 0x206),
        ("sec_20f", 0x207),
        ("sec_6k", 0x208),
        ("sec_s1", 0x209),
        ("sec_f1", 0x20a),
        ("sec_def14a", 0x20b),
        ("sec_13d", 0x20c),
        ("sec_13g", 0x20d),
    ];
    for (word, code) in pinned {
        let origin = SeriesOrigin::from_word(word).expect("a pinned word is an origin");
        assert_eq!(origin.code(), *code, "{word}");
    }
    for venue in Venue::ALL {
        assert_eq!(SeriesOrigin::venue(venue).code(), u16::from(venue.code()), "{venue}");
    }
    let all: Vec<SeriesOrigin> = DataProvider::ALL
        .into_iter()
        .map(SeriesOrigin::Data)
        .chain(Feed::ALL.into_iter().map(SeriesOrigin::Feed))
        .collect();
    assert_eq!(
        all.len(),
        pinned.len() + Venue::ALL.len(),
        "every origin that is no venue is pinned"
    );
    let mut codes: Vec<u16> = all.iter().map(|origin| origin.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), all.len(), "two origins share a code");
    for origin in all {
        assert_eq!(SeriesOrigin::from_code(origin.code()), Some(origin), "{origin}");
    }
    for code in [0, 0x100, 0x200, 0x1ff, u16::MAX] {
        assert_eq!(SeriesOrigin::from_code(code), None, "{code:#x}");
    }
}

/// The serde is the WORD, the bytes a `String` of it writes in JSON and msgpack, and reads back; a word
/// that is no provider, a wrong case or a number is refused, naming the known words.
#[test]
fn every_provider_crosses_as_its_word() {
    for provider in DataProvider::ALL {
        let word = provider.word();
        let json = serde_json::to_string(&provider).expect("json");
        assert_eq!(json, serde_json::to_string(word).expect("json"), "{word}: JSON bytes");
        assert_eq!(serde_json::from_str::<DataProvider>(&json).expect("reads back"), provider);
        let packed = rmp_serde::to_vec(&provider).expect("msgpack");
        assert_eq!(packed, rmp_serde::to_vec(word).expect("msgpack"), "{word}: msgpack bytes");
        assert_eq!(rmp_serde::from_slice::<DataProvider>(&packed).expect("reads back"), provider);
    }
    let unknown = serde_json::from_str::<DataProvider>("\"Yahoo\"").expect_err("refused");
    assert!(unknown.to_string().contains("unknown variant `Yahoo`"), "{unknown}");
    assert!(
        unknown.to_string().contains("`yahoo`, `tardis`, `databento`, `sec`, `synthetic`, `nse`"),
        "{unknown}"
    );
    assert!(unknown.to_string().contains("one of `binance`"), "{unknown}");
    let packed = rmp_serde::to_vec("index").expect("msgpack");
    assert!(rmp_serde::from_slice::<DataProvider>(&packed).is_err(), "msgpack refuses it too");
    assert!(serde_json::from_str::<DataProvider>("3").is_err(), "a discriminant is no provider");
}

/// `Debug` is the word quoted, `Display` the bare word, as `Venue`'s; one byte, and an absent one costs
/// nothing.
#[test]
fn it_prints_as_its_word_and_is_one_byte() {
    assert_eq!(format!("{:?}", DataProvider::Venue(Venue::Binance)), "\"binance\"");
    assert_eq!(format!("{:?}", Some(DataProvider::Tardis)), "Some(\"tardis\")");
    assert_eq!(DataProvider::Databento.to_string(), "databento");
    assert_eq!(format!("{:>6}|", DataProvider::Sec), "   sec|");
    assert_eq!(size_of::<DataProvider>(), 1);
    assert_eq!(size_of::<Option<DataProvider>>(), 1);
    assert_eq!(size_of::<Feed>(), 1);
}
