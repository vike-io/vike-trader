use super::*;

// -- the ONE store the merge created --------------------------------------------------------

/// The agreeing case, including the shape an operator's existing profile actually has: a
/// RELATIVE `store` beside an absolute server root. Before the merge these were two processes
/// and this comparison did not exist; the relative form is what
/// `crates/vike-recorder/recorder.example.toml` ships, so it is the form that must pass.
#[test]
fn a_profile_naming_the_servers_own_root_is_accepted() {
    let cwd = Path::new("/srv/vike-<unit>");
    one_store_root(
        Path::new("/srv/vike-<unit>/data/hist"),
        Path::new("/srv/vike-<unit>/data/hist"),
        Some(cwd),
    )
    .expect("two absolute spellings of one directory agree");
    one_store_root(Path::new("data/hist"), Path::new("/srv/vike-<unit>/data/hist"), Some(cwd))
        .expect("a relative profile path resolves against the daemon's own working directory");
}

/// ⚠ The failure the merge introduces and this refusal exists for: a recording landing in one
/// store while every query is answered from another. Both silent answers produce a lie, so the
/// message must name BOTH paths and BOTH knobs — a refusal that says only "mismatch" leaves an
/// operator guessing which of two files to edit.
#[test]
fn a_disagreeing_profile_is_refused_and_the_message_names_both_sides() {
    let err = one_store_root(
        Path::new("/var/lib/vike/market_data/hist"),
        Path::new("/srv/vike-<unit>/data/hist"),
        Some(Path::new("/srv/vike-<unit>")),
    )
    .expect_err("two different roots in one process must be refused, not silently resolved");
    assert_eq!(err.id(), RefusalDatahubRecorderProfileId::StoreRootsDisagree, "{err}");
    let err = err.to_string();
    assert!(err.contains("/var/lib/vike/market_data/hist"), "{err}");
    assert!(err.contains("/srv/vike-<unit>/data/hist"), "{err}");
    assert!(err.contains("config.store_root"), "the message must name the server's knob: {err}");
    assert!(err.contains("`store`"), "…and the profile's: {err}");
}

/// No working directory (a process with no project above it) must not make two DIFFERENT
/// relative spellings look equal by dropping the base — the comparison degrades to the literals,
/// which still separates them.
#[test]
fn a_missing_working_directory_does_not_collapse_two_relative_roots() {
    assert!(one_store_root(Path::new("data/hist"), Path::new("market_data/hist"), None).is_err());
    one_store_root(Path::new("data/hist"), Path::new("data/hist"), None)
        .expect("the same relative spelling is the same store either way");
}

// -- the PRE-BIND refusals -------------------------------------------------------------------
//
// ⚠ These test `load_and_check_profile` rather than the pieces, because the property under test
// is WHERE the refusal happens. `one_store_root` above was already correct and already tested;
// what was wrong is that `datahub_cli` reached it only after the listener was bound, so the
// whole daemon crash-looped instead of refusing to start. A test of the pure comparison cannot
// see that, and could not have caught it.

/// Write a profile into a temp dir and return `(dir, path)` — the dir must outlive the path.
fn profile_file(body: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("recorder.toml");
    std::fs::write(&path, body).expect("write profile");
    (dir, path)
}

/// The happy path, so every refusal below is a refusal of something specific rather than of
/// everything.
#[test]
fn a_profile_that_agrees_with_the_server_is_accepted_before_anything_binds() {
    let (dir, path) = profile_file(
        "store = \"tape/hist\"\n\
             [[subscribe]]\nvenue = \"polymarket\"\nfamily = \"btc-updown-5m\"\n",
    );
    let root = dir.path().join("tape").join("hist");
    let profile = load_and_check_profile(&path, &root, Some(dir.path()))
        .expect("an agreeing profile naming a supported venue is accepted");
    assert_eq!(profile.subscribe.len(), 1);
}

/// ⚠ THE BLOCKER: this refusal used to fire from inside `record`, i.e. after `TcpListener::bind`
/// and after the serve thread was spawned. The daemon therefore took the data wire UP, refused,
/// exited non-zero, and `Restart=on-failure` did it again every five seconds — a crash-loop
/// wearing a configuration error's message.
#[test]
fn a_store_root_disagreement_is_refused_by_the_pre_bind_check() {
    let (dir, path) = profile_file(
        "store = \"tape/hist\"\n[[subscribe]]\nvenue = \"polymarket\"\nfamily = \"btc-updown-5m\"\n",
    );
    let err = load_and_check_profile(&path, Path::new("/somewhere/else/hist"), Some(dir.path()))
        .expect_err("two roots in one process must be refused before the port is bound");
    assert!(err.contains("config.store_root"), "{err}");
}

