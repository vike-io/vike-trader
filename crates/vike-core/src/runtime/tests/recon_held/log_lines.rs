//! The per-pass line and the refresh path's announce: how many log lines a pass emits.

use super::*;
use vike_order_sessions::OrderSessions;

// -------------------------------------------------------------------------------------------
// THE PER-PASS LINE — the last per-pass repetition, and the one that floods the JOURNAL.
// -------------------------------------------------------------------------------------------
//
// `CoreThread::reconcile_reports` closes with an INFO `reconcile pass folded venue=… events=…
// alerts=…`, emitted on every pass carrying ANY alert. Under `quarantine` that is every pass
// forever: measured on the live the CI box box 2026-08-25, `events=0 alerts=1` at 11:41:43 and again at
// 11:42:43, identical — one such line a minute per venue, saying only "the same divergence is
// still held", which the announcer above already reports properly. It is INFO, so on a daemon
// running a `warn` file level it never reaches the log FILE and floods the journal instead:
// lower stakes than the WARN flood, which is why it shipped one release later, and the same shape.
//
// These tests assert HOW MANY lines a run emits, never their fields or phrasing. `PASS_LINE` is
// the single text anchor; re-wording the payload cannot redden them, and the mutation that must
// redden them is restoring the unconditional emission.

/// The one text anchor. `logs_assert` (from `#[traced_test]`) hands us this test's own log lines —
/// its span name scopes them, so a sibling test running in parallel cannot contribute.
const PASS_LINE: &str = "reconcile pass folded";

/// The announcer's periodic backlog line, counted alongside the pass line to prove the two ride
/// ONE clock rather than two rate limiters that happen to agree today.
const SUMMARY_LINE: &str = "reconcile divergences still HELD";

/// A pass under `synthesize`, which folds every divergence immediately and holds NONE — the way a
/// pass that genuinely DID something is staged below. Everything else is [`pass`]'s shape.
fn folding_pass(positions: Vec<vike_model::PositionStatusReport>) -> ReconcileReports {
    ReconcileReports {
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Synthesize,
            ..Default::default()
        },
        ..pass(positions)
    }
}

/// A pass that FOLDED something is news EVERY time and must never be suppressed — those events
/// changed the book, and three of them in a row are three separate things that happened.
///
/// This is also the mutation guard in the other direction: a "fix" that gated the line on the held
/// set alone would silence a folding pass entirely, and this test is what says so.
#[traced_test]
#[test]
fn every_pass_that_folds_events_logs() {
    let mut c = core();
    for p in 0..3 {
        let ts = 1_000 + p * PASS_MS;
        // A GROWING venue position: pass 0 is `PositionOnlyExternal`, 1 and 2 are `PositionDrift`,
        // and under `synthesize` all three fold, each on its second pass in a row (whose first is silent).
        let reports = folding_pass(vec![position(SYMBOL, 0.5 * (p + 1) as f64, ts)]);
        tick(&mut c, ts, reports.clone());
        tick(&mut c, ts, reports);
    }
    assert_eq!(
        held_quantity(&c, SYMBOL),
        1.5,
        "PREMISE: every pass really folded — not a quiet run"
    );
    assert!(c.cold.reconcile_alerts.is_empty(), "PREMISE: synthesize holds nothing at all");
    logs_assert(|lines: &[&str]| match count(lines, PASS_LINE) {
        3 => Ok(()),
        n => Err(format!("a pass that folded events must always log: wanted 3, got {n}")),
    });
}

/// ⚠ THE MEASURED DEFECT, as an assertion. An hour of the the CI box shape — ONE unchanged bybit
/// `PositionOnlyExternal`, held under `quarantine`, re-diffed every 60 s — logged a pass line on
/// every single pass. It must log exactly once: the raise. The 59 repetitions after it carry no
/// information the first one did not.
#[traced_test]
#[test]
fn an_unchanged_held_divergence_logs_one_pass_line_not_one_per_pass() {
    let mut c = core();
    let passes: i64 = 60;
    for p in 0..passes {
        let ts = 1_000 + p * PASS_MS;
        tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
    }
    assert_eq!(c.cold.reconcile_alerts.len(), 1, "PREMISE: one divergence, held on every pass");
    // The SPAN this run covers is one pass shorter than the pass count — it must stay strictly
    // inside the summary cadence, or the ONE expected line would be the raise plus a summary and
    // this test would be measuring the periodic line instead of the suppression.
    assert!(
        ((passes - 1) * PASS_MS) < vike_execution::recon::HELD_SUMMARY_INTERVAL_MS,
        "PREMISE: this run stays INSIDE the summary cadence, so the ONE line is the raise"
    );
    logs_assert(move |lines: &[&str]| match count(lines, PASS_LINE) {
        1 => Ok(()),
        n => Err(format!("{passes} identical passes must log once, got {n}")),
    });
}

