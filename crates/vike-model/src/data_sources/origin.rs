//! [`SeriesOrigin`]: who a stored series is kept under, the store's `venue=` word. Its module doc is
//! `crates/vike-model/src/data_sources/mod.rs`'s.

use crate::{DataProvider, Feed, StoreKindId, Venue};

/// Who a stored series is kept under, the store's `venue=` folder word: a provider of market data (a
/// venue's own, or one that is no venue) or a feed of text. Never a third kind: a `venue=` word that is
/// neither is no series this build can address.
///
/// Its word is the provider's or the feed's, byte-identical to the text it replaces; serde, `Debug` and
/// `Display` are that word. The two vocabularies share no word (`provider_tests.rs`), so a word reads
/// back to one arm. Which arm a KIND takes is [`SeriesOrigin::of_kind`]'s.
///
/// ⚠ No `Ord` (as [`DataProvider`] has none) and no `Default`: a list sorts by the word.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeriesOrigin {
    /// A series of market data, kept under its provider.
    Data(DataProvider),
    /// A series of text, kept under its feed.
    Feed(Feed),
}

/// How many origin words there are: every provider's, then every feed's.
const COUNT: usize = DataProvider::ALL.len() + Feed::ALL.len();

impl SeriesOrigin {
    /// A venue's own data.
    #[must_use]
    pub const fn venue(venue: Venue) -> SeriesOrigin {
        SeriesOrigin::Data(DataProvider::Venue(venue))
    }

    /// The `venue=` word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            SeriesOrigin::Data(provider) => provider.word(),
            SeriesOrigin::Feed(feed) => feed.word(),
        }
    }

    /// The EXACT inverse of [`Self::word`]: a provider's word or a feed's, `None` for any other (a wrong
    /// case included). It does not check the kind; [`Self::of_kind`] does.
    #[must_use]
    pub fn from_word(word: &str) -> Option<SeriesOrigin> {
        DataProvider::from_word(word)
            .map(SeriesOrigin::Data)
            .or_else(|| Feed::from_word(word).map(SeriesOrigin::Feed))
    }

    /// The origin a series of `kind` is kept under when its `venue=` word is `word`: a TEXT kind takes a
    /// feed, every other kind a provider. `None` when the word is not of the arm the kind takes. EXHAUSTIVE,
    /// with no default arm: a new kind does not compile here until its author decides.
    #[must_use]
    pub fn of_kind(kind: StoreKindId, word: &str) -> Option<SeriesOrigin> {
        match kind {
            StoreKindId::Text | StoreKindId::TextScore => {
                Feed::from_word(word).map(SeriesOrigin::Feed)
            }
            StoreKindId::Bar
            | StoreKindId::Book
            | StoreKindId::Chain
            | StoreKindId::Cohort
            | StoreKindId::Depth
            | StoreKindId::Equity
            | StoreKindId::ExecFill
            | StoreKindId::ExecForecast
            | StoreKindId::ExecFunding
            | StoreKindId::ExecOrder
            | StoreKindId::FinancialFact
            | StoreKindId::InstitutionalHolding
            | StoreKindId::OptionTrade
            | StoreKindId::PerpMetrics
            | StoreKindId::Properties
            | StoreKindId::Quote
            | StoreKindId::Trade => DataProvider::from_word(word).map(SeriesOrigin::Data),
        }
    }

    /// The origin's STABLE number on our own wires between our processes (`vike_hub_protocol::wire_code`): a venue's
    /// own data is that venue's [`Venue::code`] (1 to 255), a provider that is no venue is `0x100 +` its row, a feed
    /// `0x200 +` its row. Fixed for good, never handed to another origin; `0` is none. Exhaustive, so a new provider
    /// or feed does not compile here until it is given the next unused number. Pinned, every row, by
    /// `provider_tests.rs`'s `every_origin_has_its_pinned_code`.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            SeriesOrigin::Data(DataProvider::Venue(venue)) => venue.code() as u16,
            SeriesOrigin::Data(DataProvider::Yahoo) => 0x101,
            SeriesOrigin::Data(DataProvider::Tardis) => 0x102,
            SeriesOrigin::Data(DataProvider::Databento) => 0x103,
            SeriesOrigin::Data(DataProvider::Sec) => 0x104,
            SeriesOrigin::Data(DataProvider::Synthetic) => 0x105,
            SeriesOrigin::Data(DataProvider::Nse) => 0x106,
            SeriesOrigin::Feed(Feed::News) => 0x201,
            SeriesOrigin::Feed(Feed::EconomicCalendar) => 0x202,
            SeriesOrigin::Feed(Feed::PolymarketRules) => 0x203,
            SeriesOrigin::Feed(Feed::Sec10k) => 0x204,
            SeriesOrigin::Feed(Feed::Sec10q) => 0x205,
            SeriesOrigin::Feed(Feed::Sec8k) => 0x206,
            SeriesOrigin::Feed(Feed::Sec20f) => 0x207,
            SeriesOrigin::Feed(Feed::Sec6k) => 0x208,
            SeriesOrigin::Feed(Feed::SecS1) => 0x209,
            SeriesOrigin::Feed(Feed::SecF1) => 0x20a,
            SeriesOrigin::Feed(Feed::SecDef14a) => 0x20b,
            SeriesOrigin::Feed(Feed::Sec13d) => 0x20c,
            SeriesOrigin::Feed(Feed::Sec13g) => 0x20d,
        }
    }

    /// The origin whose [`Self::code`] is `code`, `None` for a code no origin of this build holds (a newer build's,
    /// or `0`): a reader refuses it, never guesses.
    #[must_use]
    pub fn from_code(code: u16) -> Option<SeriesOrigin> {
        DataProvider::ALL
            .into_iter()
            .map(SeriesOrigin::Data)
            .chain(Feed::ALL.into_iter().map(SeriesOrigin::Feed))
            .find(|origin| code != 0 && origin.code() == code)
    }

    /// Every origin's word: [`DataProvider::WORDS`], then [`Feed::WORDS`]. The words a refusal names.
    pub const WORDS: [&'static str; COUNT] = {
        let mut words = [""; COUNT];
        let mut i = 0;
        while i < DataProvider::WORDS.len() {
            words[i] = DataProvider::WORDS[i];
            i += 1;
        }
        let mut j = 0;
        while j < Feed::WORDS.len() {
            words[i + j] = Feed::WORDS[j];
            j += 1;
        }
        words
    };
}

crate::venues::word_serde!(SeriesOrigin, "a data provider's or a feed's word", SeriesOrigin::WORDS);
