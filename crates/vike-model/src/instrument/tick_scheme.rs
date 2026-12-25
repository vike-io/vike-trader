//! Tiered (price-dependent) tick schemes — the venue grid where the minimum price increment is a
//! FUNCTION OF THE PRICE, not a single per-symbol scalar.
//!
//! [`crate::instrument::SymbolProperties::tick_size`] models the flat case every crypto perp/spot
//! venue reports: ONE increment for the whole price range. Options desks do not work that way.
//! Deribit's `public/get_instrument` returns a `tick_size` PLUS a `tick_size_steps` array —
//! `[{"above_price": 0.005, "tick_size": 0.0005}]` for BTC options — meaning "0.0001 up to 0.005,
//! 0.0005 above it". A limit price above the boundary that was snapped onto the BASE grid is
//! REJECTED by the venue, which is why the live options smoke deliberately rests
//! its order below the boundary (`crates/bridges/deribit/tests/deribit_smoke.rs`, the
//! "option ticks are TIERED" note). This module is the venue-neutral model of that grid.
//!
//! Contract:
//! * [`GridTickScheme`] is a VALIDATED value — `GridTickScheme::new` is the only constructor, and it
//!   rejects a non-positive/non-finite base tick, a non-positive/non-finite tier tick, a negative
//!   or non-finite boundary, out-of-order boundaries, and more than [`MAX_GRID_TICK_TIERS`] tiers. So a
//!   `GridTickScheme` in hand always resolves to a strictly-positive tick.
//! * It is `Copy` and INLINE (a fixed `[GridTickTier; MAX_GRID_TICK_TIERS]` + a length), deliberately:
//!   `SymbolProperties` is `Copy` and is passed by value through the risk path, and a `Vec` would
//!   both break that and put an allocation on the order path.
//! * The BOUNDARY belongs to the LOWER tier: `GridTickTier::above_price` is compared STRICTLY
//!   (`price > above_price`), matching the field's name. See [`GridTickScheme::tick_at`].
//! * Nothing here changes [`crate::scalar::round_to`]/[`crate::scalar::round_to_step`] — those are
//!   parity-sacred and feed the pinned Decimal wire-format site. The tier-aware rounder
//!   [`round_price_tiered`] RESOLVES a tick and then delegates to the very same primitive, and its
//!   `None` arm is literally today's expression, so an instrument with no scheme is byte-identical.
//!
//! No I/O; pure `f64` math. Venue parsing of `tick_size_steps` stays with the venue (the bridge
//! crates), exactly as `SymbolProperties`' own per-venue parse functions do.
//!
//! # A BANDED scheme: a venue's price grid the gate judges (the one grid source: the datahub's row)
//!
//! An IBKR market rule is a table of up to ~19 price bands (`crates/bridges/vike-ibkr/src/instrument/any_symbol/mod.rs`'s
//! `PriceBand`), more than the inline tiers hold. A scheme built by [`GridTickScheme::banded`] keeps them in a
//! [`GridTickBands`] instead: a `Copy` handle to a table interned once per process (leaked, at most
//! [`MAX_GRID_BAND_TABLES`] of them, so a runaway writer is refused, never an unbounded leak), held in the bytes the
//! inline tiers take, so `SymbolProperties` stays `Copy` and its size, and an inline scheme is what it was. The bands
//! alone say a banded scheme's tick at every price (below the first boundary, the first band's: IB's own rule); its
//! base tick is the row's `tick_size`, and only an older reader reads it.
//!
//! The two are told apart on purpose: the pre-trade gate JUDGES a banded scheme (`vike_risk`'s `RiskGate` refuses a
//! price off the band it falls in, `RefusalExecutionRisk::BrokenTerms`) and leaves an inline one (Deribit's option
//! tiers, which its bridge rounds onto) as it was. On the wire and in a kept file a banded scheme is
//! `{base_tick, tiers: [], bands: [...]}`: an older reader, which knows only `tiers`, reads the flat scheme of its base
//! tick, the row's `tick_size`, exactly the grid it read before the bands existed.

use std::num::NonZeroU8;
use std::sync::{Mutex, PoisonError};

use crate::scalar::{nz_step, round_to, round_to_step};

/// How many tiers a [`GridTickScheme`] can carry. Deribit — the only venue known to report tiers today
/// — uses ONE step per option instrument; four is headroom, chosen to keep the struct `Copy` and
/// small. A venue reporting more must be reported as a blocker (widen this const in ONE place)
/// rather than silently truncated: [`GridTickScheme::new`] returns [`TickSchemeError::TooManyTiers`].
pub const MAX_GRID_TICK_TIERS: usize = 4;

