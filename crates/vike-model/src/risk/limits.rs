//! `RiskLimits` — the pre-trade gate's CONFIGURATION — with its per-symbol overrides
//! (`SymbolGrid`, the resolved `Grid`) and the fat-finger `PriceCollar` band.
//!
//! Stateless data and pure lookups only: the gate that reads them (`vike_risk::RiskGate`), the
//! engine context it judges against (`vike_risk::RiskContext`) and its verdict stay in vike-execution.
//! `RiskLimits` is serde-embedded in `vike_execution::EngineSnapshot`, whose canonical `serde_json`
//! bytes feed `vike_execution::state_hash` (the journal determinism fence, compared ACROSS BINARY
//! VERSIONS): those bytes carry field names and values, never a crate path, so the type's home
//! does not reach them, and every `skip_serializing_if` below is load-bearing
//! (`docs/decisions/0114-the-risk-config-types-live-in-vike-model.md`).
//!
//! **The per-symbol rows are ONE dense store, read by NUMBER** ([`SymbolRows`], the field
//! [`RiskLimits::symbol_rows`]): a symbol's grid row, its margin rate and its collar sit in one row, at a position
//! that never moves (removing a fact empties it; a row is never dropped or shifted). A caller that kept a row's
//! number reads that row and confirms it with one compare of the symbol's handle (`vike_marketdata::Symbol`, a
//! pointer compare); one that kept none finds the row by that compare over the rows. No text is read and nothing
//! is hashed: a symbol's text is interned once, where it enters (a decode, an admission, a command). The store's
//! data is private behind its setters and getters, so it is the one owner and no copy of it can go stale.
//!
//! **The serde shape is the three text-keyed maps it always was** (`RiskLimitsWire`, field for field with the
//! attributes `RiskLimits` carried), each map in its own insertion order: every fact keeps the sequence it was first
//! written at, so a map is written in the order an `IndexMap<String, _>` held it and every byte is what it was.

use indexmap::IndexMap;
use vike_marketdata::Symbol;

/// `skip_serializing_if` predicate for default-`false` bool knobs (see [`RiskLimits`]).
#[inline]
fn is_false(b: &bool) -> bool {
    !*b
}

/// `skip_serializing_if` predicate for the empty per-symbol collar map (`RiskLimitsWire::collar_by_symbol`). A
/// named fn rather than `IndexMap::is_empty` so the path resolves without leaning on inference inside a serde
/// attribute.
#[inline]
fn is_empty_collar_map(m: &IndexMap<String, PriceCollar>) -> bool {
    m.is_empty()
}

/// `skip_serializing_if` predicate for the empty per-symbol grid map (`RiskLimitsWire::grid_by_symbol`) — same
/// shape and reason as [`is_empty_collar_map`].
#[inline]
fn is_empty_grid_map(m: &IndexMap<String, SymbolGrid>) -> bool {
    m.is_empty()
}

/// A per-symbol override of the venue PRICE/SIZE GRID: the tick and lot an order is rounded
/// onto, and the floors it must clear.
///
/// [`RiskLimits`]'s own `tick_size`/`lot_size`/`min_notional`/`min_qty` are SCALARS built from
/// ONE symbol's `SymbolProperties`, which is WRONG the moment an engine admits a second symbol
/// (`extra_symbols`): a coarse mount lot destroys a valid finer-grid order —
/// `round_to(0.5, Some(1.0)) == 0.0`, then denied as `"non-positive-size"`, a reason naming
/// nothing about the real cause.
///
/// The tick and the lot each fall back INDEPENDENTLY to the scalar, so an override that only pins
/// `lot_size` still rounds prices on the engine's tick. The FLOORS (`min_notional`, `min_qty`) are
/// the row's own: one the row states none of is no floor, never the mounted symbol's number (an
/// ibkr EUR.USD mount's floor, in euros, is no floor of its AAPL leg's shares).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SymbolGrid {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lot_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_notional: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_qty: Option<f64>,
    /// This row was installed by `vike_execution::Command::AdmitSymbol` (decision 0173), not declared at
    /// assembly. The gate refuses a PRICELESS order (a market order) on such a symbol while it has no
    /// reference price, because its notional would be zero and every price-based cap would pass it.
    /// `false` (omitted from the bytes) for every grid built from venue properties, so a declared
    /// strategy leg is judged exactly as before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_demand: bool,
    /// The venue's BANDED price grid of the symbol (`crate::GridTickScheme::bands`, an IBKR market rule), the gate's
    /// to judge an order's price on (`vike_risk`'s `RefusalExecutionRisk::BrokenTerms`); `None` for every other grid.
    /// NOT on the wire (the bytes feed `vike_execution::state_hash`): a grid read back from a journal or a snapshot
    /// holds none until the datahub's row states it again (the symbol's next start or grid statement).
    #[serde(skip)]
    pub tick_bands: Option<crate::GridTickBands>,
}

impl SymbolGrid {
    /// Build one symbol's override from THAT symbol's own venue-fetched instrument grid — the
    /// per-leg twin of [`RiskLimits::from_properties`], over the same four fields and the same
    /// `0.0`-means-unconstrained fold (`vike_model::nz_step`). Spelled HERE, beside the scalar
    /// builder rather than at the mount, so the two cannot drift:
    /// `a_symbol_grid_matches_the_scalar_builder_field_for_field` runs both over one input.
    ///
    /// ⚠ **A `0.0` field becomes `None`.** A floor of `None` is no floor ([`SymbolGrid`]'s doc), but a
    /// tick or lot of `None` still INHERITS THE MOUNT SCALAR — not "unconstrained": a leg whose venue
    /// publishes no lot still rounds on the MOUNTED symbol's lot, a NARROWING of the defect, not a
    /// full repair, and deliberate. [`SymbolGrid`] has no spelling for "explicitly unconstrained",
    /// and adding one changes the serialized shape of [`RiskLimits`], whose canonical bytes feed
    /// `vike_execution::state_hash` (the journal determinism fence, compared ACROSS BINARY
    /// VERSIONS). `a_zero_floor_from_the_venue_is_no_floor_and_a_zero_lot_inherits` pins both.
    pub fn from_properties(f: &crate::SymbolProperties) -> Self {
        use crate::nz_step as nz;
        SymbolGrid {
            tick_size: nz(f.tick_size),
            lot_size: nz(f.step_size),
            min_notional: nz(f.min_notional),
            min_qty: nz(f.min_qty),
            on_demand: false,
            tick_bands: f.tick_scheme.and_then(|s| s.bands()),
        }
    }
}

