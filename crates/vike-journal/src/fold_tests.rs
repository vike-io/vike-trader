//! White-box tests of [`fold_conditionals`] — the pure membership fold behind
//! re-arm-on-restore. The end-to-end restore is gated in `crates/vike-core/tests/journal/conditional_journal.rs`;
//! these pin the per-record semantics (add / remove / mass-cancel scoping) in isolation.

use super::*;
use crate::OrderEmulationRecord;
use vike_model::EventRingCursor;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

fn arm(
    arm_id: &str,
    venue: &str,
    symbol: &str,
    price: Option<f64>,
) -> JournalSnapshotOrderEmulationArm {
    JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key(arm_id),
        terms: OrderEmulationRecord {
            venue: Venue::from_word(venue).expect("a roster venue"),
            symbol: symbol.into(),
            side: -1,
            qty: 1.0,
            price,
            trail: price.is_none().then_some(5.0),
            extreme: price.is_none().then_some(100.0),
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: None,
        mount_id: None,
    }
}

fn armed_rec(seq: u64, c: &JournalSnapshotOrderEmulationArm) -> JournalRecord {
    JournalRecord::OrderEmulationArmed {
        sequence: seq,
        now_ms: seq as i64,
        arm_id: c.arm_id,
        resolved: c.terms.clone(),
    }
}

fn fire_rec(seq: u64, arm_id: &str) -> JournalRecord {
    JournalRecord::OrderEmulationFire {
        sequence: seq,
        now_ms: seq as i64,
        arm_id: vike_order_sessions::test_support::key(arm_id),
        trigger_price: 0.0,
        request: OrderRequest::default(),
        route_key: None,
    }
}

fn disarm_rec(seq: u64, arm_id: &str) -> JournalRecord {
    JournalRecord::OrderEmulationDisarmed {
        sequence: seq,
        now_ms: seq as i64,
        arm_id: vike_order_sessions::test_support::key(arm_id),
    }
}

pub(super) fn cmd(seq: u64, intent: vike_model::OrderIntent) -> JournalRecord {
    JournalRecord::Command {
        sequence: seq,
        now_ms: seq as i64,
        message: Ingest::Command(vike_execution::Command::Order(intent)),
    }
}

fn ids(books: &[JournalSnapshotOrderEmulationArm]) -> Vec<String> {
    let table = vike_order_sessions::test_support::table();
    books.iter().map(|c| table.render(c.arm_id).as_str().to_owned()).collect()
}

#[test]
fn armed_adds_fire_and_disarm_remove_in_record_order() {
    let base = vec![arm("a0", "sim", "BTC", None), arm("a1", "sim", "BTC", Some(95.0))];
    let a2 = arm("a2", "sim", "BTC", Some(90.0));
    let tail = vec![
        fire_rec(10, "a0"),   // the live session consumed a0 (the replay core never would)
        armed_rec(11, &a2),   // armed after the base Snapshot
        disarm_rec(12, "a1"), // disarmed after the base Snapshot
    ];
    let (books, armed_count) = fold_conditionals(base, &tail);
    assert_eq!(ids(&books), vec!["a2"], "fire and disarm removed; the tail arm added");
    assert_eq!(books[0].terms.price, Some(90.0), "the ARM record's resolved terms carried");
    assert_eq!(armed_count, 1);
}

/// A crash-tail arm keeps the operator's explicit id its `OrderEmulationArmed` record carries (decision 0207's
/// amendment of 2026-11-26), so a restore from the record ties it as the live core did.
#[test]
fn a_tail_arm_keeps_the_operators_id_its_record_carries() {
    let mut named = arm("a2", "sim", "BTC", Some(90.0));
    named.terms.order_client_id = Some(key("opstop1"));
    let (books, _) = fold_conditionals(Vec::new(), &[armed_rec(11, &named)]);
    assert_eq!(books[0].terms.order_client_id, Some(key("opstop1")));
}

#[test]
fn tail_arms_keep_record_order_which_is_fire_order() {
    let a2 = arm("a2", "sim", "BTC", Some(90.0));
    let a3 = arm("a3", "sim", "BTC", Some(85.0));
    let (books, _) = fold_conditionals(
        vec![arm("a0", "sim", "BTC", Some(95.0))],
        &[armed_rec(1, &a2), armed_rec(2, &a3)],
    );
    assert_eq!(ids(&books), vec!["a0", "a2", "a3"], "base first, tail in record order");
}

