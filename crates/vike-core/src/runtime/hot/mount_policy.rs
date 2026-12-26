//! HOT: the one-read tests a hook lane asks of a mount's policy slot before it calls the mount
//! (`ensure_mount_started`, `mount_unstarted_or_told`, `mount_is_stopped`): every tick step, order event and fill
//! of a usual run. The role's contract: `crates/vike-core/src/runtime/mount/mount_policy.rs`; the policy carried
//! out, the start, the stop, the resume and the slot's types:
//! `crates/vike-core/src/runtime/cold/mount_policy.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `slot` hears `on_start` before its first hook (the role contract's lifecycle): asked by every hook lane
    /// right before it calls the mount, after its stop check, at that hook's own instant `now` (so `on_start` reads
    /// nothing later than the hook it precedes: a stale input is judged at the latest instant a mount decided at).
    /// One `Vec` read once the mount has started.
    ///
    /// How often: once per tick step (`step_mount_on_tick_as`) and once per general hook (`step_mount_hook`) of a
    /// mount, in a backtest and live; an order event's or a fill's delivery asks it only past
    /// [`Self::mount_unstarted_or_told`]; rarely, once per hearer of a moment's intake while a live mount is
    /// unstarted (`start_moment_hearers`) and once per held step released (`step_released`).
    #[inline]
    pub(crate) fn ensure_mount_started(&mut self, slot: usize, now: i64) {
        if self.hot.mount_policy.get(slot).is_some_and(|p| !p.started) {
            self.start_mount(slot, now);
        }
    }

    /// Whether a delivery to mount `slot` starts it or tells a status before its hook ([`Self::ensure_mount_started`],
    /// `CoreThread::tell_status_if_due`): only then can the mount be stopped or its slot emptied between the delivery's
    /// check and its hook, so only then is the check asked again.
    ///
    /// How often: once per order event and once per fill delivered to a mount, in a backtest and live.
    #[inline]
    pub(crate) fn mount_unstarted_or_told(&self, slot: usize) -> bool {
        self.rare & RARE_STATUS_TELL != 0
            || self.hot.mount_policy.get(slot).is_some_and(|p| !p.started)
    }

    /// Whether the not-active policy stopped mount `slot`: every strategy call site skips it.
    ///
    /// How often: once per order event, fill, tick step, general hook and general bar step delivered to a mount,
    /// in a backtest and live (a plain bar step reads its plan row instead), and once per rare site that passes a
    /// stopped mount over (a status tell, a published row, a policy pass).
    #[inline]
    pub(crate) fn mount_is_stopped(&self, slot: usize) -> bool {
        self.hot.mount_policy.get(slot).is_some_and(|p| p.stopped)
    }
}