/// The grid actually applied to ONE order — a per-symbol override resolved field-by-field over
/// the engine's scalars. Returned by [`RiskLimits::grid_for`]. Serde for the sandboxed strategy pipe
/// alone (`vike-tradehub-core`'s `remote_strategy`, two copies of one binary, nothing stored). The
/// Trade window holds its instrument's catalog grid in it too, each field `Some` only for a positive,
/// finite number (`crates/vike-order-entry/src/trade_window/mod.rs`'s `grid_value`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Grid {
    pub tick_size: Option<f64>,
    pub lot_size: Option<f64>,
    pub min_notional: Option<f64>,
    pub min_qty: Option<f64>,
}

/// **Everything [`RiskLimits`] says about ONE order's symbol, read once** ([`RiskLimits::symbol_limits_at`]): the
/// pre-trade gate's per-order read, one row of [`SymbolRows`] resolved over the engine's scalars and defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SymbolLimits {
    /// [`RiskLimits::grid_for`]'s answer.
    pub grid: Grid,
    /// The symbol's grid row was installed by an admission ([`SymbolGrid::on_demand`]).
    pub on_demand: bool,
    /// [`RiskLimits::collar_for`]'s answer.
    pub collar: Option<PriceCollar>,
    /// [`RiskLimits::initial_margin_for`]'s answer.
    pub initial_margin: Option<f64>,
}

/// A fat-finger PRICE COLLAR band: how far an order's own limit/trigger price may sit from the
/// mark before the gate refuses it (the `risk` module doc's collar section).
///
/// The band is `max(pct × mark, abs_floor)`: the percentage governs expensive instruments, the
/// absolute floor cheap ones. Values are in the instrument's quote units; `pct` is a FRACTION
/// (`0.10` = 10%), not basis points and not a percent number.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PriceCollar {
    /// fraction of the mark the price may deviate by, e.g. `0.10` ⇒ ±10%
    pub percent: f64,
    /// absolute band floor in quote units, e.g. `0.02` ⇒ always at least ±0.02
    pub abs_floor: f64,
}

impl PriceCollar {
    /// `max(pct × mark, abs_floor)` — the half-width of the admissible price band around `mark`.
    /// Callers only ever reach this with a finite, positive `mark` (the gate skips otherwise).
    ///
    /// TOTAL AND NON-NEGATIVE BY CONSTRUCTION: each half is clamped to `0.0` unless finite and
    /// strictly positive. The gate's test is `|p − mark| > band`, so a negative or `NaN` band from
    /// a garbage config would make this opt-in knob a TOTAL KILL SWITCH denying every priced order;
    /// clamped, the worst is a `0.0` band (an un-configured collar is `None`, not a zero band).
    #[inline]
    pub fn band(&self, mark: f64) -> f64 {
        // each half contributes nothing unless it is finite AND strictly positive
        let sane = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
        // `mark` is finite and > 0 at every call site, so `pct * mark` is finite and >= 0.0.
        (sane(self.percent) * mark).max(sane(self.abs_floor))
    }
}

/// One symbol's row in [`SymbolRows`]: its grid row, its margin rate and its collar, each with the sequence it was
/// first written at (its place in its map's order on the wire), `None` while the symbol has none.
#[derive(Debug, Clone)]
struct SymbolRow {
    symbol: Symbol,
    grid: Option<(u64, SymbolGrid)>,
    initial_margin: Option<(u64, f64)>,
    collar: Option<(u64, PriceCollar)>,
}

/// **[`RiskLimits`]' per-symbol rows: one dense store, read by number** (the module doc). Each symbol has ONE row,
/// appended on its first fact and never dropped or moved, so a number a caller kept ([`Self::number_of`]) names the
/// same symbol's row for the store's life; a caller confirms it with [`Self::is_row_of`], one compare of the handle.
/// A fact written again keeps its place in its map's order, a removed one empties its slot, and one written after
/// a removal goes to the end of its map's order: an `IndexMap`'s `insert` and `shift_remove`, which the wire keeps.
/// Equality is the three maps' (order-insensitive, as an `IndexMap`'s), never the rows' layout.
#[derive(Debug, Clone, Default)]
pub struct SymbolRows {
    rows: Vec<SymbolRow>,
    /// Each row's number under its handle's ADDRESS (`Symbol::as_str`'s pointer, one per text in this process's
    /// table), sorted by address: what [`Self::number_of`] binary-searches, so a caller holding no kept number finds a
    /// row in `log2(rows)` integer compares, reading no text and hashing nothing. Written only beside `rows`.
    by_address: Vec<(usize, usize)>,
    /// The sequence the next fact written for the first time takes.
    next: u64,
    /// How many rows hold a grid row, a margin rate and a collar: whether each map of the wire is empty.
    held: [usize; 3],
}

/// The address a handle is filed under in [`SymbolRows::by_address`]: its text's, which this process's table holds
/// once per text (`vike_marketdata::Symbol::new` hands out that one entry), so two handles of one text share it.
fn address_of(symbol: Symbol) -> usize {
    symbol.as_str().as_ptr() as usize
}

/// [`SymbolRows::held`]'s index of each fact.
const GRID: usize = 0;
const MARGIN: usize = 1;
const COLLAR: usize = 2;