#[test]
fn mass_cancel_scoping_matches_the_live_arm() {
    let base = || {
        vec![
            arm("a0", "sim", "BTC", Some(95.0)),
            arm("a1", "sim", "ETH", Some(90.0)),
            arm("a2", "binance", "BTC", Some(85.0)),
        ]
    };
    // global: everything clears
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(1, vike_model::OrderIntent::MassCancel { venue: None, symbol: None, account: None })],
    );
    assert!(books.is_empty(), "global mass-cancel clears every book");
    // venue-scoped: only that venue's arms clear
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(
            1,
            vike_model::OrderIntent::MassCancel {
                venue: Some(vike_model::Venue::Sim),
                symbol: None,
                account: None,
            },
        )],
    );
    assert_eq!(ids(&books), vec!["a2"], "venue scope clears only sim's arms");
    // (venue, symbol)-scoped: only the one book clears
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(
            1,
            vike_model::OrderIntent::MassCancel {
                venue: Some(vike_model::Venue::Sim),
                symbol: Some("BTC".into()),
                account: None,
            },
        )],
    );
    assert_eq!(ids(&books), vec!["a1", "a2"], "(venue, symbol) scope clears one book");
    // symbol without venue: the live no-op
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(
            1,
            vike_model::OrderIntent::MassCancel {
                venue: None,
                symbol: Some("BTC".into()),
                account: None,
            },
        )],
    );
    assert_eq!(ids(&books), vec!["a0", "a1", "a2"], "symbol-without-venue is ignored");
    // MarketExit: venue-scoped clear (its mass-cancel leg), None = all
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(
            1,
            vike_model::OrderIntent::MarketExit {
                venue: Some(vike_model::Venue::Sim),
                account: None,
            },
        )],
    );
    assert_eq!(ids(&books), vec!["a2"], "MarketExit clears its venue scope");
    let (books, _) = fold_conditionals(
        base(),
        &[cmd(1, vike_model::OrderIntent::MarketExit { venue: None, account: None })],
    );
    assert!(books.is_empty(), "venue-less MarketExit clears everything");
}

/// Three arms on two venues, and the label `ALT`, which both account-row tests below use.
fn account_row_base() -> Vec<JournalSnapshotOrderEmulationArm> {
    vec![
        arm("a0", "sim", "BTC", Some(95.0)),
        arm("a1", "sim", "ETH", Some(90.0)),
        arm("a2", "binance", "BTC", Some(85.0)),
    ]
}

fn alt_account() -> Option<vike_model::accounts::account_keys::AccountLabel> {
    Some(vike_model::accounts::account_keys::AccountLabel::Named("ALT".into()))
}

/// **An account named with NO venue folds as the live REFUSAL: nothing clears.** The live core
/// refuses the intent (`CoreThread::reduce_route_for_account`) instead of reading it as the
/// global clear. A fold that cleared everything would restore books the live session never
/// had, with every protective stop gone after a restart. The live side of this row is
/// `mount_account_tests`' `an_account_named_with_no_venue_is_refused_and_never_widened`, which
/// asserts the protection unchanged.
///
/// This is live-arm parity in both directions. The fold carries no route key, but it needs
/// none here: the live refusal does not depend on which accounts the core holds.
#[test]
fn a_reducing_verb_naming_an_account_and_no_venue_folds_as_the_live_refusal() {
    for venueless in [
        vike_model::OrderIntent::MassCancel { venue: None, symbol: None, account: alt_account() },
        vike_model::OrderIntent::MarketExit { venue: None, account: alt_account() },
    ] {
        let label = format!("{venueless:?}");
        let (books, _) = fold_conditionals(account_row_base(), &[cmd(1, venueless)]);
        assert_eq!(
            ids(&books),
            vec!["a0", "a1", "a2"],
            "{label}: an account with no venue is refused live, so it clears nothing here"
        );
    }
}

/// ⚠ **A venue-scoped labelled reduce folds as the VENUE clear. That matches the live arm for a
/// HELD account, and it is `fold_intent_scope`'s declared residual for an UNHELD one.** This
/// test pins both cases by name.
///
/// * **HELD account (parity).** This fold is single-engine by construction (`replay_from`
///   refuses a multi-engine base). On one engine, a held account's narrowed clear covers the
///   whole venue scope, because every arm resolves to the one engine there is.
/// * **UNHELD account (the residual, NOT parity).** The live core refuses the intent and clears
///   nothing, while this fold clears `sim`'s arms. The fold cannot tell the two cases apart:
///   `EngineSnapshot` carries no route key, so neither this fixture nor `fold_intent_scope` can
///   say which account the base engine holds. The assertion below pins that divergence as a
///   known residual, not as correct. When the base carries its route key, the unheld case must
///   FLIP to "clears nothing". That flip is the fix, not a regression.
///
/// **What this test does and does not witness.** It pins the fold's answer, including that a
/// labelled reduce never clears past its venue (`binance`'s arm survives). It does NOT witness the
/// account change itself. It passed while the fold still ignored the field, because the answer
/// is the account-less venue clear. The venue-less test above is the one that witnesses the
/// change.
#[test]
fn a_venue_scoped_labelled_reduce_folds_as_the_venue_clear_parity_only_for_a_held_account() {
    for scoped in [
        vike_model::OrderIntent::MassCancel {
            venue: Some(vike_model::Venue::Sim),
            symbol: None,
            account: alt_account(),
        },
        vike_model::OrderIntent::MarketExit {
            venue: Some(vike_model::Venue::Sim),
            account: alt_account(),
        },
    ] {
        let label = format!("{scoped:?}");
        let (books, _) = fold_conditionals(account_row_base(), &[cmd(1, scoped)]);
        assert_eq!(
            ids(&books),
            vec!["a2"],
            "{label}: the venue scope — the live answer for a HELD account on one engine, and the \
                 declared residual (the live core refuses and clears nothing) for an unheld one, \
                 which this fold cannot tell apart without the base engine's route key"
        );
    }
}

