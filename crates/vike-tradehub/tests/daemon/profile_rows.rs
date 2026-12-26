//! **Phase 3's proof: a migration to profile rows changes nothing about what a box trades.**
//!
//! `docs/decisions/0057-the-seven-settings-files-answered-one-at-a-time.md` Question 3 was left open
//! and the owner has since ruled — **the ROW wins**. That ruling makes the migration itself capable
//! of arming a mount, because today a selection's ABSENCE is a state a box can be in and a row is a
//! selection's presence. Everything here exists to make the no-change claim checkable rather than
//! asserted.
//!
//! What is proven, and against which seam:
//!
//! * **The arming OUTCOME is preserved**, compared as an outcome and not as rows
//!   (`vike_tradehub::profile_rows::resolve_arming`, the same value the daemon logs at startup) —
//!   for a the build runner LIVE state. (The state 0057 singles out, where the live flag is on and
//!   nothing selects a run profile so the daemon EXITS FAILURE, is
//!   `profile_rows/run_plane.rs`'s.)
//! * **The explicit primary survives a row REORDERING**, which is the property a table cannot get
//!   from order and the reason 0057 requires the column.
//! * **A primary naming a venue this node runs no engine for is refused in PR #1866's own
//!   vocabulary**, sharing one sentence with the order path rather than inventing a second.
//!
//! ⚠ **The STORE half is not here and deliberately so.** Creating a settings database needs the
//! credential-migration fixture, which lives one crate down, so
//! `crates/vike-secrets/tests/reads/profile_store.rs` carries the read-only read under the deployed
//! daemon's own permission shape, the write refusal from inside it, and the
//! absence-equals-emptiness property. Everything in THIS file is pure, which is also why it can say
//! what it says: no assertion below depends on a filesystem, so none of them can pass for a reason
//! about one.
//!
//! No network, no credentials, no feature flags.

use std::assert_matches;
use vike_config::ProfileRun;
use vike_secrets::profile_store::{MountPrimary, ProfileKind};
use vike_tradehub::config::{MountPrimaryIndex, ProfileDaemon};
use vike_tradehub::profile_rows::{
    ArmingOutcome, REFUSING_RISK_KEYS, daemon_profile_to_rows, live_risk_budget_missing,
    resolve_arming, rows_to_daemon_profile, select_daemon_profile,
};

#[cfg(test)]
#[path = "profile_rows/run_plane.rs"]
mod run_plane;

/// The daemon profile the CI box actually runs, in shape: one bybit mount on the wired symbol.
///
/// MEASURED in `deploy/vike-tradehub.service`'s own header — the ready banner read
/// `"mode":"LIVE (venue=bybit)"` and the store held `BYBIT_DEMO_*`. The SYMBOL here is this file's
/// own choice (that page records the venue, not the pair); nothing in these assertions depends on
/// which symbol it is, only on it staying the same across the migration. Its `[strategy] file` is the
/// maker's shipped file, which is what the row names once it is stored again (no strategy is compiled
/// into the daemon, so the old no-`[strategy]` default maker shape no longer loads); the load reads
/// no file.
const PROD2_SHAPED_DAEMON_PROFILE: &str = "\
venue = \"bybit\"
symbol = \"BTCUSDT\"
interval = \"1m\"
asset_class = \"CryptoSpot\"

[strategy]
file = \"market_making/spread_maker.rs\"
";

/// One `[mounts.strategy]` table naming a strategy file, for the multi-mount fixtures below (the
/// load reads no file).
const ROW_FILE: &str = "\n[mounts.strategy]\nfile = \"nothing.rhai\"\n";

/// A single-mount `[strategy]` table naming a strategy file, for the fixtures below.
const FILE: &str = "\n[strategy]\nfile = \"nothing.rhai\"\n";

