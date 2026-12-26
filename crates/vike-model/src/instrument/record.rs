//! The universal instrument record — one row per tradable thing, venue-tagged. Identity is the
//! `{symbol}.{venue}` shape. Carries WHAT the instrument is as a typed [`Contract`]
//! (`docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`),
//! the venue's own wire identities beside the canonical one ([`InstrumentVenueIds`]), and the per-symbol
//! `SymbolProperties` (may be `Default` until fetched) so the picker/order paths have tick/lot.
//!
//! It is vocabulary (the nouns a venue bridge fills and every plane reads), so it sits beside
//! `AssetClass` and `SymbolProperties`; the catalog that stores and searches rows of it is
//! vike-catalog's.
//!
//! The class is NOT a field: [`Instrument::asset_class`] projects it from the contract, and
//! [`Instrument::settle_asset`] reads the settlement asset off the derivative spec that carries it,
//! so the two can never disagree with the contract. A row is built with [`Instrument::new`] and the
//! `with_*` builders.
//!
//! A KEPT row also carries its stored [`InstrumentNaming`] (decision 0290, the owner's ruling «Б» of 2026-11-16,
//! simplified the same day): the USER name the kept list's writer spelled ONCE for it, which every reader reads and
//! none spells again. Its wire name is the row's own fields, and its store name is derived from the user name.
//!
//! A STORE of rows reads them ONE BY ONE through [`read_instrument_rows`], the one copy every store calls (the kept
//! lists, the operator's lists and rows): a row that no longer reads (a field a newer build types, such as a
//! non-canonical `ContractPredictionOutcome::token_id`) is handed back as an [`InstrumentRowUnread`] for the store's
//! caller to say, and every other row is kept.

use crate::Venue;
use crate::instrument::SymbolProperties;
use crate::instrument::asset_class::AssetClass;
use crate::instrument::contract::Contract;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The venue's OWN identities for an instrument, beside the canonical `raw_symbol` — so no consumer
/// parses a name to find what the venue calls it. Every field is `None` where the venue has no such
/// identity (most have none beyond the symbol).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct InstrumentVenueIds {
    /// A numeric asset id the venue signs or routes on (hyperliquid's asset index).
    pub asset_id: Option<u64>,
    /// The venue's coin name where it differs from the symbol (hyperliquid's `coin`).
    pub coin: Option<String>,
    /// A grouping id the venue keys requests on, e.g. okx's `instFamily` or a hyperliquid HIP-3
    /// dex name.
    pub group: Option<String>,
}

/// **A kept row's USER name beside its venue's WIRE name** (decision 0290), as `vike_catalog`'s lookups answer them:
/// the user name the row stores ([`Instrument::naming`]) and the wire name read off the row's own fields. Never
/// stored itself; the store name is `vike_paths::store_path::store_name_of_user_name` of the user name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstrumentNames {
    /// What a person reads and types everywhere: `USDJPY`, `BTCUSDT.P`, `AAPL.CFD`.
    pub user: String,
    /// The venue's own spelling, for its bridge alone: `USD_JPY`, `BTC-USDT-SWAP`, `@107`.
    pub wire: String,
}

/// **A kept row's stored naming** (decision 0290, the owner's ruling «Б» simplified, 2026-11-16): its ONE stored
/// name, the USER name, or WHY the grammar names it not, so a reader tells "unnamed by rule" from "never named" (a row
/// with no [`Instrument::naming`] at all).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
#[cfg_attr(
    feature = "ws-schema",
    derive(schemars::JsonSchema),
    schemars(rename = "InstrumentNaming")
)]
pub enum InstrumentNaming {
    /// The row's USER name: `USDJPY`, `BTCUSDT.P`, `XYZ:TSLAUSDC.P`.
    User(String),
    /// Why the grammar names this row not (an okx option, an index CFD that states no base), in words.
    Unnamed(String),
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `wire_codes_tests.rs`).
crate::binary_coded_enum!(InstrumentNaming);