/// A profile that names nothing to record would bind a port, serve every query and accumulate
/// nothing — the silent no-op class this whole daemon's design objects to. It was a startup
/// error already (`rt.feed_count() == 0`); what moved is that it is answered before the bind.
#[test]
fn a_profile_with_no_subscriptions_is_refused_before_anything_binds() {
    let (dir, path) = profile_file("store = \"tape/hist\"\n");
    let root = dir.path().join("tape").join("hist");
    let err = load_and_check_profile(&path, &root, Some(dir.path()))
        .expect_err("nothing to record must not start a daemon that looks healthy");
    assert!(err.contains("[[subscribe]]"), "the message names the missing table: {err}");
}

/// A venue with no feed in THIS build is the same refusal `crate::recording::build_recording_feed`
/// gives, asked earlier.
/// `kalshi` is unsupported in every build, so this test says the same thing under every feature
/// combination rather than only under one.
#[test]
fn a_venue_this_build_cannot_record_is_refused_before_anything_binds() {
    let (dir, path) = profile_file(
        "store = \"tape/hist\"\n[[subscribe]]\nvenue = \"kalshi\"\nsymbols = [\"X\"]\n",
    );
    let root = dir.path().join("tape").join("hist");
    let err = load_and_check_profile(&path, &root, Some(dir.path()))
        .expect_err("a venue with no feed compiled in must refuse, never record nothing");
    assert!(err.contains("kalshi"), "{err}");
    assert!(err.contains("Supported here"), "…and say what this build CAN record: {err}");
}

/// The one-subscription profile `body` names, checked against a server whose root agrees.
fn checked(subscription: &str) -> Result<RecorderProfile, String> {
    let (dir, path) = profile_file(&format!("store = \"tape/hist\"\n{subscription}"));
    let root = dir.path().join("tape").join("hist");
    load_and_check_profile(&path, &root, Some(dir.path()))
}

/// **A chosen stream the venue does not serve is refused BY NAME before anything binds** (decision 0334), from the
/// table the CLI asks (`vike_venues::venue_caps`): binance has no lossless book; the streams it serves pass. An empty
/// or repeated list is refused too.
#[test]
fn a_chosen_stream_the_venue_does_not_serve_is_refused_by_name() {
    let err = checked(
        "[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\nstreams = [\"book\"]\n",
    )
    .expect_err("binance serves no book");
    assert!(err.contains("datahub.recorder.stream_not_served"), "{err}");
    assert!(err.contains("serves no `book` stream"), "{err}");
    assert!(err.contains("depth"), "…and names what it does serve: {err}");
    checked("[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\nstreams = [\"trades\", \"depth\"]\n")
        .expect("streams binance serves pass");
    let empty =
        checked("[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\nstreams = []\n")
            .expect_err("an empty list records nothing");
    assert!(empty.contains("datahub.recorder.streams.empty"), "{empty}");
    let twice = checked(
        "[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"X\"]\nstreams = [\"depth\", \"depth\"]\n",
    )
    .expect_err("a stream named twice");
    assert!(twice.contains("datahub.recorder.streams.duplicate"), "{twice}");
}

/// **One symbol is ONE subscription** (decision 0334): the same symbol on two rows of a venue is refused, and the
/// same symbol on two venues is not.
#[test]
fn a_symbol_subscribed_twice_on_one_venue_is_refused() {
    let err = checked(
        "[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\n\n\
         [[subscribe]]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT.P\", \"ETHUSDT.P\"]\n",
    )
    .expect_err("two subscriptions of one symbol");
    assert!(err.contains("datahub.recorder.symbol.duplicate"), "{err}");
    assert!(err.contains("binance:ETHUSDT.P"), "{err}");
    checked(
        "[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\n\n\
         [[subscribe]]\nvenue = \"okx\"\nsymbols = [\"ETHUSDT.P\"]\n",
    )
    .expect("one symbol on two venues is two subscriptions");
}

