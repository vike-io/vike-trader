//! The decision-0111 P3 rows: the reconcile policy and cadences, the node ack wait, paper slippage
//! and its table, the preflight disk pair, the journal alerts and the trading-runtime cadences.

use super::*;

// -- the decision-0111 P3 rows ----------------------------------------------------------------

/// `config.reconcile_policy` takes exactly the four words, one spelling each, and REFUSES the rest,
/// with the refusal sentence it always printed; the stored word is what `config show` renders back.
#[test]
fn the_reconcile_policy_row_takes_the_four_words_and_refuses_everything_else() {
    for policy in vike_model::ReconcilePolicyName::ALL {
        let word = policy.word();
        let c = apply_p3(ConfigPatch { reconcile_policy: Some(word.into()), ..Default::default() })
            .unwrap_or_else(|e| panic!("{word}: {e}"));
        assert_eq!(c.reconcile_policy, Some(policy));
        // `config show` and the drift report render the field through serde: the word, verbatim.
        let shown = toml::Table::try_from(&c).expect("a Config renders as TOML");
        let shown = shown.get("reconcile_policy").and_then(toml::Value::as_str);
        assert_eq!(shown, Some(word), "{word}: what config show prints");
    }
    for bad in ["quarintine", "Quarantine", "external_quarantine", "external", "", "SECRET"] {
        let msg =
            apply_p3(ConfigPatch { reconcile_policy: Some(bad.into()), ..Default::default() })
                .unwrap_err();
        assert_eq!(
            msg,
            "config.toml: reconcile_policy = … must be one of: hybrid, synthesize, quarantine, \
             external-quarantine (lower case, one spelling each)",
            "{bad:?}: the refusal is the sentence it always was, and never echoes the value"
        );
    }
}

