use super::*;
use vike_secrets::SettingRow;

/// The whole reason the rows go back through the patch types: a typo'd ROW KEY is refused BY
/// NAME, and the message names the store rather than a path an operator would open and find
/// innocent.
#[test]
fn an_unknown_row_key_is_refused_by_name_on_the_read_path() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "max_levrage".into(),
            value: "3.0".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.clone().expect("an illegal row must be marked");
    assert!(msg.contains("max_levrage"), "the refusal must NAME the key: {msg}");
    assert!(
        msg.contains("settings database"),
        "…and the store it came from, not a file on disk: {msg}"
    );
    // ⚠ The cure is NOT in this message, on purpose: a refused `config set` of a typo'd key reaches
    // this very arm (through the write validator), where "remove the refused row" would send an
    // operator after a row that was never written. The surfaces that act on a STORED store add it
    // (`refused_rows`, `config check`, the boot refusal). So the mark IS the patch's own refusal,
    // with nothing appended.
    let values = section_values(&store).unwrap();
    let bare = apply_section_values(&mut Settings::default(), &values).unwrap_err().rendered();
    assert_eq!(msg, bare, "a write-reachable refusal carries no cure");
}

/// **`refused_rows` names every stored row the loader refuses on its own — and nothing else.** A
/// legal row, a row in a section outside the four, and an empty store contribute nothing; a typo'd
/// key, a retired (tombstoned) key and a value that will not parse each contribute their dotted
/// key, in the spelling `config unset` takes.
#[test]
fn refused_rows_names_each_row_that_refuses_alone_and_no_other() {
    let row = |section: &str, key: &str, value: &str| SettingRow {
        section: section.into(),
        key: key.into(),
        value: value.into(),
    };
    let store = StoredSettings {
        settings: vec![
            row("policy", "leverage_max", "2.0"),
            row("preferences", "log_level", "\"info\""),
            row("policy", "max_levrage", "3.0"),
            row("policy", "max_total_exposure", "500.0"),
            row("policy", "rate.max_utilization", "0.6"),
            row("preferences", "log_file_level", "\"\"\"warn\"\"\""),
            row("elsewhere", "anything", "1"),
        ],
        ..Default::default()
    };
    let mut keys: Vec<String> = refused_rows(&store).into_iter().map(|r| r.key).collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "policy.max_levrage".to_string(),
            "policy.max_total_exposure".to_string(),
            "policy.rate.max_utilization".to_string(),
            "preferences.log_file_level".to_string(),
        ]
    );
    assert!(refused_rows(&StoredSettings::default()).is_empty());

    // The reason is the loader's own sentence, naming the store it came from.
    let reasons: Vec<String> = refused_rows(&store).into_iter().map(|r| r.reason).collect();
    assert!(reasons.iter().all(|r| r.contains("settings database")), "{reasons:?}");
}

/// A TOMBSTONE keeps its own message through the row path — `max_total_exposure` was DELETED
/// from `Policy` for being unread, and an operator who writes it must be told where the concept
/// went rather than "unknown field".
#[test]
fn a_tombstoned_key_keeps_its_own_refusal_through_the_rows() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "max_total_exposure".into(),
            value: "500.0".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.clone().expect("a tombstone must be marked");
    assert!(msg.contains("max_total_exposure"), "{msg}");
    let patch = PolicyPatch { max_total_exposure: Some(500.0), ..Default::default() };
    let own = crate::policy::Policy::default()
        .apply(patch, &row_source("policy"))
        .unwrap_err()
        .rendered();
    assert_eq!(msg, own, "a tombstone must not degrade to the generic unknown-key message");
}

/// A BOUND is imported from `vike-model`, and the row path gets it because it runs the same
/// `apply`. No `CHECK` constraint restates it in SQL — that split-brain is what the typed model
/// refuses.
#[test]
fn a_bound_still_bites_through_the_rows() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "market_slippage".into(),
            value: "0.9".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.expect("an out-of-bound value must be marked");
    assert!(msg.contains("market_slippage"), "{msg}");
}

