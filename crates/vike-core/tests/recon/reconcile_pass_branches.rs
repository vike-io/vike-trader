//! **Four branches of one reconcile pass that no other test of this crate asserted**, each driven
//! through a real spawned core and a `Command::ReconcileReports`, and each read off what an operator
//! can see: the published `CoreSnapshot` (positions, balance, held alerts) and its recent-events
//! ring. The pass is `crates/vike-core/src/runtime/cold/reconcile.rs`'s `reconcile_reports`, run as
//! `reconcile_compute` -> `apply_reconcile_balance` -> the event fold -> `hold_reconcile_alerts`.
//!
//! 1. **The instance-origin stamp** (`reconcile_compute`). The core stamps the tag its OWN
//!    `OrderClientIdGenerator` mints under onto the pass's `ReconcilePolicy::local_instance_origin`, and
//!    `crates/vike-execution/src/recon/resolve.rs`'s `mode_applies_divergence` then HOLDS a divergence
//!    whose evidence names a different instance, under every policy. Pinned four ways: a foreign
//!    fill is held while an own-tagged and an untagged fill fold (every policy that folds a
//!    `MissingFill`); the tag is the generator's, not the configured one; an identity the pass
//!    already carries is not overwritten; a core minting untagged ids treats nothing as foreign.
//! 2. **A balance crossing under a HOLDING policy** leaves no `absorbed` ring note: the drift is held
//!    instead. The positive case (a folding policy) is
//!    `crates/vike-core/tests/recon/reconcile_balance_crossing.rs`.
//! 3. **`ReconcileBalanceCheck::NotReported`** with cash reconcile ON: a pass whose venue reported no balance
//!    writes nothing, on a cold account and on an anchored one.
//! 4. **A held divergence that clears and returns** keeps its row and its confirm id (the refresh
//!    path of `hold_reconcile_alerts`, reached with the announcer having forgotten the identity), while a
//!    new identity gets its own row. The WARN half of the same path is a log line, so it is pinned in
//!    the white-box `runtime/tests/recon_held.rs` suite, which can capture logs on its own thread.
//!
//! Every pass here carries `route_key: None` — what `vike_tradehub_core::ReconcileLeg::sole_account_of` produces
//! for a single-account venue — and every core is single-account, so the Class E refusal is
//! unreachable by construction.

use std::sync::Arc;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, CoreHandle, spawn_core};
use vike_execution::recon::{ReconcileBalanceTolerance, ReconcilePolicy, mode_applies};
use vike_execution::testing::{RecordingClient, dyn_engine};
use vike_execution::{BalanceMode, Command, CoreSnapshot, ReconcileReports};
use vike_model::events::PositionSide;
use vike_model::{
    FillReport, OrderClientIdOrigin, PositionStatusReport, ReconcileDivergenceKind,
    ReconcilePolicyName,
};

use crate::kit::events::fill_report_echoing;
use crate::kit::handle::wait_for_snapshot;
use crate::kit::requests::PassConfig;
use vike_core::testkit::test_config;
use vike_core::{NoteCoreRecon, NoteCoreReconId};
use vike_execution::testing::said_notes_in;
use vike_model::accounts::account_keys::AccountRef;

// -------------------------------------------------------------------------------------------
// Shared builders. Each pins the field that is its test's subject by hand, so it stays visible.
// -------------------------------------------------------------------------------------------

/// A binance/BTCUSDT core whose order client id generator is built from `origin` (the configured
/// `CoreConfig::instance_origin`) and `session` (a RESUMED `CoreConfig::order_client_id_session`, which wins
/// over the configured origin — `CoreConfig::instance_origin`'s doc says why).
fn core_minting_under(origin: Option<&str>, session: Option<&str>) -> CoreHandle {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let config = CoreConfig {
        instance_origin: origin.map(|o| OrderClientIdOrigin::parse(o).expect("a legal origin tag")),
        order_client_id_session: session.map(|s| (s.to_string(), 0)),
        ..test_config(10_000.0)
    };
    spawn_core(primary, config)
}

