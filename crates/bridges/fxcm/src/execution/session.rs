//! Opening the exec thread's ForexConnect session: the login and its retries, every command refused while there is none, the learning announced, a quote read.

use super::confirm::ack_confirms;
use super::*;
use crate::refusals::RefusalFxcmOrder;
use vike_bridge_core::exec_actor::OrderKeyed;
use vike_bridge_core::rest::{VenueRest, VenueRestRefusing, cancel_refused};

/// How long one spell of refusing lasts when the login will NEVER be tried again (a refused credential):
/// the spell is only the unit the loop is restarted in, so its length decides nothing.
pub(super) const TERMINAL_SPELL: Duration = Duration::from_secs(3600);

/// How a spell of refusing ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Spell {
    /// The pause is over: log in again.
    Elapsed,
    /// `Shutdown`, or every sender is gone: leave.
    Stop,
}

/// Refuse every command with the login's failure `error` ([`RefusalFxcmOrder::SessionUnavailable`]) until `until`,
/// calling `tick` every [`EVENT_POLL`] (it answers the `confirm` lane). A session that is not open answers each command
/// at once — it never leaves one waiting — and still stops on `Shutdown`, so `ExecutionClientActor::detach` joins this
/// thread.
///
/// Each answer is the one form of an arming refusal, `vike_bridge_core::venue_adapter::refuse_command`
/// (the owner's B-15): a submit is `OrderSubmitted` then a terminal `OrderRejected` (its error); a cancel of an order
/// this thread refused is a terminal `OrderCanceled`, of any other (an earlier process's, which the venue may hold)
/// the non-terminal `OrderCancelRejected`; a modify the non-terminal `OrderModifyRejected` (its error; owner,
/// 2026-11-11).
/// This loop is not `run_loop` because it ticks.
///
/// ⚠ **The first version of a dead session's arm was `Err(_) => return`, and the two things it dropped were the
/// error text AND the orders.** Returning closed the command channel, so a submit that lost the race with the
/// thread's exit was simply discarded — no `OrderSubmitted`, no terminal, nothing — which is the silent vanish the
/// venue-adapter contract forbids, and the 45 seconds of nothing
/// `crates/bridges/fxcm/tests/fxcm_smokes/fxcm_live_smoke.rs` reported as one mute timeout.
pub(super) fn refuse_every_command(
    events: &EventSender,
    rx: &Receiver<ExecutionClientActorCommand>,
    error: &str,
    until: Instant,
    mut tick: impl FnMut(),
) -> Spell {
    let why = RefusalFxcmOrder::SessionUnavailable { error: error.to_string() };
    let cancel = RefusalFxcmOrder::SessionUnavailableCancel { error: error.to_string() };
    loop {
        tick();
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Spell::Elapsed;
        }
        match rx.recv_timeout(left.min(EVENT_POLL)) {
            Ok(cmd) => {
                if !refuse(events, cmd, &why, &cancel) {
                    return Spell::Stop;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Spell::Stop,
        }
    }
}

/// **`refuse_command`, with this bridge's own words on a cancel too**: the cancel of an order this thread refused ends it
/// (`vike_bridge_core::rest::VenueRestRefusing`'s answer), and the cancel of any other, which an earlier process placed and
/// the venue may still hold, is the non-terminal `OrderCancelRejected` in `cancel`'s words, which are the shared answer's
/// (`VenueRestRefusing`'s `not_sent`) under an id of this bridge, never the venue's. Every other command is `why`'s, as
/// `refuse_command` answers it. `false` on `Shutdown`.
fn refuse(
    events: &EventSender,
    cmd: ExecutionClientActorCommand,
    why: &RefusalFxcmOrder,
    cancel: &RefusalFxcmOrder,
) -> bool {
    let keys = match cmd {
        ExecutionClientActorCommand::Cancel { key, .. } => vec![key],
        ExecutionClientActorCommand::CancelBatch { keys, .. } => keys
            .keys
            .iter()
            .map(|&key| OrderKeyed { key, sessions: Arc::clone(&keys.sessions) })
            .collect(),
        cmd => return refuse_command(events, cmd, why.clone()),
    };
    let rest = VenueRestRefusing { why: Box::new(why.clone()) };
    for key in keys {
        let answer = match rest.cancel_order(key.key, &key.sessions) {
            Ok(_) => cancel_event(key.key, ExecutionClientActorCancelOutcome::Canceled),
            Err(e) => cancel_refused(key.key, e.refusal(), cancel.clone()),
        };
        // `CoreGone`: the core has exited, so there is nothing left to tell.
        let _ = events.blocking_send(answer);
    }
    true
}

/// Log in; while that fails, REFUSE every command with the latest reason and try again after each
/// pause of `pause_for(failed attempts so far)` — for the life of the mount, because a login fails
/// for reasons that heal (FXCM's host discovery is down for a weekend close) and the account used to
/// stay dead until a process restart. `None` = the client was shut down before a session opened.
///
/// ⚠ **Refusing stays loud while the session is down**: each reason carries the
/// `crate::SESSION_UNAVAILABLE` MARKER so a consumer can tell a dead SESSION from a venue reject.
/// `crates/bridges/fxcm/tests/fxcm_smokes/fxcm_live_smoke.rs`'s `OrderRejected` arm treats a venue reject as
/// acceptable ("market closed") and passes — so without the marker a dead demo account would land in
/// that arm and read GREEN.
///
/// ⚠ **A REFUSED credential ends the retrying** ([`FxcmError::credentials_refused`], the TYPE the login's failure was
/// built as, never its words): after one such failure the thread logs in no more and refuses every command until shut
/// down, one `error!` line saying so. Any other failure (a host that is down) keeps the schedule.
///
/// ⚠ **A command that queued DURING the login that finally succeeds is refused, not placed**: the
/// login blocks this thread for up to the shim's whole wait, the stuck-order watchdog has by then
/// timed the order out and told the book it was rejected, and placing it on a late session would
/// leave a live order the book does not know. (The FIRST login is different and unchanged: nothing
/// has refused or timed out anything yet, so what queued behind it is served.)
pub(super) fn open_session<S>(
    mut login: impl FnMut() -> Result<S, FxcmError>,
    events: &EventSender,
    rx: &Receiver<ExecutionClientActorCommand>,
    confirms: &Receiver<ConfirmRequest>,
    pause_for: impl Fn(u32) -> Duration,
) -> Option<S> {
    let mut failed = 0u32;
    let mut error = String::new();
    loop {
        // A RETRY takes its turn behind the other session's retry (the first login does not: unchanged).
        let turn = (failed > 0).then(one_retry_at_a_time);
        let attempt = login();
        drop(turn);
        match attempt {
            Ok(session) if failed == 0 => return Some(session),
            Ok(session) => {
                tracing::info!(
                    target: "vike_fxcm",
                    venue = "fxcm",
                    failed_attempts = failed,
                    "fxcm: the ForexConnect session opened after {failed} failed attempt(s); this \
                     mount accepts orders again"
                );
                let late = RefusalFxcmOrder::SessionOpenedLate { error: error.clone() };
                let cancel = RefusalFxcmOrder::SessionOpenedLateCancel { error: error.clone() };
                while let Ok(cmd) = rx.try_recv() {
                    if !refuse(events, cmd, &late, &cancel) {
                        return None;
                    }
                }
                return Some(session);
            }
            Err(e) => {
                failed += 1;
                error = e.to_string();
                let reason = RefusalFxcmOrder::SessionUnavailable { error: error.clone() };
                if e.credentials_refused() {
                    // TERMINAL: a rotated or mistyped password does not heal, and every further failed
                    // login may count towards a lockout. Keep refusing, as a dead session always did,
                    // but never log in again; only `Shutdown` ends this.
                    tracing::error!(
                        target: "vike_fxcm",
                        venue = "fxcm",
                        reason = %reason,
                        "fxcm: the ForexConnect session did not open — {CREDENTIALS_REFUSED}; every \
                         command this mount receives will be REJECTED with this reason"
                    );
                    while refuse_every_command(
                        events,
                        rx,
                        &error,
                        Instant::now() + TERMINAL_SPELL,
                        || ack_confirms(confirms),
                    ) == Spell::Elapsed
                    {}
                    return None;
                }
                let pause = pause_for(failed);
                if failed == 1 {
                    tracing::error!(
                        target: "vike_fxcm",
                        venue = "fxcm",
                        reason = %reason,
                        "fxcm: the ForexConnect session did not open — every command this mount \
                         receives will be REJECTED with this reason until a login succeeds; the \
                         login is retried, first in {} s and then at growing pauses",
                        pause.as_secs()
                    );
                } else {
                    tracing::warn!(
                        target: "vike_fxcm",
                        venue = "fxcm",
                        reason = %reason,
                        failed_attempts = failed,
                        "fxcm: the ForexConnect session still did not open; every command is still \
                         REJECTED; the next attempt is in {} s",
                        pause.as_secs()
                    );
                }
                let spell =
                    refuse_every_command(events, rx, &error, Instant::now() + pause, || {
                        ack_confirms(confirms)
                    });
                if spell == Spell::Stop {
                    return None;
                }
            }
        }
    }
}

/// **Tell the host this bridge has LEARNED the venue**: `ExecLink{up:true}` (`vike_execution::TradeLinkUpdate`), stamped
/// with the account's route key, once per start, when its ForexConnect session opens. This bridge learns nothing more by
/// waiting: the orders a previous process placed are routed when its host TEACHES them (`adopt_taught`, every pass), and
/// it rebinds no order of an earlier adapter by itself. The gatewayhub that supervises the session (decision 0164 verdict
/// 7(b), amended 2026-11-21) holds a rebuilt session until this word comes, and holds a session whose bridge never says it
/// (`watch_learning`); a session the SDK later gives up on is told by the cell, never by an `up: false` here.
///
/// ⚠ Only a HOSTED client says it (`spawn_execution_client_reporting`): the host must consume `Ingest::TradeLink` itself, and
/// the front door's callers read venue events only.
pub(super) fn announce_learned(events: &EventSender) {
    let update = TradeLinkUpdate {
        route_key: events.route_key.unwrap_or(
            vike_model::accounts::account_keys::AccountRef::sole_account_of(
                crate::reconcile::VENUE,
            ),
        ),
        venue: crate::reconcile::VENUE,
        up: true,
        at_timestamp_ms: vike_model::now_ms(),
    };
    if events.execution_link(update).is_err() {
        tracing::debug!(
            venue = "fxcm",
            "fxcm: the session's learning was not announced: the event lane is closed"
        );
    }
}

/// `instrument`'s `(bid, ask)` NOW, the one row of one refresh bounded by the shim's pre-send bound
/// (`FxcmSession::quote`; it used to be the whole Offers table under its 8 s bound, the review of 2026-11-16, finding 6),
/// or `None`, said in a warning, when it cannot be read: a fired close then closes by trade id under its limit first,
/// any other order rests as the take-profit (`close::CloseDesk::route_order`).
pub(super) fn quote_of(session: &FxcmSession, instrument: &str) -> Option<(f64, f64)> {
    let quote = match session.quote(instrument) {
        Ok(Some((bid, ask))) => close::usable_quote(bid, ask),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(venue = "fxcm", instrument, "fxcm: the quote could not be read: {e}");
            None
        }
    };
    if quote.is_none() {
        tracing::warn!(
            venue = "fxcm",
            instrument,
            "fxcm: no quote for {instrument}, so a reduce-only limit cannot be judged against the market: a fired close \
             closes its trades by id never worse than its price first and rests as their take-profit if that misses, and \
             any other rests as their take-profit"
        );
    }
    quote
}