/// **A leftover arming row is refused, by name** — `policy.venues.*`, `policy.accounts.*` and
/// `policy.account_exposure.*` are no keys of `Policy` any more (decision 0119: the account's tier
/// and figure live on its `account` row), so such a `setting` row is an unknown key, refused by
/// `deny_unknown_fields` and MARKED, never read as a ceiling it no longer is.
#[test]
fn a_leftover_arming_setting_row_is_refused_by_name() {
    for (key, value) in [
        ("venues.bybit", "\"live\""),
        ("accounts.bybit.ALT", "\"demo\""),
        ("account_exposure.binance.ALT", "5000.0"),
    ] {
        let store = StoredSettings {
            settings: vec![SettingRow {
                section: "policy".into(),
                key: key.into(),
                value: value.into(),
            }],
            ..Default::default()
        };
        let mut settings = Settings::default();
        apply_rows(&mut settings, &store, None);
        let msg = settings.seal_refusal.expect("a retired key must be marked");
        let head = key.split('.').next().unwrap_or(key);
        assert!(msg.contains(head), "{key}: the refusal must NAME the key: {msg}");
    }
}

/// **A malformed stored value is named AT ITS OWN ROW, by key** — now MARKED rather than
/// returned, since there is no file underneath for the degrade to lean on any more.
#[test]
fn a_stale_row_is_marked_by_name_rather_than_stopping_the_boot() {
    // The last word is `serde_json`'s own, which renders no input.
    for (section, key, value, parse) in [
        ("config", "state_dir", r"'C:\vike\state'", "expected value at line 1 column 1"),
        (
            "preferences",
            "log_file_level",
            "\"\"\"warn\"\"\"",
            "trailing characters at line 1 column 3",
        ),
        ("policy", "leverage_max", "inf", "expected value at line 1 column 1"),
        // Trailing input after a complete scalar: the injection a text splice also allowed, and
        // the reason each value is parsed as ONE document rather than spliced into an object.
        (
            "policy",
            "leverage_max",
            "3.0, \"order_value_max\": 9e9",
            "trailing characters at line 1 column 4",
        ),
    ] {
        let store = StoredSettings {
            settings: vec![SettingRow {
                section: section.into(),
                key: key.into(),
                value: value.into(),
            }],
            ..Default::default()
        };
        let mut settings = Settings::default();
        apply_rows(&mut settings, &store, None);
        let msg = settings.seal_refusal.clone().unwrap_or_else(|| {
            panic!("an unreadable row must be MARKED; warnings: {:?}", settings.warnings)
        });
        assert!(msg.contains(key), "the warning must NAME the row's key: {msg}");
        assert!(msg.contains("settings database"), "…and the store it came from: {msg}");
        assert!(
            msg.contains("vike-trader config unset <section>.<key>"),
            "…and the cure for a refused ROW (decision 0161): {msg}"
        );
        // The whole mark: the value is not echoed, and the cure is the row's (`ROW_REPAIR`), never
        // the seal count's "no repair command".
        assert_eq!(
            msg,
            format!(
                "settings database (section `{section}`): `{key}` — {parse}. {STALE_FORMAT_HINT} \
                 Every value below is a compiled-in default until this is repaired, which for \
                 `order_value_max` means NO CEILING. {ROW_REPAIR}"
            ),
            "the warning must not echo the value, and a refused row HAS a repair command"
        );

        // …and the LAYER is dropped whole rather than half-applied: this store's one row was
        // the only thing it had to say, so nothing of it reached the resolved settings.
        assert_eq!(
            settings.policy.leverage_max,
            Settings::default().policy.leverage_max,
            "an unreadable store must contribute NOTHING, not its parseable half"
        );
    }
}

