//! What a hot start tells the control door: the engine's ceiling and margin mode, the twin's price lane, the first
//! balance.

use super::*;

/// **Run one start so the door knows the ceiling of the engine it builds BEFORE that engine exists**:
/// the ceiling is read from the rows the start is built from and announced (with a new engine
/// generation) ahead of `start`, so the door never reads the previous engine's answer for the new one;
/// a start that built no engine puts the previous answer back. Whether those rows make it a CASH account is
/// announced beside it (decision 0338), so a symbol admitted into the new engine is booked as its mount is.
pub(crate) fn start_with_cap(
    facts: Option<&TradeLeaseRegistry>,
    policy_cap: bool,
    accounts: &AccountDirectory,
    venue: &str,
    label: &AccountLabel,
    start: impl FnOnce() -> HotAccountStart,
) -> HotAccountStart {
    let Some(facts) = facts else { return start() };
    // A venue word no build knows starts no engine, so there is no answer of the door's to move.
    let Some(key) = account_of(venue, *label) else { return start() };
    let before = facts.engine_starting(key, rows_arm_a_cap(policy_cap, accounts, key));
    facts.engine_cash_account(key, rows_state_cash(accounts, key));
    let outcome = start();
    if !matches!(outcome, HotAccountStart::Started { .. }) {
        facts.engine_start_refused(key, before);
    }
    outcome
}

/// The symbol the DERIVED lane twin `label` of `venue` is mounted on (the symbol its derived row states: its parent's
/// `lane_twin_symbol` fact), or `None` for any other account and for a twin whose parent states none. The rows MARK a
/// derived twin ([`AccountDirectory::is_derived_lane_twin`]); an operator's own account that spells the label is a
/// real account and is not asked.
pub(crate) fn derived_twin_symbol(
    accounts: &AccountDirectory,
    venue: &str,
    label: &AccountLabel,
) -> Option<String> {
    let text = label.text()?;
    if !accounts.is_derived_lane_twin(venue, text) {
        return None;
    }
    vike_config::account_arming::account_symbol(Some(accounts), venue, label).map(str::to_string)
}

/// **Open a started lane twin's price lane at once** (`TradeLeaseRegistry::warm_price`). The twin's mounted symbol
/// (`BTCUSDT.P`) is on no strategy mount, so no boot feed prices it and nothing else would until the door's
/// first opening order asked, which then waited out the facts look-up, the datahub dial and the pump's first
/// frame. Asked here, the lane is priced by the time the venue balance has landed and the door lets an
/// opening order through. On a thread of its own (a lease round trip and a datahub subscribe, each with its
/// own bound, must not hold up the following of the other accounts' rows); a thread that cannot start is
/// said, and the door's own ask stands.
pub(super) fn warm_twin_price(
    facts: &Arc<TradeLeaseRegistry>,
    accounts: &AccountDirectory,
    venue: &str,
    label: &AccountLabel,
) {
    let Some(symbol) = derived_twin_symbol(accounts, venue, label) else { return };
    let Some(route_key) = account_of(venue, *label) else { return };
    let facts = Arc::clone(facts);
    let spawned = std::thread::Builder::new()
        .name("twin-price-warm".to_string())
        .spawn(move || facts.warm_price(route_key, &symbol));
    if let Err(e) = spawned {
        tracing::warn!(
            error = %e,
            "the lane twin's price lane could not be opened at its start; its first order asks"
        );
    }
}

/// **Wait, at most `bound` ([`vike_tradehub_core::FIRST_BALANCE_BOUND`] in production), until the door no longer holds `route_key` for its venue balance**
/// (decision 0246): the started engine judges orders on `seed_cash` until its leg's first pass lands the venue's
/// figure, and the account is reported as running only after that, so an operator who sees it running can trade it.
/// Returns at once for an account no start announced a wait for (a `paper` account, a start with no reconcile
/// leg). Blocks the ONE `account-watch` thread like [`AccountFollowWorldLive::await_cancels`] does, so for up to the bound no
/// other account's start, stop or retry is looked at; it ends at once when the process stop flag is raised. A
/// venue that did not answer in time is said once, and the door's hold (with the leg's reason) is what is left.
pub(super) fn await_first_balance(
    facts: &TradeLeaseRegistry,
    route_key: AccountRef,
    stop: &AtomicBool,
    bound: Duration,
) {
    use crate::server::symbol_admission::AccountReadiness;
    let started = Instant::now();
    while facts.awaiting_balance(route_key).is_some() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if started.elapsed() >= bound {
            let why = facts.awaiting_balance(route_key).map(|w| w.why).unwrap_or_default();
            tracing::warn!(
                "ARMING: {route_key} is RUNNING, but its venue balance has not reached its engine after \
                 {bound:?} ({why}); its OPENING orders and mounts are refused, by name, until the reconcile \
                 pass answers. Covered reducing orders, cancels and exits are not held"
            );
            return;
        }
        std::thread::sleep(SETTLE_POLL);
    }
}
