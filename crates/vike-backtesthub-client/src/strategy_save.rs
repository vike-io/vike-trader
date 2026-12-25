//! **The ONE verdict on writing a strategy file a LIVE mount trades** (the owner's ruling of 2026-12-10).
//!
//! Every writer of a strategy file asks it before a byte is written: the backtesthub's `Request::SaveStrategyFile`
//! (Studio's Save, MCP's `save_strategy_file`, any client), and `vike-trader strategy migrate`. The facts are
//! `vike_secrets::live_strategy::live_mounts_trading` (which mounts trade the file live); the verdict is
//! [`live_save_verdict`]:
//!
//! | the file | the writer | the verdict |
//! |---|---|---|
//! | in the strategy library (`vendor/vike-strategies`) | anyone, `admin` included | [`RefusalBacktesthubStrategySave::LibraryWrite`]: the library is edited in the repository and shipped by a deploy |
//! | no live mount trades it | anyone the verb admits | written |
//! | a live mount trades it | a role below `trader` (`reader`, `backtester`) | [`RefusalBacktesthubStrategySave::LiveBelowTrader`] |
//! | a live mount trades it | MCP's `save_strategy_file`, any role: it never confirms | [`RefusalBacktesthubStrategySave::LiveFromMcp`] |
//! | a live mount trades it | `trader`, `admin`, the box's own key, without `confirm_live` | [`RefusalBacktesthubStrategySave::LiveUnconfirmed`]: the writer asks its person, then sends `confirm_live` |
//! | a live mount trades it | `trader`, `admin`, the box's own key, with `confirm_live` | written |
//! | the facts cannot be read | anyone | [`RefusalBacktesthubStrategySave::LiveUnread`]: a save cannot be judged safe |
//!
//! A connection signed by the box's own hub key names no person; it is the operator's own tool, and it may confirm.
//! Studio tells the confirm refusal by its id ([`asks_live_confirm`]) and asks "a live strategy trades this file —
//! save?".

vike_errors::error_enum! {
    /// Why a write of a strategy file a live mount trades was refused, nothing written (the module doc's table).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubStrategySave with ids RefusalBacktesthubStrategySaveId {
        /// A live mount trades the file and this writer may not confirm a change to live code.
        LiveBelowTrader { file: String, mounts: String } => "backtest.strategy_save.live_below_trader":
            "strategy file {file:?} is not saved: a LIVE strategy trades it ({mounts}), and a change to live code \
             needs the `trader` or `admin` role and a confirmation (an MCP save never confirms). Save it under \
             another name to work on it.",
        /// A live mount trades the file and the writer did not confirm.
        LiveUnconfirmed { file: String, mounts: String } => "backtest.strategy_save.live_confirm":
            "strategy file {file:?} is not saved: a LIVE strategy trades it ({mounts}). Saving changes the code \
             it trades from its next start; confirm to save it (Studio asks you; `vike-trader strategy migrate \
             --confirm-live`; on the wire, `confirm_live`).",
        /// MCP's save of a file a live mount trades: MCP never confirms one, so its tool answers this in place of
        /// [`RefusalBacktesthubStrategySave::LiveUnconfirmed`].
        LiveFromMcp { file: String } => "backtest.strategy_save.live_from_mcp":
            "strategy file {file:?} is not saved: a LIVE strategy trades it, and an MCP save never changes live \
             code. Save it under another name, or save it from Studio, which asks you to confirm.",
        /// A write into the strategy LIBRARY (`vendor/vike-strategies`), refused for every writer and role, `admin`
        /// included (the owner's ruling of 2026-12-10): it is edited in the repository and shipped by a deploy.
        LibraryWrite { file: String } => "backtest.strategy_save.library":
            "strategy file {file:?} is not saved: it is in the read-only strategy library \
             (vendor/vike-strategies), which is edited in the repository's `strategies/` folder and shipped by a \
             deploy. Copy it into your own strategies folder and edit the copy there (for a mount, `vike-trader config \
             profile create daemon --strategy vendor/vike-strategies/<file>` copies it in).",
        /// Which mounts trade the file could not be read, so the save cannot be judged safe.
        LiveUnread { file: String, why: String } => "backtest.strategy_save.live_unread":
            "strategy file {file:?} is not saved: which live mounts trade it cannot be read ({why}).",
    }
}

/// The backtesthub answers a refused save as the hubs' refusal frame (`crate::proto::Response::Refused`), as its
/// other declared refusals (`crate::refusals`).
impl From<RefusalBacktesthubStrategySave> for vike_hub_protocol::refusal::HubRefusal {
    fn from(refusal: RefusalBacktesthubStrategySave) -> Self {
        Self::new(refusal.id().word(), &refusal).with_error(refusal.checked_error())
    }
}

/// **The verdict** (the module doc's table) on writing `file`: refused outright when `in_library` (the write lands in,
/// or names, the strategy library `vendor/vike-strategies`: `vike_strategy::library_relative`, or a path under that
/// folder), whoever asks; else judged on `traded` (the live mounts that trade it, or why that cannot be read:
/// `vike_secrets::live_strategy::live_mounts_trading`), whether this writer `may_confirm` (a `trader`, an `admin`,
/// the box's own key or a person at the box's own CLI) and whether it confirmed.
///
/// # Errors
/// The refusal, nothing to be written.
pub fn live_save_verdict(
    file: &str,
    in_library: bool,
    traded: Result<Vec<String>, String>,
    may_confirm: bool,
    confirm_live: bool,
) -> Result<(), RefusalBacktesthubStrategySave> {
    if in_library {
        return Err(RefusalBacktesthubStrategySave::LibraryWrite { file: file.to_string() });
    }
    let mounts = traded.map_err(|why| RefusalBacktesthubStrategySave::LiveUnread {
        file: file.to_string(),
        why,
    })?;
    if mounts.is_empty() {
        return Ok(());
    }
    let (file, mounts) = (file.to_string(), mounts.join("; "));
    match (may_confirm, confirm_live) {
        (false, _) => Err(RefusalBacktesthubStrategySave::LiveBelowTrader { file, mounts }),
        (true, false) => Err(RefusalBacktesthubStrategySave::LiveUnconfirmed { file, mounts }),
        (true, true) => Ok(()),
    }
}

/// Whether `refused` (a save's or a home write's call error) is the refusal a confirmation answers, read off the
/// refusal frame's ID, never its words: what Studio asks "a live strategy trades this file — save?" for.
#[must_use]
pub fn asks_live_confirm(refused: &vike_hub_protocol::call::HubCallError) -> bool {
    matches!(
        refused,
        vike_hub_protocol::call::HubCallError::Refused { id: Some(id), .. }
            if RefusalBacktesthubStrategySaveId::from_number(
                vike_hub_protocol::catalog_id::number_of(id)
            )
                == Some(RefusalBacktesthubStrategySaveId::LiveUnconfirmed)
    )
}

#[path = "strategy_save_tests.rs"]
#[cfg(test)]
mod strategy_save_tests;