/// **An ILLEGAL row still refuses (via the mark), and that half is what keeps the stale-row
/// disposition above honest.**
#[test]
fn an_integer_too_large_to_be_one_is_refused_rather_than_read_as_a_float() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "order_value_max".into(),
            value: "18446744073709551616".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.expect("an integer outside the store's range is ILLEGAL");
    assert!(msg.contains("order_value_max"), "the refusal must NAME the key: {msg}");
    assert!(
        msg.contains("INTEGER outside the range"),
        "…and say what is wrong with it rather than wearing the stale-format hint: {msg}"
    );
    // A row no writer can produce is a STORED fault, so its refusal carries the cure.
    assert!(msg.contains("vike-trader config unset <section>.<key>"), "{msg}");
}

/// **A `null` row is refused rather than read as "unset".** JSON's one expressive advantage
/// over TOML is the one thing this column must not accept: `deny_unknown_fields` sees a KNOWN
/// field name, and every patch field is an `Option`, so `null` would deserialize as absence and
/// a ceiling an operator filed would resolve to its default in silence.
#[test]
fn a_null_row_value_is_refused_rather_than_read_as_unset() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "order_value_max".into(),
            value: "null".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.expect("a null row must be marked");
    assert!(msg.contains("order_value_max"), "{msg}");
    assert!(msg.contains("null"), "{msg}");
    assert!(msg.contains("vike-trader config unset <section>.<key>"), "{msg}");

    // ...and the refusal is doing real work: serde itself accepts it, silently, as `None`.
    let object = serde_json::json!({ "order_value_max": null });
    let patch: PolicyPatch = serde_json::from_value(object).unwrap();
    assert!(patch.order_value_max.is_none(), "which is exactly the silent read above");
}

/// A key and a path THROUGH that key cannot both be set. A TOML document would have gotten the
/// refusal from its own parser; `UNIQUE (section, key)` cannot see it, so it is checked by hand.
#[test]
fn two_rows_claiming_one_place_are_refused_rather_than_one_winning() {
    let store = StoredSettings {
        settings: vec![
            SettingRow { section: "policy".into(), key: "rate".into(), value: "1".into() },
            SettingRow {
                section: "policy".into(),
                key: "rate.max_utilization".into(),
                value: "0.5".into(),
            },
        ],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    let msg = settings.seal_refusal.expect("a collision must be marked");
    assert!(msg.contains("rate"), "{msg}");
}

/// A dotted row still becomes a NESTED object — the shape `PolicyPatch::rate` expects — so the
/// tombstone it is guarding reaches its own message rather than "unknown field".
#[test]
fn a_dotted_row_key_becomes_a_nested_object() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "rate.max_utilization".into(),
            value: "0.5".into(),
        }],
        ..Default::default()
    };
    let values = section_values(&store).unwrap();
    assert_eq!(values["policy"], serde_json::json!({ "rate": { "max_utilization": 0.5 } }));
}

/// **A finite `f64` survives the JSON round trip BIT-EXACTLY, and so does the rendering this
/// replaced** — the two halves a ceiling depends on, swept rather than sampled.
///
/// 20 000 random bit patterns through a deterministic LCG, so the sweep is the same every run
/// and a failure is reproducible from the seed.
#[test]
fn a_finite_f64_survives_the_json_round_trip_bit_exactly() {
    let mut state: u64 = 0x2026_0918_0057;
    let mut swept = 0usize;
    for _ in 0..20_000 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let x = f64::from_bits(state);
        if !x.is_finite() {
            continue;
        }
        swept += 1;

        let rendered = json_scalar(&toml::Value::Float(x)).expect("a finite float renders");
        let back: f64 = serde_json::from_str(&rendered).expect("…and parses back");
        assert_eq!(back.to_bits(), x.to_bits(), "{x:?} rendered as {rendered}");

        // The migration half: the bytes the column held BEFORE, read by the parser it holds now.
        let old = toml::Value::Float(x).to_string();
        let from_old: f64 = serde_json::from_str(&old)
            .unwrap_or_else(|e| panic!("the old rendering {old} is not JSON: {e}"));
        assert_eq!(from_old.to_bits(), x.to_bits(), "{x:?} stored as {old}");
    }
    assert!(swept > 15_000, "the sweep must reach real values, not mostly NaN: {swept}");
}