/// A venue position row for `symbol` at `qty` — with no local counterpart it is a
/// `PositionOnlyExternal`, which `quarantine` holds.
fn position(symbol: &str, qty: f64) -> PositionStatusReport {
    PositionStatusReport {
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        position_side: PositionSide::Both,
        qty,
        average_price: 100.0,
        timestamp: 5,
        margin_mode: Default::default(),
        isolated_margin: None,
        delta: None,
        collateral_rate: None,
    }
}

/// One pass carrying `fills` and `positions` under `policy`, with cash reconcile OFF.
fn pass(
    policy: ReconcilePolicy,
    fills: Vec<FillReport>,
    positions: Vec<PositionStatusReport>,
) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        venue: vike_model::Venue::Binance,
        since: 0,
        orders: Vec::new(),
        fills,
        positions,
        policy,
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// One balance-only pass, built from `config` field by field exactly as the reconcile manager builds
/// it (the shape `reconcile_balance_crossing.rs` uses).
fn balance_pass(config: &PassConfig, balance: Option<f64>) -> Command {
    Command::ReconcileReports(Box::new(ReconcileReports {
        venue: vike_model::Venue::Binance,
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: Vec::new(),
        policy: config.policy.clone(),
        balance,
        generate_missing_orders: config.generate_missing_orders,
        reconcile_balance: config.reconcile_balance,
        balance_tol: config.balance_tol,
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }))
}

/// The published BTCUSDT position size of the primary account, `0.0` when there is none.
fn btc_size(snap: &CoreSnapshot) -> f64 {
    snap.portfolio
        .venues
        .first()
        .and_then(|v| v.positions.iter().find(|p| p.symbol == "BTCUSDT"))
        .map_or(0.0, |p| p.size)
}

/// The primary account's published balance, or NaN before the first block exists.
fn balance(snap: &CoreSnapshot) -> f64 {
    snap.portfolio.venues.first().map(|v| v.balance).unwrap_or(f64::NAN)
}

/// The ring's notes under any of `ids`, oldest first.
fn notes_of(snap: &CoreSnapshot, ids: &[NoteCoreReconId]) -> Vec<vike_errors::ErrorCode> {
    let words: Vec<&str> = ids.iter().map(|id| id.word()).collect();
    said_notes_in(snap, &words)
}

/// A held row announced, new or refreshed (the notes that opened `RECON alert`).
const ALERT: [NoteCoreReconId; 2] = [NoteCoreReconId::AlertHeld, NoteCoreReconId::AlertRefreshed];
/// A folded cash move (the notes that said `absorbed`).
const ABSORBED: [NoteCoreReconId; 3] = [
    NoteCoreReconId::BalanceAbsorbed,
    NoteCoreReconId::BalanceAbsorbedDeposit,
    NoteCoreReconId::BalanceAbsorbedLeftOut,
];
/// Every `RECON balance` note.
const BALANCE: [NoteCoreReconId; 5] = [
    NoteCoreReconId::BalanceAdopted,
    NoteCoreReconId::BalanceSeeded,
    NoteCoreReconId::BalanceAbsorbed,
    NoteCoreReconId::BalanceAbsorbedDeposit,
    NoteCoreReconId::BalanceAbsorbedLeftOut,
];

/// The binance account every pass here names.
fn binance() -> AccountRef {
    AccountRef::sole_account_of(Venue::Binance)
}

fn is(x: f64, want: f64) -> bool {
    (x - want).abs() < 1e-9
}

/// The pass folded the fills of the identity it judges by (BTCUSDT now `size`; `why` says whose) and
/// held exactly ONE stranger, whose alert names both instances as `origins` does.
fn assert_one_stranger_held(snap: &CoreSnapshot, size: f64, why: &str, origins: &str) {
    assert!(is(btc_size(snap), size), "{why}; size {}", btc_size(snap));
    assert_eq!(snap.reconcile.alerts.len(), 1, "{:?}", snap.reconcile.alerts);
    assert!(
        snap.reconcile.alerts[0].detail.contains(origins),
        "{}",
        snap.reconcile.alerts[0].detail
    );
}