/// **hyperliquid records ETHUSDC.P alone** (`vike_datahub_client::recording::RECORDING_SYMBOLS_ONLY`): another symbol
/// and any group are refused before anything binds; ETHUSDC.P passes, its `bbo` quotes included (the engine's top of
/// book), and its lossless book is refused.
#[test]
fn hyperliquid_records_only_its_bounded_symbols() {
    checked("[[subscribe]]\nvenue = \"hyperliquid\"\nsymbols = [\"ETHUSDC.P\"]\n")
        .expect("ETHUSDC.P is recordable");
    checked("[[subscribe]]\nvenue = \"hyperliquid\"\nsymbols = [\"ETHUSDC.P\"]\nstreams = [\"quotes\"]\n")
        .expect("hyperliquid serves quotes");
    let book = checked(
        "[[subscribe]]\nvenue = \"hyperliquid\"\nsymbols = [\"ETHUSDC.P\"]\nstreams = [\"book\"]\n",
    )
    .expect_err("an l2Book snapshot is no lossless book");
    assert!(book.contains("datahub.recorder.stream_not_served"), "{book}");
    let other = checked("[[subscribe]]\nvenue = \"hyperliquid\"\nsymbols = [\"BTCUSDC.P\"]\n")
        .expect_err("only ETH for now");
    assert!(other.contains("datahub.recorder.symbol.not_recordable"), "{other}");
    assert!(other.contains("ETHUSDC.P") && other.contains("BTCUSDC.P"), "{other}");
    let group = checked("[[subscribe]]\nvenue = \"hyperliquid\"\nfamily = \"*USDC.P\"\n")
        .expect_err("a glob could match any symbol");
    assert!(group.contains("datahub.recorder.group.on_bounded_venue"), "{group}");
}

/// A `--record` typo names a file that is not there, and the message must name the path: this
/// error is usually read seconds after typing it.
#[test]
fn an_unreadable_profile_names_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("nope.toml");
    let err = load_and_check_profile(&missing, dir.path(), Some(dir.path()))
        .expect_err("a profile that is not there must be refused");
    assert!(err.contains("nope.toml"), "{err}");
}

// -- the ROW half of the same four questions -------------------------------------------------

/// **A `--recorder-profile NAME` naming a profile the store does not hold is a REFUSAL, and the
/// message names the STORE.**
///
/// ⚠ This is the one question that differs between the two loaders, and it is a deliberate
/// NARROWING of what the store layer answers. `vike_secrets::profile_store::read_profiles`
/// collapses *no database*, *no profile tables* and *no rows* to `Profiles::none()`, which is
/// right for a SELECTION — every box that has not migrated must behave as it did — and wrong
/// here, because `--recorder-profile NAME` names one OUTRIGHT. A daemon that treated the empty
/// answer as "record nothing" would bind its port, serve every query and accumulate nothing:
/// the silent no-op this whole file exists to refuse, arriving through the store instead of
/// through a file.
#[test]
fn a_profile_name_the_store_does_not_hold_is_refused_before_anything_binds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&settings).expect("settings dir");
    let err = load_and_check_profile_row(
        "default",
        settings.to_str(),
        &dir.path().join("tape").join("hist"),
        Some(dir.path()),
    )
    .expect_err("a named profile that is not in the store must refuse, never record nothing");
    // The variant is what picks the setup command `load_recording_profile` logs, never the words.
    assert!(matches!(err, RefusalDatahubRecorderProfile::NotStored { .. }), "{err}");
    let err = err.to_string();
    assert!(err.contains("default"), "the message names the profile: {err}");
    assert!(
        err.contains("vike.db"),
        "…and the STORE that answered, which is the half a journal reader cannot \
             reconstruct: {err}"
    );
    assert!(
        err.contains("vike-trader"),
        "…and what to run about it, because `--recorder-profile` has no file to go and look \
             at: {err}"
    );
}

/// An ABSENT settings directory is the same refusal, not a different one — a box with no
/// project resolved still named a profile explicitly, so "nothing selected it" is not an
/// available answer here either.
#[test]
fn a_missing_store_is_the_same_refusal_rather_than_an_empty_recording() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = load_and_check_profile_row(
        "default",
        dir.path().join("no-such-settings").to_str(),
        dir.path(),
        Some(dir.path()),
    )
    .expect_err("an absent store must refuse a NAMED profile");
    assert!(
        matches!(err, RefusalDatahubRecorderProfile::NotStored { .. }),
        "the same refusal: {err}"
    );
    assert!(err.to_string().contains("default"), "{err}");
}

/// **Nothing to record yet is a store that EXISTS and holds no recorder profile** (a fresh server, the owner's ruling
/// of 2026-11-16): the datahub then serves instead of refusing. No database at all is not that state: it keeps the
/// refusal that names `secrets init`.
#[test]
fn nothing_to_record_yet_is_an_existing_store_without_a_recorder_profile() {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = dir.path().join("settings");
    assert!(!nothing_to_record_yet(settings.to_str(), Some(dir.path())), "no database: refused");
    vike_secrets::create_empty_store_for_test(&vike_secrets::db_path_in(&settings))
        .expect("an empty settings store");
    assert!(nothing_to_record_yet(settings.to_str(), Some(dir.path())), "a fresh store: serve");
}

// -- the ACTIVE row, which `--recorder-profile` with no value resolves to --------------------