/// A pass that CHANGED the held set logs even though it folded nothing — an arriving divergence
/// and a departing one are both real state changes, and suppressing them is the failure mode the
/// flood itself caused (the new divergence indistinguishable among its identical neighbours).
#[traced_test]
#[test]
fn a_pass_that_changes_the_held_set_logs_even_though_nothing_folded() {
    let mut c = core();
    // The raise (on the second pass in a row), then eight repetitions of it.
    for p in 0..10 {
        let ts = 1_000 + p * PASS_MS;
        tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
    }
    // A SECOND symbol appears for two passes — quarantine folds nothing, but the set changed.
    let ts = 1_000 + 10 * PASS_MS;
    let both = pass(vec![position(SYMBOL, 0.5, ts), position("ETHUSDT", 3.0, ts)]);
    tick(&mut c, ts, both.clone());
    tick(&mut c, ts, both);
    assert_eq!(
        c.cold.reconcile_alerts.len(),
        2,
        "PREMISE: the newcomer really is a second divergence"
    );
    // ...and stops being reported. A clear is a change too.
    let ts = 1_000 + 11 * PASS_MS;
    tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
    // ...followed by more repetitions, which say nothing.
    for p in 12..20 {
        let ts = 1_000 + p * PASS_MS;
        tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
    }
    logs_assert(|lines: &[&str]| match count(lines, PASS_LINE) {
        3 => Ok(()),
        n => Err(format!("raise + arrival + clear = 3 lines over 20 passes, got {n}")),
    });
}

/// The backlog an operator still has to see: a DAY of the the CI box shape logs on the announcer's own
/// cadence, not the pass's — and every one of those lines sits beside the summary that armed it,
/// which is the assertion that there is ONE clock here rather than a second rate limiter.
#[traced_test]
#[test]
fn a_day_of_unchanged_passes_logs_on_the_summary_cadence() {
    let mut c = core();
    let passes: i64 = 24 * 60; // one day at the 60 s default interval
    for p in 0..passes {
        let ts = 1_000 + p * PASS_MS;
        tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
    }
    // The raise re-arms the summary clock, so a day yields one line per interval: the raise, then
    // a summary every interval after it.
    let expected = ((passes * PASS_MS) / vike_execution::recon::HELD_SUMMARY_INTERVAL_MS) as usize;
    logs_assert(move |lines: &[&str]| {
        let emitted = count(lines, PASS_LINE);
        let summaries = count(lines, SUMMARY_LINE);
        if emitted != expected {
            return Err(format!("a day of held passes: wanted {expected} lines, got {emitted}"));
        }
        if summaries + 1 != emitted {
            return Err(format!(
                "the periodic pass line must ride the announcer's summary clock: {emitted} pass \
                 lines vs {summaries} summaries"
            ));
        }
        if emitted * 50 >= passes as usize {
            return Err(format!("{emitted} lines is not an order of magnitude below {passes}"));
        }
        Ok(())
    });
}

// -------------------------------------------------------------------------------------------
// THE REFRESH PATH'S OWN ANNOUNCE, AND THE TWO LOG-ONLY LINES OF A PASS.
// -------------------------------------------------------------------------------------------
//
// Three lines `CoreThread::reconcile_reports` emits that nothing above counted:
//
// - the refresh path of `hold_reconcile_alerts` announces when the ANNOUNCER has forgotten an identity
//   whose ROW survived — a divergence the venue stopped reporting (cleared, row kept for the
//   operator) and then reports again. It must WARN once, against the row's EXISTING confirm id;
// - the Class E refusal's `tracing::error!` (the ring note beside it is pinned by
//   `crates/vike-tradehub-core/tests/recon/reconcile_per_account.rs`);
// - the folded balance crossing's `tracing::warn!` (the ring note beside it is pinned by
//   `crates/vike-core/tests/recon/reconcile_balance_crossing.rs`).
//
// Log lines only reach `logs_assert` from the test's own thread, which is why these are white-box:
// the integration twins in `crates/vike-core/tests/recon/reconcile_pass_branches.rs` drive a spawned
// core and can read only the snapshot. Counts and levels are asserted, never phrasing beyond the
// one text anchor per line.

