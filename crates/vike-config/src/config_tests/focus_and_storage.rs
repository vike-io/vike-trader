//! The options lane's focus pair, the observer stream rows, and the storage rows: saved runs, the
//! optional-writes floor, the backtest caches and the journal archive.

use super::*;

// -- the options lane's ticker focus pair ------------------------------------------------------------

fn focus_patch(underlyings: Option<&str>, strikes: Option<u32>) -> ConfigPatch {
    ConfigPatch {
        datahub_options_focus_underlyings: underlyings.map(str::to_string),
        datahub_options_focus_strikes: strikes,
        ..Default::default()
    }
}

/// **The defaults**: unset on a box with neither row; the strikes have a default, the underlyings
/// none (owner, 2026-11-13: no hardcoded symbols), so an unset list costs no instrument whatever the
/// strikes. The list the deploy writes (`docs/ops/datahub-the CI box.md`, `BTC,ETH`) fits one feed at
/// the default strikes.
#[test]
fn the_focus_defaults_are_unset_rows_and_fit_one_feed() {
    let c = apply_p3(ConfigPatch::default()).expect("an empty patch");
    assert_eq!(
        (c.datahub_options_focus_underlyings, c.datahub_options_focus_strikes),
        (None, None)
    );
    assert_eq!(DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES, 10);
    let c = apply_p3(focus_patch(None, Some(1_000))).expect("no underlying named: 0 instruments");
    assert_eq!(c.datahub_options_focus_strikes, Some(1_000));
    // The deploy's row, and the default strikes written back, are legal.
    let c = apply_p3(focus_patch(Some("BTC,ETH"), Some(DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES)))
        .expect("2 × 4 × 10 = 80");
    assert_eq!(c.datahub_options_focus_strikes, Some(10));
}

/// **A set value** is stored as written, alone or as a pair, spaces around a comma ignored by the
/// grammar but the text kept, and the pair at the cap exactly is taken.
#[test]
fn a_set_focus_is_stored_as_written() {
    let c = apply_p3(focus_patch(Some("SOL, XRP"), Some(4))).expect("2 × 4 × 4");
    assert_eq!(c.datahub_options_focus_underlyings.as_deref(), Some("SOL, XRP"));
    assert_eq!(c.datahub_options_focus_strikes, Some(4));
    assert_eq!(parse_options_focus_underlyings("SOL, XRP"), Ok(vec!["SOL".into(), "XRP".into()]));
    let at_cap = apply_p3(focus_patch(Some("BTC,ETH"), Some(32))).expect("2 × 4 × 32 = 256");
    assert_eq!(at_cap.datahub_options_focus_strikes, Some(32));
    let one = apply_p3(focus_patch(Some("BTC"), Some(64))).expect("1 × 4 × 64 = 256");
    assert_eq!(one.datahub_options_focus_underlyings.as_deref(), Some("BTC"));
}

/// **The cap refusal, in words**: a pair over the instruments one ticker feed may name is refused
/// naming the arithmetic and both keys, and stores nothing; the key the patch does not name counts at
/// its stored value, then (the strikes) its default.
#[test]
fn a_focus_over_the_cap_is_refused_in_words_and_stores_nothing() {
    // Two stored underlyings at 33 strikes: 2 × 4 × 33 = 264.
    let mut c = apply_p3(focus_patch(Some("BTC,ETH"), None)).expect("2 × 4 × 10");
    let err = c.apply(focus_patch(None, Some(33)), file()).unwrap_err().to_string();
    assert!(
        err.contains("datahub_options_focus_strikes")
            && err.contains("2 underlyings (BTC,ETH)")
            && err.contains("264 instruments")
            && err.contains("above the 256 one ticker feed may name")
            && err.contains("no live bid/ask"),
        "{err}"
    );
    assert_eq!(c.datahub_options_focus_strikes, None, "refused, never clamped");
    // A stored strikes row counts when only the underlyings move: 3 × 4 × 32 = 384.
    let mut c = apply_p3(focus_patch(None, Some(32))).expect("no underlying named yet");
    let err = c.apply(focus_patch(Some("BTC,ETH,SOL"), None), file()).unwrap_err().to_string();
    assert!(err.contains("datahub_options_focus_underlyings") && err.contains("384"), "{err}");
    assert_eq!(c.datahub_options_focus_underlyings, None, "nothing stored");
}

