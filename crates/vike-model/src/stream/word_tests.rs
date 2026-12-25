use super::*;

/// The reserved words, byte for byte: wire and core-lane strings (the tube carries `tape-hole` and `ticks`, the core's
/// dead-man reads `gateway-strat` and `gateway-trade`), so changing one changes what a deployed feed tells a deployed
/// sink.
const RESERVED: [(StreamWord, &str); 4] = [
    (StreamWord::TapeHole, "tape-hole"),
    (StreamWord::TickLink, "ticks"),
    (StreamWord::StrategyLink, "gateway-strat"),
    (StreamWord::TradeLink, "gateway-trade"),
];

/// **No word reads as two arms**: a reserved word is no label and no interval, and every word reads back to the
/// value that wrote it.
#[test]
fn every_word_reads_back_to_one_arm() {
    for (word, text) in RESERVED {
        assert_eq!(word.to_string(), text);
        assert_eq!(StreamWord::from_word(text), Some(word));
        assert_eq!(StreamLabel::from_word(text), None, "{text} is a label too");
        assert_eq!(BarInterval::from_word(text), None, "{text} is an interval too");
    }
    for label in StreamLabel::ALL {
        let word = StreamWord::Lane(label);
        assert_eq!(StreamWord::from_word(&word.to_string()), Some(word));
        assert_eq!(StreamWord::from(DataLane::Tick(label)), word);
        assert_eq!(BarInterval::from_word(label.word()), None, "{label:?} is an interval too");
    }
    for text in ["1m", "1M", "60t", "funding"] {
        let interval = BarInterval::from_word(text).expect("an interval word");
        let word = StreamWord::Bars(interval);
        assert_eq!(word.to_string(), text);
        assert_eq!(StreamWord::from_word(text), Some(word));
        assert_eq!(StreamWord::from(DataLane::Bars(interval)), word);
    }
    for text in ["", "gateway", "gateway-trade2", "Gateway-Trade", "01m", "Quotes", "tick"] {
        assert_eq!(StreamWord::from_word(text), None, "{text:?}");
    }
}

/// **The serde is the word**: every arm writes the bytes the `String` of its word wrote, in JSON and msgpack, reads
/// back to itself, and a word no arm reads is refused in both.
#[test]
fn the_serde_is_the_word_and_refuses_any_other() {
    let words =
        RESERVED.iter().map(|&(word, _)| word).chain(StreamLabel::ALL.map(StreamWord::Lane)).chain(
            ["1m", "1h", "1M", "60t", "funding"].map(|text| {
                StreamWord::Bars(BarInterval::from_word(text).expect("an interval word"))
            }),
        );
    for word in words {
        let text = word.to_string();
        assert_eq!(serde_json::to_string(&word).unwrap(), serde_json::to_string(&text).unwrap());
        assert_eq!(rmp_serde::to_vec(&word).unwrap(), rmp_serde::to_vec(&text).unwrap());
        assert_eq!(
            serde_json::from_str::<StreamWord>(&serde_json::to_string(&text).unwrap()).unwrap(),
            word
        );
        assert_eq!(
            rmp_serde::from_slice::<StreamWord>(&rmp_serde::to_vec(&text).unwrap()).unwrap(),
            word
        );
    }
    for text in ["", "gateway-trade2", "Quotes", "01m"] {
        assert!(
            serde_json::from_str::<StreamWord>(&serde_json::to_string(text).unwrap()).is_err(),
            "{text:?}"
        );
        assert!(
            rmp_serde::from_slice::<StreamWord>(&rmp_serde::to_vec(text).unwrap()).is_err(),
            "{text:?}"
        );
    }
}
