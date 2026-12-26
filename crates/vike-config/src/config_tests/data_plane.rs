//! The data plane's per-box tuning rows: the datahub and recorder ranges, the connection timings,
//! the retention grammar, the feed cadences and the gatewayhub connect wait.

use super::*;

// -- the data plane's per-box tuning rows ---------------------------------------------------------

/// One data-plane row: its key, its range, a patch carrying a value for it, and the field it fills.
type DataPlaneRow =
    (&'static str, RangeInclusive<u32>, fn(u32) -> ConfigPatch, fn(&Config) -> Option<u32>);

/// A row of the table below. A function, because its arguments are the coercion site that turns
/// each non-capturing closure into the `fn` pointer the tuple holds (a tuple inside `vec![]` is not).
fn data_plane_row(
    key: &'static str,
    range: RangeInclusive<u32>,
    patch: fn(u32) -> ConfigPatch,
    field: fn(&Config) -> Option<u32>,
) -> DataPlaneRow {
    (key, range, patch, field)
}

/// The seven rows, spelled once for the tests below. A row added to `Config` for the data plane
/// belongs here: the default-table test at the end fails until it is.
fn data_plane_rows() -> Vec<DataPlaneRow> {
    vec![
        data_plane_row(
            "datahub_catalog_ttl_secs",
            DATAHUB_CATALOG_TTL_SECS,
            |v| ConfigPatch { datahub_catalog_ttl_secs: Some(v), ..Default::default() },
            |c| c.datahub_catalog_ttl_secs,
        ),
        data_plane_row(
            "recorder_silent_secs",
            RECORDER_SILENT_SECS,
            |v| ConfigPatch { recorder_silent_secs: Some(v), ..Default::default() },
            |c| c.recorder_silent_secs,
        ),
        data_plane_row(
            "recorder_tick_secs",
            RECORDER_TICK_SECS,
            |v| ConfigPatch { recorder_tick_secs: Some(v), ..Default::default() },
            |c| c.recorder_tick_secs,
        ),
        data_plane_row(
            "recorder_flush_max_rows",
            RECORDER_FLUSH_MAX_ROWS,
            |v| ConfigPatch { recorder_flush_max_rows: Some(v), ..Default::default() },
            |c| c.recorder_flush_max_rows,
        ),
        data_plane_row(
            "recorder_flush_max_age_secs",
            RECORDER_FLUSH_MAX_AGE_SECS,
            |v| ConfigPatch { recorder_flush_max_age_secs: Some(v), ..Default::default() },
            |c| c.recorder_flush_max_age_secs,
        ),
        data_plane_row(
            "recorder_bar_flush_max_age_secs",
            RECORDER_BAR_FLUSH_MAX_AGE_SECS,
            |v| ConfigPatch { recorder_bar_flush_max_age_secs: Some(v), ..Default::default() },
            |c| c.recorder_bar_flush_max_age_secs,
        ),
        data_plane_row(
            "datahub_chain_cadence_secs",
            DATAHUB_CHAIN_CADENCE_SECS,
            |v| ConfigPatch { datahub_chain_cadence_secs: Some(v), ..Default::default() },
            |c| c.datahub_chain_cadence_secs,
        ),
        data_plane_row(
            "datahub_options_poll_secs",
            DATAHUB_OPTIONS_POLL_SECS,
            |v| ConfigPatch { datahub_options_poll_secs: Some(v), ..Default::default() },
            |c| c.datahub_options_poll_secs,
        ),
    ]
}

/// A box without the rows is the box that existed before them: every field is unset, and applying a
/// patch that names none of them leaves it so.
#[test]
fn a_box_without_the_data_plane_rows_has_every_one_unset() {
    let untouched = apply_p3(ConfigPatch::default()).unwrap();
    for (key, _, _, field) in data_plane_rows() {
        assert_eq!(field(&Config::default()), None, "{key}: the default is unset");
        assert_eq!(field(&untouched), None, "{key}: an empty patch leaves it unset");
    }
}

/// Both ends of every range are taken, one step outside either end is REFUSED naming the key and
/// the range, and a refusal stores nothing — the value is never clamped to the bound.
#[test]
fn every_data_plane_row_takes_both_ends_of_its_range_and_refuses_one_step_outside() {
    for (key, range, patch, field) in data_plane_rows() {
        let (lo, hi) = (*range.start(), *range.end());
        for ok in [lo, hi, lo + (hi - lo) / 2] {
            let c = apply_p3(patch(ok)).unwrap_or_else(|e| panic!("{key} = {ok}: {e}"));
            assert_eq!(field(&c), Some(ok), "{key}: the value is stored as written");
        }
        for bad in [lo - 1, hi + 1, u32::MAX] {
            let mut c = Config::default();
            let err = c.apply(patch(bad), file()).unwrap_err().to_string();
            assert!(
                err.starts_with(&format!("config.toml: {key} = {bad} ")),
                "{key} = {bad}: the refusal names the file, the key and the value: {err}"
            );
            assert!(
                err.contains(&format!("allowed range {lo} to {hi}")),
                "{key} = {bad}: and the range: {err}"
            );
            assert_eq!(field(&c), None, "{key} = {bad}: refused, never clamped");
        }
    }
}

/// `config.recorder_silent_secs` takes `0` — the flag's own "watchdog off" — from OUTSIDE its range,
/// and nothing else outside it: the gap between `0` and the floor is refused like any other value.
#[test]
fn the_silence_threshold_takes_zero_as_off_and_refuses_the_gap_under_its_floor() {
    let silent = |v: u32| {
        apply_p3(ConfigPatch { recorder_silent_secs: Some(v), ..Default::default() })
            .map(|c| c.recorder_silent_secs)
    };
    assert_eq!(silent(0), Ok(Some(0)), "0 switches the watchdog off");
    for gap in [1, 30, RECORDER_SILENT_SECS.start() - 1] {
        let err = silent(gap).unwrap_err();
        assert!(err.contains("recorder_silent_secs") && err.contains("write 0"), "{gap}: {err}");
    }
    assert_eq!(silent(*RECORDER_SILENT_SECS.start()), Ok(Some(60)));
}

/// The ranges are ordered, and the shipped default of every row is a value its own range takes, so
/// writing the default back is legal. (The defaults live in the crates that read them; the pin
/// tests there hold them equal to these numbers.)
#[test]
fn the_data_plane_ranges_are_ordered_and_hold_their_shipped_defaults() {
    let defaults: [(&str, u32); 8] = [
        ("datahub_catalog_ttl_secs", 6 * 60 * 60),
        ("recorder_silent_secs", 300),
        ("recorder_tick_secs", 30),
        ("recorder_flush_max_rows", 5_000),
        ("recorder_flush_max_age_secs", 30),
        ("recorder_bar_flush_max_age_secs", DEFAULT_RECORDER_BAR_FLUSH_MAX_AGE_SECS),
        ("datahub_chain_cadence_secs", 60),
        ("datahub_options_poll_secs", 12),
    ];
    let rows = data_plane_rows();
    assert_eq!(rows.len(), defaults.len(), "one default per row");
    for ((key, range, _, _), (named, default)) in rows.iter().zip(defaults) {
        assert_eq!(*key, named, "the tables list the rows in the same order");
        assert!(range.start() <= range.end(), "{key}: an empty range refuses everything");
        assert!(range.contains(&default), "{key}: the default {default} is outside {range:?}");
    }
}

// -- the connection-timing rows ----------------------------------------------------------------

/// The restated ranges are the numbers the daemons' pin tests hold against the runtime constants, so
/// a deliberate edit here is a visible edit to this file as well.
#[test]
fn the_connection_timing_ranges_are_where_they_were_argued() {
    assert_eq!(
        (NODE_IDLE_READ_TIMEOUT_MIN_MS, NODE_IDLE_READ_TIMEOUT_MAX_MS),
        (120_000, 3_600_000)
    );
    assert_eq!((MARKET_DATA_HEARTBEAT_MIN_MS, MARKET_DATA_HEARTBEAT_MAX_MS), (1_000, 60_000));
}

/// A box without either row resolves neither: the daemons then run the constants they always ran.
#[test]
fn the_connection_timing_rows_default_to_absent() {
    let c = Config::default();
    assert_eq!(c.node_idle_read_timeout_ms, None);
    assert_eq!(c.market_data_heartbeat_ms, None);
}

/// `config.node_idle_read_timeout_ms` takes both ends of its range and the default's own value, and
/// REFUSES one millisecond outside either end, naming the key and the bound it missed. The refusal
/// never clamps: the field is still unset afterwards.
#[test]
fn the_idle_read_timeout_row_is_refused_outside_its_range_and_never_clamped() {
    let (min, max) = (NODE_IDLE_READ_TIMEOUT_MIN_MS, NODE_IDLE_READ_TIMEOUT_MAX_MS);
    for ok in [min, 300_000, max] {
        let c = apply_p3(ConfigPatch { node_idle_read_timeout_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.node_idle_read_timeout_ms, Some(ok));
    }
    for (bad, needle) in [
        (0, format!("minimum {min}")),
        (min - 1, format!("minimum {min}")),
        (max + 1, format!("maximum {max}")),
        (u32::MAX, format!("maximum {max}")),
    ] {
        let mut c = Config::default();
        let err = c
            .apply(
                ConfigPatch { node_idle_read_timeout_ms: Some(bad), ..Default::default() },
                file(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: node_idle_read_timeout_ms = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&needle), "{bad}: it names the bound it missed: {err}");
        assert_eq!(c.node_idle_read_timeout_ms, None, "{bad}: refused, never clamped");
    }
}

/// `config.md_heartbeat_ms` is the same shape over its own range; `0` (a heartbeat written
/// continuously) is below the floor and refused.
#[test]
fn the_heartbeat_row_is_refused_outside_its_range_and_never_clamped() {
    let (min, max) = (MARKET_DATA_HEARTBEAT_MIN_MS, MARKET_DATA_HEARTBEAT_MAX_MS);
    for ok in [min, 15_000, max] {
        let c = apply_p3(ConfigPatch { market_data_heartbeat_ms: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.market_data_heartbeat_ms, Some(ok));
    }
    for (bad, needle) in [
        (0, format!("minimum {min}")),
        (min - 1, format!("minimum {min}")),
        (max + 1, format!("maximum {max}")),
        (u32::MAX, format!("maximum {max}")),
    ] {
        let mut c = Config::default();
        let err = c
            .apply(
                ConfigPatch { market_data_heartbeat_ms: Some(bad), ..Default::default() },
                file(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: md_heartbeat_ms = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&needle), "{bad}: it names the bound it missed: {err}");
        assert_eq!(c.market_data_heartbeat_ms, None, "{bad}: refused, never clamped");
    }
}

/// `config.accesshub_datahub_slots` (the cloud plan's row 10.5) takes both ends of its range and its default, and
/// REFUSES zero and one past half the datahub's shared connections, naming the key and the bound: never clamped.
#[test]
fn the_door_slots_row_is_refused_outside_its_range_and_never_clamped() {
    let (min, max) = (MIN_ACCESSHUB_DATAHUB_SLOTS, MAX_ACCESSHUB_DATAHUB_SLOTS);
    assert_eq!((min, DEFAULT_ACCESSHUB_DATAHUB_SLOTS, max), (1, 8, 32));
    assert_eq!(Config::default().accesshub_datahub_slots, None);
    for ok in [min, DEFAULT_ACCESSHUB_DATAHUB_SLOTS, max] {
        let c = apply_p3(ConfigPatch { accesshub_datahub_slots: Some(ok), ..Default::default() })
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.accesshub_datahub_slots, Some(ok));
    }
    for (bad, needle) in [(0, format!("minimum {min}")), (max + 1, format!("maximum {max}"))] {
        let mut c = Config::default();
        let err = c
            .apply(ConfigPatch { accesshub_datahub_slots: Some(bad), ..Default::default() }, file())
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: accesshub_datahub_slots = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&needle), "{bad}: it names the bound it missed: {err}");
        assert_eq!(c.accesshub_datahub_slots, None, "{bad}: refused, never clamped");
    }
}