/// A run profile of the shape the CI box runs (its active `run` row; a file named by an environment
/// variable before decision 0111): a `[risk]` table carrying the two caps a live mount refuses to
/// start without. (It also carried `mode = \"live\"` until decision 0156 deleted the key: a run
/// profile states no tier.)
///
/// ⚠ **This fixture used to carry `[event_source]` and `[broker]` and they are GONE**, deleted by
/// 0057's Phase 0 — measured as read only inside `ProfileRun::validate`, so they were required by
/// the schema and consumed by no runner in either binary. The owner asked for them to be migrated
/// and the record returned a deletion instead, on the ground that a row reads as more authoritative
/// than the file line it replaced.
///
/// Phase 0 and this branch were each green alone and red together: Phase 0 landed first, and this
/// fixture then hit Phase 0's own refusal — *"`[event_source]` is no longer part of a run profile"*
/// — which is the refusal working exactly as written, against a fixture nobody had re-read. Keeping
/// the note here rather than silently deleting two tables, because the next person to copy a run
/// profile out of a test will otherwise reintroduce them.
/// ⚠ **`[risk] position_value_max` (then `max_total_exposure`) was `1000.0` here and the CI box's file says `500.0`**, which is also what
/// `run_plane::prod2_run_rows` carries — so the two halves of every before/after comparison in this file
/// disagreed about a live pre-trade ceiling while claiming to be the same box. Nothing caught it:
/// `ArmingOutcome::Live` carries no risk numbers, so the comparison that reads *"reading the run
/// profile from ROWS changed what this box trades"* passed on any non-`None` pair. The value is
/// corrected to the live file's (`crates/vike-trader/src/cmd/config/profile/create/tests/run.rs`'s `LIVE` is
/// the same body as `config profile create run` arguments, since decision 0111 retired the file), and
/// `run_plane::a_prod2_shaped_live_box_arms_identically_from_the_run_rows` now compares the `[risk]` table
/// itself so a future drift between the two fixtures cannot pass again.
const PROD2_SHAPED_RUN_PROFILE: &str = "\
[risk]
order_value_max    = 100.0
position_value_max = 500.0
";

fn daemon(text: &str) -> ProfileDaemon {
    ProfileDaemon::from_toml_str(text).expect("the fixture profile must load")
}

fn run(text: &str) -> ProfileRun {
    ProfileRun::from_toml_str(text).expect("the fixture run profile must load")
}

// ---------------------------------------------------------------------------------------------
// THE ONE THAT MATTERS: the arming outcome is preserved
// ---------------------------------------------------------------------------------------------

/// **A box that is LIVE today is live after, with the same mounts.**
///
/// The comparison is `ArmingOutcome`, which folds the three inputs that decide what this daemon does
/// (`flags.tradehub_live`, the run profile's `[risk]`, and the daemon profile's mount set) into the
/// one value the daemon logs at startup. Comparing ROWS would prove only that a migration copied
/// bytes; comparing this proves it did not change what the box trades.
#[test]
fn a_prod2_shaped_live_box_resolves_to_the_same_arming_outcome_after_the_migration() {
    let profile = daemon(PROD2_SHAPED_DAEMON_PROFILE);
    let rp = run(PROD2_SHAPED_RUN_PROFILE);

    // BEFORE: the `--config` argument selects the only profile there is, the live flag is on, and
    // the run profile in force carries a live `[risk]`.
    let before = resolve_arming(true, Some(&rp), &profile);
    assert_matches!(
        &before, ArmingOutcome::Live { primary, .. } if primary.as_str() == "bybit/BTCUSDT",
        "the pre-migration state must resolve LIVE on bybit, or this test is measuring the wrong \
         box: {before:?}"
    );

    // THE MIGRATION. `--config` is what is in force, and the body is stored under the name derived
    // from it.
    let body =
        daemon_profile_to_rows("tradehub", &profile).expect("the fixture names its asset class");

    // AFTER: the store's active row wins, the body comes back through the EXISTING parser, and the
    // run profile is untouched by any of it.
    let selection = select_daemon_profile(Some("tradehub"), "/settings/tradehub.toml");
    assert_eq!(selection.value.as_deref(), Some("tradehub"), "the row wins: {selection:?}");
    let reloaded = rows_to_daemon_profile(&body).expect("the stored body must reload");
    let after = resolve_arming(true, Some(&rp), &reloaded);

    assert_eq!(
        before, after,
        "the migration changed WHAT THIS BOX TRADES, which is the one thing \
                               Phase 3 may not do"
    );
}

