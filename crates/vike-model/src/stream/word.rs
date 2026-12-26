//! `StreamWord` — what the `stream` argument of `vike_data::DataClientSink::stream_status` and
//! `vike_data::DataClientSink::data_delay` names, and the `stream` of `vike_execution`'s `StreamStatusUpdate` and
//! `DataDelayUpdate` on the core's tick lane: a tick lane, a bar interval, or one of four reserved words that name no
//! lane of a feed. One typed value, so a producer names the arm and a consumer decides it with an exhaustive `match`,
//! never by comparing text (the core's link dead-man reads its SOURCE off the arm:
//! `vike_venues::link_deadman::DeadManLinkSource::of`).
//!
//! **Its text is its word** ([`StreamWord`]'s `Display`, read back by [`StreamWord::from_word`]): the label's
//! word, the interval's word, or the reserved word. Its serde is that word too (`serialize_str`, the bytes the
//! `String` it replaced wrote, in JSON and msgpack alike), and a word no arm reads is refused, never filed under a
//! stand-in. The tube's `vike_market_stream::wire::StreamWordWire` mirrors it arm for arm and carries it as codes.
//!
//! **No word reads as two arms**: the reserved words are no label and no interval (an interval opens on a
//! digit or is `funding`), which `crates/vike-model/src/stream/word_tests.rs` pins.

use std::fmt;

use vike_marketdata::interval::BarInterval;

use super::label::StreamLabel;
use super::lane::DataLane;

/// A status or delay disclosure's `stream`: see this module's doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamWord {
    /// A tick lane's disclosure (`quotes`, `trades`, `book`, `depth`).
    Lane(StreamLabel),
    /// A bar lane's disclosure: its interval (`1m`).
    Bars(BarInterval),
    /// `tape-hole`: the QUOTE TAPE of this symbol has a hole, because the venue's socket is down; a disclosure
    /// addressed to the recorder alone. `GapStart` opens it and `Live` closes it.
    ///
    /// It is not `Lane(StreamLabel::Quotes)`, because `quotes` reaches a strategy: the strategy lane forwards it
    /// to the tradehub, and a `GapStart` there is the venue's own socket to `vike_core::LinkDeadMan`, which can
    /// cancel the venue's resting orders and HALT it. No holder but the recorder is admitted to it
    /// (`crates/vike-datahub/src/feeds/routing.rs`'s `stream_status`), and it crosses the gatewayhub's wire as
    /// any other word does (`vike_market_stream::wire::StreamWordWire::TapeHole`). A venue that emits it adds nothing
    /// else: `crates/vike-store/src/live_rec.rs`'s `stream_status` stores it in
    /// `vike_data::store::store_kind::QUOTE_HOLES_LANE`.
    TapeHole,
    /// `ticks`: a CEX tick pump's (`spawn_*_market_data`) link disclosure, by the bridge pump through
    /// `vike_bridge_core::depth::disclose_link` onto the core's tick lane, by the gatewayhub's hosted pump onto the
    /// tube (`crates/vike-gatewayhub/src/data/feed_tick.rs`, `vike_market_stream::wire::StreamWordWire::Link`), and
    /// read by the tradehub's book fold (`crates/vike-tradehub/src/feeds/pump_book.rs`).
    ///
    /// ⚠ **NOT reserved for the dead-man**: it is the venue's own socket, so
    /// `vike_venues::link_deadman::DeadManLinkSource::of` answers `Venue` for it. It names WHICH of a venue's
    /// sockets died (this pump, not the DOM lane, whose label is `depth`).
    TickLink,
    /// `gateway-strat`: a strategy-lane feed's link to the datahub's strategy lane went down or came back.
    /// RESERVED, like [`StreamWord::TradeLink`]: no venue lane carries it, which is what lets
    /// `vike_venues::link_deadman::DeadManLinkSource::of` tell the sources apart by it.
    StrategyLink,
    /// `gateway-trade`: an account's trade link to the gatewayhub went down or came back, disclosed per mounted key
    /// onto the core's tick lane (`crates/vike-gatewayhub-client/src/trade/disclosure.rs`'s `TradeLinkSignalCore`).
    /// RESERVED: no feed and no venue lane carries it, and no `DataClientSink` is handed it; it is an arm here so the
    /// core lane's status names its source typed (`vike_venues::link_deadman::DeadManLinkSource::of`).
    TradeLink,
}

impl StreamWord {
    // The reserved words' text, for a wire that carries the word as text (a JSON body of the tube) and for this
    // type's own `Display`, `from_word` and serde: a producer names the variant, never these.
    /// [`StreamWord::TapeHole`]'s word.
    pub const TAPE_HOLE: &'static str = "tape-hole";
    /// [`StreamWord::TickLink`]'s word.
    pub const TICK_LINK: &'static str = "ticks";
    /// [`StreamWord::StrategyLink`]'s word.
    pub const STRATEGY_LINK: &'static str = "gateway-strat";
    /// [`StreamWord::TradeLink`]'s word.
    pub const TRADE_LINK: &'static str = "gateway-trade";

    /// The arm a word names, EXACTLY ([`StreamLabel::from_word`], [`BarInterval::from_word`] or a reserved
    /// word); `None` for any other text.
    #[must_use]
    pub fn from_word(word: &str) -> Option<StreamWord> {
        match word {
            StreamWord::TAPE_HOLE => Some(StreamWord::TapeHole),
            StreamWord::TICK_LINK => Some(StreamWord::TickLink),
            StreamWord::STRATEGY_LINK => Some(StreamWord::StrategyLink),
            StreamWord::TRADE_LINK => Some(StreamWord::TradeLink),
            _ => StreamLabel::from_word(word)
                .map(StreamWord::Lane)
                .or_else(|| BarInterval::from_word(word).map(StreamWord::Bars)),
        }
    }
}

impl From<DataLane> for StreamWord {
    /// The word a lane's disclosures carry: its label, or its interval.
    fn from(lane: DataLane) -> StreamWord {
        match lane {
            DataLane::Tick(label) => StreamWord::Lane(label),
            DataLane::Bars(interval) => StreamWord::Bars(interval),
        }
    }
}

impl fmt::Display for StreamWord {
    /// The word: what [`StreamWord::from_word`] reads back to this value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamWord::Lane(label) => f.write_str(label.word()),
            StreamWord::Bars(interval) => f.write_str(interval.word().as_str()),
            StreamWord::TapeHole => f.write_str(StreamWord::TAPE_HOLE),
            StreamWord::TickLink => f.write_str(StreamWord::TICK_LINK),
            StreamWord::StrategyLink => f.write_str(StreamWord::STRATEGY_LINK),
            StreamWord::TradeLink => f.write_str(StreamWord::TRADE_LINK),
        }
    }
}

impl serde::Serialize for StreamWord {
    /// The word, as the `String` it replaced wrote it.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for StreamWord {
    /// Exactly a word [`StreamWord::from_word`] reads, from a string or msgpack bytes; any other text is refused.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<StreamWord, D::Error> {
        struct Word;
        impl serde::de::Visitor<'_> for Word {
            type Value = StreamWord;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a stream's word: a tick lane's label, a bar interval or a reserved word",
                )
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<StreamWord, E> {
                StreamWord::from_word(word)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(word), &self))
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<StreamWord, E> {
                let word = std::str::from_utf8(bytes)
                    .map_err(|_| E::invalid_value(serde::de::Unexpected::Bytes(bytes), &self))?;
                self.visit_str(word)
            }
        }
        deserializer.deserialize_str(Word)
    }
}

#[path = "word_tests.rs"]
#[cfg(test)]
mod word_tests;