/// The refusal's `tracing::error!` message prefix.
const REFUSED_LINE: &str = "reconcile pass REFUSED";

/// A held divergence that CLEARS and RETURNS is announced again — once, against its surviving row's
/// confirm id — while the plain repetition before it says nothing. A new identity beside it gets
/// its own id and its own WARN.
///
/// Three WARNs in all: the raise (the first row's id), the return (the same id again, through the
/// refresh path), and the newcomer (the second row's id). Dropping the refresh path's announce leaves two; announcing
/// every refresh makes five. The first row is a missed fill, which no pass clears by absence (a position row the venue
/// no longer holds goes at the empty pass: `CoreThread::prune_gone_position_rows`).
#[traced_test]
#[test]
fn a_divergence_that_returns_after_clearing_is_announced_again_against_its_surviving_row() {
    let mut c = core();
    let at = |p: i64| 1_000 + p * PASS_MS;
    let missed = |positions| ReconcileReports { fills: vec![missed_fill("t1")], ..pass(positions) };
    tick(&mut c, at(0), missed(Vec::new())); // the first sighting: silent
    tick(&mut c, at(0), missed(Vec::new())); // the raise
    tick(&mut c, at(1), missed(Vec::new())); // a repetition
    tick(&mut c, at(2), pass(Vec::new())); // the venue stops reporting it
    assert_eq!(
        c.cold
            .reconcile_announce
            .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        0,
        "PREMISE: the announcer forgot the identity..."
    );
    let first = alert_ids(&c);
    assert_eq!(first.len(), 1, "PREMISE: ...while its row survived for the operator");

    tick(&mut c, at(3), missed(Vec::new())); // it returns
    assert_eq!(alert_ids(&c), first, "the return refreshes the surviving row in place, same id");
    assert_eq!(reconcile_notes(&c), 1, "...and an unchanged detail writes no ring note");

    let both = || missed(vec![position("ETHUSDT", 3.0, at(4))]);
    tick(&mut c, at(4), both()); // a new identity beside it: its first sighting
    tick(&mut c, at(4), both()); // ...and its raise
    let ids = alert_ids(&c);
    assert_eq!((ids.len(), ids[0]), (2, first[0]), "the newcomer gets its own row and id");
    assert_eq!(reconcile_notes(&c), 2, "...and its own raise note");

    // The ids are digests now, so the two rows are told apart by the id each was held under.
    let (id1, id2) = (format!("alert={} ", ids[0]), format!("alert={} ", ids[1]));
    logs_assert(|lines: &[&str]| {
        let held: Vec<&str> = lines.iter().copied().filter(|l| l.contains(HELD_LINE)).collect();
        let warned = count_at(&held, "WARN", HELD_LINE);
        let row1 = held.iter().filter(|l| l.contains(id1.as_str())).count();
        let row2 = held.iter().filter(|l| l.contains(id2.as_str())).count();
        match (held.len(), warned, row1, row2) {
            (3, 3, 2, 1) => Ok(()),
            got => Err(format!(
                "wanted 3 HELD WARNs (the first row twice, the second once), got (lines, warn, \
                 #1, #2) = {got:?}: {held:#?}"
            )),
        }
    });
}