// ── the gateway door (journal v18) ────────────────────────────────────────────────────────────────

fn gateway_command(
    seq: u64,
    event: vike_model::events::Event,
    key: &str,
    c: EventRingCursor,
) -> JournalRecord {
    JournalRecord::Command {
        sequence: seq,
        now_ms: seq as i64,
        message: Ingest::GatewayEvent(Box::new(vike_execution::GatewayEvent {
            event,
            route_key: vike_execution::testing::account_key(key),
            cursor: c,
        })),
    }
}

fn cursor(gateway_epoch: u64, seq: u64) -> EventRingCursor {
    EventRingCursor { gateway_epoch, sequence: seq, timestamp_ms: seq as i64 }
}

fn canceled(order_client_id: &str) -> vike_model::events::Event {
    vike_model::events::Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 1,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })
}

/// **A terminal that came over a gateway ended its order**, for the crash tail's snap-only reading:
/// read as `Ingest::Event` only, the closed order would restore as resting until the first reconcile
/// pass found it gone. The plain door is the control, and a non-terminal over the gateway ends
/// nothing.
#[test]
fn a_terminal_over_the_gateway_ends_its_order_in_the_crash_tail() {
    let plain = JournalRecord::Command {
        sequence: 1,
        now_ms: 1,
        message: Ingest::Event(canceled("plain")),
    };
    let over_gateway = gateway_command(2, canceled("gw"), "sim", cursor(1, 1));
    let not_terminal = gateway_command(
        3,
        vike_model::events::Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: key("open"),
            venue_order_id: None,
            timestamp: 1,
        }),
        "sim",
        cursor(1, 2),
    );
    let facts = tail_facts(&[plain, over_gateway, not_terminal]);
    assert!(facts.ended(key("plain")), "the control");
    assert!(facts.ended(key("gw")), "the gateway door ends an order exactly as the plain one does");
    assert!(!facts.ended(key("open")), "an acceptance ends nothing");
}

/// **The restore's cursor fold**: the `Snapshot`'s cursor per account, advanced by the tail in journal
/// order through the one rule -- the larger `seq` inside an epoch, the later arrival across
/// epochs -- and an account with an engine joins in first-seen order. A tail with no gateway event
/// returns the `Snapshot`'s cursors untouched, and a plain event is no cursor.
#[test]
fn the_cursor_fold_takes_the_snaps_cursors_and_advances_them_over_the_tail() {
    let base = keyed(&[("sim", cursor(7, 10)), ("user", cursor(7, 3))]);
    let engines =
        [snap_of(Venue::Sim, None), snap_of(Venue::User, None), snap_of(Venue::Okx, None)];
    let fill = |tid: &str| {
        vike_model::events::Event::Fill(vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::new(tid).unwrap(),
            order_client_id: Default::default(),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 1.0,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".into(),
            timestamp: 1,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        })
    };
    assert_eq!(fold_gateway_cursors(&base, &engines, &[]), base, "no tail, no change");
    let plain =
        JournalRecord::Command { sequence: 1, now_ms: 1, message: Ingest::Event(fill("p")) };
    assert_eq!(fold_gateway_cursors(&base, &engines, &[plain]), base, "a plain event is no cursor");

    let tail = vec![
        gateway_command(1, fill("a"), "sim", cursor(7, 12)),
        gateway_command(2, fill("b"), "sim", cursor(7, 4)), // a straggler: never rewinds
        gateway_command(3, fill("c"), "okx", cursor(2, 1)), // an engine the Snapshot holds, no cursor yet
        gateway_command(4, fill("d"), "user", cursor(9, 1)), // a new epoch wins
    ];
    assert_eq!(
        fold_gateway_cursors(&base, &engines, &tail),
        keyed(&[("sim", cursor(7, 12)), ("user", cursor(9, 1)), ("okx", cursor(2, 1))])
    );
}