/// How many bands a BANDED scheme ([`GridTickBands`]) can carry: IBKR's longest market rule seen has 19 (SAP's), so
/// 64 is headroom; more is [`TickSchemeError::TooManyTiers`].
pub const MAX_GRID_TICK_BANDS: usize = 64;

/// How many distinct band tables one process interns ([`GridTickBands::new`]): far above the symbols an engine or a
/// datahub holds, so a full table means a runaway writer, refused [`TickSchemeError::TooManyBandTables`].
pub const MAX_GRID_BAND_TABLES: usize = 4096;

/// ONE tier of a [`GridTickScheme`]: strictly above `above_price`, the effective increment becomes
/// `tick_size`. The twin of one element of Deribit's `tick_size_steps` array.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct GridTickTier {
    /// The price the tier starts ABOVE (exclusive — see [`GridTickScheme::tick_at`]).
    pub above_price: f64,
    /// The increment in force for prices above [`GridTickTier::above_price`].
    pub tick_size: f64,
}

/// Why a [`GridTickScheme`] could not be built. Kept as a small `Copy` enum (not a string) so callers
/// can branch; `Display` gives the operator-facing text and is what serde reports on a bad row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickSchemeError {
    /// The base tick was non-finite or `<= 0.0` — a scheme must always resolve to a usable grid.
    BadBaseTick,
    /// A tier's `tick_size` was non-finite or `<= 0.0`.
    BadTierTick,
    /// A tier's `above_price` was non-finite or negative.
    BadBoundary,
    /// Tier boundaries were not STRICTLY increasing (duplicates included) — resolution walks them
    /// in order, so an unsorted array would silently mean something other than it reads.
    UnsortedTiers,
    /// More than [`MAX_GRID_TICK_TIERS`] tiers (inline) or [`MAX_GRID_TICK_BANDS`] bands were supplied.
    TooManyTiers,
    /// The process already interned [`MAX_GRID_BAND_TABLES`] distinct band tables.
    TooManyBandTables,
    /// A scheme stated both inline `tiers` and `bands`.
    TiersAndBands,
}

