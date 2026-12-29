//! The account's journal form: [`crate::engine_snapshot::EngineSnapshotAccount`] written and read
//! back (`restore` for a whole account, `restore_folded` for the folded half).

use indexmap::IndexMap;
use vike_marketdata::Symbol;
use vike_model::InstrumentKey;

use crate::account::trade_id_ledger::TradeIdLedger;

use super::{
    Account, BalanceMode, DEFAULT_MARK_STALENESS_MS, DEFAULT_RECONCILE_STALENESS_MS, Money,
    commission_corrected_of, commissions_by_asset_of, next_stamp, value_handles_of,
};

/// **Whether a restored figure's paid holdings still wait for a pass** (`Account::holdings_unproven`): only on a venue
/// whose holdings wait for one, and only when the snapshot carries no paid cost, since an unproven figure anchors
/// nothing paid. One rule for both restores.
fn restored_unproven(
    venue: vike_model::Venue,
    snap: &crate::engine_snapshot::EngineSnapshotAccount,
) -> bool {
    vike_venues::balance_paid_holdings_wait_for_pass(venue) && snap.paid_at_balance_sync == 0.0
}

/// A snapshot's `Account::paid_shortfall`, holding no later fill (its frames' stamps are not in it), read the lower way
/// (`PaidShortfall::holds_none` is not in it either) until the next pass.
fn shortfall_of(snap: &crate::engine_snapshot::EngineSnapshotAccount) -> Vec<super::PaidShortfall> {
    let row = |&(symbol, qty)| super::PaidShortfall {
        symbol,
        qty,
        at: 0,
        frame_landed_ms: None,
        holds_none: false,
    };
    snap.paid_shortfall.iter().map(row).collect()
}

impl Account {
    /// Full-state DTO for the journal `Snapshot` record. Maps become ordered Vecs.
    ///
    /// ⚠ A COIN LEDGER's money rides [`crate::engine_snapshot::EngineSnapshotAccount::coin`], and its DOLLAR fields are
    /// written as nothing booked (`Delta`, zeros): a build that predates coin books reads a fresh inverse book
    /// with its positions, never a coin amount as dollars (decision 0258, item 8).
    pub fn snapshot(&self) -> crate::engine_snapshot::EngineSnapshotAccount {
        self.snapshot_with(usize::MAX)
    }

