use super::*;
use std::assert_matches;

const SAMPLE: &str = r#"
store = "/data/tape"

[[subscribe]]
venue = "polymarket"
family = "btc-5m"

[[subscribe]]
venue = "binance"
family = "*USDT-PERP"

[[subscribe]]
venue = "binance"
symbols = ["BTCUSDT", "ETHUSDT"]
"#;

/// The shape both venues share — spec §8.2's "families are general" decision, in config form.
/// Polymarket's family rotates its members every 5 minutes and Binance's is a static filter, but
/// the customer writes the same key for both.
#[test]
fn parses_families_and_explicit_symbols_with_one_shape() {
    let p = RecorderProfile::from_toml(SAMPLE).unwrap();
    assert_eq!(p.store, PathBuf::from("/data/tape"));
    assert_eq!(
        p.families(),
        vec![("polymarket".into(), "btc-5m".into()), ("binance".into(), "*USDT-PERP".into())]
    );
    assert_eq!(
        p.explicit_symbols(),
        vec![("binance".into(), "BTCUSDT".into()), ("binance".into(), "ETHUSDT".into())]
    );
}

/// **`streams` are subscription WORDS, read into labels once** (decision 0334): absent is `None` (every stream the
/// venue serves), the words parse in the order written, and a word that is no stream (or the serde tag `Quotes`) is
/// a parse error naming it.
#[test]
fn streams_are_words_read_once_and_an_unknown_word_is_named() {
    let p = RecorderProfile::from_toml(SAMPLE).unwrap();
    assert!(p.subscribe.iter().all(|s| s.streams.is_none()), "absent means every stream");
    let toml = "store = \"/x\"\n\n[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"ETHUSDT.P\"]\n\
                streams = [\"quotes\", \"depth\"]\n";
    let p = RecorderProfile::from_toml(toml).unwrap();
    assert_eq!(p.subscribe[0].streams, Some(vec![StreamLabel::Quotes, StreamLabel::Depth]));
    for bad in ["bogus", "Quotes"] {
        let toml = format!(
            "store = \"/x\"\n\n[[subscribe]]\nvenue = \"binance\"\nsymbols = [\"X\"]\nstreams = [\"{bad}\"]\n"
        );
        let err = RecorderProfile::from_toml(&toml).unwrap_err();
        assert_matches!(err, RecorderConfigError::Parse(_), "{err}");
        assert!(err.to_string().contains(&format!("unknown variant `{bad}`")), "{err}");
        assert!(err.to_string().contains("`quotes`, `trades`, `book`, `depth`"), "{err}");
    }
}

/// A subscription naming nothing records nothing — rejected rather than silently ignored, which
/// is how a customer would otherwise find out days later that a venue has no tape.
#[test]
fn a_subscription_that_records_nothing_is_rejected() {
    let err = RecorderProfile::from_toml("store = \"/x\"\n\n[[subscribe]]\nvenue = \"okx\"\n")
        .unwrap_err();
    assert_matches!(err, RecorderConfigError::Empty { index: 0, .. }, "{err}");
    assert!(format!("{err}").contains("record nothing"), "{err}");
}

/// Family AND symbols in one entry would store the same instrument twice — grouped by the
/// family and per-symbol by the list — so a read would return it from both layouts.
#[test]
fn family_plus_symbols_in_one_subscription_is_rejected() {
    let toml = "store = \"/x\"\n\n[[subscribe]]\nvenue = \"binance\"\nfamily = \"f\"\n\
                    symbols = [\"BTCUSDT\"]\n";
    let err = RecorderProfile::from_toml(toml).unwrap_err();
    assert_matches!(err, RecorderConfigError::FamilyAndSymbols { index: 0, .. }, "{err}");
}

#[test]
fn the_same_family_twice_is_rejected() {
    let toml = "store = \"/x\"\n\n[[subscribe]]\nvenue = \"p\"\nfamily = \"f\"\n\n\
                    [[subscribe]]\nvenue = \"p\"\nfamily = \"f\"\n";
    let err = RecorderProfile::from_toml(toml).unwrap_err();
    assert_matches!(err, RecorderConfigError::DuplicateFamily { .. }, "{err}");
    assert!(!format!("{err}").contains("backfill"), "{err}");
}