/// **A box with no settings database refuses the VALUELESS flag, and the message is the one
/// that names `secrets init`** — not the same string the other two noes get.
///
/// This is the only one of the three reachable from here without a writer: `read_profiles` on a
/// store with no profile tables answers `Profiles::none()`, i.e. `NoProfileStore`. The other two
/// messages are asserted directly below, through the named functions that produce them, because
/// building their store state would need `store_profile` and this crate is not one of
/// `crates/vike-ops/tests/settings_secrets/profile_writer_gate.rs`'s declared writers.
#[test]
fn a_box_with_no_settings_database_refuses_the_valueless_flag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = load_and_check_active_profile_row(
        dir.path().join("no-such-settings").to_str(),
        &dir.path().join("tape").join("hist"),
        Some(dir.path()),
    )
    .expect_err("no database means no ACTIVE profile, which must refuse rather than record");
    assert!(
        matches!(err, RefusalDatahubRecorderProfile::NoSettingsDatabase { .. }),
        "not a setup-only refusal: {err}"
    );
    let err = err.to_string();
    assert!(
        err.contains("vike.db"),
        "the STORE that answered leads, exactly as the NAMED half's refusal does: {err}"
    );
    assert!(
        err.contains("secrets init"),
        "…and the command that CREATES the database, which is the one thing that separates \
             this no from the other two: {err}"
    );
}

/// **The three noes are three DIFFERENT refusals** — the property `ProfileActive`'s own doc
/// claims and the reason this file matches on it rather than on an `Option`. A single "no
/// active recorder profile" would send an operator to the wrong command in two of three cases.
///
/// Each message is also checked for the ONE token that makes it actionable, so a future edit
/// cannot converge them by dropping the part that differs.
#[test]
fn each_no_names_a_different_next_command() {
    let store = "/srv/vike-<unit>/settings/db/vike.db";
    let none_db =
        RefusalDatahubRecorderProfile::NoSettingsDatabase { store: store.into() }.to_string();
    let none_stored = RefusalDatahubRecorderProfile::NoneStored { store: store.into() }.to_string();
    let none_active =
        RefusalDatahubRecorderProfile::NoneActive { store: store.into(), stored: 3 }.to_string();

    assert_ne!(none_db, none_stored);
    assert_ne!(none_stored, none_active);
    assert_ne!(none_db, none_active);
    for m in [&none_db, &none_stored, &none_active] {
        assert!(m.starts_with(store), "every refusal leads with the store: {m}");
    }

    // No database -> the one command that may CREATE one.
    assert!(none_db.contains("secrets init"), "{none_db}");
    // Database, no recorder profile -> the command that WRITES a first body (0086: FROM
    // ARGUMENTS, never from a file).
    assert!(none_stored.contains("config profile create recorder"), "{none_stored}");
    assert!(
        !none_stored.contains("secrets init"),
        "a store that answered does not need migrating: {none_stored}"
    );
    // Profiles stored, none selected -> name one, or re-run the bootstrap verb to activate it.
    assert!(none_active.contains("3 recorder profile"), "the COUNT is named: {none_active}");
    assert!(none_active.contains("--recorder-profile <name>"), "{none_active}");
    assert!(
        none_active.contains("config profile create recorder"),
        "⚠ the operator must be sent to a verb that actually exists and actually activates a \
             row: {none_active}"
    );
}

// -- the stop path ---------------------------------------------------------------------------

/// ⚠ **The regression this daemon cannot afford.** Under systemd stdin is `/dev/null`, which
/// reads EOF the instant the daemon starts. If EOF meant "stop", the recorder would exit at
/// startup on every box, every start — so a non-tty EOF must leave the flag DOWN and the daemon
/// recording headless.
#[test]
fn a_non_tty_eof_does_not_stop_the_recorder() {
    let stop = AtomicBool::new(false);
    control_loop(std::io::Cursor::new(b"" as &[u8]), false, &stop);
    assert!(
        !stop.load(std::sync::atomic::Ordering::SeqCst),
        "a non-tty EOF must NOT stop the daemon — systemd wires stdin to /dev/null, so this \
             would exit at startup on every service box"
    );
}

/// …and the mirror image, so the rule above is not bought by ignoring EOF entirely: on a TTY,
/// Ctrl-D IS the operator saying stop.
#[test]
fn a_tty_eof_stops_the_recorder() {
    let stop = AtomicBool::new(false);
    control_loop(std::io::Cursor::new(b"" as &[u8]), true, &stop);
    assert!(stop.load(std::sync::atomic::Ordering::SeqCst), "Ctrl-D on a TTY is a stop");
}