/// One tradable instrument in the catalog. `venue` is the typed venue, written and read as its word
/// (`"binance"`, `"alpaca"`): the bytes the text field wrote. A stored row whose word no venue of this
/// build holds does not read, and a store reads rows one by one ([`read_instrument_rows`]), so it
/// costs that row alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct Instrument {
    // Its code on a binary wire, its word in JSON and the kept file (`crate::venues::venue_coded`).
    #[serde(with = "crate::venues::venue_coded")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Venue"))]
    pub venue: Venue,
    pub raw_symbol: String,
    pub base: String,
    pub quote: String,
    pub description: String,
    /// What this instrument IS, with the data that defines its class. Required on the wire: a
    /// cached row written before this field existed fails to load and the catalog is rebuilt from
    /// the venue fetch (no migrations).
    pub contract: Contract,
    /// The venue's own identities beside `raw_symbol`. `#[serde(default)]`: absent = none known.
    #[serde(default)]
    pub wire: InstrumentVenueIds,
    pub properties: SymbolProperties,
    /// **The venue's OWN word for what this contract IS, carried VERBATIM and UNINTERPRETED** —
    /// bybit's `contractType` (`"InversePerpetual"`, `"LinearPerpetual"`), deribit's
    /// `instrument_type` (`"reversed"`, `"linear"`). `None` is the ordinary state: most venues
    /// publish no such field.
    ///
    /// INFORMATIONAL only — for rendering, auditing a fill, answering an operator. The typed,
    /// cross-venue answer is the contract's [`crate::Margining`]; never route on this string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_type: Option<String>,
    /// **The venue's OWN tags for what a contract tracks, carried VERBATIM**: the binance-family
    /// `exchangeInfo`'s `underlyingSubType` (aster's `["STOCK"]`, `["ETF"]`, `["Commodities"]`,
    /// `["Meme"]`). Empty is the ordinary state: most venues publish no such list. Aster prices a
    /// perp by it, so `vike_venues::commission_schedule_for_row` reads it; nothing routes on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub underlying_sub_type: Vec<String>,
    /// **The venue's OWN figures for the row, VERBATIM and UNINTERPRETED, keyed by the venue's field name** — IG's
    /// market list states `lotSize` and `scalingFactor` per epic (`crates/bridges/ig/src/market_list.rs`). Empty is the
    /// ordinary state: most venues state none beside the grid.
    ///
    /// INFORMATIONAL only, like [`Instrument::contract_type`]: never a grid, a size, a multiplier or a fence (IG's
    /// `lotSize` is not its contract size). What a row trades on is `properties` and `contract`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub venue_figures: BTreeMap<String, f64>,
    /// **The row's USER name as the kept list's writer spelled it, or why it has none** (decision 0290): `None` on a
    /// row no writer named (a venue's fresh listing, a kept file written before names were stored), which every
    /// reader refuses. A venue's catalog may state it on a row it lists; the writer then keeps it as stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naming: Option<InstrumentNaming>,
    /// **The row's grid is the venue's own FACTS** (decision 0337, the owner's rule of 2026-12-22: the real step comes
    /// from the venue's facts): the datahub recorded it from a read of the venue (a mount's start, the grid watch), so a
    /// field of [`Self::properties`] it states (finite and above zero) is never replaced by a listing's differing value.
    /// One read is not wholly the venue's: dukascopy's before its first login restates its kept row's tick with its
    /// sidecar's lot as step and minimum (`vike_dukascopy::instrument::any_symbol::kept_pair_facts`).
    /// `false` on a listing's row and on a row written before this field existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grid_from_facts: bool,
    /// **The listing's own grid where it disagrees with the facts'** ([`Self::grid_from_facts`]), noted ONCE: the
    /// daily update or the operator's refresh that saw the listing state a field the facts state otherwise keeps the
    /// facts' value and notes the listing's grid here, so the same disagreement the next day writes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing_grid: Option<SymbolProperties>,
}

impl Instrument {
    /// A row with the defining fields: empty description, no wire ids, `Default` properties and no
    /// venue word. Add the rest with the `with_*` builders.
    #[must_use]
    pub fn new(
        venue: Venue,
        raw_symbol: impl Into<String>,
        base: impl Into<String>,
        quote: impl Into<String>,
        contract: Contract,
    ) -> Self {
        Self {
            venue,
            raw_symbol: raw_symbol.into(),
            base: base.into(),
            quote: quote.into(),
            description: String::new(),
            contract,
            wire: InstrumentVenueIds::default(),
            properties: SymbolProperties::default(),
            contract_type: None,
            underlying_sub_type: Vec::new(),
            venue_figures: BTreeMap::new(),
            naming: None,
            grid_from_facts: false,
            listing_grid: None,
        }
    }

    /// Set the human description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Set the per-symbol order-placement grid.
    #[must_use]
    pub fn with_properties(mut self, properties: SymbolProperties) -> Self {
        self.properties = properties;
        self
    }

