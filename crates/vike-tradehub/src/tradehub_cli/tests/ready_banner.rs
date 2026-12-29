//! The ready banner (`ready_mode_line`): the one authority on paper-vs-live.

use super::*;

// ---------------------------------------------------------------------------------------------
// The ready banner (`ready_mode_line`) — the string `docs/ops/tradehub-the CI box.md` and
// `deploy/vike-tradehub.service` both call the ONE authority on paper-vs-live.
// ---------------------------------------------------------------------------------------------

/// A `live_venues` ARMING RECORD, spelled the way `vike_tradehub_core::assemble_runtime` hands one over.
fn armed(
    venues: &[&str],
) -> std::collections::HashSet<vike_model::accounts::account_keys::AccountRef> {
    venues.iter().map(|v| vike_execution::testing::account_key(v)).collect()
}

/// A store that ANSWERED — the arm an ABSENT store also lands in, so every assertion below
/// that uses it is asserting the banner an unconfigured box prints.
fn readable() -> vike_secrets::credentials::StoreHealth {
    vike_secrets::credentials::StoreHealth::Readable
}

/// A store that EXISTS and would not OPEN, carrying `StoreReadError`'s own Display the way
/// `vike_secrets::CredentialRead::unreadable` hands one over.
fn unreadable() -> vike_secrets::credentials::StoreHealth {
    vike_secrets::credentials::StoreHealth::Unreadable(
        "credential store /x/settings/db/vike.db could not be read: a writer of the settings \
             database was killed mid-write"
            .to_string(),
    )
}

/// **THE DEFECT, reproduced from the measurement that found it.**
///
/// The record below is verbatim what the CI box's shipped daemon logged on one startup, and the
/// banner it printed two lines later was `LIVE (venue=bybit)` — the single venue its profile
/// mounted. Nine venues held live authenticated exec sessions and the operator's one authority
/// on paper-vs-live named one of them.
///
/// The expectation is written out LONGHAND rather than derived from the input, so the test
/// cannot agree with a renderer that has the same bug (the declaration-pinning failure this
/// repo has been bitten by three times).
#[test]
fn the_banner_names_every_armed_venue_not_the_one_the_profile_mounts() {
    let record = armed(&[
        "hyperliquid",
        "deribit",
        "okx",
        "bybit",
        "alpaca",
        "aster",
        "binance",
        "ig",
        "oanda",
    ]);
    assert_eq!(
        ready_mode_line(true, &record, &readable()),
        "LIVE (venue=alpaca+aster+binance+bybit+deribit+hyperliquid+ig+oanda+okx)"
    );
    // ...and the shape the defect actually printed is now impossible from this record. Spelled
    // separately because a renderer that named only the FIRST armed venue would satisfy no
    // equality above but would still be the same class of lie.
    assert_ne!(ready_mode_line(true, &record, &readable()), "LIVE (venue=bybit)");
}

/// Sorted, so an operator diffing two startups of ONE binary never sees a reordering and reads
/// it as a change: `HashSet` iteration order is not a function of the contents alone.
///
/// Two records built by inserting the same venues in OPPOSITE orders must render identically —
/// and must render in the order written here, which is neither insertion order.
#[test]
fn the_banner_sorts_the_arming_record_rather_than_iterating_it() {
    let forwards = armed(&["okx", "binance", "aster"]);
    let backwards = armed(&["aster", "binance", "okx"]);
    assert_eq!(ready_mode_line(true, &forwards, &readable()), "LIVE (venue=aster+binance+okx)");
    assert_eq!(
        ready_mode_line(true, &forwards, &readable()),
        ready_mode_line(true, &backwards, &readable())
    );
}

