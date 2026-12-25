//! The fx book's journal form: the snapshot rows written, and the declared rates, pending rates and
//! quoted symbols read back (a future-dated rate clamped to the restore clock).

use vike_marketdata::Symbol;
use vike_model::ContractValue;

use crate::account::{Account, FxRestore, QUOTE_RATE_FUTURE_SKEW_MS};
use crate::engine_snapshot::{EngineSnapshotFx, EngineSnapshotFxRate};

use super::{AccountLedgerFx, AccountLedgerFxPendingRate, AccountLedgerFxRate, FxSymbol};

impl Account {
    /// Put back the rate a snapshot holds for the currency of `symbol`, a symbol this account ALREADY
    /// holds as foreign-quoted because its mount declared it ([`Self::declare_quoted`]) or admitted it.
    /// The symbol, its base unit and its currency are the MOUNT's (configuration, never overwritten
    /// here); only the rate comes from the snapshot, and only when the snapshot lists the symbol under
    /// the same currency and the book holds no rate at least as new. The restored rate is as old as the
    /// snapshot, so an opening order stays denied until the node admits the symbol again with a real
    /// stamp, and a position restored on it is valued at the last rate instead of at par.
    pub(crate) fn restore_declared_rate(&mut self, fxs: &EngineSnapshotFx, symbol: Symbol) {
        let Some(currency) =
            self.fx.as_ref().and_then(|f| f.symbols.get(&symbol)).map(|s| s.currency)
        else {
            return;
        };
        if !fxs.symbols.iter().any(|(s, c)| *s == symbol && *c == currency) {
            return;
        }
        let Some(r) = fxs.rates.iter().find(|r| r.currency == currency) else { return };
        let Some(book) = self.fx.as_mut() else { return };
        if book.rates.get(&currency).is_some_and(|c| c.as_of_ms >= r.as_of_ms) {
            return;
        }
        book.rates.insert(
            currency,
            AccountLedgerFxRate {
                name: Symbol::from(currency.word()),
                rate: r.rate,
                as_of_ms: r.as_of_ms,
                pending: Self::restored_pending(r),
            },
        );
        self.rewrite_effective(Some(currency));
    }

    /// The BASE value of the grid row `symbol` holds `effective` as: the venue's own unit for a
    /// foreign-quoted symbol, `effective` itself for every other (what a snapshot writes).
    pub(in crate::account) fn base_value(
        &self,
        symbol: Symbol,
        effective: ContractValue,
    ) -> ContractValue {
        match &self.fx {
            None => effective,
            Some(fx) => fx.symbols.get(&symbol).map_or(effective, |s| s.base),
        }
    }

    pub(in crate::account) fn fx_snapshot(&self) -> Option<EngineSnapshotFx> {
        let fx = self.fx.as_ref()?;
        Some(EngineSnapshotFx {
            account_currency: fx.account_currency,
            symbols: fx.symbols.iter().map(|(s, r)| (*s, r.currency)).collect(),
            rates: fx
                .rates
                .iter()
                .map(|(currency_value, c)| EngineSnapshotFxRate {
                    currency: *currency_value,
                    rate: c.rate,
                    as_of_ms: c.as_of_ms,
                    pending: c.pending.map(|p| p.rate),
                    pending_as_of_ms: c.pending.map(|p| p.as_of_ms),
                })
                .collect(),
        })
    }

    /// The memory of a refused jump as a snapshot holds it. A `pending` rate with no stamp (a
    /// snapshot written before the stamp existed) cannot be confirmed by a distinct observation, so
    /// it is not a memory: dropped, and the next jump starts again.
    fn restored_pending(r: &EngineSnapshotFxRate) -> Option<AccountLedgerFxPendingRate> {
        Some(AccountLedgerFxPendingRate { rate: r.pending?, as_of_ms: r.pending_as_of_ms? })
    }

