//! `Config::apply`, which folds one layer's patch in naming the file, and the check helpers its
//! refusals go through.

use std::ops::RangeInclusive;
use std::path::Path;
use vike_venues::venue_restore::MAX_RECONCILE_STARTUP_DELAY_MS;

use crate::error::{ConfigError, stale_row_removal};
use crate::refusals::RefusalConfig;

use super::patch::ConfigPatch;
use super::{
    Config, DATAHUB_CATALOG_TTL_SECS, DATAHUB_CHAIN_CADENCE_SECS,
    DATAHUB_OPTIONS_FOCUS_INSTRUMENTS_PER_STRIKE, DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS,
    DATAHUB_OPTIONS_POLL_SECS, DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES,
    DEFAULT_PREFLIGHT_DISK_FAIL_MIB, DEFAULT_PREFLIGHT_DISK_WARN_MIB,
    GATEWAYHUB_CONNECT_WAIT_MAX_MS, GATEWAYHUB_CONNECT_WAIT_MIN_MS, JOURNAL_ALERT_MIB,
    MARKET_DATA_HEARTBEAT_MAX_MS, MARKET_DATA_HEARTBEAT_MIN_MS, MAX_ACCESSHUB_DATAHUB_SLOTS,
    MAX_BACKTEST_BAR_CACHE_MIB, MAX_BAR_MOMENT_TIMEOUT_MS, MAX_FEED_POLL_SECS,
    MAX_INFLIGHT_CONFIRM_MS, MAX_JOURNAL_KEEP_HOURS, MAX_NODE_ACK_WAIT_MS,
    MAX_OBSERVER_FRAMES_PER_SECOND, MAX_PREFLIGHT_DISK_MIB, MAX_STRATEGY_STATE_SAVE_MS,
    MIN_ACCESSHUB_DATAHUB_SLOTS, MIN_BAR_MOMENT_TIMEOUT_MS, MIN_FEED_POLL_SECS,
    MIN_INFLIGHT_CONFIRM_MS, MIN_NODE_ACK_WAIT_MS, MIN_STRATEGY_STATE_SAVE_MS,
    NODE_IDLE_READ_TIMEOUT_MAX_MS, NODE_IDLE_READ_TIMEOUT_MIN_MS, RECORDER_BAR_FLUSH_MAX_AGE_SECS,
    RECORDER_FLUSH_MAX_AGE_SECS, RECORDER_FLUSH_MAX_ROWS, RECORDER_SILENT_SECS, RECORDER_TICK_SECS,
    check_address, check_pass_issuers, check_sec_user_agent, parse_options_focus_underlyings,
    parse_vikedata_items,
};