    /// [`Self::snapshot`] with the newest `closed` closed-PnL rows only (the journal `Snapshot`'s form,
    /// `crate::Engine::journal_snapshot`: nothing reads the rows after a restart).
    pub(crate) fn snapshot_with(
        &self,
        closed: usize,
    ) -> crate::engine_snapshot::EngineSnapshotAccount {
        let closed_pnls =
            || self.closed_pnls[self.closed_pnls.len().saturating_sub(closed)..].to_vec();
        let coin = self.coin.map(|key| crate::engine_snapshot::EngineSnapshotCoin {
            symbol: key.symbol,
            balance_mode: self.balance_mode,
            balance: self.balance,
            realized_pnl: self.realized_pnl,
            closed_pnls: closed_pnls(),
            funding_paid: self.funding_paid,
            commissions_paid: self.commissions_paid,
            last_price: self.coin_price,
        });
        let dollars = coin.is_none();
        crate::engine_snapshot::EngineSnapshotAccount {
            venue: self.venue,
            // LINEAR values keep the shape they always had; the INVERSE ones ride the sparse list
            // below, so the canonical JSON (and `state_hash`) of an engine with none is unchanged.
            //
            // ⚠ A FOREIGN-QUOTED symbol's row is its EFFECTIVE value (the unit times today's rate);
            // what is written is its BASE (`base_value`), the rate riding `fx` below, so a restore
            // recomputes the product with the same function and nothing here goes stale with a rate.
            // `value_handles`: `values` by handle, row for row in its order (`sync_value_handles`)
            mult: self
                .value_handles
                .iter()
                .map(|(&k, v)| (k, self.base_value(k, *v)))
                .filter(|(_, v)| v.kind == vike_model::NotionalKind::Linear)
                .map(|(k, v)| (k, v.per_unit))
                .collect(),
            inverse: self
                .value_handles
                .iter()
                .map(|(&k, v)| (k, self.base_value(k, *v)))
                .filter(|(_, v)| v.kind == vike_model::NotionalKind::Inverse)
                .map(|(k, v)| (k, v.per_unit))
                .collect(),
            fx: self.fx_snapshot(),
            admitted_margin_modes: self
                .admitted_margin_modes
                .iter()
                .map(|(k, v)| (*k, *v))
                .collect(),
            mult_default: self.default_unit,
            balance_mode: if dollars { self.balance_mode } else { BalanceMode::Delta },
            positions: self
                .positions
                .iter()
                .map(|((k, side), v)| ((k.venue, k.symbol, *side), *v))
                .collect(),
            realized_pnl: if dollars { self.realized_pnl } else { 0.0 },
            closed_pnls: if dollars { closed_pnls() } else { Vec::new() },
            balance: if dollars { self.balance } else { 0.0 },
            balances_by_asset: self.balances_by_asset.iter().map(|(k, v)| (*k, *v)).collect(),
            marks: self.marks.iter().map(|(k, v)| ((k.venue, k.symbol), *v)).collect(),
            funding_paid: if dollars { self.funding_paid } else { 0.0 },
            commissions_paid: if dollars { self.commissions_paid } else { 0.0 },
            commissions_by_asset: self.commissions_by_asset.iter().map(|(k, v)| (*k, *v)).collect(),
            commission_corrected: self
                .commission_corrected
                .iter()
                .map(|(id, b)| {
                    (id.clone(), b.extra, vike_model::asset_word(&b.asset).to_string(), b.charge)
                })
                .collect(),
            coin,
            paid_at_balance_sync: if dollars { self.paid_at_balance_sync } else { 0.0 },
            paid_shortfall: self.paid_shortfall.iter().map(|s| (s.symbol, s.qty)).collect(),
            collateral_rates: self.collateral_rates.clone(),
        }
    }