impl std::fmt::Display for TickSchemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msg = match self {
            TickSchemeError::BadBaseTick => "base tick must be finite and > 0",
            TickSchemeError::BadTierTick => "tier tick_size must be finite and > 0",
            TickSchemeError::BadBoundary => "tier above_price must be finite and >= 0",
            TickSchemeError::UnsortedTiers => "tier above_price values must strictly increase",
            TickSchemeError::TooManyTiers => "too many tick tiers",
            TickSchemeError::TooManyBandTables => {
                "too many distinct tick band tables in this process"
            }
            TickSchemeError::TiersAndBands => "a tick scheme states tiers or bands, not both",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for TickSchemeError {}

/// Every band table this process interned, each leaked once ([`GridTickBands::new`]).
static BAND_TABLES: Mutex<Vec<&'static [GridTickTier]>> = Mutex::new(Vec::new());

/// **A venue's BANDED price grid** (the module doc): a `Copy` handle to a table of ascending bands interned once per
/// process, so two handles of the same bands are the same table and compare by address.
#[derive(Debug, Clone, Copy)]
pub struct GridTickBands(&'static [GridTickTier]);

impl PartialEq for GridTickBands {
    /// Interned: the same bands are the same table.
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl GridTickBands {
    /// The bands `tiers`, validated as [`GridTickScheme::new`] validates its tiers (at least one, at most
    /// [`MAX_GRID_TICK_BANDS`]) and interned: a table already held is handed out again.
    ///
    /// # Errors
    /// [`GridTickScheme::new`]'s for a tier, [`TickSchemeError::TooManyTiers`] for none or past
    /// [`MAX_GRID_TICK_BANDS`], and [`TickSchemeError::TooManyBandTables`] when the process holds
    /// [`MAX_GRID_BAND_TABLES`] other tables.
    pub fn new(tiers: &[GridTickTier]) -> Result<Self, TickSchemeError> {
        if tiers.is_empty() || tiers.len() > MAX_GRID_TICK_BANDS {
            return Err(TickSchemeError::TooManyTiers);
        }
        validated(tiers[0].tick_size, tiers)?;
        let mut held = BAND_TABLES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(table) = held.iter().copied().find(|t| *t == tiers) {
            return Ok(GridTickBands(table));
        }
        if held.len() >= MAX_GRID_BAND_TABLES {
            return Err(TickSchemeError::TooManyBandTables);
        }
        let table: &'static [GridTickTier] = Box::leak(tiers.into());
        held.push(table);
        Ok(GridTickBands(table))
    }

    /// The bands, ascending by `above_price`.
    #[inline]
    pub fn tiers(&self) -> &'static [GridTickTier] {
        self.0
    }

    /// The increment in force at `price`, by [`GridTickScheme::tick_at`]'s rule over the bands, the first band's
    /// below its own boundary.
    #[inline]
    pub fn tick_at(&self, price: f64) -> f64 {
        tick_over(self.0[0].tick_size, self.0, price)
    }

    /// **The increment `price` is OFF**: the band's tick at `price` when `price` is not a whole number of it, read by
    /// the one law of what is on a step (`crate::scalar`'s `on_step`, the guard a price's snap takes), `None` when it is
    /// on it or is no price to judge (not finite, or not above zero).
    pub fn off_band(&self, price: f64) -> Option<f64> {
        if !price.is_finite() || price <= 0.0 {
            return None;
        }
        let tick = self.tick_at(price);
        crate::scalar::on_step(price, tick).is_none().then_some(tick)
    }
}

/// [`GridTickScheme::new`]'s rules over `tiers` (any length).
fn validated(base_tick: f64, tiers: &[GridTickTier]) -> Result<(), TickSchemeError> {
    if !base_tick.is_finite() || base_tick <= 0.0 {
        return Err(TickSchemeError::BadBaseTick);
    }
    let mut previous = f64::NEG_INFINITY;
    for t in tiers {
        if !t.above_price.is_finite() || t.above_price < 0.0 {
            return Err(TickSchemeError::BadBoundary);
        }
        if !t.tick_size.is_finite() || t.tick_size <= 0.0 {
            return Err(TickSchemeError::BadTierTick);
        }
        if t.above_price <= previous {
            return Err(TickSchemeError::UnsortedTiers);
        }
        previous = t.above_price;
    }
    Ok(())
}

/// THE resolution rule ([`GridTickScheme::tick_at`]'s doc) over a base tick and ascending tiers.
#[inline]
fn tick_over(base_tick: f64, tiers: &[GridTickTier], price: f64) -> f64 {
    let p = price.abs();
    let mut tick = base_tick;
    for t in tiers {
        if p > t.above_price {
            tick = t.tick_size;
        } else {
            break; // tiers ascend — no later tier can apply
        }
    }
    tick
}

/// A base tick plus N ascending `(above_price -> tick)` tiers — modeled on Deribit's
/// `tick_size` + `tick_size_steps`.
///
/// Construct with [`GridTickScheme::new`]; the fields are private so an INVALID scheme is
/// unrepresentable (including after a deserialize — the `Deserialize` impl runs the same
/// validation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridTickScheme {
    base_tick: f64,
    grid: SchemeGrid,
}

/// A scheme's tiers: inline (the common case) or a BANDED table's handle, which takes the zero `len_plus_one` never
/// holds, so a scheme is the size it was before bands existed (the assert below) and an inline one is what it was.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SchemeGrid {
    /// Ascending by `above_price` for the first `len_plus_one - 1` entries; the tail is inert padding (`PAD`), so
    /// two schemes built from the same tiers compare equal.
    Inline { tiers: [GridTickTier; MAX_GRID_TICK_TIERS], len_plus_one: NonZeroU8 },
    /// [`GridTickScheme::banded`]'s.
    Banded(GridTickBands),
}

const _: () = assert!(
    std::mem::size_of::<GridTickScheme>()
        <= std::mem::size_of::<(f64, [GridTickTier; MAX_GRID_TICK_TIERS], u8)>(),
    "a banded scheme shares the inline tiers' bytes, so GridTickScheme keeps its pre-band size"
);

/// The inert padding slot for [`GridTickScheme::tiers`] beyond `len` — a constant so `PartialEq`
/// (which compares the whole array) only ever sees identical padding.
const PAD: GridTickTier = GridTickTier { above_price: 0.0, tick_size: 0.0 };

