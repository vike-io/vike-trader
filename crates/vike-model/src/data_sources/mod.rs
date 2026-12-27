//! Who a stored series came FROM, beside [`crate::Venue`] and never one of its forms (owner,
//! 2026-11-28: "differentiate data provider from venue"). A private module: every name is spelled from
//! the crate root (`vike_model::DataProvider`, `vike_model::Feed`).
//!
//! - `provider.rs` is [`crate::DataProvider`]: who DELIVERED market data. Either a venue delivering its
//!   own (`DataProvider::Venue(Venue::Binance)`) or a provider that is no venue (`yahoo`, `tardis`,
//!   `databento`, `sec`, `synthetic`, generated data with no market behind it, and `nse`, the National Stock Exchange
//!   of India's public daily archive). It is what a market-data series is kept under, the store's `venue=` word.
//! - `feed.rs` is [`crate::Feed`]: TEXT that is neither market data nor a venue (news, the economic
//!   calendar, a prediction market's rules, an SEC filing's sections). It is what a `kind=text` or
//!   `kind=text_score` series is kept under, the same `venue=` folder word.
//! - `origin.rs` is [`crate::SeriesOrigin`]: who a stored series is kept under, the store's `venue=` word,
//!   one of the two above (`Data(DataProvider)` or `Feed(Feed)`) and never a third kind. Which arm a kind
//!   takes is `SeriesOrigin::of_kind`'s: a text kind a feed, every other kind a provider.
//! - `market.rs` is [`crate::Market`]: WHERE a provider's series trades (tardis stores many crypto
//!   exchanges, yahoo many stock exchanges): a bridge venue, a crypto [`crate::Exchange`] no bridge
//!   trades, or a registered exchange by its ISO 10383 [`crate::Mic`]. It is the store's `market=` word,
//!   between `venue=<provider>` and `symbol=`; a venue's own data has none.
//!
//! - `data_rule.rs` is [`crate::DataRule`]: which kinds and which providers' data a connection may NOT read (the
//!   research cloud's rows 9.1 and 9.2), the one decision both hubs call.
//!
//! **The words are the identity; the type lives in memory.** Each crosses every wire and file as its
//! WORD, through the serde `Venue` uses (`crate::venues::word_serde!`), so a field that turns from text
//! into one of these keeps its bytes, and an on-disk folder name never changes. A text door reads a word
//! once, through the EXACT `from_word`, and refuses one that is none.
//!
//! **No conversions.** A `DataProvider` is never usable where a `Venue` is required: there is no `From`
//! either way, no `Deref<Target = str>` and no `Default`. The one way from a provider to a venue is to
//! match its `DataProvider::Venue(v)` arm. The three vocabularies never share a word
//! (`provider_tests.rs`), so a folder word means one thing.

pub(crate) mod data_rule;
pub(crate) mod feed;
pub(crate) mod market;
pub(crate) mod origin;
pub(crate) mod provider;
