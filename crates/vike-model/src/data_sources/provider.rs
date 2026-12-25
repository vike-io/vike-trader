//! [`DataProvider`]: who delivered a series of market data. Its module doc is
//! `crates/vike-model/src/data_sources/mod.rs`'s.

use crate::Venue;

/// Declare the providers that are no venue ONCE: the enum's arms, their words and the roster are expanded
/// from the same rows.
macro_rules! data_providers {
    ($($provider:ident => $word:literal,)+) => {
        /// Who DELIVERED a series of market data: a venue delivering its own (`Venue(Venue::Binance)`,
        /// the word `binance`), or a provider that is no venue. Its word is the store's `venue=` folder
        /// word, byte-identical to the text it replaces; serde, `Debug` and `Display` are that word.
        ///
        /// ⚠ It is not a [`Venue`] and does not convert into one: a caller that needs the venue matches
        /// the `Venue(v)` arm. No `Ord` (as `Venue` has none) and no `Default` (no provider is an honest
        /// default).
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub enum DataProvider {
            /// A venue delivering its own data (its candles, its trade tape, its book).
            Venue(Venue),
            $(
                #[doc = concat!("`", $word, "`: a provider of market data that is no venue.")]
                $provider,
            )+
        }

        impl DataProvider {
            /// The providers that are no venue, in their declaration order.
            pub const OTHERS: [DataProvider; [$($word),+].len()] = [$(DataProvider::$provider,)+];

            /// The one word of this provider: the venue's word, or the provider's own.
            #[must_use]
            pub const fn word(self) -> &'static str {
                match self {
                    DataProvider::Venue(venue) => venue.word(),
                    $(DataProvider::$provider => $word,)+
                }
            }

            /// The EXACT inverse of [`Self::word`]: a venue's word is that venue's own data, a provider's
            /// word that provider; `None` for any other word, a wrong case included (a stored or wire word
            /// is read back as it was written, never repaired).
            #[must_use]
            pub fn from_word(word: &str) -> Option<DataProvider> {
                if let Some(venue) = Venue::from_word(word) {
                    return Some(DataProvider::Venue(venue));
                }
                match word {
                    $($word => Some(DataProvider::$provider),)+
                    _ => None,
                }
            }
        }
    };
}

data_providers! {
    Yahoo => "yahoo",
    Tardis => "tardis",
    Databento => "databento",
    Sec => "sec",
    // Generated data, no market behind it: a study's or a test's synthetic store (`vike_data::HistoryStoreSynthetic`)
    // and the test tape a suite seeds a store with (`vike_data::demo`, behind `test-support`).
    Synthetic => "synthetic",
    // The National Stock Exchange of India's public daily archive (the cash market's bhavcopy): a data provider
    // that is no venue, no bridge and no order path. ⚠ Row 6, so its wire code is `0x106` (`SeriesOrigin::code`).
    Nse => "nse",
}

/// How many providers there are: every venue, then [`DataProvider::OTHERS`].
const COUNT: usize = Venue::ALL.len() + DataProvider::OTHERS.len();

impl DataProvider {
    /// Every provider: each venue's own data in [`Venue::ALL`]'s order, then [`Self::OTHERS`].
    pub const ALL: [DataProvider; COUNT] = {
        let mut all = [DataProvider::Yahoo; COUNT];
        let mut i = 0;
        while i < Venue::ALL.len() {
            all[i] = DataProvider::Venue(Venue::ALL[i]);
            i += 1;
        }
        let mut j = 0;
        while j < DataProvider::OTHERS.len() {
            all[i + j] = DataProvider::OTHERS[j];
            j += 1;
        }
        all
    };

    /// Every provider's word, in [`Self::ALL`]'s order: the words a refusal names.
    pub const WORDS: [&'static str; COUNT] = {
        let mut words = [""; COUNT];
        let mut i = 0;
        while i < COUNT {
            words[i] = DataProvider::ALL[i].word();
            i += 1;
        }
        words
    };
}

crate::venues::word_serde!(DataProvider, "a data provider's word", DataProvider::WORDS);

#[path = "provider_tests.rs"]
#[cfg(test)]
mod provider_tests;
