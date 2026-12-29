//! WHOSE BOOK a snapshot is: a snapshot of another tier is refused, said and saved.

use super::*;

/// The `kept` sub-note of every tier note that has one (saved to a path, or not), oldest first.
fn kept(core: &Core) -> Vec<vike_errors::ErrorCode> {
    let words = [NoteCoreRestoreId::TierSkippedKept.word(), NoteCoreRestoreId::TierRefused.word()];
    said_notes(core, &words).iter().map(|code| nested(code, "kept")).collect()
}

/// Whether a tier note names the journal `Snapshot` of sequence `seq`.
fn names_seq(core: &Core, seq: u64) -> bool {
    let want = NoteCoreRestoreSeq::Seq { seq }.error_code();
    tier_notes(core).iter().any(|code| nested(code, "seq") == want)
}

/// Whether a refused book was saved to a file named `file`.
fn saved_to(core: &Core, file: &str) -> bool {
    let saved = word_id(NoteCoreRestoreKeptId::Saved.word());
    kept(core).iter().any(|k| k.id == saved && param(k, "path").ends_with(file))
}

// --- WHOSE BOOK a snapshot is (`EngineSnapshot::tier`): a snapshot that states a tier other than the
// --- engine's is not restored; one that states none is restored as it always was.

/// **THE HAZARD, both ways round: a cold tier flip must not carry a book across.** The Binance lane
/// twin `binance#PERP` has one route key at `demo` and at `live`; a `paper` engine's key is the
/// `demo` one's. Whichever way the tier changed while the tradehub was down, the snapshot states
/// the tier it ran at, and the engine of the OTHER tier restores NOTHING of it (no position, PnL,
/// commission, balance or fill dedup), says so in words that name both tiers and what was left out, and
/// comes up HALTED because it was holding a position.
#[test]
fn a_snapshot_of_another_tier_is_not_restored_and_its_engine_is_halted() {
    use AccountTier::{Demo, Live, Paper};
    for (journaled_tier, engine_tier) in
        [(Demo, Live), (Live, Demo), (Paper, Demo), (Paper, Live), (Demo, Paper), (Live, Paper)]
    {
        let core = core_of(
            engine_at("sim", engine_tier),
            Vec::new(),
            CoreConfig {
                restored_engines: vec![journaled_at(
                    "sim",
                    3.0,
                    TradingState::Active,
                    Some(journaled_tier),
                )],
                ..CoreConfig::default()
            },
        );
        let case = format!("{journaled_tier:?} snapshot into a {engine_tier:?} engine");
        assert_eq!(short(&core), 0.0, "{case}: a position came across");
        assert_eq!(core.hot.engine.account.realized_pnl, 0.0, "{case}: PnL came across");
        assert_eq!(
            core.hot.engine.account.commissions_paid, 0.0,
            "{case}: commissions came across"
        );
        assert_eq!(
            core.hot.engine.seen_trade_ids().count(),
            0,
            "{case}: the fill dedup came across"
        );
        assert_eq!(core.hot.engine.trading_state, TradingState::Halted, "{case}: not halted");
        assert_eq!(core.hot.engine.tier, engine_tier, "{case}: the engine keeps its own tier");
        let refused = said_note(&core, NoteCoreRestoreId::TierRefused.word());
        let tiers =
            |code: &vike_errors::ErrorCode| params_of(code, &["key", "journaled", "running"]);
        let want = ["sim", journaled_tier.as_str(), engine_tier.as_str()];
        assert!(refused.iter().map(tiers).any(|t| t == want), "{case}: {refused:?}");
        let book =
            |code: &vike_errors::ErrorCode| (param(code, "positions"), sampled(code, "listed"));
        let listed = ("1".to_owned(), vec!["BTCUSDT +3 @ 100".to_owned()]);
        assert!(refused.iter().map(book).any(|b| b == listed), "{case}: {refused:?}");
        let halted = NoteCoreRestoreId::TierRefused
            .template()
            .contains("HALTED until an operator resumes it");
        assert!(!refused.is_empty() && halted, "{case}");
        assert!(put_back(&core, 0, 1), "{case}: {:?}", core.cold.recent_notes);
    }
}