/// The same family name under DIFFERENT venues is legal — families are venue-scoped.
#[test]
fn the_same_family_name_under_two_venues_is_fine() {
    let toml = "store = \"/x\"\n\n[[subscribe]]\nvenue = \"a\"\nfamily = \"f\"\n\n\
                    [[subscribe]]\nvenue = \"b\"\nfamily = \"f\"\n";
    assert!(RecorderProfile::from_toml(toml).is_ok());
}

/// An empty profile is valid — a daemon with nothing subscribed yet is a legitimate state (the
/// customer has not picked anything in the Data Manager), not a misconfiguration.
#[test]
fn an_empty_profile_is_valid() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n").unwrap();
    assert!(p.subscribe.is_empty());
    assert!(p.families().is_empty());
}

/// **An absent `[maintenance]` table means DEFAULTS, not OFF.** A recorder commits once per
/// buffer flush, so a busy series writes a part every few seconds — measured live, 23 parts in
/// 150 s for one family's book. Defaulting to "no compaction" would leave every customer who did
/// not know to ask for it with ~13,000 files a day per family per kind.
#[test]
fn an_absent_maintenance_table_means_defaults_not_off() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n").unwrap();
    assert_eq!(p.maintenance, Maintenance::default());
    let (config, interval) = p.maintenance.scheduler_args(&BTreeMap::new()).expect("on by default");
    assert_eq!(interval, Duration::from_secs(300));
    assert_eq!(config.compaction.min_parts, 4);
    assert!(config.retention.is_none(), "a recorder ACCUMULATES; pruning is always explicit");
    assert!(config.retention_by_kind.is_empty(), "and no kind has a retention of its own");
}

/// The per-kind map reaches `MaintenanceConfig` as day counts converted to milliseconds, beside
/// the scalar and not instead of it; an empty map leaves the config exactly as the profile alone
/// described it.
#[test]
fn the_per_kind_days_reach_the_maintenance_config_beside_the_scalar() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nretention_days = 30\n")
        .unwrap();
    let by_kind =
        BTreeMap::from([((StoreKindId::Book, None), 14), ((StoreKindId::Trade, None), 90)]);
    let (config, _) = p.maintenance.scheduler_args(&by_kind).unwrap();

    assert_eq!(config.retention.unwrap().max_age_ms, Some(30 * 86_400_000), "the scalar stays");
    assert_eq!(config.retention_by_kind.len(), 2);
    let ms = |kind: StoreKindId| config.retention_by_kind[&(kind, None)].max_age_ms;
    assert_eq!(ms(StoreKindId::Book), Some(14 * 86_400_000));
    assert_eq!(ms(StoreKindId::Trade), Some(90 * 86_400_000));
    assert!(
        config.retention_by_kind.values().all(|policy| policy.before_timestamp.is_none()),
        "retention is relative to NOW, never an explicit cutoff"
    );

    let (alone, _) = p.maintenance.scheduler_args(&BTreeMap::new()).unwrap();
    assert!(alone.retention_by_kind.is_empty());
    assert_eq!(alone.retention.unwrap().max_age_ms, Some(30 * 86_400_000));
}

/// A kind in the map is pruned with NO scalar: the map alone switches deletion on for that kind,
/// and a kind it does not name is still kept forever.
#[test]
fn a_kind_in_the_map_prunes_without_the_scalar() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n").unwrap();
    let by_kind = BTreeMap::from([((StoreKindId::Depth, None), 14)]);
    let (config, _) = p.maintenance.scheduler_args(&by_kind).unwrap();
    assert!(config.retention.is_none());
    assert_eq!(config.retention_for(StoreKindId::Depth).unwrap().max_age_ms, Some(14 * 86_400_000));
    assert!(config.retention_for(StoreKindId::Trade).is_none());
}

/// A profile with maintenance OFF runs no pass whatever the map holds: the map cannot start one.
#[test]
fn the_per_kind_map_cannot_start_a_disabled_maintenance() {
    let p =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\ninterval_secs = 0\n").unwrap();
    assert!(
        p.maintenance.scheduler_args(&BTreeMap::from([((StoreKindId::Book, None), 14)])).is_none()
    );
}

#[test]
fn maintenance_knobs_parse_and_convert() {
    let toml = "store = \"/x\"\n\n[maintenance]\ninterval_secs = 60\nmin_parts = 8\n\
                    target_mb = 64\nretention_days = 7\n";
    let p = RecorderProfile::from_toml(toml).unwrap();
    let (config, interval) = p.maintenance.scheduler_args(&BTreeMap::new()).unwrap();
    assert_eq!(interval, Duration::from_secs(60));
    assert_eq!(config.compaction.min_parts, 8);
    assert_eq!(config.compaction.target_bytes, 64 * 1024 * 1024);
    assert_eq!(config.retention.unwrap().max_age_ms, Some(7 * 86_400_000));
}

