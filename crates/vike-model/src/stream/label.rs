//! `StreamLabel` — the CLOSED vocabulary of tick-lane words a feed passes as the `stream` argument of
//! `vike_data::DataClientSink::stream_status` and `vike_data::DataClientSink::data_delay`:
//! `"quotes"`, `"trades"`, `"book"` and `"depth"`. A bar lane's label is its INTERVAL (`"1m"`), so
//! the argument is a [`crate::StreamWord`], whose `Lane` arm holds this type, and [`StreamLabel::from_word`]
//! answers `None` for an interval or any other word.
//!
//! **Why one type.** Before it, the four words were respelled by hand at every producer
//! (the binance family's DOM lane and its bybit, okx and deribit
//! twins, oanda's quotes pump, ibkr's quote and cpapi pumps, ig, polymarket's shard modes) and at every
//! consumer
//! (the datahub broker's routing sink, the market-data hub's sink, the recorder's old `Stream`, the
//! store recorder's `crates/vike-store/src/live_rec.rs`'s `stream_status`), with only
//! literal-against-literal tests between them. A producer that spelled one word differently dropped
//! its gap and stale disclosures SILENTLY: that is the forty-day `depth` blind spot recorded in
//! `crates/vike-store/src/live_rec.rs`'s `stream_status` doc. Now a producer names the word through
//! [`StreamLabel::word`] and a consumer decides each word through an exhaustive `match`, so a new
//! label does not compile until every consumer has decided what it does with it.
//!
//! **Two spellings, two wires, never mixed.**
//! - The WORD ([`StreamLabel::word`]) is a wire and stored string: it rides `crate::StreamStatus`
//!   disclosures as the `stream` argument and lands in logs. `crates/vike-model/src/stream/label_tests.rs`
//!   pins it byte for byte. ⚠ It is NOT the store's `kind=` spelling: a label is the SUBSCRIPTION verb
//!   (`quotes`, `trades`, plural), [`crate::StoreKindId::word`] is the persisted series kind
//!   (`quote`, `trade`, singular); `book` and `depth` happen to coincide, which is how the near-miss
//!   hides. [`StreamLabel::store_kind`] is the map between the two.
//! - The serde TAG is the variant name (`"Quotes"`, `"Trades"`, `"Book"`, `"Depth"`, no `rename_all`):
//!   the tube carries the type itself (`vike_market_stream::wire::StreamWordWire::Lane`,
//!   `StreamDown::Delivery`'s `lane`), and the datahub market-data wire's lane carries the same tags.
//!   Those tags are frozen by `fixtures/stream_wire/` (whose suite,
//!   `crates/vike-market-stream/tests/stream_tag_fixtures.rs`, reads this file for the variants) and
//!   `fixtures/datahub_wire/`, so a renamed variant is a protocol break even where the word did not move.
//!
//! **The derived `Ord` is the declaration order** (`Quotes < Trades < Book < Depth`), the order the
//! datahub broker's lanes and the recorder's subscription set have always had. A map keyed by a label
//! iterates in it.
//!
//! **What this type is not.**
//! - Not a bar vocabulary: an interval never parses here.
//! - Not [`crate::StreamWord`], the SUPERSET a status or delay disclosure names: a label (`StreamWord::Lane`), a
//!   bar interval, or a reserved word (the recorder's `tape-hole`, the tick pump's `ticks`, the strategy link's
//!   `gateway-strat`, the trade link's `gateway-trade`). The core reads a disclosure's word on its tick lane
//!   (`StreamStatusUpdate::stream`) only to
//!   derive the dead-man's SOURCE (`vike_venues::link_deadman::DeadManLinkSource::of`): every word but the two
//!   reserved hub-link words (`gateway-trade`, `gateway-strat`) is the venue's own socket.
//! - Not [`crate::DataLane`], the SUPERSET a subscription is on (a tick lane, or a bar interval):
//!   `DataLane::Tick` holds this type, and `DataLane::label` is the exhaustive map back.
//!
//! **No parallel enum.** The recorder's old `Stream` (a 1:1 copy whose `store_kind` was the only
//! label-to-kind map), the datahub broker's old `Lane`, the tube's `WireLane` and the datahub wire's
//! `MdLane` (whose variant order, and so derived `Ord`, was the reverse) were the same four lanes and
//! are gone: `crates/vike-recorder/src/session.rs`'s `SubscriptionSet`,
//! `crates/vike-datahub/src/feeds/mod.rs`, `crates/vike-market-stream/src/wire.rs` and
//! `crates/vike-datahub-client/src/market.rs` name this type directly.

use serde::{Deserialize, Serialize};

// The label vocabulary, declared ONCE through `word_enum!`'s DEFINING form: the enum, `ALL`, `WORDS`,
// `word`, `from_word` and `parse` all expand from this one table, so a variant added here joins every one
// of them or none. The invocation spells the enum's header and four-space variant lines AT THE LEFT MARGIN
// on purpose: the tube's tag suite (`crates/vike-market-stream/tests/stream_tag_fixtures.rs`) reads the
// variants of this wire enum off the source exactly as it reads `wire.rs`'s, and stops at a `}` in column 0.
vike_utility::word_enum! {
/// A tick-lane `stream` label — see this module's doc for the contract (the word, the serde tag and
/// the derived `Ord`, which is declaration order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StreamLabel {
    /// The L1 quote lane — `DataClient::subscribe_quotes`, delivered through `DataClientSink::quote`.
    Quotes => "quotes",
    /// The trade tape — `DataClient::subscribe_trades`, delivered through `DataClientSink::trade`.
    Trades => "trades",
    /// The LOSSLESS L2 lane — `DataClient::subscribe_book`, delivered through `DataClientSink::book`
    /// and `DataClientSink::book_update`. Recorded as `kind=book`.
    Book => "book",
    /// The CONFLATING L2 lane — `DataClient::subscribe_depth`, delivered through
    /// `DataClientSink::l2_snapshot`. Recorded as `kind=depth`, deliberately NOT `kind=book`.
    Depth => "depth",
}
}

impl StreamLabel {
    /// The store `kind=` partition this lane's rows land in: the persisted series kind (singular),
    /// NOT [`StreamLabel::word`], the subscription word (plural). They differ for quotes and trades,
    /// exactly the near-miss that would make a liveness key silently match nothing. Exhaustive: a new
    /// label does not compile here until it is given a stored kind.
    #[must_use]
    pub const fn store_kind(self) -> crate::StoreKindId {
        match self {
            StreamLabel::Quotes => crate::StoreKindId::Quote,
            StreamLabel::Trades => crate::StoreKindId::Trade,
            StreamLabel::Book => crate::StoreKindId::Book,
            StreamLabel::Depth => crate::StoreKindId::Depth,
        }
    }

    /// The label's stable NUMBER on our own wires between our processes (`vike_hub_protocol::wire_code`), fixed for
    /// good and never handed to another label. Exhaustive.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            StreamLabel::Quotes => 1,
            StreamLabel::Trades => 2,
            StreamLabel::Book => 3,
            StreamLabel::Depth => 4,
        }
    }

    /// The label whose [`StreamLabel::code`] is `code`; `None` for a code no label of this build holds.
    #[must_use]
    pub fn from_code(code: u64) -> Option<StreamLabel> {
        StreamLabel::ALL.iter().copied().find(|label| u64::from(label.code()) == code)
    }
}

#[path = "label_tests.rs"]
#[cfg(test)]
mod label_tests;
