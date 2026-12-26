//! The unit tests of `backtest_cli`: the router's own step before the log subscriber here, one file
//! per other surface under `backtest_cli/tests/`.
use super::*;

#[cfg(test)]
mod history_route;

#[cfg(test)]
mod persist;

#[cfg(test)]
mod picked_conversion;

/// The PURE half of the search-flag gate. `crates/vike-backtesthub/tests/engine_cli/optimizer_cli.rs` is the
/// shipped-binary half and is where the four defects are proven as an operator experiences them;
/// these are the table-driven pins a spawned-binary test cannot buy — a forgotten
/// [`METHOD_KNOBS`] row or a flag the struct lacks reddens HERE, by name, rather than turning into
/// a silently accepted knob or a flag value read as a profile path.
#[cfg(test)]
mod search_flags;

#[cfg(test)]
mod args;

#[cfg(test)]
mod trials_command;

/// A BLANK `--addr` is not a daemon with an odd address: it never reaches the boot, because
/// `Program` refuses a blank value at the parse.
#[test]
fn a_blank_address_is_refused_at_the_parse() {
    for words in [&["--addr="][..], &["--addr", ""]] {
        let line = words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
        let text = search_flags::parsed(&line).expect_err("a blank --addr is refused");
        assert!(text.contains("--addr") && text.contains("non-empty"), "{words:?}: {text}");
    }
}

/// `--addr` is `num_args(0..=1)`: a bare one is the configured address, the next token is its
/// value only when it is not a flag, and the inline form carries one — the three spellings the
/// deployed unit and an operator use, held at the parse.
#[test]
fn the_address_flag_reads_its_optional_value() {
    use crate::backtest_cli::args::AddressFlag;
    let flag = |words: &[&str]| {
        let line = words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
        search_flags::run_of(&line).unwrap_or_else(|e| panic!("{words:?}: {e}")).address_flag()
    };
    assert_eq!(flag(&[]), AddressFlag::Absent);
    assert_eq!(flag(&["--addr"]), AddressFlag::Configured, "the deployed unit: nothing after it");
    assert_eq!(flag(&["--addr", "--json"]), AddressFlag::Configured);
    assert_eq!(flag(&["--addr", "0.0.0.0:9"]), AddressFlag::Explicit("0.0.0.0:9".to_string()));
    assert_eq!(flag(&["--addr=0.0.0.0:9"]), AddressFlag::Explicit("0.0.0.0:9".to_string()));
    assert_eq!(
        flag(&["--json", "--addr", "0.0.0.0:9"]),
        AddressFlag::Explicit("0.0.0.0:9".to_string())
    );
    assert!(flag(&["--json", "--addr"]) == AddressFlag::Configured);
}

/// **The FILE level is the `preferences.log_file_level` row when one was read; with none, vike-log's
/// compiled default.** The boot reads it for every arm; this is the one place it becomes the
/// `LogConfig`.
#[test]
fn the_file_level_is_the_row_and_without_one_the_compiled_default() {
    let read = log_config(Some("warn".to_string()), None);
    assert_eq!(read.file_level, "warn", "the row reaches the file layer");
    assert_eq!(read.file_prefix, "backtest");

    let none = log_config(None, Some(PathBuf::from("logs")));
    assert_eq!(none.file_level, vike_log::LogConfig::default().file_level);
    assert_eq!(none.file_prefix, "backtest", "one prefix for every arm");
    assert_eq!(none.project_dir, Some(PathBuf::from("logs")));
}

/// **Every arm boots, and the boot is the one answer**: a `$VIKE_SETTINGS_DIR` naming a project
/// with the `preferences.log_file_level` row hands that row to the log file, the directory to the
/// strategy and run paths and `<dir>/state/logs` as the log home. The test harness's `Scratch`
/// relies on exactly this to keep a spawned engine's file log quiet. An EMPTY directory boots on
/// the compiled defaults; a retired variable refuses.
#[test]
fn the_boot_reads_the_row_of_the_named_project() {
    let dir = tempfile::tempdir().expect("a settings directory");
    vike_secrets::plant_settings_rows(
        dir.path(),
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "preferences".to_string(),
                key: "log_file_level".to_string(),
                value: "\"off\"".to_string(),
            }],
            ..Default::default()
        },
    )
    .expect("plant the row");
    let vars = std::collections::HashMap::from([(
        "VIKE_SETTINGS_DIR".to_string(),
        dir.path().display().to_string(),
    )]);
    let booted = serve::boot_root(&vars, None, vike_boot::Fence::None("a unit test"))
        .expect("a planted project boots");
    assert_eq!(booted.settings.preferences.log_file_level, "off");
    assert_eq!(booted.settings_dir.as_deref(), Some(dir.path()));
    assert_eq!(
        booted.log_home,
        Some(
            dir.path()
                .join(vike_paths::state_path::STATE_SUBDIR)
                .join(vike_paths::state_path::LOGS_SUBDIR)
        )
    );

    let empty = tempfile::tempdir().expect("an empty settings directory");
    let vars = std::collections::HashMap::from([(
        "VIKE_SETTINGS_DIR".to_string(),
        empty.path().display().to_string(),
    )]);
    let booted = serve::boot_root(&vars, None, vike_boot::Fence::None("a unit test"))
        .expect("an empty settings directory boots");
    assert_eq!(
        booted.settings.preferences.log_file_level,
        vike_config::preferences::DEFAULT_LOG_FILE_LEVEL,
        "no row, so the compiled default"
    );

    let mut retired = vars.clone();
    retired.insert("VIKE_STRATEGY_BUILDER_PORT".to_string(), "1".to_string());
    assert!(
        serve::boot_root(&retired, None, vike_boot::Fence::None("a unit test")).is_err(),
        "a retired variable refuses the boot"
    );
}
