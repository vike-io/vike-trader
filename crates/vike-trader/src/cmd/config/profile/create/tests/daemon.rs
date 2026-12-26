use super::*;

fn parse(args: &[&str]) -> Result<BootstrapArgs, args::Stop> {
    parse_bootstrap_daemon(args.iter().map(|s| (*s).to_string()))
}

#[test]
fn the_minimal_shape_is_a_name_a_venue_an_asset_class_a_symbol_and_a_strategy_file() {
    let a = parse(&[
        "boot",
        "--venue",
        "bybit",
        "--asset-class",
        "CryptoPerp",
        "--symbol",
        "BTCUSDT",
        "--strategy",
        "trend/momentum.rs",
    ])
    .unwrap();
    assert_eq!(a.name, "boot");
    assert_eq!(a.venue, "bybit");
    assert_eq!(a.asset_class, "CryptoPerp");
    assert_eq!(a.symbol.as_deref(), Some("BTCUSDT"));
    assert_eq!(a.token_id, None);
    assert_eq!(a.strategy_file, "trend/momentum.rs");
    assert!(!a.dry_run);
    assert!(!a.data_only);
}

/// **No default strategy exists, so a profile without its file is refused at the write**, naming the
/// flag, rather than stored for the daemon to refuse at its start.
#[test]
fn a_mount_without_a_strategy_file_is_refused_naming_the_flag() {
    let e = parse(&["boot", "--venue", "bybit", "--asset-class", "CryptoPerp", "--symbol", "x"])
        .unwrap_err();
    assert!(e.contains("--strategy"), "{e}");
    assert!(e.contains("REQUIRED"), "{e}");
    assert!(e.contains("strategies/"), "names the folder: {e}");
}

/// **The file reaches the stored row and the rendered `[strategy] file`**, the form the daemon's own
/// loader parses; the maker knobs land in that file's `[strategy.params]`.
#[test]
fn the_strategy_file_lands_in_the_stored_row_and_its_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let db = vike_secrets::db_path_in(dir.path());
    vike_secrets::create_empty_store_for_test(&db).unwrap();
    let a = parse(&[
        "boot",
        "--venue",
        "bybit",
        "--asset-class",
        "CryptoPerp",
        "--symbol",
        "BTCUSDT",
        "--strategy",
        "market_making/spread_maker.rs",
        "--qty",
        "0.001",
    ])
    .unwrap();
    bootstrap(&a, Some(dir.path()), 1).unwrap();
    let profiles = read_profiles(&db).unwrap();
    let stored = profiles.active(ProfileKind::Daemon).unwrap();
    assert_eq!(stored.mounts[0].strategy_file.as_deref(), Some("market_making/spread_maker.rs"));
    let toml = vike_secrets::profile_store::render_daemon_toml(stored).unwrap();
    assert!(toml.contains("file = \"market_making/spread_maker.rs\""), "{toml}");
    assert!(toml.contains("qty = 0.001"), "{toml}");
    assert!(!toml.contains("name = "), "no strategy is named: {toml}");
}

/// A project (`<project>/settings` with an empty store) whose strategy library holds `trend/x.rs`.
fn project_with_library() -> (tempfile::TempDir, std::path::PathBuf) {
    let project = tempfile::tempdir().unwrap();
    let settings = project.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    vike_secrets::create_empty_store_for_test(&vike_secrets::db_path_in(&settings)).unwrap();
    let library = project.path().join("vendor/vike-strategies/trend");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::write(library.join("x.rs"), "// library\n").unwrap();
    (project, settings)
}

