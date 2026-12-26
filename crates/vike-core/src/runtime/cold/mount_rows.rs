//! COLD: runs on every snapshot publish (`published_mount_rows`), which only a LIVE core repeats: a history core
//! publishes once a run, so no backtest path reaches it per bar, order or fill.
//! The mount-row list a publish hands the snapshot, REUSED while no row's numbers moved.
//!
//! A publish runs on every idle transition, so on a sporadic feed once per event, and almost
//! always nothing in a row had moved. [`CoreThread::published_mount_rows`] computes each mount's
//! NUMBERS (no allocation), compares them with the rows the last publish carried, and hands the
//! same `Arc<[MountView]>` over again when every one is bit-identical; only a change rebuilds,
//! through `mount_views`, which stays the reference build.
//!
//! NOTHING IS SKIPPED, only the allocation: the valuation, the readiness read and the strategy's
//! `params()` run on every publish. The one real risk is a field MISSING from
//! the comparison, a row that moved while the cache kept serving the old one. Two things hold
//! that line: [`CoreThread::mount_rows_unchanged`] destructures the cached `MountView` and
//! `MountBudget` EXHAUSTIVELY (a new field is a compile error until someone decides how it is
//! compared), and `crates/vike-core/src/runtime/tests/mount/mount_rows.rs` has a test per field plus a
//! property test against a fresh build.
//!
//! Add a `MountView` or `MountBudget` field (`MountView` is vike-execution's read model, `MountBudget`
//! vike-model's; `crates/vike-execution/CLAUDE.md` points here) and the compare stops compiling
//! (`MountView` is destructured in `mount_rows_unchanged`, `MountBudget` in `same_budget`): compare the
//! new field there, and give it a test beside the others in
//! `crates/vike-core/src/runtime/tests/mount/mount_rows.rs`. A new writer of `CoreHot::mounts` must end
//! in `recompute_mount_gates` (it bumps `mount_epoch`), and a reader of the published list
//! (`CoreSnapshot::mounts`, the shared `Arc<[MountView]>`) treats it as immutable (`.to_vec()` to
//! change one).

use super::*;

/// The list the last publish carried, and the [`CoreCold::mount_epoch`] it was built under.
pub(crate) struct MountViewCache {
    rows: Arc<[MountView]>,
    epoch: u64,
}

impl MountViewCache {
    /// The empty list at epoch `0`: what a core holds before its first publish, and what a core
    /// with no mount keeps handing out, so that core allocates nothing per publish. It is not the
    /// only empty list ever published: `CoreSnapshot::empty` (the fault snapshot, the placeholder
    /// before the first build) has its own, and so does a rebuild after the LAST mount went.
    ///
    /// How often: once per core assembled (`assemble_core`).
    pub(crate) fn empty() -> Self {
        MountViewCache { rows: Arc::new([]), epoch: 0 }
    }
}