impl Config {
    /// Fold one file's patch in. Paths are not checked for existence — a store root may legally
    /// be created on first write, and a loader that stats the filesystem stops being a pure
    /// function of its inputs.
    pub(crate) fn apply(&mut self, patch: ConfigPatch, file: &Path) -> Result<(), ConfigError> {
        // TOMBSTONE — see `ConfigPatch::state_dir`. Refused, never applied.
        if let Some(v) = patch.state_dir {
            return Err(ConfigError::value(
                file,
                "state_dir",
                RefusalConfig::RetiredStateDir {
                    path: v.display().to_string(),
                    removal: stale_row_removal("config.state_dir"),
                },
            ));
        }
        if let Some(v) = patch.store_root {
            self.store_root = Some(v);
        }
        if let Some(v) = patch.log_dir {
            self.log_dir = Some(v);
        }
        if let Some(v) = patch.journal_dir {
            self.journal_dir = Some(v);
        }
        if let Some(v) = patch.backtest_addr {
            check_address(file, "backtest_addr", &v)?;
            self.backtest_addr = Some(v);
        }
        if let Some(v) = patch.datahub_addr {
            check_address(file, "datahub_addr", &v)?;
            self.datahub_addr = Some(v);
        }
        if let Some(v) = patch.tradehub_addr {
            check_address(file, "tradehub_addr", &v)?;
            self.tradehub_addr = Some(v);
        }
        if let Some(v) = patch.datahub_advertise_addr {
            check_address(file, "datahub_advertise_addr", &v)?;
            self.datahub_advertise_addr = Some(v);
        }
        if let Some(v) = patch.tradehub_account_admin {
            // ⚠ NOT validated against the three spellings here, and deliberately: an unrecognised
            // value is OFF rather than an error (see the field's doc), so refusing the FILE would
            // turn a typo into a daemon that will not start — strictly worse than a daemon that
            // keeps trading with one capability unarmed, which is the same trade
            // `BindDecision::Refuse` already makes. The daemon logs what it did not recognise.
            self.tradehub_account_admin = Some(v);
        }
        if let Some(v) = patch.tradehub_advertise_addr {
            check_address(file, "tradehub_advertise_addr", &v)?;
            self.tradehub_advertise_addr = Some(v);
        }
        if let Some(v) = patch.node_addr {
            check_address(file, "node_addr", &v)?;
            self.node_addr = Some(v);
        }
        if let Some(v) = patch.node_ack_wait_ms {
            if !(MIN_NODE_ACK_WAIT_MS..=MAX_NODE_ACK_WAIT_MS).contains(&v) {
                return Err(ConfigError::out_of_range(
                    file,
                    "node_ack_wait_ms",
                    v,
                    MIN_NODE_ACK_WAIT_MS,
                    MAX_NODE_ACK_WAIT_MS,
                    "the floor keeps a healthy tunnelled node from reading as \"outcome NOT known\" \
                     for a command it accepted; the ceiling is the control client's own reply \
                     timeout, past which the link is declared dead anyway",
                ));
            }
            self.node_ack_wait_ms = v;
        }
        if let Some(v) = patch.hub_proxy {
            let proxy = v.trim().parse().map_err(|_| {
                ConfigError::value(file, "hub_proxy", RefusalConfig::HubProxyNotIpPort { value: v })
            })?;
            self.hub_proxy = Some(proxy);
        }
        if let Some(v) = patch.instance_origin {
            self.instance_origin = Some(parse_origin(file, &v)?);
        }
        // The decision-0111 P3 rows (see the comment above `Config::reconcile_policy`), each checked
        // against its bound. A value the reader would have ignored or misread is REFUSED here
        // instead, at the write and at the load: a row the daemon silently replaces with its
        // default is a setting the operator believes they filed and has not. One bound is of the
        // other kind, a value the reader WOULD honour but the safety it feeds could not survive
        // (`reconcile_startup_delay_ms`): refused the same way, never clamped.
        if let Some(v) = patch.reconcile_policy {
            // EXACT (`from_word`, not the case-insensitive `parse`): one spelling each.
            let Some(policy) = vike_model::ReconcilePolicyName::from_word(&v) else {
                // The value is not echoed: a credential pasted into the wrong key must not be
                // printed by the refusal (`crate::preferences`' `one_of` makes the same choice).
                return Err(ConfigError::value(
                    file,
                    "reconcile_policy",
                    RefusalConfig::NotOneSpellingOf {
                        words: vike_model::ReconcilePolicyName::WORDS.join(", "),
                    },
                ));
            };
            self.reconcile_policy = Some(policy);
        }
        if let Some(v) = patch.reconcile_interval_ms {
            self.reconcile_interval_ms = Some(v);
        }
        if let Some(v) = patch.reconcile_audit_ms {
            self.reconcile_audit_ms = Some(v);
        }
        if let Some(v) = patch.reconcile_lookback_ms {
            check_at_least_one(file, "reconcile_lookback_ms", v)?;
            self.reconcile_lookback_ms = Some(v);
        }
        if let Some(v) = patch.reconcile_startup_delay_ms {
            check_at_most(
                file,
                "reconcile_startup_delay_ms",
                v,
                MAX_RECONCILE_STARTUP_DELAY_MS,
                "the first reconcile pass must start inside the window in which a restored order \
                 still mutes its strategy's tagged resubmits (the core's refusal window, of which \
                 this maximum is half); write a shorter delay",
            )?;
            self.reconcile_startup_delay_ms = Some(v);
        }
        if let Some(v) = patch.reconcile_balance_tol_abs {
            check_non_negative(file, "reconcile_balance_tol_abs", v)?;
            self.reconcile_balance_tol_abs = Some(v);
        }
        if let Some(v) = patch.reconcile_balance_tol_rel {
            check_non_negative(file, "reconcile_balance_tol_rel", v)?;
            self.reconcile_balance_tol_rel = Some(v);
        }
        if let Some(v) = patch.tradehub_control_rate {
            if !(v.is_finite() && v > 0.0) {
                return Err(ConfigError::value(
                    file,
                    "tradehub_control_rate",
                    RefusalConfig::NotARate { value: v },
                ));
            }
            self.tradehub_control_rate = Some(v);
        }
        if let Some(v) = patch.observer_frames_per_second {
            if v > MAX_OBSERVER_FRAMES_PER_SECOND {
                return Err(ConfigError::out_of_range(
                    file,
                    "observer_frames_per_second",
                    v,
                    0,
                    MAX_OBSERVER_FRAMES_PER_SECOND,
                    "frames per second to each observer; 0 sends every frame (off)",
                ));
            }
            self.observer_frames_per_second = Some(v);
        }
        if let Some(v) = patch.observer_frame_compression {
            self.observer_frame_compression = Some(v);
        }
        if let Some(v) = patch.pin_cores {
            check_non_blank(file, "pin_cores", &v)?;
            self.pin_cores = Some(v);
        }
        if let Some(v) = patch.daemon_fence {
            check_non_blank(file, "daemon_fence", &v)?;
            if v.split(',').map(str::trim).any(|word| !super::FENCEABLE_DAEMONS.contains(&word)) {
                let words = super::FENCEABLE_DAEMONS.join(", ");
                return Err(ConfigError::value(
                    file,
                    "daemon_fence",
                    RefusalConfig::NotOneOf { words },
                ));
            }
            self.daemon_fence = Some(v);
        }
        if let Some(v) = patch.accesshub_addr {
            check_address(file, "accesshub_addr", &v)?;
            self.accesshub_addr = Some(v);
        }
        if let Some(v) = patch.accesshub_tls_cert {
            self.accesshub_tls_cert = Some(v);
        }
        if let Some(v) = patch.accesshub_tls_client_ca {
            self.accesshub_tls_client_ca = Some(v);
        }
        if let Some(v) = patch.accesshub_allowed_origins {
            check_non_blank(file, "accesshub_allowed_origins", &v)?;
            self.accesshub_allowed_origins = Some(v);
        }
        if let Some(v) = patch.backtester_closed_data {
            check_non_blank(file, "backtester_closed_data", &v)?;
            // The value is not echoed (the `reconcile_policy` choice): the words it may hold are.
            let Some(rule) = vike_model::DataRule::parse(&v) else {
                return Err(ConfigError::value(
                    file,
                    "backtester_closed_data",
                    RefusalConfig::NotOneOf { words: vike_model::DataRule::words() },
                ));
            };
            self.backtester_closed_data = Some(rule);
        }
        if let Some(v) = patch.datahub_bind_addr {
            check_address(file, "datahub_bind_addr", &v)?;
            self.datahub_bind_addr = Some(v);
        }
        if let Some(v) = patch.gatewayhub_addr {
            check_address(file, "gatewayhub_addr", &v)?;
            self.gatewayhub_addr = Some(v);
        }
        if let Some(v) = patch.gatewayhub_connect_wait_ms {
            check_min_max(
                file,
                "gatewayhub_connect_wait_ms",
                v,
                (GATEWAYHUB_CONNECT_WAIT_MIN_MS, GATEWAYHUB_CONNECT_WAIT_MAX_MS),
                "the wait is how long a tradehub that starts before the gatewayhub keeps asking for \
                 it: under a second it is not a wait, and over ten minutes it is a hung start to \
                 any supervisor; omit the key for the default",
            )?;
            self.gatewayhub_connect_wait_ms = Some(v);
        }
        if let Some(v) = patch.datahub_live_resident {
            check_non_blank(file, "datahub_live_resident", &v)?;
            self.datahub_live_resident = Some(v);
        }
        if let Some(v) = patch.datahub_market_data_attach_venues {
            check_non_blank(file, "datahub_md_attach_venues", &v)?;
            self.datahub_market_data_attach_venues = Some(v);
        }
        // The data plane's tuning rows: each range is a `pub const` above, and an out-of-range
        // value is refused naming the key and the range, never clamped. `0` is the one value the
        // silence threshold takes from outside its range, because it is the flag's own "off".
        if let Some(v) = patch.datahub_catalog_ttl_secs {
            check_between(
                file,
                "datahub_catalog_ttl_secs",
                v,
                &DATAHUB_CATALOG_TTL_SECS,
                "below the floor a full burst of fetches out-costs the lane's own steady state, and \
                 above a week a listing is stale; omit the key for six hours",
            )?;
            self.datahub_catalog_ttl_secs = Some(v);
        }
        if let Some(v) = patch.recorder_silent_secs {
            if v != 0 {
                check_between(
                    file,
                    "recorder_silent_secs",
                    v,
                    &RECORDER_SILENT_SECS,
                    "write 0 to switch the silence watchdog off, or a threshold in this range; \
                     omit the key for 300",
                )?;
            }
            self.recorder_silent_secs = Some(v);
        }
        if let Some(v) = patch.recorder_tick_secs {
            check_between(
                file,
                "recorder_tick_secs",
                v,
                &RECORDER_TICK_SECS,
                "the tick re-resolves the symbol set against the venues' directory APIs and paces \
                 every watchdog verdict; omit the key for 30",
            )?;
            self.recorder_tick_secs = Some(v);
        }
        if let Some(v) = patch.recorder_flush_max_rows {
            check_between(
                file,
                "recorder_flush_max_rows",
                v,
                &RECORDER_FLUSH_MAX_ROWS,
                "every flush is a store commit and every buffered row is lost on a hard kill; omit \
                 the key for 5000",
            )?;
            self.recorder_flush_max_rows = Some(v);
        }
        if let Some(v) = patch.recorder_flush_max_age_secs {
            check_between(
                file,
                "recorder_flush_max_age_secs",
                v,
                &RECORDER_FLUSH_MAX_AGE_SECS,
                "every flush is a store commit and every buffered row is lost on a hard kill; omit \
                 the key for 30",
            )?;
            self.recorder_flush_max_age_secs = Some(v);
        }
        if let Some(v) = patch.recorder_bar_flush_max_age_secs {
            check_between(
                file,
                "recorder_bar_flush_max_age_secs",
                v,
                &RECORDER_BAR_FLUSH_MAX_AGE_SECS,
                "every flush is a store commit and every buffered close is lost on a hard kill; omit \
                 the key for 3600",
            )?;
            self.recorder_bar_flush_max_age_secs = Some(v);
        }
        if let Some(v) = patch.datahub_chain_cadence_secs {
            check_between(
                file,
                "datahub_chain_cadence_secs",
                v,
                &DATAHUB_CHAIN_CADENCE_SECS,
                "the options lane polls Deribit every few seconds, so a narrower bucket records \
                 every poll; omit the key for 60",
            )?;
            self.datahub_chain_cadence_secs = Some(v);
        }
        if let Some(v) = patch.datahub_options_poll_secs {
            check_between(
                file,
                "datahub_options_poll_secs",
                v,
                &DATAHUB_OPTIONS_POLL_SECS,
                "every poll spends Deribit's public API budget from this box's IP; omit the key \
                 for 12",
            )?;
            self.datahub_options_poll_secs = Some(v);
        }
        // The ticker focus pair is judged TOGETHER, the disk pair's shape: each key by its own rule,
        // then the instruments the pair costs against the gatewayhub's cap, a key the patch does not
        // name counting at its stored value, else the strikes at their default and the underlyings
        // as none (they have no default).
        if patch.datahub_options_focus_underlyings.is_some()
            || patch.datahub_options_focus_strikes.is_some()
        {
            let underlyings = patch
                .datahub_options_focus_underlyings
                .as_deref()
                .or(self.datahub_options_focus_underlyings.as_deref())
                .map(parse_options_focus_underlyings)
                .transpose()
                .map_err(|why| {
                    ConfigError::value(
                        file,
                        "datahub_options_focus_underlyings",
                        RefusalConfig::OptionsFocusUnderlyingsRefused { why },
                    )
                })?
                .unwrap_or_default();
            if let Some(v) = patch.datahub_options_focus_strikes {
                check_at_least_one(file, "datahub_options_focus_strikes", v)?;
            }
            let strikes = patch
                .datahub_options_focus_strikes
                .or(self.datahub_options_focus_strikes)
                .unwrap_or(DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES);
            let instruments = underlyings.len() as u64
                * u64::from(DATAHUB_OPTIONS_FOCUS_INSTRUMENTS_PER_STRIKE)
                * u64::from(strikes);
            if instruments > u64::from(DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS) {
                let key = if patch.datahub_options_focus_strikes.is_some() {
                    "datahub_options_focus_strikes"
                } else {
                    "datahub_options_focus_underlyings"
                };
                return Err(ConfigError::value(
                    file,
                    key,
                    RefusalConfig::OptionsFocusOverCap {
                        count: underlyings.len(),
                        underlyings: underlyings.join(","),
                        strikes,
                        per_strike: DATAHUB_OPTIONS_FOCUS_INSTRUMENTS_PER_STRIKE,
                        instruments,
                        cap: DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS,
                    },
                ));
            }
            if let Some(v) = patch.datahub_options_focus_underlyings {
                self.datahub_options_focus_underlyings = Some(v);
            }
            if let Some(v) = patch.datahub_options_focus_strikes {
                self.datahub_options_focus_strikes = Some(v);
            }
        }
        // The data.vike.io polled sets, each judged by the one grammar its reader reads it through.
        for (key, row, with_spec, slot) in [
            ("vikedata_hl_cohorts", patch.vikedata_hl_cohorts, true, &mut self.vikedata_hl_cohorts),
            ("vikedata_hl_bars", patch.vikedata_hl_bars, true, &mut self.vikedata_hl_bars),
            (
                "vikedata_hl_funding",
                patch.vikedata_hl_funding,
                false,
                &mut self.vikedata_hl_funding,
            ),
            (
                "vikedata_hl_open_interest",
                patch.vikedata_hl_open_interest,
                false,
                &mut self.vikedata_hl_open_interest,
            ),
        ] {
            if let Some(v) = row {
                parse_vikedata_items(&v, with_spec)
                    .map_err(|refusal| ConfigError::value(file, key, refusal))?;
                *slot = Some(v);
            }
        }
        if let Some(v) = patch.journal_snapshot_every {
            check_at_least_one(file, "journal_snapshot_every", v)?;
            self.journal_snapshot_every = Some(v);
        }
        if let Some(v) = patch.journal_keep_hours {
            check_at_most(
                file,
                "journal_keep_hours",
                v,
                MAX_JOURNAL_KEEP_HOURS,
                "a longer window is a journal whose live directory never sheds a segment",
            )?;
            self.journal_keep_hours = Some(v);
        }
        if let Some(v) = patch.journal_archive_max_gib {
            check_at_least_one(file, "journal_archive_max_gib", v)?;
            self.journal_archive_max_gib = Some(v);
        }
        if let Some(v) = patch.journal_archive_max_days {
            check_at_least_one(file, "journal_archive_max_days", v)?;
            self.journal_archive_max_days = Some(v);
        }
        if let Some(v) = patch.journal_archive_full {
            // EXACT, one spelling, like `reconcile_policy`; the value is not echoed for the same reason.
            let Some(word) = vike_model::JournalArchiveFull::from_word(&v) else {
                return Err(ConfigError::value(
                    file,
                    "journal_archive_full",
                    RefusalConfig::NotOneOf {
                        words: vike_model::JournalArchiveFull::WORDS.join(", "),
                    },
                ));
            };
            self.journal_archive_full = Some(word);
        }
        // TOMBSTONES — the three retired paper rows (decision 0327, `ConfigPatch::paper_slippage`). Refused, never
        // applied: a paper book's costs are its strategy's, and its volume cap the run part's `exchange.volume_limit`.
        for (key, stated) in [
            ("paper_slippage", patch.paper_slippage.is_some()),
            ("paper_slippage_table", patch.paper_slippage_table.is_some()),
        ] {
            if stated {
                return Err(ConfigError::value(
                    file,
                    key,
                    RefusalConfig::RetiredPaperSlippage {
                        key,
                        removal: stale_row_removal(&format!("config.{key}")),
                    },
                ));
            }
        }
        if patch.paper_volume_limit.is_some() {
            return Err(ConfigError::value(
                file,
                "paper_volume_limit",
                RefusalConfig::RetiredPaperVolumeLimit {
                    removal: stale_row_removal("config.paper_volume_limit"),
                },
            ));
        }
        // The two preflight disk floors are judged TOGETHER: each against its own range, then as a
        // pair. A floor the patch does not name counts at its DEFAULT, so one key written alone can
        // still be refused for its twin — and the refusal says which, rather than letting a `warn`
        // below the `fail` floor sit in the store as a warning that can never be reached.
        if patch.preflight_disk_warn_mib.is_some() || patch.preflight_disk_fail_mib.is_some() {
            if let Some(v) = patch.preflight_disk_warn_mib {
                check_disk_mib(file, "preflight_disk_warn_mib", v)?;
            }
            if let Some(v) = patch.preflight_disk_fail_mib {
                check_disk_mib(file, "preflight_disk_fail_mib", v)?;
            }
            let warn = patch
                .preflight_disk_warn_mib
                .or(self.preflight_disk_warn_mib)
                .unwrap_or(DEFAULT_PREFLIGHT_DISK_WARN_MIB);
            let fail = patch
                .preflight_disk_fail_mib
                .or(self.preflight_disk_fail_mib)
                .unwrap_or(DEFAULT_PREFLIGHT_DISK_FAIL_MIB);
            if warn <= fail {
                let (default_warn, default_fail) =
                    (DEFAULT_PREFLIGHT_DISK_WARN_MIB, DEFAULT_PREFLIGHT_DISK_FAIL_MIB);
                let (key, refusal) = if patch.preflight_disk_warn_mib.is_some() {
                    (
                        "preflight_disk_warn_mib",
                        RefusalConfig::DiskWarnNotAboveFail {
                            warn,
                            fail,
                            default_warn,
                            default_fail,
                        },
                    )
                } else {
                    (
                        "preflight_disk_fail_mib",
                        RefusalConfig::DiskFailNotBelowWarn {
                            fail,
                            warn,
                            default_warn,
                            default_fail,
                        },
                    )
                };
                return Err(ConfigError::value(file, key, refusal));
            }
            if let Some(v) = patch.preflight_disk_warn_mib {
                self.preflight_disk_warn_mib = Some(v);
            }
            if let Some(v) = patch.preflight_disk_fail_mib {
                self.preflight_disk_fail_mib = Some(v);
            }
        }
        if let Some(v) = patch.journal_size_alert_mib {
            check_between(
                file,
                "journal_size_alert_mib",
                v,
                &JOURNAL_ALERT_MIB,
                "a size in MiB; omit the key for the default",
            )?;
            self.journal_size_alert_mib = Some(v);
        }
        if let Some(v) = patch.journal_growth_alert_mib_per_hour {
            check_between(
                file,
                "journal_growth_alert_mib_per_hour",
                v,
                &JOURNAL_ALERT_MIB,
                "a growth in MiB an hour; omit the key for the default",
            )?;
            self.journal_growth_alert_mib_per_hour = Some(v);
        }
        if let Some(v) = patch.inflight_confirm_ms {
            check_cadence_ms(
                file,
                "inflight_confirm_ms",
                v,
                MIN_INFLIGHT_CONFIRM_MS,
                MAX_INFLIGHT_CONFIRM_MS,
                "a faster cadence is a request storm against a venue already slow to answer, a \
                 slower one is behind the stuck-order ladder it exists to beat",
            )?;
            self.inflight_confirm_ms = Some(v);
        }
        if let Some(v) = patch.strategy_state_save_ms {
            check_cadence_ms(
                file,
                "strategy_state_save_ms",
                v,
                MIN_STRATEGY_STATE_SAVE_MS,
                MAX_STRATEGY_STATE_SAVE_MS,
                "every save is an fsynced file write on the core thread, and past an hour a crash \
                 loses more than the clean-shutdown save would have kept",
            )?;
            self.strategy_state_save_ms = Some(v);
        }
        if let Some(v) = patch.bar_moment_timeout_ms {
            check_min_max(
                file,
                "bar_moment_timeout_ms",
                v,
                (MIN_BAR_MOMENT_TIMEOUT_MS, MAX_BAR_MOMENT_TIMEOUT_MS),
                "a shorter wait calls bars late that are only milliseconds behind their siblings, a \
                 longer one makes a decision whose bar is lost late by a whole bar; omit the key for the \
                 default",
            )?;
            self.bar_moment_timeout_ms = Some(v);
        }
        // The two connection-timing rows. Both are BOUNDED on both sides and refused outside the
        // range, never clamped: a value the daemon would honour but that clips a legitimate client
        // (idle) or leaves a dead link undetected for minutes (heartbeat) is a setting the operator
        // believes they filed and whose consequence they did not choose.
        if let Some(v) = patch.node_idle_read_timeout_ms {
            check_min_max(
                file,
                "node_idle_read_timeout_ms",
                v,
                (NODE_IDLE_READ_TIMEOUT_MIN_MS, NODE_IDLE_READ_TIMEOUT_MAX_MS),
                "the idle bound must outlast the slowest client that keeps a connection warm \
                 between requests, and not be so long that a dead peer holds a connection thread \
                 for hours; omit the key for the default",
            )?;
            self.node_idle_read_timeout_ms = Some(v);
        }
        if let Some(v) = patch.market_data_heartbeat_ms {
            check_min_max(
                file,
                "md_heartbeat_ms",
                v,
                (MARKET_DATA_HEARTBEAT_MIN_MS, MARKET_DATA_HEARTBEAT_MAX_MS),
                "the heartbeat is the proof a quiet stream is alive: zero would write continuously, \
                 and a period beyond the maximum makes the client's three-period read deadline too \
                 slow to be a liveness signal; omit the key for the default",
            )?;
            self.market_data_heartbeat_ms = Some(v);
        }
        if let Some(v) = patch.accesshub_datahub_slots {
            check_min_max(
                file,
                "accesshub_datahub_slots",
                v,
                (MIN_ACCESSHUB_DATAHUB_SLOTS, MAX_ACCESSHUB_DATAHUB_SLOTS),
                "zero shuts the research cloud out of the datahub, and past half the datahub's shared \
                 connections its crowd takes the places the owner's desktop holds; omit the key for the default",
            )?;
            self.accesshub_datahub_slots = Some(v);
        }
        if let Some(v) = patch.recorder_retention_days_by_kind {
            // Parsed here only to REFUSE; the row keeps its text and the reader parses it again
            // with the same function (`crate::retention`), so the two cannot disagree.
            crate::retention::parse_retention_days_by_kind(&v).map_err(|why| {
                ConfigError::value(
                    file,
                    "recorder_retention_days_by_kind",
                    RefusalConfig::RetentionRefused { why },
                )
            })?;
            self.recorder_retention_days_by_kind = Some(v);
        }
        if let Some(v) = patch.datahub_news_poll_secs {
            check_feed_poll_secs(file, "datahub_news_poll_secs", v)?;
            self.datahub_news_poll_secs = Some(v);
        }
        if let Some(v) = patch.datahub_calendar_poll_secs {
            check_feed_poll_secs(file, "datahub_calendar_poll_secs", v)?;
            self.datahub_calendar_poll_secs = Some(v);
        }
        if let Some(v) = patch.datahub_equity_poll_secs {
            check_feed_poll_secs(file, "datahub_equity_poll_secs", v)?;
            self.datahub_equity_poll_secs = Some(v);
        }
        if let Some(v) = patch.datahub_sec_user_agent {
            check_sec_user_agent(&v).map_err(|why| {
                ConfigError::value(
                    file,
                    "datahub_sec_user_agent",
                    RefusalConfig::SecUserAgentRefused { value: v.clone(), why },
                )
            })?;
            self.datahub_sec_user_agent = Some(v);
        }
        if let Some(v) = patch.datahub_renew {
            // Parsed here only to REFUSE; the row keeps its text and the data daemon parses it again
            // with the same function (`crate::datahub_renew`), so the two cannot disagree.
            crate::datahub_renew::parse_datahub_renew(&v)
                .map_err(|refusal| ConfigError::value(file, "datahub_renew", refusal))?;
            self.datahub_renew = Some(v);
        }
        if let Some(v) = patch.datahub_renew_at_utc {
            if crate::datahub_renew::parse_datahub_renew_at_utc(&v).is_none() {
                return Err(ConfigError::value(
                    file,
                    "datahub_renew_at_utc",
                    RefusalConfig::DatahubRenewAtNotATime { value: v },
                ));
            }
            self.datahub_renew_at_utc = Some(v);
        }
        if let Some(v) = patch.datahub_renew_days {
            check_between(
                file,
                "datahub_renew_days",
                v,
                &crate::datahub_renew::DATAHUB_RENEW_DAYS,
                "a run re-asks at least the day it runs on, and at most what one archive import request \
                 takes; omit the key for 3",
            )?;
            self.datahub_renew_days = Some(v);
        }
        if let Some(v) = patch.datahub_renew_pause_ms {
            check_between(
                file,
                "datahub_renew_pause_ms",
                v,
                &crate::datahub_renew::DATAHUB_RENEW_PAUSE_MS,
                "a longer pause would stretch one run past its day; omit the key for 1000",
            )?;
            self.datahub_renew_pause_ms = Some(v);
        }
        if let Some(v) = patch.catalog_update_at_utc {
            // The renewal's `HH:MM` grammar and its refusal, which names no row of its own.
            if crate::datahub_renew::parse_datahub_renew_at_utc(&v).is_none() {
                return Err(ConfigError::value(
                    file,
                    "catalog_update_at_utc",
                    RefusalConfig::DatahubRenewAtNotATime { value: v },
                ));
            }
            self.catalog_update_at_utc = Some(v);
        }
        if let Some(v) = patch.catalog_update_off {
            self.catalog_update_off = Some(v);
        }
        if let Some(v) = patch.saved_runs_per_strategy {
            check_between(
                file,
                "saved_runs_per_strategy",
                v,
                &(1..=u32::MAX),
                "keeping 0 runs of a strategy file would delete the run a save has just written; \
                 omit the key to keep every run",
            )?;
            self.saved_runs_per_strategy = Some(v);
        }
        if let Some(v) = patch.optional_writes_min_free_mib {
            check_disk_mib(file, "optional_writes_min_free_mib", v)?;
            self.optional_writes_min_free_mib = Some(v);
        }
        if let Some(v) = patch.backtest_bar_cache_mib {
            if v > MAX_BACKTEST_BAR_CACHE_MIB {
                return Err(ConfigError::out_of_range(
                    file,
                    "backtest_bar_cache_mib",
                    v,
                    0,
                    MAX_BACKTEST_BAR_CACHE_MIB,
                    "the cache is held in the backtesthub's memory; 0 keeps none",
                ));
            }
            self.backtest_bar_cache_mib = Some(v);
        }
        if let Some(v) = patch.backtest_tick_cache_mib {
            if v > MAX_BACKTEST_BAR_CACHE_MIB {
                return Err(ConfigError::out_of_range(
                    file,
                    "backtest_tick_cache_mib",
                    v,
                    0,
                    MAX_BACKTEST_BAR_CACHE_MIB,
                    "the cache is held in the backtesthub's memory; 0 keeps none",
                ));
            }
            self.backtest_tick_cache_mib = Some(v);
        }
        if let Some(v) = patch.user_home_budget_mib {
            check_between(
                file,
                "user_home_budget_mib",
                v,
                &(1..=u32::MAX),
                "a budget of 0 MiB would refuse every write into a user's home; omit the key for no budget",
            )?;
            self.user_home_budget_mib = Some(v);
        }
        if let Some(v) = patch.accesshub_public_url {
            check_origin(file, "accesshub_public_url", &v)?;
            self.accesshub_public_url = Some(v);
        }
        if let Some(v) = patch.accesshub_pass_issuers {
            // Checked here only to REFUSE; the door parses the row's text again (`check_pass_issuers`'s doc).
            check_pass_issuers(&v)
                .map_err(|refusal| ConfigError::value(file, "accesshub_pass_issuers", refusal))?;
            self.accesshub_pass_issuers = Some(v);
        }
        if let Some(v) = patch.accesshub_auth_server {
            check_origin(file, "accesshub_auth_server", &v)?;
            self.accesshub_auth_server = Some(v);
        }
        if let Some(v) = patch.accesshub_device_page {
            check_page(file, "accesshub_device_page", &v)?;
            self.accesshub_device_page = Some(v);
        }
        if let Some(v) = patch.tariff_limits {
            // Parsed here only to REFUSE; the row keeps its text and the backtesthub parses it again with the same
            // function (`crate::tariffs`), so the two cannot disagree.
            crate::tariffs::parse_tariff_limits(&v)
                .map_err(|refusal| ConfigError::value(file, "tariff_limits", refusal))?;
            self.tariff_limits = Some(v);
        }
        if let Some(v) = patch.supervised_daemons {
            check_non_blank(file, "supervised_daemons", &v)?;
            self.supervised_daemons = Some(v);
        }
        Ok(())
    }
}