/// **A mount trades only the user's own copy** (the owner's ruling of 2026-12-10): a library file named by its
/// library spelling is copied into the user's strategies folder (`users/local/strategies`) and the mount stores the copy's name; a file the user's folder lacks
/// and the library holds is copied too; a DIFFERENT file already in the user's folder is refused, never overwritten.
#[test]
fn arming_a_library_file_copies_it_in_and_never_over_a_different_one() {
    let (project, settings) = project_with_library();
    let mine = project.path().join("users/local/strategies/trend/x.rs");

    let (stored, said) = own_copy(&settings, "vendor/vike-strategies/trend/x.rs", true).unwrap();
    assert_eq!(stored, "trend/x.rs");
    assert!(said.contains("Would copy") && !mine.exists(), "a dry run copies nothing: {said}");
    let (stored, said) = own_copy(&settings, "vendor/vike-strategies/trend/x.rs", false).unwrap();
    assert_eq!(stored, "trend/x.rs");
    assert!(said.contains("Copied"), "{said}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "// library\n");
    let (_, said) = own_copy(&settings, "vendor/vike-strategies/trend/x.rs", false).unwrap();
    assert!(said.contains("already holds"), "{said}");

    std::fs::write(&mine, "// mine\n").unwrap();
    let refused = own_copy(&settings, "vendor/vike-strategies/trend/x.rs", false).unwrap_err();
    assert!(refused.contains("never overwritten"), "{refused}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "// mine\n");
    assert_eq!(
        own_copy(&settings, "trend/x.rs", false).unwrap(),
        ("trend/x.rs".into(), String::new())
    );

    std::fs::remove_file(&mine).unwrap();
    let (stored, said) = own_copy(&settings, "trend/x.rs", false).unwrap();
    assert_eq!(stored, "trend/x.rs");
    assert!(said.contains("Copied") && mine.exists(), "an absent own copy is made: {said}");
    assert_eq!(
        own_copy(&settings, "trend/y.rs", false).unwrap(),
        ("trend/y.rs".into(), String::new())
    );
}

/// The profile verb stores the copy's name, never the library's.
#[test]
fn the_profile_stores_the_users_copy_of_a_library_file() {
    let (project, settings) = project_with_library();
    let a = parse(&[
        "boot",
        "--venue",
        "bybit",
        "--asset-class",
        "CryptoPerp",
        "--symbol",
        "BTCUSDT",
        "--strategy",
        "vendor/vike-strategies/trend/x.rs",
    ])
    .unwrap();
    let report = bootstrap(&a, Some(&settings), 1).unwrap();
    assert!(report.contains("Copied the library's trend/x.rs"), "{report}");
    let profiles = read_profiles(&vike_secrets::db_path_in(&settings)).unwrap();
    let stored = profiles.active(ProfileKind::Daemon).unwrap();
    assert_eq!(stored.mounts[0].strategy_file.as_deref(), Some("trend/x.rs"));
    assert!(
        project.path().join("users/local/strategies/trend/x.rs").is_file(),
        "the user's copy, in their home"
    );
}

/// **PM-3**: a mount has ONE name column. `--token-id` is stored there as typed, and the rendered profile says
/// `symbol`, the one key the daemon's loader reads.
#[test]
fn a_token_id_is_stored_in_the_one_symbol_column() {
    let dir = tempfile::tempdir().unwrap();
    let db = vike_secrets::db_path_in(dir.path());
    vike_secrets::create_empty_store_for_test(&db).unwrap();
    let a = parse(&[
        "boot",
        "--venue",
        "polymarket",
        "--asset-class",
        "PredictionMarket",
        "--token-id",
        "CLI_MCP_SMOKE_TOKEN",
        "--strategy",
        "nothing.rhai",
    ])
    .unwrap();
    bootstrap(&a, Some(dir.path()), 1).unwrap();
    let profiles = read_profiles(&db).unwrap();
    let stored = profiles.active(ProfileKind::Daemon).unwrap();
    assert_eq!(stored.mounts[0].symbol.as_deref(), Some("CLI_MCP_SMOKE_TOKEN"));
    let toml = vike_secrets::profile_store::render_daemon_toml(stored).unwrap();
    assert!(
        toml.contains("symbol = \"CLI_MCP_SMOKE_TOKEN\"") && !toml.contains("token_id"),
        "{toml}"
    );
}

#[test]
fn token_id_is_the_polymarket_spelling_and_is_mutually_exclusive_with_symbol() {
    let a = parse(&[
        "boot",
        "--venue",
        "polymarket",
        "--asset-class",
        "PredictionMarket",
        "--token-id",
        "12345",
        "--strategy",
        "nothing.rhai",
    ])
    .unwrap();
    assert_eq!(a.token_id.as_deref(), Some("12345"));
    assert_eq!(a.symbol, None);

    let e = parse(&[
        "boot",
        "--venue",
        "polymarket",
        "--asset-class",
        "PredictionMarket",
        "--symbol",
        "x",
        "--token-id",
        "12345",
    ])
    .unwrap_err();
    assert!(e.contains("not both"), "{e}");

    let e = parse(&["boot", "--venue", "bybit", "--asset-class", "CryptoPerp"]).unwrap_err();
    assert!(e.contains("mount symbol is required"), "{e}");
}

#[test]
fn venue_and_asset_class_are_required_by_name() {
    let e = parse(&["boot", "--asset-class", "CryptoPerp", "--symbol", "x"]).unwrap_err();
    assert!(e.contains("--venue"), "{e}");
    let e = parse(&["boot", "--venue", "bybit", "--symbol", "x"]).unwrap_err();
    assert!(e.contains("--asset-class"), "{e}");
}

#[test]
fn the_optional_mount_knobs_all_parse() {
    let a = parse(&[
        "boot",
        "--venue",
        "bybit",
        "--asset-class",
        "CryptoPerp",
        "--symbol",
        "BTCUSDT",
        "--strategy",
        "market_making/spread_maker.rs",
        "--interval",
        "1m",
        "--qty",
        "0.001",
        "--half-spread",
        "0.0005",
        "--tick-size",
        "0.1",
        "--seed-cash",
        "1000",
        "--account",
        "sub1",
        "--data-only",
    ])
    .unwrap();
    assert_eq!(a.interval.as_deref(), Some("1m"));
    assert_eq!(a.qty, Some(0.001));
    assert_eq!(a.half_spread, Some(0.0005));
    assert_eq!(a.tick_size, Some(0.1));
    assert_eq!(a.seed_cash, Some(1000.0));
    assert_eq!(a.account.as_deref(), Some("sub1"));
    assert!(a.data_only);
}

#[test]
fn a_bad_number_is_a_named_refusal() {
    let e = parse(&[
        "boot",
        "--venue",
        "bybit",
        "--asset-class",
        "CryptoPerp",
        "--symbol",
        "x",
        "--qty",
        "not-a-number",
    ])
    .unwrap_err();
    assert!(e.contains("--qty"), "{e}");
    assert!(e.contains("not-a-number"), "{e}");
}

#[test]
fn help_travels_back_as_the_shared_sentinel() {
    assert!(parse(&["--help"]).is_err());
}

#[test]
fn a_run_with_no_settings_directory_refuses_rather_than_guessing_one() {
    let a = BootstrapArgs {
        name: "x".into(),
        venue: "bybit".into(),
        asset_class: "CryptoPerp".into(),
        symbol: Some("BTCUSDT".into()),
        token_id: None,
        interval: None,
        summary_ms: None,
        shutdown_deadline_ms: None,
        strategy_file: "nothing.rhai".into(),
        qty: None,
        half_spread: None,
        tick_size: None,
        seed_cash: None,
        account: None,
        data_only: false,
        dry_run: true,
    };
    let e = bootstrap(&a, None, 0).unwrap_err();
    assert!(e.contains("VIKE_SETTINGS_DIR"), "{e}");
}

#[test]
fn an_unknown_asset_class_is_refused_by_name() {
    // A self-deleting handle for the WHOLE scope (`crates/vike-ops/tests/hygiene/journal_scratch_gate/tree_rule.rs`'s
    // `no_new_unguarded_temp_paths_outside_vike_core`): a bare `remove_dir_all` at the tail does
    // not run when an assertion above it panics, so the directory this test creates must be owned
    // by a `Drop` impl instead — `tempfile::TempDir` is exactly that.
    let dir = tempfile::tempdir().unwrap();
    let a = BootstrapArgs {
        name: "x".into(),
        venue: "bybit".into(),
        asset_class: "NotAWord".into(),
        symbol: Some("BTCUSDT".into()),
        token_id: None,
        interval: None,
        summary_ms: None,
        shutdown_deadline_ms: None,
        strategy_file: "nothing.rhai".into(),
        qty: None,
        half_spread: None,
        tick_size: None,
        seed_cash: None,
        account: None,
        data_only: false,
        dry_run: true,
    };
    let e = bootstrap(&a, Some(dir.path()), 0).unwrap_err();
    assert!(e.contains("NotAWord"), "{e}");
    assert!(e.contains("CryptoPerp"), "{e}");
}

/// The arguments every daemon-knob test below starts from: the OANDA recipe's mount, whose
/// `[daemon]` table is the reason these flags exist.
const OANDA_BASE: [&str; 11] = [
    "oanda-live",
    "--strategy",
    "nothing.rhai",
    "--venue",
    "oanda",
    "--asset-class",
    "Fx",
    "--symbol",
    "EURUSD",
    "--interval",
    "1m",
];

fn oanda_with(extra: &[&str]) -> Result<BootstrapArgs, args::Stop> {
    let mut argv: Vec<&str> = OANDA_BASE.to_vec();
    argv.extend_from_slice(extra);
    parse(&argv)
}

/// **The recipe's `[daemon]` table and its interval reach the stored rows.** `docs/ops`'s OANDA
/// recipe needs `shutdown_deadline_ms = 10000` (the quote reader observes its stop flag only
/// between the venue's ~5 s heartbeats), and until these flags existed the verb could not carry it,
/// so a row built by the one-line command silently kept the 5000 ms default. The bar width is the
/// interval's own: the retired `interval_ms` column is never written. The assertions read the rows
/// back out of a real database and render them through the daemon-profile renderer, which is the
/// form the daemon's own loader parses.
#[test]
fn the_daemon_knobs_and_the_bar_width_land_in_the_stored_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = vike_secrets::db_path_in(dir.path());
    vike_secrets::create_empty_store_for_test(&db).unwrap();

    let a = oanda_with(&["--summary-ms", "5000", "--shutdown-deadline-ms", "10000"])
        .expect("the two knobs are accepted");
    bootstrap(&a, Some(dir.path()), 1).unwrap();

    let profiles = read_profiles(&db).unwrap();
    let stored = profiles.active(ProfileKind::Daemon).expect("the verb activates what it stores");
    assert_eq!(stored.mounts[0].interval.as_deref(), Some("1m"));
    assert_eq!(stored.mounts[0].interval_ms, None, "the retired column is never written");
    assert_eq!(stored.settings.get("daemon.summary_ms").map(String::as_str), Some("5000"));
    assert_eq!(
        stored.settings.get("daemon.shutdown_deadline_ms").map(String::as_str),
        Some("10000")
    );
    let toml = vike_secrets::profile_store::render_daemon_toml(stored).unwrap();
    assert!(toml.contains("interval = \"1m\""), "{toml}");
    assert!(!toml.contains("interval_ms"), "{toml}");
    assert!(toml.contains("shutdown_deadline_ms = 10000"), "{toml}");
}

/// **A knob left off stores nothing for it.** The daemon's own defaults (5000 ms each) must stay
/// the daemon's — a stored default would freeze today's number onto the row, the same hazard
/// `data_only` is written as `Some(true)` or absent to avoid.
#[test]
fn a_knob_left_off_stores_no_row_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = vike_secrets::db_path_in(dir.path());
    vike_secrets::create_empty_store_for_test(&db).unwrap();

    let a = oanda_with(&["--shutdown-deadline-ms", "10000"]).expect("one knob alone is accepted");
    bootstrap(&a, Some(dir.path()), 1).unwrap();

    let profiles = read_profiles(&db).unwrap();
    let stored = profiles.active(ProfileKind::Daemon).unwrap();
    assert_eq!(stored.mounts[0].interval_ms, None);
    assert_eq!(stored.settings.get("daemon.summary_ms"), None);
    assert_eq!(stored.settings.len(), 1, "{:?}", stored.settings);
}

