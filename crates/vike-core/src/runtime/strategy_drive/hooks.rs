//! The root page of the non-bar strategy hooks. The code is two more files: `crates/vike-core/src/runtime/hot/hooks.rs`
//! (the tick lane a usual run steps on every quote) and `crates/vike-core/src/runtime/cold/hooks.rs` (a declared
//! core's tick, the status tell, the rare and the live-only lanes). This page keeps the door of the hook lanes' shared
//! step (`step_mount_hook`): it carries `#[inline(always)]`, which `runtime/cold/` refuses, and every caller is a cold
//! lane. The shared step itself (`step_mount_hook_any`), the status tell's dispatch (`tell_statuses`) and a mount's
//! bar step (`deliver_bar_step`) are `cold/hooks.rs`'s.
//!
//! The non-bar strategy hooks: tick, feed status, flow, mark, reference quote, params.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// ONE mount's step on a non-bar lane, the body every hook in this file shares: its
    /// [`LiveBroker`] over the mount's own engine (`EngineRoute::Mount`, else the primary; per
    /// MOUNT, because two mounts on one pair may name two accounts) and the closed-bar history
    /// `on_bar` would see for the mount's own `(venue, symbol)` at its interval, `hook` over the TAKEN
    /// mount, the slot restored, then its orders drained on that pair at `now`. Every hook lane steps a mount on its
    /// own pair, so the pair is the one filed by number where the mount entered ([`Self::mount_v`]): no hook reads its
    /// text. `price: None` is that engine's standing mark of the pair, else 0.0 (no price rides a status
    /// change, a toxicity reading, a mark of another symbol or a re-tune).
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row. The tick lane runs it per market message, and
    /// every caller held this body inline before it was shared (generic over `hook`, so each caller keeps its own
    /// copy).
    ///
    /// A mount its not-active policy STOPPED hears no hook (`mount_policy.rs`): one `Vec` read. Only the hook is
    /// cut: the market message it rode already moved marks, filled paper and fed every input before this.
    /// The mount hears its lazy `on_start` first, then a trading status that moved or one it was never told
    /// ([`Self::tell_status_if_due`]), then the hook.
    #[inline(always)]
    pub(in crate::runtime) fn step_mount_hook(
        &mut self,
        mount_slot: usize,
        price: Option<f64>,
        now: i64,
        hook: impl FnOnce(&mut Self, &mut Mount, &mut LiveBroker),
    ) {
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        // start, status, hook (decision 0305): the tell's policy may stop the mount, its hook may empty the slot
        self.ensure_mount_started(mount_slot, now);
        self.tell_status_if_due(now);
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        self.step_mount_hook_any(mount_slot, price, now, hook);
    }
}