/// The Class E refusal logs ONE `error!` — a pass that names no account on a venue this process
/// runs two engines of folds nothing, and says so at ERROR, where an operator's alerting looks.
#[traced_test]
#[test]
fn a_pass_naming_no_account_on_a_two_account_venue_logs_one_refusal_error() {
    let engine = |route_key: &str| {
        let mut e = Engine::new(
            Account::new(1_000.0, VENUE, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<OrderSessions>::default(),
            VENUE,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e
    };
    let mut c =
        core_of(engine(VENUE.word()), vec![(0.0, engine("bybit#SUB2"))], CoreConfig::default());
    let reports = pass(vec![position(SYMBOL, 0.5, 1_000)]);
    assert!(reports.route_key.is_none(), "PREMISE: the pass names no account");

    c.reconcile_reports(reports);
    assert!(
        c.cold.reconcile_alerts.is_empty(),
        "REFUSED: quarantine would otherwise have held the position"
    );
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "...and nothing folded");
    assert_eq!(
        said_recon(&c, &[NoteCoreReconId::PassRefusedNoAccount]).len(),
        1,
        "{:?}",
        c.hot.recent
    );

    logs_assert(|lines: &[&str]| {
        match (count(lines, REFUSED_LINE), count_at(lines, "ERROR", REFUSED_LINE)) {
            (1, 1) => Ok(()),
            got => Err(format!("wanted one refusal line, at ERROR; got (lines, errors) = {got:?}")),
        }
    });
}

/// A balance crossing under a FOLDING policy WARNs once, beside its ring note, and an agreeing pass
/// after it adds no second line: the folded `AccountState` re-anchors, so the crossing is one-shot.
#[traced_test]
#[test]
fn a_folded_balance_crossing_warns_once() {
    let mut c = core();
    tick(&mut c, 1_000, balance_pass("synthesize", 9_999.0)); // the first sync adopts
    tick(&mut c, 1_000 + PASS_MS, balance_pass("synthesize", 10_250.0)); // crosses, folds
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("synthesize", 10_250.0)); // agrees
    assert!(c.cold.reconcile_alerts.is_empty(), "PREMISE: synthesize holds nothing");
    assert_eq!(absorbed_notes(&c).len(), 1, "PREMISE: the ring note fired, once");

    logs_assert(|lines: &[&str]| {
        match (count(lines, ABSORBED_LINE), count_at(lines, "WARN", ABSORBED_LINE)) {
            (1, 1) => Ok(()),
            got => Err(format!("wanted one ABSORBED line, at WARN; got (lines, warns) = {got:?}")),
        }
    });
}

/// The same crossing under a policy that HOLDS a `BalanceDrift`: the log says HELD (once, through
/// the announcer) and never ABSORBED — the absorption line is read off the resolved alerts, so a
/// held drift suppresses it.
#[traced_test]
#[test]
fn a_held_balance_crossing_logs_the_hold_and_no_absorption() {
    let mut c = core();
    tick(&mut c, 1_000, balance_pass("hybrid", 9_999.0)); // the first sync adopts
    tick(&mut c, 1_000 + PASS_MS, balance_pass("hybrid", 10_250.0)); // crosses: its first sighting
    tick(&mut c, 1_000 + 2 * PASS_MS, balance_pass("hybrid", 10_250.0)); // held
    let kinds: Vec<ReconcileDivergenceKind> =
        c.cold.reconcile_alerts.values().map(|h| h.kind).collect();
    assert_eq!(
        kinds,
        vec![ReconcileDivergenceKind::BalanceDrift],
        "PREMISE: hybrid holds the drift"
    );

    logs_assert(|lines: &[&str]| {
        let held_drift = lines
            .iter()
            .filter(|l| l.contains(HELD_LINE) && l.contains("kind=BalanceDrift"))
            .count();
        match (count(lines, ABSORBED_LINE), held_drift) {
            (0, 1) => Ok(()),
            got => Err(format!("wanted no ABSORBED and one HELD BalanceDrift; got {got:?}")),
        }
    });
}

/// The raise's WARN keeps the target an operator's `trade health` row and log filters already read: the path of the
/// module that says it TODAY, written out, so moving `recon_held.rs` to another folder cannot re-label the line.
#[test]
fn the_held_warn_keeps_its_log_target() {
    let mut c = core();
    let ((), said) = vike_log::capture::captured(|| {
        for p in 0..2 {
            let ts = 1_000 + p * PASS_MS;
            tick(&mut c, ts, pass(vec![position(SYMBOL, 0.5, ts)]));
        }
    });
    assert_eq!(c.cold.reconcile_alerts.len(), 1, "PREMISE: one divergence is held");
    let targets: Vec<&str> =
        said.iter().filter(|e| e.message.contains(HELD_LINE)).map(|e| e.target.as_str()).collect();
    assert_eq!(targets, ["vike_core::runtime::recon_held"]);
}