/// Every stop word raises the flag, TTY or not — the word is explicit, so the channel's
/// tty-ness has nothing to add.
#[test]
fn every_control_word_stops_on_either_channel() {
    for word in ["quit", "shutdown", "stop", "exit"] {
        for is_tty in [true, false] {
            let stop = AtomicBool::new(false);
            let input = format!("{word}\n");
            control_loop(std::io::Cursor::new(input.as_bytes()), is_tty, &stop);
            assert!(
                stop.load(std::sync::atomic::Ordering::SeqCst),
                "`{word}` must stop the recorder (is_tty={is_tty})"
            );
        }
    }
}

/// A typo must not stop a daemon that is recording tape, and a blank line must not either.
#[test]
fn an_unknown_word_does_not_stop_the_recorder() {
    let stop = AtomicBool::new(false);
    control_loop(std::io::Cursor::new(b"\n  \nhalt\n" as &[u8]), false, &stop);
    assert!(
        !stop.load(std::sync::atomic::Ordering::SeqCst),
        "an unrecognised word is reported, never obeyed"
    );
}

/// The unit's declared stop timeout, read rather than restated so the two cannot drift.
///
/// ⚠ This read the separate `-record` template until the 2026-09-16 unit collapse folded the
/// recording shape into `deploy/vike-datahub.service` itself. The condition it depends on is
/// unchanged and is worth restating at the read: a serve-only EDIT of that file installs no
/// signal handler (`arm` is conditional on `--record`), so it has no teardown for this budget
/// to bound, and this number would then be sizing a flush against a unit that never flushes.
/// `crates/vike-ops/tests/container_deploy/deploy_layout_gate/store_roots.rs`'s
/// `a_units_store_grant_follows_its_recording_mode` is what refuses a half-made serve-only
/// edit; nothing refuses a complete one, which is why the unit's own stop block says at the
/// line that the number stops being derived when `--record` goes.
fn unit_stop_timeout_secs() -> u64 {
    let unit = include_str!("../../../deploy/vike-datahub.service");
    unit.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("TimeoutStopSec="))
        .expect("the shipped recording unit must set TimeoutStopSec= explicitly")
        .trim()
        .parse()
        .expect("TimeoutStopSec= is a plain number of seconds")
}

/// ⚠ **The WHOLE stop must fit inside the unit's `TimeoutStopSec=`** — every step SIGTERM starts,
/// not just the capped suffix.
///
/// This test replaces one that compared `SHUTDOWN_DEADLINE_SECS` alone against the unit and
/// whose failure message claimed that established "SIGKILL does not cut the final flush in
/// half". It did not: the feed unsubscribe runs FIRST and outside that cap, so the assertion
/// bounded a suffix while naming the total — the repo's single most-repeated defect shape, in
/// the gate written to prevent the consequence.
///
/// MUTATION PROOF: raise `FEED_STOP_BUDGET_SECS` past the unit's headroom (e.g. 12 → 25) and
/// this goes red; the deleted version stayed green through exactly that change, because the
/// number it read never moved.
#[test]
fn the_whole_stop_fits_inside_the_units_stop_timeout() {
    let timeout = unit_stop_timeout_secs();
    assert!(
        TOTAL_STOP_BUDGET_SECS < timeout,
        "the TOTAL stop budget ({TOTAL_STOP_BUDGET_SECS}s = {FEED_STOP_BUDGET_SECS}s \
             unsubscribing the feeds + {SHUTDOWN_DEADLINE_SECS}s flushing, stopping alert delivery \
             and joining compaction) \
             must be strictly under the unit's TimeoutStopSec={timeout}s. Only the second half is \
             hard-capped; the first is budgeted, measured and warned on (a non-Send VenueFeed cannot \
             move onto the orchestration thread), so the unit is what actually protects the flush \
             from SIGKILL."
    );
}

/// The arithmetic that makes the budgeted half count: what the feed stop actually took comes
/// OUT of the bounded half, so the total keeps aiming at the same number the unit was sized
/// against.
#[test]
fn the_feed_stop_overrun_is_taken_out_of_the_flush_budget() {
    let flush = Duration::from_secs(SHUTDOWN_DEADLINE_SECS);
    let total = Duration::from_secs(TOTAL_STOP_BUDGET_SECS);

    // Fast feeds: the flush keeps its whole cap (it is a CAP, not a target — the extra seconds
    // the feeds did not use are not handed to it).
    assert_eq!(remaining_teardown_budget(Duration::ZERO), flush);
    assert_eq!(remaining_teardown_budget(Duration::from_secs(FEED_STOP_BUDGET_SECS)), flush);

    // Over budget: the overrun is subtracted, so feed_stop + budget stays at the total.
    let over = Duration::from_secs(FEED_STOP_BUDGET_SECS + 5);
    assert_eq!(over + remaining_teardown_budget(over), total);

    // Far over: the floor wins, and the daemon has already warned that the total is blown.
    let way_over = Duration::from_secs(TOTAL_STOP_BUDGET_SECS + 60);
    assert_eq!(
        remaining_teardown_budget(way_over),
        Duration::from_secs(MIN_FLUSH_BUDGET_SECS),
        "a slow feed stop must never leave the flush with nothing — that is the loss the bound \
             exists to prevent"
    );
}

