//! The per-symbol terms an account books by: the contract value grid (sparse rows over a default),
//! its admission and release, and the default margin mode of a symbol.

use indexmap::IndexMap;
use vike_marketdata::Symbol;
use vike_model::{InstrumentKey, MarginMode};

use super::{Account, next_stamp, value_handles_of};

impl Account {
    /// What one unit of `symbol`'s quantity is worth (decision 0170): the listed value, else the
    /// `Linear` value of the legacy scalar default for an unlisted symbol. By the INTERNED symbol (an account
    /// position's key, a fill's, a bar series'): the grid ([`Self::value_handles`]), looked up by handle. No text
    /// is read.
    #[inline]
    pub fn contract_value_of_key(&self, symbol: Symbol) -> vike_model::ContractValue {
        // An account no admission valued (every backtest's) answers the default without the map's
        // out-of-line lookup: per position on every equity call.
        if self.value_handles.is_empty() {
            return vike_model::ContractValue::linear(self.default_unit);
        }
        self.value_handles
            .get(&symbol)
            .copied()
            .unwrap_or(vike_model::ContractValue::linear(self.default_unit))
    }

    /// Rebuild [`Self::value_handles`] from [`Self::values`] and draw a new [`Self::values_epoch`]: what every writer of
    /// `values` or of the fx book's symbols ends with (cold).
    pub(crate) fn sync_value_handles(&mut self) {
        self.value_handles = value_handles_of(&self.values);
        self.values_epoch = next_stamp();
        self.note_valuation_write();
    }

    /// The stamp of this account's contract values (the grid and the fx book's base units) as they stand: while it is
    /// what a caller saw, [`Self::contract_value_of_key`] and [`Self::base_value_of_key`] answer every symbol as they
    /// answered then. Unique in the process to one state: a clone carries its source's stamp only until either is
    /// written, and a restored or rebuilt account never shows a stamp seen before.
    #[inline]
    pub fn values_epoch(&self) -> u64 {
        self.values_epoch
    }

    /// [`Self::valuation_writes`]: unchanged since an earlier read, nothing a valuation of this account reads was
    /// written in between through the account's own methods.
    #[inline]
    #[must_use]
    pub fn valuation_writes(&self) -> u64 {
        self.valuation_writes
    }

    /// Count one write that can move a valuation ([`Self::valuation_writes`]): every mutating method a fold reaches
    /// calls it first.
    #[inline]
    pub(super) fn note_valuation_write(&mut self) {
        self.valuation_writes = self.valuation_writes.wrapping_add(1);
    }

    /// The whole per-symbol contract-value grid, shared by pointer-copy (`Arc::clone`). Exposed so a
    /// read-model can answer `contract_value_of` for a symbol the account holds NO position in (the
    /// deribit options confirm ticket prices a never-traded symbol's notional). A handle is
    /// never written through ([`Account::admit_contract_value`] is copy-on-write), so it never
    /// observes a partial update.
    pub fn contract_value_grid(
        &self,
    ) -> std::sync::Arc<IndexMap<String, vike_model::ContractValue>> {
        std::sync::Arc::clone(&self.values)
    }

    /// The fallback value `contract_value_of` returns for any symbol absent from the grid.
    pub fn contract_value_default(&self) -> vike_model::ContractValue {
        vike_model::ContractValue::linear(self.default_unit)
    }

    /// Install `symbol`'s contract value after construction — the one writer besides `new` and
    /// `restore`, called by `Engine::admit_symbol` (decision 0173). The grid stays SPARSE:
    /// a value equal to what an unlisted symbol reads is not stored (and removes a row an earlier
    /// admission stored). A degenerate factor folds to 1.0 first, like every value that enters the
    /// money path from outside (`ContractValue::folded`). Copy-on-write through the `Arc`, so a
    /// read-model handle taken earlier keeps the grid it was given and never sees a partial update.
    pub fn admit_contract_value(&mut self, symbol: &str, value: vike_model::ContractValue) {
        // A foreign-quoted symbol's row is its EFFECTIVE value and is written only by the fx
        // installers; writing a base here would silently value it at par.
        debug_assert!(
            !self.is_foreign_quoted(Symbol::new(symbol)),
            "{symbol} is quoted in a foreign currency"
        );
        let value = value.folded();
        if value == self.contract_value_default() {
            if self.values.contains_key(symbol) {
                std::sync::Arc::make_mut(&mut self.values).shift_remove(symbol);
            }
        } else {
            std::sync::Arc::make_mut(&mut self.values).insert(symbol.to_string(), value);
        }
        self.sync_value_handles();
    }

    /// Forget everything this account holds for `symbol` as a symbol the engine ADMITTED (the writer is
    /// `Engine::unadmit_symbol`, decision 0205): its contract value, its place in the foreign-quoted
    /// book (`release_quoted`) and its mark slot under `key`. The position entries (a flat one has size
    /// 0) and the money totals stay: they are the ledger, and the engine refuses to give a symbol back while
    /// it holds a position. The marks go because they are market data an old stamp must not hand back as the
    /// FIRST mark of a later admission of the same symbol. A symbol the account holds nothing for is a no-op.
    pub fn forget_symbol(&mut self, key: InstrumentKey) {
        self.note_valuation_write();
        self.release_quoted(key.symbol);
        let symbol = key.symbol.as_str();
        if self.values.contains_key(symbol) {
            std::sync::Arc::make_mut(&mut self.values).shift_remove(symbol);
            self.sync_value_handles();
        }
        self.marks.shift_remove(&key);
        self.mark_meta.shift_remove(&key);
    }