/// The same refusal as a LOG LINE: an ERROR when the book held a position (the operator changed the
/// tier with something open), a WARN when it was flat (nothing is lost), and the flat book's engine
/// keeps trading.
#[traced_test]
#[test]
fn the_refusal_is_an_error_over_a_position_and_a_warn_over_a_flat_book() {
    let loud = core_of(
        engine_at("sim", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled_at(
                "sim",
                2.0,
                TradingState::Active,
                Some(AccountTier::Demo),
            )],
            ..CoreConfig::default()
        },
    );
    assert_eq!(loud.hot.engine.trading_state, TradingState::Halted);
    let quiet = core_of(
        engine_at("sim#ALT", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled_at(
                "sim#ALT",
                0.0,
                TradingState::Active,
                Some(AccountTier::Demo),
            )],
            ..CoreConfig::default()
        },
    );
    assert_eq!(quiet.hot.engine.trading_state, TradingState::Active, "a flat book halts nothing");
    assert_eq!(quiet.hot.engine.account.realized_pnl, 0.0, "but none of its state came across");
    let flat = said_notes(
        &quiet,
        &[NoteCoreRestoreId::TierSkipped.word(), NoteCoreRestoreId::TierSkippedKept.word()],
    );
    assert!(!flat.is_empty(), "recent {:?}", quiet.cold.recent_notes);
    logs_assert(|lines: &[&str]| {
        let line_of = |needle: &str| {
            lines
                .iter()
                .find(|l| l.contains(needle))
                .copied()
                .ok_or_else(|| format!("no log line carries {needle:?}"))
        };
        let error = line_of("RESTORE ENGINE SKIPPED sim: TIER MISMATCH")?;
        if !error.contains("ERROR") {
            return Err(format!("a refused book with a position is not an ERROR line: {error}"));
        }
        for word in ["`demo`", "`live`", "BTCUSDT +2", "resting order(s)", "balance", "fill id(s)"]
        {
            if !error.contains(word) {
                return Err(format!("the ERROR line does not say {word}: {error}"));
            }
        }
        let warn = line_of("RESTORE ENGINE SKIPPED sim#ALT")?;
        if !warn.contains("WARN") || warn.contains("ERROR") {
            return Err(format!("a flat refused book is not a WARN line: {warn}"));
        }
        Ok(())
    });
}

/// **UPGRADE: a snapshot that states no tier is restored exactly as it always was**, whatever tier
/// the engine runs at (the journal on disk when this build first starts was written by one that
/// did not know the field), and the engine's NEXT snapshot states the tier it runs at.
#[test]
fn a_snapshot_that_states_no_tier_is_restored_and_the_next_one_names_the_tier() {
    for tier in AccountTier::ALL {
        let core = core_of(
            engine_at("sim", tier),
            Vec::new(),
            CoreConfig {
                restored_engines: vec![journaled("sim", 3.0, TradingState::Active)],
                ..CoreConfig::default()
            },
        );
        assert_eq!(short(&core), 3.0, "{tier:?}: the unstated book is restored");
        assert_eq!(core.hot.engine.account.realized_pnl, 5.0, "{tier:?}");
        assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{tier:?}: not halted");
        assert!(put_back(&core, 1, 1), "{tier:?}: {:?}", core.cold.recent_notes);
        assert!(said_note(&core, NoteCoreRestoreId::TierRefused.word()).is_empty(), "{tier:?}");
        assert_eq!(
            core.hot.engine.snapshot_state().tier,
            Some(tier),
            "{tier:?}: the next Snapshot says so"
        );
    }
}

/// A snapshot of the SAME tier is restored, whichever tier it is.
#[test]
fn a_snapshot_of_the_same_tier_is_restored() {
    for tier in AccountTier::ALL {
        let core = core_of(
            engine_at("sim", tier),
            Vec::new(),
            CoreConfig {
                restored_engines: vec![journaled_at("sim", 3.0, TradingState::Active, Some(tier))],
                ..CoreConfig::default()
            },
        );
        assert_eq!(short(&core), 3.0, "{tier:?}");
        assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{tier:?}");
        assert!(put_back(&core, 1, 1), "{tier:?}: {:?}", core.cold.recent_notes);
    }
}