/// The LIVE GATE ON with NOTHING ARMED — the empty-credential-store shape every
/// `venue_feed_splice_smoke` case runs the shipped binary in, and the shape a fresh deployment
/// has before its first key is added.
///
/// It must name the sentinel, and it must NOT collapse to `PAPER`: the gate being on is an
/// operator-visible fact independent of what armed (live feeds, real prices, the B11
/// live-account locks held, and one credential appearing arms real exec on the next start).
#[test]
fn an_armed_gate_with_nothing_armed_reads_none_and_not_paper() {
    let mode = ready_mode_line(true, &armed(&[]), &readable());
    assert_eq!(mode, "LIVE (venue=none)");
    assert_ne!(mode, "PAPER", "the live gate is ON — collapsing to PAPER would hide the arm");
    // Not a truncated `LIVE (venue=)`, which reads as a broken line rather than a statement.
    assert!(!mode.ends_with("venue=)"), "the empty set must render a WORD: {mode}");
}

/// The PAPER arm is byte-identical to the pre-fix daemon — the string, and nothing else.
///
/// Asserted against a NON-EMPTY record too: a paper mount builds no live client by any path, so
/// this pairing cannot occur, and the test exists to pin that the renderer answers from the GATE
/// on that arm rather than falling through to the venue rendering if it ever did.
#[test]
fn the_paper_arm_is_untouched() {
    assert_eq!(ready_mode_line(false, &armed(&[]), &readable()), "PAPER");
    assert_eq!(ready_mode_line(false, &armed(&["binance", "bybit"]), &readable()), "PAPER");
}

/// ⚠ **THE BUG, as a string comparison.** A box whose credential store exists and will not open
/// arms nothing, so the arming record is EMPTY — identical to a correctly-unarmed box's. Under
/// the pre-fix renderer both printed `LIVE (venue=none)`, and that was the whole of the
/// operator's ability to tell a live daemon that lost its keys from one that never had any.
///
/// Asserted as an INEQUALITY against the correctly-unarmed line rather than only as an equality
/// against the new one: an equality alone would still pass on a renderer that appended
/// something to BOTH arms, which would restore the indistinguishability it is meant to remove.
#[test]
fn an_unreadable_store_is_not_the_same_banner_as_a_correctly_unarmed_box() {
    let unarmed = ready_mode_line(true, &armed(&[]), &readable());
    let broken = ready_mode_line(true, &armed(&[]), &unreadable());
    assert_eq!(unarmed, "LIVE (venue=none)", "the correctly-unarmed box's banner is unchanged");
    assert_ne!(
        broken, unarmed,
        "a store that EXISTS and will not open printed the same banner as a box with no store \
             — which is the defect: every venue is on paper for a reason nobody can see"
    );
    assert_eq!(broken, "CREDENTIAL STORE UNREADABLE — LIVE (venue=none)");
}

/// The prefix is a PREFIX: the paper-vs-live half survives verbatim in both arms, so every
/// existing `grep PAPER` / `grep LIVE` and every runbook keeps answering.
#[test]
fn the_fault_is_announced_without_taking_the_paper_vs_live_answer_away() {
    let live = ready_mode_line(true, &armed(&["binance"]), &unreadable());
    let paper = ready_mode_line(false, &armed(&[]), &unreadable());
    assert!(live.starts_with(STORE_UNREADABLE_BANNER), "{live}");
    assert!(paper.starts_with(STORE_UNREADABLE_BANNER), "{paper}");
    assert!(live.ends_with("LIVE (venue=binance)"), "the live half must survive: {live}");
    assert!(paper.ends_with("PAPER"), "the paper half must survive: {paper}");
}

/// ⚠ **An ABSENT store is BYTE-IDENTICAL to before this parameter existed**, and that is a
/// requirement rather than a side effect: no store on the box is the ordinary unconfigured
/// state, the empty map it produces is a real measurement, and `StoreHealth::Readable` is the
/// arm it lands in. A daemon on a fresh box must print exactly what it printed yesterday.
#[test]
fn a_box_with_no_store_at_all_prints_exactly_what_it_always_did() {
    assert_eq!(ready_mode_line(false, &armed(&[]), &readable()), "PAPER");
    assert_eq!(ready_mode_line(true, &armed(&[]), &readable()), "LIVE (venue=none)");
    assert_eq!(
        ready_mode_line(true, &armed(&["okx", "bybit"]), &readable()),
        "LIVE (venue=bybit+okx)"
    );
}

