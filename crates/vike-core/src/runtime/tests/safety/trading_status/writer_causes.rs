//! The cause each writer leaves, row by row, the fold's precedence, and a mount's latch and legs.

use super::*;
use vike_order_sessions::OrderSessions;

/// **Rows 1 and 4.** The node-wide word (and the profile's initial state, which is that word) reads `Operator` on every
/// engine, and the node-wide `resume` clears it.
#[test]
fn node_halt_is_operator_on_every_engine_and_resume_clears_it() {
    let mut c = two(CoreConfig::default());
    assert_eq!((said(&c, 0), said(&c, 1)), ((Active, None), (Active, None)));
    command(&mut c, Command::SetTradingState(Halted));
    assert_eq!(said(&c, 0), (Halted, Some(Cause::Operator)));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::Operator)));
    command(&mut c, Command::SetTradingState(Reducing));
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::Operator)));
    command(&mut c, Command::SetTradingState(Active));
    assert_eq!((said(&c, 0), said(&c, 1)), ((Active, None), (Active, None)));
}

/// **Rows 2 and 10.** An account's own word reads `OperatorAccount` on that engine alone; the drawdown latch reads
/// `DrawdownLatch`, and an account word the latch clamps reads the latch, the cause of the floor it landed at.
#[test]
fn an_account_word_is_operator_account_and_a_clamped_one_reads_the_latch() {
    let mut c = two(CoreConfig::default());
    account(&mut c, ALT.word(), Halted);
    assert_eq!(said(&c, 1), (Halted, Some(Cause::OperatorAccount)));
    assert_eq!(said(&c, 0), (Active, None), "the other account is not touched");

    c.raise_trading_state(Reducing); // the drawdown latch
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::DrawdownLatch)));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::OperatorAccount)), "the stricter word stands");

    account(&mut c, ALT.word(), Active);
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::DrawdownLatch)), "clamped at the latch");
}

/// **Row 3.** A held twin reads `AccountHold`; a node-wide halt over it reads the operator's; the hold's floor is what a
/// node-wide `resume` leaves, and the release restores `Active`.
#[test]
fn a_held_twin_reads_account_hold_and_the_release_restores() {
    let mut c = two(CoreConfig::default());
    let hold = |hold| Command::HoldAccount {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        hold,
    };
    command(&mut c, hold(true));
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AccountHold)));
    command(&mut c, Command::SetTradingState(Halted));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::Operator)));
    command(&mut c, Command::SetTradingState(Active));
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AccountHold)), "the hold's floor stays");
    command(&mut c, hold(false));
    assert_eq!(said(&c, 1), (Active, None));
}

/// **Row 5.** An engine assembled in a stricter state than `Active` (what the boot restore leaves) reads `Restored`; when
/// every engine came up so, the node's floor is the restore's too.
#[test]
fn an_engine_assembled_in_a_stricter_state_reads_restored() {
    let mut halted = alt_engine();
    halted.trading_state = Halted;
    let (c, _) = two_at(CoreConfig::default(), halted);
    assert_eq!(said(&c, 1), (Halted, Some(Cause::Restored)));
    assert_eq!(said(&c, 0), (Active, None));

    let mut halted = alt_engine();
    halted.trading_state = Halted;
    let mut primary = engine_on(SIM, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    primary.trading_state = Halted;
    let c = core_of(primary, vec![(1.0, halted)], CoreConfig::default());
    assert_eq!(
        (said(&c, 0), said(&c, 1)),
        ((Halted, Some(Cause::Restored)), (Halted, Some(Cause::Restored)))
    );
}

/// **Row 6.** The silence dead-man's trip reads `SilenceDeadman` on every engine; the HALT file it writes, once the mirror
/// says so, reads `HaltFile` (both stand at `Halted` and lift by the operator: the cause declared later wins), which
/// is what lifts it last (`rm`, after the operator's `resume`).
#[test]
fn the_silence_dead_man_reads_silence_deadman() {
    let mut c = two(CoreConfig {
        deadman: Some(DeadManSilenceConfig {
            timeout: std::time::Duration::from_millis(1000),
            action: DeadManAction::CancelAllAndHalt,
            halt_file: None,
        }),
        ..Default::default()
    });
    c.cold.deadman.get_mut().expect("armed").observe(0);
    c.sweep_deadman(5_000);
    assert_eq!(said(&c, 0), (Halted, Some(Cause::SilenceDeadman)));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::SilenceDeadman)));
    fact(&mut c, Fact::HaltFile { engaged: true });
    assert_eq!(said(&c, 1), (Halted, Some(Cause::HaltFile)));
    command(&mut c, Command::SetTradingState(Active));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::HaltFile)), "a resume alone leaves the file's");
    fact(&mut c, Fact::HaltFile { engaged: false });
    assert_eq!(said(&c, 1), (Active, None));
}

