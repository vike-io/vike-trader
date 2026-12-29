//! Task 4 gate: the core journals every exec-lane message BEFORE folding it (write-ahead),
//! snapshots on cadence AND on shutdown, and the last Snapshot carries the order client id session + the
//! `state_hash` determinism fence the T5 replay consumes. Journaling defaults off, so this is
//! the ONLY test that opens a journal — every other core test stays byte-identical.

use std::assert_matches;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::{CoreConfig, JournalConfig, Mount, spawn_core};
use vike_execution::testing::{RecordingClient, TestExecutionClient, resting_limit};
use vike_execution::{Account, BalanceMode, Command, Engine, Ingest, QuoteUpdate};
use vike_journal::JournalRecord;
use vike_model::OrderIntent;
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::events::{Event, FillEvent, TradeId};
use vike_model::mount_id_with;
use vike_risk::RiskGate;

use crate::kit::events::quote_tick;
use crate::kit::handle::settle;
use vike_core::testkit::{AlwaysSubmitStrategy, mount_of};
use vike_execution::testing::engine_on;

/// A bare external Fill event on the sim venue — the exec-lane message the core folds and
/// (with journaling on) write-ahead-journals. Fields mirror the CURRENT struct (Tier-1b:
/// `trade_id` a `TradeId` over the same CompactString, `venue`/`symbol`/`commission_asset` Symbol,
/// `liquidity_side`/`position_side` enums) — the same shape `runtime_smoke/mod.rs`'s `fill` uses.
fn fill(order_client_id: &str, tid: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        // `&str`: the caller mints `t{i}` in a loop, so this cannot be `&'static str`.
        trade_id: TradeId::new(tid).expect("test trade ids are non-empty"),
        order_client_id: key(order_client_id),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(px),
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// Six unique fills + a shutdown, with a cadence of 4: expect 6 Command records (write-ahead),
/// one cadence Snapshot (at the 4th record) + one shutdown Snapshot, and the tail Snapshot reflecting the
/// fully-folded state (all 6 trade_ids, the "deadbeef" order client id session, hash == state_hash).
#[test]
fn journals_before_fold_and_snapshots_on_shutdown() {
    let dir = crate::scratch::Scratch::reserved("wire");
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::default()),
        TestExecutionClient::<OrderSessions>::new(Venue::Sim, 100.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    // struct-update (not field-reassign) — the codebase clippy gate forbids reassigning fields on
    // a `Default::default()` value (see runtime_smoke/mod.rs and the kit's test_config).
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("deadbeef".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 4,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let sender = handle.event_sender();
    for i in 0..6 {
        sender.blocking_send(fill("", &format!("t{i}"), 1.0, 100.0)).unwrap();
    }
    handle.send_command(Command::Shutdown);
    handle.shutdown_and_join();

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let commands = recs.iter().filter(|r| matches!(r, JournalRecord::Command { .. })).count();
    let snaps: Vec<_> =
        recs.iter().filter(|r| matches!(r, JournalRecord::Snapshot { .. })).collect();
    assert!(commands >= 6, "all exec-lane messages journaled (got {commands})");
    assert!(snaps.len() >= 2, "cadence snap + shutdown snap (got {})", snaps.len());
    // The FIRST cadence Snapshot (first Snapshot in journal order) must reflect the message that TRIGGERED
    // it, already folded. With snapshot_every = 4 the cadence snap fires right after the 4th fill
    // (t3) is FOLDED, so its engine carries 4 trade_ids (t0..t3) — NOT 3. This is the crash-recovery
    // fence: under the old before-fold bug the snap was written BEFORE folding the 4th message, so
    // it reflected only 3 fills (t0..t2) while t3 sat at a LOWER seq than the snap and would be
    // dropped on a cadence-snap restore (replay restores the snap, then applies only seq > snap).
    // Asserting 4 here is exactly what FAILS on before-fold and PASSES on the after-fold fix.
    if let JournalRecord::Snapshot { engines, .. } = snaps.first().unwrap() {
        assert_eq!(
            engines[0].seen_trade_ids.len(),
            4,
            "first cadence snap must reflect the 4th (just-folded) fill, not 3"
        );
    } else {
        unreachable!("filtered to Snapshot records");
    }
    if let JournalRecord::Snapshot { engines, order_client_id_session, hash, .. } =
        snaps.last().unwrap()
    {
        assert_eq!(order_client_id_session, "deadbeef");
        assert_eq!(
            *hash,
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(engines))
        );
        assert!(engines[0].seen_trade_ids.len() == 6);
    } else {
        unreachable!("filtered to Snapshot records");
    }
}

/// A resting limit buy on the sim venue — the intent that, once folded, drives the paper/test
/// client to synthesize its Submitted → Accepted → Fill → Filled lifecycle.
fn order_request(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::Sim,
        timestamp: 0,
        ..resting_limit(key(order_client_id))
    }
}

