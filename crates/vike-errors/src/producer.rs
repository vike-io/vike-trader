//! **Who produced a code, and which connection carried it** (the refusal frame's spec, v8 §4.2): [`Producer`], the
//! hub whose catalog words a code (an [`crate::ErrorCode`]'s `from`, set where a code crosses into another hub's
//! keeping), and [`HubKey`], the producer and the dialled address's hash a reader renders a carried code under.
//!
//! The kit links nothing, so it holds only the NUMBER: the dialling client hashes its address with
//! `vike_utility::fnv::fnv1a64` and hands it over ([`HubKey::of_address_hash`]).
//!
//! [`Producer`]'s codes are its places in [`Producer::ALL`], append-only, worded by [`PRODUCERS`] (vocabulary
//! [`PRODUCER_VOCABULARY`], which `vike_model::VOCABULARIES` lists beside the domain's).

use serde::{Deserialize, Deserializer};

use crate::{AsParam, EnumCode, ParamValue, Vocabulary};

/// [`PRODUCERS`]' number in `vike_model::VOCABULARIES`.
pub const PRODUCER_VOCABULARY: u16 = 10;

/// The hub whose catalog words a code. Its words follow `vike_hub_protocol::access::Hub`'s names (the builder is
/// `StrategyBuilder`), plus the door. On a wire it is its code ([`Producer::code`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Producer {
    /// The trading hub (`vike-tradehub`).
    Tradehub,
    /// The market-data hub (`vike-datahub`).
    Datahub,
    /// The venue gateway (`vike-gatewayhub`).
    Gatewayhub,
    /// The backtest hub (`vike-backtesthub`).
    Backtesthub,
    /// The strategy builder (`vike-strategy-builder`).
    StrategyBuilder,
    /// The door (`vike-accesshub`).
    Accesshub,
}

impl Producer {
    /// Every producer, a code being its place here: APPEND-ONLY.
    pub const ALL: [Producer; 6] = [
        Producer::Tradehub,
        Producer::Datahub,
        Producer::Gatewayhub,
        Producer::Backtesthub,
        Producer::StrategyBuilder,
        Producer::Accesshub,
    ];

    /// Its code: its place in [`Producer::ALL`].
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The producer of `code`, `None` for a code a newer build added.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// Its word, as [`PRODUCERS`] renders it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Producer::Tradehub => "tradehub",
            Producer::Datahub => "datahub",
            Producer::Gatewayhub => "gatewayhub",
            Producer::Backtesthub => "backtesthub",
            Producer::StrategyBuilder => "strategy builder",
            Producer::Accesshub => "accesshub",
        }
    }
}

fn producer_word(code: u16) -> Option<String> {
    u8::try_from(code)
        .ok()
        .and_then(Producer::from_code)
        .map(|producer| producer.word().to_string())
}

/// The words of [`Producer`]'s codes.
pub static PRODUCERS: Vocabulary = Vocabulary::new(PRODUCER_VOCABULARY, producer_word);

impl AsParam for Producer {
    fn as_param(&self) -> ParamValue {
        PRODUCERS.teach();
        ParamValue::Enum(EnumCode(PRODUCER_VOCABULARY, u16::from(self.code())))
    }
}

/// A code's `from` as it travels: its producer's code, skipped while `None`.
pub(crate) fn write_from(from: Option<Producer>) -> Option<u8> {
    from.map(Producer::code)
}

/// A code's `from` as read: `None` when absent, and for a code a newer build added (the code still renders, from the
/// connection's own table).
pub(crate) fn read_from<'de, D: Deserializer<'de>>(
    reader: D,
) -> Result<Option<Producer>, D::Error> {
    Ok(Option::<u8>::deserialize(reader)?.and_then(Producer::from_code))
}

/// Where a code came from, as a render picks its catalog ([`crate::taught_words`]): the producer and the FNV-1a 64
/// of the address its connection dialled, or [`HubKey::LOCAL`] for a code this process built or holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HubKey {
    hub: Option<Producer>,
    address: u64,
}

impl HubKey {
    /// A code this process built or holds (its own journal, a local run): rendered from its own table.
    pub const LOCAL: HubKey = HubKey { hub: None, address: 0 };

    /// The connection to `hub` at the address whose `vike_utility::fnv::fnv1a64` the dialling client took.
    #[must_use]
    pub const fn of_address_hash(hub: Producer, address: u64) -> Self {
        HubKey { hub: Some(hub), address }
    }

    /// The producer, `None` for [`HubKey::LOCAL`].
    #[must_use]
    pub const fn hub(self) -> Option<Producer> {
        self.hub
    }

    /// The dialled address's hash, 0 for [`HubKey::LOCAL`].
    #[must_use]
    pub const fn address(self) -> u64 {
        self.address
    }
}
