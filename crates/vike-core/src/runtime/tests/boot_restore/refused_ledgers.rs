//! The mount ledgers of a refused engine go with it, at the boot, a late join and a start.

use super::*;
use vike_order_sessions::OrderSessions;

/// An idle strategy, to give a mount a ledger to lose.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// **The mount ledgers of a refused engine go with it** (the journal's rows AND the ownership
/// file's): a mount's ledger is its slice of the engine's book, and the book it was a slice of is
/// another tier's. The control: the same ledger over an engine of the SAME tier is restored.
#[test]
fn the_ledgers_of_a_mount_on_a_refused_engine_are_dropped_in_memory_and_in_the_file() {
    let dir = Scratch::reserved("vco-restore-tier-ledger");
    let mount_id = "idle";
    let config = |snapshot_tier: AccountTier| CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(|| super::order_owners_tests::NOW),
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: Some(mount_id.to_string()),
            underlying_symbol: None,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            strategy: Box::new(Idle).into(),
        }),
        order_owners: Some(Box::new(
            vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&dir),
        )),
        restored_engines: vec![journaled_at("sim", 3.0, TradingState::Active, Some(snapshot_tier))],
        mount_attribution: vec![vike_journal::JournalSnapshotMountAttribution {
            mount_id: mount_id.into(),
            size: 3.0,
            average_price: 100.0,
            realized_pnl: 7.0,
            commissions_paid: 0.25,
            ..vike_journal::JournalSnapshotMountAttribution::default()
        }],
        ..CoreConfig::default()
    };

    let same = core_of(engine_at("sim", AccountTier::Live), Vec::new(), config(AccountTier::Live));
    assert_eq!(same.hot.mount_ids.slot_name(0), mount_id, "precondition: the derived mount id");
    assert_eq!(
        same.hot.mount_attribution[0].size, 3.0,
        "control: the same tier's ledger is restored"
    );
    assert_eq!(same.hot.mount_attribution[0].realized_pnl, 7.0);
    drop(same);

    let refused =
        core_of(engine_at("sim", AccountTier::Live), Vec::new(), config(AccountTier::Demo));
    assert_eq!(
        refused.hot.mount_attribution[0],
        MountAttribution::default(),
        "the other tier's ledger"
    );
    let dropped_ledgers = said_note(&refused, NoteCoreRestoreId::MountLedgerDropped.word());
    assert!(!dropped_ledgers.is_empty(), "recent {:?}", refused.cold.recent_notes);
    drop(refused);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    let last = text
        .lines()
        .rfind(|l| l.contains("\"kind\":\"ledger\"") && l.contains(mount_id))
        .expect("the file was told");
    assert!(last.contains("\"size\":0.0") && last.contains("\"realized_pnl\":0.0"), "{last}");
}

/// **A LATE join whose book was another tier's drops its mounts' ledgers too** (the boot's rule above, at the join): the
/// account waited for its venue at the boot, its journaled book (`demo`) is refused when it joins at `live`, and the
/// mount that comes up behind it takes none of that book's ledger, so it cannot hold a position the account does not.
/// The control: a join at the journal's own tier gives the mount its ledger back.
#[test]
fn a_late_join_whose_book_was_another_tiers_drops_its_mounts_ledgers() {
    let mount_id = "idle2";
    let sim2_at = |tier: AccountTier| {
        let mut e = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
        e.set_tier(tier);
        e
    };
    let journaled_sim2 = |tier: AccountTier| {
        let mut e = sim2_at(tier);
        e.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::User, "ETHUSDT"),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 3.0, average_price: 100.0, ..Default::default() },
        );
        e.snapshot_state()
    };
    let joined = |journaled_tier: AccountTier| {
        let mut core = core_of(
            engine_at("sim", AccountTier::Live),
            Vec::new(),
            CoreConfig {
                seed_cash: 10_000.0,
                clock: Box::new(|| super::order_owners_tests::NOW),
                not_running: vec![vike_execution::ArmingNotRunningView {
                    account: vike_model::accounts::account_keys::AccountNamed::of(
                        "user",
                        vike_model::accounts::account_keys::AccountLabel::Default,
                    ),
                    tier: None,
                    reason: "venue unreachable".to_string(),
                    block: Some(vike_model::ArmingBlock::VenueUnreachable),
                    refusal_id: None,
                }],
                restored_engines: vec![journaled_sim2(journaled_tier)],
                mount_attribution: vec![vike_journal::JournalSnapshotMountAttribution {
                    mount_id: mount_id.into(),
                    size: 3.0,
                    average_price: 100.0,
                    realized_pnl: 7.0,
                    commissions_paid: 0.25,
                    ..vike_journal::JournalSnapshotMountAttribution::default()
                }],
                ..CoreConfig::default()
            },
        );
        core.cold.engine_door = Some(
            crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
        );
        core.apply_account_change(
            AccountChange::add_engine(500.0, sim2_at(AccountTier::Live)),
            NOW,
        );
        let mount = Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: Some(mount_id.to_string()),
            underlying_symbol: None,
            venue: vike_model::Venue::User,
            symbol: "ETHUSDT".into(),
            interval: "1m".into(),
            strategy: Box::new(Idle).into(),
        };
        core.apply_account_change(AccountChange::AddMounts { mounts: Box::new(vec![mount]) }, NOW);
        let slot = core.hot.mount_ids.position_of(mount_id).expect("the mount came up");
        (core, slot)
    };

    let (same, slot) = joined(AccountTier::Live);
    assert_eq!(
        same.hot.mount_attribution[slot].size, 3.0,
        "control: the same tier's ledger comes back"
    );
    assert_eq!(same.hot.mount_attribution[slot].realized_pnl, 7.0);
    drop(same);

    let (refused, slot) = joined(AccountTier::Demo);
    assert_eq!(
        refused.hot.mount_attribution[slot],
        MountAttribution::default(),
        "the other tier's ledger stays out: recent {:?}",
        refused.hot.recent
    );
    let dropped_ledgers = said_note(&refused, NoteCoreRestoreId::MountLedgerDropped.word());
    assert!(!dropped_ledgers.is_empty(), "recent {:?}", refused.cold.recent_notes);
}