    /// Inverse of [`Account::snapshot`] — rebuilds the exact Account (insertion orders preserved). A snapshot
    /// that carries coin books ([`crate::engine_snapshot::EngineSnapshotAccount::coin`]) restores a COIN LEDGER with
    /// that money.
    ///
    /// # Errors
    /// None since journal format 41's step typed the snapshot's venues (a word no venue holds refuses the snapshot
    /// where it is read). shortcut: the `Result` stays so `Engine::from_snapshot`'s callers do not move; drop it with
    /// theirs in its own change.
    pub fn restore(
        snap: &crate::engine_snapshot::EngineSnapshotAccount,
    ) -> Result<Account, String> {
        let venue = snap.venue;
        let venue_symbol = Symbol::new(venue.word());
        let positions = snap
            .positions
            .iter()
            .map(|&((venue, symbol, side), p)| ((InstrumentKey { venue, symbol }, side), p))
            .collect();
        let marks = snap
            .marks
            .iter()
            .map(|&((venue, symbol), px)| (InstrumentKey { venue, symbol }, px))
            .collect();
        let money = Money::of(snap);
        let values: IndexMap<String, vike_model::ContractValue> = snap
            .mult
            .iter()
            .map(|(k, v)| (k.to_string(), vike_model::ContractValue::linear(*v).folded()))
            .chain(
                snap.inverse
                    .iter()
                    .map(|(k, v)| (k.to_string(), vike_model::ContractValue::inverse(*v).folded())),
            )
            .collect();
        let value_handles = value_handles_of(&values);
        let mut account = Account {
            venue,
            venue_symbol,
            values: std::sync::Arc::new(values),
            value_handles,
            values_epoch: next_stamp(),
            valuation_writes: 0,
            default_unit: snap.mult_default,
            // NOT snapshotted: this grid is MOUNT CONFIGURATION from a live venue `meta` fetch, not
            // folded state, and a snapshot copy would pin a venue's asset facts to snapshot time.
            // Restored POSITIONS keep their own (snapshotted) `margin_mode`; only an open-from-flat
            // reads this. ⚠ A live restore path must re-apply
            // [`Account::with_default_margin_modes`] after `restore`, as it re-runs the mount.
            default_margin_modes: std::sync::Arc::new(IndexMap::default()),
            // ...but an ADMITTED symbol's mode is runtime state, and the snapshot carries it.
            admitted_margin_modes: std::sync::Arc::new(
                snap.admitted_margin_modes.iter().map(|(s, mode)| (*s, *mode)).collect(),
            ),
            balance_mode: money.balance_mode,
            positions,
            position_hot: std::cell::Cell::default(),
            realized_pnl: money.realized_pnl,
            closed_pnls: money.closed_pnls.to_vec(),
            balance: money.balance,
            balances_by_asset: snap.balances_by_asset.iter().cloned().collect(),
            // NOT snapshotted (see the field doc): a restored account re-adopts venue cash on its
            // first reconcile pass instead of diffing against a baseline it can't reconstruct.
            realized_pnl_at_balance_sync: None,
            // ...but what the balance paid for is: the restored balance is still the figure that paid it.
            paid_at_balance_sync: snap.paid_at_balance_sync,
            // NOT snapshotted, like the realized anchor: the restored figure's stamp is unknown.
            figure_as_of_ms: 0,
            figure_by_read: false,
            recent_fills: std::collections::VecDeque::new(),
            fills_noted: 0,
            fills_dropped: None,
            holdings_unproven: restored_unproven(venue, snap),
            paid_shortfall: shortfall_of(snap),
            collateral_rates: snap.collateral_rates.clone(),
            spot_bases: Vec::new(),
            // Each restored holding's symbol below; the mount's again where it re-enters the engine (`Engine::new`).
            premium_paid: Vec::new(),
            unfolded_cash_passes: 0,
            marks,
            // Provenance is NOT snapshotted (see the field doc): a restored slot is unowned, so
            // no stale owner freezes valuation after replay.
            mark_meta: IndexMap::default(),
            mark_hot: None,
            mark_staleness_ms: DEFAULT_MARK_STALENESS_MS,
            reconcile_staleness_ms: DEFAULT_RECONCILE_STALENESS_MS,
            funding_paid: money.funding_paid,
            commissions_paid: money.commissions_paid,
            commissions_by_asset: commissions_by_asset_of(venue, snap),
            // The commission corrections booked so far: folded state, so it rides the snapshot (sparse).
            commission_corrected: commission_corrected_of(snap),
            // NOT in `EngineSnapshotAccount`: the ledger's durable home is the top-level
            // `EngineSnapshot::seen_trade_ids`, and `Engine::from_snapshot` seeds it via
            // [`Account::seed_seen_fill_ids`] right after this call. A BARE `Account::restore`
            // starts empty, like `Account::new` (a bare `Account` folds no live stream).
            seen_fill_ids: TradeIdLedger::default(),
            fill_floor_ms: None,
            // LIVE HEALTH SIGNALS, not folded state (the `mark_meta` / `events_dropped_number_not_finite`
            // doctrine): a prior session's tally would misreport this session's.
            duplicate_fills_refused: 0,
            colliding_fills_refused: 0,
            // `values` above holds BASE values; the fx book (when the snapshot has one) turns the
            // foreign-quoted ones into their effective value with the function the admission used.
            fx: None,
            coin: snap.coin.as_ref().map(|c| InstrumentKey { venue, symbol: c.symbol }),
            coin_price: snap.coin.as_ref().map_or(0.0, |c| c.last_price),
        }
        .with_restored_fx(snap);
        account.note_premiums_held();
        Ok(account)
    }

