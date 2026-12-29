//! `server::unlatch` — the control door's gate for the UN-LATCH of one mount's budget
//! (`CommandWire::UnlatchMount`, decision 0239).
//!
//! A mount that breached its `MountBudget` is latched liquidate-only for good. The verb clears it when the mount is
//! flat and quiet and re-arms its loss budget from where it stands. This module is the edge's half: it judges the
//! frame against the PUBLISHED mount rows BEFORE the `Ack`, so the operator reads the cause in words instead of a
//! note in recent-events.
//!
//! * **It is advice, the core is the authority.** The published rows carry the mount's latch flag and attributed
//!   position, not its live orders or armed conditionals (a mount's order rows are not attributed in the
//!   snapshot), so a frame this gate lets through can still be refused by the core, in a recent-events note and a
//!   WARN, and the CLI says `sent`, not `accepted`.
//! * **What it refuses**: an empty id, a mount the node does not run (the refusal lists the ones it does), a mount
//!   that is not latched, and a mount that still holds a position, saying whether its budget flattens it (the
//!   latch offers the close again at every sweep), the operator's stop-and-close is closing it, or its budget is
//!   cancel-only (the operator closes it by hand).
//! * **What it does not ask**: the tier and the trading state. An un-latch writes nothing at a venue, and every
//!   order the mount then emits passes the ordinary gates and its re-armed budget.
//! * **The core's spelling.** The id the operator typed is sanitized as the core stores it (`maker-a` finds
//!   `maker_a`) and the command carries the PUBLISHED id.

use vike_execution::MountView;
use vike_hub_protocol::refusal::HubRefusal;
use vike_tradehub_client::wire::CommandWire;

use crate::refusals::RefusalTradehubDoor;

/// What the gate decided for one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlatchPlan {
    /// Not an un-latch (every other verb), or a node that cannot judge it (no mount row published, which also
    /// covers a node that runs none): the frame goes on, and the core's verdict stands.
    Pass,
    /// Refused before the `Ack`, with the cause in words: the refusal FRAME of a [`RefusalTradehubDoor`] id.
    Refuse(HubRefusal),
    /// Send it: `mount_id` is the published spelling of the mount's id.
    Send {
        /// The id as the mount rows publish it.
        mount_id: String,
    },
}

/// Judge `cmd` against the published `mounts` ([`UnlatchPlan`]). Pure: reads nothing but its arguments, so a
/// Preview surface may call it too.
#[must_use]
pub fn plan_unlatch(cmd: &CommandWire, mounts: &[MountView]) -> UnlatchPlan {
    let CommandWire::UnlatchMount { mount_id } = cmd else {
        return UnlatchPlan::Pass;
    };
    let typed = mount_id.trim();
    if typed.is_empty() {
        return UnlatchPlan::Refuse(RefusalTradehubDoor::UnlatchEmptyMountId.into());
    }
    if mounts.is_empty() {
        // Nothing published (a core that has not published its mounts, or one that runs none): the core answers,
        // as it does for every verb this gate has no evidence about.
        return UnlatchPlan::Pass;
    }
    let Some(m) = mount_named(mounts, typed) else {
        return UnlatchPlan::Refuse(
            RefusalTradehubDoor::UnlatchUnknownMount {
                typed: typed.to_string(),
                ids: mount_ids(mounts),
            }
            .into(),
        );
    };
    let (id, venue, symbol) = mount_words(m);
    if !m.latched {
        return UnlatchPlan::Refuse(
            RefusalTradehubDoor::UnlatchNotLatched { id, venue, symbol }.into(),
        );
    }
    if m.position.abs() > 1e-12 {
        // A closing mount's budget went at its close's begin: the stop-and-close is what closes it.
        let how = if m.stopped == Some(vike_execution::MountStopCause::Closing) {
            "the operator's stop-and-close is closing it (`vike-trader trade strategy unmount --close`): the core \
             offers its close again at every sweep and unmounts the mount once it is flat, its latch with it"
        } else if m.budget.is_some_and(|b| b.loss_action == vike_model::MountLossAction::Flatten) {
            "its budget flattens it: the latch offers the close again at every sweep (the 30 s clock and every \
             closed bar) until it is flat"
        } else {
            "its budget is cancel-only (`policy.mount_loss_action` is `cancel_only`), so nothing closes it: \
             close it by hand (`vike-trader trade position flatten`)"
        };
        return UnlatchPlan::Refuse(
            RefusalTradehubDoor::UnlatchPositionOpen {
                id,
                venue,
                symbol,
                position: m.position,
                how,
            }
            .into(),
        );
    }
    UnlatchPlan::Send { mount_id: m.mount_id.name().to_owned() }
}

/// The row of `mounts` the operator's `typed` id names: the text sanitized as the core stores an id
/// (`vike_model::mount_id_with`) and looked up once among the interned ids (`MountId::find`, never
/// interning it), then compared as an id. `None` for a text no mount carries.
fn mount_named<'a>(mounts: &'a [MountView], typed: &str) -> Option<&'a MountView> {
    let want = vike_model::mount_id_with(Some(typed), "", "", "");
    let want = vike_model::MountId::find(&want)?;
    mounts.iter().find(|m| m.mount_id == want)
}

/// The ids of `mounts`, as a refusal lists them.
fn mount_ids(mounts: &[MountView]) -> String {
    mounts.iter().map(|m| m.mount_id.name()).collect::<Vec<_>>().join(", ")
}

/// A mount row's id, venue and symbol as a refusal's words.
fn mount_words(m: &MountView) -> (String, String, String) {
    let venue = m.venue.map_or_else(String::new, |v| v.word().to_owned());
    (m.mount_id.name().to_owned(), venue, m.symbol.as_str().to_owned())
}

/// The RESUME's twin of [`plan_unlatch`] (`CommandWire::ResumeMount`, decision 0305), on the same plan: an empty id, a
/// mount the node does not run (the refusal lists the ones it does) and one its not-active policy did not stop are
/// refused before the `Ack`, typed; the command carries the published id. Advice as the un-latch's: the core judges
/// again and says its verdict in recent events. Pure.
#[must_use]
pub fn plan_resume(cmd: &CommandWire, mounts: &[MountView]) -> UnlatchPlan {
    let CommandWire::ResumeMount { mount_id } = cmd else {
        return UnlatchPlan::Pass;
    };
    let typed = mount_id.trim();
    if typed.is_empty() {
        return UnlatchPlan::Refuse(RefusalTradehubDoor::ResumeEmptyMountId.into());
    }
    if mounts.is_empty() {
        return UnlatchPlan::Pass;
    }
    let Some(m) = mount_named(mounts, typed) else {
        return UnlatchPlan::Refuse(
            RefusalTradehubDoor::ResumeUnknownMount {
                typed: typed.to_string(),
                ids: mount_ids(mounts),
            }
            .into(),
        );
    };
    if m.stopped.is_none() {
        let (id, venue, symbol) = mount_words(m);
        return UnlatchPlan::Refuse(
            RefusalTradehubDoor::ResumeNotStopped { id, venue, symbol }.into(),
        );
    }
    UnlatchPlan::Send { mount_id: m.mount_id.name().to_owned() }
}