/// Two accounts, the primary's venue watched by the link dead-man (one second's grace).
fn link_watched() -> Core {
    two(CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action: DeadManAction::CancelAllAndHalt,
            venues: [SIM].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    })
}

/// The primary venue's price stream as its feed says it.
fn feed(c: &mut Core, status: FeedStatus) {
    c.dispatch(Ingest::StreamStatus(Box::new(StreamStatusUpdate {
        venue: SIM,
        symbol: "BTCUSDT".into(),
        stream: vike_model::StreamWord::Lane(vike_model::StreamLabel::Depth),
        status,
    })));
}

/// **Row 7.** A link dead-man trip reads `LinkDeadman` on that venue's engine alone; its release, even on an account that
/// has had a pass, waits for NO pass: the release proves nothing lost (a lost price stream loses no fill, and a trade
/// link that lost events says `EventsMissed` itself).
#[test]
fn a_link_trip_halts_only_that_venue_and_its_release_waits_for_no_pass() {
    let mut c = link_watched();
    pass(&mut c, SIM.word(), 0);
    feed(&mut c, FeedStatus::Disconnected);
    c.sweep_link_deadman(2_000);
    assert_eq!(said(&c, 0), (Halted, Some(Cause::LinkDeadman)));
    assert_eq!(said(&c, 1), (Active, None), "another venue keeps trading");

    feed(&mut c, FeedStatus::Live);
    c.sweep_link_deadman(3_000);
    assert_eq!(c.hot.engine.trading_state, Active, "the engine is released");
    assert_eq!(said(&c, 0), (Active, None), "and waits for no pass");
}

/// **Row 8.** The panic safe state reads `Fault` (restart only), and a node-wide `resume` cannot clear it.
#[test]
fn a_panic_reads_fault_and_a_resume_cannot_clear_it() {
    let mut c = two(CoreConfig::default());
    c.enter_safe_state("boom".to_string());
    assert_eq!(
        (said(&c, 0), said(&c, 1)),
        ((Halted, Some(Cause::Fault)), (Halted, Some(Cause::Fault)))
    );
    command(&mut c, Command::SetTradingState(Active));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::Fault)));
}

/// **Row 9.** The journal fence's halt reads `JournalFence`.
#[test]
fn an_unwritable_journal_reads_journal_fence() {
    let mut c = two(CoreConfig::default());
    c.halt_for_unwritable_journal();
    assert_eq!(
        (said(&c, 0), said(&c, 1)),
        ((Halted, Some(Cause::JournalFence)), (Halted, Some(Cause::JournalFence)))
    );
}