    /// Type the premium fact of every symbol the book holds ([`Account::note_premium_paid`]): a restored holding of a
    /// symbol no mount names (an admitted deribit USDC option) is re-admitted later, and a figure before that would be
    /// anchored without its premium. Cold: a restore.
    fn note_premiums_held(&mut self) {
        let held: Vec<Symbol> = self.positions.keys().map(|(k, _)| k.symbol).collect();
        for symbol in held {
            self.note_premium_paid(symbol);
        }
    }

    /// The FOLDED half of [`Account::restore`], written onto an account its mount already built —
    /// the boot restore's account step (`crate::Engine::restore_runtime_state` is the one
    /// caller). Takes the snapshot's positions, realized PnL and closed PnLs, balance and per-asset
    /// balances, funding and fees, the collateral rates, and the balance mode when the snapshot's is `Authoritative`
    /// (below); keeps everything this account was CONSTRUCTED with: the venue,
    /// the contract-value grid and the default margin modes (mount configuration),
    /// the marks and their provenance (market data, re-written by the first tick), the two
    /// mark-ownership windows (set by the runtime) and the live health counters. The cash-sync
    /// baseline stays `None`, as after [`Account::restore`], so the first reconcile pass re-adopts
    /// venue cash; what the balance paid for ([`Account::paid_at_balance_sync`]) comes back with the
    /// balance. The fill ledger is seeded separately, by the caller, from the engine snapshot.
    ///
    /// ⚠ The mode travels with the balance: an `Authoritative` balance is the venue's whole wallet,
    /// and under the mount's `Delta` [`Account::equity_all`] would add the configured seed on top of
    /// it. An inverse ledger that is no coin ledger never gets re-seeded to fix that:
    /// `reconcile_reports` withholds the venue balance from it (a foreign-quoted ledger takes the
    /// figure since decision 0189; a venue whose figure is not the ledger's currency withholds it in
    /// its own client). The mode only ever moves `Delta` to
    /// `Authoritative`, so a `Delta` snapshot leaves the mount's mode alone.
    ///
    /// ⚠ The money is read only in the unit this account keeps (decision 0258): a COIN LEDGER takes a snapshot's
    /// coin books, and a snapshot without them (written before coin books, its money in dollars) restores the
    /// positions and leaves the money as the mount built it, at zero (no migration); a dollar ledger takes the
    /// dollar fields, never coin books.
    pub fn restore_folded(&mut self, snap: &crate::engine_snapshot::EngineSnapshotAccount) {
        self.note_valuation_write();
        self.positions = snap
            .positions
            .iter()
            .map(|&((venue, symbol, side), p)| ((InstrumentKey { venue, symbol }, side), p))
            .collect();
        if self.coin.is_some() == snap.coin.is_some() {
            let money = Money::of(snap);
            self.realized_pnl = money.realized_pnl;
            self.closed_pnls = money.closed_pnls.to_vec();
            self.balance = money.balance;
            self.paid_at_balance_sync = snap.paid_at_balance_sync;
            self.holdings_unproven = restored_unproven(self.venue, snap);
            if money.balance_mode == BalanceMode::Authoritative {
                self.balance_mode = BalanceMode::Authoritative;
            }
            self.funding_paid = money.funding_paid;
            self.commissions_paid = money.commissions_paid;
            if let Some(c) = &snap.coin {
                self.coin_price = c.last_price;
            }
        }
        self.balances_by_asset = snap.balances_by_asset.iter().cloned().collect();
        self.realized_pnl_at_balance_sync = None;
        self.figure_as_of_ms = 0;
        self.figure_by_read = false;
        self.recent_fills.clear();
        self.fills_dropped = None;
        self.paid_shortfall = shortfall_of(snap);
        self.collateral_rates = snap.collateral_rates.clone();
        self.commissions_by_asset = commissions_by_asset_of(self.venue, snap);
        self.commission_corrected = commission_corrected_of(snap);
        self.note_premiums_held();
    }
}