/// A door's URL row (`config.accesshub_public_url`, `config.accesshub_auth_server`): `http://` or `https://` and a
/// host (a port allowed), nothing after it, so a pass's `aud` and the metadata's addresses are one spelling.
fn check_origin(file: &Path, key: &str, v: &str) -> Result<(), ConfigError> {
    let host = v.strip_prefix("https://").or_else(|| v.strip_prefix("http://")).unwrap_or_default();
    let bare = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    if bare {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::AccesshubOrigin { value: v.to_string() }))
}

/// The door's device page (`config.accesshub_device_page`): [`check_origin`]'s origin, then a path of its own, and no
/// query or fragment, because the door appends its own query (`verification_uri_complete`); no blank, quote or
/// backslash, so the URL reaches a browser as written.
fn check_page(file: &Path, key: &str, v: &str) -> Result<(), ConfigError> {
    let rest = v.strip_prefix("https://").or_else(|| v.strip_prefix("http://")).unwrap_or_default();
    let host = rest.split('/').next().unwrap_or_default();
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    let plain = rest.bytes().all(|b| b.is_ascii_graphic() && !b"?#\"'\\`<>".contains(&b));
    if host_ok && plain {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::AccesshubDevicePage { value: v.to_string() }))
}

/// A tool feed's poll cadence, in seconds: [`MIN_FEED_POLL_SECS`] to [`MAX_FEED_POLL_SECS`], both
/// ends taken. Outside it the value is REFUSED, never clamped — a clamp is a cadence the operator
/// believes they filed and has not, and for the keyed providers it is a different spend of a quota
/// only they know.
fn check_feed_poll_secs(file: &Path, key: &str, v: u32) -> Result<(), ConfigError> {
    let refusal = if v < MIN_FEED_POLL_SECS {
        RefusalConfig::FeedPollBelowFirstRetry { value: v, min: MIN_FEED_POLL_SECS }
    } else if v > MAX_FEED_POLL_SECS {
        RefusalConfig::FeedPollAboveOneDay { value: v, max: MAX_FEED_POLL_SECS }
    } else {
        return Ok(());
    };
    Err(ConfigError::value(file, key, refusal))
}