impl SymbolRows {
    /// Whether the store holds no fact at all: what three empty maps were (a row emptied by removals holds none).
    /// `#[inline]`, as [`Self::holds_grids`]: both are read across crates (the gate's per-order row find, the core's
    /// grid lend), where thin LTO may leave such a leaf uninlined.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.held == [0; 3]
    }

    /// Whether any symbol has a grid row.
    #[inline]
    pub fn holds_grids(&self) -> bool {
        self.held[GRID] != 0
    }

    /// Whether any symbol has a margin rate.
    pub fn holds_initial_margins(&self) -> bool {
        self.held[MARGIN] != 0
    }

    /// Whether any symbol has a collar.
    pub fn holds_collars(&self) -> bool {
        self.held[COLLAR] != 0
    }

    /// **Whether every fact the store holds is a grid row that rounds and floors nothing else**: no margin rate, no
    /// collar, and each grid row states a tick or a lot at most (no floor, no admission, no banded grid). What
    /// [`RiskLimits::arms_grid_alone`] reads of the rows; the destructuring makes a new grid field a compile error here
    /// until it is counted.
    ///
    /// How often: once per write of the limits (the gate keeps the answer), never per order.
    pub fn holds_grids_alone(&self) -> bool {
        self.held[MARGIN] == 0
            && self.held[COLLAR] == 0
            && self.rows.iter().all(|row| {
                row.grid.as_ref().is_none_or(|(_, grid)| {
                    let SymbolGrid {
                        tick_size: _,
                        lot_size: _,
                        min_notional,
                        min_qty,
                        on_demand,
                        tick_bands,
                    } = grid;
                    min_notional.is_none()
                        && min_qty.is_none()
                        && !on_demand
                        && tick_bands.is_none()
                })
            })
    }

    /// The number of `symbol`'s row, found by its handle's address ([`Self::by_address`]: a binary search over
    /// integers; no text read, nothing hashed). `None` when the symbol never had a fact. The handle is this process's
    /// (every symbol the engine holds is: a decode, an admission, a command or a bar interns it here); a debug build
    /// checks the answer against the compare by text.
    pub fn number_of(&self, symbol: Symbol) -> Option<usize> {
        let address = address_of(symbol);
        let found = self
            .by_address
            .binary_search_by_key(&address, |&(at, _)| at)
            .ok()
            .map(|i| self.by_address[i].1);
        debug_assert_eq!(
            found,
            self.rows.iter().position(|row| row.symbol == symbol),
            "`{symbol}`'s handle is not this process's table's"
        );
        found
    }

    /// Whether row `n` is `symbol`'s: a kept number confirmed by one compare of the handle.
    pub fn is_row_of(&self, n: usize, symbol: Symbol) -> bool {
        self.rows.get(n).is_some_and(|row| row.symbol == symbol)
    }

    /// `symbol`'s row, appended at the end when it has none (found by the compare by text here, the cold door every
    /// write goes through, so one text never takes two rows), its address filed beside it.
    fn row_mut(&mut self, symbol: Symbol) -> &mut SymbolRow {
        let n = match self.rows.iter().position(|row| row.symbol == symbol) {
            Some(n) => n,
            None => {
                let n = self.rows.len();
                let row = SymbolRow { symbol, grid: None, initial_margin: None, collar: None };
                self.rows.push(row);
                let address = address_of(symbol);
                let at = self.by_address.partition_point(|&(filed, _)| filed < address);
                self.by_address.insert(at, (address, n));
                n
            }
        };
        &mut self.rows[n]
    }

    /// Write `value` into fact `kind` of `symbol`'s row (`slot`): in place when the row holds it, so its place in
    /// its map's order stands, else at the next sequence.
    fn write<V>(
        &mut self,
        symbol: Symbol,
        value: V,
        kind: usize,
        slot: fn(&mut SymbolRow) -> &mut Option<(u64, V)>,
    ) {
        let next = self.next;
        let fact = slot(self.row_mut(symbol));
        let new = fact.is_none();
        match fact {
            Some((_, held)) => *held = value,
            None => *fact = Some((next, value)),
        }
        if new {
            self.next += 1;
            self.held[kind] += 1;
        }
    }

    /// Empty fact `kind` of `symbol`'s row (`slot`); its row stays, so every kept number stands.
    fn erase<V>(
        &mut self,
        symbol: Symbol,
        kind: usize,
        slot: fn(&mut SymbolRow) -> &mut Option<(u64, V)>,
    ) -> Option<V> {
        let n = self.number_of(symbol)?;
        let taken = slot(&mut self.rows[n]).take().map(|(_, value)| value);
        if taken.is_some() {
            self.held[kind] -= 1;
        }
        taken
    }

    /// Every symbol's fact `slot`, in its map's order (the sequence each was first written at).
    fn ordered<V: Clone>(&self, slot: fn(&SymbolRow) -> &Option<(u64, V)>) -> Vec<(Symbol, V)> {
        let mut facts: Vec<(u64, Symbol, V)> = self
            .rows
            .iter()
            .filter_map(|row| slot(row).as_ref().map(|(seq, v)| (*seq, row.symbol, v.clone())))
            .collect();
        facts.sort_unstable_by_key(|(seq, ..)| *seq);
        facts.into_iter().map(|(_, symbol, v)| (symbol, v)).collect()
    }

    /// Write `symbol`'s grid row (an admission's, a declared leg's).
    pub fn set_grid(&mut self, symbol: Symbol, row: SymbolGrid) {
        self.write(symbol, row, GRID, |r| &mut r.grid);
    }

    /// Remove `symbol`'s grid row, answering it.
    pub fn remove_grid(&mut self, symbol: Symbol) -> Option<SymbolGrid> {
        self.erase(symbol, GRID, |r| &mut r.grid)
    }

    /// `symbol`'s grid row.
    pub fn grid(&self, symbol: Symbol) -> Option<&SymbolGrid> {
        let row = &self.rows[self.number_of(symbol)?];
        row.grid.as_ref().map(|(_, g)| g)
    }

    /// Every grid row, in the map's order.
    pub fn grids(&self) -> Vec<(Symbol, SymbolGrid)> {
        self.ordered(|r| &r.grid)
    }

    /// Remove every grid row.
    pub fn clear_grids(&mut self) {
        for row in &mut self.rows {
            row.grid = None;
        }
        self.held[GRID] = 0;
    }

    /// Write `symbol`'s margin rate (`Command::SetMargin`'s, an admission's).
    pub fn set_initial_margin(&mut self, symbol: Symbol, rate: f64) {
        self.write(symbol, rate, MARGIN, |r| &mut r.initial_margin);
    }

    /// [`Self::set_initial_margin`] of a symbol named as TEXT (`Command::SetMargin`'s): interned here, the text's one
    /// door.
    pub fn set_initial_margin_named(&mut self, symbol: &str, rate: f64) {
        self.set_initial_margin(Symbol::new(symbol), rate);
    }

    /// Write `symbol`'s margin rate only when it has none (a restore under a row the mount already holds).
    pub fn set_initial_margin_if_absent(&mut self, symbol: Symbol, rate: f64) {
        if self.initial_margin(symbol).is_none() {
            self.set_initial_margin(symbol, rate);
        }
    }

    /// Remove `symbol`'s margin rate, answering it.
    pub fn remove_initial_margin(&mut self, symbol: Symbol) -> Option<f64> {
        self.erase(symbol, MARGIN, |r| &mut r.initial_margin)
    }

    /// `symbol`'s margin rate.
    pub fn initial_margin(&self, symbol: Symbol) -> Option<f64> {
        self.rows[self.number_of(symbol)?].initial_margin.map(|(_, rate)| rate)
    }

    /// Every margin rate, in the map's order.
    pub fn initial_margins(&self) -> Vec<(Symbol, f64)> {
        self.ordered(|r| &r.initial_margin)
    }

    /// Every margin rate, in the rows' order (not the map's), allocating nothing: for a fold that reads no order (the
    /// published snapshot's most conservative rate).
    pub fn initial_margin_rates(&self) -> impl Iterator<Item = f64> + '_ {
        self.rows.iter().filter_map(|row| row.initial_margin.map(|(_, rate)| rate))
    }

    /// Remove every margin rate.
    pub fn clear_initial_margins(&mut self) {
        for row in &mut self.rows {
            row.initial_margin = None;
        }
        self.held[MARGIN] = 0;
    }

    /// Write `symbol`'s collar.
    pub fn set_collar(&mut self, symbol: Symbol, collar: PriceCollar) {
        self.write(symbol, collar, COLLAR, |r| &mut r.collar);
    }

    /// `symbol`'s collar.
    pub fn collar(&self, symbol: Symbol) -> Option<PriceCollar> {
        self.rows[self.number_of(symbol)?].collar.map(|(_, collar)| collar)
    }

    /// Every collar, in the map's order.
    pub fn collars(&self) -> Vec<(Symbol, PriceCollar)> {
        self.ordered(|r| &r.collar)
    }
}