/// The grammar's refusals, each a sentence: an empty name, a lower-case or punctuated name, a name
/// twice, a name over the byte cap; and zero strikes, which would stream nothing.
#[test]
fn the_focus_grammar_and_the_zero_strikes_are_refused() {
    for bad in ["", "BTC,", ",ETH", "btc", "BTC-USD", "BTC,BTC", "ABCDEFGHIJKLMNOPQ"] {
        let err = apply_p3(focus_patch(Some(bad), None)).unwrap_err();
        assert!(err.contains("datahub_options_focus_underlyings"), "{bad:?}: {err}");
    }
    let err = apply_p3(focus_patch(None, Some(0))).unwrap_err();
    assert!(err.contains("datahub_options_focus_strikes"), "{err}");
}

// -- config.observer_frames_per_second, config.observer_frame_compression ---------------------------

/// The observer stream's two rows are OFF with no row (the owner's ruling of 2026-11-18), the cap takes 0 (off) to its
/// ceiling and refuses a figure past it, never clamping, and the switch takes both words.
#[test]
fn the_observer_stream_rows_are_off_by_default_and_the_cap_is_bounded() {
    let c = Config::default();
    assert_eq!((c.observer_frames_per_second, c.observer_frame_compression), (None, None));
    for ok in [0, 1, 2, 4, MAX_OBSERVER_FRAMES_PER_SECOND] {
        let patch = ConfigPatch { observer_frames_per_second: Some(ok), ..Default::default() };
        let c = apply_p3(patch).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.observer_frames_per_second, Some(ok));
    }
    let mut c = Config::default();
    let patch = ConfigPatch {
        observer_frames_per_second: Some(MAX_OBSERVER_FRAMES_PER_SECOND + 1),
        ..Default::default()
    };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.contains("observer_frames_per_second"), "{err}");
    assert_eq!(c.observer_frames_per_second, None, "refused, never clamped");
    for on in [true, false] {
        let patch = ConfigPatch { observer_frame_compression: Some(on), ..Default::default() };
        assert_eq!(apply_p3(patch).expect("a word").observer_frame_compression, Some(on));
    }
}

// -- config.saved_runs_per_strategy -----------------------------------------------------------------

/// The saved-run retention is OFF by default (a box without the row removes nothing), takes 1 and any larger
/// count, and REFUSES 0, which would delete the run a save has just written. The refusal never clamps.
#[test]
fn the_saved_run_retention_is_off_by_default_and_refuses_zero() {
    assert_eq!(Config::default().saved_runs_per_strategy, None);
    for ok in [1, 50, u32::MAX] {
        let c = apply_p3(ConfigPatch { saved_runs_per_strategy: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.saved_runs_per_strategy, Some(ok));
    }
    let mut c = Config::default();
    let err = c
        .apply(ConfigPatch { saved_runs_per_strategy: Some(0), ..Default::default() }, file())
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("config.toml: saved_runs_per_strategy = 0 "), "{err}");
    assert_eq!(c.saved_runs_per_strategy, None, "refused, never clamped");
}

// -- config.optional_writes_min_free_mib ------------------------------------------------------------

/// The optional writers' free-space floor: absent by default (its reader takes
/// `DEFAULT_OPTIONAL_WRITES_MIN_FREE_MIB`, twice the preflight's journal WARN floor), takes a MiB figure in
/// the preflight floors' range, and refuses 0 and a unit slip past the ceiling, never clamping.
#[test]
fn the_optional_writes_floor_is_a_mib_figure_in_the_preflight_range() {
    assert_eq!(Config::default().optional_writes_min_free_mib, None);
    assert_eq!(DEFAULT_OPTIONAL_WRITES_MIN_FREE_MIB, 2 * DEFAULT_PREFLIGHT_DISK_WARN_MIB);
    for ok in [1, 10_240, MAX_PREFLIGHT_DISK_MIB] {
        let patch = ConfigPatch { optional_writes_min_free_mib: Some(ok), ..Default::default() };
        let c = apply_p3(patch).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.optional_writes_min_free_mib, Some(ok));
    }
    for bad in [0, MAX_PREFLIGHT_DISK_MIB + 1] {
        let mut c = Config::default();
        let patch = ConfigPatch { optional_writes_min_free_mib: Some(bad), ..Default::default() };
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(err.contains("optional_writes_min_free_mib"), "{err}");
        assert_eq!(c.optional_writes_min_free_mib, None, "refused, never clamped");
    }
}

// -- config.backtest_bar_cache_mib ------------------------------------------------------------------