/// **A box whose live switch is OFF today is off after** — its `demo`/`live` accounts do not run
/// (decision 0156: the switch is a stop, never "the whole box paper") — and the migration cannot
/// reach the flag that decides it: `flags.tradehub_live` is not a profile key and no row here
/// touches it.
#[test]
fn a_box_with_the_live_switch_off_stays_off_whatever_the_store_holds() {
    let profile = daemon(PROD2_SHAPED_DAEMON_PROFILE);
    let rp = run(PROD2_SHAPED_RUN_PROFILE);
    assert_eq!(resolve_arming(false, None, &profile), ArmingOutcome::LiveSwitchOff);
    assert_eq!(
        resolve_arming(false, Some(&rp), &profile),
        ArmingOutcome::LiveSwitchOff,
        "a fully-armed run profile does not turn the live switch on — the live gate is the FLAG"
    );
}

// ---------------------------------------------------------------------------------------------
// The explicit primary
// ---------------------------------------------------------------------------------------------

const TWO_MOUNTS_SECOND_DECLARED: &str = "\
[[mounts]]
venue = \"bybit\"
symbol = \"BTCUSDT\"
asset_class = \"CryptoSpot\"
interval = \"1m\"

[mounts.strategy]
file = \"nothing.rhai\"

[[mounts]]
venue = \"okx\"
symbol = \"BTC-USDT\"
asset_class = \"CryptoSpot\"
interval = \"1m\"
primary = true

[mounts.strategy]
file = \"nothing.rhai\"
";

/// **The property a table cannot get from order.** Rows are stored, their ordinals are permuted, and
/// the primary is still the same mount — which is exactly what `resolved[0]` could not survive.
#[test]
fn an_explicit_primary_survives_a_row_reordering() {
    let profile = daemon(TWO_MOUNTS_SECOND_DECLARED);
    assert_eq!(
        profile.primary_mount(),
        MountPrimaryIndex::Declared(1),
        "the SECOND row declared it"
    );

    let mut stored = daemon_profile_to_rows("two", &profile).expect("lowers");
    assert_eq!(stored.primary(), MountPrimary::Declared(1));
    let primary_venue = stored.primary_mount().expect("a primary").venue.clone();
    assert_eq!(primary_venue, "okx");

    // REORDER: swap the two ordinals, which is what an editor, a re-import or a `SELECT` with no
    // `ORDER BY` can do to a table and cannot do to a TOML array.
    stored.mounts[0].ord = 1;
    stored.mounts[1].ord = 0;
    stored.mounts.sort_by_key(|m| m.ord);

    assert_eq!(
        stored.primary_mount().expect("a primary").venue,
        primary_venue,
        "a declared primary must name the same MOUNT after a reordering — if this fails the column \
         is decorative and the position is still deciding"
    );
    assert_eq!(
        stored.primary(),
        MountPrimary::Declared(0),
        "…and it reports the ordinal it now sits at, not the one it was stored at"
    );
}

/// The historical answer is unchanged for every profile that declares nothing — which is every
/// profile that has ever shipped.
#[test]
fn a_profile_that_declares_no_primary_keeps_the_first_row_and_says_it_is_implicit() {
    let single = daemon(PROD2_SHAPED_DAEMON_PROFILE);
    assert_eq!(single.primary_mount(), MountPrimaryIndex::ImplicitFirst(0));
    assert!(single.primary_mount().word().contains("implicit"));

    let multi = daemon(&format!(
        "[[mounts]]\nvenue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoSpot\"\n{ROW_FILE}\n\
         [[mounts]]\nvenue = \"okx\"\nsymbol = \"BTC-USDT\"\nasset_class = \"CryptoSpot\"\n{ROW_FILE}"
    ));
    assert_eq!(multi.primary_mount(), MountPrimaryIndex::ImplicitFirst(0));

    let stored = daemon_profile_to_rows("implicit", &multi).expect("lowers");
    assert!(
        stored.mounts.iter().all(|m| !m.is_primary),
        "an IMPLICIT primary is stored as a declaration by nobody — promoting the accident into a \
         decision is exactly what the migration must not do"
    );
    assert_eq!(stored.primary(), MountPrimary::ImplicitFirst(0));
}

/// Two declared primaries is a LOAD refusal naming both rows — the file-side twin of the store's
/// `mount_one_primary_per_profile` partial unique index.
#[test]
fn two_declared_primaries_are_refused_at_load_naming_both_rows() {
    let e = ProfileDaemon::from_toml_str(
        "[[mounts]]\nvenue = \"bybit\"\nsymbol = \"BTCUSDT\"\nprimary = true\n\n\
         [[mounts]]\nvenue = \"okx\"\nsymbol = \"BTC-USDT\"\nprimary = true\n",
    )
    .expect_err("two primaries must not load");
    assert!(e.contains("mounts[0]") && e.contains("mounts[1]"), "names both rows: {e}");
    assert!(e.contains("primary = true"), "names the key: {e}");
}