/// A count or a window that means nothing at zero — the reader ignores a `0` and runs its default,
/// so a `0` row would be a setting that silently changes nothing.
fn check_at_least_one(file: &Path, key: &str, v: u32) -> Result<(), ConfigError> {
    if v >= 1 {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::ZeroNotUsable))
}

/// A count or a window with a CEILING: above `max` the value is one the reader would honour and the
/// behaviour it feeds could not survive, so it is refused rather than clamped (a clamp is a setting
/// the operator believes they filed and has not). `why` says what the ceiling protects.
fn check_at_most(
    file: &Path,
    key: &str,
    v: u32,
    max: u32,
    why: &'static str,
) -> Result<(), ConfigError> {
    if v <= max {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::AboveMaximum { value: v, max, why }))
}

/// A cadence with an OFF word: `0` switches the feature off (the key's own spelling of "not wired",
/// the same word `config.reconcile_interval_ms` uses) and any other value must sit in
/// `min..=max`. Refused rather than clamped: `why` says what the range protects.
fn check_cadence_ms(
    file: &Path,
    key: &str,
    v: u32,
    min: u32,
    max: u32,
    why: &'static str,
) -> Result<(), ConfigError> {
    if v == 0 || (min..=max).contains(&v) {
        return Ok(());
    }
    Err(ConfigError::value(
        file,
        key,
        RefusalConfig::CadenceOutsideRange { value: v, min, max, why },
    ))
}