/// SINK-ENABLEMENT gate: a paper/test client synthesizes its order lifecycle (Submitted → Accepted
/// → Fill → Filled) INSIDE the submit dispatch and returns it via `poll_events` — the `pump_client`
/// path, which bypasses `dispatch`'s write-ahead journal site. Historically those events never
/// reached the journal (documented in `replay_fence.rs`'s module doc), so a paper session's fill
/// stream was not durable and a live tearsheet could not be reconstructed from the journal. This
/// pins the fix: after submitting ONE order through a `TestExecutionClient`, the journal carries the
/// synthesized `Event::Fill` (and the rest of the lifecycle) as `Ingest::Event` `Command` records — the
/// same shape a real venue fill rides over the ingest lane.
#[test]
fn paper_synthesized_fill_is_journaled() {
    let dir = crate::scratch::Scratch::reserved("paper-fill");
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::default()),
        TestExecutionClient::<OrderSessions>::new(Venue::Sim, 100.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("deadbeef".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 1_000, // large: keep the scenario to just the shutdown Snapshot
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    // The lifecycle the client synthesizes for this order is drained by `pump_client` at teardown
    // (the submit dispatch itself does not pump), which is BEFORE the journal is closed.
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(order_request("op1")))));
    handle.shutdown_and_join();

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let fills: Vec<&FillEvent> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::Command { message: Ingest::Event(Event::Fill(f)), .. } => Some(f),
            _ => None,
        })
        .collect();
    assert!(
        fills
            .iter()
            .any(|f| vike_order_sessions::test_support::name(f.order_client_id).as_str() == "op1"),
        "the paper-synthesized fill for op1 must be journaled as an Ingest::Event Command record \
         (got {} Fill record(s) among {} journal record(s))",
        fills.len(),
        recs.len()
    );
}

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1m";

/// Portfolio-observer PR-5 T2 gate: a mounted strategy's buffered submit, drained through
/// `drain_broker` -> `apply_strategy_intent`, is journaled WRITE-AHEAD as a
/// `JournalRecord::StrategySubmit` (the mount's derived `mount_id_of` + the already-resolved
/// `OrderIntent`) BEFORE it ever reaches `apply_intent` — the same write-ahead discipline
/// `dispatch()`'s `Command` gate applies to every `Command`/`Event`. Must run through a REAL
/// spawned-thread core (`spawn_core`) so `drain_broker` actually executes: a synchronous
/// `CoreThread` built directly, as the runtime-internal unit tests do, never runs the `run()` fold
/// loop that drives a live quote tick through `drive_strategy_tick` -> `drain_broker`.
#[test]
fn drain_broker_journals_strategy_submits() {
    let dir = crate::scratch::Scratch::reserved("strategy-submit");

    let engine = engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: None,
            underlying_symbol: None,
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: INTERVAL.into(),
            strategy: Box::new(AlwaysSubmitStrategy { calls: Arc::clone(&calls) }).into(),
        }),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 1_000, // large: keep this scenario to just the shutdown Snapshot
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);

    handle
        .tick_sender()
        .quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: quote_tick(1),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("core alive");

    handle.shutdown_and_join();
    assert!(calls.load(Ordering::Relaxed) >= 1, "sanity: the strategy hook must have run");

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let expected_mount_id = mount_id_with(None, VENUE.word(), SYMBOL, INTERVAL);
    let submits: Vec<(&vike_model::MountId, &OrderIntent)> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::StrategySubmit { mount_id, intent, .. } => Some((mount_id, intent)),
            _ => None,
        })
        .collect();
    assert!(
        !submits.is_empty(),
        "expected >=1 JournalRecord::StrategySubmit among {} journal record(s), got none",
        recs.len()
    );
    let (mount_id, intent) = submits[0];
    assert_eq!(
        mount_id.name(),
        expected_mount_id,
        "mount_id must be the runtime's derived mount id"
    );
    assert_matches!(
        intent, OrderIntent::Submit(req) if req.symbol == SYMBOL && req.side == 1,
        "expected an OrderIntent::Submit for {SYMBOL}, got {intent:?}"
    );
}

