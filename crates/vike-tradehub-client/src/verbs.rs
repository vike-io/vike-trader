//! **The node's requests as the command table sees them** (decision 0288's amendment of 2026-12-10): each request's
//! name for a log line or a refusal ([`request_kind`]) and its row of THE command table ([`command_roles`],
//! `vike_hub_protocol::access`'s module doc). Both are EXHAUSTIVE over [`Request`] with no `_` arm, so a new request
//! fails to compile until it is named and placed. `backtester` sends nothing here but the status block (`Status`: the
//! process's own numbers, no trading fact): the trading hub is the side of the research cloud's line it never
//! reaches, so its column is `false` on every other row.
//!
//! The node judges a person's every request by [`command_roles`] before its arm runs
//! (`crates/vike-tradehub/src/server/session.rs`'s `serve_session`), and `vike-mcp` shows a node tool by it. The
//! arms keep their own gates for a shared key, which carries no role (the key's scope, the account plane's barrier).

use vike_hub_protocol::access::{CommandRoles, Role};
use vike_hub_protocol::auth::VerbScope;

use crate::proto::Request;
use crate::wire::{AccountVerbWire, CommandWire};

/// A request's variant name, for a log line or a refusal: never its payload.
pub fn request_kind(request: &Request) -> &'static str {
    match request {
        Request::SubscribeWith(_) => "SubscribeWith",
        Request::FrameRead => "FrameRead",
        Request::ObserveResync => "ObserveResync",
        Request::ObserveSeries { .. } => "ObserveSeries",
        Request::Snapshot => "Snapshot",
        Request::Command { .. } => "Command",
        Request::Preview(_) => "Preview",
        Request::Ping => "Ping",
        Request::StrategyStatus => "StrategyStatus",
        Request::SettingsShow => "SettingsShow",
        Request::Directory => "Directory",
        Request::VenueRead { .. } => "VenueRead",
        Request::AccountRestart { .. } => "AccountRestart",
        Request::Account(_) => "Account",
        Request::Status => "Status",
    }
}

/// **This request's row of THE command table**: the reads are `reader`'s, the commands, their dry run and an
/// account's restart `trader`'s, and a settings write and account administration `admin`'s (decision 0288's
/// amendments of 2026-11-16 and 2026-12-10). Only `Status` is open to `backtester`. What a row DOES
/// ([`CommandRoles::writes`]) is its scope's but for three: a dry run writes nothing, and the account list and the
/// held-credential read are an admin's READS.
pub fn command_roles(request: &Request) -> CommandRoles {
    let admin = |writes| CommandRoles { least: Some(Role::Admin), backtester: false, writes };
    match request {
        Request::SubscribeWith(_)
        | Request::FrameRead
        | Request::ObserveResync
        | Request::ObserveSeries { .. }
        | Request::Snapshot
        | Request::Ping
        | Request::StrategyStatus
        | Request::SettingsShow
        | Request::Directory
        | Request::VenueRead { .. } => CommandRoles::of_scope(VerbScope::Read, false),

        // The daemon's status block (`vike_hub_protocol::status`): every role's, `backtester` too, since it carries
        // the process's own numbers and no trading fact.
        Request::Status => CommandRoles::of_scope(VerbScope::Read, true),

        // Writing ANY setting is the admin role's (the owner's "1A" of 2026-11-16).
        Request::Command { command: CommandWire::SetSetting { .. }, .. } => admin(true),
        Request::Command { .. } | Request::AccountRestart { .. } => {
            CommandRoles::of_scope(VerbScope::Write, false)
        }
        // A command's dry run: sent by whoever may send the command, and it changes nothing.
        Request::Preview(_) => {
            CommandRoles { writes: false, ..CommandRoles::of_scope(VerbScope::Write, false) }
        }

        // Account administration: key material and the filing around it (decision 0065).
        Request::Account(account) => admin(!matches!(
            account.verb,
            AccountVerbWire::List | AccountVerbWire::HeldCredentials { .. }
        )),
    }
}

#[cfg(test)]
#[path = "verbs_tests.rs"]
mod verbs_tests;