/// The empty-set sentinel sits in a field whose every other value is a venue id, so it must not
/// be capable of being one.
///
/// `vike_model::VENUES` is DERIVED from the `crates/bridges/*` tree (its own roster test walks
/// the directory), so a future bridge crate named `none` reddens here rather than silently
/// making the banner ambiguous between "nothing armed" and "the `none` venue armed".
#[test]
fn banner_sentinel_is_not_a_venue_id() {
    assert!(
        !vike_model::VENUES.contains(&NO_VENUE_ARMED),
        "`{NO_VENUE_ARMED}` is now a venue id — the ready banner's empty-set sentinel must be \
             renamed to something the roster cannot contain"
    );
}

/// A seed per mount, venue-addressed the way `run` builds them.
fn seeds(venues: &[&str]) -> Vec<MountViewWireSeed> {
    venues
        .iter()
        .map(|v| MountViewWireSeed {
            strategy: "buy_hold".to_string(),
            params: format!("venue={v} symbol=X interval=1m :: size=1"),
            venue: (*v).to_string(),
            account: vike_model::accounts::account_keys::AccountLabel::Default,
            asset_class: Some("CryptoPerp".to_string()),
            mount_id: format!("{v}__X__1m"),
            order_client_id_code: None,
        })
        .collect()
}

/// A seed for ONE mount of `venue` on the labelled account `label`.
fn labelled_seed(venue: &str, label: &str) -> MountViewWireSeed {
    MountViewWireSeed {
        account: vike_model::accounts::account_keys::AccountLabel::parse(label)
            .expect("a legal label"),
        ..seeds(&[venue]).remove(0)
    }
}

/// **A mount of a LABELLED account reads `live` off ITS route key** (decision 0172). `armed` holds
/// route keys — `bybit#DEMO`, not `bybit` — so asking for the bare venue read `live: false` for a
/// mount that really traded the demo venue, and a client drew it as PAPER. The mirror case holds
/// too: the DEFAULT bybit account armed, but this mount trades a labelled account that did not.
#[test]
fn a_labelled_accounts_mount_row_is_live_when_its_own_route_key_armed() {
    // The armed set is spelled through the one renderer, not as a literal the test would also have
    // to get right.
    let key = |label: &str| {
        let label =
            vike_model::accounts::account_keys::AccountLabel::parse(label).expect("a legal label");
        vike_model::accounts::account_keys::route_key_of("bybit", &label)
    };
    let live = wire_mount_rows(vec![labelled_seed("bybit", "DEMO")], &armed(&[&key("DEMO")]));
    assert!(live[0].live, "bybit#DEMO armed, and this mount trades it: {live:?}");
    assert_eq!(
        live[0].route_key,
        Some(key("DEMO").as_str().into()),
        "the row names the account it asked about"
    );

    let others =
        wire_mount_rows(vec![labelled_seed("bybit", "DEMO")], &armed(&["bybit", &key("LIVE")]));
    assert!(!others[0].live, "only the default and LIVE accounts armed: {others:?}");

    let paper = wire_mount_rows(vec![labelled_seed("bybit", "DEMO")], &armed(&[]));
    assert!(!paper[0].live, "a mount whose account really is paper still reads paper");
}