    /// Bring every stored rate stamped further ahead of `now_ms` than [`QUOTE_RATE_FUTURE_SKEW_MS`]
    /// back to a stamp that is already past the book's staleness window. Only a hand-edited snapshot or one
    /// written by a build that admitted such a stamp holds one (admission refuses it now), and what
    /// it says about the rate's age is not to be believed: the rate stays (the position holding it is
    /// still valued) but an OPENING order is denied until the node admits the symbol again with a
    /// real stamp, which it does right after a boot. A pending jump stamped in the future is dropped.
    /// `now_ms` is the snapshot's own clock, never a wall clock, so a replay clamps identically.
    pub(crate) fn clamp_future_rates(&mut self, now_ms: i64) {
        let Some(fx) = self.fx.as_mut() else { return };
        let stale = now_ms.saturating_sub(fx.quote_rate_ttl_ms.saturating_add(1));
        for (currency, c) in fx.rates.iter_mut() {
            if c.as_of_ms.saturating_sub(now_ms) > QUOTE_RATE_FUTURE_SKEW_MS {
                tracing::error!(
                    target: "vike_execution::account",
                    currency = %currency,
                    as_of_ms = c.as_of_ms,
                    now_ms,
                    "RESTORE: a conversion rate is stamped in the future; it is kept but treated as \
                     stale until the symbol is admitted again with a real stamp"
                );
                c.as_of_ms = stale;
            }
            if c.pending
                .is_some_and(|p| p.as_of_ms.saturating_sub(now_ms) > QUOTE_RATE_FUTURE_SKEW_MS)
            {
                c.pending = None;
            }
        }
    }

    /// Rebuild the whole book from a snapshot onto an account whose grid currently holds BASE values
    /// (`Account::restore`), then turn each foreign-quoted symbol's row into its effective value.
    /// A snapshot without an fx table (every account that never held a foreign-quoted symbol)
    /// returns the account untouched.
    pub(in crate::account) fn with_restored_fx(
        mut self,
        snap: &crate::engine_snapshot::EngineSnapshotAccount,
    ) -> Self {
        let Some(fxs) = &snap.fx else { return self };
        let mut book = AccountLedgerFx::new(fxs.account_currency);
        for r in &fxs.rates {
            book.rates.insert(
                r.currency,
                AccountLedgerFxRate {
                    name: Symbol::from(r.currency.word()),
                    rate: r.rate,
                    as_of_ms: r.as_of_ms,
                    pending: Self::restored_pending(r),
                },
            );
        }
        for &(symbol, currency_value) in &fxs.symbols {
            let base = self
                .values
                .get(symbol.as_str())
                .copied()
                .unwrap_or_else(|| self.contract_value_default());
            book.symbols.insert(symbol, FxSymbol { currency: currency_value, base });
        }
        self.fx = Some(Box::new(book));
        self.rewrite_effective(None);
        self
    }

    /// Put ONE restored foreign-quoted symbol back onto an account its mount already built
    /// (`Engine::restore_runtime_state`): its row, its currency's rate from `fxs` and its
    /// effective value. `base` is the BASE value the snapshot's `mult` / `inverse` list holds for it.
    /// A symbol `fxs` does not list is not touched ([`FxRestore::NotForeign`], so the caller
    /// restores it as an ordinary one); a listed one whose currency has no rate in `fxs` is left out
    /// and said at `error!` ([`FxRestore::Unusable`]): valuing it at par is the one thing a restore
    /// must not do, so the caller does not accept the symbol at all, and the node re-admits every
    /// held symbol with a fresh rate right after the boot.
    pub(crate) fn restore_fx_symbol(
        &mut self,
        fxs: &EngineSnapshotFx,
        symbol: Symbol,
        base: ContractValue,
    ) -> FxRestore {
        let Some((_, currency_value)) = fxs.symbols.iter().find(|(s, _)| *s == symbol) else {
            return FxRestore::NotForeign;
        };
        let Some(r) = fxs.rates.iter().find(|r| r.currency == *currency_value) else {
            tracing::error!(
                target: "vike_execution::account",
                symbol = %symbol,
                currency_value = %currency_value,
                "RESTORE: a foreign-quoted symbol's snapshot carries no rate for its currency; \
                 the symbol is left out until it is admitted again with one"
            );
            return FxRestore::Unusable;
        };
        let book =
            self.fx.get_or_insert_with(|| Box::new(AccountLedgerFx::new(fxs.account_currency)));
        book.rates.insert(
            *currency_value,
            AccountLedgerFxRate {
                name: Symbol::from(currency_value.word()),
                rate: r.rate,
                as_of_ms: r.as_of_ms,
                pending: Self::restored_pending(r),
            },
        );
        book.symbols.insert(symbol, FxSymbol { currency: *currency_value, base: base.folded() });
        self.rewrite_effective(Some(*currency_value));
        FxRestore::Restored
    }
}