impl PartialEq for SymbolRows {
    /// The three maps', each order-insensitive as an `IndexMap`'s: the same facts for the same symbols, whatever
    /// the rows' layout or the order they were written in.
    fn eq(&self, other: &Self) -> bool {
        fn same<V: PartialEq>(a: Vec<(Symbol, V)>, b: Vec<(Symbol, V)>) -> bool {
            a.len() == b.len() && a.iter().all(|(s, v)| b.iter().any(|(t, w)| t == s && w == v))
        }
        same(self.grids(), other.grids())
            && same(self.initial_margins(), other.initial_margins())
            && same(self.collars(), other.collars())
    }
}

/// **[`RiskLimits`]' serde shape**, field for field in its order and with the attributes it carried when it derived
/// its own serde: the per-symbol rows as the three text-keyed maps they were, each in its own order. The bytes are
/// a JOURNAL format (`crates/vike-execution/src/engine_snapshot/tests.rs`'s
/// `risk_limits_canonical_bytes_are_pinned_off_and_fully_armed` pins them); each field's reason is on its
/// `RiskLimits` twin.
#[derive(serde::Serialize, serde::Deserialize)]
struct RiskLimitsWire {
    tick_size: Option<f64>,
    lot_size: Option<f64>,
    min_notional: Option<f64>,
    min_qty: Option<f64>,
    max_notional_per_order: Option<f64>,
    max_total_exposure: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_account_exposure: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_sizing_equity: Option<f64>,
    max_orders_per_window: Option<usize>,
    window_ms: i64,
    max_leverage: Option<f64>,
    block_reduce_only_overshoot: bool,
    initial_margin_requirement: Option<f64>,
    #[serde(default)]
    initial_margin_by_symbol: IndexMap<String, f64>,
    required_free_buying_power_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_slippage_bps: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    require_fillable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    price_collar: Option<PriceCollar>,
    #[serde(default, skip_serializing_if = "is_empty_collar_map")]
    collar_by_symbol: IndexMap<String, PriceCollar>,
    #[serde(default, skip_serializing_if = "is_empty_grid_map")]
    grid_by_symbol: IndexMap<String, SymbolGrid>,
    #[serde(default, skip_serializing_if = "is_false")]
    deny_unadmitted_symbols: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open_positions_max: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open_long_max: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open_short_max: Option<u16>,
}

/// Each fact as its map's text-keyed entry, in the map's order.
fn wire_map<V>(facts: Vec<(Symbol, V)>) -> IndexMap<String, V> {
    facts.into_iter().map(|(symbol, v)| (symbol.as_str().to_owned(), v)).collect()
}