/// The backtesthub's bar cache: absent by default (its reader takes `DEFAULT_BACKTEST_BAR_CACHE_MIB`), 0 is
/// off, and a figure past the ceiling is refused, never clamped.
#[test]
fn the_bar_cache_is_a_mib_figure_and_zero_is_off() {
    assert_eq!(Config::default().backtest_bar_cache_mib, None);
    assert_eq!(DEFAULT_BACKTEST_BAR_CACHE_MIB, 8_192);
    for ok in [0, DEFAULT_BACKTEST_BAR_CACHE_MIB, MAX_BACKTEST_BAR_CACHE_MIB] {
        let patch = ConfigPatch { backtest_bar_cache_mib: Some(ok), ..Default::default() };
        let c = apply_p3(patch).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.backtest_bar_cache_mib, Some(ok));
    }
    let mut c = Config::default();
    let patch = ConfigPatch {
        backtest_bar_cache_mib: Some(MAX_BACKTEST_BAR_CACHE_MIB + 1),
        ..Default::default()
    };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.contains("backtest_bar_cache_mib"), "{err}");
    assert_eq!(c.backtest_bar_cache_mib, None, "refused, never clamped");
}

/// The tick cache beside it: the same shape, its own default, the same ceiling.
#[test]
fn the_tick_cache_is_a_mib_figure_and_zero_is_off() {
    assert_eq!(Config::default().backtest_tick_cache_mib, None);
    assert_eq!(DEFAULT_BACKTEST_TICK_CACHE_MIB, 4_096);
    for ok in [0, DEFAULT_BACKTEST_TICK_CACHE_MIB, MAX_BACKTEST_BAR_CACHE_MIB] {
        let patch = ConfigPatch { backtest_tick_cache_mib: Some(ok), ..Default::default() };
        let c = apply_p3(patch).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.backtest_tick_cache_mib, Some(ok));
    }
    let mut c = Config::default();
    let patch = ConfigPatch {
        backtest_tick_cache_mib: Some(MAX_BACKTEST_BAR_CACHE_MIB + 1),
        ..Default::default()
    };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.contains("backtest_tick_cache_mib"), "{err}");
    assert_eq!(c.backtest_tick_cache_mib, None, "refused, never clamped");
}

// -- config.user_home_budget_mib --------------------------------------------------------------------

/// A user's home has NO budget by default (an own install's "no quota"), takes any MiB figure from 1, and
/// refuses 0, which would refuse every write into the home. The refusal never clamps.
#[test]
fn the_home_budget_is_off_by_default_and_refuses_zero() {
    assert_eq!(Config::default().user_home_budget_mib, None);
    for ok in [1, 10_240, u32::MAX] {
        let c = apply_p3(ConfigPatch { user_home_budget_mib: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.user_home_budget_mib, Some(ok));
    }
    let mut c = Config::default();
    let patch = ConfigPatch { user_home_budget_mib: Some(0), ..Default::default() };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.starts_with("config.toml: user_home_budget_mib = 0 "), "{err}");
    assert_eq!(c.user_home_budget_mib, None, "refused, never clamped");
}

// -- the door's rows (the research-cloud plan's rows 10.1 and 10.3) ---------------------------------------