/// Every other P3 bound refuses a value the reader would silently replace with its default (or
/// misread), and takes an ordinary one.
#[test]
fn the_p3_bounds_refuse_what_the_reader_would_silently_replace() {
    let refused = [
        (
            "reconcile_lookback_ms",
            ConfigPatch { reconcile_lookback_ms: Some(0), ..Default::default() },
        ),
        (
            "journal_snapshot_every",
            ConfigPatch { journal_snapshot_every: Some(0), ..Default::default() },
        ),
        (
            "reconcile_balance_tol_abs",
            ConfigPatch { reconcile_balance_tol_abs: Some(-1.0), ..Default::default() },
        ),
        (
            "reconcile_balance_tol_rel",
            ConfigPatch { reconcile_balance_tol_rel: Some(f64::NAN), ..Default::default() },
        ),
        (
            "tradehub_control_rate",
            ConfigPatch { tradehub_control_rate: Some(0.0), ..Default::default() },
        ),
        (
            "tradehub_control_rate",
            ConfigPatch { tradehub_control_rate: Some(f64::INFINITY), ..Default::default() },
        ),
        ("pin_cores", ConfigPatch { pin_cores: Some("  ".into()), ..Default::default() }),
        (
            "datahub_live_resident",
            ConfigPatch { datahub_live_resident: Some(String::new()), ..Default::default() },
        ),
        (
            "datahub_md_attach_venues",
            ConfigPatch {
                datahub_market_data_attach_venues: Some("  ".into()),
                ..Default::default()
            },
        ),
        (
            "datahub_bind_addr",
            ConfigPatch { datahub_bind_addr: Some("localhost".into()), ..Default::default() },
        ),
    ];
    for (key, patch) in refused {
        let msg = apply_p3(patch).unwrap_err();
        assert!(msg.contains(key), "{key}: {msg}");
    }

    let c = apply_p3(ConfigPatch {
        reconcile_interval_ms: Some(0),
        reconcile_audit_ms: Some(0),
        reconcile_lookback_ms: Some(1),
        reconcile_startup_delay_ms: Some(0),
        reconcile_balance_tol_abs: Some(0.0),
        reconcile_balance_tol_rel: Some(1e-4),
        tradehub_control_rate: Some(0.5),
        pin_cores: Some("md:28,core:29".into()),
        datahub_bind_addr: Some("127.0.0.1:17878".into()),
        datahub_live_resident: Some("binance:BTCUSDT:depth".into()),
        journal_snapshot_every: Some(1),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(c.reconcile_interval_ms, Some(0), "0 is the reader's own 'no repeat' spelling");
    assert_eq!(c.reconcile_audit_ms, Some(0), "0 is the reader's own 'no audit' spelling");
    assert_eq!(c.tradehub_control_rate, Some(0.5));
    assert_eq!(c.journal_snapshot_every, Some(1));
}

/// `config.reconcile_startup_delay_ms` has a CEILING, and it is not the reader's: the reader would
/// honour any `u32`. It is half the window in which a restored order mutes its strategy's tagged
/// resubmit, because the first pass is what ends that refusal — a pass that starts after the window
/// leaves the order resting unregistered beside the strategy's new quote. So one millisecond over
/// the bound is REFUSED, naming the key and the bound; the refusal never clamps; and `0`, the
/// default's `2000` and the bound itself are taken.
#[test]
fn the_startup_delay_is_refused_above_half_the_restore_window() {
    let bound = MAX_RECONCILE_STARTUP_DELAY_MS;
    for over in [bound + 1, bound * 2, u32::MAX] {
        let mut c = Config::default();
        let err = c
            .apply(
                ConfigPatch { reconcile_startup_delay_ms: Some(over), ..Default::default() },
                file(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: reconcile_startup_delay_ms = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&format!("maximum {bound}")), "{over}: it names the bound: {err}");
        assert_eq!(
            c.reconcile_startup_delay_ms, None,
            "{over}: refused, never clamped to the bound"
        );
    }

    for ok in [0, 2_000, bound] {
        let c =
            apply_p3(ConfigPatch { reconcile_startup_delay_ms: Some(ok), ..Default::default() })
                .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.reconcile_startup_delay_ms, Some(ok));
    }
}

/// `config.node_ack_wait_ms` defaults to the control door's price hold plus a margin (a client that
/// hangs up inside the hold never reads its refusal), and its range is closed on both sides: the
/// bounds themselves are taken, one millisecond either side is REFUSED naming the key, the value and
/// both bounds, and a refusal leaves the field where it was — nothing clamps.
#[test]
fn the_node_ack_wait_outlasts_the_doors_price_hold_and_is_a_closed_range() {
    use crate::config::{ACK_WAIT_MARGIN_MS, DOOR_PRICE_WAIT_MS};
    assert_eq!(Config::default().node_ack_wait_ms, DEFAULT_NODE_ACK_WAIT_MS);
    assert_eq!(DEFAULT_NODE_ACK_WAIT_MS, DOOR_PRICE_WAIT_MS + ACK_WAIT_MARGIN_MS);
    assert_eq!((DOOR_PRICE_WAIT_MS, DEFAULT_NODE_ACK_WAIT_MS), (4_000, 6_000));
    const { assert!(DEFAULT_NODE_ACK_WAIT_MS > DOOR_PRICE_WAIT_MS, "the client outlasts the hold") };
    assert_eq!((MIN_NODE_ACK_WAIT_MS, MAX_NODE_ACK_WAIT_MS), (500, 30_000));

    for ok in [MIN_NODE_ACK_WAIT_MS, DEFAULT_NODE_ACK_WAIT_MS, 12_345, MAX_NODE_ACK_WAIT_MS] {
        let c = apply_p3(ConfigPatch { node_ack_wait_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.node_ack_wait_ms, ok);
    }
    for bad in [0, MIN_NODE_ACK_WAIT_MS - 1, MAX_NODE_ACK_WAIT_MS + 1, u32::MAX] {
        let mut c = Config::default();
        let err = c
            .apply(ConfigPatch { node_ack_wait_ms: Some(bad), ..Default::default() }, file())
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with(&format!("config.toml: node_ack_wait_ms = {bad} is outside")),
            "the refusal names the file, the KEY and the value: {err}"
        );
        assert!(err.contains("500..=30000"), "{bad}: it names both bounds: {err}");
        assert_eq!(c.node_ack_wait_ms, DEFAULT_NODE_ACK_WAIT_MS, "{bad}: refused, never clamped");
    }
}

// -- the trading-mount batch ------------------------------------------------------------------

/// **The three retired paper rows are refused BY NAME** (decision 0327), whatever value a stored row holds, each
/// naming where its number lives now and the `config unset` line that removes it: a store that still carries one
/// cannot load, so an operator who set it never believes it is in force.
#[test]
fn the_retired_paper_rows_are_refused_by_name() {
    let mut c = Config::default();
    for (key, patch, now) in [
        (
            "paper_slippage",
            ConfigPatch { paper_slippage: Some(serde::de::IgnoredAny), ..Default::default() },
            "what its STRATEGY",
        ),
        (
            "paper_slippage_table",
            ConfigPatch { paper_slippage_table: Some(serde::de::IgnoredAny), ..Default::default() },
            "what its STRATEGY",
        ),
        (
            "paper_volume_limit",
            ConfigPatch { paper_volume_limit: Some(serde::de::IgnoredAny), ..Default::default() },
            "exchange.volume_limit",
        ),
    ] {
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(err.starts_with(&format!("config.toml: {key} = ")), "{key}: the KEY leads: {err}");
        assert!(err.contains(now), "{key}: names where it lives now: {err}");
        assert!(err.contains(&format!("vike-trader config unset config.{key}")), "{key}: {err}");
    }
    assert_eq!(c, Config::default(), "nothing was applied");
}

/// The two preflight disk floors are each in `1..=MAX_PREFLIGHT_DISK_MIB` — `0` is a floor that can
/// never be crossed (a check switched off by accident) and a larger figure is bytes written where
/// MiB are read — and the refusal names the key and the range. Nothing is clamped.
#[test]
fn each_preflight_disk_floor_is_refused_outside_its_range() {
    let max = MAX_PREFLIGHT_DISK_MIB;
    for bad in [0, max + 1, u32::MAX] {
        for key in ["preflight_disk_warn_mib", "preflight_disk_fail_mib"] {
            // The range is judged before the pair, so only the RANGE can be what refuses here.
            let patch = if key == "preflight_disk_warn_mib" {
                ConfigPatch { preflight_disk_warn_mib: Some(bad), ..Default::default() }
            } else {
                ConfigPatch { preflight_disk_fail_mib: Some(bad), ..Default::default() }
            };
            let mut c = Config::default();
            let err = c.apply(patch, file()).unwrap_err().to_string();
            assert!(err.starts_with(&format!("config.toml: {key} = ")), "{key}={bad}: {err}");
            assert!(err.contains(&format!("1..={max}")), "{key}={bad}: it names the range: {err}");
            assert_eq!(c, Config::default(), "{key}={bad}: refused, nothing written");
        }
    }
    for (warn, fail) in [(2, 1), (max, 1), (max, max - 1)] {
        let c = apply_p3(ConfigPatch {
            preflight_disk_warn_mib: Some(warn),
            preflight_disk_fail_mib: Some(fail),
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{warn}/{fail}: {e}"));
        assert_eq!(
            (c.preflight_disk_warn_mib, c.preflight_disk_fail_mib),
            (Some(warn), Some(fail))
        );
    }
}

/// The two journal alert rows take both ends of [`JOURNAL_ALERT_MIB`] and refuse `0` and a figure past it, by key,
/// never clamping; with no row each is absent (the reader's compiled default, which lies in the range).
#[test]
fn the_journal_alert_rows_are_refused_outside_their_range() {
    let (min, max) = (*JOURNAL_ALERT_MIB.start(), *JOURNAL_ALERT_MIB.end());
    assert!(JOURNAL_ALERT_MIB.contains(&DEFAULT_JOURNAL_SIZE_ALERT_MIB));
    assert!(JOURNAL_ALERT_MIB.contains(&DEFAULT_JOURNAL_GROWTH_ALERT_MIB_PER_HOUR));
    let c = Config::default();
    assert_eq!((c.journal_size_alert_mib, c.journal_growth_alert_mib_per_hour), (None, None));
    for ok in [min, max] {
        let c = apply_p3(ConfigPatch {
            journal_size_alert_mib: Some(ok),
            journal_growth_alert_mib_per_hour: Some(ok),
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(
            (c.journal_size_alert_mib, c.journal_growth_alert_mib_per_hour),
            (Some(ok), Some(ok))
        );
    }
    for bad in [0, max + 1] {
        for key in ["journal_size_alert_mib", "journal_growth_alert_mib_per_hour"] {
            let patch = if key == "journal_size_alert_mib" {
                ConfigPatch { journal_size_alert_mib: Some(bad), ..Default::default() }
            } else {
                ConfigPatch { journal_growth_alert_mib_per_hour: Some(bad), ..Default::default() }
            };
            let mut c = Config::default();
            let err = c.apply(patch, file()).unwrap_err();
            assert!(
                matches!(&err, ConfigError::Value { key: k, .. } if k == key),
                "{key}={bad}: {err}"
            );
            assert_eq!(c, Config::default(), "{key}={bad}: refused, nothing written");
        }
    }
}

/// **The pair must order — warn ABOVE fail — and a floor not written counts at its DEFAULT.** A
/// `warn` at or below the `fail` floor is a warning that can never be reached, so it is refused
/// naming BOTH keys (the key written leads, the other is in the message), at the write and at the
/// load. The defaults are the compiled floors, so one key alone can still be refused for its twin.
#[test]
fn the_preflight_disk_pair_must_order_with_unwritten_floors_at_their_defaults() {
    let warn_default = DEFAULT_PREFLIGHT_DISK_WARN_MIB;
    let fail_default = DEFAULT_PREFLIGHT_DISK_FAIL_MIB;
    assert!(warn_default > fail_default, "premise: the defaults order");

    let refused = |warn: Option<u32>, fail: Option<u32>| {
        let mut c = Config::default();
        let patch = ConfigPatch {
            preflight_disk_warn_mib: warn,
            preflight_disk_fail_mib: fail,
            ..Default::default()
        };
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert_eq!(c, Config::default(), "{warn:?}/{fail:?}: refused, nothing written");
        err
    };
    let both_keys_named = |err: &str| {
        assert!(err.contains("preflight_disk_warn_mib"), "{err}");
        assert!(err.contains("preflight_disk_fail_mib"), "{err}");
    };

    // Both written, the wrong way round and equal: the WARN key leads.
    for (warn, fail) in [(100, 500), (500, 500)] {
        let err = refused(Some(warn), Some(fail));
        assert!(err.starts_with("config.toml: preflight_disk_warn_mib = "), "{err}");
        both_keys_named(&err);
    }
    // `warn` alone, at or below the DEFAULT fail floor.
    for warn in [1, fail_default - 1, fail_default] {
        let err = refused(Some(warn), None);
        assert!(err.starts_with("config.toml: preflight_disk_warn_mib = "), "{err}");
        both_keys_named(&err);
        assert!(err.contains(&format!("({fail_default})")), "it states the default it met: {err}");
    }
    // `fail` alone, at or above the DEFAULT warn floor: the FAIL key leads.
    for fail in [warn_default, warn_default + 1, MAX_PREFLIGHT_DISK_MIB] {
        let err = refused(None, Some(fail));
        assert!(err.starts_with("config.toml: preflight_disk_fail_mib = "), "{err}");
        both_keys_named(&err);
        assert!(err.contains(&format!("({warn_default})")), "it states the default it met: {err}");
    }
    // …and a floor already held by an earlier layer counts as written, not as the default.
    let mut c = Config { preflight_disk_warn_mib: Some(8_000), ..Config::default() };
    let err = c
        .apply(ConfigPatch { preflight_disk_fail_mib: Some(9_000), ..Default::default() }, file())
        .unwrap_err()
        .to_string();
    both_keys_named(&err);
    assert_eq!(c.preflight_disk_fail_mib, None);

    // What orders is taken: the pair, and either key alone against the other's default.
    for (warn, fail) in
        [(Some(500), Some(100)), (Some(fail_default + 1), None), (None, Some(warn_default - 1))]
    {
        let c = apply_p3(ConfigPatch {
            preflight_disk_warn_mib: warn,
            preflight_disk_fail_mib: fail,
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{warn:?}/{fail:?}: {e}"));
        assert_eq!((c.preflight_disk_warn_mib, c.preflight_disk_fail_mib), (warn, fail));
    }
}

/// `config.inflight_confirm_ms` is `0` (off) or a cadence in `MIN..=MAX`, both ends included, and
/// REFUSES everything between and beyond naming the key and the range: a sub-second cadence is a
/// request storm against a venue that is already slow, and past a minute the rung is behind the
/// stuck-order ladder it exists to beat. Nothing is clamped.
#[test]
fn the_inflight_confirm_row_is_off_or_a_cadence_in_range() {
    for ok in [0, MIN_INFLIGHT_CONFIRM_MS, 2_000, MAX_INFLIGHT_CONFIRM_MS] {
        let c = apply_p3(ConfigPatch { inflight_confirm_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.inflight_confirm_ms, Some(ok), "{ok}: stored as written, `0` included");
    }
    for bad in [1, 500, MIN_INFLIGHT_CONFIRM_MS - 1, MAX_INFLIGHT_CONFIRM_MS + 1, u32::MAX] {
        let mut c = Config::default();
        let err = c
            .apply(ConfigPatch { inflight_confirm_ms: Some(bad), ..Default::default() }, file())
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: inflight_confirm_ms = "),
            "{bad}: the KEY leads: {err}"
        );
        assert!(
            err.contains(&format!("{MIN_INFLIGHT_CONFIRM_MS}..={MAX_INFLIGHT_CONFIRM_MS}")),
            "{bad}: it names the range: {err}"
        );
        assert!(err.contains("or 0 for off"), "{bad}: it names the off word: {err}");
        assert_eq!(c.inflight_confirm_ms, None, "{bad}: refused, never clamped");
    }
}

/// `config.strategy_state_save_ms` is `0` (off) or a cadence in `MIN..=MAX`, both ends included, and
/// REFUSES everything between and beyond naming the key and the range: every save is an fsynced
/// file write on the core thread, and past an hour a crash loses more than the clean-shutdown save
/// would have kept. Nothing is clamped.
#[test]
fn the_state_save_row_is_off_or_a_cadence_in_range() {
    for ok in [0, MIN_STRATEGY_STATE_SAVE_MS, 60_000, MAX_STRATEGY_STATE_SAVE_MS] {
        let c = apply_p3(ConfigPatch { strategy_state_save_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.strategy_state_save_ms, Some(ok), "{ok}: stored as written, `0` included");
    }
    for bad in [1, 999, MIN_STRATEGY_STATE_SAVE_MS - 1, MAX_STRATEGY_STATE_SAVE_MS + 1, u32::MAX] {
        let mut c = Config::default();
        let patch = ConfigPatch { strategy_state_save_ms: Some(bad), ..Default::default() };
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(
            err.starts_with("config.toml: strategy_state_save_ms = "),
            "{bad}: the KEY leads: {err}"
        );
        assert!(
            err.contains(&format!("{MIN_STRATEGY_STATE_SAVE_MS}..={MAX_STRATEGY_STATE_SAVE_MS}")),
            "{bad}: it names the range: {err}"
        );
        assert!(err.contains("or 0 for off"), "{bad}: it names the off word: {err}");
        assert_eq!(c.strategy_state_save_ms, None, "{bad}: refused, never clamped");
    }
}

/// `config.bar_moment_timeout_ms` is a wait in `MIN..=MAX` (decision 0307's live moment), both ends included, and
/// REFUSES everything beyond, naming the key and the bound it missed: nothing is clamped, and no row is the
/// core's default.
#[test]
fn the_moment_timeout_row_is_refused_outside_its_range_and_never_clamped() {
    let (min, max) = (MIN_BAR_MOMENT_TIMEOUT_MS, MAX_BAR_MOMENT_TIMEOUT_MS);
    assert_eq!((min, max), (100, 60_000));
    for ok in [min, 2_000, max] {
        let c = apply_p3(ConfigPatch { bar_moment_timeout_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.bar_moment_timeout_ms, Some(ok));
    }
    for (bad, needle) in [
        (0, format!("minimum {min}")),
        (min - 1, format!("minimum {min}")),
        (max + 1, format!("maximum {max}")),
        (u32::MAX, format!("maximum {max}")),
    ] {
        let mut c = Config::default();
        let patch = ConfigPatch { bar_moment_timeout_ms: Some(bad), ..Default::default() };
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(
            err.starts_with("config.toml: bar_moment_timeout_ms = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&needle), "{bad}: it names the bound it missed: {err}");
        assert_eq!(c.bar_moment_timeout_ms, None, "{bad}: refused, never clamped");
    }
}

/// A patch that names none of the batch's keys changes nothing: the default `Config` is what the
/// mount read before the rows existed.
#[test]
fn a_patch_without_the_batch_keys_leaves_every_one_of_them_unset() {
    let c = apply_p3(ConfigPatch::default()).unwrap();
    assert_eq!(c, Config::default());
    assert_eq!((c.preflight_disk_warn_mib, c.preflight_disk_fail_mib), (None, None));
    assert_eq!(c.inflight_confirm_ms, None);
    assert_eq!(c.strategy_state_save_ms, None);
}
