//! Decision 0111: every setting the environment carried refuses startup, naming its row.

use super::*;

// --- decision 0111: every setting the environment carried ------------------------------------------

/// **Every flag's former variable refuses startup and prints the `flags.*` line that replaces it.**
/// Decision 0111 deleted the flags' environment layer, so a variable left in a unit, a drop-in or a
/// shell would otherwise configure nothing in silence. The exact-`1` grammar the layer read maps to
/// `true`, anything else to `false`.
#[test]
fn every_flag_variable_refuses_naming_its_row() {
    for m in crate::FLAG_REGISTRY {
        let on = refuse_removed_env(&env(&[(m.env, "1")])).unwrap_err();
        assert!(on.contains("NO LONGER READ"), "{}: {on}", m.env);
        // The two Polymarket gates and the five pollers keep their decision-0095 rows; every other
        // flag's row names its own key.
        let row = REMOVED_ENV.iter().find(|r| r.var == m.env).expect("a REMOVED_ENV row");
        if row.key == Some(format!("flags.{}", m.field).as_str()) {
            assert!(
                on.contains(&format!("vike-trader config set flags.{} true", m.field)),
                "{}=1 must print the line that writes its row: {on}",
                m.env
            );
            let off = refuse_removed_env(&env(&[(m.env, "0")])).unwrap_err();
            assert!(
                off.contains(&format!("vike-trader config set flags.{} false", m.field)),
                "{}=0: {off}",
                m.env
            );
        }
    }
}

/// **The variables the CI box's units carry today refuse, each printing the line that reproduces its
/// value as a row** — the operator note of decision 0111's P5/P6 is exactly these lines.
#[test]
fn the_daemon_variables_refuse_with_the_line_that_reproduces_their_value() {
    for (var, raw, line) in [
        ("VIKE_RECONCILE", "1", "vike-trader config set flags.reconcile true"),
        ("VIKE_RECONCILE_BALANCE", "1", "vike-trader config set flags.reconcile_balance true"),
        (
            "VIKE_RECONCILE_POLICY",
            "quarantine",
            "vike-trader config set config.reconcile_policy quarantine",
        ),
        (
            "VIKE_RECONCILE_INTERVAL_MS",
            "30000",
            "vike-trader config set config.reconcile_interval_ms 30000",
        ),
        (
            "VIKE_TRADEHUB_CONTROL_RATE",
            "5",
            "vike-trader config set config.tradehub_control_rate 5",
        ),
        ("VIKE_PIN_CORES", "md:2,core:3", "vike-trader config set config.pin_cores md:2,core:3"),
        (
            "VIKE_JOURNAL_SNAPSHOT_EVERY",
            "512",
            "vike-trader config set config.journal_snapshot_every 512",
        ),
        ("VIKE_INSTANCE_ORIGIN", "east", "vike-trader config set config.instance_origin east"),
        ("VIKE_LOG", "debug", "vike-trader config set preferences.log_level debug"),
        ("VIKE_LOG_FILE_LEVEL", "warn", "vike-trader config set preferences.log_file_level warn"),
        ("VIKE_STYLE", "3", "vike-trader config set preferences.chart_style 3"),
        (
            "VIKE_BACKTEST_ADDR",
            "127.0.0.1:17880",
            "vike-trader config set config.backtest_addr 127.0.0.1:17880",
        ),
        ("VIKE_TRADEHUB_CONTROL", "1", "vike-trader config set flags.tradehub_control true"),
        ("VIKE_DATAHUB_LIVE", "1", "vike-trader config set flags.datahub_live true"),
        ("VIKE_DATAHUB_CHART_SEED", "1", "vike-trader config set flags.datahub_chart_seed true"),
        (
            "VIKE_DATAHUB_ADDR",
            "127.0.0.1:17878",
            "vike-trader config set config.datahub_bind_addr 127.0.0.1:17878",
        ),
        (
            "VIKE_DATAHUB_STORE",
            "/srv/data/hist",
            "vike-trader config set config.store_root /srv/data/hist",
        ),
        (
            "VIKE_HIST_STORE",
            "/srv/data/hist",
            "vike-trader config set config.store_root /srv/data/hist",
        ),
        ("VIKE_JOURNAL_DIR", "/srv/wal", "vike-trader config set config.journal_dir /srv/wal"),
        ("VIKE_SWEEP_THREADS", "2", "vike-trader config set preferences.sweep_threads 2"),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains("decision 0111"), "{var}: {err}");
        assert!(err.contains(line), "{var}={raw} must print `{line}`:\n{err}");
        assert!(err.contains(&format!("then unset {var}.")), "{var}: {err}");
    }
}