// ---------------------------------------------------------------------------------------------
// #1866's vocabulary, on the mount side
// ---------------------------------------------------------------------------------------------

/// **One sentence, two paths.** A profile whose primary names a venue this node runs no engine for
/// is refused in the exact words PR #1866 gave the order path, because it is the same fault one
/// layer earlier — 0057 Phase 0 calls it *"the mount-side twin of the defect the order path had
/// fixed"*.
#[test]
fn a_primary_naming_an_engineless_venue_is_refused_in_the_1866_vocabulary() {
    let profile = daemon(TWO_MOUNTS_SECOND_DECLARED); // primary is okx
    let engines = vec!["bybit".to_string(), "binance".to_string()];
    let e = profile.refuse_unrunnable_primary(&engines).expect_err("okx is not in the roster");

    // The #1866 sentence, verbatim in both halves.
    assert!(e.contains("this node runs no engine for venue `okx`"), "{e}");
    assert!(e.contains("it runs: binance, bybit"), "names the roster, sorted: {e}");
    assert!(
        e.contains(
            "an order names the book it is for, and a node that cannot honour the name must not \
             choose one"
        ),
        "the shared closing clause must be byte-identical to the order path's: {e}"
    );
    assert!(
        e.contains("The declared primary mount (mounts[1])"),
        "names WHICH mount and says the primary was DECLARED rather than implicit — the repair \
         differs (drop the key, or arm the venue): {e}"
    );

    // ⚠ A ROW-LOADED PROFILE REACHES THE SAME FUNCTION, which is what makes "one vocabulary" a
    // property rather than a promise: the store holds no refusal of its own, the rows go back
    // through the real parser, and the refusal that fires is byte-identical to the file path's.
    let reloaded =
        rows_to_daemon_profile(&daemon_profile_to_rows("two", &profile).expect("lowers"))
            .expect("reload");
    assert_eq!(
        reloaded
            .refuse_unrunnable_primary(&engines)
            .expect_err("the row-loaded profile refuses too"),
        e,
        "a stored profile and a file profile must refuse in the SAME words — two spellings of one \
         refusal teach an operator to read two different faults into one situation"
    );
}

/// An EMPTY roster refuses nothing — #1866's own reading (the core has not published yet), kept
/// rather than re-decided.
#[test]
fn an_empty_engine_roster_refuses_nothing() {
    let profile = daemon(TWO_MOUNTS_SECOND_DECLARED);
    assert!(profile.refuse_unrunnable_primary(&[]).is_ok());
    let reloaded =
        rows_to_daemon_profile(&daemon_profile_to_rows("two", &profile).expect("lowers"))
            .expect("reload");
    assert!(reloaded.refuse_unrunnable_primary(&[]).is_ok());
}

// ---------------------------------------------------------------------------------------------
// Bodies round-trip through the EXISTING parser
// ---------------------------------------------------------------------------------------------