/// The status is a DISTINCT non-zero, not the generic failure: `1` already means "the profile
/// was bad" or "the store would not open", and a supervisor should be able to tell "the daemon
/// worked and the data did not" apart from those.
#[test]
fn the_silence_exit_status_is_distinct_from_a_generic_failure() {
    assert_eq!(EXIT_SILENT, 3);
    assert_ne!(EXIT_SILENT, 0, "it must be non-zero for Restart=on-failure to see it");
    assert_ne!(EXIT_SILENT, 1, "…and distinguishable from a startup failure");
    assert_ne!(EXIT_SILENT, 2, "…and from the usage error --help/argv parsing uses");
}

/// The same rule for the dry run, and the reason it needed its own status: a `--once` run that
/// resolved NOTHING used to exit **0**, so `--once && systemctl enable --now` green-lit a
/// daemon that would record nothing. Measured on the CI box against the shipped binary, with the two
/// halves of an A/B on one variable both exiting 0.
#[test]
fn the_dry_run_exit_status_is_distinct_from_every_other_status() {
    assert_eq!(EXIT_DRY_RUN, 4);
    assert_ne!(EXIT_DRY_RUN, 0, "a dry run that proved nothing must NOT look like success");
    assert_ne!(EXIT_DRY_RUN, 1, "…nor like a startup failure (bad profile, unopenable store)");
    assert_ne!(EXIT_DRY_RUN, 2, "…nor like a usage error");
    assert_ne!(EXIT_DRY_RUN, EXIT_SILENT, "…nor like --exit-on-silence");
}

// -- the flush rows -----------------------------------------------------------------------------

/// The arguments a recording gets before the flush rows are folded in.
fn args_with(flush_max_rows: Option<usize>, flush_max_age: Option<Duration>) -> RecorderArgs {
    RecorderArgs {
        profile: "profile row `test`".to_string(),
        tick: Duration::from_secs(DEFAULT_TICK_SECS),
        once: false,
        silent_secs: DEFAULT_SILENT_SECS,
        exit_on_silence: false,
        flush_max_rows,
        flush_max_age,
        bar_flush_max_age: None,
        strategy_quotes: true,
        market_rules: false,
    }
}

/// **The live-bar recorder flushes at its OWN age, an hour by default, so a 1m series batches about sixty
/// closes a flush; the tape's age is untouched by it, and a raised or lowered bar row is honoured.** The row
/// count, and so the day-change and shutdown flushes the writer shares, are the tape's.
#[test]
fn the_bar_recorder_flushes_at_its_own_age_and_the_tape_keeps_its_own() {
    let hour = Duration::from_secs(3_600);
    let tape = flush_policy(&args_with(Some(20_000), None));
    let bars = bar_flush_policy(&args_with(Some(20_000), None));
    assert_eq!(bars.max_age, hour, "unset: the default hour");
    assert_eq!(bars.max_age.as_secs() / 60, 60, "about sixty 1m closes a flush");
    assert!(bars.record_bars && !tape.record_bars, "only the bar recorder takes a close");
    assert_eq!(bars.max_rows, 20_000, "the row count is the tape's");
    assert_eq!(tape.max_age, RecorderConfig::default().max_age, "the tape keeps its 30 s");

    for secs in [5, 600, 86_400] {
        let mut args = args_with(None, Some(Duration::from_secs(45)));
        args.bar_flush_max_age = Some(Duration::from_secs(secs));
        assert_eq!(bar_flush_policy(&args).max_age, Duration::from_secs(secs), "{secs} s honoured");
        assert_eq!(flush_policy(&args).max_age, Duration::from_secs(45), "the tape's own row");
    }
}

/// **A box without the flush rows gets `RecorderConfig`'s own defaults, field for field** — the
/// writer it always had: 5,000 rows, 30 s, the 65,536-row channel and the 60 s drop report. The
/// numbers are read from `RecorderConfig::default()` rather than typed, so this holds when the
/// store crate moves a default, and `crates/vike-ops/tests/docs/docs_constants_gate.rs` is what
/// holds the operator page's copy of them.
#[test]
fn no_flush_rows_leave_the_writers_policy_exactly_as_the_store_crate_defaults_it() {
    let want = RecorderConfig::default();
    let got = flush_policy(&args_with(None, None));
    assert_eq!(got.max_rows, want.max_rows);
    assert_eq!(got.max_age, want.max_age);
    assert_eq!(got.channel_cap, want.channel_cap);
    assert_eq!(got.drop_report_every, want.drop_report_every);
    assert!(got.grouping.is_none(), "grouping is the caller's: the policy leaves it unset");
}