/// Every policy an operator can NAME for which `mode_applies` answers `want` for `kind` — derived
/// from the authority rather than listed, so a policy change re-scopes the test instead of
/// silently leaving it pinned to a stale set.
fn policies_where(kind: ReconcileDivergenceKind, want: bool) -> Vec<&'static str> {
    ReconcilePolicyName::ALL
        .into_iter()
        .filter(|&n| mode_applies(&ReconcilePolicy::of(n), kind) == want)
        .map(ReconcilePolicyName::word)
        .collect()
}

/// The policy a word of [`policies_where`] names.
fn policy_named(word: &str) -> ReconcilePolicy {
    ReconcilePolicy::of(ReconcilePolicyName::from_word(word).expect("a policy word"))
}

// -------------------------------------------------------------------------------------------
// 1. THE INSTANCE-ORIGIN STAMP.
// -------------------------------------------------------------------------------------------

/// This instance's tag.
const OWN: &str = "ap1";
/// An id THIS instance minted: `<origin>V<8-hex session><seq>`.
const OWN_ORDER_CLIENT_ID: &str = "ap1Vcafef00d0";
/// An id carrying no origin claim at all: eight lowercase hex plus a sequence.
const UNTAGGED_ORDER_CLIENT_ID: &str = "cafef00d1";
/// An id another instance (`bx2`) minted.
const FOREIGN_ORDER_CLIENT_ID: &str = "bx2Vdeadbeef0";

/// Distinct powers of two, so the folded total names exactly which fills folded.
const OWN_QUANTITY: f64 = 1.0;
const UNTAGGED_QUANTITY: f64 = 2.0;
const FOREIGN_QUANTITY: f64 = 4.0;

fn own_untagged_and_foreign_fills() -> Vec<FillReport> {
    vec![
        fill_report_echoing("binance", "t-own", OWN_ORDER_CLIENT_ID, OWN_QUANTITY),
        fill_report_echoing("binance", "t-untagged", UNTAGGED_ORDER_CLIENT_ID, UNTAGGED_QUANTITY),
        fill_report_echoing("binance", "t-foreign", FOREIGN_ORDER_CLIENT_ID, FOREIGN_QUANTITY),
    ]
}

/// Send one fills pass and return the snapshot it published. A pass folds or holds every fill it
/// carries inside ONE dispatch, and a snapshot is published only between dispatches, so the first
/// snapshot showing either a position or a held alert shows the whole pass.
fn run_fills_pass(
    handle: &CoreHandle,
    policy: ReconcilePolicy,
    fills: Vec<FillReport>,
) -> Arc<CoreSnapshot> {
    let cell = handle.snapshot_cell();
    // Twice: a divergence is held or folded only on its second pass in a row (decision 0043 as amended
    // 2026-11-21), and the first pass shows neither.
    handle.send_command(pass(policy.clone(), fills.clone(), Vec::new()));
    handle.send_command(pass(policy, fills, Vec::new()));
    wait_for_snapshot(&cell, 5, "the fills pass completed", |s| {
        btc_size(s) > 0.0 || !s.reconcile.alerts.is_empty()
    });
    cell.load_full()
}

