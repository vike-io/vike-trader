//! Each journaled engine back onto its own engine: route keys, skips, limits, trading state.

use super::*;

/// A two-account core (`sim` and `sim#ALT`) assembled over `restored`.
fn two_accounts(restored: Vec<vike_execution::EngineSnapshot>) -> Core {
    core_of(
        engine("sim"),
        vec![(1_000.0, engine("sim#ALT"))],
        CoreConfig { seed_cash: 1_000.0, restored_engines: restored, ..CoreConfig::default() },
    )
}

/// **Each journaled engine goes back onto the engine with ITS route key** — positions and fill
/// dedup together — whatever order the snapshots come in.
#[test]
fn a_multi_engine_journal_restores_each_engine_by_route_key() {
    let core = two_accounts(vec![
        journaled("sim#ALT", -2.0, TradingState::Active),
        journaled("sim", 3.0, TradingState::Active),
    ]);
    assert_eq!(
        core.hot.engine.position_size(vike_model::events::PositionSide::Both),
        3.0,
        "the default account's position"
    );
    assert_eq!(
        core.hot.extra_engines[0].1.position_size(vike_model::events::PositionSide::Both),
        -2.0,
        "ALT's, not the default's"
    );
    assert!(core.hot.engine.seen_trade_ids().any(|t| t == "t-sim"), "with its own dedup");
    assert!(core.hot.extra_engines[0].1.seen_trade_ids().any(|t| t == "t-sim#ALT"));
    assert!(put_back(&core, 2, 2), "recent {:?}", core.cold.recent_notes);
}

/// **Two journaled engines of one venue without a route key (a v16 `Snapshot`) restore NEITHER**: which
/// is which is unknowable, and a guess books one account's position onto the other.
#[test]
fn a_snapshot_without_route_keys_on_a_two_account_venue_restores_neither_engine() {
    // Both snapshots read back `route_key: None`, the shape every pre-v17 `Snapshot` has.
    let mut a = journaled("sim", 3.0, TradingState::Active);
    let mut b = journaled("sim#ALT", -2.0, TradingState::Active);
    a.route_key = None;
    b.route_key = None;
    let core = two_accounts(vec![a, b]);
    assert_eq!(core.hot.engine.position_size(vike_model::events::PositionSide::Both), 0.0);
    assert_eq!(
        core.hot.extra_engines[0].1.position_size(vike_model::events::PositionSide::Both),
        0.0
    );
    let shared = NoteCoreRestoreSkip::SharedKey { key: "sim".into(), carriers: 2 }.error_code();
    assert!(skips(&core).contains(&shared), "{:?}", skips(&core));
    assert!(put_back(&core, 0, 2));
}

/// **A journaled engine no engine of this core matches is skipped and said**, and the rest apply.
#[test]
fn an_unmatched_snapshot_is_skipped_and_the_others_apply() {
    let core = two_accounts(vec![
        journaled("sim", 1.0, TradingState::Active),
        journaled("sim#GONE", 5.0, TradingState::Active),
    ]);
    assert_eq!(core.hot.engine.position_size(vike_model::events::PositionSide::Both), 1.0);
    assert_eq!(
        core.hot.extra_engines[0].1.position_size(vike_model::events::PositionSide::Both),
        0.0,
        "ALT had no snapshot"
    );
    assert!(skips(&core).iter().any(|why| param(why, "key") == "sim#GONE"), "{:?}", skips(&core));
}

/// **A stopped engine's TOMBSTONE is skipped at INFO, a key nobody carries stays a WARN while its
/// book was flat.** `CoreThread::write_snap` journals a stopped primary as `<route_key>#stopped` once
/// a newer engine of its account replaced it, so the first boot after an `account.active` off/on
/// cycle skips that snapshot by design. Both skips keep their ring note; only the tombstone's drops a
/// level (the tombstone below holds a position and is still INFO: it is expected, not a loss).
#[traced_test]
#[test]
fn a_stopped_engines_tombstone_is_skipped_at_info_and_an_unknown_key_at_warn() {
    let tombstone = format!("sim{}", vike_execution::RETIRED_ROUTE_KEY_SUFFIX);
    let core = two_accounts(vec![
        journaled("sim", 1.0, TradingState::Active),
        journaled(&tombstone, 5.0, TradingState::Active),
        journaled("sim#GONE", 0.0, TradingState::Active),
    ]);
    assert_eq!(core.hot.engine.position_size(vike_model::events::PositionSide::Both), 1.0);
    for key in [tombstone.as_str(), "sim#GONE"] {
        let why = NoteCoreRestoreSkip::NoEngine { key: key.to_string() }.error_code();
        assert!(skips(&core).contains(&why), "{key} left no ring note: {:?}", skips(&core));
    }
    logs_assert(|lines: &[&str]| {
        let line_of = |needle: &str| {
            lines
                .iter()
                .find(|l| l.contains(needle))
                .copied()
                .ok_or_else(|| format!("no log line carries {needle:?}"))
        };
        let tomb = line_of("RESTORE ENGINE SKIPPED sim#stopped")?;
        if !tomb.contains("INFO") || tomb.contains("WARN") || tomb.contains("ERROR") {
            return Err(format!("the tombstone's skip is not an INFO line: {tomb}"));
        }
        let unknown = line_of("RESTORE ENGINE SKIPPED sim#GONE")?;
        if !unknown.contains("WARN") || unknown.contains("INFO") || unknown.contains("ERROR") {
            return Err(format!("a flat unknown key's skip is not a WARN line: {unknown}"));
        }
        Ok(())
    });
}