/// A preflight disk floor, in MiB: at least 1 (a `0` floor can never be crossed, so it is a check
/// that was switched off by accident, not a floor) and at most [`MAX_PREFLIGHT_DISK_MIB`].
fn check_disk_mib(file: &Path, key: &str, v: u32) -> Result<(), ConfigError> {
    if (1..=MAX_PREFLIGHT_DISK_MIB).contains(&v) {
        return Ok(());
    }
    Err(ConfigError::value(
        file,
        key,
        RefusalConfig::DiskFloorOutsideRange { value: v, max: MAX_PREFLIGHT_DISK_MIB },
    ))
}

/// A count or a window that must lie in `range` (inclusive). Both ends are refused, with the range
/// spelled out: a value the reader would honour but the behaviour it feeds could not survive is a
/// setting the operator must be told about, so it is never clamped. `why` says what the range
/// protects and what omitting the key does.
fn check_between(
    file: &Path,
    key: &str,
    v: u32,
    range: &RangeInclusive<u32>,
    why: &'static str,
) -> Result<(), ConfigError> {
    if range.contains(&v) {
        return Ok(());
    }
    let (start, end) = (*range.start(), *range.end());
    Err(ConfigError::value(file, key, RefusalConfig::NotBetween { value: v, start, end, why }))
}