/// **The sink the recorder mounts sends dukascopy's tape to its lane.** Without this wiring the tape lands in
/// the archive's leaf, whatever `crate::recording::store_lane` says.
#[test]
fn the_recorders_sink_is_handed_the_store_lane_of_each_venue() {
    let source_of = flush_policy(&args_with(None, None)).source_of.expect("the recorder's lookup");
    assert_eq!(source_of("dukascopy"), Some("recorder"));
    assert_eq!(source_of("oanda"), None);
}

/// A flush row replaces exactly its own field, a missing one leaves the default, and neither row
/// reaches the two fields that are not rows (the channel bound and the drop-report cadence).
#[test]
fn each_flush_row_replaces_its_own_field_and_nothing_else() {
    let want = RecorderConfig::default();

    let rows_only = flush_policy(&args_with(Some(20_000), None));
    assert_eq!(rows_only.max_rows, 20_000);
    assert_eq!(rows_only.max_age, want.max_age, "the age row was not written");

    let age_only = flush_policy(&args_with(None, Some(Duration::from_secs(90))));
    assert_eq!(age_only.max_rows, want.max_rows, "the rows row was not written");
    assert_eq!(age_only.max_age, Duration::from_secs(90));

    let both = flush_policy(&args_with(Some(600), Some(Duration::from_secs(5))));
    assert_eq!((both.max_rows, both.max_age), (600, Duration::from_secs(5)));
    assert_eq!(both.channel_cap, want.channel_cap, "the channel bound is not a row");
    assert_eq!(both.drop_report_every, want.drop_report_every, "…nor is the drop-report cadence");
}

/// **`vike-config` restates the flush rows' ranges, and the silence ceiling it restates is the
/// rate judgement's window.** That crate is below this one and below `vike-recorder`, so those numbers
/// are typed there; this holds them to the constants they protect (the `MAX_NODE_ACK_WAIT_MS` shape),
/// and holds every shipped default inside its own row's range so writing the default back is legal.
#[test]
fn the_recorder_rows_ranges_restate_the_constants_they_protect_and_hold_the_defaults() {
    use vike_config::config::{
        RECORDER_FLUSH_MAX_AGE_SECS, RECORDER_FLUSH_MAX_ROWS, RECORDER_SILENT_SECS,
        RECORDER_TICK_SECS,
    };
    let secs = |d: u64| u32::try_from(d).expect("seconds fit a row");
    let defaults = RecorderConfig::default();

    // The ceiling of the silence threshold is the rate judgement's window, which is sized as three
    // times the default threshold so the recency watchdog catches what it catches first.
    assert_eq!(
        i64::from(*RECORDER_SILENT_SECS.end()) * 1_000,
        vike_recorder::liveness::slow::CADENCE_WINDOW_MS,
        "vike-config's silence ceiling is `CADENCE_WINDOW_MS`, in seconds"
    );
    assert_eq!(
        DEFAULT_SILENT_SECS * 3_000,
        vike_recorder::liveness::slow::CADENCE_WINDOW_MS as u64,
        "…which is three times the default threshold"
    );

    assert!(RECORDER_SILENT_SECS.contains(&secs(DEFAULT_SILENT_SECS)));
    assert!(RECORDER_TICK_SECS.contains(&secs(DEFAULT_TICK_SECS)));
    assert!(RECORDER_FLUSH_MAX_ROWS.contains(&u32::try_from(defaults.max_rows).unwrap()));
    assert!(RECORDER_FLUSH_MAX_AGE_SECS.contains(&secs(defaults.max_age.as_secs())));
}

// -- the strategy-following feeds (decision 0193) -----------------------------------------------

/// **A followed venue's feed is mounted the first time the strategy lane holds a quote key of it, and
/// once**: a feed answering an empty symbol set from startup is the "venue NEVER resolved a symbol" alert,
/// and an empty set is its ordinary state on a box whose strategies trade nothing there.
#[test]
fn a_followed_venue_is_due_only_once_the_strategy_lane_holds_a_key_of_it_and_only_once() {
    let held = std::cell::Cell::new(false);
    let mut pending = vec!["oanda"];
    assert!(due_followers(&mut pending, |_| held.get()).is_empty(), "nothing held, nothing due");
    assert_eq!(pending, ["oanda"], "and it stays pending");
    held.set(true);
    assert_eq!(due_followers(&mut pending, |_| held.get()), ["oanda"]);
    assert!(pending.is_empty(), "a mounted feed stays mounted: it is not pending again");
    assert!(due_followers(&mut pending, |_| held.get()).is_empty());
    // Per venue: one that holds nothing stays behind.
    let mut two = vec!["oanda", "ig"];
    assert_eq!(due_followers(&mut two, |venue| venue == "ig"), ["ig"]);
    assert_eq!(two, ["oanda"]);
}

