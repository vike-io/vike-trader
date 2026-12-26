//! `Flags::apply`, which folds one layer's patch in and refuses the tombstone keys by name.

use std::path::Path;

use crate::error::ConfigError;

use super::Flags;
use super::patch::FlagsPatch;
use super::retired::{dead_flag_key, removed_flag_key};
#[cfg(doc)]
use super::{DEAD_FLAG_KEYS, REMOVED_FLAG_KEYS};

impl Flags {
    /// Fold one file's patch in. Nothing to validate — TOML already types a boolean, and
    /// `deny_unknown_fields` on [`FlagsPatch`] catches the misspelled-key case that actually
    /// bites (a flag the operator believes they set).
    ///
    /// ⚠ It CAN fail, and the ways it can are TOMBSTONES, of TWO kinds. Keys deleted from this
    /// type while the variables they mirror were still LIVE are refused and told where the setting
    /// went ([`REMOVED_FLAG_KEYS`] — decision 0095 has since retired every one of those variables,
    /// so the refusal names a row, or says nothing starts the code, rather than a variable to
    /// export); keys deleted with NO live variable behind them are refused and told that neither
    /// spelling ever did anything ([`DEAD_FLAG_KEYS`]). The two messages must not be swapped — the
    /// first one, said about a dead variable, sends an operator to a second spelling that is
    /// equally dead.
    pub(crate) fn apply(&mut self, patch: FlagsPatch, file: &Path) -> Result<(), ConfigError> {
        for (key, written) in [
            ("poly_presubmit_register", patch.poly_presubmit_register),
            ("poly_rate_gate", patch.poly_rate_gate),
            ("poly_chain_watch", patch.poly_chain_watch),
            ("poly_chain_proxy", patch.poly_chain_proxy),
            ("bybit_fast_exec", patch.bybit_fast_exec),
            ("binance_trade_lite_fill", patch.binance_trade_lite_fill),
        ] {
            if let Some(v) = written {
                return Err(removed_flag_key(file, key, v));
            }
        }
        // …and the DEAD family, whose refusal says the opposite thing about the variable.
        if let Some(v) = patch.record_dvol {
            return Err(dead_flag_key(file, "record_dvol", v));
        }
        if let Some(v) = patch.reconcile {
            self.reconcile = v;
        }
        if let Some(v) = patch.reconcile_generate_missing {
            self.reconcile_generate_missing = v;
        }
        if let Some(v) = patch.reconcile_balance {
            self.reconcile_balance = v;
        }
        if let Some(v) = patch.oco_cancel_sibling_on_dead_exit {
            self.oco_cancel_sibling_on_dead_exit = v;
        }
        if let Some(v) = patch.tradehub_live {
            self.tradehub_live = v;
        }
        if let Some(v) = patch.tradehub_control {
            self.tradehub_control = v;
        }
        if let Some(v) = patch.tradehub_allow_public_bind {
            self.tradehub_allow_public_bind = v;
        }
        if let Some(v) = patch.telegram_control {
            self.telegram_control = v;
        }
        if let Some(v) = patch.cancel_orders_on_shutdown {
            self.cancel_orders_on_shutdown = v;
        }
        if let Some(v) = patch.poly_exec {
            self.poly_exec = v;
        }
        if let Some(v) = patch.poly_reconcile {
            self.poly_reconcile = v;
        }
        if let Some(v) = patch.poly_heartbeat {
            self.poly_heartbeat = v;
        }
        if let Some(v) = patch.poly_auto_redeem {
            self.poly_auto_redeem = v;
        }
        if let Some(v) = patch.poly_redeem_halt {
            self.poly_redeem_halt = v;
        }
        if let Some(v) = patch.pm_resolve {
            self.pm_resolve = v;
        }
        if let Some(v) = patch.hl_outcome {
            self.hl_outcome = v;
        }
        if let Some(v) = patch.hyperliquid_hip3 {
            self.hyperliquid_hip3 = v;
        }
        if let Some(v) = patch.record_properties {
            self.record_properties = v;
        }
        if let Some(v) = patch.record_chains {
            self.record_chains = v;
        }
        if let Some(v) = patch.allow_withdraw_keys {
            self.allow_withdraw_keys = v;
        }
        if let Some(v) = patch.preflight_skip {
            self.preflight_skip = v;
        }
        if let Some(v) = patch.reconcile_off {
            self.reconcile_off = v;
        }
        if let Some(v) = patch.reconcile_restore_off {
            self.reconcile_restore_off = v;
        }
        if let Some(v) = patch.venue_catalog_off {
            self.venue_catalog_off = v;
        }
        if let Some(v) = patch.datahub_live {
            self.datahub_live = v;
        }
        if let Some(v) = patch.datahub_chart_seed {
            self.datahub_chart_seed = v;
        }
        if let Some(v) = patch.datahub_allow_public_bind {
            self.datahub_allow_public_bind = v;
        }
        if let Some(v) = patch.record_strat_quotes_off {
            self.record_strat_quotes_off = v;
        }
        if let Some(v) = patch.start_history_from_store {
            self.start_history_from_store = v;
        }
        if let Some(v) = patch.datahub_csv_upload {
            self.datahub_csv_upload = v;
        }
        if let Some(v) = patch.record_texts {
            self.record_texts = v;
        }
        if let Some(v) = patch.record_market_rules {
            self.record_market_rules = v;
        }
        if let Some(v) = patch.record_bars {
            self.record_bars = v;
        }
        if let Some(v) = patch.record_forward_runs {
            self.record_forward_runs = v;
        }
        if let Some(v) = patch.fence_required {
            self.fence_required = v;
        }
        Ok(())
    }
}
