//! The defining data of the derivative classes of [`super::Contract`]: the perpetual
//! ([`ContractPerp`]), the dated future ([`ContractFuture`]), the listed option ([`ContractOption`]) and the
//! venue-listed combo ([`ContractCombo`]).
//!
//! Each carries its [`Margining`] and its settlement asset as typed fields read from the payload;
//! `value_currency` is the currency one contract's VALUE is denominated in (okx's `ctValCcy`, a COIN-M
//! contract's `USD`), which is what makes a contract multiplier mean anything. Both are a
//! [`crate::Asset`], read from the payload's word once where the row is built; its serde is that word,
//! the bytes the text field wrote. Times are epoch ms UTC.

use super::Margining;
use crate::Asset;
use serde::{Deserialize, Serialize};
use vike_marketdata::{OptionKind, OptionUnderlyingKind};

/// What defines a perpetual swap. ⚠ No expiry field, by construction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ContractPerp {
    pub margining: Margining,
    /// The asset PnL and margin settle in.
    pub settle: Asset,
    /// The currency one contract's value is denominated in, where the venue says.
    pub value_currency: Option<Asset>,
    /// How often funding is exchanged, in ms (bybit's `fundingInterval`).
    pub funding_interval_ms: Option<u64>,
    /// When a perp that is being delisted settles, epoch ms UTC (binance `PERPETUAL_DELIVERING`).
    /// `None` for an ordinary perp. This is a delisting instant, not an expiry.
    pub settling_ms: Option<i64>,
}

/// The calendar cycle a dated future belongs to (deribit's `settlement_period`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "ContractFutureTenor")
)]
pub enum ContractFutureTenor {
    Day,
    Week,
    Month,
    Quarter,
    Other,
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(ContractFutureTenor);

/// How a future settles at expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "ContractFutureDelivery")
)]
pub enum ContractFutureDelivery {
    Cash,
    Physical,
    Unknown,
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(ContractFutureDelivery);

/// Which family of futures a dated future belongs to — the axis [`super::Contract::class`] splits
/// a future on, because the stored taxonomy keeps two words for it: a crypto-venue future
/// (`AssetClass::CryptoFuture`, 24/7, under the picker's Perps tab) and an exchange-listed
/// traditional one (`AssetClass::Future`: CME, Eurex).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "ContractFutureFamily")
)]
pub enum ContractFutureFamily {
    Crypto,
    Traditional,
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(ContractFutureFamily);

/// What defines a dated future.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ContractFuture {
    pub margining: Margining,
    /// The asset PnL and margin settle in.
    pub settle: Asset,
    /// The currency one contract's value is denominated in, where the venue says.
    pub value_currency: Option<Asset>,
    /// The expiry instant, epoch ms UTC.
    pub expiry_ms: i64,
    /// The calendar cycle, where the venue publishes one.
    pub tenor: Option<ContractFutureTenor>,
    pub delivery: ContractFutureDelivery,
    /// Crypto-venue or traditional exchange future; decides the projected `AssetClass`.
    pub family: ContractFutureFamily,
}

/// Exercise style of an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "ContractOptionExerciseStyle")
)]
pub enum ContractOptionExerciseStyle {
    European,
    American,
    Unknown,
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(ContractOptionExerciseStyle);

/// What defines a listed option — read from the payload's own fields, never re-parsed from the
/// instrument's name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ContractOption {
    /// Call or put.
    // Its place on a binary wire, its word in JSON (`crate::lease_codes::binary_coded`): the enum is
    // `vike-marketdata`'s, coded by this field.
    #[serde(with = "crate::lease_codes::binary_coded")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "OptionKind"))]
    pub right: OptionKind,
    /// The strike, in the quote currency of the underlying.
    pub strike: f64,
    /// The expiry instant, epoch ms UTC.
    pub expiry_ms: i64,
    pub style: ContractOptionExerciseStyle,
    pub margining: Margining,
    /// The asset PnL and premium settle in.
    pub settle: Asset,
    /// The currency one contract's value is denominated in, where the venue says.
    pub value_currency: Option<Asset>,
    /// The underlying as the venue names it (an index, a future), where it says.
    pub underlying: Option<String>,
}

/// `vike_marketdata::OptionKind` as [`ContractOption::right`] codes it: its derived serde, `Call` place 0, `Put` 1.
impl crate::lease_codes::LeaseCoded for OptionKind {
    fn derived_serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Serialize::serialize(self, s)
    }
}

impl<'de> crate::lease_codes::LeaseCodedRead<'de> for OptionKind {
    fn derived_deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Deserialize::deserialize(d)
    }
}

/// `vike_marketdata::OptionUnderlyingKind` as the gatewayhub's option chain codes it (`vike_gatewayhub_client`'s
/// chain twin, through `crate::lease_codes::binary_coded`): its derived serde, `Crypto` place 0, `Equity` 1.
impl crate::lease_codes::LeaseCoded for OptionUnderlyingKind {
    fn derived_serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Serialize::serialize(self, s)
    }
}

impl<'de> crate::lease_codes::LeaseCodedRead<'de> for OptionUnderlyingKind {
    fn derived_deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Deserialize::deserialize(d)
    }
}

/// What a combo is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "ContractComboKind")
)]
pub enum ContractComboKind {
    /// Legs are futures (a calendar spread).
    FutureSpread,
    /// Legs are options (a spread, straddle, …).
    OptionCombo,
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(ContractComboKind);

/// One leg of a combo: the leg instrument's venue symbol and its SIGNED ratio (`+` buys the leg
/// when the combo is bought, `−` sells it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ContractComboLeg {
    pub symbol: String,
    pub ratio: i32,
}

/// What defines a venue-listed combo (deribit combos, an IBKR `BAG`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ContractCombo {
    pub kind: ContractComboKind,
    pub legs: Vec<ContractComboLeg>,
    /// The combo's own expiry, epoch ms UTC, where the venue publishes one.
    pub expiry_ms: Option<i64>,
    /// The settlement asset, where the venue publishes one.
    pub settle: Option<Asset>,
}