/// **A series of a session-bounded venue is outside the silence watchdog's expected set**, found by the
/// venue segment of its key and by nothing else.
#[test]
fn a_series_key_is_matched_to_a_venue_by_its_venue_segment_alone() {
    let bounded = ["oanda"];
    assert!(of_a_venue_in("quote/oanda/EURUSD", &bounded));
    assert!(!of_a_venue_in("quote/binance/BTCUSDT", &bounded));
    assert!(
        !of_a_venue_in("quote/binance/oanda", &bounded),
        "a SYMBOL named like a venue is not it"
    );
    assert!(!of_a_venue_in("oanda", &bounded), "a key with no venue segment matches nothing");
    assert!(!of_a_venue_in("quote/oanda/EURUSD", &[]));
}

// -- the alert targets: the credential store alone ---------------------------------------------

/// The BODY of the pager test below, run only in a CHILD process that the parent gave the planted
/// environment (`#[ignore]`d so a plain run skips it; the workspace forbids `unsafe`, and an edition-2024
/// `set_var` is `unsafe`, so the environment can only be planted on a child).
///
/// The store holds the Telegram pair and no webhook URL; the child's PROCESS ENVIRONMENT carries a
/// different token and a webhook URL. The answer is the store's one `telegram` target with the store's
/// token. Before the owner's ruling of 2026-10-31 the environment was layered OVER the store, so it
/// won the token and added a `webhook` target.
#[test]
#[ignore = "run by the_alert_targets_come_from_the_store_and_never_the_environment, in a child process"]
fn the_alert_targets_child_reads_the_store_under_a_planted_environment() {
    let [token_name, chat_name, _url_name] = vike_alerting::WEBHOOK_KEYS;
    // (No `env::var` read here to prove the planting: the settings registry counts one in a `src/`
    // file as an unresolvable read. The mutant that lays the environment back over the store is what
    // proves the planting takes effect: this body goes red on it.)
    let dir = tempfile::tempdir().expect("a temp settings dir");
    vike_secrets::create_store(Some(dir.path().to_str().expect("a utf-8 path")))
        .expect("create the store");
    vike_secrets::save_credentials_to_store_unjournalled(
        dir.path(),
        vike_secrets::StoreTable::Credential,
        &[
            (token_name.to_string(), "store-token".to_string()),
            (chat_name.to_string(), "9001".to_string()),
        ],
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .expect("seed the store");
    let store = vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir.path())),
        vike_secrets::CredentialScope::Full,
    );

    let targets = webhook_targets(&store);

    let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["telegram"], "the environment's webhook URL must not add a target");
    match &targets[0].kind {
        vike_alerting::WebhookKind::Telegram { token, chat_id } => {
            assert_eq!(token, "store-token", "the environment's token must not win");
            assert_eq!(chat_id, "9001");
        }
        other => panic!("expected the telegram target, got {other:?}"),
    }
}

/// **The silent-series pager's targets come from the credential store and from nothing else** (the
/// owner's ruling of 2026-10-31: every key is a row of the settings database). Plants a different
/// token and a webhook URL in the process environment of a child run of this very test binary and
/// requires the child's body above to find only the store's values.
#[test]
fn the_alert_targets_come_from_the_store_and_never_the_environment() {
    let [token_name, _chat_name, url_name] = vike_alerting::WEBHOOK_KEYS;
    // libtest names a unit test by its module path below the crate: `recorder::recorder_tests::…`.
    let module = module_path!().split_once("::").map_or(module_path!(), |(_, rest)| rest);
    let child =
        format!("{module}::the_alert_targets_child_reads_the_store_under_a_planted_environment");
    let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args(["--ignored", "--exact", child.as_str(), "--test-threads", "1"])
        .env(token_name, "env-token")
        .env(url_name, "https://env.example.test/hook")
        .output()
        .expect("spawn the child run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "the child run failed ({}):\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        out.status
    );
    // Non-vacuity: `--exact` with a name that matches nothing runs ZERO tests and exits 0.
    assert!(stdout.contains("1 passed"), "the child test did not run (name `{child}`):\n{stdout}");
}