/// **Row 11.** A latched mount reads `MountBudgetLatch` and its engine does not; a leg of it on another engine reads the
/// same latch over that engine's status; a node-wide halt is stricter than the latch.
#[test]
fn a_latched_mount_reads_the_budget_latch_and_its_engine_is_untouched() {
    let mount = crate::testkit::mount_of(SIM, "BTCUSDT", "1m", Box::new(Idle));
    let mut c = two(CoreConfig { strategy: Some(mount), ..Default::default() });
    assert_eq!(mount_said(&c, 0), (Active, None));
    c.hot.mount_latched[0] = true; // what `latch_mount` writes
    c.refresh_status();
    assert_eq!(mount_said(&c, 0), (Reducing, Some(Cause::MountBudgetLatch)));
    assert_eq!(said(&c, 0), (Active, None), "the engine's own status is untouched");
    let leg = c.leg_status(0, 1).expect("a leg on the other engine");
    assert_eq!((leg.state(), leg.cause()), (Reducing, Some(Cause::MountBudgetLatch)));
    command(&mut c, Command::SetTradingState(Halted));
    assert_eq!(mount_said(&c, 0), (Halted, Some(Cause::Operator)));
}

/// **Row 13.** The HALT file's fact halts every engine with `HaltFile` and writes no engine's `trading_state` (the
/// RiskGate and a replay keep judging the journaled state); its removal lifts it.
#[test]
fn the_halt_file_fact_halts_every_engine_without_touching_trading_state() {
    let mut c = two(CoreConfig::default());
    fact(&mut c, Fact::HaltFile { engaged: true });
    assert_eq!(
        (said(&c, 0), said(&c, 1)),
        ((Halted, Some(Cause::HaltFile)), (Halted, Some(Cause::HaltFile)))
    );
    assert_eq!(own_states(&c), [Active, Active], "no fact writes an engine's state");
    fact(&mut c, Fact::HaltFile { engaged: false });
    assert_eq!((said(&c, 0), said(&c, 1)), ((Active, None), (Active, None)));
}

/// **Row 14.** An account armed with its orders held reads `OrdersHeld` (its own cause, never inside
/// `AccountNotRunning`); a fact for an account the core runs no engine for changes nothing.
#[test]
fn an_orders_held_engine_reads_orders_held_and_an_unknown_key_is_ignored() {
    let mut c = two(CoreConfig::default());
    fact(
        &mut c,
        Fact::OrdersHeld {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    assert_eq!(said(&c, 1), (Halted, Some(Cause::OrdersHeld)));
    assert_eq!(said(&c, 0), (Active, None));
    fact(
        &mut c,
        Fact::OrdersHeld { route_key: vike_execution::testing::account_key("sim#NOBODY") },
    );
    assert_eq!(said(&c, 0), (Active, None));
    assert_eq!(own_states(&c), [Active, Active]);
}

/// The second account listed NOT RUNNING: its rows went inactive.
fn stopped_alt() -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            ALT.word(),
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "account inactive".to_string(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }
}

/// **Row 18.** A stopped account reads `AccountStopped`, whatever its own ladder says.
#[test]
fn a_stopped_account_reads_account_stopped() {
    let mut c = two(CoreConfig::default());
    c.apply_account_change(AccountChange::StopEngine { not_running: stopped_alt() }, 0);
    assert_eq!(said(&c, 1), (Halted, Some(Cause::AccountStopped)));
    assert_eq!(said(&c, 0), (Active, None));
}

/// **A mount hears the account its leg trades** (decision 0305 verdict 3, a leg on another account of decision 0293):
/// an xEMM maker on one account whose hedge account halts is halted by it, the route that says it named, while its own
/// account trades on.
#[test]
fn a_mount_hears_the_halt_of_the_account_its_leg_trades() {
    let mut mount = crate::testkit::mount_of(SIM, "BTCUSDT", "1m", Box::new(Idle));
    mount.symbols = vec![MountLeg::at("ETHUSDT", ALT)]; // the hedge, under its own name
    let mut c = two(CoreConfig { strategy: Some(mount), ..Default::default() });
    assert_eq!(c.hot.status.mount_legs, [vec![1]], "the leg books on the other account's engine");
    assert_eq!(mount_said(&c, 0), (Active, None));
    fact(
        &mut c,
        Fact::OrdersHeld {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    assert_eq!(mount_said(&c, 0), (Halted, Some(Cause::OrdersHeld)), "leg B's account halted");
    let alt = vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT);
    assert_eq!(c.mount_status(0).expect("a mount").route(), Some(alt), "the route that says it");
    assert_eq!(said(&c, 0), (Active, None), "the mount's own account still trades");
    let leg = c.leg_status(0, 1).expect("the leg's route");
    assert_eq!((leg.state(), leg.cause()), (Halted, Some(Cause::OrdersHeld)));
}

/// **A mount follows its account across a stop and a start**: stopped, it reads `AccountStopped`; started again as a
/// new engine, the mount is bound to it and reads what that engine reads, the tombstone staying stopped.
#[test]
fn a_mount_on_a_stopped_account_reads_account_stopped_then_follows_the_new_engine() {
    let mount = crate::testkit::mount_of(ALT, "BTCUSDT", "1m", Box::new(Idle));
    let mut c = two(CoreConfig { strategy: Some(mount), ..Default::default() });
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert_eq!(c.hot.mount_engine, vec![1]);
    c.apply_account_change(AccountChange::StopEngine { not_running: stopped_alt() }, 10);
    assert_eq!(mount_said(&c, 0), (Halted, Some(Cause::AccountStopped)));
    c.apply_account_change(AccountChange::add_engine(1.0, alt_engine()), 20);
    assert_eq!(c.hot.mount_engine, vec![2], "the mount follows its account");
    assert_eq!(mount_said(&c, 0), (Active, None));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::AccountStopped)), "the tombstone stays stopped");
}