/// Portfolio-observer PR-5 T4 regression guard: a `MountState::Pending` mount's discarded submit
/// must never reach the journal. Mirrors `drain_broker_journals_strategy_submits`'s spawn+journal
/// harness above, but with `CoreConfig::readiness_gate: true` and no price for the symbol yet, so
/// the mount starts `Pending` (`crates/vike-core/src/runtime/cold/assemble.rs`'s `assemble_core` seeds
/// every mount `Pending` when the gate is on). The FIRST quote both primes the price board
/// (the `set_mark` in `crates/vike-core/src/runtime/hot/hooks.rs`'s `drive_strategy_tick`)
/// AND fires the strategy hook, buffering a submit — but `drain_broker` reads
/// `self.mount_states[mount_index]` as of the START of that SAME dispatch, which is still
/// `Pending` (the readiness boundary probe re-runs only AFTER `self.handle()` returns,
/// `crates/vike-core/src/runtime/cold/run_loop.rs`'s `CoreThread::run`), so the buffered submit is
/// discarded right there, BEFORE `apply_strategy_intent` — the journal-write site — is ever
/// reached (`crates/vike-core/src/runtime/hot/broker_drain.rs`'s `drain_broker` doc). This
/// mirrors `readiness_gate_wiring.rs`'s
/// `readiness_gate_flips_via_real_run_loop_boundary_probe`, which asserts the same discard via
/// `handle.snapshot().orders.len() == 0`; this test adds the journal-side assertion that gap
/// leaves untested. Sending exactly ONE quote then shutting down immediately (never poking a
/// second time) keeps the mount's only buffered submit inside that discarded window — the boundary
/// probe flips the mount `Ready` only AFTER this dispatch, and no further quote ever arrives to
/// drain a second submit — so the journal must show zero `JournalRecord::StrategySubmit` records.
#[test]
fn pending_mount_discards_submit_before_it_reaches_the_journal() {
    let dir = crate::scratch::Scratch::reserved("pending-strategy-submit");

    let engine = engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        readiness_gate: true,
        strategy: Some(mount_of(
            VENUE,
            SYMBOL,
            INTERVAL,
            Box::new(AlwaysSubmitStrategy { calls: Arc::clone(&calls) }),
        )),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 1_000, // large: keep this scenario to just the shutdown Snapshot
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);

    // The ONE quote this test sends both primes the price board and fires the strategy hook, but
    // the mount is still Pending as of THIS dispatch, so drain_broker discards the buffered submit.
    // Do not send a second quote: by then the boundary probe has flipped the mount Ready, and a
    // second submit would land + journal, which is not what this test pins.
    handle
        .tick_sender()
        .quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: quote_tick(1),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("core alive");
    let snap = settle(&handle);
    assert!(calls.load(Ordering::Relaxed) >= 1, "sanity: the strategy hook must have run");
    assert_eq!(
        snap.orders.len(),
        0,
        "sanity: the FIRST quote's submit must be discarded while the mount is still Pending"
    );

    handle.shutdown_and_join();

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let submits = recs.iter().filter(|r| matches!(r, JournalRecord::StrategySubmit { .. })).count();
    assert_eq!(submits, 0, "a Pending mount's discarded submit must never reach the journal");
}

// ---------------------------------------------------------------------------------------------
// The DEFAULT account on a JOURNALED command
// ---------------------------------------------------------------------------------------------