/// **The seal's own integrity check runs whenever a seal exists, and marks rather than
/// returns.**
#[test]
fn a_seal_count_mismatch_is_marked_not_returned() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "leverage_max".into(),
            value: "2.0".into(),
        }],
        ..Default::default()
    };
    let adoption = Adoption {
        adopted_at: String::new(),
        tool_version: String::new(),
        files_present: String::new(),
        setting_rows: 0, // sealed on ZERO, but the store now carries one
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, Some(&adoption));
    let msg = settings.seal_refusal.expect("a count mismatch must be marked");
    assert!(msg.contains("CHANGED"), "{msg}");
    assert!(msg.contains("nightly backup"), "{msg}");
    assert!(
        msg.contains("`vike-trader config unset` refuses") && msg.contains("hide the erase"),
        "a count that is off is the one cause `config unset` cannot cure, and the message says \
         why rather than naming no command: {msg}"
    );
    // The value must not have applied either — a seal refusal drops the whole layer.
    assert_eq!(settings.policy.leverage_max, Settings::default().policy.leverage_max);
}

/// A store with NO seal at all (never written to) runs no integrity check and applies cleanly —
/// the ordinary state of a fresh box.
#[test]
fn a_never_written_store_applies_with_no_seal_to_check() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "leverage_max".into(),
            value: "2.0".into(),
        }],
        ..Default::default()
    };
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, None);
    assert!(settings.seal_refusal.is_none(), "{:?}", settings.seal_refusal);
    assert_eq!(settings.policy.leverage_max, Some(2.0));
}

/// A seal whose count MATCHES the table applies cleanly and raises no warning: the arming
/// counters it used to compare are dead, so a store sealed by an older binary with arming rows
/// beside it is judged on its `setting` rows alone.
#[test]
fn a_matching_seal_applies_cleanly_and_warns_nothing() {
    let store = StoredSettings {
        settings: vec![SettingRow {
            section: "policy".into(),
            key: "leverage_max".into(),
            value: "2.0".into(),
        }],
        ..Default::default()
    };
    let adoption = Adoption {
        adopted_at: String::new(),
        tool_version: String::new(),
        files_present: String::new(),
        setting_rows: 1,
    };
    assert_eq!(adoption_integrity(&store, &adoption).expect("sound"), Vec::<String>::new());
    let mut settings = Settings::default();
    apply_rows(&mut settings, &store, Some(&adoption));
    assert!(settings.seal_refusal.is_none(), "{:?}", settings.seal_refusal);
    assert_eq!(settings.policy.leverage_max, Some(2.0));
}

/// **A store holding a `config.tariff_limits` row of the RUNS form still applies with no seal mark** (the research-cloud
/// units spec's 5.1, decision 0330): the CI box's row was written before units, and a stored row the load refused would mark
/// the seal, which stops the tradehub at the deploy. The row is kept as its text; the backtesthub meters nothing by it.
#[test]
fn a_tariff_row_of_the_runs_form_applies_with_no_seal_mark() {
    for row in ["plus:300/month:2", "basic:5/day:1,plus:300/month:2:plus", "starter:5/day:0:2024"] {
        let store = StoredSettings {
            settings: vec![SettingRow {
                section: "config".into(),
                key: "tariff_limits".into(),
                value: format!("\"{row}\""),
            }],
            ..Default::default()
        };
        let mut settings = Settings::default();
        apply_rows(&mut settings, &store, None);
        assert!(settings.seal_refusal.is_none(), "{row}: {:?}", settings.seal_refusal);
        assert_eq!(settings.config.tariff_limits.as_deref(), Some(row));
    }
}
