//! [`ConfigPatch`], the all-`Option` file shape a layer patches in, and the `state_dir` tombstone.

use serde::Deserialize;
use std::path::PathBuf;

#[cfg(doc)]
use super::Config;

/// The FILE shape of [`Config`] — all-optional, unknown keys rejected by name. See
/// [`crate::policy::PolicyPatch`] for why the loader patches instead of deserializing the
/// effective struct.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigPatch {
    /// **TOMBSTONE — removed, and REFUSED rather than ignored.** Not a [`Config`] field.
    ///
    /// Parsed only so [`Config::apply`] can refuse the key by name and say what happened to it.
    /// The environment half is refused by [`crate::REMOVED_ENV`]; this is the file half, and both
    /// halves exist for the reason [`crate::consumed`]'s module doc gives — a key that validates,
    /// displays as effective and is read by nothing hands the operator positive confirmation of
    /// something false.
    pub state_dir: Option<PathBuf>,
    /// See [`Config::store_root`].
    pub store_root: Option<PathBuf>,
    /// See [`Config::log_dir`].
    pub log_dir: Option<PathBuf>,
    /// See [`Config::journal_dir`].
    pub journal_dir: Option<PathBuf>,
    /// See [`Config::backtest_addr`].
    pub backtest_addr: Option<String>,
    /// See [`Config::datahub_addr`].
    pub datahub_addr: Option<String>,
    /// See [`Config::tradehub_addr`].
    pub tradehub_addr: Option<String>,
    /// See [`Config::datahub_advertise_addr`].
    pub datahub_advertise_addr: Option<String>,
    /// See [`Config::tradehub_account_admin`].
    pub tradehub_account_admin: Option<String>,
    /// See [`Config::tradehub_advertise_addr`].
    pub tradehub_advertise_addr: Option<String>,
    /// See [`Config::node_addr`].
    pub node_addr: Option<String>,
    /// See [`Config::node_ack_wait_ms`].
    pub node_ack_wait_ms: Option<u32>,
    /// See [`Config::hub_proxy`]. A raw string here, parsed on [`Config::apply`] so a value that is not an IP and
    /// a port names the FILE and the KEY.
    pub hub_proxy: Option<String>,
    /// See [`Config::instance_origin`]. A raw string here, validated on [`Config::apply`] so a
    /// malformed tag names the FILE and the KEY rather than surfacing as a serde parse error.
    pub instance_origin: Option<String>,
    /// See [`Config::reconcile_policy`].
    pub reconcile_policy: Option<String>,
    /// See [`Config::reconcile_interval_ms`].
    pub reconcile_interval_ms: Option<u32>,
    /// See [`Config::reconcile_audit_ms`].
    pub reconcile_audit_ms: Option<u32>,
    /// See [`Config::reconcile_lookback_ms`].
    pub reconcile_lookback_ms: Option<u32>,
    /// See [`Config::reconcile_startup_delay_ms`].
    pub reconcile_startup_delay_ms: Option<u32>,
    /// See [`Config::reconcile_balance_tol_abs`].
    pub reconcile_balance_tol_abs: Option<f64>,
    /// See [`Config::reconcile_balance_tol_rel`].
    pub reconcile_balance_tol_rel: Option<f64>,
    /// See [`Config::tradehub_control_rate`].
    pub tradehub_control_rate: Option<f64>,
    /// See [`Config::observer_frames_per_second`].
    pub observer_frames_per_second: Option<u32>,
    /// See [`Config::observer_frame_compression`].
    pub observer_frame_compression: Option<bool>,
    /// See [`Config::pin_cores`].
    pub pin_cores: Option<String>,
    /// See [`Config::daemon_fence`].
    pub daemon_fence: Option<String>,
    /// See [`Config::accesshub_addr`].
    pub accesshub_addr: Option<String>,
    /// See [`Config::accesshub_tls_cert`].
    pub accesshub_tls_cert: Option<PathBuf>,
    /// See [`Config::accesshub_tls_client_ca`].
    pub accesshub_tls_client_ca: Option<PathBuf>,
    /// See [`Config::accesshub_allowed_origins`].
    pub accesshub_allowed_origins: Option<String>,
    /// See [`Config::backtester_closed_data`].
    pub backtester_closed_data: Option<String>,
    /// See [`Config::datahub_bind_addr`].
    pub datahub_bind_addr: Option<String>,
    /// See [`Config::gatewayhub_addr`].
    pub gatewayhub_addr: Option<String>,
    /// See [`Config::gatewayhub_connect_wait_ms`].
    pub gatewayhub_connect_wait_ms: Option<u32>,
    /// See [`Config::datahub_live_resident`].
    pub datahub_live_resident: Option<String>,
    /// See [`Config::datahub_market_data_attach_venues`].
    #[serde(rename = "datahub_md_attach_venues")]
    pub datahub_market_data_attach_venues: Option<String>,
    /// See [`Config::datahub_catalog_ttl_secs`].
    pub datahub_catalog_ttl_secs: Option<u32>,
    /// See [`Config::recorder_silent_secs`].
    pub recorder_silent_secs: Option<u32>,
    /// See [`Config::recorder_tick_secs`].
    pub recorder_tick_secs: Option<u32>,
    /// See [`Config::recorder_flush_max_rows`].
    pub recorder_flush_max_rows: Option<u32>,
    /// See [`Config::recorder_flush_max_age_secs`].
    pub recorder_flush_max_age_secs: Option<u32>,
    /// See [`Config::recorder_bar_flush_max_age_secs`].
    pub recorder_bar_flush_max_age_secs: Option<u32>,
    /// See [`Config::datahub_chain_cadence_secs`].
    pub datahub_chain_cadence_secs: Option<u32>,
    /// See [`Config::datahub_options_poll_secs`].
    pub datahub_options_poll_secs: Option<u32>,
    /// See [`Config::datahub_options_focus_underlyings`].
    pub datahub_options_focus_underlyings: Option<String>,
    /// See [`Config::datahub_options_focus_strikes`].
    pub datahub_options_focus_strikes: Option<u32>,
    /// See [`Config::vikedata_hl_cohorts`].
    pub vikedata_hl_cohorts: Option<String>,
    /// See [`Config::vikedata_hl_bars`].
    pub vikedata_hl_bars: Option<String>,
    /// See [`Config::vikedata_hl_funding`].
    pub vikedata_hl_funding: Option<String>,
    /// See [`Config::vikedata_hl_open_interest`].
    pub vikedata_hl_open_interest: Option<String>,
    /// See [`Config::journal_snapshot_every`].
    pub journal_snapshot_every: Option<u32>,
    /// See [`Config::journal_keep_hours`].
    pub journal_keep_hours: Option<u32>,
    /// See [`Config::journal_archive_max_gib`].
    pub journal_archive_max_gib: Option<u32>,
    /// See [`Config::journal_archive_max_days`].
    pub journal_archive_max_days: Option<u32>,
    /// See [`Config::journal_archive_full`].
    pub journal_archive_full: Option<String>,
    /// **TOMBSTONE — `config.paper_slippage` is RETIRED (decision 0327), and REFUSED rather than ignored.** Not a
    /// [`Config`] field: parsed only so [`Config::apply`] can refuse a stored row by name and say where a paper
    /// book's slippage comes from now (its strategy's `slippage` param, else what its file states, else none). A
    /// store that carries the row cannot load until `vike-trader config unset config.paper_slippage` removes it.
    pub paper_slippage: Option<serde::de::IgnoredAny>,
    /// **TOMBSTONE — `config.paper_slippage_table` is RETIRED** with [`Self::paper_slippage`], for its reason.
    pub paper_slippage_table: Option<serde::de::IgnoredAny>,
    /// **TOMBSTONE — `config.paper_volume_limit` is RETIRED (decision 0327)**: a paper book's volume cap is the
    /// daemon run part's `exchange.volume_limit` now, refused here by name as [`Self::paper_slippage`] is.
    pub paper_volume_limit: Option<serde::de::IgnoredAny>,
    /// See [`Config::preflight_disk_warn_mib`].
    pub preflight_disk_warn_mib: Option<u32>,
    /// See [`Config::preflight_disk_fail_mib`].
    pub preflight_disk_fail_mib: Option<u32>,
    /// See [`Config::journal_size_alert_mib`].
    pub journal_size_alert_mib: Option<u32>,
    /// See [`Config::journal_growth_alert_mib_per_hour`].
    pub journal_growth_alert_mib_per_hour: Option<u32>,
    /// See [`Config::inflight_confirm_ms`].
    pub inflight_confirm_ms: Option<u32>,
    /// See [`Config::strategy_state_save_ms`].
    pub strategy_state_save_ms: Option<u32>,
    /// See [`Config::bar_moment_timeout_ms`].
    pub bar_moment_timeout_ms: Option<u32>,
    /// See [`Config::node_idle_read_timeout_ms`].
    pub node_idle_read_timeout_ms: Option<u32>,
    /// See [`Config::market_data_heartbeat_ms`].
    #[serde(rename = "md_heartbeat_ms")]
    pub market_data_heartbeat_ms: Option<u32>,
    /// See [`Config::accesshub_datahub_slots`].
    pub accesshub_datahub_slots: Option<u32>,
    /// See [`Config::recorder_retention_days_by_kind`].
    pub recorder_retention_days_by_kind: Option<String>,
    /// See [`Config::datahub_news_poll_secs`].
    pub datahub_news_poll_secs: Option<u32>,
    /// See [`Config::datahub_calendar_poll_secs`].
    pub datahub_calendar_poll_secs: Option<u32>,
    /// See [`Config::datahub_equity_poll_secs`].
    pub datahub_equity_poll_secs: Option<u32>,
    /// See [`Config::datahub_sec_user_agent`].
    pub datahub_sec_user_agent: Option<String>,
    /// See [`Config::datahub_renew`].
    pub datahub_renew: Option<String>,
    /// See [`Config::datahub_renew_at_utc`].
    pub datahub_renew_at_utc: Option<String>,
    /// See [`Config::datahub_renew_days`].
    pub datahub_renew_days: Option<u32>,
    /// See [`Config::datahub_renew_pause_ms`].
    pub datahub_renew_pause_ms: Option<u32>,
    /// See [`Config::catalog_update_at_utc`].
    pub catalog_update_at_utc: Option<String>,
    /// See [`Config::catalog_update_off`].
    pub catalog_update_off: Option<bool>,
    /// See [`Config::saved_runs_per_strategy`].
    pub saved_runs_per_strategy: Option<u32>,
    /// See [`Config::optional_writes_min_free_mib`].
    pub optional_writes_min_free_mib: Option<u32>,
    /// See [`Config::backtest_bar_cache_mib`].
    pub backtest_bar_cache_mib: Option<u32>,
    /// See [`Config::backtest_tick_cache_mib`].
    pub backtest_tick_cache_mib: Option<u32>,
    /// See [`Config::user_home_budget_mib`].
    pub user_home_budget_mib: Option<u32>,
    /// See [`Config::accesshub_public_url`].
    pub accesshub_public_url: Option<String>,
    /// See [`Config::accesshub_pass_issuers`].
    pub accesshub_pass_issuers: Option<String>,
    /// See [`Config::accesshub_auth_server`].
    pub accesshub_auth_server: Option<String>,
    /// See [`Config::accesshub_device_page`].
    pub accesshub_device_page: Option<String>,
    /// See [`Config::tariff_limits`].
    pub tariff_limits: Option<String>,
    /// See [`Config::supervised_daemons`].
    pub supervised_daemons: Option<String>,
}