    /// Set the venue's own identities.
    #[must_use]
    pub fn with_wire(mut self, wire: InstrumentVenueIds) -> Self {
        self.wire = wire;
        self
    }

    /// Carry the venue's own contract word verbatim ([`Instrument::contract_type`]).
    #[must_use]
    pub fn with_venue_word(mut self, word: impl Into<String>) -> Self {
        self.contract_type = Some(word.into());
        self
    }

    /// Carry one of the venue's own figures verbatim under its field name ([`Instrument::venue_figures`]).
    #[must_use]
    pub fn with_venue_figure(mut self, name: impl Into<String>, value: f64) -> Self {
        self.venue_figures.insert(name.into(), value);
        self
    }

    /// The [`AssetClass`] this instrument projects to — [`Contract::class`] of its contract.
    #[must_use]
    pub fn asset_class(&self) -> AssetClass {
        self.contract.class()
    }

    /// The asset PnL and margin settle in, off the derivative spec that carries it
    /// ([`Contract::settle_asset`]); `None` for a cash class.
    #[must_use]
    pub fn settle_asset(&self) -> Option<crate::Asset> {
        self.contract.settle_asset()
    }

    /// Stable display identity: `"{RAW_SYMBOL}.{VENUE}"` with an upper-cased venue, and NOTHING
    /// appended for the class. A perp and its spot twin on one venue stay distinct because their
    /// `raw_symbol`s already differ: OKX's dashed instIds (`BTC-USDT-SWAP`), Deribit's instrument
    /// names, and — for the symbol-reusing venues — the `.P`-suffixed perp symbol their catalog
    /// providers set (TradingView's `BINANCE:BTCUSDT.P` convention).
    #[must_use]
    pub fn id(&self) -> String {
        format!("{}.{}", self.raw_symbol, self.venue.word().to_uppercase())
    }
}

/// **One stored instrument row that did not read** as an [`Instrument`]: where it stood, what it names when the row
/// states it as text, and serde's words. [`read_instrument_rows`] hands it back instead of failing the whole store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstrumentRowUnread {
    /// Its position in the array it was read from; `None` for a stored value that is no array at all.
    pub index: Option<usize>,
    /// The row's `venue`, when it states one as text.
    pub venue: Option<String>,
    /// The row's `raw_symbol`, when it states one as text.
    pub raw_symbol: Option<String>,
    /// Why it did not read.
    pub error: String,
}

impl std::fmt::Display for InstrumentRowUnread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.index {
            Some(i) => write!(f, "row {i}")?,
            None => f.write_str("the stored rows")?,
        }
        if let Some(symbol) = &self.raw_symbol {
            write!(f, " (`{symbol}`)")?;
        }
        if let Some(venue) = &self.venue {
            write!(f, " of `{venue}`")?;
        }
        write!(f, " does not read: {}", self.error)
    }
}

/// **Read a stored JSON array of instrument rows ONE BY ONE**: the rows that read, in order, and one
/// [`InstrumentRowUnread`] per row that does not (its index, its `venue` and `raw_symbol` when it states them as text,
/// serde's words). A value that is no array at all is one unread entry with no index. The one copy every store of rows
/// calls, so one bad row never costs the rows beside it.
#[must_use]
pub fn read_instrument_rows(
    rows: serde_json::Value,
) -> (Vec<Instrument>, Vec<InstrumentRowUnread>) {
    let text = |row: &serde_json::Value, key: &str| {
        row.get(key).and_then(serde_json::Value::as_str).map(str::to_string)
    };
    let serde_json::Value::Array(rows) = rows else {
        let error = format!("expected an array of instrument rows, found {}", kind_of(&rows));
        return (
            Vec::new(),
            vec![InstrumentRowUnread { index: None, venue: None, raw_symbol: None, error }],
        );
    };
    let mut read = Vec::with_capacity(rows.len());
    let mut unread = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        let (venue, raw_symbol) = (text(&row, "venue"), text(&row, "raw_symbol"));
        match serde_json::from_value(row) {
            Ok(instrument) => read.push(instrument),
            Err(e) => unread.push(InstrumentRowUnread {
                index: Some(index),
                venue,
                raw_symbol,
                error: e.to_string(),
            }),
        }
    }
    (read, unread)
}

/// The JSON kind of `value`, for [`read_instrument_rows`]'s words.
fn kind_of(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

#[path = "record_tests.rs"]
#[cfg(test)]
mod record_tests;