/// **1a — a fill naming ANOTHER instance is held under every policy that folds a `MissingFill`,
/// while this instance's own fill and an untagged fill fold beside it.** The pass carries no
/// identity of its own (`local_instance_origin: None`, what every `ReconcilePolicy` constructor builds),
/// so the core's stamp is the only place the hold can come from.
#[test]
fn a_fill_naming_another_instance_is_held_under_every_policy_that_folds_missing_fills() {
    // PRECONDITIONS: the three ids classify as their names say, relative to OWN.
    let own = OrderClientIdOrigin::parse(OWN).expect("a legal origin tag");
    assert!(vike_model::orders::client_id::origin::order_client_id_is_foreign(
        FOREIGN_ORDER_CLIENT_ID,
        Some(&own)
    ));
    assert!(!vike_model::orders::client_id::origin::order_client_id_is_foreign(
        OWN_ORDER_CLIENT_ID,
        Some(&own)
    ));
    assert!(!vike_model::orders::client_id::origin::order_client_id_is_foreign(
        UNTAGGED_ORDER_CLIENT_ID,
        Some(&own)
    ));
    let folding = policies_where(ReconcileDivergenceKind::MissingFill, true);
    assert!(
        folding.contains(&"hybrid") && folding.contains(&"synthesize"),
        "PREMISE: the policies this test is about fold a MissingFill by KIND: {folding:?}"
    );

    for name in folding {
        let policy = policy_named(name);
        assert!(policy.local_instance_origin.is_none(), "PREMISE: {name} carries no identity");
        let handle = core_minting_under(Some(OWN), None);
        let snap = run_fills_pass(&handle, policy, own_untagged_and_foreign_fills());
        handle.shutdown_and_join();

        assert!(
            is(btc_size(&snap), OWN_QUANTITY + UNTAGGED_QUANTITY),
            "{name}: the own and untagged fills fold and the foreign one does not; size {}",
            btc_size(&snap)
        );
        assert_eq!(snap.reconcile.alerts.len(), 1, "{name}: exactly the foreign fill is held");
        let held = &snap.reconcile.alerts[0];
        assert_eq!(held.kind, ReconcileDivergenceKind::MissingFill, "{name}");
        assert!(
            held.detail.contains("placed by ANOTHER INSTANCE (origin=bx2, this instance is ap1)"),
            "{name}: the held row names both instances: {}",
            held.detail
        );
        assert_eq!(
            held.proposed_event_count, 1,
            "{name}: the fill alone (its order client id is not empty)"
        );
    }
}

/// **1b — the identity is the tag the generator MINTS under, not the configured one.** A resumed
/// session keeps minting under its persisted tag (`ap1`) while configuration now says `zz`; the
/// pass judges by what is on the wire, so a `zz` id is the stranger and an `ap1` id is our own.
#[test]
fn the_stamped_identity_is_the_generators_tag_not_the_configured_one() {
    let handle = core_minting_under(Some("zz"), Some("ap1Vcafef00d"));
    let snap = run_fills_pass(
        &handle,
        ReconcilePolicy::hybrid(),
        vec![
            fill_report_echoing("binance", "t-own", OWN_ORDER_CLIENT_ID, OWN_QUANTITY),
            fill_report_echoing("binance", "t-zz", "zzVdeadbeef0", FOREIGN_QUANTITY),
        ],
    );
    handle.shutdown_and_join();

    assert_one_stranger_held(
        &snap,
        OWN_QUANTITY,
        "the generator's own (ap1) fill folds and the configured tag's (zz) fill is held",
        "(origin=zz, this instance is ap1)",
    );
}

/// **1c — an identity the pass already carries is not overwritten by the stamp.**
/// `ReconcilePolicy::local_instance_origin` is settable so a caller can supply the identity explicitly;
/// the core stamps only an EMPTY one. With `bx2` supplied, `bx2`'s fill is the pass's own and the
/// core's `ap1` fill is the stranger.
#[test]
fn an_identity_the_pass_already_carries_is_not_overwritten_by_the_stamp() {
    let handle = core_minting_under(Some(OWN), None);
    let mut policy = ReconcilePolicy::hybrid();
    policy.local_instance_origin =
        Some(OrderClientIdOrigin::parse("bx2").expect("a legal origin tag"));
    let snap = run_fills_pass(
        &handle,
        policy,
        vec![
            fill_report_echoing("binance", "t-ap1", OWN_ORDER_CLIENT_ID, OWN_QUANTITY),
            fill_report_echoing("binance", "t-bx2", FOREIGN_ORDER_CLIENT_ID, FOREIGN_QUANTITY),
        ],
    );
    handle.shutdown_and_join();

    assert_one_stranger_held(
        &snap,
        FOREIGN_QUANTITY,
        "the supplied identity (bx2) decides: its fill folds, the ap1 fill is held",
        "(origin=ap1, this instance is bx2)",
    );
}

