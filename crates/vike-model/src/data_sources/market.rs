//! [`Market`]: where an instrument of a stored series TRADES, and its two arms that are no venue,
//! [`Exchange`] and [`Mic`]. Its module doc is `crates/vike-model/src/data_sources/mod.rs`'s.

use crate::Venue;

vike_utility::word_enum! {
    /// A crypto exchange no bridge trades, that a data provider serves (tardis' `coinbase`, `kraken`): its
    /// series are stored and backtestable, never tradable (owner, 2026-11-28). A CLOSED list, one row per
    /// exchange, grown by one row when a user needs one; its word is the identity. A word is in at most one
    /// of [`Venue`] and this list: when a bridge lands for one, its row moves to `Venue` and the stored word
    /// does not change. Serde, `Debug` and `Display` are its word.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Exchange {
        /// Coinbase Exchange.
        Coinbase => "coinbase",
        /// Kraken (spot).
        Kraken => "kraken",
        /// BitMEX.
        Bitmex => "bitmex",
        /// Bitfinex.
        Bitfinex => "bitfinex",
        /// Bitstamp.
        Bitstamp => "bitstamp",
        /// Gemini.
        Gemini => "gemini",
        /// KuCoin.
        Kucoin => "kucoin",
        /// Huobi (HTX).
        Huobi => "huobi",
        /// Gate.io.
        Gateio => "gateio",
        /// Bitget.
        Bitget => "bitget",
        /// Phemex.
        Phemex => "phemex",
        /// Crypto.com Exchange.
        Cryptocom => "cryptocom",
        /// Upbit.
        Upbit => "upbit",
        /// bitFlyer.
        Bitflyer => "bitflyer",
        /// Poloniex.
        Poloniex => "poloniex",
        /// OKCoin.
        Okcoin => "okcoin",
        /// WOO X.
        Woox => "woox",
        /// AscendEX.
        Ascendex => "ascendex",
        /// Delta Exchange.
        Delta => "delta",
        /// dYdX.
        Dydx => "dydx",
    }
}

crate::venues::word_serde!(Exchange, "an exchange's word", Exchange::WORDS);

/// A registered exchange by its ISO 10383 Market Identifier Code (`XNAS`, `XNYS`, `XLON`, `GLBX`,
/// `OPRA`): four characters, each `A`-`Z` or `0`-`9`. Checked by FORMAT at the door, never against the
/// registry (about 2,500 codes, revised monthly): a provider's own exchange words reach one through
/// that provider's closed table, so a person never types one by hand. No `Deref<Target = str>`; the
/// word is [`Mic::word`]. Serde, `Debug` and `Display` are its word.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mic([u8; 4]);

impl Mic {
    /// What a refusal of a word that is no MIC names.
    pub const FORMAT: [&'static str; 1] = ["four characters, each A-Z or 0-9 (an ISO 10383 MIC)"];

    /// The MIC `word` spells, or `None` for a word that is not four characters of `A`-`Z` and `0`-`9`
    /// (a lower case included: a stored word is read back as it was written, never repaired).
    #[must_use]
    pub const fn from_word(word: &str) -> Option<Mic> {
        let b = word.as_bytes();
        if b.len() != 4 {
            return None;
        }
        let mut i = 0;
        while i < 4 {
            if !(b[i].is_ascii_uppercase() || b[i].is_ascii_digit()) {
                return None;
            }
            i += 1;
        }
        Some(Mic([b[0], b[1], b[2], b[3]]))
    }

    /// The four characters.
    #[must_use]
    pub fn word(&self) -> &str {
        // ASCII by construction (`from_word` is the one way in), so the fallback is never taken.
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}

crate::venues::word_serde!(Mic, "an ISO 10383 MIC", Mic::FORMAT);

/// WHERE the instrument of a stored series trades, beside the [`crate::DataProvider`] that delivered it:
/// tardis stores the history of many crypto exchanges, yahoo that of many stock exchanges (owner,
/// 2026-11-28). The store's `market=` folder word, between `venue=<provider>` and `symbol=`; a venue's
/// own data has none, its market being the provider. Serde, `Debug` and `Display` are its WORD.
///
/// ⚠ The arms do not convert: no `From<Market> for Venue`, no `From<DataProvider> for Market`.
/// [`Market::venue`] is the one explicit read. `Ord` is the WORD's order, the order a store listing
/// sorts its text in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Market {
    /// A market a bridge trades (tardis' `binance-futures` is `Venue(Venue::Binance)`): a venue with a
    /// bridge, never `user` or `sim`.
    Venue(Venue),
    /// A crypto exchange no bridge trades, that a provider serves.
    Exchange(Exchange),
    /// A registered exchange, by its ISO 10383 code.
    Mic(Mic),
}

/// How many venues have a bridge: the venue arm's words.
const BRIDGES: usize = crate::VENUES.len();
/// How many words a refusal of a market names: the bridge venues, the exchanges, and the MIC format.
const NAMED: usize = BRIDGES + Exchange::WORDS.len() + Mic::FORMAT.len();

impl Market {
    /// What a refusal of a word that is no market names: every bridge venue's word, every exchange's,
    /// then the MIC format.
    pub const WORDS: [&'static str; NAMED] = {
        let mut words = [""; NAMED];
        let mut i = 0;
        while i < BRIDGES {
            words[i] = crate::VENUES[i];
            i += 1;
        }
        let mut j = 0;
        while j < Exchange::WORDS.len() {
            words[i + j] = Exchange::WORDS[j];
            j += 1;
        }
        words[NAMED - 1] = Mic::FORMAT[0];
        words
    };

    /// The one word of this market: the venue's, the exchange's, or the MIC's four characters.
    #[must_use]
    pub fn word(&self) -> &str {
        match self {
            Market::Venue(venue) => venue.word(),
            Market::Exchange(exchange) => exchange.word(),
            Market::Mic(mic) => mic.word(),
        }
    }

    /// The EXACT inverse of [`Self::word`]: a bridge venue's word, an exchange's, or a MIC; `None` for
    /// any other word (`user`, `sim`, a wrong case, a provider's own word such as `binance-futures`).
    #[must_use]
    pub fn from_word(word: &str) -> Option<Market> {
        if let Some(venue) = Venue::from_word(word).filter(|v| v.has_bridge()) {
            return Some(Market::Venue(venue));
        }
        if let Some(exchange) = Exchange::from_word(word) {
            return Some(Market::Exchange(exchange));
        }
        Mic::from_word(word).map(Market::Mic)
    }

    /// The venue a bridge trades this market on, if it is one: where a backtest of a provider's data
    /// finds the market's own tables. The one way from a market to a venue.
    #[must_use]
    pub const fn venue(self) -> Option<Venue> {
        match self {
            Market::Venue(venue) => Some(venue),
            Market::Exchange(_) | Market::Mic(_) => None,
        }
    }
}

impl PartialOrd for Market {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Market {
    /// By word: the vocabularies share no word, so two markets of one word are one market.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.word().cmp(other.word())
    }
}

crate::venues::word_serde!(Market, "a market's word", Market::WORDS);

#[path = "market_tests.rs"]
#[cfg(test)]
mod market_tests;