/// **`trade venue resume`** releases a link dead-man's halt (forced while the link is still down) and the status
/// follows: no pass is waited for.
#[test]
fn an_operator_venue_resume_lifts_the_link_deadman() {
    let mut c = link_watched();
    pass(&mut c, SIM.word(), 0);
    feed(&mut c, FeedStatus::Disconnected);
    c.sweep_link_deadman(2_000);
    assert_eq!(said(&c, 0), (Halted, Some(Cause::LinkDeadman)));
    command(&mut c, Command::ResumeVenue { venue: SIM, force: true });
    assert_eq!(c.hot.engine.trading_state, Active, "the operator released it");
    assert_eq!(said(&c, 0), (Active, None));
}

/// **A hold on a link-held engine**: the link's halt is what the account reads while it holds (stricter than the hold);
/// the link's release lands on the hold's floor (`AccountHold`), and the hold's release on `Active`.
#[test]
fn a_hold_under_a_link_halt_reads_the_link_then_the_hold() {
    let mut c = link_watched();
    feed(&mut c, FeedStatus::Disconnected);
    c.sweep_link_deadman(2_000);
    let hold = |hold| Command::HoldAccount {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(SIM),
        hold,
    };
    command(&mut c, hold(true));
    assert_eq!(said(&c, 0), (Halted, Some(Cause::LinkDeadman)), "the link's halt is stricter");
    feed(&mut c, FeedStatus::Live);
    c.sweep_link_deadman(3_000);
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AccountHold)), "released onto the hold's floor");
    command(&mut c, hold(false));
    assert_eq!(said(&c, 0), (Active, None));
}

/// **The two panic arms**: a teardown that panicked halts the primary with `Fault`, and so does a publish that
/// panicked (here its repaint hook), the other account keeping its own status in both.
#[test]
fn a_panicked_teardown_and_a_panicked_publish_read_fault_on_the_primary() {
    let mut c = two(CoreConfig::default());
    c.teardown_panicked();
    assert_eq!((said(&c, 0), said(&c, 1)), ((Halted, Some(Cause::Fault)), (Active, None)));

    let mut c = two(CoreConfig {
        repaint: Some(Box::new(|| panic!("the repaint hook panicked"))),
        ..Default::default()
    });
    let _ = publish_now(&mut c);
    assert!(c.cold.fault.is_some(), "the publish panicked");
    assert_eq!((said(&c, 0), said(&c, 1)), ((Halted, Some(Cause::Fault)), (Active, None)));
}