/// No door rows by default (an own install: no audience, no key, no metadata); a legal value is kept as its text, an
/// illegal one refused, never kept.
#[test]
fn the_door_rows_are_absent_by_default_and_refused_by_their_grammar() {
    let d = Config::default();
    assert_eq!(
        (d.accesshub_public_url, d.accesshub_pass_issuers, d.accesshub_auth_server),
        (None, None, None)
    );
    let key = "site-1:site:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg";
    let c = apply_p3(ConfigPatch {
        accesshub_public_url: Some("https://door.example.org".into()),
        accesshub_pass_issuers: Some(format!(
            "{key},nk-1:local:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg"
        )),
        accesshub_auth_server: Some("http://127.0.0.1:7885".into()),
        ..Default::default()
    })
    .expect("legal rows");
    assert_eq!(c.accesshub_public_url.as_deref(), Some("https://door.example.org"));
    assert!(
        apply_p3(ConfigPatch { accesshub_pass_issuers: Some(String::new()), ..Default::default() })
            .is_ok()
    );
    for url in [
        "door.example.org",
        "https://door.example.org/",
        "https://door.example.org/mcp",
        "https://",
        "https://a b",
    ] {
        let mut c = Config::default();
        let patch = ConfigPatch { accesshub_public_url: Some(url.into()), ..Default::default() };
        let err = c.apply(patch, file()).expect_err(url).to_string();
        assert!(
            err.starts_with("config.toml: accesshub_public_url = ") && err.contains("is no origin"),
            "{url}: {err}"
        );
        assert_eq!(c.accesshub_public_url, None, "refused, never kept");
    }
    assert_eq!(d.accesshub_device_page, None, "no page, no registration");
    for page in
        ["https://site.example/device", "https://site.example", "http://127.0.0.1:8080/d/v1"]
    {
        let patch = ConfigPatch { accesshub_device_page: Some(page.into()), ..Default::default() };
        let c = apply_p3(patch).expect(page);
        assert_eq!(c.accesshub_device_page.as_deref(), Some(page));
    }
    for page in [
        "site.example/device",
        "https://site.example/device?user_code=X",
        "https://site.example/device#top",
        "https://site.example/de vice",
        "https://site.example/\"d\"",
        "https:///device",
        "ftp://site.example/device",
    ] {
        let mut c = Config::default();
        let patch = ConfigPatch { accesshub_device_page: Some(page.into()), ..Default::default() };
        let err = c.apply(patch, file()).expect_err(page).to_string();
        assert!(
            err.starts_with("config.toml: accesshub_device_page = ")
                && err.contains("is no device page"),
            "{page}: {err}"
        );
        assert_eq!(c.accesshub_device_page, None, "refused, never kept");
    }
    let twice = format!("{key},{key}");
    for row in [
        "site-1:site:AAAA",
        "site-1:admin:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg",
        "x",
        twice.as_str(),
    ] {
        let mut c = Config::default();
        let patch =
            ConfigPatch { accesshub_pass_issuers: Some(row.to_string()), ..Default::default() };
        let err = c.apply(patch, file()).expect_err(row).to_string();
        assert!(err.starts_with("config.toml: accesshub_pass_issuers = "), "{row}: {err}");
        assert_eq!(c.accesshub_pass_issuers, None, "refused, never kept");
    }
}

// -- config.accesshub_* (row 10.1) --------------------------------------------------------------------------------

/// The door is OFF by default (no address row, an own install's answer); its address must be a host:port and its URL
/// and origin list must say something. A refused value is never kept.
#[test]
fn the_door_rows_are_off_by_default_and_refuse_a_bad_value() {
    let d = Config::default();
    assert_eq!(d.accesshub_addr, None);
    assert_eq!(d.accesshub_public_url, None);
    assert_eq!(d.accesshub_tls_cert, None);
    assert_eq!(d.accesshub_tls_client_ca, None);
    assert_eq!(d.accesshub_allowed_origins, None);
    let c = apply_p3(ConfigPatch {
        accesshub_addr: Some("127.0.0.1:7884".into()),
        accesshub_public_url: Some("https://door.example".into()),
        accesshub_tls_cert: Some("door.pem".into()),
        accesshub_allowed_origins: Some("https://claude.ai".into()),
        ..Default::default()
    })
    .expect("legal rows");
    assert_eq!(c.accesshub_addr.as_deref(), Some("127.0.0.1:7884"));
    assert_eq!(c.accesshub_tls_cert.as_deref(), Some(Path::new("door.pem")));
    for (patch, key) in [
        (
            ConfigPatch { accesshub_addr: Some("no-port".into()), ..Default::default() },
            "accesshub_addr",
        ),
        (
            ConfigPatch { accesshub_public_url: Some(" ".into()), ..Default::default() },
            "accesshub_public_url",
        ),
        (
            ConfigPatch { accesshub_allowed_origins: Some("".into()), ..Default::default() },
            "accesshub_allowed_origins",
        ),
    ] {
        let mut c = Config::default();
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(err.starts_with(&format!("config.toml: {key} = ")), "{err}");
        assert_eq!(
            (c.accesshub_addr, c.accesshub_public_url, c.accesshub_allowed_origins),
            (None, None, None)
        );
    }
}

// -- config.tariff_limits ------------------------------------------------------------------------------

/// No table by default (an own install: no quota); a legal table is kept as its text, an illegal one refused by its
/// grammar, never kept.
#[test]
fn the_tariff_table_is_absent_by_default_and_refused_by_its_grammar() {
    assert_eq!(Config::default().tariff_limits, None);
    let ok = "basic:50/day:at_once=1:cap=60,plus:3000/month:at_once=2:cap=600";
    let c = apply_p3(ConfigPatch { tariff_limits: Some(ok.into()), ..Default::default() })
        .expect("a legal table");
    assert_eq!(c.tariff_limits.as_deref(), Some(ok));
    // A row written before units still loads (the units spec's 5.1: a refused stored row stops the tradehub).
    let runs_form = "basic:5/day:1,plus:300/month:2";
    let c = apply_p3(ConfigPatch { tariff_limits: Some(runs_form.into()), ..Default::default() })
        .expect("the runs form loads");
    assert_eq!(c.tariff_limits.as_deref(), Some(runs_form));
    let mut c = Config::default();
    let patch = ConfigPatch { tariff_limits: Some("basic:5/week:1".into()), ..Default::default() };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.starts_with("config.toml: tariff_limits = "), "{err}");
    assert_eq!(c.tariff_limits, None, "refused, never kept");
}