/// A partial table keeps the other defaults — turning one knob must not silently disable the
/// rest.
#[test]
fn a_partial_maintenance_table_keeps_the_other_defaults() {
    let p =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nmin_parts = 16\n").unwrap();
    assert_eq!(p.maintenance.min_parts, 16);
    assert_eq!(p.maintenance.interval_secs, 300);
    assert_eq!(p.maintenance.target_mb, 384);
}

#[test]
fn interval_zero_disables_maintenance() {
    let p =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\ninterval_secs = 0\n").unwrap();
    assert!(p.maintenance.scheduler_args(&BTreeMap::new()).is_none());
}

/// `retention_days = 0` prunes everything older than NOW — the tape being written, as it is
/// written. Almost certainly a typo for "keep forever", which is what omitting the key means.
#[test]
fn zero_retention_is_rejected_because_it_would_delete_the_tape_continuously() {
    let err = RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nretention_days = 0\n")
        .unwrap_err();
    assert_matches!(err, RecorderConfigError::ZeroRetention, "{err}");
    assert!(err.to_string().contains("keep data forever"), "{err}");
}

#[test]
fn min_parts_below_two_is_rejected_as_pure_churn() {
    let err =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nmin_parts = 1\n").unwrap_err();
    assert_matches!(err, RecorderConfigError::MinPartsTooSmall { got: 1 }, "{err}");
}

/// ...but not while maintenance is off: validating a knob nothing will read would reject a
/// perfectly coherent "disabled, and I left the old numbers in place" profile.
#[test]
fn min_parts_is_not_validated_when_maintenance_is_disabled() {
    let toml = "store = \"/x\"\n\n[maintenance]\ninterval_secs = 0\nmin_parts = 1\n";
    assert!(RecorderProfile::from_toml(toml).is_ok());
}

/// `target_mb` bounds a merge's memory AND selects what to merge, so zero means "nothing is
/// ever compacted" — silently. An operator who wants that says `interval_secs = 0`.
#[test]
fn a_zero_target_size_is_rejected_rather_than_silently_disabling_compaction() {
    let err =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\ntarget_mb = 0\n").unwrap_err();
    assert_matches!(err, RecorderConfigError::ZeroTargetSize, "{err}");
    let off = "store = \"/x\"\n\n[maintenance]\ninterval_secs = 0\ntarget_mb = 0\n";
    assert!(RecorderProfile::from_toml(off).is_ok(), "not validated while maintenance is off");
}

/// The memory knob reaches the same silent never-compacts through a different door.
#[test]
fn a_zero_row_budget_is_rejected_too() {
    let err = RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nmax_merge_rows = 0\n")
        .unwrap_err();
    assert_matches!(err, RecorderConfigError::ZeroMaxMergeRows, "{err}");
}

/// **An absent `[alerting]` table means DEFAULTS, not OFF** — same argument as `[maintenance]`
/// above, and the sharper one: the condition the watchdog catches raises no error anywhere, so
/// a recorder that had to be TOLD to watch would be the one nobody told.
#[test]
fn an_absent_alerting_table_means_defaults_not_off() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n").unwrap();
    assert_eq!(p.alerting, Alerting::default());
    assert_eq!(p.alerting.repeat_secs, 3600);
    assert!(p.alerting.webhooks.is_empty(), "log-only until a target is named");
    assert_eq!(p.alerting.series_prefix, None, "unscoped: every subscribed series");
}

#[test]
fn alerting_knobs_parse_and_a_partial_table_keeps_the_other_defaults() {
    let toml = "store = \"/x\"\n\n[alerting]\nwebhooks = [\"telegram\"]\n\
                    series_prefix = \"book/polymarket/\"\n";
    let p = RecorderProfile::from_toml(toml).unwrap();
    assert_eq!(p.alerting.webhooks, vec!["telegram".to_string()]);
    assert_eq!(p.alerting.series_prefix.as_deref(), Some("book/polymarket/"));
    assert_eq!(p.alerting.repeat_secs, 3600, "the untouched knob keeps its default");
}