/// A window with a FLOOR and a CEILING, `range` being `(min, max)` inclusive: outside it the value is
/// one the reader would honour and the behaviour it feeds could not survive, so it is refused rather
/// than clamped. Below the floor says "minimum", above the ceiling is [`check_at_most`]'s sentence.
fn check_min_max(
    file: &Path,
    key: &str,
    v: u32,
    range: (u32, u32),
    why: &'static str,
) -> Result<(), ConfigError> {
    let (min, max) = range;
    if v < min {
        return Err(ConfigError::value(
            file,
            key,
            RefusalConfig::BelowMinimum { value: v, min, why },
        ));
    }
    check_at_most(file, key, v, max, why)
}

/// A money tolerance: finite and not negative. A negative band flags every balance as drifted and a
/// non-finite one flags none (the comparison is `drift.abs() > band`).
fn check_non_negative(file: &Path, key: &str, v: f64) -> Result<(), ConfigError> {
    if v.is_finite() && v >= 0.0 {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::NegativeOrNotFinite { value: v }))
}

/// A text value in the reader's own grammar: this crate checks only that it says something.
fn check_non_blank(file: &Path, key: &str, v: &str) -> Result<(), ConfigError> {
    if !v.trim().is_empty() {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::Blank))
}

/// The FILE-layer origin parse: `vike_model::OrderClientIdOrigin`'s own rule, wrapped in this layer's
/// error shape so a bad tag names the file and the key. The rule itself is NOT restated here —
/// `crates/vike-model/src/orders/client_id/origin.rs`'s `OrderClientIdOrigin::parse` is the single authority
/// for what a tag may be, and its `OrderClientIdOriginError` already explains each refusal in terms an operator
/// can act on.
fn parse_origin(file: &Path, v: &str) -> Result<vike_model::OrderClientIdOrigin, ConfigError> {
    vike_model::OrderClientIdOrigin::parse(v).map_err(|e| {
        ConfigError::value(
            file,
            "instance_origin",
            RefusalConfig::InvalidOrigin { error: e.to_string() },
        )
    })
}
