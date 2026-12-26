//! A restore and the account rows the supervisor reads on every pass while the session is down.

use super::*;

/// [`start`] from a node that asks the start to read the account's currency (`read_account_currency`, an ibkr account
/// that will convert), and the currency the reply carries.
fn start_reading_currency(
    lease: &Arc<TradeLeaseHold>,
    rid: u64,
    reads: bool,
) -> Option<vike_model::Asset> {
    crate::reply_currency(crate::adapter_start(lease, "ibkr", rid, reads, Duration::from_secs(2)).1)
}

/// A node's start, a loss and a restore, then the node's SAME start again: the currency the reply carries and how
/// often the lane was asked for it (finding 1 of the second IBKR currency review). A restore asks the venue
/// nothing (its reply goes to nobody), so the reply it stores carries none: a repeated start that replayed that
/// would anchor a tradehub restarted after any nightly re-login to nothing.
fn currency_after_a_restore(reads: bool) -> (Option<vike_model::Asset>, usize, usize) {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let lane = TradeLaneScript::new(&["ibkr"])
        .with_link_watch("ibkr", watch(&gw, &rows))
        .with_account_currency("ibkr", "EUR")
        .with_budgeted_currency_read("ibkr");
    let hub = hub_over(lane.clone());
    let first = open(&hub, "tradehub-1", None);
    let before = start_reading_currency(&first.lease, 7, reads);
    // (The scripted lane states its currency whatever the start asks; the real one reads it only when asked.)
    assert_eq!(
        before,
        vike_model::Asset::from_word("EUR"),
        "the first start is answered by the lane"
    );
    let asks_before = lane.account_currency_asks();
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)), "the loss is seen");
    gw.reopen();
    assert!(wait_until(REBUILD_WAIT, || lane.starts() == 2 && adapter_up(&hub)), "the rebuild");
    assert_eq!(lane.account_currency_asks(), asks_before, "a restore asks the venue nothing");
    let second = open(&hub, "tradehub-1", None);
    let after = start_reading_currency(&second.lease, 8, reads);
    assert_eq!(lane.starts(), 2, "the running adapter answered: no third start");
    // The same start once more: the answer a repeat got is the one it keeps (no second read of a scarce budget).
    assert_eq!(start_reading_currency(&second.lease, 9, reads), after);
    (after, asks_before, lane.account_currency_asks())
}

#[test]
fn a_repeated_start_after_a_restore_reads_the_currency_the_restore_did_not() {
    let (after, asks_before, asks_after) = currency_after_a_restore(true);
    assert_eq!(
        after,
        vike_model::Asset::from_word("EUR"),
        "the restore's reply stated none: the repeat asks again"
    );
    assert_eq!(
        asks_after,
        asks_before + 1,
        "one read for the repeat, the next repeat is answered from it"
    );
}

#[test]
fn a_repeated_start_after_a_restore_that_never_asked_for_the_currency_still_asks_nothing() {
    let (after, asks_before, asks_after) = currency_after_a_restore(false);
    assert_eq!(after, None);
    assert_eq!(
        asks_after, asks_before,
        "a start that did not ask to read the currency spends nothing"
    );
}

#[test]
fn an_open_while_the_daemon_is_bringing_the_session_back_is_refused_with_words() {
    let Up { gw, lane, hub, .. } = up();
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    let text = refusal_text(hub.open(request("tradehub-2", None)));
    assert!(text.contains("re-establishing"), "{text}");
    assert!(text.contains("ibkr"), "the words name the venue: {text}");
    assert_eq!(lane.starts(), 1, "the refused open started nothing");
}

#[test]
fn the_rows_are_read_on_every_pass_while_the_session_is_down() {
    let Up { gw, rows, hub, first, .. } = up();
    let _connection = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    let before = rows.reads();
    // Five more passes, however long the box takes to make them (a 20 ms probe each; a loaded one makes fewer
    // than five in a fixed 300 ms).
    assert!(
        wait_until(WAIT, || rows.reads() >= before + 5),
        "the predicate re-reads the rows on every pass, not once ({before} -> {})",
        rows.reads()
    );
}

#[test]
fn active_zero_stops_the_reconnect_and_says_why() {
    gave_up_then_reopened(
        Err(ArmingBlock::AccountInactive),
        &["not re-establishing", "none is active"],
        "not re-establishing",
    );
}

#[test]
fn the_venue_scoped_two_tier_conflict_stops_it_and_says_why() {
    // Decision 0140: ibkr rides ONE session per box; an active demo row beside an active live row of any
    // label stops every ibkr account.
    gave_up_then_reopened(
        Err(ArmingBlock::TierConflict),
        &["ONE session per box", "different tiers"],
        "ONE session per box",
    );
}

#[test]
fn a_tier_that_changed_while_it_was_down_stops_it() {
    gave_up_then_reopened(
        Ok(AccountTier::Live),
        &["now state tier live", "ran at demo"],
        "now state tier live",
    );
}

#[test]
fn an_active_flip_while_the_gateway_is_up_is_not_a_reconnect_and_changes_nothing() {
    // The predicate gates RECONNECTING; it does not tear a healthy session down.
    let Up { rows, lane, hub, gw, first } = up();
    let _held = (&gw, &first);
    rows.set(Err(ArmingBlock::AccountInactive));
    std::thread::sleep(Duration::from_millis(300));
    assert!(adapter_up(&hub));
    assert_eq!(lane.starts(), 1);
}

/// Review of W14, finding 5: one failed read of the account table during the outage ended the supervision
/// for good ("not in the store" read as "deactivated"). A read that FAILED waits and asks again; only the
/// rows' own answer decides.
#[test]
fn an_unreadable_account_table_does_not_end_the_supervision() {
    let Up { gw, rows, lane, hub, first } = up();
    let _connection = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    // The store is locked for a while, and the gateway is back meanwhile. Several passes read the rows,
    // each finding the gateway reachable (the count is of READS, not of a clock: a loaded box runs fewer
    // passes in the same time).
    let before = rows.reads();
    rows.answer_with_the_gateway_back(&gw, Err(ArmingBlock::AccountNotInStore));
    assert!(wait_until(WAIT, || rows.reads() >= before + 4), "the passes keep asking the rows");
    assert_eq!(lane.starts(), 1, "nothing is restored while the rows cannot be read");
    assert!(!adapter_up(&hub));
    // The store opens again and says the account runs: the supervision was still there.
    rows.unscript();
    rows.set(Ok(AccountTier::Demo));
    assert!(
        wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)),
        "the session is rebuilt once the rows answer"
    );
}

#[test]
fn an_unreadable_account_table_followed_by_an_inactive_account_still_stops_it() {
    let Up { gw, rows, lane, hub, first } = up();
    let _connection = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    let before = rows.reads();
    rows.answer_with_the_gateway_back(&gw, Err(ArmingBlock::AccountNotInStore));
    assert!(wait_until(WAIT, || rows.reads() >= before + 4), "the passes keep asking the rows");
    rows.unscript();
    rows.set(Err(ArmingBlock::AccountInactive));
    // The redial is accepted only once the session has given up (see `gave_up_then_reopened`).
    let _redial = redial_until_accepted(&hub, "tradehub-1");
    assert_eq!(lane.starts(), 1, "a definitive 'inactive' is a stop");
    assert!(!adapter_up(&hub));
}