/// `f64` equality on BITS: `NaN` equals itself and `-0.0` differs from `0.0`, so "equal" means "a
/// reader could not tell them apart".
///
/// How often: up to four times per live mount per snapshot publish, and once per Residual row; a history
/// core publishes once a run.
fn same_bits(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

/// How often: up to three times per budgeted live mount per snapshot publish ([`same_budget`]).
fn same_opt_bits(a: Option<f64>, b: Option<f64>) -> bool {
    a.map(f64::to_bits) == b.map(f64::to_bits)
}

/// [`MountBudget`] equality on bits. The destructure is exhaustive on purpose: a field added to the
/// budget is a compile error here until it is compared.
///
/// How often: once per live mount per snapshot publish.
fn same_budget(a: Option<MountBudget>, b: Option<MountBudget>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let MountBudget { max_loss, max_notional, loss_action, max_leverage } = a;
            same_opt_bits(max_loss, b.max_loss)
                && same_opt_bits(max_notional, b.max_notional)
                && loss_action == b.loss_action
                && same_opt_bits(max_leverage, b.max_leverage)
        }
        _ => false,
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The mount-row list for THIS publish: the cached one when [`Self::mount_rows_unchanged`]
    /// vouches for it (a refcount bump, no allocation), else a fresh `mount_views` build, cached
    /// for the next publish.
    ///
    /// Per event on a sporadic feed, so inside the gated core hop: see `mount_views` for why the
    /// gated harnesses (no mounts) reach little of it. With no mount the check is one epoch compare
    /// and an `is_empty`, and the list is the shared empty one.
    ///
    /// How often: once per snapshot publish: coalesced, and on every idle transition of a live core; a history
    /// core publishes once a run.
    pub(crate) fn published_mount_rows(&mut self) -> Arc<[MountView]> {
        if self.mount_rows_unchanged() {
            return Arc::clone(&self.cold.mount_rows.rows);
        }
        let rows: Arc<[MountView]> = self.mount_views().into();
        self.cold.mount_rows =
            MountViewCache { rows: Arc::clone(&rows), epoch: self.cold.mount_epoch };
        rows
    }

    /// Whether a fresh `mount_views` build would equal the cached list EXACTLY: every number on
    /// bits, `params` by `PartialEq` (see below), the structure by epoch and live-slot count.
    ///
    /// Walks the live slots in the order `mount_views` does and compares each against the cached
    /// row at the same position. `mount_id`/`venue`/`symbol`/`interval` are not compared per row: a slot's
    /// id and triple never change after it is mounted, so what could differ is WHICH slots are live, and
    /// that is a mount or unmount ([`CoreCold::mount_epoch`], bumped by `recompute_mount_gates`) or a
    /// slot a strategy-hook panic left `None` (no recompute runs then, but the live count falls
    /// short of the cached length and the list is rebuilt).
    ///
    /// The id is not compared even as the row's identity (what `vike_execution::ParamsUpdate::mount_id`
    /// addresses): [`MountIds`] is append-only and renames no slot, so a compare per row per publish
    /// could never differ.
    ///
    /// ⚠ `params` is compared with `PartialEq`, the one field that cannot be compared on bits
    /// without serialising it: a knob that only flips the sign of a zero is not seen as a change,
    /// and a `NaN` knob never equals itself, so that mount rebuilds the list every publish (slower,
    /// never stale).
    ///
    /// How often: once per snapshot publish ([`Self::published_mount_rows`]).
    fn mount_rows_unchanged(&self) -> bool {
        if self.cold.mount_rows.epoch != self.cold.mount_epoch {
            return false;
        }
        let rows = &self.cold.mount_rows.rows;
        // The identity of `f64::sum` on an empty iterator, the starting point `mount_residual_view`'s
        // `.sum()` has: adding the rows' realized PnL to it in the same order gives the same bits.
        let mut attributed: f64 = std::iter::empty::<f64>().sum();
        // The Residual row's currency group (`None` on a node of one currency: every mount): see
        // `account_net_realized_in`. The mount rows themselves list every mount, each in its own currency.
        let group = self.residual_group();
        let mut live = 0;
        for i in 0..self.hot.mounts.len() {
            let Some(m) = self.hot.mounts[i].as_ref() else { continue };
            let Some(row) = rows.get(live) else { return false };
            // Exhaustive on purpose (see the module doc): a new `MountView` field must be decided here.
            let MountView {
                kind,
                mount_id: _,
                venue: _,
                symbol: _,
                interval: _,
                ready,
                position,
                realized_pnl,
                unrealized_pnl,
                notional,
                budget,
                latched,
                stopped,
                params,
                currency: currency_value,
                // Fixed at mount like the triple: a slot's declared legs and their venues never change.
                legs: _,
            } = row;
            let (now_position, now_realized, now_unrealized, now_notional) =
                self.mount_valuation(i);
            if *kind != vike_execution::MountViewKind::Mount
                || *ready != (self.hot.mount_states[i] == MountState::Ready)
                || !same_bits(*position, now_position)
                || !same_bits(*realized_pnl, now_realized)
                || !same_bits(*unrealized_pnl, now_unrealized)
                || !same_bits(*notional, now_notional)
                || !same_budget(*budget, self.cold.mount_budget[i])
                || *latched != self.hot.mount_latched[i]
                || *stopped != self.mount_is_stopped(i)
                || *params != m.strategy.params()
                || !currency_value.is_empty()
            {
                return false;
            }
            if self.mount_in_residual_group(i, group) {
                attributed += now_realized;
            }
            live += 1;
        }
        if live == 0 {
            return rows.is_empty();
        }
        // The trailing rows are Residual rows, constant but for the realized PnL no mount owns (`kind`, the
        // empty names, `ready: true`, the zeros, `None` and `false` never change): the first closes the
        // Residual group's ledger, and a node with several currency groups has one more per other group
        // (`other_residual_groups`, the order `mount_views` pushes them in).
        let primary_currency = group.unwrap_or_default();
        let closes = |row: Option<&MountView>,
                      currency_value: vike_execution::Interned,
                      account_net: f64,
                      attributed: f64| {
            row.is_some_and(|r| {
                r.kind == vike_execution::MountViewKind::Residual
                    && r.currency == currency_value
                    && same_bits(r.realized_pnl, account_net - attributed)
            })
        };
        if !closes(
            rows.get(live),
            primary_currency,
            self.account_net_realized_in(group),
            attributed,
        ) {
            return false;
        }
        let mut at = live + 1;
        if self.cold.ledger_mixed {
            for other in self.other_residual_groups() {
                // The attribution of that group's mounts, from the cached rows (each is bit-equal to the
                // fresh valuation by the loop above), added in the order `mount_residual_view` adds them.
                let mut attributed: f64 = std::iter::empty::<f64>().sum();
                let mut k = 0;
                for i in 0..self.hot.mounts.len() {
                    if self.hot.mounts[i].is_none() {
                        continue;
                    }
                    if self.mount_in_residual_group(i, Some(other)) {
                        attributed += rows[k].realized_pnl;
                    }
                    k += 1;
                }
                let net = self.account_net_realized_in(Some(other));
                if !closes(rows.get(at), other, net, attributed) {
                    return false;
                }
                at += 1;
            }
        }
        rows.len() == at
    }
}
