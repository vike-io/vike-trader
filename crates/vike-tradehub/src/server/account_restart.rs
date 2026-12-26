//! `server::account_restart` — the body of the `Request::AccountRestart` arm (decision 0314): an operator asks the
//! RUNNING tradehub to restart ONE account, and no other. Split out of `session.rs` so the whole reply is decidable
//! without a socket.
//!
//! The door only reads the address and hands the ask to the account watcher (`crate::account_follow::ask_restart`),
//! the one thread where every start, stop and retry of an account is decided, so a restart never races one. What the
//! watcher does (a NOT RUNNING account asked again now; a RUNNING one's venue SESSION restarted over its own lease, or
//! with `engine` its ENGINE restarted only while it holds nothing) is `AccountFollowWatcher::restart_asked`'s doc.
//!
//! * **It arms nothing.** An account whose rows do not run it (inactive, absent, two tiers) is refused by the watcher:
//!   the row stays the only switch (decision 0169 item 1).
//! * **Control scope** (the session arm checks it and re-reads the device's role): it changes what an account's
//!   session is doing, like `trade account halt`, and arms no account the operator's row did not.
//! * **Bounded.** The door waits [`RESTART_ANSWER_BOUND`] for the watcher's answer, below the client's one-shot wait; a
//!   start that takes longer (a venue login, the first balance) goes on and is answered `StillWorking`.
//! * **Refusals are the refusal frame** of an `RefusalTradehubAccountRestart` (`crate::refusals`), never one of the outcomes.

use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use vike_model::VENUES;
use vike_model::accounts::account_keys::parse_wire_account;
use vike_tradehub_client::proto::{AccountRestartWire, Response};

use super::symbol_admission::account_of;
use super::venue_read::echoed;
use crate::account_follow::{AccountRestartOutcome, ask_restart};
use crate::refusals::RefusalTradehubAccountRestart;

/// How long the door waits for the watcher's answer: below the client's own one-shot wait, so a slow start comes back
/// as the node's `StillWorking` and not as the client's timeout.
pub(crate) const RESTART_ANSWER_BOUND: Duration = Duration::from_secs(50);
const _: () = assert!(
    RESTART_ANSWER_BOUND.as_secs()
        < vike_tradehub_client::liveness::ONE_SHOT_REPLY_TIMEOUT.as_secs(),
    "the node answers before the client stops waiting"
);

/// **The reply to one `Request::AccountRestart`** for `venue`'s `account` (`DEFAULT` or its label), its ENGINE too when
/// `engine`. Blocking, at most `bound` ([`RESTART_ANSWER_BOUND`] in production): called on the connection's own thread,
/// never on the core's.
pub(super) fn account_restart_reply(
    venue: &str,
    account: &str,
    engine: bool,
    bound: Duration,
) -> Response {
    let refused = |refusal: RefusalTradehubAccountRestart| Response::Refused(refusal.into());
    let unknown_venue = || {
        let (venue, roster) = (echoed(venue), VENUES.join(", "));
        refused(RefusalTradehubAccountRestart::UnknownVenue { venue, roster })
    };
    if !VENUES.contains(&venue) {
        return unknown_venue();
    }
    let label = match parse_wire_account(account) {
        Ok(label) => label,
        Err(e) => {
            let (account, why) = (echoed(account), e.to_string());
            return refused(RefusalTradehubAccountRestart::BadAccount { account, why });
        }
    };
    // `venue` is a roster word (checked above), so it is a venue's: the key is the door's one reading.
    let Some(route_key) = account_of(venue, label) else { return unknown_venue() };
    let Some(answer) = ask_restart(route_key, engine) else {
        return refused(RefusalTradehubAccountRestart::NotFollowing { route_key });
    };
    let outcome = match answer.recv_timeout(bound) {
        Ok(AccountRestartOutcome::Refused(refusal)) => return refused(refusal),
        Ok(AccountRestartOutcome::Started) => AccountRestartWire::Started,
        Ok(AccountRestartOutcome::NotRunning(reason)) => AccountRestartWire::NotRunning { reason },
        Ok(AccountRestartOutcome::SessionRestarting) => AccountRestartWire::SessionRestarting,
        Ok(AccountRestartOutcome::EngineRestarted) => AccountRestartWire::EngineRestarted,
        Err(RecvTimeoutError::Timeout) => AccountRestartWire::StillWorking,
        Err(RecvTimeoutError::Disconnected) => {
            return refused(RefusalTradehubAccountRestart::Stopping);
        }
    };
    Response::AccountRestart(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id of a refusal frame, or a panic naming what came instead.
    fn refusal_id(reply: &Response) -> &str {
        let Response::Refused(refusal) = reply else { panic!("a refusal frame, got {reply:?}") };
        refusal.id.as_str()
    }

    /// What the door refuses before it asks anything: an unknown venue and a malformed account word, by id.
    #[test]
    fn the_door_refuses_a_bad_address_before_it_asks() {
        let unknown = account_restart_reply("nasdaq", "DEFAULT", false, Duration::ZERO);
        assert_eq!(refusal_id(&unknown), "tradehub.account_restart.unknown_venue");
        let bad = account_restart_reply("bybit", "", false, Duration::ZERO);
        assert_eq!(refusal_id(&bad), "tradehub.account_restart.bad_account");
    }

    /// A node whose watcher does not follow the rows (none was spawned in this test process) refuses at once: the ask is
    /// never left to time out.
    #[test]
    fn a_node_that_follows_no_rows_refuses_at_once() {
        let reply = account_restart_reply("bybit", "DEFAULT", false, Duration::from_secs(5));
        assert_eq!(refusal_id(&reply), "tradehub.account_restart.not_following");
    }
}