impl GridTickScheme {
    /// THE constructor. Validates the whole grid up front so every later resolution is
    /// total and allocation-free. `tiers` must be strictly ascending by `above_price`.
    ///
    /// An empty `tiers` slice is legal and yields a FLAT scheme, behaviorally identical to the
    /// plain scalar `tick_size` it was built from — that arm exists so a caller can build a scheme
    /// unconditionally without branching.
    pub fn new(base_tick: f64, tiers: &[GridTickTier]) -> Result<Self, TickSchemeError> {
        if tiers.len() > MAX_GRID_TICK_TIERS {
            return Err(TickSchemeError::TooManyTiers);
        }
        validated(base_tick, tiers)?;
        let mut slots = [PAD; MAX_GRID_TICK_TIERS];
        slots[..tiers.len()].copy_from_slice(tiers);
        // `tiers.len() <= MAX_GRID_TICK_TIERS` (checked above), so the cast cannot truncate.
        let len_plus_one = NonZeroU8::MIN.saturating_add(tiers.len() as u8);
        Ok(GridTickScheme { base_tick, grid: SchemeGrid::Inline { tiers: slots, len_plus_one } })
    }

    /// A BANDED scheme over `bands` (the module doc), the gate's to judge: `base_tick` is the row's own `tick_size`,
    /// what an older reader reads.
    ///
    /// # Errors
    /// [`TickSchemeError::BadBaseTick`] for a base tick that is not finite and above zero.
    pub fn banded(base_tick: f64, bands: GridTickBands) -> Result<Self, TickSchemeError> {
        validated(base_tick, &[])?;
        Ok(GridTickScheme { base_tick, grid: SchemeGrid::Banded(bands) })
    }

    /// The bands of a BANDED scheme, `None` for an inline one.
    #[inline]
    pub fn bands(&self) -> Option<GridTickBands> {
        match self.grid {
            SchemeGrid::Banded(bands) => Some(bands),
            SchemeGrid::Inline { .. } => None,
        }
    }

    /// The increment in force at or below the FIRST tier boundary.
    #[inline]
    pub fn base_tick(&self) -> f64 {
        self.base_tick
    }

    /// The live tiers, ascending by `above_price` (empty for a flat scheme) — the padding is
    /// never exposed.
    #[inline]
    pub fn tiers(&self) -> &[GridTickTier] {
        match &self.grid {
            SchemeGrid::Inline { tiers, len_plus_one } => {
                &tiers[..usize::from(len_plus_one.get() - 1)]
            }
            SchemeGrid::Banded(bands) => bands.tiers(),
        }
    }

    /// Whether this scheme actually varies with price. A `false` here means every resolution
    /// returns [`GridTickScheme::base_tick`].
    #[inline]
    pub fn is_tiered(&self) -> bool {
        !self.tiers().is_empty()
    }

    /// THE resolution function: the effective tick at `price`.
    ///
    /// BOUNDARY RULE — the boundary belongs to the LOWER tier. A tier applies only when
    /// `|price| > above_price` (STRICT), matching the field's name: at EXACTLY `above_price` the
    /// tick in force below it still applies. In the shape venues actually publish this choice is
    /// behaviorally inert — the boundary itself sits on both grids (Deribit: `0.005` is a multiple
    /// of both the `0.0001` base and the `0.0005` tier tick), so rounding a price that equals the
    /// boundary returns the boundary either way — but it is PINNED by a test so that flipping it
    /// is a deliberate act, not a silent drift.
    ///
    /// The MAGNITUDE (`|price|`) is what is compared, mirroring [`crate::scalar::order_notional`]:
    /// a signed net limit (a credit combo) must resolve on the same grid as its debit mirror.
    /// A `NaN` price resolves to the base tick (every `>` comparison against `NaN` is false); an
    /// INFINITE price resolves to the TOP tier (`inf > every finite boundary`, and the magnitude is
    /// what is compared, so `-inf` lands there too). Either way the function is total and never
    /// yields a zero/NaN tick.
    #[inline]
    pub fn tick_at(&self, price: f64) -> f64 {
        match &self.grid {
            SchemeGrid::Inline { .. } => tick_over(self.base_tick, self.tiers(), price),
            SchemeGrid::Banded(bands) => bands.tick_at(price),
        }
    }