/// `core_of` over a default `sim` engine told it trades EUR (the FXCM account-9 relabel: its journal
/// says `USDT`) and one snapshot of that account that carries no route key.
fn relabelled_account(mut snap: vike_execution::EngineSnapshot) -> Core {
    let mut e = engine("sim");
    e.quote_asset = vike_model::Asset::from_word("EUR").expect("an asset");
    snap.route_key = None;
    core_of(e, Vec::new(), CoreConfig { restored_engines: vec![snap], ..CoreConfig::default() })
}

/// **A skipped snapshot keeps the journaled trading state and says what it dropped** (R-RESTART 1b.4).
/// The account-9 case: the journal says `USDT`, the relabelled engine says `EUR` and the snapshot has
/// no route key, so the book is skipped. A HALTED account used to come up ACTIVE, silently; it now
/// comes up halted (the rule of a tier refusal), and a skip that left an open position out of the
/// book is an ERROR naming it, where a skip that lost nothing stays a WARN.
#[traced_test]
#[test]
fn a_market_mismatch_skip_keeps_the_halt_and_names_the_dropped_position() {
    let core = relabelled_account(journaled("sim", 3.0, TradingState::Halted));
    assert_eq!(short(&core), 0.0, "the book itself is not restored");
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "but the halt is carried");
    let other_market = word_id(NoteCoreRestoreSkipId::OtherMarket.word());
    assert!(skips(&core).iter().any(|why| why.id == other_market && param(why, "key") == "sim"));
    assert!(
        dropped(&core).contains(&held_book("1", &["BTCUSDT +3 @ 100"])),
        "{:?}",
        dropped(&core)
    );
    let carried = said_note(&core, NoteCoreRestoreId::TradingStateCarried.word());
    let state = |code: &vike_errors::ErrorCode| params_of(code, &["key", "restored"]);
    assert!(carried.iter().map(state).any(|s| s == ["sim", "Halted"]), "{carried:?}");
    logs_assert(|lines: &[&str]| {
        let skip = lines
            .iter()
            .find(|l| l.contains("RESTORE ENGINE SKIPPED sim:"))
            .ok_or_else(|| "the skip left no log line".to_string())?;
        if skip.contains("ERROR") && !skip.contains("WARN") {
            Ok(())
        } else {
            Err(format!("a skip that dropped a position is not an ERROR line: {skip}"))
        }
    });

    // A flat book, journaled Reducing: the latch is carried and the skip stays a WARN.
    let core = relabelled_account(journaled("sim", 0.0, TradingState::Reducing));
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing);
    let named = said_notes(
        &core,
        &[NoteCoreRestoreId::EngineSkippedHeld.word(), NoteCoreRestoreId::TierRefused.word()],
    );
    assert!(named.is_empty(), "a flat book names no position: {named:?}");
    // A journaled Active leaves the engine as it is.
    let core = relabelled_account(journaled("sim", 3.0, TradingState::Active));
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);
}