    /// Whether a fill on `symbol` has a contract kind this account does NOT know: the engine trades an
    /// INVERSE contract and `symbol` is not in its grid. An inverse engine's grid lists the one
    /// instrument whose row the mount read, so any other symbol would be folded as the default
    /// (`Linear`, 1.0) — a manual `ETH-PERPETUAL` fill on the same sub-account would book PnL a thousand
    /// times too high. The engine DROPS such a fill (and says so) instead of folding it. The first
    /// test is a length check, so an engine with no inverse symbol pays nothing for this.
    #[inline]
    pub fn kind_is_unknown_for(&self, symbol: &str) -> bool {
        !self.values.is_empty() && !self.values.contains_key(symbol) && self.trades_inverse()
    }

    /// Whether this account trades an INVERSE contract: some listed symbol is `Inverse` (the default
    /// is `Linear`, so an inverse symbol is always listed). Cold path (balance frames, reconcile).
    pub fn trades_inverse(&self) -> bool {
        self.values.values().any(|v| v.kind == vike_model::NotionalKind::Inverse)
    }

    /// Install the per-symbol ruling-margin-mode grid (see `Self::default_margin_modes`). A
    /// CONSUMING builder rather than a fifth [`Account::new`] parameter: only the venue composition
    /// root has a grid to give. ⚠ [`Account::restore`] does not carry the grid, so a restore path
    /// must re-apply it here.
    ///
    /// `None` (or an empty map) leaves the account as if never called. **Only rows that differ
    /// from [`MarginMode::Cross`] belong here**; a `Cross` row only costs the fold a hash.
    #[must_use]
    pub fn with_default_margin_modes(
        mut self,
        modes: Option<IndexMap<String, MarginMode>>,
    ) -> Self {
        if let Some(m) = modes {
            let interned = m.into_iter().map(|(symbol, mode)| (Symbol::new(&symbol), mode));
            self.default_margin_modes = std::sync::Arc::new(interned.collect());
        }
        self
    }

    /// The margin mode a position OPENED FROM FLAT on `symbol` takes — the venue's per-asset truth
    /// where it differs from [`MarginMode::Cross`], and `Cross` everywhere else. An ADMITTED symbol's
    /// own row ([`Self::admit_margin_mode`]) is read first, then the mount's grid.
    ///
    /// The `is_empty` short-circuit means that on every venue but hyperliquid the fold never
    /// hashes the symbol; it is reached only on open-from-flat anyway (see `Self::fold`).
    pub fn default_margin_mode_of(&self, symbol: &str) -> MarginMode {
        if self.default_margin_modes.is_empty() && self.admitted_margin_modes.is_empty() {
            return MarginMode::Cross;
        }
        // A caller holding text (the order gate, a test): the name looked up in the process table (cold).
        self.default_margin_mode_of_key(Symbol::new(symbol))
    }

    /// [`Self::default_margin_mode_of`] by the INTERNED symbol (the fold's fill key): both grids are keyed by
    /// handle (`WordHash` over the stored hashes), so no text is read.
    #[inline]
    pub fn default_margin_mode_of_key(&self, symbol: Symbol) -> MarginMode {
        if self.default_margin_modes.is_empty() && self.admitted_margin_modes.is_empty() {
            return MarginMode::Cross;
        }
        self.admitted_margin_modes
            .get(&symbol)
            .or_else(|| self.default_margin_modes.get(&symbol))
            .copied()
            .unwrap_or(MarginMode::Cross)
    }

    /// State the margin mode of an ADMITTED `symbol` (decision 0218), the one writer of
    /// [`Self::admitted_margin_modes`] besides `restore`: called by `Engine::admit_symbol`.
    /// The grid stays SPARSE: `None` and `Some(Cross)` both mean "the type default" and REMOVE a row an earlier
    /// admission wrote, any other mode is stored (a repeat admission replaces it). Copy-on-write through the
    /// `Arc`, and it moves no position: a position already open keeps its own mode (the fold carries it
    /// forward), only the NEXT one opened from flat reads this.
    pub fn admit_margin_mode(&mut self, symbol: &str, mode: Option<MarginMode>) {
        match mode.filter(|m| !m.is_cross()) {
            Some(mode) => {
                std::sync::Arc::make_mut(&mut self.admitted_margin_modes)
                    .insert(Symbol::new(symbol), mode);
            }
            None => {
                let key = Symbol::new(symbol);
                if self.admitted_margin_modes.contains_key(&key) {
                    std::sync::Arc::make_mut(&mut self.admitted_margin_modes).shift_remove(&key);
                }
            }
        }
    }
}
