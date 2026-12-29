//! [`DataRule`]: which stored KINDS and which PROVIDERS' data a connection may not read (the research cloud's rows 9.1
//! and 9.2). Its module doc is this one; every name is spelled from the crate root (`vike_model::DataRule`).
//!
//! **One decision, two callers.** [`DataRule::admits`] is the whole judgement: the backtesthub calls it in front of
//! its store, per connection, and the datahub in its connection loop, per request. Each only NAMES what a read touches
//! (a kind and the provider it is kept under); neither decides. It lives here, below both hubs and below the settings
//! loader that refuses a bad row, for the reason [`crate::StoreKindId::plane`] does.
//!
//! **What closes is a settings row, never a constant**: `config.backtester_closed_data`, a comma list of
//! [`crate::StoreKindId`] words (`exec_fill`) and [`crate::DataProvider`] words (`databento`), read once by
//! [`DataRule::parse`] at the row's write and at its load. No row closes nothing: an own install reads everything, as
//! before the rule. A feed word is no provider (`crates/vike-model/src/data_sources/mod.rs`'s three vocabularies): a
//! text kind is closed by its kind word.
//!
//! **A refused read is a refusal, never an empty answer**: [`RefusalDataRule`], an id a client decides on, so "this
//! connection may not read it" never looks like "there is no such data".

use crate::{DataProvider, SeriesOrigin, StoreKindId};

/// What one connection may not read: kinds closed whatever their provider, and providers closed whatever the kind.
/// [`Default`] closes nothing (an own install, and every role the box's row does not reach).
///
/// Held in ONE order (each list in its vocabulary's `ALL` order, no repeat), so two rules from the same words are
/// equal however the row spelled them, and [`Display`](std::fmt::Display) writes the row back in that order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataRule {
    kinds: Vec<StoreKindId>,
    providers: Vec<DataProvider>,
}

impl DataRule {
    /// **Read a row**: a comma list of kind and provider words, each trimmed and EXACT (`from_word`: one spelling).
    /// `None` for a row with a word that is neither, or a blank word (`exec_fill,,alpaca`): the loader refuses it
    /// naming [`Self::words`], at the write and at the load.
    #[must_use]
    pub fn parse(row: &str) -> Option<DataRule> {
        let (mut kinds, mut providers) = (Vec::new(), Vec::new());
        for word in row.split(',').map(str::trim) {
            if let Some(kind) = StoreKindId::from_word(word) {
                kinds.push(kind);
            } else {
                providers.push(DataProvider::from_word(word)?);
            }
        }
        Some(DataRule {
            kinds: StoreKindId::ALL.into_iter().filter(|kind| kinds.contains(kind)).collect(),
            providers: DataProvider::ALL.into_iter().filter(|p| providers.contains(p)).collect(),
        })
    }

    /// Every word a row may hold: the kinds', then the providers'. What a refused row is told.
    #[must_use]
    pub fn words() -> String {
        let words: Vec<&str> = StoreKindId::WORDS.into_iter().chain(DataProvider::WORDS).collect();
        words.join(", ")
    }

    /// Whether this rule closes nothing (no row, or a role it does not reach): a caller skips its wrapping.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.kinds.is_empty() && self.providers.is_empty()
    }

    /// **THE decision**: whether a read of `kind` kept under `origin` is admitted. A closed kind is refused whatever
    /// its provider; a closed provider whatever the kind and whatever MARKET of it is read (a provider's market is
    /// still its data). `origin` `None` is a read naming no provider (a listing across every venue): only its kind
    /// is judged, as a feed's origin is (a feed is no provider).
    pub fn admits(
        &self,
        kind: StoreKindId,
        origin: Option<SeriesOrigin>,
    ) -> Result<(), RefusalDataRule> {
        if self.kinds.contains(&kind) {
            return Err(RefusalDataRule::KindClosed { kind });
        }
        match origin {
            Some(SeriesOrigin::Data(provider)) if self.providers.contains(&provider) => {
                Err(RefusalDataRule::ProviderClosed { provider, kind })
            }
            _ => Ok(()),
        }
    }
}

/// The row as the loader shows it: the words, in the one order, comma-joined (no space).
impl std::fmt::Display for DataRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kinds = self.kinds.iter().map(|kind| kind.word());
        let words: Vec<&str> = kinds.chain(self.providers.iter().map(|p| p.word())).collect();
        f.write_str(&words.join(","))
    }
}

/// Serialized as its row (`config show`'s value), never as its two lists.
impl serde::Serialize for DataRule {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

vike_errors::error_enum! {
    /// Why a read was refused by its connection's [`DataRule`]: nothing was read. Its fields are typed (each written
    /// as its word), so it crosses a process seam whole in its serde form (`vike_data::HistoryStoreError::Rule`: a
    /// strategy file's sandboxed child, a study file's host).
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub enum RefusalDataRule with ids RefusalDataRuleId {
        /// The read's kind is closed to this connection.
        KindClosed { kind: StoreKindId }
            => "data.rule.kind_closed":
            "this connection may not read `{kind}` data: this box closes that kind to its role \
             (`config.backtester_closed_data`), and nothing was read",
        /// The read's provider is closed to this connection.
        ProviderClosed { provider: DataProvider, kind: StoreKindId }
            => "data.rule.provider_closed":
            "this connection may not read data kept under `{provider}` (a `{kind}` read): this box closes that \
             provider to its role (`config.backtester_closed_data`), and nothing was read",
    }
}

#[path = "data_rule_tests.rs"]
#[cfg(test)]
mod data_rule_tests;
