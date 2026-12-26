use super::*;
use std::hash::{Hash, Hasher};

/// A key is two words, and an `Option` of one costs nothing more (the fold's maps and the dense valuation table
/// hold them by value).
#[test]
fn a_key_is_sixteen_bytes_and_so_is_an_option_of_one() {
    assert_eq!(std::mem::size_of::<InstrumentKey>(), 16);
    assert_eq!(std::mem::size_of::<Option<InstrumentKey>>(), 16);
}

/// What a key hashes: the venue's one byte, then the symbol's stored hash (one `u64`), never a text.
#[test]
fn a_key_hashes_its_venues_byte_and_its_symbols_stored_hash() {
    #[derive(Default)]
    struct Written(Vec<u64>);
    impl Hasher for Written {
        fn write(&mut self, _: &[u8]) {
            panic!("a key hashes no bytes");
        }
        fn write_u8(&mut self, byte: u8) {
            self.0.push(u64::from(byte));
        }
        fn write_u64(&mut self, word: u64) {
            self.0.push(word);
        }
        fn finish(&self) -> u64 {
            0
        }
    }
    let key = InstrumentKey::new(Venue::Bybit, "BTCUSDT");
    let mut written = Written::default();
    key.hash(&mut written);
    let mut symbol = Written::default();
    key.symbol.hash(&mut symbol);
    assert_eq!(written.0, [Venue::Bybit as u64, symbol.0[0]]);
}

/// Two keys are equal exactly when both halves are; the text door names the handle a literal holds.
#[test]
fn a_key_is_equal_by_its_venue_and_its_symbol() {
    let key = InstrumentKey::new(Venue::Sim, "BTCUSDT");
    assert_eq!(key, InstrumentKey { venue: Venue::Sim, symbol: Symbol::new("BTCUSDT") });
    assert_ne!(key, InstrumentKey::new(Venue::Binance, "BTCUSDT"));
    assert_ne!(key, InstrumentKey::new(Venue::Sim, "ETHUSDT"));
    assert_eq!(format!("{key:?}"), r#"InstrumentKey { venue: "sim", symbol: "BTCUSDT" }"#);
}

/// A feed is its instrument and its network: the same instrument on two networks is two feeds, each hashed as its
/// key's two words and the network's one byte, never a text.
#[test]
fn a_feed_is_its_instrument_and_its_network() {
    #[derive(Default)]
    struct Written(Vec<u64>);
    impl Hasher for Written {
        fn write(&mut self, _: &[u8]) {
            panic!("a feed hashes no bytes");
        }
        fn write_u8(&mut self, byte: u8) {
            self.0.push(u64::from(byte));
        }
        fn write_u64(&mut self, word: u64) {
            self.0.push(word);
        }
        fn finish(&self) -> u64 {
            0
        }
    }
    let main = FeedKey {
        instrument: InstrumentKey::new(Venue::Hyperliquid, "BTC"),
        network: VenueNetwork::Mainnet,
    };
    let test = FeedKey { network: VenueNetwork::Testnet, ..main };
    assert_ne!(main, test);
    assert_eq!(main, FeedKey { instrument: InstrumentKey::new(Venue::Hyperliquid, "BTC"), ..main });
    let mut written = Written::default();
    test.hash(&mut written);
    assert_eq!(written.0.len(), 3);
    assert_eq!(written.0[2], VenueNetwork::Testnet as u64);
}

/// A series key is its instrument's two words and the interval's 8 bytes, and it hashes three words: the venue's byte,
/// the symbol's stored hash and the interval's one `u64`, never a text.
#[test]
fn a_series_key_is_24_bytes_and_hashes_three_words() {
    #[derive(Default)]
    struct Written(Vec<u64>);
    impl Hasher for Written {
        fn write(&mut self, _: &[u8]) {
            panic!("a series key hashes no bytes");
        }
        fn write_u8(&mut self, byte: u8) {
            self.0.push(u64::from(byte));
        }
        fn write_u64(&mut self, word: u64) {
            self.0.push(word);
        }
        fn finish(&self) -> u64 {
            0
        }
    }
    assert_eq!(std::mem::size_of::<SeriesKey>(), 24);
    let key = SeriesKey::from_words("bybit", "BTCUSDT", "5m").expect("roster words");
    let mut written = Written::default();
    key.hash(&mut written);
    assert_eq!(written.0.len(), 3);
    // every interval of the grammar writes its own word
    let words = ["1m", "60s", "60m", "1h", "1w", "1M", "60t", "1t", "funding"];
    let mut hashed: Vec<u64> = Vec::new();
    for word in words {
        let mut one = Written::default();
        BarInterval::from_word(word).expect("an interval").hash(&mut one);
        assert_eq!(one.0.len(), 1, "{word}");
        assert!(!hashed.contains(&one.0[0]), "{word} hashes as another interval");
        hashed.push(one.0[0]);
    }
}

/// `SeriesKey::from_words` types a roster venue's words and refuses any other venue word by its variant (an id a
/// person can look up), whose text names every word the build knows; the exact case only, as `Venue::from_word`
/// reads. An interval word no `BarInterval` reads is refused by its own variant.
#[test]
fn from_words_refuses_a_venue_or_an_interval_this_build_does_not_know() {
    assert_eq!(
        SeriesKey::from_words("bybit", "BTCUSDT", "5m"),
        Ok(SeriesKey {
            instrument: InstrumentKey::new(Venue::Bybit, "BTCUSDT"),
            interval: BarInterval::from_word("5m").expect("an interval"),
        })
    );
    for word in ["paper", "Binance", ""] {
        let refused =
            SeriesKey::from_words(word, "BTCUSDT", "1m").expect_err("no venue of that word");
        assert_eq!(refused.id(), RefusalSeriesKeyId::UnknownVenue, "{word:?}");
        let RefusalSeriesKey::UnknownVenue { venue, known, .. } = &refused else {
            panic!("{refused:?} is no unknown venue");
        };
        assert_eq!(venue, word);
        assert!(Venue::WORDS.iter().all(|w| known.split(", ").any(|k| k == *w)), "{refused}");
    }
    for word in ["01m", "1H", "60", ""] {
        let refused =
            SeriesKey::from_words("bybit", "BTCUSDT", word).expect_err("no interval of that word");
        assert_eq!(refused.id(), RefusalSeriesKeyId::UnknownInterval, "{word:?}");
        assert!(refused.to_string().contains(&format!("`bybit:BTCUSDT:{word}`")), "{refused}");
    }
}