/// `repeat_secs = 0` is legal and MEANS something (once per episode) — unlike the maintenance
/// zeros above, which silently disable the thing they configure. Nothing to reject here.
#[test]
fn a_zero_repeat_is_a_legal_value_not_a_disabled_one() {
    let p = RecorderProfile::from_toml("store = \"/x\"\n\n[alerting]\nrepeat_secs = 0\n").unwrap();
    assert_eq!(p.alerting.repeat_secs, 0);
}

/// **A MISSPELLED KEY IS REFUSED BY NAME, in every table.** Serde's default is to DROP an
/// unrecognised key, which on this file meant a one-character typo silently reconfigured the
/// daemon: each case below was accepted, and started, before `deny_unknown_fields`.
///
/// Driven per-table rather than once, because each table's `#[serde(default)]` fields make the
/// drop invisible in a DIFFERENT way — see each row's comment for what used to happen.
#[test]
fn a_misspelled_key_is_refused_by_name_in_every_table() {
    // (profile body, the typo'd key the message must name)
    let cases = [
        // Top level: `subscribe` dropped ⇒ a daemon that recorded NOTHING and said so nowhere
        // (an empty profile is deliberately valid, so validation could not catch it either).
        ("store = \"/x\"\n\n[[subscription]]\nvenue = \"binance\"\n", "subscription"),
        // Subscription: a misspelled `symbols` was dropped and the entry recorded nothing.
        (
            "store = \"/x\"\n\n[[subscribe]]\nvenue = \"p\"\nfamily = \"f\"\n\
                 symbol = \"BTCUSDT\"\n",
            "symbol",
        ),
        // Subscription: the retired per-subscription `backfill` policy (nothing ever read it) is
        // refused by name, so an old profile that still carries it fails loudly, not silently.
        (
            "store = \"/x\"\n\n[[subscribe]]\nvenue = \"p\"\nfamily = \"f\"\n\
                 backfill = \"off\"\n",
            "backfill",
        ),
        // Maintenance: the operator asked for 30 days and kept the tape forever.
        ("store = \"/x\"\n\n[maintenance]\nretention_day = 30\n", "retention_day"),
        // Alerting: the operator believed a PAGER was armed; delivery stayed log-only.
        ("store = \"/x\"\n\n[alerting]\nwebhook = [\"telegram\"]\n", "webhook"),
    ];
    for (body, key) in cases {
        let err = RecorderProfile::from_toml(body)
            .expect_err("an unknown key must be refused, not dropped");
        assert_matches!(err, RecorderConfigError::Parse(_), "{key}: {err:?}");
        let msg = err.to_string();
        assert!(msg.contains("unknown field"), "{key}: must say what is wrong — {msg}");
        assert!(msg.contains(key), "{key}: the refusal must NAME the offending key — {msg}");
    }
}

/// …and the refusal is ACTIONABLE, not merely correct: `toml` lists the keys it WOULD have
/// accepted, so the operator does not have to go and find this file to learn the spelling.
#[test]
fn the_refusal_lists_the_keys_that_would_have_been_accepted() {
    let err =
        RecorderProfile::from_toml("store = \"/x\"\n\n[alerting]\nwebhook = [\"telegram\"]\n")
            .unwrap_err()
            .to_string();
    for expected in ["webhooks", "repeat_secs", "series_prefix"] {
        assert!(err.contains(expected), "the message must offer `{expected}` — {err}");
    }
}

/// ⚠ THE GUARD ON THE ABOVE: the shipped example must still parse. A refusal that rejects the
/// file this repo tells operators to copy would be a worse bug than the one it fixes, and the
/// example is not otherwise compiled by anything.
#[test]
fn the_shipped_example_profile_still_parses() {
    let example = include_str!("../recorder.example.toml");
    let p = RecorderProfile::from_toml(example).expect("the shipped example must parse");
    assert_eq!(p.families(), vec![("polymarket".into(), "btc-updown-5m".into())]);
}

/// The knob reaches `CompactionConfig` — the whole point of the row bound is that the scheduler
/// actually receives it. (`target_mb` was plumbed and ignored for as long as it existed.)
#[test]
fn the_row_budget_reaches_the_compaction_config() {
    let p =
        RecorderProfile::from_toml("store = \"/x\"\n\n[maintenance]\nmax_merge_rows = 250000\n")
            .unwrap();
    let (config, _) = p.maintenance.scheduler_args(&BTreeMap::new()).expect("maintenance enabled");
    assert_eq!(config.compaction.max_merge_rows, 250_000);
    assert_eq!(
        Maintenance::default().max_merge_rows,
        1_000_000,
        "the default is the documented one"
    );
}