/// ⚠ **A documented, gate-approved wire value used to KILL the fold thread, and this is the gate
/// for it.**
///
/// `vike_model::accounts::account_keys::AccountLabel`'s `Serialize` returns `Err` for
/// `AccountLabel::Default`, deliberately: `DEFAULT` is exactly the spelling `AccountLabel::parse`
/// refuses, so emitting it would produce a document that type cannot read back. Every other carrier
/// of the label obeys that by rendering the default account as an ABSENT field —
/// `vike_execution::VenueBlock::account` is filled that way by `vike_core::snapshot::build`, which says
/// so in those words and filters with `!l.is_default()`.
///
/// `vike_model::OrderRequest::account` is the FIRST carrier that cannot: `Some(Default)` and `None`
/// route DIFFERENTLY (on a two-account venue the first reaches the unlabelled book and the second
/// is refused as ambiguous), and the spec's §8 ruling 1 requires the journal to carry which account
/// an order was for. So the field had to gain a REPRESENTATION that round-trips — it renders
/// through `AccountLabel`'s `Display` and reads back through `parse_wire_account`, the one parser
/// that admits `DEFAULT` — rather than a value the journal could omit.
///
/// Before that, a journaling daemon that accepted `{"account":"DEFAULT"}` (which
/// `vike_tradehub`'s `account_refusal` PASSES by design on a single-account node — the bare venue
/// id IS that account's route key) reached `serde_json::to_vec(…).expect("JournalRecordRef
/// serializes")` and panicked. The core died and every later command answered `Gone`.
///
/// ⚠ **This drives the REAL writer, not the serializer**, because the defect is not that a
/// serializer returns `Err` — it is supposed to — but that a live command path reaches an
/// `.expect` on it. It asserts the WRITE-AHEAD `Command` record and the `MintedSubmit` record, which
/// are two different serialization sites for the same field, and it reads the account back rather
/// than merely counting records: a representation that wrote something unparseable would satisfy a
/// count and fail the replay this journal exists for.
#[test]
fn a_submit_naming_the_default_account_journals_and_reads_back() {
    let dir = crate::scratch::Scratch::reserved("acct-default");
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 1 },
            snapshot_every: 1_000,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);

    // TWO submits, because the two records have DIFFERENT triggers and each is its own
    // serialization of this field. The write-ahead `Command` is written for every command; the
    // `MintedSubmit` is written ONLY when the runtime MINTED the order client id, i.e. for an EMPTY-order-client-id
    // submit (`apply_intent`'s `if minted` guard) — so an explicit-order-client-id order alone would never
    // reach the second site and a test asserting it would be measuring the wrong thing.
    let mut named = order_request("op-default");
    named.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(named))));

    let mut minted = order_request("");
    minted.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(minted))));

    // No wait: `shutdown_and_join` is lossless on the SAME ingest lane, so both submits ahead of it
    // are folded (and journaled write-ahead) before the core thread is joined.
    handle.shutdown_and_join();

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();

    // (1) the WRITE-AHEAD `Command` record — what `append_command` serializes, the site the panic was
    //     reported at.
    let write_ahead = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::Command {
                message: Ingest::Command(Command::Order(OrderIntent::Submit(req))),
                ..
            } if req.order_client_id == key("op-default") => Some(req.clone()),
            _ => None,
        })
        .expect(
            "the write-ahead Command record must exist — an absent one means the fold thread died \
             serializing it, which is the defect",
        );
    assert_eq!(
        write_ahead.account,
        Some(vike_model::accounts::account_keys::AccountLabel::Default),
        "…and it must READ BACK as the DEFAULT account, not as an absent field: `Some(Default)` \
         and `None` route differently, so a journal that collapsed them could not be reconciled"
    );

    // (2) the MintedSubmit record — `append_minted_submit`, a SECOND serialization of the same
    //     field from a different record type, written for the EMPTY-order-client-id submit above.
    let minted = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::MintedSubmit { request: req, .. } => Some(req.clone()),
            _ => None,
        })
        .expect("the minted-submit record must exist too — it serializes the OrderRequest again");
    assert_eq!(
        minted.account,
        Some(vike_model::accounts::account_keys::AccountLabel::Default),
        "the second site must agree with the first"
    );
    assert!(
        !minted.order_client_id.is_empty(),
        "sanity: this record exists BECAUSE the runtime minted the order client id — an empty one here would \
         mean the record was written from some other path and proves nothing about `if minted`"
    );

    // (3) …and the core survived to write BOTH. Under the defect the very first serialization
    //     killed the fold thread, so the second submit was never folded at all and every later
    //     command answered `Gone`.
    assert_eq!(
        recs.iter()
            .filter(|r| matches!(
                r,
                JournalRecord::Command {
                    message: Ingest::Command(Command::Order(OrderIntent::Submit(_))),
                    ..
                }
            ))
            .count(),
        2,
        "both submits reached the journal: the fold thread was alive for the second one"
    );
}