/// **A bad number is a named refusal, and nothing is written.** The daemon's loader takes any
/// `u64`, so these are the verb's own sanity checks: a zero deadline would time out a teardown that
/// never got to run, and a zero cadence is not a cadence.
#[test]
fn a_zero_negative_fractional_or_non_numeric_knob_is_refused_by_name() {
    for flag in ["--summary-ms", "--shutdown-deadline-ms"] {
        for bad in ["0", "-5", "1.5", "soon"] {
            let e = oanda_with(&[flag, bad]).unwrap_err();
            assert!(e.contains(flag), "{flag} {bad}: {e}");
            assert!(e.contains(&format!("'{bad}'")), "{flag} {bad}: {e}");
            assert!(e.contains("whole number of milliseconds"), "{flag} {bad}: {e}");
        }
    }
}

/// **`--symbol` is stored as its user name, or refused in the door's words** (the C-D4 follow-up and decision 0290, as
/// `account set-symbol` stores an account's): with bybit's kept list in the project, `btcusdt.p` is stored
/// `BTCUSDT.P` (the perpetual); an old exec-plane `ethusdt.s` names no row and an option is refused by its shape,
/// each writing nothing. With no list of the venue on the box (a fresh project), the name's shape is stored.
#[test]
fn the_symbol_is_stored_in_the_doors_spelling_or_refused() {
    let project = tempfile::tempdir().unwrap();
    let settings = project.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    let db = vike_secrets::db_path_in(&settings);
    vike_secrets::create_empty_store_for_test(&db).unwrap();
    let typed = |symbol: &str| {
        parse(&[
            "boot",
            "--venue",
            "bybit",
            "--asset-class",
            "CryptoSpot",
            "--symbol",
            symbol,
            "--strategy",
            "nothing.rhai",
        ])
        .unwrap()
    };
    // No bybit list yet: the shape is stored.
    bootstrap(&typed("btcusdt.p"), Some(&settings), 1).unwrap();
    let stored = |db: &std::path::Path| {
        let profiles = read_profiles(db).unwrap();
        profiles.active(ProfileKind::Daemon).unwrap().mounts[0].symbol.clone()
    };
    assert_eq!(stored(&db).as_deref(), Some("BTCUSDT.P"));
    let perpetual = vike_model::Contract::Perp(vike_model::ContractPerp {
        margining: vike_model::Margining::Linear,
        settle: vike_model::Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    let list = vike_catalog::VenueInstrumentList {
        venue: "bybit".into(),
        refreshed_ms: Some(1),
        truncated: false,
        last_error: None,
        last_try_ms: Some(1),
        // named as the datahub's write stores them
        instruments: vike_catalog::spelled(vec![vike_model::Instrument::new(
            vike_model::Venue::Bybit,
            "BTCUSDT.P",
            "BTC",
            "USDT",
            perpetual,
        )]),
        added_by_operator: Vec::new(),
    };
    let instruments = project.path().join("instruments");
    std::fs::create_dir_all(&instruments).unwrap();
    std::fs::write(
        vike_catalog::kept_file(&instruments, "bybit"),
        serde_json::to_vec(&list).unwrap(),
    )
    .unwrap();
    bootstrap(&typed(" btcusdt.p "), Some(&settings), 2).unwrap();
    assert_eq!(stored(&db).as_deref(), Some("BTCUSDT.P"));
    let why = bootstrap(&typed("ethusdt.s"), Some(&settings), 3).unwrap_err();
    assert!(why.contains("carries no row"), "{why}");
    let why = bootstrap(&typed("BTC-31OCT26-75500-C-USDT"), Some(&settings), 4).unwrap_err();
    assert!(why.contains("is an option"), "{why}");
}