impl serde::Serialize for RiskLimits {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rows = &self.symbol_rows;
        let wire = RiskLimitsWire {
            tick_size: self.tick_size,
            lot_size: self.lot_size,
            min_notional: self.min_notional,
            min_qty: self.min_qty,
            max_notional_per_order: self.max_notional_per_order,
            max_total_exposure: self.max_total_exposure,
            max_account_exposure: self.max_account_exposure,
            max_sizing_equity: self.max_sizing_equity,
            max_orders_per_window: self.max_orders_per_window,
            window_ms: self.window_ms,
            max_leverage: self.max_leverage,
            block_reduce_only_overshoot: self.block_reduce_only_overshoot,
            initial_margin_requirement: self.initial_margin_requirement,
            initial_margin_by_symbol: wire_map(rows.initial_margins()),
            required_free_buying_power_percent: self.required_free_buying_power_percent,
            max_slippage_bps: self.max_slippage_bps,
            require_fillable: self.require_fillable,
            price_collar: self.price_collar,
            collar_by_symbol: wire_map(rows.collars()),
            grid_by_symbol: wire_map(rows.grids()),
            deny_unadmitted_symbols: self.deny_unadmitted_symbols,
            open_positions_max: self.open_positions_max,
            open_long_max: self.open_long_max,
            open_short_max: self.open_short_max,
        };
        serde::Serialize::serialize(&wire, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for RiskLimits {
    /// The wire's maps read into the store, each key interned once here (the text's one door), grids first: each
    /// map's facts take sequences in its own order, so writing the limits back gives the bytes read.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let w = <RiskLimitsWire as serde::Deserialize>::deserialize(deserializer)?;
        let mut symbol_rows = SymbolRows::default();
        for (symbol, row) in w.grid_by_symbol {
            symbol_rows.set_grid(Symbol::new(&symbol), row);
        }
        for (symbol, rate) in w.initial_margin_by_symbol {
            symbol_rows.set_initial_margin(Symbol::new(&symbol), rate);
        }
        for (symbol, collar) in w.collar_by_symbol {
            symbol_rows.set_collar(Symbol::new(&symbol), collar);
        }
        Ok(RiskLimits {
            tick_size: w.tick_size,
            lot_size: w.lot_size,
            min_notional: w.min_notional,
            min_qty: w.min_qty,
            max_notional_per_order: w.max_notional_per_order,
            max_total_exposure: w.max_total_exposure,
            max_account_exposure: w.max_account_exposure,
            max_sizing_equity: w.max_sizing_equity,
            max_orders_per_window: w.max_orders_per_window,
            window_ms: w.window_ms,
            max_leverage: w.max_leverage,
            block_reduce_only_overshoot: w.block_reduce_only_overshoot,
            initial_margin_requirement: w.initial_margin_requirement,
            required_free_buying_power_percent: w.required_free_buying_power_percent,
            max_slippage_bps: w.max_slippage_bps,
            require_fillable: w.require_fillable,
            price_collar: w.price_collar,
            symbol_rows,
            deny_unadmitted_symbols: w.deny_unadmitted_symbols,
            open_positions_max: w.open_positions_max,
            open_long_max: w.open_long_max,
            open_short_max: w.open_short_max,
            tick_bands: None,
        })
    }
}

/// Gate configuration. All limits optional; `None` disables that check. Its serde is `RiskLimitsWire`'s.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RiskLimits {
    pub tick_size: Option<f64>,
    pub lot_size: Option<f64>,
    pub min_notional: Option<f64>,
    /// per-order minimum quantity floor (venue lot-size grid); checked on the lot-rounded qty.
    pub min_qty: Option<f64>,
    pub max_notional_per_order: Option<f64>,
    /// Cap on **ONE SYMBOL's** projected open notional at **ONE VENUE** — despite the name, NOT
    /// an account-wide, cross-symbol or cross-venue total.
    ///
    /// `check_inner`'s `over-max-exposure` lane is the only site that evaluates it, as
    /// `|ctx.position_size + side × qty| × ctx.mark_price × ctx.multiplier > cap`, and
    /// `vike_risk::RiskContext::position_size` is the signed position in the ORDER's symbol at this
    /// engine's own venue (`Engine::gate_position_size`). The gate holds no cross-symbol
    /// book and the mount builds one engine per venue, so an operator trading N symbols is
    /// protected by this number N times over and never once in aggregate: a number sized for a
    /// whole book is an N× weaker cap than they believe they set.
    ///
    /// The scope is MACHINE-PINNED: `crates/vike-execution/tests/risk/risk_lane_pricing.rs`'s
    /// `max_total_exposure_is_scoped_to_one_venue_and_one_symbol` proves a position in another
    /// symbol, or the same symbol at another venue, contributes NOTHING.
    ///
    /// **The field's name is deliberately KEPT**: it is a serde key (no `skip_serializing_if`) inside
    /// `vike_execution::EngineSnapshot`, whose canonical bytes feed `vike_execution::state_hash`
    /// across binary versions, so a rename changes every recorded hash. The operator's word moved
    /// instead: the `[risk]` key is `position_value_max` (`ProfileRisk::position_value_max`, the
    /// trading names of 2026-12-17), which says the cap is ONE position's. Same trade
    /// [`RiskLimits::max_leverage`] records.
    ///
    /// The account-AGGREGATE ceiling is a different lane, not a rename:
    /// [`RiskLimits::max_account_exposure`].
    pub max_total_exposure: Option<f64>,
    /// **Cap on the WHOLE ACCOUNT's projected gross open notional** — the axis
    /// [`RiskLimits::max_total_exposure`] is NAMED for and is not.
    ///
    /// Evaluated by `check_inner`'s `over-account-exposure` lane as `projected +
    /// ctx.account_exposure_excl_order > cap`, where `projected` is the per-symbol lane's identical
    /// term. The `risk` module doc says what "the account" is (one `(venue, AccountLabel)` ENGINE,
    /// with the shared-BOOK residual) and why the axis BYPASSES a covered reduce.
    ///
    /// **It can only ever REFUSE.** `None` (the default) skips the comparison and the producer
    /// skips the fold that feeds it.
    ///
    /// The operator writes it as the `policy.account_positions_value_max` row, NOT in a run profile's
    /// `[risk]` table: an account ceiling is a property of the BOX and its wallet, not of the
    /// strategy run pointed at it (`vike_config::Policy::account_positions_value_max` carries the
    /// argument; `vike_tradehub_core::AdapterPolicy` brings it here). One account's own
    /// `account.max_exposure` row (`vike-trader account set-exposure`) is folded in after it,
    /// and can only narrow it.
    ///
    /// ⚠ It is NOT part of `vike_tradehub_core::require_live_risk_budget`'s refusal, deliberately: a third
    /// mandatory cap would stop every existing live deployment from starting on upgrade. Absent
    /// stays absent, and loudly: `docs/ops/kill-switches.md` documents the key and
    /// `vike-trader config show` discloses it.
    ///
    /// SERDE: `skip_serializing_if` is LOAD-BEARING, for the reason on
    /// [`RiskLimits::max_slippage_bps`].
    pub max_account_exposure: Option<f64>,
    /// **The largest EQUITY FIGURE this engine's sizing and admission lanes may see**, in quote
    /// currency. `None` — the default — leaves `vike_execution::Engine::sizing_equity`
    /// bit-identical to `vike_execution::Engine::resolved_equity`.
    ///
    /// ⚠ **It is not a limit lane, and `check()` never reads it**: it bounds an INPUT the gate
    /// (and the sizer above it) is fed. It lives here because this is the per-engine risk
    /// configuration the mount already folds a policy onto, with the same `min` fold
    /// ([`RiskLimits::narrow_sizing_equity`]) as [`RiskLimits::max_account_exposure`].
    ///
    /// The operator writes it as the `policy.sizing_equity_max` row, NOT in `[risk]`, for the
    /// account ceiling's reason (`vike_config::Policy::sizing_equity_max`), and it is NOT part of
    /// `vike_tradehub_core::require_live_risk_budget`'s refusal for the same reason as that ceiling.
    ///
    /// SERDE: `skip_serializing_if` is LOAD-BEARING, for the reason on
    /// [`RiskLimits::max_slippage_bps`].
    pub max_sizing_equity: Option<f64>,
    pub max_orders_per_window: Option<usize>,
    pub window_ms: i64,
    /// The operator's DECLARED leverage cap, recorded for the snapshot/audit surface — NOT
    /// evaluated in `check()`. Enforcement is [`RiskLimits::initial_margin_requirement`], which the config
    /// edge derives from this same number (`initial_margin = 1.0 / leverage_max`, see `ProfileRisk`), so the
    /// two agree by construction (issue #822).
    ///
    /// FROZEN, deliberately NOT deleted: `RiskLimits` is serde-embedded in
    /// `vike_execution::EngineSnapshot`, whose canonical bytes feed
    /// `vike_execution::state_hash`. Removing the field changes that shape and, by
    /// `vike_journal`'s version contract, would force `MIN_READABLE_VERSION` up to `VERSION`,
    /// turning every existing journal into a cold-start error.
    pub max_leverage: Option<f64>,
    pub block_reduce_only_overshoot: bool,
    /// RUST-NATIVE (no Python twin — risk.py has no margin checks): initial-margin fraction (LEAN
    /// `1/leverage`, e.g. 0.1 ⇒ 10x). `Some` enables the pre-trade buying-power check with LEAN
    /// `BuyingPowerModel` semantics (covered reduce/close orders bypass; flips get the closing
    /// credit). `None` (default) = off.
    ///
    /// This is the INTERNAL STORAGE form only — the operator-facing name is `leverage_max`
    /// (`[risk] leverage_max = 10.0` in a profile TOML), converted by `ProfileRisk` at the config
    /// edge. `initial_margin_requirement` keeps its wire name because it is part of the
    /// `vike_execution::state_hash` surface; see [`RiskLimits::max_leverage`].
    pub initial_margin_requirement: Option<f64>,
    /// **The per-symbol rows** ([`SymbolRows`], the module doc), one dense store of three facts per symbol, each
    /// on the wire as the map it always was:
    /// - **`initial_margin_by_symbol`**: the per-symbol initial-margin override (`1/leverage`), set live via
    ///   `Command::SetMargin` or by a symbol's admission stating its own rate
    ///   (`SymbolAdmission::initial_margin_requirement`; `None` there removes the row). Falls back to
    ///   `initial_margin_requirement` (the venue default) when a symbol is absent; empty by default. Written even
    ///   when empty: its `{}` predates the determinism fence and is baked into the pinned hash.
    /// - **`collar_by_symbol`**: the per-symbol price-collar override, falling back to
    ///   [`RiskLimits::price_collar`] (the venue default) when a symbol is absent. SKIPPED when empty, same reason
    ///   as `price_collar`.
    /// - **`grid_by_symbol`**: the per-symbol PRICE/SIZE GRID overrides (see [`SymbolGrid`]) — the precondition for
    ///   admitting an order in a symbol other than the engine's own. Empty means every order is rounded onto the
    ///   scalars above. SKIPPED when empty, same determinism-fence reason.
    pub symbol_rows: SymbolRows,
    /// LEAN `RequiredFreeBuyingPowerPercent` haircut on equity, a FRACTION (0.0 default): the
    /// `[risk] equity_reserve_percent` divided by 100 (`ProfileRisk::equity_reserve_fraction`).
    pub required_free_buying_power_percent: f64,
    /// OPT-IN pre-trade market-impact budget in basis points vs mid, evaluated against the
    /// DISPLAYED book (see the module doc). `None` (default) = off: no book is ever walked.
    /// Only consulted by `vike_risk::RiskGate::check_with_book` with a book.
    ///
    /// SERDE: `skip_serializing_if` is LOAD-BEARING, not cosmetic. `RiskLimits` is embedded in
    /// `vike_execution::EngineSnapshot`, whose canonical `serde_json` bytes feed
    /// `vike_execution::state_hash` — the journal determinism fence, compared ACROSS
    /// BINARY VERSIONS. Emitting `"max_slippage_bps":null` would change that hash for every
    /// snapshot with the knob OFF, so a journal recorded before this field existed would fail
    /// replay's fence with a spurious "replayed hash != recorded". Off ⇒ absent ⇒ same bytes.
    /// Every other skipped field below and above cites this paragraph.
    pub max_slippage_bps: Option<f64>,
    /// OPT-IN own knob (default `false`): deny when displayed depth cannot cover the full order
    /// size, regardless of `max_slippage_bps`. Either knob alone arms the book walk.
    ///
    /// SERDE: `skip_serializing_if` is load-bearing (see [`RiskLimits::max_slippage_bps`]).
    pub require_fillable: bool,
    /// OPT-IN fat-finger PRICE COLLAR — the venue-wide default band (the `risk` module doc's
    /// collar section). `None` (default) = the axis does not exist.
    ///
    /// SERDE: `skip_serializing_if` is load-bearing (see [`RiskLimits::max_slippage_bps`]).
    pub price_collar: Option<PriceCollar>,
    /// **Fail closed on symbols**: when set, the engine DENIES (`symbol-not-admitted`) any order whose
    /// symbol is neither the engine's own nor one it was told about (`extra_symbols`: a declared leg,
    /// a combo leg, or a `Command::AdmitSymbol` admission). Without it an order on an unadmitted
    /// symbol is rounded onto the MOUNTED symbol's scalars (see [`RiskLimits::grid_for`]) and signed,
    /// which is the defect decision 0173 closes. The mount sets it for the venues whose adapter signs
    /// each order on its own symbol (`vike_tradehub_core::AdapterPolicy::fail_closed_symbol_venues`); a venue that signs the
    /// mounted symbol whatever the order names keeps it off and is guarded at the node's door.
    ///
    /// SERDE: `skip_serializing_if` is LOAD-BEARING, for the reason on
    /// [`RiskLimits::max_slippage_bps`].
    pub deny_unadmitted_symbols: bool,
    /// **How many symbols the ACCOUNT may hold open at once** (RISK-10), whatever side and whoever opened them:
    /// a symbol holds a slot while the account holds a position on it at this engine's venue or a live order on it
    /// still commits a quantity. An order that is not a covered reduce is refused `over-open-positions` when it would
    /// take a NEW symbol past it; one on a symbol already open passes at the limit. `None` (the default) is no limit.
    /// The `[risk]` key `open_positions_max` (`ProfileRisk::open_positions_max`). The new keys of this struct read
    /// subject first; the older `max_*` keep their names only because a journal already holds them.
    ///
    /// SERDE: `skip_serializing_if` is LOAD-BEARING, for the reason on
    /// [`RiskLimits::max_slippage_bps`]; the journal's row holds the three at the end of its field list.
    ///
    /// `u16`, not `usize`, for the three: they sit in the hot engine's limits (`vike_core`'s `CoreHot` size fence),
    /// where three `Option<usize>` would cost 48 bytes and three `Option<u16>` one word; no account holds 65 535
    /// symbols.
    pub open_positions_max: Option<u16>,
    /// [`Self::open_positions_max`]'s long twin: how many symbols may hold a LONG slot (a long position, or a live buy
    /// that commits a quantity); a buy on a new long symbol past it is refused `over-open-long`.
    pub open_long_max: Option<u16>,
    /// [`Self::open_positions_max`]'s short twin: how many symbols may hold a SHORT slot; a sell on a new short symbol
    /// past it is refused `over-open-short`.
    pub open_short_max: Option<u16>,
    /// The MOUNTED symbol's banded price grid ([`SymbolGrid::tick_bands`]'s twin of the scalars above), set by
    /// [`RiskLimits::from_properties`]; `None` for every grid that is not banded. NOT on the wire
    /// (`RiskLimitsWire`), so a journal's bytes and `vike_execution::state_hash` are what they were; limits read back
    /// from one hold none until the mount's start states the grid again.
    pub tick_bands: Option<crate::GridTickBands>,
}