/// A body stored as rows and loaded back is the same mount set — and it gets there through
/// `ProfileDaemon::from_toml_str`, so every refusal the file path carries applies to a row-loaded
/// profile too. No second validator exists to disagree with the first.
#[test]
fn a_body_round_trips_through_the_rows_and_back_through_the_real_parser() {
    for text in [
        PROD2_SHAPED_DAEMON_PROFILE.to_string(),
        TWO_MOUNTS_SECOND_DECLARED.to_string(),
        format!("symbol = \"12345678901234567890123\"\nseed_cash = 1000.0\nasset_class = \"PredictionMarket\"\n{FILE}"),
        "[[mounts]]\nvenue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoSpot\"\n\n[mounts.strategy]\nfile = \"scripts/s.rhai\"\n\n[mounts.strategy.params]\nk = 1.5\n".to_string(),
        // A param string holding a quote AND a backslash, written as a LITERAL string: the row
        // renders it as a basic string with both escaped, and it must come back the same value.
        // An integer and a float side by side, so neither kind turns into the other on the way.
        "venue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoSpot\"\n\n[strategy]\nfile = \"grid_dca/grid.rs\"\n\n[strategy.params]\nanchor = 'first \"quoted\" C:\\dir\\'\nrungs = 3\nsize = { order_units = 2.0 }\nstep = 0.5\n".to_string(),
    ] {
        let text = text.as_str();
        let original = daemon(text);
        let stored = daemon_profile_to_rows("rt", &original).expect("lowers");
        let back = rows_to_daemon_profile(&stored).unwrap_or_else(|e| {
            panic!("a stored body must reload through the real parser: {e}\n--- for ---\n{text}")
        });
        let want: Vec<String> = original
            .mount_rows()
            .iter()
            .map(|r| format!("{}/{}", r.venue(), r.mount_symbol()))
            .collect();
        let got: Vec<String> = back
            .mount_rows()
            .iter()
            .map(|r| format!("{}/{}", r.venue(), r.mount_symbol()))
            .collect();
        assert_eq!(want, got, "the mount set changed shape on the way through the store: {text}");
        let params_of = |p: &ProfileDaemon| -> Vec<Option<vike_model::params::Params>> {
            p.mount_rows().iter().map(|r| r.strategy.as_ref().map(|s| s.params.clone())).collect()
        };
        assert_eq!(
            params_of(&original),
            params_of(&back),
            "a `[strategy.params]` value changed on the way through the store: {text}"
        );
        // The strategy FILE rides the row's `strategy_file` column and must come back verbatim.
        let files_of = |p: &ProfileDaemon| -> Vec<Option<String>> {
            p.mount_rows().iter().map(|r| r.strategy_file().map(str::to_string)).collect()
        };
        assert!(files_of(&original).iter().all(Option::is_some), "every fixture names a file");
        assert_eq!(
            files_of(&original),
            files_of(&back),
            "the strategy file changed on the way through the store: {text}"
        );
        assert_eq!(
            original.primary_mount().index(),
            back.primary_mount().index(),
            "the primary moved on the way through the store: {text}"
        );
        assert_eq!(
            original.daemon.summary_ms, back.daemon.summary_ms,
            "the [daemon] table did not survive: {text}"
        );
        assert_eq!(original.daemon.shutdown_deadline_ms, back.daemon.shutdown_deadline_ms);
    }
}

/// **A stored row still carrying a retired maker column is refused at load** (step 10, Q4): the
/// `qty`/`half_spread`/`resolution_ts_ms` columns keep their names (a column is never renamed), but
/// the load runs the same `ProfileDaemon::validate` a TOML profile meets, so the row is refused
/// naming the column and where the knob went — never mounted with the knob ignored.
#[test]
fn a_stored_row_with_a_retired_maker_column_is_refused_at_load() {
    let mut stored =
        daemon_profile_to_rows("retired", &daemon(PROD2_SHAPED_DAEMON_PROFILE)).expect("lowers");
    assert!(rows_to_daemon_profile(&stored).is_ok(), "the shape loads before the column is set");
    stored.mounts[0].qty = Some(0.001);
    stored.mounts[0].half_spread = Some(0.2);
    let err = rows_to_daemon_profile(&stored).expect_err("a retired column is refused");
    assert!(err.contains("this profile sets: qty, half_spread"), "names the columns: {err}");
    assert!(err.contains("[strategy.params]"), "names where the knobs went: {err}");
}

/// **A stored row's retired `interval_ms` is judged once, against its interval's width** (data-seam T6): NULL and
/// the width itself load (the same bar); any other value is refused naming the profile and the row, because that
/// row used to cut its bars at a width its label did not say. The lowering writes no width at all.
#[test]
fn a_stored_row_whose_retired_interval_ms_disagrees_is_refused_at_load() {
    let mut stored =
        daemon_profile_to_rows("widths", &daemon(PROD2_SHAPED_DAEMON_PROFILE)).expect("lowers");
    assert_eq!(stored.mounts[0].interval_ms, None, "the lowering writes no width");
    stored.mounts[0].interval_ms = Some(60_000);
    assert!(rows_to_daemon_profile(&stored).is_ok(), "the interval's own width loads");
    stored.mounts[0].interval_ms = Some(300_000);
    let err = rows_to_daemon_profile(&stored).expect_err("a second width is refused");
    assert!(err.contains("profile `widths` mount row 0"), "names the row: {err}");
    assert!(err.contains("interval_ms = 300000") && err.contains("60000 ms"), "{err}");
}

// ---------------------------------------------------------------------------------------------
// The derived risk-budget answer
// ---------------------------------------------------------------------------------------------

