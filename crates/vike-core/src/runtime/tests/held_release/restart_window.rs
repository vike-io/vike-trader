//! The restart window (decision 0246's amendment of 2026-12-20): a release due at boot waits for the first pass.

use super::*;
use vike_order_sessions::OrderSessions;

// ── the restart window (decision 0246's amendment of 2026-12-20) ────────────────────────────────────────────────

/// The account `venue`'s sole one owes its first reconcile pass, as the root says it at the start.
fn owe(c: &mut Core, venue: Venue) {
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(venue);
    c.note_trading_status_fact(vike_execution::TradingStatusFact::FirstBalancePending {
        route_key,
    });
}

/// The first HELD row's words: its wait (typed) put into words through the generated table, what a screen runs.
fn waits(c: &Core) -> Option<String> {
    let views = c.held_release_views();
    let says = views.first()?.waiting_says.as_deref()?;
    Some(vike_execution::testing::said(Some(&says.code()), "?"))
}

/// **THE CASE (D4).** Two orders held for a release that came while the node was down, on an account that owes its
/// first reconcile pass over a long of 1: the SELL the long covers goes at its time; the BUY, which would open, waits
/// with no deadline of its own, its HELD row and ONE ring line saying why, through every poll; the first poll after the
/// pass releases it, judged on the full book.
#[test]
fn a_release_due_at_boot_waits_for_the_first_pass_and_says_why() {
    let mut c = core_on(Venue::Deribit, None);
    c.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(Venue::Deribit, SYM),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    let opening = submit(&mut c, limit("deribit", at(5_000)));
    let closing = submit(
        &mut c,
        OrderRequest { side: -1, price: Some(110.0), ..limit("deribit", at(5_000)) },
    );
    owe(&mut c, Venue::Deribit);

    c.drive_due_timers(5_000);
    let names = |c: &Core| -> Vec<String> {
        let sent = &c.hot.engine.client.submissions;
        sent.iter()
            .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
            .collect()
    };
    assert_eq!(names(&c), [closing.to_string()], "the covered close goes at its time");
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Deribit);
    let wait = NoteCoreHeldWait::FirstPass { account };
    assert_eq!(waits(&c), Some(wait.to_string()), "its HELD row says why");
    let still = NoteCoreHeldRelease::StillHeld { order: opening.clone(), wait };
    assert_eq!(said(&c, still.clone()), 1, "{:?}", c.hot.recent);

    c.drive_due_timers(5_000 + RELEASE_PRICE_POLL_MS);
    assert_eq!(names(&c).len(), 1, "no pass, no release: the wait has no deadline");
    assert_eq!(said(&c, still), 1, "said once, not per poll");

    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "deribit",
        None,
        Vec::new(),
        Vec::new(),
    ));
    c.drive_due_timers(5_000 + 2 * RELEASE_PRICE_POLL_MS);
    assert_eq!(
        names(&c),
        [closing.to_string(), opening.to_string()],
        "the first poll after the pass sends it"
    );
    assert!(c.cold.held_releases.is_empty() && waits(&c).is_none());
}

/// **The race of the spec's section 10.9.** A held order restored with its release past, on an account the root names
/// owing its first pass in the core's config (`CoreConfig::first_pass_owed`): the wait stands from the assembly, before
/// any message, so the first boundary sends nothing. The same core told nothing sends it there.
#[test]
fn a_release_due_at_boot_does_not_go_before_the_wait_is_said() {
    let account = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Deribit);
    let boot = |first_pass_owed: Vec<_>| {
        let request =
            OrderRequest { order_client_id: key("hr-boot"), ..limit("deribit", at(2_000)) };
        let held = vike_journal::OrderHeldRelease { route_key: account, request };
        let config =
            CoreConfig { held_releases: vec![held], first_pass_owed, ..CoreConfig::default() };
        core_of(
            engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            config,
        )
    };
    let mut c = boot(vec![account]);
    assert!(c.first_pass_owed(0), "the wait stands from the assembly");
    c.drive_due_timers(2_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "the first boundary sends nothing");
    assert_eq!(waits(&c), Some(NoteCoreHeldWait::FirstPass { account }.to_string()));
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "deribit",
        None,
        Vec::new(),
        Vec::new(),
    ));
    c.drive_due_timers(2_000 + RELEASE_PRICE_POLL_MS);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "released at the poll after the pass");

    let mut told_nothing = boot(Vec::new());
    told_nothing.drive_due_timers(2_000);
    assert_eq!(
        told_nothing.hot.engine.client.submissions.len(),
        1,
        "no wait: it goes at the first boundary"
    );
}