// -- config.recorder_retention_days_by_kind and the tool-feed cadences ----------------------------

/// The retention row is stored as TEXT, as written: the reader parses it again with the same
/// function, so a refusal at the write is the only one there will ever be.
#[test]
fn the_retention_row_is_kept_as_written_and_the_empty_row_is_taken() {
    for ok in ["book:14,depth:14,trade:90", "bar:1", ""] {
        let c = apply_p3(ConfigPatch {
            recorder_retention_days_by_kind: Some(ok.into()),
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{ok:?}: {e}"));
        assert_eq!(c.recorder_retention_days_by_kind.as_deref(), Some(ok));
    }
    assert_eq!(Config::default().recorder_retention_days_by_kind, None, "absent is the default");
}

/// Every grammar refusal reaches the operator through `Config::apply` naming the FILE and the KEY,
/// and leaves the field unset.
#[test]
fn the_retention_row_refuses_a_bad_grammar_naming_the_key() {
    for bad in [
        "exec_fill:30",
        "equity:30",
        "book:0",
        "bok:14",
        "book:14,book:30",
        "book:14, trade:90",
        "book",
        ",",
    ] {
        let mut c = Config::default();
        let err = c
            .apply(
                ConfigPatch {
                    recorder_retention_days_by_kind: Some(bad.into()),
                    ..Default::default()
                },
                file(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: recorder_retention_days_by_kind = "),
            "{bad:?}: the refusal names the file and the KEY: {err}"
        );
        assert_eq!(c.recorder_retention_days_by_kind, None, "{bad:?}: refused, never kept");
    }
}

/// The three cadence rows take both ends of 60..=86400, and refuse one second outside either end —
/// at the write, never clamped — naming the bound that was broken.
#[test]
fn the_feed_cadence_rows_take_both_ends_and_refuse_one_outside_each() {
    /// The patch that sets the cadence row named `key` to `v`.
    fn patch(key: &str, v: u32) -> ConfigPatch {
        match key {
            "datahub_news_poll_secs" => {
                ConfigPatch { datahub_news_poll_secs: Some(v), ..Default::default() }
            }
            "datahub_calendar_poll_secs" => {
                ConfigPatch { datahub_calendar_poll_secs: Some(v), ..Default::default() }
            }
            "datahub_equity_poll_secs" => {
                ConfigPatch { datahub_equity_poll_secs: Some(v), ..Default::default() }
            }
            other => panic!("no cadence row {other}"),
        }
    }
    for key in ["datahub_news_poll_secs", "datahub_calendar_poll_secs", "datahub_equity_poll_secs"]
    {
        for ok in [MIN_FEED_POLL_SECS, 300, 1_800, MAX_FEED_POLL_SECS] {
            apply_p3(patch(key, ok)).unwrap_or_else(|e| panic!("{key}={ok}: {e}"));
        }
        for (bad, word) in [
            (0, "minimum"),
            (MIN_FEED_POLL_SECS - 1, "minimum"),
            (MAX_FEED_POLL_SECS + 1, "maximum"),
            (u32::MAX, "maximum"),
        ] {
            let mut c = Config::default();
            let err = c.apply(patch(key, bad), file()).unwrap_err().to_string();
            assert!(err.starts_with(&format!("config.toml: {key} = {bad} ")), "{key}: {err}");
            assert!(err.contains(word), "{key}={bad}: it names the {word}: {err}");
            assert_eq!(c, Config::default(), "{key}={bad}: refused, never clamped");
        }
    }
    let c = apply_p3(ConfigPatch {
        datahub_news_poll_secs: Some(60),
        datahub_calendar_poll_secs: Some(3_600),
        datahub_equity_poll_secs: Some(86_400),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        (c.datahub_news_poll_secs, c.datahub_calendar_poll_secs, c.datahub_equity_poll_secs),
        (Some(60), Some(3_600), Some(86_400)),
        "each row lands in its own field"
    );
}

// -- config.gatewayhub_connect_wait_ms ------------------------------------------------------------

/// The connect wait's range and default are where they were argued, and a box without the row
/// resolves nothing: the tradehub then runs [`DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS`]. A deliberate edit
/// to either end is a visible edit here as well, and the default sits inside its own range.
#[test]
fn the_connect_wait_range_and_default_are_where_they_were_argued() {
    assert_eq!(
        (GATEWAYHUB_CONNECT_WAIT_MIN_MS, DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS),
        (1_000, 60_000)
    );
    assert_eq!(GATEWAYHUB_CONNECT_WAIT_MAX_MS, 600_000);
    assert!(
        (GATEWAYHUB_CONNECT_WAIT_MIN_MS..=GATEWAYHUB_CONNECT_WAIT_MAX_MS)
            .contains(&DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS)
    );
    assert_eq!(Config::default().gatewayhub_connect_wait_ms, None);
}

/// `config.gatewayhub_connect_wait_ms` takes both ends of its range and the default's own value,
/// and REFUSES one millisecond outside either end (and zero, which would mean both "no wait" and
/// "unset"), naming the key and the bound it missed. The refusal never clamps.
#[test]
fn the_connect_wait_row_is_refused_outside_its_range_and_never_clamped() {
    let (min, max) = (GATEWAYHUB_CONNECT_WAIT_MIN_MS, GATEWAYHUB_CONNECT_WAIT_MAX_MS);
    for ok in [min, DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS, max] {
        let c =
            apply_p3(ConfigPatch { gatewayhub_connect_wait_ms: Some(ok), ..Default::default() })
                .unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(c.gatewayhub_connect_wait_ms, Some(ok));
    }
    for (bad, needle) in [
        (0, format!("minimum {min}")),
        (min - 1, format!("minimum {min}")),
        (max + 1, format!("maximum {max}")),
        (u32::MAX, format!("maximum {max}")),
    ] {
        let mut c = Config::default();
        let err = c
            .apply(
                ConfigPatch { gatewayhub_connect_wait_ms: Some(bad), ..Default::default() },
                file(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("config.toml: gatewayhub_connect_wait_ms = "),
            "the refusal names the file and the KEY: {err}"
        );
        assert!(err.contains(&needle), "{bad}: it names the bound it missed: {err}");
        assert_eq!(c.gatewayhub_connect_wait_ms, None, "{bad}: refused, never clamped");
    }
}

// -- the data.vike.io polled sets -------------------------------------------------------------------

/// Unset is the default (nothing polled); a row is kept as written, the coin's case included, and read back
/// through the one grammar into `(coin, spec)` pairs.
#[test]
fn the_vikedata_rows_default_to_unset_and_keep_what_was_written() {
    assert_eq!(Config::default().vikedata_hl_bars, None);
    let mut c = Config::default();
    c.apply(
        ConfigPatch {
            vikedata_hl_bars: Some("BTC:1h, kBONK:4h".into()),
            vikedata_hl_cohorts: Some("BTC:size/realized,BTC:pnl/unrealized".into()),
            vikedata_hl_funding: Some("BTC,kPEPE".into()),
            vikedata_hl_open_interest: Some("BTC".into()),
            ..Default::default()
        },
        file(),
    )
    .unwrap();
    let bars = parse_vikedata_items(c.vikedata_hl_bars.as_deref().unwrap(), true).unwrap();
    assert_eq!(bars, [("BTC".into(), "1h".into()), ("kBONK".into(), "4h".into())]);
    let ladders = parse_vikedata_items(c.vikedata_hl_cohorts.as_deref().unwrap(), true).unwrap();
    assert_eq!(ladders[1], ("BTC".into(), "pnl/unrealized".into()));
    let funding = parse_vikedata_items(c.vikedata_hl_funding.as_deref().unwrap(), false).unwrap();
    assert_eq!(funding, [("BTC".into(), String::new()), ("kPEPE".into(), String::new())]);
    let open_interest =
        parse_vikedata_items(c.vikedata_hl_open_interest.as_deref().unwrap(), false).unwrap();
    assert_eq!(open_interest, [("BTC".into(), String::new())]);
}

/// A row whose shape is wrong is refused naming the FILE and the KEY, and the field stays unset.
#[test]
fn a_vikedata_row_of_the_wrong_shape_is_refused_naming_the_key() {
    for (key, bad) in [
        ("vikedata_hl_bars", "BTC"),
        ("vikedata_hl_bars", "BTC:1h,BTC:1h"),
        ("vikedata_hl_bars", "BTC:1h,"),
        ("vikedata_hl_bars", "BTC-PERP:1h"),
        ("vikedata_hl_cohorts", "BTC:size realized"),
        ("vikedata_hl_funding", "BTC:1h"),
        ("vikedata_hl_funding", ""),
        ("vikedata_hl_open_interest", "BTC:1h"),
    ] {
        let mut c = Config::default();
        let patch = match key {
            "vikedata_hl_bars" => {
                ConfigPatch { vikedata_hl_bars: Some(bad.into()), ..Default::default() }
            }
            "vikedata_hl_cohorts" => {
                ConfigPatch { vikedata_hl_cohorts: Some(bad.into()), ..Default::default() }
            }
            "vikedata_hl_funding" => {
                ConfigPatch { vikedata_hl_funding: Some(bad.into()), ..Default::default() }
            }
            _ => ConfigPatch { vikedata_hl_open_interest: Some(bad.into()), ..Default::default() },
        };
        let err = c.apply(patch, file()).unwrap_err().to_string();
        assert!(err.starts_with(&format!("config.toml: {key} = ")), "{bad:?}: {err}");
        assert_eq!(
            (
                c.vikedata_hl_bars,
                c.vikedata_hl_cohorts,
                c.vikedata_hl_funding,
                c.vikedata_hl_open_interest
            ),
            (None, None, None, None),
            "{bad:?}"
        );
    }
}