/// **A boot row carries the id the core publishes its mount under**, in both profile shapes (a single mount derives it,
/// a `[[mounts]]` row names it), read off a real core: with another spelling the row would read as an unmounted mount,
/// and the mount itself as a runtime one with no record.
#[test]
fn a_boot_row_carries_the_id_the_core_publishes_its_mount_under() {
    let single = r#"
venue = "sim"
symbol = "ROW_TOK"
interval = "1m"

[strategy]
file = "buy_hold.rhai"
"#;
    let multi = r#"
[[mounts]]
venue = "sim"
symbol = "ROW/TOK"
interval = "1m"

[mounts.strategy]
file = "buy_hold.rhai"
"#;
    let files = crate::test_strategy_files::standard();
    for (body, is_multi) in [(single, false), (multi, true)] {
        let profile = crate::config::ProfileDaemon::from_toml_str(body).expect("a valid profile");
        let mut resolved = resolve_mounts(&profile, is_multi, Some(files.path()), false)
            .expect("the row resolves");
        let seeds = wire_mount_seeds_for(&resolved, is_multi, "buy_hold", "qty=1");
        let rows = wire_mount_rows(seeds, &armed(&[]));
        let m = resolved.remove(0);
        let halt = tempfile::tempdir().expect("a sentinel directory");
        let opts = vike_tradehub_core::StrategyCorePaperConfig {
            halt: vike_tradehub_core::StrategyCorePaperHalt::Pinned(halt.path().join("HALT")),
            ..Default::default()
        };
        let mount = vike_tradehub_core::build_paper_strategy_core_with(m.into_build(), opts);
        // A core publishes nothing until something folds.
        mount.handle.send_command(vike_execution::Command::SetTradingState(
            vike_model::TradingState::Active,
        ));
        assert!(
            vike_log::poll::wait_until(std::time::Duration::from_secs(10), || {
                mount.handle.snapshot().sequence > 0
            }),
            "the core publishes after a fold"
        );
        let published = mount.handle.snapshot();
        let view = published
            .mounts
            .iter()
            .find(|v| v.kind == vike_execution::MountViewKind::Mount)
            .expect("the boot mount is published");
        assert_eq!(rows[0].mount_id, Some(view.mount_id), "is_multi: {is_multi}");
        mount.handle.shutdown_and_join();
    }
}