/// One account's refusal touches no other: the default account (same tier) is restored and keeps
/// trading, the labelled one (its snapshot was another tier's) restores nothing and halts.
#[test]
fn a_refused_account_does_not_halt_or_empty_its_neighbour() {
    let core = core_of(
        engine_at("sim", AccountTier::Live),
        vec![(1_000.0, engine_at("sim#ALT", AccountTier::Live))],
        CoreConfig {
            seed_cash: 1_000.0,
            restored_engines: vec![
                journaled_at("sim", 3.0, TradingState::Active, Some(AccountTier::Live)),
                journaled_at("sim#ALT", -2.0, TradingState::Active, Some(AccountTier::Demo)),
            ],
            ..CoreConfig::default()
        },
    );
    assert_eq!(short(&core), 3.0, "the default account's own book is back");
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);
    let alt = &core.hot.extra_engines[0].1;
    assert_eq!(alt.position_size(vike_model::events::PositionSide::Both), 0.0);
    assert_eq!(alt.trading_state, TradingState::Halted);
    assert!(put_back(&core, 1, 2), "recent {:?}", core.cold.recent_notes);
}

/// **The hot-flip path is unchanged**: a stopped engine's tombstone (any tier) is skipped at INFO
/// because no engine carries its key, and the engine of that account that took over is judged on
/// its own snapshot.
#[traced_test]
#[test]
fn a_tombstone_of_another_tier_is_still_skipped_by_design() {
    let tombstone = format!("sim{}", vike_execution::RETIRED_ROUTE_KEY_SUFFIX);
    let core = core_of(
        engine_at("sim", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            restored_engines: vec![
                journaled_at("sim", 1.0, TradingState::Active, Some(AccountTier::Live)),
                journaled_at(&tombstone, 5.0, TradingState::Active, Some(AccountTier::Demo)),
            ],
            ..CoreConfig::default()
        },
    );
    assert_eq!(short(&core), 1.0, "the live engine got its own book");
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "and the tombstone halted nothing"
    );
    let refused = said_note(&core, NoteCoreRestoreId::TierRefused.word());
    assert!(refused.is_empty(), "{refused:?}");
    logs_assert(|lines: &[&str]| {
        let tomb = lines
            .iter()
            .find(|l| l.contains("RESTORE ENGINE SKIPPED sim#stopped"))
            .ok_or_else(|| "the tombstone's skip left no log line".to_string())?;
        if tomb.contains("INFO") && !tomb.contains("ERROR") && !tomb.contains("WARN") {
            Ok(())
        } else {
            Err(format!("the tombstone's skip is not an INFO line: {tomb}"))
        }
    });
}

/// **A refused book does not shed a journaled HALT** (decision 0127, verdict 7: only a
/// `SetTradingState` command loosens a restored halt). The operator halted the node, then changed an
/// account's tier: the other engines come back halted, and so does this one, whether its refused
/// book was flat (the snapshot's state is carried across the refusal) or held a position (always
/// halted). A snapshot that was `Active` and flat leaves the engine as it is.
#[test]
fn a_refused_book_keeps_the_journaled_halt() {
    use AccountTier::{Demo, Live};
    for (state, size, want) in [
        (TradingState::Halted, 0.0, TradingState::Halted),
        (TradingState::Reducing, 0.0, TradingState::Reducing),
        (TradingState::Active, 0.0, TradingState::Active),
        (TradingState::Active, 2.0, TradingState::Halted),
        (TradingState::Reducing, 2.0, TradingState::Halted),
        (TradingState::Halted, 2.0, TradingState::Halted),
    ] {
        let core = core_of(
            engine_at("sim", Live),
            Vec::new(),
            CoreConfig {
                restored_engines: vec![journaled_at("sim", size, state, Some(Demo))],
                ..CoreConfig::default()
            },
        );
        let case = format!("a {state:?} {size} snapshot of another tier");
        assert_eq!(core.hot.engine.trading_state, want, "{case}");
        assert_eq!(short(&core), 0.0, "{case}: nothing else came across");
        let carried = said_note(&core, NoteCoreRestoreId::TradingStateCarried.word());
        assert_eq!(
            carried.iter().any(|code| param(code, "key") == "sim"),
            size == 0.0 && state != TradingState::Active,
            "{case}: {carried:?}"
        );
    }
    // A stricter state the engine already boots in is never loosened by a refused snapshot.
    let mut halted = engine_at("sim", Live);
    halted.trading_state = TradingState::Halted;
    let core = core_of(
        halted,
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled_at("sim", 0.0, TradingState::Active, Some(Demo))],
            ..CoreConfig::default()
        },
    );
    assert_eq!(core.hot.engine.trading_state, TradingState::Halted);
}

