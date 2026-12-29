//! The edge state of the POSITION WITHOUT STOP line: which positions of an account were already said to
//! have no stop, so a pass says only what CHANGED (entered, restated on the summary clock, left).
//!
//! Pure: no engine, no `tracing`. What counts as cover, which positions are judged and the lines
//! themselves are vike-core's (`crates/vike-core/src/runtime/cold/reconcile_stops.rs`'s
//! `note_positions_without_stop`), which builds each pass's [`NakedPositionGap`]s and hands them to
//! [`NakedPositions::observe`]. Held by [`super::ReconcileHeldAnnouncer`]: reconcile boundary only, one row
//! per account, emptied by an account stop.

use std::collections::HashMap;

use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::PositionSide;

use super::held::HELD_SUMMARY_INTERVAL_MS;

/// How many consecutive EMPTY position reports read as "flat" (two).
const EMPTY_PASSES_TO_CLEAR: u8 = 2;

/// One position found short of cover this pass.
pub struct NakedPositionGap {
    /// `(symbol, position_side)`: what makes two positions the same one across passes.
    pub key: (Symbol, PositionSide),
    /// +1 long, -1 short: the position's direction (a `Both` row by the sign of its quantity).
    pub dir: i32,
    /// The venue's absolute quantity.
    pub size: f64,
    /// How much of it the stops found cover.
    pub covered: f64,
}

/// What [`NakedPositions::observe`] found this pass.
#[derive(Default)]
pub struct NakedPositionsSeen<'g> {
    /// Bare for the second pass running: named now.
    pub entered: Vec<&'g NakedPositionGap>,
    /// Said earlier, still bare, and the summary clock is due.
    pub restate: Vec<&'g NakedPositionGap>,
    /// Said earlier, covered or gone now.
    pub left: Vec<(Symbol, PositionSide)>,
}

/// One account's edge state.
#[derive(Debug, Default)]
struct AccountNaked {
    /// Named, and not yet covered or closed.
    said: Vec<(Symbol, PositionSide)>,
    /// Bare on the last pass, not named yet.
    pending: Vec<(Symbol, PositionSide)>,
    /// Consecutive empty position reports.
    empty_passes: u8,
    /// Core-clock ms of the last line said for this account.
    last_ms: i64,
}

/// The positions already said to have no stop, per account (route key): the edge state of the line.
/// Empty on a box with every position covered and no report to judge (one lookup); `observe`
/// allocates the account's key and entry on every pass that carries a position row.
#[derive(Debug, Default)]
pub struct NakedPositions {
    accounts: HashMap<AccountRef, AccountNaked>,
}

impl NakedPositions {
    /// Whether `account` has anything remembered (a named position, a candidate, an empty streak).
    pub fn holds(&self, account: AccountRef) -> bool {
        self.accounts.contains_key(&account)
    }

    /// Fold one pass of `account`: `gaps` are the positions found bare, `report_empty` says the
    /// position report carried no row at all, and `may_restate` is false for a venue that cannot
    /// rest a stop (said once per position, never restated).
    pub fn observe<'g>(
        &mut self,
        account: AccountRef,
        now_ms: i64,
        gaps: &'g [NakedPositionGap],
        report_empty: bool,
        may_restate: bool,
    ) -> NakedPositionsSeen<'g> {
        let st = self.accounts.entry(account).or_default();
        if report_empty {
            st.empty_passes = st.empty_passes.saturating_add(1);
            if st.empty_passes < EMPTY_PASSES_TO_CLEAR {
                return NakedPositionsSeen::default();
            }
        }
        st.empty_passes = 0;
        let entered: Vec<&NakedPositionGap> = gaps
            .iter()
            .filter(|g| st.pending.contains(&g.key) && !st.said.contains(&g.key))
            .collect();
        let still: Vec<&NakedPositionGap> =
            gaps.iter().filter(|g| st.said.contains(&g.key)).collect();
        let left: Vec<(Symbol, PositionSide)> =
            st.said.iter().filter(|k| !gaps.iter().any(|g| &g.key == *k)).copied().collect();
        let first_seen: Vec<(Symbol, PositionSide)> = gaps
            .iter()
            .filter(|g| !st.said.contains(&g.key) && !st.pending.contains(&g.key))
            .map(|g| g.key)
            .collect();
        st.said = still.iter().chain(entered.iter()).map(|g| g.key).collect();
        st.pending = first_seen;
        if now_ms < st.last_ms {
            st.last_ms = now_ms; // a clock that ran backwards re-arms the summary, it never fires it
        }
        let due = may_restate && now_ms.saturating_sub(st.last_ms) >= HELD_SUMMARY_INTERVAL_MS;
        let restate = if entered.is_empty() && left.is_empty() && due { still } else { Vec::new() };
        if !entered.is_empty() || !left.is_empty() || !restate.is_empty() {
            st.last_ms = now_ms;
        }
        if st.said.is_empty() && st.pending.is_empty() {
            self.accounts.remove(&account);
        }
        NakedPositionsSeen { entered, restate, left }
    }

    /// Forget `account` (it was stopped: no pass will clear what it was said to hold).
    pub fn forget(&mut self, account: AccountRef) {
        self.accounts.remove(&account);
    }
}