/// **A boot mount journals the strategy file it runs** (2b's J30): the file the profile names and the sha256
/// of the bytes the resolve read reach the core's journal once, as the mount opens, under the id the core keys
/// it by, and the exit `Snapshot` carries them on the mount's own row.
#[test]
fn a_boot_mount_journals_the_strategy_file_it_read() {
    let body = r#"
venue = "sim"
symbol = "ROW_TOK"
interval = "1m"

[strategy]
file = "buy_hold.rhai"
"#;
    let files = crate::test_strategy_files::standard();
    let profile = crate::config::ProfileDaemon::from_toml_str(body).expect("a valid profile");
    let m = resolve_mounts(&profile, false, Some(files.path()), false)
        .expect("the row resolves")
        .remove(0);
    let bytes = std::fs::read(files.path().join("buy_hold.rhai")).expect("the file");
    let want = vike_journal::JournalStrategyFile {
        path: "buy_hold.rhai".into(),
        sha256: vike_hub_protocol::hash::sha256_hex(&bytes),
        sdk: None,
    };
    assert_eq!(m.spec.strategy_file.as_ref(), Some(&want), "the resolve names what it read");

    let halt = tempfile::tempdir().expect("a sentinel directory");
    let journal = tempfile::tempdir().expect("a journal directory");
    let opts = vike_tradehub_core::StrategyCorePaperConfig {
        halt: vike_tradehub_core::StrategyCorePaperHalt::Pinned(halt.path().join("HALT")),
        journal: Some(vike_core::JournalConfig::at(journal.path().to_path_buf())),
        ..Default::default()
    };
    let mount = vike_tradehub_core::build_paper_strategy_core_with(m.into_build(), opts);
    mount.handle.shutdown_and_join();

    let id = vike_model::mount_id_with(None, "sim", "ROW_TOK", "1m");
    let records = vike_journal::Journal::read_all(
        journal.path(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the journal reads");
    let opened: Vec<_> = records
        .iter()
        .filter_map(|r| match r {
            vike_journal::JournalRecord::StrategyFileMounted {
                mount_id, strategy_file, ..
            } => Some((mount_id.name().to_owned(), strategy_file.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(opened, [(id.clone(), want.clone())], "once, as the mount opened");
    let last_rows = records.iter().rev().find_map(|r| match r {
        vike_journal::JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
            Some(mount_attribute)
        }
        _ => None,
    });
    let own = last_rows.and_then(|rows| rows.iter().find(|row| row.mount_id.name() == id));
    assert_eq!(
        own.and_then(|row| row.strategy_file.as_ref()),
        Some(&want),
        "the exit Snapshot carries it"
    );
}

/// The `StrategyStatus` row's `live` is a PER-VENUE fact, and the two ways it used to
/// over-claim are both asserted here rather than described.
///
/// One armed venue and two unarmed mounts in one daemon: the row set must SPLIT. Under the old
/// `live: flags.tradehub_live` all three read `true`, which is a claim that three mounts place
/// real orders when one does.
#[test]
fn a_mount_row_is_live_only_when_its_own_venue_armed() {
    let rows = wire_mount_rows(seeds(&["bybit", "okx", "oanda"]), &armed(&["bybit"]));
    let by_venue: Vec<bool> = rows.iter().map(|r| r.live).collect();
    assert_eq!(
        by_venue,
        vec![true, false, false],
        "only the armed venue's mount trades live; rows: {rows:?}"
    );
}

/// The `data_only = true` mount — the case the profile loader guarantees is REACHABLE, because
/// it refuses that key unless the live gate is on.
///
/// `withhold_data_only_credentials` takes the venue's credentials before `assemble_runtime`, so the venue never
/// enters the arming record even though its FEED is credentialed and live. The row must read
/// paper: its orders go to the paper book.
#[test]
fn a_data_only_mounts_row_reads_paper_even_though_its_feed_is_credentialed() {
    let rows = wire_mount_rows(seeds(&["oanda"]), &armed(&[]));
    assert!(!rows[0].live, "a withheld venue runs paper exec, and the row must say so");
    // ...and the row is otherwise untouched — this fix changes ONE field.
    assert_eq!(rows[0].strategy, "buy_hold");
    assert_eq!(rows[0].params, "venue=oanda symbol=X interval=1m :: size=1");
}

/// A PAPER daemon hands over an empty record, so every row reads paper — byte-identical to the
/// pre-fix answer on that arm, where `flags.tradehub_live` was `false` for the same rows.
#[test]
fn every_row_of_a_paper_daemon_reads_paper() {
    let rows = wire_mount_rows(seeds(&["bybit", "oanda"]), &armed(&[]));
    assert!(rows.iter().all(|r| !r.live), "rows: {rows:?}");
}

/// **A mount that starts HALTED on an account that does not run leads the banner** (the step-2b review's S5): the node
/// no longer exits for it (decision 0305's ruling 3), so the one line an operator greps must not read green. The count,
/// each account once, the paper-vs-live grammar verbatim at the end; a node whose every mount's account runs prints
/// what it always did.
#[test]
fn the_banner_leads_with_the_mounts_halted_on_accounts_that_do_not_run() {
    let rows = wire_mount_rows(
        vec![
            seeds(&["bybit"]).remove(0),
            labelled_seed("bybit", "ALT"),
            seeds(&["oanda"]).remove(0),
            MountViewWireSeed { mount_id: "second".to_string(), ..seeds(&["bybit"]).remove(0) },
        ],
        &armed(&["oanda"]),
    );
    let down = |venue: &str, label: &str| {
        vike_tradehub_core::ArmingNotRunning {
            venue: venue.to_string(),
            account: vike_model::accounts::account_keys::AccountLabel::parse(label)
                .unwrap_or_default(),
            tier: Some(vike_model::AccountTier::Demo),
            block: vike_model::ArmingBlock::NoCredentials,
        }
        .view()
    };
    let not_running = [down("bybit", ""), down("bybit", "ALT"), down("fxcm", "")];
    assert_eq!(
        halted_mounts_mode("LIVE (venue=oanda)".to_string(), &rows, &not_running),
        "3 STRATEGY MOUNT(S) HALTED: account not running (bybit, bybit#ALT) — LIVE (venue=oanda)"
    );
    assert_eq!(
        halted_mounts_mode("LIVE (venue=oanda)".to_string(), &rows, &[]),
        "LIVE (venue=oanda)",
        "every mount's account runs: unchanged"
    );
}