/// **A LIQUIDATED order of a refused book is no resting order** (`OrderStatus::is_live`, the one law of "it rests"): a
/// flat book whose only order a liquidation ended is skipped with nothing kept (no file), and a book that holds a
/// position saves only its live order among its resting ones.
#[test]
fn a_refused_books_liquidated_order_is_not_counted_resting() {
    let dir = Scratch::reserved("vco-restore-refused-book-liquidated");
    let config = |size: f64, statuses: &[OrderStatus]| {
        let mut snap = journaled_at("sim#ALT", size, TradingState::Active, Some(AccountTier::Demo));
        for (n, &status) in statuses.iter().enumerate() {
            let name = format!("o-{n}");
            let mut order = vike_model::OrderRecord::new(vike_model::OrderRequest {
                order_client_id: key(&name),
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: 1,
                qty: 1.0,
                order_type: vike_model::OrderType::Limit,
                price: Some(90.0),
                ..Default::default()
            });
            order.status = status;
            snap.registry.push((name.as_str().into(), order));
        }
        CoreConfig {
            state_dir: Some(dir.to_path_buf()),
            restored_snap_sequence: Some(7),
            restored_engines: vec![snap],
            ..CoreConfig::default()
        }
    };
    let config_flat = config(0.0, &[OrderStatus::Liquidated]);
    let _flat = core_of(engine_at("sim#ALT", AccountTier::Live), Vec::new(), config_flat);
    assert!(!dir.join("refused-books").exists(), "nothing rests in a flat book: nothing saved");

    let config_held = config(3.0, &[OrderStatus::Accepted, OrderStatus::Liquidated]);
    let _held = core_of(engine_at("sim#ALT", AccountTier::Live), Vec::new(), config_held);
    let file = dir.join("refused-books").join("sim_ALT-7.json");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the book was saved")).unwrap();
    let resting = saved["resting_orders"].as_array().expect("resting orders");
    assert_eq!(resting.len(), 1, "only the live order: {resting:?}");
    // its id's TEXT, so a wrong table (which renders silently) is caught, not only a missing one (which panics)
    assert_eq!(resting[0][0], "o-0", "its journaled name: {resting:?}");
    assert_eq!(resting[0][1]["request"]["order_client_id"], "o-0", "its key's text: {resting:?}");
}