/// Every `[risk]` ceiling that refuses a live mount when absent has a reader, so
/// `live_risk_budget_missing` can never report a ceiling as permanently missing — which would turn
/// every live box into `LiveRefused`.
#[test]
fn every_refusing_risk_ceiling_has_a_reader() {
    let declared: Vec<&str> = vike_config::ceilings::PRE_TRADE_CEILINGS
        .iter()
        .filter(|c| {
            c.home == vike_config::ceilings::CeilingHome::RunProfileRisk
                && c.refuses_live_mount_when_absent
        })
        .map(|c| c.name)
        .collect();
    assert_eq!(
        declared,
        REFUSING_RISK_KEYS.to_vec(),
        "`PRE_TRADE_CEILINGS` gained or lost a run-profile ceiling that refuses a live mount. Add \
         (or remove) its arm in `profile_rows::risk_key_is_set` and re-pin `REFUSING_RISK_KEYS` — \
         an unread refusing ceiling reads as permanently missing, which refuses every live mount"
    );
    assert!(!declared.is_empty(), "the derivation must not silently answer nothing");
}

/// An absent run profile is every key missing — the same verdict
/// `vike_tradehub_core::require_live_risk_budget` gives when `AdapterEnv::risk_profile` is `None`.
#[test]
fn an_absent_run_profile_is_every_refusing_key_missing() {
    assert_eq!(live_risk_budget_missing(None), REFUSING_RISK_KEYS.to_vec());
    let rp = run(PROD2_SHAPED_RUN_PROFILE);
    assert!(live_risk_budget_missing(Some(&rp.risk)).is_empty(), "the fixture arms both caps");
}

/// A run profile states no tier (decision 0156 item 7), so one carrying the venue-owned grid
/// fields is NOT refused at resolution any more (`LiveRefusal::NotLiveMode` went with `mode`): the
/// live arm hands its `[risk]` on whole, and each `demo`/`live` account's mount refuses those
/// fields at its own merge (`crates/vike-tradehub-core/src/budget_tests.rs`'s
/// `a_demo_or_live_start_refuses_every_venue_owned_profile_field`).
#[test]
fn a_run_profile_carrying_the_instrument_grid_is_not_refused_at_resolution() {
    let rp = run("[risk]\ntick_size = 0.1\n\
         order_value_max = 100.0\nposition_value_max = 1000.0\n");
    let profile = daemon(PROD2_SHAPED_DAEMON_PROFILE);
    assert_matches!(
        resolve_arming(true, Some(&rp), &profile),
        ArmingOutcome::Live { .. },
        "a profile with both caps arms, whatever else its [risk] carries"
    );
}

/// `recorder` PARSES since 2026-09-16, and **this crate still must not load one as a daemon
/// profile.**
///
/// ⚠ This test used to be the other way round — it asserted that `ProfileKind::parse("recorder")`
/// was a NAMED refusal citing 0057's NO. The owner overruled that NO, so the word is readable now;
/// what this file is really protecting is not the word but the ROUTE: a recorder profile is the
/// DATA daemon's subscription list, and `rows_to_daemon_profile` here must never be handed one and
/// quietly build a mount set out of it. The kind is the discriminator that keeps those apart, so
/// the assertion moves from "the word is refused" to "the word is a DIFFERENT kind from this
/// crate's".
#[test]
fn a_recorder_profile_kind_is_not_a_daemon_profile() {
    let kind = ProfileKind::parse("recorder").expect("the owner overruled 0057's NO on 2026-09-16");
    assert_eq!(kind, ProfileKind::Recorder);
    assert_ne!(
        kind,
        ProfileKind::Daemon,
        "a recorder profile is the DATA daemon's subscription list — loading one as a mount set \
         would be this crate building a live mount out of a document that names venue FEEDS"
    );
    // …and a word neither side knows is still a NAMED refusal rather than a silent drop.
    let e = ProfileKind::parse("sweeper").expect_err("an unknown kind must not read as anything");
    assert!(e.to_string().contains("sweeper"), "names the word it could not read: {e}");
}

// ---------------------------------------------------------------------------------------------
// The mount names its class — 0061 phase 5
// ---------------------------------------------------------------------------------------------