// -- config.supervised_daemons --------------------------------------------------------------------

/// The supervisor's roster has NO row by default (each launch runs its own set), takes a comma-separated list of
/// verbs as written, and refuses a blank one. The refusal never clamps.
#[test]
fn the_supervised_daemons_row_is_absent_by_default_and_refuses_blank() {
    assert_eq!(Config::default().supervised_daemons, None);
    let c = apply_p3(ConfigPatch {
        supervised_daemons: Some("datahub,backtesthub,tradehub".into()),
        ..Default::default()
    })
    .expect("a list of verbs");
    assert_eq!(c.supervised_daemons.as_deref(), Some("datahub,backtesthub,tradehub"));
    let mut c = Config::default();
    let patch = ConfigPatch { supervised_daemons: Some("  ".into()), ..Default::default() };
    let err = c.apply(patch, file()).unwrap_err().to_string();
    assert!(err.contains("supervised_daemons"), "{err}");
    assert_eq!(c.supervised_daemons, None, "refused, never clamped");
}

// -- the journal archive's rows (decision 0304) ----------------------------------------------------------------

/// The keep window takes 0 (archive at once) up to a year; the two limits take at least 1; the action takes its two
/// words, `keep` and the opt-in `drop_oldest`, and refuses every other spelling. Each refusal leaves the value
/// unset, never clamped.
#[test]
fn the_journal_archive_rows_take_their_bounds_and_their_words() {
    let defaults = Config::default();
    assert_eq!(
        (
            defaults.journal_keep_hours,
            defaults.journal_archive_max_gib,
            defaults.journal_archive_max_days,
            defaults.journal_archive_full
        ),
        (None, None, None, None)
    );
    assert_eq!(
        (
            DEFAULT_JOURNAL_KEEP_HOURS,
            DEFAULT_JOURNAL_ARCHIVE_MAX_GIB,
            DEFAULT_JOURNAL_ARCHIVE_MAX_DAYS
        ),
        (24, 50, 90)
    );
    for ok in [0, DEFAULT_JOURNAL_KEEP_HOURS, MAX_JOURNAL_KEEP_HOURS] {
        let c = apply_p3(ConfigPatch { journal_keep_hours: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.journal_keep_hours, Some(ok));
    }
    let c = apply_p3(ConfigPatch {
        journal_archive_max_gib: Some(1),
        journal_archive_max_days: Some(1),
        journal_archive_full: Some("keep".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(c.journal_archive_max_gib, Some(1));
    assert_eq!(c.journal_archive_max_days, Some(1));
    assert_eq!(c.journal_archive_full, Some(vike_model::JournalArchiveFull::Keep));
    let c = apply_p3(ConfigPatch {
        journal_archive_full: Some("drop_oldest".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(c.journal_archive_full, Some(vike_model::JournalArchiveFull::DropOldest));

    let refused = [
        (
            "journal_keep_hours",
            ConfigPatch {
                journal_keep_hours: Some(MAX_JOURNAL_KEEP_HOURS + 1),
                ..Default::default()
            },
        ),
        (
            "journal_archive_max_gib",
            ConfigPatch { journal_archive_max_gib: Some(0), ..Default::default() },
        ),
        (
            "journal_archive_max_days",
            ConfigPatch { journal_archive_max_days: Some(0), ..Default::default() },
        ),
        (
            "journal_archive_full",
            ConfigPatch { journal_archive_full: Some("drop-oldest".into()), ..Default::default() },
        ),
        (
            "journal_archive_full",
            ConfigPatch { journal_archive_full: Some("DropOldest".into()), ..Default::default() },
        ),
        (
            "journal_archive_full",
            ConfigPatch { journal_archive_full: Some("Keep".into()), ..Default::default() },
        ),
    ];
    for (key, patch) in refused {
        let mut c = Config::default();
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(err.contains(key), "{key}: {err}");
        assert_eq!(c, Config::default(), "{key}: refused, never clamped");
    }
}