impl RiskLimits {
    /// The price/size grid to judge an order in `symbol` on: its per-symbol override resolved
    /// field-by-field over the engine's scalars (the scalars verbatim when no override exists).
    /// Field-by-field is deliberate: a half-specified grid must not be a way to disable a floor.
    #[inline]
    pub fn grid_for(&self, symbol: Symbol) -> Grid {
        self.grid_over(self.grid_row(symbol))
    }

    /// **The lot `symbol` is held to**: [`Self::grid_for`]'s `lot_size`, for a reader of the lot alone (a fill's fold,
    /// per fill). While no row holds a grid it is the mounted symbol's lot, read with no row looked up and no grid built.
    #[inline]
    pub fn lot_for(&self, symbol: Symbol) -> Option<f64> {
        let lot = if self.symbol_rows.holds_grids() { self.row_lot(symbol) } else { self.lot_size };
        debug_assert_eq!(lot.map(f64::to_bits), self.grid_for(symbol).lot_size.map(f64::to_bits));
        lot
    }

    /// [`Self::lot_for`] while a row holds a grid, out of line: a fold reading the lot carries no row find.
    #[inline(never)]
    fn row_lot(&self, symbol: Symbol) -> Option<f64> {
        self.grid_for(symbol).lot_size
    }

    /// **Whether [`Self::lot_for`] is `Some` for any symbol**: the mounted symbol's lot, or a row's grid stating one.
    /// The gate keeps the answer between writes of the limits (`vike_risk::RiskGate::holds_lot`), so a fill on limits
    /// that hold none tests one byte.
    pub fn holds_lot(&self) -> bool {
        self.lot_size.is_some()
            || self
                .symbol_rows
                .rows
                .iter()
                .any(|r| r.grid.as_ref().is_some_and(|(_, g)| g.lot_size.is_some()))
    }