/// **1d — a core minting UNTAGGED ids treats no fill as foreign**, tagged or not: with nothing to
/// compare against there is no stranger (`crates/vike-model/src/orders/client_id/origin.rs`'s
/// `order_client_id_is_foreign` answers `false` for a `None` local origin), so the pass is exactly what it was
/// before origins existed.
#[test]
fn a_core_minting_untagged_ids_treats_no_fill_as_foreign() {
    let handle = core_minting_under(None, None);
    let snap = run_fills_pass(&handle, ReconcilePolicy::hybrid(), own_untagged_and_foreign_fills());
    handle.shutdown_and_join();

    assert!(
        is(btc_size(&snap), OWN_QUANTITY + UNTAGGED_QUANTITY + FOREIGN_QUANTITY),
        "every fill folds; size {}",
        btc_size(&snap)
    );
    assert!(snap.reconcile.alerts.is_empty(), "nothing is held: {:?}", snap.reconcile.alerts);
}

// -------------------------------------------------------------------------------------------
// 2. A BALANCE CROSSING UNDER A HOLDING POLICY.
// -------------------------------------------------------------------------------------------

/// The figure the first pass ADOPTS (the account is still `Delta`, so nothing is diffed).
const ADOPTED: f64 = 9_999.0;
/// The figure the second pass reports: +251 against the adopted anchor, far past the default band.
const CROSSED: f64 = 10_250.0;
/// The figure of the same pass for the policy that adopts an increase itself: -999, a decrease.
const WITHDRAWN: f64 = 9_000.0;

/// **2 — under a policy that HOLDS a `BalanceDrift` the crossing is an alert, and the `absorbed`
/// ring note does not fire.** The note is read off the resolved alerts, so a held drift suppresses
/// it; the local figure stays at the anchor (the roll-forward writes `expected`, not the venue's
/// number). The holding set is derived from `mode_applies`, the authority.
#[test]
fn a_balance_crossing_under_a_holding_policy_is_held_and_leaves_no_absorbed_note() {
    let holding = policies_where(ReconcileDivergenceKind::BalanceDrift, false);
    assert!(holding.contains(&"hybrid"), "PREMISE: hybrid holds a BalanceDrift: {holding:?}");
    let tolerance = PassConfig::default().balance_tol;
    let band = tolerance.abs_floor.max(tolerance.rel_frac * CROSSED.abs());
    assert!(
        (CROSSED - ADOPTED).abs() > band,
        "PREMISE: the second pass is BEYOND the default band"
    );

    for name in holding {
        let policy = policy_named(name);
        // `quarantine` adopts a pure INCREASE itself (`ReconcilePolicy::adopt_balance_increase`;
        // `runtime/tests/recon_held/deposits.rs`'s `a_deposit_beyond_tolerance_is_adopted_by_the_second_pass_that_sees_it_once`),
        // so its held crossing is a DECREASE: the same pass, the figure below the anchor.
        let (figure, detail) = if policy.adopt_balance_increase {
            (
                WITHDRAWN,
                "balance drift binance USDT: venue 9000 vs expected 9999 (-999 unexplained)",
            )
        } else {
            (CROSSED, "balance drift binance USDT: venue 10250 vs expected 9999 (+251 unexplained)")
        };
        let config = PassConfig { policy, reconcile_balance: true, ..PassConfig::default() };
        let handle = core_minting_under(None, None);
        let cell = handle.snapshot_cell();

        handle.send_command(balance_pass(&config, Some(ADOPTED)));
        wait_for_snapshot(&cell, 5, "pass 1 adopted the venue figure", |s| {
            s.balance_mode == BalanceMode::Authoritative && is(balance(s), ADOPTED)
        });
        // Twice: the drift is held on its second pass in a row.
        handle.send_command(balance_pass(&config, Some(figure)));
        handle.send_command(balance_pass(&config, Some(figure)));
        wait_for_snapshot(&cell, 5, "pass 2 held the drift", |s| !s.reconcile.alerts.is_empty());
        let snap = cell.load_full();
        handle.shutdown_and_join();

        assert_eq!(
            notes_of(&snap, &ABSORBED),
            Vec::new(),
            "{name}: a HELD crossing leaves no absorbed note; ring = {:?}",
            snap.recent_events
        );
        assert_eq!(snap.reconcile.alerts.len(), 1, "{name}: {:?}", snap.reconcile.alerts);
        let held = &snap.reconcile.alerts[0];
        assert_eq!(held.kind, ReconcileDivergenceKind::BalanceDrift, "{name}");
        assert_eq!(held.detail, detail, "{name}");
        assert_eq!(held.proposed_event_count, 1, "{name}: the correcting AccountState, held");
        let raised = NoteCoreRecon::AlertHeld {
            id: held.id,
            kind: ReconcileDivergenceKind::BalanceDrift,
            detail: detail.to_string(),
            account: binance(),
        };
        assert_eq!(
            notes_of(&snap, &ALERT),
            vec![raised.error_code()],
            "{name}: the raise note is what the ring says instead"
        );
        assert!(
            is(balance(&snap), ADOPTED),
            "{name}: the local figure stays at the anchor, not the venue's; got {}",
            balance(&snap)
        );
    }
}