/// **The same rule for a mount that waited on the account's PLACEHOLDER** (decision 0305's ruling 3): the account did
/// not start at the boot (no credentials), so its mount was mounted on the placeholder with the ledger the boot gave
/// it; when the account starts at `live` over a `demo` book, the mount follows it and takes none of that ledger. The
/// control: a start at the journal's own tier keeps the ledger.
#[test]
fn a_start_whose_book_was_another_tiers_drops_the_ledger_of_the_mount_that_waited_on_the_placeholder()
 {
    let mount_id = "idle3";
    let sim2_at = |tier: AccountTier| {
        let mut e = engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default());
        e.set_tier(tier);
        e
    };
    let journaled_sim2 = |tier: AccountTier| {
        let mut e = sim2_at(tier);
        e.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::User, "ETHUSDT"),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 3.0, average_price: 100.0, ..Default::default() },
        );
        e.snapshot_state()
    };
    let started = |journaled_tier: AccountTier| {
        let placeholder = crate::runtime::not_running_placeholder(
            RecordingClient::<OrderSessions>::default(),
            vike_execution::testing::account_key("user"),
            "ETHUSDT",
        );
        let mount = Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: Some(mount_id.to_string()),
            underlying_symbol: None,
            venue: vike_model::Venue::User,
            symbol: "ETHUSDT".into(),
            interval: "1m".into(),
            strategy: Box::new(Idle).into(),
        };
        let mut core = core_of(
            engine_at("sim", AccountTier::Live),
            vec![(0.0, placeholder)],
            CoreConfig {
                seed_cash: 10_000.0,
                clock: Box::new(|| super::order_owners_tests::NOW),
                strategy: Some(mount),
                not_running: vec![vike_execution::ArmingNotRunningView {
                    account: vike_model::accounts::account_keys::AccountNamed::of(
                        "user",
                        vike_model::accounts::account_keys::AccountLabel::Default,
                    ),
                    tier: None,
                    reason: "no credentials".to_string(),
                    block: Some(vike_model::ArmingBlock::NoCredentials),
                    refusal_id: None,
                }],
                restored_engines: vec![journaled_sim2(journaled_tier)],
                mount_attribution: vec![vike_journal::JournalSnapshotMountAttribution {
                    mount_id: mount_id.into(),
                    size: 3.0,
                    average_price: 100.0,
                    realized_pnl: 7.0,
                    commissions_paid: 0.25,
                    ..vike_journal::JournalSnapshotMountAttribution::default()
                }],
                ..CoreConfig::default()
            },
        );
        assert_eq!(core.hot.mount_engine, [1], "the mount waits on the placeholder");
        assert_eq!(core.hot.mount_attribution[0].size, 3.0, "with the ledger the boot gave it");
        core.cold.engine_door = Some(
            crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
        );
        core.apply_account_change(
            AccountChange::add_engine(500.0, sim2_at(AccountTier::Live)),
            NOW,
        );
        assert_eq!(core.hot.mount_engine, [2], "the mount follows the account's engine");
        core
    };

    let same = started(AccountTier::Live);
    assert_eq!(same.hot.mount_attribution[0].size, 3.0, "control: the same tier's ledger stays");
    assert_eq!(same.hot.extra_engines[1].1.account.positions.len(), 1, "and its book came back");
    drop(same);

    let refused = started(AccountTier::Demo);
    assert_eq!(
        refused.hot.mount_attribution[0],
        MountAttribution::default(),
        "the other tier's ledger is dropped: recent {:?}",
        refused.hot.recent
    );
    assert!(!refused.hot.mount_latched[0]);
    let dropped_ledgers = said_note(&refused, NoteCoreRestoreId::MountLedgerDropped.word());
    assert!(!dropped_ledgers.is_empty(), "recent {:?}", refused.cold.recent_notes);
}