    /// **The number of an order's row in [`Self::symbol_rows`]**, the gate's per-order find: the kept number
    /// `hint` when that row is the symbol's (one compare of the handle), else the row found by that compare over
    /// the rows; `None` when the symbol has no row, and at once, reading nothing, while the store holds no fact.
    pub fn row_number(&self, hint: Option<usize>, symbol: Symbol) -> Option<usize> {
        if self.symbol_rows.is_empty() {
            return None;
        }
        match hint {
            Some(n) if self.symbol_rows.is_row_of(n, symbol) => Some(n),
            _ => self.symbol_rows.number_of(symbol),
        }
    }

    /// **Everything these limits say about the symbol of row `n`** ([`SymbolLimits`]; `None`: a symbol with no row),
    /// read by number: its grid ([`Self::grid_for`]'s resolution), whether that grid row is an admission's, its collar
    /// and its margin rate, each falling back as its own door does ([`Self::collar_for`],
    /// [`Self::initial_margin_for`]).
    pub fn symbol_limits_at(&self, n: Option<usize>) -> SymbolLimits {
        let row = n.and_then(|n| self.symbol_rows.rows.get(n));
        let grid = row.and_then(|r| r.grid.as_ref()).map(|(_, g)| g);
        SymbolLimits {
            grid: self.grid_over(grid),
            on_demand: grid.is_some_and(|g| g.on_demand),
            collar: row.and_then(|r| r.collar).map(|(_, c)| c).or(self.price_collar),
            initial_margin: row
                .and_then(|r| r.initial_margin)
                .map(|(_, rate)| rate)
                .or(self.initial_margin_requirement),
        }
    }

    /// [`Self::symbol_limits_at`] of a symbol found with no kept number ([`Self::row_number`] without a hint): the
    /// door of a caller that keeps none (an operator's order, a modify, a combo leg).
    pub fn symbol_limits(&self, symbol: Symbol) -> SymbolLimits {
        self.symbol_limits_at(self.row_number(None, symbol))
    }

    /// [`Self::symbol_rows`]' own grid row of `symbol`, `None` when it has none: the row itself (whether it is an
    /// admission's, its own lot); nothing read while the store holds no fact.
    pub fn grid_row(&self, symbol: Symbol) -> Option<&SymbolGrid> {
        let row = self.symbol_rows.rows.get(self.row_number(None, symbol)?)?;
        row.grid.as_ref().map(|(_, g)| g)
    }

    /// **The banded price grid an order in `symbol` is judged on** ([`SymbolGrid::tick_bands`]): its row's own when the
    /// row states its tick (an admitted row's grid is whole), else the mounted symbol's ([`Self::tick_bands`]), as the
    /// tick falls back ([`Self::grid_for`]). The gate asks it only of limits that hold a banded grid
    /// ([`Self::holds_tick_bands`]), so an order on any other looks no row up for it.
    pub fn tick_bands_for(&self, symbol: Symbol) -> Option<crate::GridTickBands> {
        match self.grid_row(symbol) {
            Some(g) if g.on_demand || g.tick_size.is_some() => g.tick_bands,
            _ => self.tick_bands,
        }
    }

    /// **Whether these limits hold a banded price grid at all**, the mounted symbol's or a row's: the gate keeps the
    /// answer between writes of them (`vike_risk::GateLimits`), so an order on limits that hold none tests one byte.
    pub fn holds_tick_bands(&self) -> bool {
        self.tick_bands.is_some()
            || self
                .symbol_rows
                .rows
                .iter()
                .any(|r| r.grid.as_ref().is_some_and(|(_, g)| g.tick_bands.is_some()))
    }

    /// The grid of a symbol whose row in [`Self::symbol_rows`] is `row`: [`Self::grid_for`]'s resolution.
    fn grid_over(&self, row: Option<&SymbolGrid>) -> Grid {
        match row {
            None => Grid {
                tick_size: self.tick_size,
                lot_size: self.lot_size,
                min_notional: self.min_notional,
                min_qty: self.min_qty,
            },
            // An ADMITTED symbol's row is its whole grid: a field the venue publishes none of is
            // unconstrained, NEVER the mounted symbol's number (decision 0173; `admit_symbol`
            // requires the tick and the lot, the two a rounding needs).
            Some(g) if g.on_demand => Grid {
                tick_size: g.tick_size,
                lot_size: g.lot_size,
                min_notional: g.min_notional,
                min_qty: g.min_qty,
            },
            // A DECLARED row (a strategy leg's) inherits the mount's tick and lot it states none of, never a
            // floor: the mounted symbol's minimum is no minimum of another instrument ([`SymbolGrid`]'s doc).
            Some(g) => Grid {
                tick_size: g.tick_size.or(self.tick_size),
                lot_size: g.lot_size.or(self.lot_size),
                min_notional: g.min_notional,
                min_qty: g.min_qty,
            },
        }
    }

    /// The size step `symbol` has OF ITS OWN, for a comparison that must never borrow another symbol's: the
    /// `mounted` symbol's lot ([`Self::grid_for`]'s), the lot of a symbol's own grid row in
    /// [`Self::symbol_rows`], and `None` for any other symbol (where [`Self::grid_for`] answers with the
    /// MOUNTED symbol's lot, too coarse to round on or too fine). Two readers: reconcile's spot dust rule, and the
    /// mount's re-statement of its lot to the client on a grid move, which re-states each extra symbol with no lot of
    /// its own (`crates/vike-execution/src/execution_engine/queries.rs`'s `admit_symbol`).
    pub fn own_lot_size(&self, symbol: Symbol, mounted: Symbol) -> Option<f64> {
        if symbol == mounted {
            self.grid_for(symbol).lot_size
        } else {
            self.grid_row(symbol).and_then(|g| g.lot_size)
        }
    }

    pub fn new() -> Self {
        RiskLimits { window_ms: 1000, ..Default::default() }
    }

    /// **Whether these limits arm no lane of the pre-trade gate**: every ceiling, grid, collar, margin and book knob
    /// at its default, `window_ms` alone free (it only shapes the throttle `max_orders_per_window` arms). The gate
    /// keeps the answer between writes (`vike_risk::GateLimits`, whose every write borrow forgets it); the
    /// destructuring of [`Self::arms_grid_alone`], which this is with no grid at all, makes a new field a compile error
    /// until it is counted. `vike_execution`'s gate builds only the context such limits read when this holds
    /// (`Engine::gate_verdict`).
    pub fn arms_nothing(&self) -> bool {
        self.tick_size.is_none()
            && self.lot_size.is_none()
            && self.symbol_rows.is_empty()
            && self.arms_grid_alone()
    }