/// **The refused book is SAVED where an operator can recover it by hand**: `refused-books/<route
/// key>-<snap seq>.json` under the state directory, with the average price of every position and the
/// ids of the resting orders, and the ERROR note names the file, the `Snapshot` and the average price. A
/// flat book with nothing resting writes no file; an existing file is left alone (a repeated refusal
/// is harmless); no state directory is said, never a refused start.
#[test]
fn a_refused_book_is_saved_with_its_average_price_and_the_snap_it_came_from() {
    let dir = Scratch::reserved("vco-restore-refused-book");
    let config = |size: f64| CoreConfig {
        state_dir: Some(dir.to_path_buf()),
        restored_snap_sequence: Some(42),
        restored_engines: vec![journaled_at(
            "sim#ALT",
            size,
            TradingState::Active,
            Some(AccountTier::Demo),
        )],
        ..CoreConfig::default()
    };
    let flat = core_of(engine_at("sim#ALT", AccountTier::Live), Vec::new(), config(0.0));
    assert!(!dir.join("refused-books").exists(), "a flat book with nothing resting saves nothing");
    assert!(names_seq(&flat, 42), "{:?}", tier_notes(&flat));

    let held = core_of(engine_at("sim#ALT", AccountTier::Live), Vec::new(), config(3.0));
    let file = dir.join("refused-books").join("sim_ALT-42.json");
    let refused = said_note(&held, NoteCoreRestoreId::TierRefused.word());
    let listed = |code: &vike_errors::ErrorCode| sampled(code, "listed");
    assert!(refused.iter().map(listed).any(|l| l == ["BTCUSDT +3 @ 100"]), "{refused:?}");
    assert!(names_seq(&held, 42), "{refused:?}");
    assert!(saved_to(&held, "sim_ALT-42.json"), "the note names the file: {:?}", kept(&held));
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the book was saved")).unwrap();
    assert_eq!(saved["route_key"], "sim#ALT");
    assert_eq!(saved["journaled_tier"], "demo");
    assert_eq!(saved["engine_tier"], "live");
    assert_eq!(saved["journal_snap_seq"], 42);
    let positions = saved["positions"].as_array().expect("positions");
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0][1]["size"], 3.0);
    assert_eq!(positions[0][1]["average_price"], 100.0);
    assert!(saved["resting_orders"].is_array());

    // The same refusal again (a boot before any Snapshot) keeps the first file untouched.
    std::fs::write(&file, b"{\"kept\":true}").unwrap();
    let again = core_of(engine_at("sim#ALT", AccountTier::Live), Vec::new(), config(3.0));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"kept\":true}");
    assert!(saved_to(&again, "sim_ALT-42.json"), "{:?}", kept(&again));

    let nowhere = core_of(
        engine_at("sim", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            restored_engines: vec![journaled_at(
                "sim",
                3.0,
                TradingState::Active,
                Some(AccountTier::Demo),
            )],
            ..CoreConfig::default()
        },
    );
    assert_eq!(nowhere.hot.engine.trading_state, TradingState::Halted, "still refused and halted");
    let not_saved = word_id(NoteCoreRestoreKeptId::NotSaved.word());
    let unsaved = |k: &vike_errors::ErrorCode| {
        k.id == not_saved && param(k, "why").starts_with("no state directory")
    };
    assert!(kept(&nowhere).iter().any(unsaved), "{:?}", kept(&nowhere));
}

/// **A refusal is durable at once**: a core with a journal writes ONE `Snapshot` right after refusing,
/// stating the engine's own tier, flat, with the halt, so a boot that follows a crash restores from
/// THAT and not from the other tier's checkpoint. A core that refused nothing writes none.
#[test]
fn a_refusal_writes_one_snap_stating_the_engines_own_tier() {
    use vike_journal::{Journal, JournalFileConfig, JournalRecord};
    fn journal(dir: &Scratch) -> JournalConfig {
        JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 },
            snapshot_every: 1_000,
        }
    }
    let snaps = |dir: &Scratch| -> Vec<Vec<vike_execution::EngineSnapshot>> {
        Journal::read_all(dir, &vike_order_sessions::test_support::table())
            .map(|records| {
                records
                    .into_iter()
                    .filter_map(|r| match r {
                        JournalRecord::Snapshot { engines, .. } => Some(engines),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let refused = Scratch::reserved("vco-restore-refusal-snap");
    let core = core_of(
        engine_at("sim", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            journal: Some(journal(&refused)),
            restored_engines: vec![journaled_at(
                "sim",
                3.0,
                TradingState::Active,
                Some(AccountTier::Demo),
            )],
            ..CoreConfig::default()
        },
    );
    drop(core);
    let written = snaps(&refused);
    assert_eq!(written.len(), 1, "exactly one Snapshot, written at boot");
    let engine = &written[0][0];
    assert_eq!(engine.tier, Some(AccountTier::Live), "it states the engine's own tier");
    assert_eq!(engine.trading_state, TradingState::Halted, "with the halt");
    assert!(
        engine.account.positions.iter().all(|(_, p)| p.size == 0.0),
        "and none of the other tier's book"
    );

    let same = Scratch::reserved("vco-restore-no-refusal-no-snap");
    let core = core_of(
        engine_at("sim", AccountTier::Live),
        Vec::new(),
        CoreConfig {
            journal: Some(journal(&same)),
            restored_engines: vec![journaled_at(
                "sim",
                3.0,
                TradingState::Active,
                Some(AccountTier::Live),
            )],
            ..CoreConfig::default()
        },
    );
    drop(core);
    assert!(snaps(&same).is_empty(), "a restore that refused nothing writes no boot Snapshot");
}