/// ⚠ **THE CROSS-CRATE PIN: the Rust enum and the SQL `CHECK` cannot drift, and this is where that
/// is proved.**
///
/// It is proved by DERIVATION rather than by comparing two lists. `vike_secrets`' `profile_ddl`
/// spells NO asset-class word and renders the `CHECK` from the list it is handed;
/// `vike_tradehub::profile_rows::mount_asset_class_vocabulary` is the one production site that
/// hands one over, and it hands over `AssetClass::SQL_WORDS` — which the `asset_classes!` macro
/// expands from the enum's single declaration.
///
/// ⚠ **This doc gave TWO reasons for that shape and BOTH are now false.** It argued first from
/// LAYERS (leaf at 15, taxonomy at 20), then — when the taxonomy moved to `vike-model` at rank 10
/// — from a floor: *"`vike_secrets` declares NO `vike-*` dependency at all … it is the
/// zero-dependency floor, not the layering, that keeps the parameter shape necessary."* Tier 15's
/// rule is *nothing above rank 10* (`crates/vike-ops/tests/architecture/layer_gate/tiers.rs`'s
/// `every_tier_15_crate_names_nothing_above_the_vocabulary`), so rank 10 was always inside it, and
/// `docs/decisions/0072-vike-secrets-takes-one-vike-edge-and-is-not-split.md` (accepted
/// 2026-09-20) declared the dependency. The floor reason also named a gate it said held it — *"by
/// design and by `crates/vike-boot/tests/dependency_floor.rs`"* — and that gate asserts no such
/// thing: it pins an exact `VIKE_CLOSURE` that lists `vike-model` and `vike-secrets` side by side,
/// plus an `EXTERNAL_FLOOR` over non-`vike` crates. A correction that reaches for the next-nearest
/// absolute is how a falsehood survives its own fix. Nothing makes the parameter NECESSARY; it was
/// ruled to stay on 2026-09-26 as a design seam, and `vike_secrets::profile_store::profile_ddl`'s
/// doc is the authority for that ruling.
///
/// ⚠ **That also retires the reason this test gave for LIVING here.** *"This crate is the only one
/// in the workspace that can see BOTH"* stopped being true with the same edge — `vike-secrets`
/// sees both now. The pin stays where it is because it is the one place that can see the
/// production SUPPLIER and the enum together, which is the drift this actually catches: what it
/// fails on is somebody re-introducing a hand-written list, and the supplier is what a hand list
/// would displace. Adding a variant still changes the rendered schema with no edit in
/// either place. (Contrast `crates/vike-bridge-core/tests/settings_dir_spellings.rs`, whose
/// can-see-both reason 0072 retired outright and which now pins that there is only ONE copy.)
#[test]
fn mount_asset_class_vocabulary_is_the_enums_own() {
    use vike_model::AssetClass;
    assert_eq!(
        vike_tradehub::profile_rows::mount_asset_class_vocabulary(),
        AssetClass::SQL_WORDS,
        "the vocabulary handed to the schema must BE the enum's, not a copy of it"
    );

    // ...and the rendered CHECK carries exactly those words — every variant present, and nothing
    // that is not a variant.
    let ddl = vike_secrets::profile_store::profile_ddl(
        vike_tradehub::profile_rows::mount_asset_class_vocabulary(),
    )
    .expect("the enum's own words must render");
    for class in AssetClass::ALL {
        assert!(
            ddl.contains(&format!("'{}'", class.sql_word())),
            "{:?} is a variant and is missing from the schema's CHECK",
            class
        );
    }
    let clause = ddl
        .split("CHECK (asset_class IN (")
        .nth(1)
        .and_then(|s| s.split("))").next())
        .expect("the CHECK clause must be in the rendered schema");
    assert_eq!(
        clause.split(", ").count(),
        AssetClass::ALL.len(),
        "the CHECK carries a different number of words than the enum has variants: {clause}"
    );
}

/// **A mount that does not name its product is REFUSED, and nothing is stored.** 0061 phase 5's
/// *required, not nullable*: the TOML key stays optional so a profile written before it existed
/// keeps PARSING, and the bill comes due here, once, at the migration.
#[test]
fn a_mount_that_declares_no_asset_class_cannot_become_a_row() {
    let profile =
        daemon(&format!("venue = \"bybit\"\nsymbol = \"BTCUSDT\"\ninterval = \"1m\"\n{FILE}"));
    let e = daemon_profile_to_rows("unclassed", &profile)
        .expect_err("a mount ROW must say which product it trades");
    assert!(e.contains("asset_class"), "names the key: {e}");
    assert!(e.contains("bybit") && e.contains("BTCUSDT"), "names the mount: {e}");
    assert!(e.contains("CryptoPerp"), "shows the operator a word to type: {e}");
    assert!(e.contains("0061"), "cites the record that decided it: {e}");
}