    /// Snapshot `price` onto the grid in force AT THAT PRICE: `round_to_step(price, tick_at(price))`.
    ///
    /// The tier is resolved from the INPUT price and the rounding then happens ONCE, with no
    /// re-resolution: re-rounding the input on a second, finer tick (what a naive "the result
    /// landed in another tier, try again" loop would do) can walk the price straight OFF the
    /// coarse grid the venue requires. Landing on the coarse grid is safe on the shape venues
    /// publish, where each tier tick is an integer multiple of the base tick and each boundary
    /// sits on the base grid: a coarse-grid value is then always also a base-grid value, and a
    /// base-tick rounding from below can never jump strictly past a boundary.
    ///
    /// Half-to-EVEN, delegated verbatim to [`crate::scalar::round_to_step`] — the tick is
    /// strictly positive by construction, so the guard [`crate::scalar::round_to`] adds is moot.
    #[inline]
    pub fn round_price(&self, price: f64) -> f64 {
        round_to_step(price, self.tick_at(price))
    }
}

/// The TIER-AWARE variant of [`crate::scalar::round_to`] — the drop-in every
/// `SymbolProperties`-driven price-rounding site wants.
///
/// With `scheme == None` this is LITERALLY today's expression (`round_to(value, nz_step(tick))`),
/// so an instrument with no tiered grid — every venue but Deribit options — is byte-identical to
/// a world without this module. With a scheme, the tick is resolved from the price first.
#[inline]
pub fn round_price_tiered(value: f64, scheme: Option<&GridTickScheme>, tick_size: f64) -> f64 {
    match scheme {
        Some(s) => s.round_price(value),
        None => round_to(value, nz_step(tick_size)),
    }
}

// ---- serde -------------------------------------------------------------------------------------
// Hand-written so the WIRE shape is the venue-shaped `{base_tick, tiers: [...]}` (a flat scheme
// omits `tiers` entirely) rather than the padded inline array, and so EVERY decode re-runs
// `GridTickScheme::new`'s validation — a persisted row can no more produce an invalid scheme than a
// caller can. The helper structs live inside the fn bodies so no private type appears in a
// public signature.

/// `skip_serializing_if` predicate for the borrowed tier slice — module-level (not nested in the
/// `serialize` body) so the derive-generated code resolves the path unambiguously. The argument is
/// `&FieldType`, i.e. a reference to the `&[GridTickTier]` field.
fn tiers_empty(t: &&[GridTickTier]) -> bool {
    t.is_empty()
}

impl serde::Serialize for GridTickScheme {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(serde::Serialize)]
        struct Wire<'a> {
            base_tick: f64,
            #[serde(skip_serializing_if = "tiers_empty")]
            tiers: &'a [GridTickTier],
        }
        // A banded scheme under its own key, which an older reader ignores (the module doc); its `tiers` are stated
        // empty, so a positional body keeps every field in its place.
        #[derive(serde::Serialize)]
        struct Banded<'a> {
            base_tick: f64,
            tiers: &'a [GridTickTier],
            bands: &'a [GridTickTier],
        }
        match self.bands() {
            Some(bands) => serde::Serialize::serialize(
                &Banded { base_tick: self.base_tick, tiers: &[], bands: bands.tiers() },
                serializer,
            ),
            None => serde::Serialize::serialize(
                &Wire { base_tick: self.base_tick, tiers: self.tiers() },
                serializer,
            ),
        }
    }
}

impl<'de> serde::Deserialize<'de> for GridTickScheme {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        struct Wire {
            base_tick: f64,
            #[serde(default)]
            tiers: Vec<GridTickTier>,
            #[serde(default)]
            bands: Option<Vec<GridTickTier>>,
        }
        let wire = <Wire as serde::Deserialize>::deserialize(deserializer)?;
        match wire.bands {
            Some(_) if !wire.tiers.is_empty() => Err(TickSchemeError::TiersAndBands),
            Some(bands) => GridTickBands::new(&bands)
                .and_then(|bands| GridTickScheme::banded(wire.base_tick, bands)),
            None => GridTickScheme::new(wire.base_tick, &wire.tiers),
        }
        .map_err(serde::de::Error::custom)
    }
}

/// The serde shape above: `{base_tick, tiers}`, `tiers` left out of a flat scheme and read as none when absent, or a
/// banded scheme's `{base_tick, tiers: [], bands}`.
#[cfg(feature = "ws-schema")]
impl schemars::JsonSchema for GridTickScheme {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "GridTickScheme".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "base_tick": generator.subschema_for::<f64>(),
                "tiers": generator.subschema_for::<Vec<GridTickTier>>(),
                "bands": generator.subschema_for::<Vec<GridTickTier>>(),
            },
            "required": ["base_tick"],
        })
    }
}

#[path = "tick_scheme_tests.rs"]
#[cfg(test)]
mod tick_scheme_tests;