// -------------------------------------------------------------------------------------------
// 3. NO BALANCE REPORTED, WITH CASH RECONCILE ON.
// -------------------------------------------------------------------------------------------

/// The ring note a first sync of [`ADOPTED`] leaves on the binance account.
fn adopted_note() -> vike_errors::ErrorCode {
    NoteCoreRecon::BalanceAdopted { venue: Venue::Binance, balance: ADOPTED, account: binance() }
        .error_code()
}

/// **3 — `ReconcileBalanceCheck::NotReported` writes nothing.** A pass whose venue reported no balance (not
/// fetched, or the fetch failed) is evidence of neither agreement nor disagreement: on a COLD
/// account it is not a first sync, and on an ANCHORED account it is neither a roll nor a drift. No
/// note, no alert, the balance and its mode untouched.
#[test]
fn a_pass_reporting_no_balance_writes_nothing_with_cash_reconcile_on() {
    let config = PassConfig {
        policy: ReconcilePolicy::hybrid(),
        reconcile_balance: true,
        ..PassConfig::default()
    };
    let handle = core_minting_under(None, None);
    let cell = handle.snapshot_cell();

    // Pass 1, on the COLD (`Delta`) account: no balance. Pass 2 then adopts ADOPTED. The ingest
    // queue is FIFO, so once pass 2's adopt is visible pass 1 has run — and had pass 1 written
    // anything, pass 2 would no longer be a plain first sync.
    handle.send_command(balance_pass(&config, None));
    handle.send_command(balance_pass(&config, Some(ADOPTED)));
    wait_for_snapshot(&cell, 5, "pass 2 adopted the venue figure", |s| {
        s.balance_mode == BalanceMode::Authoritative && is(balance(s), ADOPTED)
    });
    let snap = cell.load_full();
    assert_eq!(
        notes_of(&snap, &BALANCE),
        vec![adopted_note()],
        "the only balance note is pass 2's adopt; ring = {:?}",
        snap.recent_events
    );
    assert!(snap.reconcile.alerts.is_empty(), "{:?}", snap.reconcile.alerts);

    // Pass 3, on the ANCHORED account: no balance again.
    let pass2_timestamp = snap.reconcile.last_pass_timestamp;
    handle.send_command(balance_pass(&config, None));
    wait_for_snapshot(&cell, 5, "pass 3 completed", |s| {
        s.reconcile.last_pass_timestamp > pass2_timestamp
    });
    let snap = cell.load_full();
    handle.shutdown_and_join();

    assert_eq!(snap.balance_mode, BalanceMode::Authoritative);
    assert!(is(balance(&snap), ADOPTED), "balance untouched; got {}", balance(&snap));
    assert_eq!(
        notes_of(&snap, &BALANCE),
        vec![adopted_note()],
        "pass 3 added no note; ring = {:?}",
        snap.recent_events
    );
    assert!(snap.reconcile.alerts.is_empty(), "pass 3 held nothing: {:?}", snap.reconcile.alerts);
}

// -------------------------------------------------------------------------------------------
// 4. A HELD DIVERGENCE THAT CLEARS AND RETURNS.
// -------------------------------------------------------------------------------------------