/// ⚠ **The same gate for the three risk-REDUCING verbs, which grew the same field.**
///
/// `OrderIntent::MassCancel`, `Flatten` and `MarketExit` carry an `account` now, and the daemon
/// edge admits `"account":"DEFAULT"` on them exactly as it does on a submit — the bare venue id is
/// that account's route key, so `vike_tradehub`'s `account_refusal` passes it. Each intent rides
/// the write-ahead `Command` record inside `Ingest::Command`, so a field serialized through
/// `AccountLabel`'s own impls would reach the journal writer's `.expect` on the one value those
/// impls refuse, and kill the fold thread from the operator's panic button. That is the incident
/// `a_submit_naming_the_default_account_journals_and_reads_back` records, one verb family along.
///
/// Drives the REAL writer, reads EACH record back, and asserts the account survives as `DEFAULT`
/// rather than as an absent field — `Some(Default)` narrows to the unlabelled book while `None`
/// fans out over every account, so a journal that collapsed them would replay a different reach.
#[test]
fn a_reducing_verb_naming_the_default_account_journals_and_reads_back() {
    let dir = crate::scratch::Scratch::reserved("acct-default-reduce");
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 1 },
            snapshot_every: 1_000,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);

    let default = || Some(vike_model::accounts::account_keys::AccountLabel::Default);
    handle.send_command(Command::Order(OrderIntent::MassCancel {
        venue: Some(VENUE),
        symbol: None,
        account: default(),
    }));
    handle.send_command(Command::Order(OrderIntent::Flatten {
        venue: VENUE,
        symbol: SYMBOL.into(),
        account: default(),
    }));
    handle.send_command(Command::Order(OrderIntent::MarketExit {
        venue: Some(VENUE),
        account: default(),
    }));

    // No wait: `shutdown_and_join` is lossless on the SAME ingest lane, so the three verbs ahead of
    // it are folded (and journaled write-ahead) before the core thread is joined.
    handle.shutdown_and_join();

    let recs =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let accounts: Vec<(&str, Option<vike_model::accounts::account_keys::AccountLabel>)> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::Command { message: Ingest::Command(Command::Order(intent)), .. } => {
                match intent {
                    OrderIntent::MassCancel { account, .. } => Some(("mass_cancel", *account)),
                    OrderIntent::Flatten { account, .. } => Some(("flatten", *account)),
                    OrderIntent::MarketExit { account, .. } => Some(("market_exit", *account)),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        accounts,
        vec![("mass_cancel", default()), ("flatten", default()), ("market_exit", default())],
        "all three write-ahead records must exist — an absent one means the fold thread died \
         serializing it — and each must READ BACK as the DEFAULT account, not as an absent field"
    );
}

/// `CoreHandle::journal_durable_watch` is the core journal's OWN watch (the execution stream's bound): after a
/// sync its mark has moved past a record the core appended, and `vike_journal::read_durable_since` hands that
/// record back. A core with no journal has no watch.
#[test]
fn the_journal_durable_watch_reports_a_durable_mark_after_a_sync() {
    let dir = crate::scratch::Scratch::reserved("durable-watch");
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    );
    let watch = handle.journal_durable_watch().expect("a journalled core hands out its watch");
    let before = watch.durable_mark();
    // Read with nothing acknowledged yet (`None`), so the journal's first record counts too.
    handle.event_sender().blocking_send(fill("", "durable-0", 1.0, 100.0)).unwrap();

    // The fold appends on its own thread, so ask again until a sync covers the fill's write-ahead record.
    let is_the_fill = |r: &JournalRecord| {
        matches!(r, JournalRecord::Command { message: Ingest::Event(Event::Fill(f)), .. }
            if f.trade_id == "durable-0")
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        watch.request_sync();
        let durable = vike_journal::read_durable_since(
            &dir,
            None,
            &watch,
            64,
            &vike_order_sessions::test_support::table(),
        )
        .unwrap();
        if durable.iter().any(is_the_fill) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no sync made the fill durable: {:?}",
            watch.durable_mark()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(watch.durable_mark() > before, "the mark moved past the appended fill");
    handle.shutdown_and_join();

    let bare = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        CoreConfig::default(),
    );
    assert!(bare.journal_durable_watch().is_none(), "no journal, no watch");
    bare.shutdown_and_join();
}