    /// **Whether these limits arm no lane of the pre-trade gate but the grid's rounding**: [`Self::arms_nothing`] with
    /// the engine's tick and lot free and grid rows that state a tick or a lot at most
    /// ([`SymbolRows::holds_grids_alone`]). Such limits put an order's prices on the tick and its size on the lot and
    /// refuse nothing an unarmed gate would not (`vike_risk`'s `RiskGate::modify_terms_on_grid`, which reads the
    /// answer the gate keeps). The destructuring makes a new field a compile error here until it is counted.
    ///
    /// How often: once per write of the limits (the gate keeps the answer), never per order.
    pub fn arms_grid_alone(&self) -> bool {
        let RiskLimits {
            tick_size: _,
            lot_size: _,
            min_notional,
            min_qty,
            max_notional_per_order,
            max_total_exposure,
            max_account_exposure,
            max_sizing_equity,
            max_orders_per_window,
            window_ms: _,
            max_leverage,
            block_reduce_only_overshoot,
            initial_margin_requirement,
            symbol_rows,
            required_free_buying_power_percent,
            max_slippage_bps,
            require_fillable,
            price_collar,
            deny_unadmitted_symbols,
            open_positions_max,
            open_long_max,
            open_short_max,
            tick_bands,
        } = self;
        // COST: one test a knob, in place: an array of them built per verdict first cost a store a knob
        min_notional.is_none()
            && min_qty.is_none()
            && max_notional_per_order.is_none()
            && max_total_exposure.is_none()
            && max_account_exposure.is_none()
            && max_sizing_equity.is_none()
            && max_leverage.is_none()
            && initial_margin_requirement.is_none()
            && max_slippage_bps.is_none()
            && max_orders_per_window.is_none()
            && price_collar.is_none()
            && open_positions_max.is_none()
            && open_long_max.is_none()
            && open_short_max.is_none()
            && tick_bands.is_none()
            && !block_reduce_only_overshoot
            && !require_fillable
            && !deny_unadmitted_symbols
            && *required_free_buying_power_percent == 0.0
            && symbol_rows.holds_grids_alone()
    }

    /// **Whether one of the three open-position limits is stated** ([`Self::open_positions_max`],
    /// [`Self::open_long_max`], [`Self::open_short_max`]): what arms the gate's open-position lane and what makes the
    /// engine gather that lane's counts (`vike_risk::RiskContext::open_positions_excl_symbol`). Three `None` tests.
    #[inline]
    #[must_use]
    pub fn arms_open_positions(&self) -> bool {
        self.open_positions_max.is_some()
            || self.open_long_max.is_some()
            || self.open_short_max.is_some()
    }

    /// **Fold an ACCOUNT ceiling in so that it can only ever NARROW** — `min` when both sides carry
    /// a number, the one that exists when only one does, `None` when neither.
    ///
    /// The arming sites (`vike_tradehub_core::make_engine_for_account`, and the paper assembly beside it)
    /// go through here rather than assigning the field: "it can only ever refuse" must be a
    /// property of the OPERATION, not of nobody else writing the field. A plain assignment would
    /// silently erase a later conservative default or a second fold, including a `Some`
    /// overwritten with `None` — and there IS a second fold: the box-wide figure first, then the
    /// account row's own `max_exposure`.
    pub fn narrow_account_exposure(&mut self, cap: Option<f64>) {
        self.max_account_exposure = match (self.max_account_exposure, cap) {
            (Some(held), Some(incoming)) => Some(held.min(incoming)),
            (held, incoming) => held.or(incoming),
        };
    }

    /// **Fold a SIZING-EQUITY ceiling in so that it can only ever LOWER the figure** — the exact
    /// twin of [`Self::narrow_account_exposure`], for the identical reason; the arming sites go
    /// through here rather than assigning [`RiskLimits::max_sizing_equity`].
    ///
    /// ⚠ **"Lower" is conservative HERE and nowhere else on this struct**, which is why the seam
    /// that consumes this field is a separate resolver rather than a substitution:
    /// `vike_execution::Engine::sizing_equity` applies it and
    /// `vike_execution::Engine::resolved_equity` — what the margin-CALL sweep judges against —
    /// does not. A `min` that reached the liquidation decision would be strictly destructive.
    pub fn narrow_sizing_equity(&mut self, cap: Option<f64>) {
        self.max_sizing_equity = match (self.max_sizing_equity, cap) {
            (Some(held), Some(incoming)) => Some(held.min(incoming)),
            (held, incoming) => held.or(incoming),
        };
    }

    /// Resolve the initial-margin fraction for `symbol`: the per-symbol override if present,
    /// else the venue default `initial_margin_requirement`, else `None` (buying-power gate off). Its row is found by
    /// the handle ([`SymbolRows::number_of`]), no text read; nothing read while the store holds no fact.
    #[inline]
    pub fn initial_margin_for(&self, symbol: Symbol) -> Option<f64> {
        self.initial_margin_at(self.row_number(None, symbol))
    }

    /// The margin rate of the symbol of row `n` (`None`: a symbol with no row), falling back to the engine-wide rate.
    fn initial_margin_at(&self, n: Option<usize>) -> Option<f64> {
        let row = n.and_then(|n| self.symbol_rows.rows.get(n));
        row.and_then(|r| r.initial_margin).map(|(_, rate)| rate).or(self.initial_margin_requirement)
    }

    /// Resolve the fat-finger price collar for `symbol`: the per-symbol override if present, else
    /// the venue default [`RiskLimits::price_collar`], else `None` (the axis is off). Same
    /// override-then-default shape as [`RiskLimits::initial_margin_for`].
    #[inline]
    pub fn collar_for(&self, symbol: Symbol) -> Option<PriceCollar> {
        let row = self.row_number(None, symbol).map(|n| &self.symbol_rows.rows[n]);
        row.and_then(|r| r.collar).map(|(_, collar)| collar).or(self.price_collar)
    }

    /// Build limits from a venue's fetched instrument grid (`0.0` fields = unconstrained → None).
    /// tick_size→tick_size, step_size→lot_size, min_qty→min_qty, min_notional→min_notional; other
    /// knobs inherit `new()` defaults (window_ms=1000, everything else off).
    pub fn from_properties(f: &crate::SymbolProperties) -> Self {
        use crate::nz_step as nz;
        RiskLimits {
            tick_size: nz(f.tick_size),
            lot_size: nz(f.step_size),
            min_notional: nz(f.min_notional),
            min_qty: nz(f.min_qty),
            tick_bands: f.tick_scheme.and_then(|s| s.bands()),
            ..RiskLimits::new()
        }
    }
}

#[path = "limits_tests.rs"]
#[cfg(test)]
mod limits_tests;