/// **4 — a held divergence the venue stops reporting and then reports again is REFRESHED in its
/// surviving row**: same confirm id, no new row, no new ring note. The announcer forgot the
/// identity when it cleared, so this is the one way into the refresh path with `announce` set; the
/// row must still not be duplicated. A genuinely new identity (a second symbol) still gets its own
/// row, id and note. The first row is a missed fill, which no pass clears by absence (a position row the venue no
/// longer holds goes at the empty pass, its confirm booking a position the venue does not have).
#[test]
fn a_held_divergence_that_clears_and_returns_keeps_its_row_and_its_confirm_id() {
    let quarantine = || ReconcilePolicy::of(ReconcilePolicyName::Quarantine);
    let handle = core_minting_under(None, None);
    let cell = handle.snapshot_cell();
    let raise_notes = |s: &CoreSnapshot| notes_of(s, &ALERT).len();
    let missed = || vec![fill_report_echoing("binance", "t-missed", UNTAGGED_ORDER_CLIENT_ID, 0.5)];

    // Raise (on its second pass in a row).
    handle.send_command(pass(quarantine(), missed(), Vec::new()));
    handle.send_command(pass(quarantine(), missed(), Vec::new()));
    wait_for_snapshot(&cell, 5, "pass 1 held the fill", |s| s.reconcile.alerts.len() == 1);
    let snap = cell.load_full();
    let first_id = snap.reconcile.alerts[0].id;
    assert_eq!(snap.reconcile.alerts[0].kind, ReconcileDivergenceKind::MissingFill);
    assert_eq!(raise_notes(&snap), 1);

    // Clear: the venue stops reporting it. The row survives for the operator.
    let ts = snap.reconcile.last_pass_timestamp;
    handle.send_command(pass(quarantine(), Vec::new(), Vec::new()));
    wait_for_snapshot(&cell, 5, "pass 2 completed", |s| s.reconcile.last_pass_timestamp > ts);
    let snap = cell.load_full();
    assert_eq!(
        snap.reconcile.alerts.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![first_id],
        "PREMISE: a divergence the venue stops reporting keeps its row"
    );

    // Return: the same divergence again.
    let ts = snap.reconcile.last_pass_timestamp;
    handle.send_command(pass(quarantine(), missed(), Vec::new()));
    wait_for_snapshot(&cell, 5, "pass 3 completed", |s| s.reconcile.last_pass_timestamp > ts);
    let snap = cell.load_full();
    assert_eq!(
        snap.reconcile.alerts.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![first_id],
        "the return refreshes the surviving row under its original confirm id"
    );
    assert_eq!(
        raise_notes(&snap),
        1,
        "...and writes no ring note; ring = {:?}",
        snap.recent_events
    );

    // A new identity beside it, held on its second pass in a row.
    let eth = || vec![position("ETHUSDT", 3.0)];
    handle.send_command(pass(quarantine(), missed(), eth()));
    handle.send_command(pass(quarantine(), missed(), eth()));
    wait_for_snapshot(&cell, 5, "pass 4 completed", |s| s.reconcile.alerts.len() == 2);
    let snap = cell.load_full();
    handle.shutdown_and_join();

    let ids = snap.reconcile.alerts.iter().map(|a| a.id).collect::<Vec<_>>();
    assert_eq!(ids.len(), 2, "a new identity gets its own row: {ids:?}");
    assert_eq!(ids[0], first_id, "...the first keeps its id");
    assert_ne!(ids[1], first_id, "...and the newcomer has an id of its own");
    assert_eq!(raise_notes(&snap), 2, "...and its own raise note; ring = {:?}", snap.recent_events);
    let newcomer = NoteCoreRecon::AlertHeld {
        id: ids[1],
        kind: ReconcileDivergenceKind::PositionOnlyExternal,
        detail: snap.reconcile.alerts[1].detail.clone(),
        account: binance(),
    };
    assert_eq!(notes_of(&snap, &ALERT)[1], newcomer.error_code(), "{:?}", snap.recent_events);
}