/// **An idle core whose journal write thread fails every write settles its cadence `Snapshot` once and parks**, rather
/// than spin until its next message. The write thread retries a failed hand-off before it would encode the
/// `Snapshot`, so it never takes it up; past its short wait the idle core encodes it itself. Measured as th-core's
/// time on a CPU across a quiet half second (`/proc`), and the `Snapshot` keeps its place: the sequences run on
/// unbroken and the exit `Snapshot` follows it.
#[cfg(target_os = "linux")]
#[test]
fn an_idle_core_whose_write_thread_fails_settles_its_snapshot_and_parks() {
    const FILLS: usize = 200;
    const QUIET: Duration = Duration::from_millis(500);
    let dir = crate::scratch::Scratch::reserved("idle-failing-writer");
    let core_thread = Arc::new(std::sync::OnceLock::<std::path::PathBuf>::new());
    let dequeued = Arc::new(AtomicUsize::new(0));
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            // the fills fill segment 0 well before the `Snapshot`, so the write thread is stuck at the roll by then
            file: vike_journal::JournalFileConfig { segment_bytes: 16 * 1024, flush_every: 8 },
            snapshot_every: FILLS as u64,
        }),
        on_dequeued: Some(Box::new({
            let (core_thread, dequeued) = (Arc::clone(&core_thread), Arc::clone(&dequeued));
            move |_: &Ingest| {
                core_thread.get_or_init(|| std::fs::read_link("/proc/thread-self").unwrap());
                dequeued.fetch_add(1, Ordering::Release);
            }
        })),
        ..CoreConfig::default()
    };
    let handle = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    );
    // The next segment cannot be opened (a directory holds its name): every retry of the roll fails.
    let blocker = dir.join("journal-00000001.vjl");
    std::fs::create_dir(&blocker).unwrap();
    let sender = handle.event_sender();
    for i in 0..FILLS {
        sender.blocking_send(fill("", &format!("t{i}"), 1.0, 100.0)).unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while dequeued.load(Ordering::Acquire) < FILLS {
        assert!(std::time::Instant::now() < deadline, "the core never dequeued the fills");
        std::thread::yield_now();
    }
    let schedstat =
        std::path::Path::new("/proc").join(core_thread.get().unwrap()).join("schedstat");
    let on_cpu_ns = || -> u64 {
        let line = std::fs::read_to_string(&schedstat).unwrap();
        line.split_whitespace().next().unwrap().parse().unwrap()
    };
    let before = on_cpu_ns();
    std::thread::sleep(QUIET);
    let spent = Duration::from_nanos(on_cpu_ns() - before);
    // The write thread recovers, so the stop drains it.
    std::fs::remove_dir(&blocker).unwrap();
    handle.send_command(Command::Shutdown);
    handle.shutdown_and_join();

    assert!(
        spent < QUIET / 10,
        "th-core was on a CPU {spent:?} of a quiet {QUIET:?}: it spun on the Snapshot instead of parking"
    );
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let sequences: Vec<u64> = records.iter().map(vike_journal::record_sequence).collect();
    let first = sequences[0];
    assert_eq!(sequences, (first..first + records.len() as u64).collect::<Vec<_>>(), "unbroken");
    assert_matches!(
        &records[records.len() - 2..],
        [JournalRecord::Snapshot { .. }, JournalRecord::Snapshot { .. }],
        "the cadence Snapshot at its place, then the exit one"
    );
}
