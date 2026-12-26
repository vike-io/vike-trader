//! [`FlagsPatch`], the all-`Option` row shape a layer patches in, and its tombstone keys.

use serde::Deserialize;

#[cfg(doc)]
use super::{DEAD_FLAG_KEYS, Flags, REMOVED_FLAG_KEYS};

/// One `Option<bool>` per [`Flags`] field, same key spelling, so a `flags.<field>` row key IS the
/// field name. `tests/flag_registry.rs` proves that per row rather than trusting the eye.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlagsPatch {
    /// See [`Flags::reconcile`].
    pub reconcile: Option<bool>,
    /// See [`Flags::reconcile_generate_missing`].
    pub reconcile_generate_missing: Option<bool>,
    /// See [`Flags::reconcile_balance`].
    pub reconcile_balance: Option<bool>,
    /// See [`Flags::oco_cancel_sibling_on_dead_exit`].
    pub oco_cancel_sibling_on_dead_exit: Option<bool>,
    /// See [`Flags::tradehub_live`].
    pub tradehub_live: Option<bool>,
    /// See [`Flags::tradehub_control`].
    pub tradehub_control: Option<bool>,
    /// See [`Flags::tradehub_allow_public_bind`].
    pub tradehub_allow_public_bind: Option<bool>,
    /// See [`Flags::telegram_control`].
    pub telegram_control: Option<bool>,
    /// See [`Flags::cancel_orders_on_shutdown`].
    pub cancel_orders_on_shutdown: Option<bool>,
    /// See [`Flags::poly_exec`].
    pub poly_exec: Option<bool>,
    /// See [`Flags::poly_reconcile`].
    pub poly_reconcile: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub poly_presubmit_register: Option<bool>,
    /// See [`Flags::poly_heartbeat`].
    pub poly_heartbeat: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub poly_rate_gate: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub poly_chain_watch: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub poly_chain_proxy: Option<bool>,
    /// See [`Flags::poly_auto_redeem`].
    pub poly_auto_redeem: Option<bool>,
    /// See [`Flags::poly_redeem_halt`].
    pub poly_redeem_halt: Option<bool>,
    /// See [`Flags::pm_resolve`].
    pub pm_resolve: Option<bool>,
    /// See [`Flags::hl_outcome`].
    pub hl_outcome: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub bybit_fast_exec: Option<bool>,
    /// **TOMBSTONE** — see [`REMOVED_FLAG_KEYS`]. Not a [`Flags`] field.
    pub binance_trade_lite_fill: Option<bool>,
    /// See [`Flags::hyperliquid_hip3`].
    pub hyperliquid_hip3: Option<bool>,
    /// See [`Flags::record_properties`].
    pub record_properties: Option<bool>,
    /// See [`Flags::record_chains`].
    pub record_chains: Option<bool>,
    /// **TOMBSTONE** — see [`DEAD_FLAG_KEYS`]. Not a [`Flags`] field.
    pub record_dvol: Option<bool>,
    /// See [`Flags::allow_withdraw_keys`].
    pub allow_withdraw_keys: Option<bool>,
    /// See [`Flags::preflight_skip`].
    pub preflight_skip: Option<bool>,
    /// See [`Flags::reconcile_off`].
    pub reconcile_off: Option<bool>,
    /// See [`Flags::reconcile_restore_off`].
    pub reconcile_restore_off: Option<bool>,
    /// See [`Flags::venue_catalog_off`].
    pub venue_catalog_off: Option<bool>,
    /// See [`Flags::datahub_live`].
    pub datahub_live: Option<bool>,
    /// See [`Flags::datahub_chart_seed`].
    pub datahub_chart_seed: Option<bool>,
    /// See [`Flags::datahub_allow_public_bind`].
    pub datahub_allow_public_bind: Option<bool>,
    /// **RETIRED, read by nothing** — a `RETIRED_FLAG_ROWS` key, not a [`Flags`] field. A stored
    /// row of any value loads and changes nothing; only a new write of the key is refused.
    #[serde(default)]
    pub journal_materializer: Option<serde::de::IgnoredAny>,
    /// See [`Flags::record_strat_quotes_off`].
    pub record_strat_quotes_off: Option<bool>,
    /// See [`Flags::start_history_from_store`].
    pub start_history_from_store: Option<bool>,
    /// See [`Flags::datahub_csv_upload`].
    pub datahub_csv_upload: Option<bool>,
    /// See [`Flags::record_texts`].
    pub record_texts: Option<bool>,
    /// See [`Flags::record_market_rules`].
    pub record_market_rules: Option<bool>,
    /// See [`Flags::record_bars`].
    pub record_bars: Option<bool>,
    /// See [`Flags::record_forward_runs`].
    pub record_forward_runs: Option<bool>,
    /// See [`Flags::fence_required`].
    pub fence_required: Option<bool>,
    /// **RETIRED, read by nothing** — a `RETIRED_FLAG_ROWS` key, not a [`Flags`] field. A stored
    /// row of any value loads and changes nothing; only a new write of the key is refused.
    #[serde(default)]
    pub accesshub_pass_in_url: Option<serde::de::IgnoredAny>,
}