/// A word outside the vocabulary is refused BY NAME at the profile seam, before anything is written
/// — so the operator is told which key is wrong rather than being handed a SQL constraint error.
#[test]
fn an_unknown_asset_class_word_is_refused_by_name() {
    let profile =
        daemon(&format!("venue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"perp\"\n{FILE}"));
    let e = daemon_profile_to_rows("typo", &profile).expect_err("`perp` is not a vike asset class");
    assert!(e.contains("\"perp\""), "names the offending word: {e}");
    assert!(e.contains("CryptoPerp"), "names the word that was meant: {e}");
}

/// **The class survives the whole round trip** — TOML → rows → the rendered document → the REAL
/// parser. The rendered `asset_class` line is unconditional, so a row can never come back as a
/// profile that no longer says what it trades.
#[test]
fn the_asset_class_survives_the_row_round_trip() {
    let original = daemon(&format!(
        "[[mounts]]\nvenue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoPerp\"\n{ROW_FILE}\n\
         [[mounts]]\nvenue = \"deribit\"\nsymbol = \"BTC-27JUN25-60000-C\"\n\
         asset_class = \"Option\"\n{ROW_FILE}"
    ));
    let stored = daemon_profile_to_rows("rt", &original).expect("lowers");
    assert_eq!(stored.mounts[0].asset_class, "CryptoPerp");
    assert_eq!(stored.mounts[1].asset_class, "Option");

    let back = rows_to_daemon_profile(&stored).expect("reloads through the real parser");
    let words: Vec<Option<String>> =
        back.mount_rows().iter().map(|m| m.asset_class.clone()).collect();
    assert_eq!(
        words,
        vec![Some("CryptoPerp".to_string()), Some("Option".to_string())],
        "the rendered document must carry the class back, or the round trip loses it"
    );
}

/// **A mount's own leverage cap survives the round trip** in both spellings — TOML → rows → the
/// rendered document → the REAL parser — and a mount stating none stays without one.
#[test]
fn the_mount_leverage_cap_survives_the_row_round_trip() {
    let single = daemon(&format!(
        "venue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoPerp\"\nmax_leverage = 3.0\n{FILE}"
    ));
    let stored = daemon_profile_to_rows("one", &single).expect("lowers");
    assert_eq!(stored.mounts[0].max_leverage, Some(3.0));
    let back = rows_to_daemon_profile(&stored).expect("reloads through the real parser");
    assert_eq!(back.max_leverage, Some(3.0));

    let multi = daemon(&format!(
        "[[mounts]]\nvenue = \"bybit\"\nsymbol = \"BTCUSDT\"\nasset_class = \"CryptoPerp\"\n\
         max_leverage = 2.5\n{ROW_FILE}\n\
         [[mounts]]\nvenue = \"bybit\"\nsymbol = \"ETHUSDT\"\nasset_class = \"CryptoPerp\"\n{ROW_FILE}"
    ));
    let stored = daemon_profile_to_rows("two", &multi).expect("lowers");
    assert_eq!((stored.mounts[0].max_leverage, stored.mounts[1].max_leverage), (Some(2.5), None));
    let back = rows_to_daemon_profile(&stored).expect("reloads through the real parser");
    let caps: Vec<Option<f64>> = back.mount_rows().iter().map(|m| m.max_leverage).collect();
    assert_eq!(caps, vec![Some(2.5), None]);
}

/// Every word the enum has is one a profile can actually declare — the two ends of the seam agree
/// about the vocabulary, not just about its length.
#[test]
fn every_asset_class_variant_is_declarable_in_a_profile() {
    for class in vike_model::AssetClass::ALL {
        let text = format!(
            "venue = \"bybit\"\nsymbol = \"X\"\nasset_class = \"{}\"\n{FILE}",
            class.sql_word()
        );
        let profile = daemon(&text);
        let stored = daemon_profile_to_rows("v", &profile)
            .unwrap_or_else(|e| panic!("{:?} must be declarable: {e}", class));
        assert_eq!(stored.mounts[0].asset_class, class.sql_word());
    }
}
