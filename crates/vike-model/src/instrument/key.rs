//! **One instrument as one typed key** ([`InstrumentKey`]): the venue it trades on and its symbol, a [`Venue`] and an
//! interned [`Symbol`], 16 bytes and `Copy`. What the execution fold keys a position, a mark and a price cell by.
//!
//! - **Equal** by a byte compare of the venues and a compare of the symbols' handles (a pointer first), **hashed** by
//!   the venue's one byte and the symbol's stored hash: no text is read either way.
//! - **In memory only: no serde.** A row that persists or crosses a wire keeps its own `venue` and `symbol` (a
//!   snapshot DTO writes its flat tuples, `["sim","BTCUSDT","LONG"]`), so no journal, snapshot or wire byte depends
//!   on this type.
//! - **Text becomes a key once, at its door** ([`InstrumentKey::new`]: the venue already typed, the symbol interned
//!   there); a caller holding the handles writes the struct literal.
//!
//! [`FeedKey`] is one instrument's FEED: the instrument and the venue network its prices come from. Only a data
//! daemon's consumer maps need it (a strategy on Hyperliquid's test network hears that network's prices, never the
//! main one's); the core, the journal and the strategy boundary never see a network, so [`InstrumentKey`] does not
//! grow one.
//!
//! [`SeriesKey`] is one BAR SERIES: the instrument and its [`BarInterval`], 24 bytes and `Copy`, equal and hashed as
//! its parts are (the interval as one `u64`), no text read. In memory only, no serde: a row that carries a series
//! keeps its three words as three fields and offers `key()`. Its words cross into it once, at their door
//! ([`SeriesKey::from_words`]), and a word that names nothing is refused there ([`RefusalSeriesKey`]), never filed
//! under a stand-in.

use crate::{Venue, VenueNetwork};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;

/// One instrument: its venue and its interned symbol (the module doc).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct InstrumentKey {
    pub venue: Venue,
    pub symbol: Symbol,
}

impl InstrumentKey {
    /// The key of `venue`'s `symbol` named as TEXT, the symbol interned here (`Symbol::new`): a text door's one
    /// conversion (the CLI, the read model, a test). A caller holding the handle writes the literal instead.
    #[must_use]
    pub fn new(venue: Venue, symbol: &str) -> Self {
        InstrumentKey { venue, symbol: Symbol::new(symbol) }
    }
}

/// One instrument's feed: the instrument and the network of its venue the prices come from ([`VenueNetwork::Mainnet`]
/// for every venue that has no other). Equal and hashed as its two parts are, no text read; in memory only, no serde,
/// like [`InstrumentKey`] (the module doc).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FeedKey {
    pub instrument: InstrumentKey,
    pub network: VenueNetwork,
}

/// One bar series: its instrument and its interval (the module doc). `60m` and `1h` are two series, and `1w` or `1M`
/// has no width at all (`BarInterval::step_ms`), so a series is keyed by its interval, never by a width.
///
/// A user's LANE (decision 0272; a strategy input's `LANE:VENUE:SYMBOL:INTERVAL`) is the venue's series with the lane
/// leading its symbol (`user-mine:USDT-USD`): a name no venue feed carries, so no mount hears it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SeriesKey {
    pub instrument: InstrumentKey,
    pub interval: BarInterval,
}

impl SeriesKey {
    /// **The series the TEXT `(venue, symbol, interval)` names**: the one door a series' words cross into a key, at
    /// the boundary where they arrive (a feed's sink, the history stepper's caller, a host's input key). The symbol
    /// is interned here.
    ///
    /// # Errors
    /// A venue word this build does not know ([`RefusalSeriesKey::UnknownVenue`]) or an interval word that is no
    /// [`BarInterval`] ([`RefusalSeriesKey::UnknownInterval`]), refused where it entered.
    pub fn from_words(
        venue: &str,
        symbol: &str,
        interval: &str,
    ) -> Result<SeriesKey, RefusalSeriesKey> {
        let Some(typed) = Venue::from_word(venue) else {
            return Err(RefusalSeriesKey::UnknownVenue {
                venue: venue.to_owned(),
                symbol: symbol.to_owned(),
                interval: interval.to_owned(),
                known: Venue::WORDS.join(", "),
            });
        };
        let Some(bars) = BarInterval::from_word(interval) else {
            return Err(RefusalSeriesKey::UnknownInterval {
                venue: venue.to_owned(),
                symbol: symbol.to_owned(),
                interval: interval.to_owned(),
            });
        };
        Ok(SeriesKey { instrument: InstrumentKey::new(typed, symbol), interval: bars })
    }
}

vike_errors::error_enum! {
    /// Why a bar series' words cannot be typed into a [`SeriesKey`] where they enter ([`SeriesKey::from_words`]: a
    /// feed's sink, a strategy input's key, the bar keeper's series): nothing is filed under a stand-in.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalSeriesKey with ids RefusalSeriesKeyId {
        /// The venue word is no venue this build knows; `known` is every word it does, joined.
        UnknownVenue { venue: String, symbol: String, interval: String, known: String }
            => "bars.series.unknown_venue":
            "the bar series `{venue}:{symbol}:{interval}` names the venue `{venue}`, which this build does not know \
             (one of {known})",
        /// The interval word is no bar interval (`vike_marketdata::interval::BarInterval::from_word`).
        UnknownInterval { venue: String, symbol: String, interval: String }
            => "bars.series.unknown_interval":
            "the bar series `{venue}:{symbol}:{interval}` names the interval `{interval}`, which is no bar interval \
             (a count with no leading zero then one of `s m h d w M t`, or `funding`)",
    }
}

#[path = "key_tests.rs"]
#[cfg(test)]
mod key_tests;