/// The same hole in the other skip branches that have an engine to give the state to: a snapshot
/// of ANOTHER VENUE under this engine's key, and several snapshots under one key (a v16 `Snapshot`),
/// where the engine ends at the STRICTEST of them because which one is its own is unknowable.
#[traced_test]
#[test]
fn the_other_skips_that_have_an_owner_keep_the_strictest_halt_too() {
    let mut other_venue = journaled("sim", 2.0, TradingState::Halted);
    // `snapshot_state` writes a route key only for a labelled account: state it, or the key is the venue.
    other_venue.venue = vike_model::Venue::Okx;
    other_venue.route_key = Some(vike_execution::testing::account_key("sim"));
    let core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig { restored_engines: vec![other_venue], ..CoreConfig::default() },
    );
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "venue mismatch");
    assert!(dropped(&core).iter().any(|(positions, _)| positions == "1"), "{:?}", dropped(&core));

    let (mut a, mut b) = (
        journaled("sim", 3.0, TradingState::Reducing),
        journaled("sim", -2.0, TradingState::Halted),
    );
    a.route_key = None;
    b.route_key = None;
    let core = two_accounts(vec![a, b]);
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "the strictest carrier wins");
    assert_eq!(
        core.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "ALT is not touched"
    );
    let shared = NoteCoreRestoreSkip::SharedKey { key: "sim".into(), carriers: 2 }.error_code();
    assert!(skips(&core).contains(&shared), "{:?}", skips(&core));
    assert!(
        dropped(&core).contains(&held_book("1", &["BTCUSDT +3 @ 100"])),
        "{:?}",
        dropped(&core)
    );
}

/// A key NO engine carries has nobody to give the state to; a skip that dropped a position is an
/// ERROR all the same, and says so on the ring.
#[traced_test]
#[test]
fn an_unmatched_snapshot_that_held_a_position_is_an_error() {
    let core = two_accounts(vec![journaled("sim#GONE", 5.0, TradingState::Halted)]);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "no engine owns the key");
    assert!(
        dropped(&core).contains(&held_book("1", &["BTCUSDT +5 @ 100"])),
        "{:?}",
        dropped(&core)
    );
    logs_assert(|lines: &[&str]| {
        let skip = lines
            .iter()
            .find(|l| l.contains("RESTORE ENGINE SKIPPED sim#GONE"))
            .ok_or_else(|| "the skip left no log line".to_string())?;
        if skip.contains("ERROR") {
            Ok(())
        } else {
            Err(format!("a skip that dropped a position is not an ERROR line: {skip}"))
        }
    });
}

/// **The settings' limits stay**: a journaled `RiskLimits` is never applied (decisions 0086, 0111).
#[test]
fn restored_limits_never_override_the_settings() {
    let mut journal_side = engine("sim");
    journal_side.gate.limits.max_notional_per_order = Some(1.0);
    let snap = journal_side.snapshot_state();
    let mut live = engine("sim");
    live.gate.limits.max_notional_per_order = Some(50_000.0);
    let core = core_of(
        live,
        Vec::new(),
        CoreConfig { restored_engines: vec![snap], ..CoreConfig::default() },
    );
    assert_eq!(core.hot.engine.gate.limits.max_notional_per_order, Some(50_000.0));
}

/// **A journaled trading state applies only when STRICTER** than the boot's: a latched `Reducing`
/// survives the restart, a journaled `Active` does not loosen a boot `Halted`.
#[test]
fn a_stricter_restored_trading_state_is_kept_and_a_looser_one_is_not() {
    let core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled("sim", 0.0, TradingState::Reducing)],
            ..CoreConfig::default()
        },
    );
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "the latch survives");
    let carried = said_note(&core, NoteCoreRestoreId::TradingStateCarried.word());
    let state = |code: &vike_errors::ErrorCode| params_of(code, &["key", "restored"]);
    assert!(carried.iter().map(state).any(|s| s == ["sim", "Reducing"]), "{carried:?}");

    let mut halted = engine("sim");
    halted.trading_state = TradingState::Halted;
    let core = core_of(
        halted,
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled("sim", 0.0, TradingState::Active)],
            ..CoreConfig::default()
        },
    );
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "never loosened");
    assert!(said_note(&core, NoteCoreRestoreId::TradingStateCarried.word()).is_empty());
}

/// **The journal off is today's core**: `RestoreReport::off()` writes nothing onto a config, and a
/// core assembled over it carries no restore line.
#[test]
fn a_journal_off_core_is_byte_identical() {
    let mut config = CoreConfig::default();
    RestoreReport::off().apply_to(&mut config);
    assert!(config.order_client_id_session.is_none());
    assert_eq!(config.arm_sequence, 0);
    assert!(config.order_emulation_arms.is_empty() && config.contingencies.is_empty());
    assert!(config.restored_engines.is_empty() && config.journal_orders.is_empty());
    assert!(config.mount_attribution.is_empty() && config.conditional_owners.is_empty());
    assert!(config.lost_held_exits.is_empty() && config.restore_notes.is_empty());
    assert!(!config.restored_paper_orders_gone, "the paper rule is the ROOT's statement");
    let core = core_of(engine("sim"), Vec::new(), config);
    assert!(core.hot.recent.is_empty(), "no line: {:?}", core.hot.recent);
}