/// **The GUI's and the CLI's own variables refuse the same way** (decision 0111, phase P7): each
/// prints the line that writes its row into THIS box's database — the PC's, for the desktop and
/// `vike-trader`, not the daemon's.
#[test]
fn the_client_variables_refuse_with_the_line_that_writes_their_row() {
    for (var, raw, line) in [
        ("VIKE_MAX_ORDER_QTY", "5", "vike-trader config set preferences.max_order_qty 5"),
        (
            "VIKE_EXPORT_DIR",
            "/home/me/charts",
            "vike-trader config set preferences.export_dir /home/me/charts",
        ),
    ] {
        let err = refuse_removed_env(&env(&[(var, raw)])).unwrap_err();
        assert!(err.contains("decision 0111"), "{var}: {err}");
        assert!(err.contains(line), "{var}={raw} must print `{line}`:\n{err}");
        assert!(err.contains(&format!("then unset {var}.")), "{var}: {err}");
    }
}

/// The rows with no key to write — two derived paths, and two variables that configured nothing —
/// refuse and say what replaced them, printing no `config set` line of their own.
#[test]
fn the_keyless_0111_variables_refuse_and_say_why() {
    for (var, says) in [
        (
            "VIKE_ALERTS",
            "the alert-rules file is always `alerts.json` in the state directory the daemon \
             booted with (`<settings>/state/alerts.json`; `VIKE_SETTINGS_DIR` moves it together \
             with the settings), and a variable naming another file would be a rules file nothing \
             reads",
        ),
        (
            "VIKE_DATAHUB_VENUE_CATALOG",
            "it has configured nothing since the venue catalog became ON by default (decision \
             0066): a datahub serves the venue-catalog verb unless the `flags.venue_catalog_off` \
             row refuses it — write that row `true` with `config set` if this variable was meant \
             to turn the catalog off",
        ),
        (
            "VIKE_RECORD_DVOL",
            "the `record_dvol` flag it fed was deleted because nothing read it, on either \
             spelling; the DVOL feed is unmounted rather than removed \
             (`vike_deribit::spawn_deribit_feed_dvol` takes its enable gate as a parameter)",
        ),
        (
            "VIKE_RECORD_CHAINS_CADENCE_MS",
            "the option-chain recorder it tuned is mounted by the data daemon behind the \
             `flags.record_chains` row, and its cadence is the \
             `config.datahub_chain_cadence_secs` row now, written in SECONDS (this variable \
             counted milliseconds, so nothing is converted for you); with no such row the \
             recorder keeps `vike_data::rec::chain_rec::DEFAULT_CHAIN_CADENCE_MS`: one snapshot \
             per expiry per minute",
        ),
        (
            "VIKE_STATE_ROOT",
            "the state tree is always the settings directory's `state/` (`<settings>/state`): \
             `VIKE_SETTINGS_DIR` moves it together with the settings, the credentials and the \
             logs, so the log home, `alerts.json` and the strategy sidecars can never hang off a \
             different project from the settings that wrote them",
        ),
        (
            "VIKE_COUNTERS_FILE",
            "nothing reads it: the one tool that took the counters file as an argument is deleted",
        ),
        (
            "VIKE_BACKTEST_NAMED_RUN",
            "nothing reads it: the named run it armed is deleted, and a backtest runs a profile",
        ),
    ] {
        let err = refuse_removed_env(&env(&[(var, "1")])).unwrap_err();
        assert!(err.contains(says), "{var}: {err}");
        // The whole refusal: its `why`, and no row to write.
        assert_eq!(
            err,
            format!(
                "{var} is set, but {var} is NO LONGER READ — removed in decision 0111 (no setting \
                 lives in the environment), because {says}.\nthen unset {var}.\n"
            ),
            "{var} has no row to write"
        );
    }
}

/// The process SHAPES decision 0111 made arguments refuse naming the argument that replaced them.
#[test]
fn the_0111_process_shapes_refuse_naming_their_argument() {
    for (var, says) in [
        (
            "VIKE_API_BASE",
            "the vikedata_backfill tool takes it on its command line: pass --api-base <URL>",
        ),
        (
            "VIKE_STRATEGY_BUILDER_PORT",
            "the strategy builder takes it on its command line: pass --port <PORT>",
        ),
        (
            "VIKE_STRATEGY_BUILDER_OUT_DIR",
            "the strategy builder takes it on its command line: pass --out-dir <DIR>",
        ),
        (
            "VIKE_STRATEGY_BUILDER_RETAIN",
            "the strategy builder takes it on its command line: pass --retain <N>",
        ),
        (
            "VIKE_STRATEGY_BUILDER_WORKSPACE_ROOT",
            "the strategy builder takes it on its command line: pass --workspace-root <DIR>",
        ),
    ] {
        let err = refuse_removed_env(&env(&[(var, "1")])).unwrap_err();
        assert!(err.contains(says), "{var}: {err}");
        // The whole refusal: the argument that replaced it, and no row to write.
        assert_eq!(
            err,
            format!(
                "{var} is set, but {var} is NO LONGER READ — removed in decision 0111 (no setting \
                 lives in the environment), because {says}.\nthen unset {var}.\n"
            ),
            "{var} has no row to write"
        );
    }
}