/// The cursors `rows` under their account keys (each read from its word).
fn keyed(
    rows: &[(&str, EventRingCursor)],
) -> Vec<(vike_model::accounts::account_keys::AccountRef, EventRingCursor)> {
    rows.iter()
        .map(|(word, cursor)| {
            let key = vike_model::accounts::account_keys::AccountRef::from_word(word);
            (key.expect("a key"), *cursor)
        })
        .collect()
}

/// An engine snapshot of `venue` answering to `route_key` (`None`: the venue's default account).
fn snap_of(venue: Venue, route_key: Option<&str>) -> vike_execution::EngineSnapshot {
    let mut e = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, venue, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_execution::testing::RecordingClient::<OrderSessions>::default(),
        venue,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    if let Some(key) = route_key {
        e.route_key = vike_execution::testing::account_key(key);
    }
    e.snapshot_state()
}

/// **W13b finding 3: a cursor may only advance over events an engine folded.** The refold builds its
/// replay core from the base `Snapshot`'s engines alone. An account armed AFTER that `Snapshot` (new account,
/// restart, trades, crash before the next checkpoint) has tail events no engine ever saw, and a cursor
/// past them tells the gateway they were applied: it would never send them again. Only the accounts the
/// `Snapshot` holds an engine for advance; the others keep the `Snapshot`'s cursor or have none.
#[test]
fn an_account_the_snap_holds_no_engine_for_gets_no_cursor_from_the_tail() {
    let fill = |tid: &str| {
        vike_model::events::Event::Fill(vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::new(tid).unwrap(),
            order_client_id: Default::default(),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 1.0,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".into(),
            timestamp: 1,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        })
    };
    // `sim` (default account) and `sim#ALT` (a labelled one) are in the Snapshot; `sim#LATER` was armed after.
    let engines = [snap_of(Venue::Sim, None), snap_of(Venue::Sim, Some("sim#ALT"))];
    let base = keyed(&[("sim", cursor(7, 10))]);
    let tail = vec![
        gateway_command(1, fill("a"), "sim", cursor(7, 11)),
        gateway_command(2, fill("b"), "sim#LATER", cursor(3, 1)),
        gateway_command(3, fill("c"), "sim#ALT", cursor(5, 4)),
        gateway_command(4, fill("d"), "sim#LATER", cursor(3, 2)),
    ];
    assert_eq!(
        fold_gateway_cursors(&base, &engines, &tail),
        keyed(&[("sim", cursor(7, 11)), ("sim#ALT", cursor(5, 4))]),
        "an engine in the Snapshot advances (its route key, the venue id for a default account); `sim#LATER` \
         has no engine, so its events were folded nowhere and it keeps no cursor"
    );

    // An account the Snapshot already held a cursor for, but no engine: unadvanced, not dropped.
    let base = keyed(&[("sim#LATER", cursor(3, 0))]);
    assert_eq!(
        fold_gateway_cursors(&base, &engines, &tail[1..2]),
        base,
        "the checkpoint's own cursor is all the restored state is at"
    );
}

/// An operator's journaled `Flatten` opens `closed_tail`'s forced-close window: its reduce-only market leg is in it, a
/// limit or another symbol's order is not, its leg's record keeps it open and a record its lowering never writes closes
/// it; the panic button's reaches every symbol.
#[test]
fn a_flatten_window_holds_its_legs_until_another_record() {
    let command = |intent| JournalRecord::Command {
        sequence: 1,
        now_ms: 0,
        message: Ingest::Command(vike_execution::Command::Order(intent)),
    };
    let flatten = command(vike_model::OrderIntent::Flatten {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    });
    let open = flatten_window(None, &flatten).expect("a Flatten opens it");
    let leg = OrderRequest {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 2.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    };
    assert!(open.holds_leg(&leg));
    let limit = OrderRequest { order_type: vike_model::OrderType::Limit, ..leg.clone() };
    assert!(!open.holds_leg(&limit), "a limit is no leg");
    assert!(!open.holds_leg(&OrderRequest { symbol: "ETHUSDT".into(), ..leg.clone() }));
    let minted = JournalRecord::MintedSubmit {
        sequence: 2,
        now_ms: 0,
        request: leg,
        route_key: None,
        replaces: None,
    };
    assert!(flatten_window(Some(open), &minted).is_some(), "its leg's record keeps it open");
    let expiry =
        JournalRecord::GtdExpire { sequence: 3, now_ms: 0, order_client_id: key("x"), engine: 0 };
    assert!(flatten_window(Some(open), &expiry).is_none(), "any other record closes it");
    let exit = command(vike_model::OrderIntent::MarketExit { venue: None, account: None });
    let all = flatten_window(None, &exit).expect("the panic button opens it");
    assert!(all.holds_leg(&OrderRequest {
        symbol: "ETHUSDT".into(),
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    }));
}
