//! HOT: a mount's closed trades as a usual run books them: every fill delivered to a mount, booked into its
//! closed-trade ledger before its strategy hears it (`book_closed_trade`), at the bar it falls in (`bar_of`). The
//! role's contract: `crates/vike-core/src/runtime/mount/closed_trades.rs`; the archive, the waiting ledgers, the
//! snapshots and the liquidations: `crates/vike-core/src/runtime/cold/closed_trades.rs`.

use crate::runtime::cold::closed_trades::new_closed_ledger;

use super::*;

/// The index of the bar a fill at `ts` falls in, over `closed` (a mount's closed bars, oldest first, each
/// `bar_ms` long, `0` for an interval with no length): the simulator's `partition_point(|b| b.ts <= ts)` less
/// one, except that a fill after the last bar's close (`Bar::closed_at`) falls in the bar in progress, which
/// takes the next index. `0` over an empty series, as a backtest with no bars books. A NEGATIVE `bar_ms` is a
/// trade-count bar's fills at its open (`CoreThread::fold_count_bar`, a count run's step): that bar has opened, in the
/// millisecond of the bar before too (a burst), so the fill is in it.
///
/// How often: once per fill delivered to a mount (`book_closed_trade`), in a backtest and live, and once per mount that
/// comes up with no journal's ledger (`restore_closed_trades`).
pub(in crate::runtime) fn bar_of(closed: &[Bar], bar_ms: i64, ts: i64) -> usize {
    // A fill at or after the newest bar (every live and stepped fill) answers without the search, whose probes
    // across a long series miss the cache on every fill: the series is in time order (`dispatch` drops a close
    // older than the last), so the newest bar at or before `ts` means every bar is. Only such a fill can fall in the
    // bar in progress: before the newest bar, the search answers a closed one.
    match closed.last() {
        Some(last) if last.timestamp <= ts => {
            let in_progress = bar_ms != 0 && last.closed_at(bar_ms, ts);
            if in_progress { closed.len() } else { closed.len() - 1 }
        }
        _ => closed.partition_point(|b| b.timestamp <= ts).saturating_sub(1),
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Book `fill`, as mount `index` is about to hear it, into that mount's closed-trade ledger (the module
    /// doc): `value` is the one its strategy is handed, `fx` what an account holding a foreign-quoted symbol
    /// folded the fill with (the effective value and the booked commission), `series` the id of the mount's series
    /// (`None`: it has none), read where it lies, and `bar_ms` its bar length (`0`: none known). Per delivered fill,
    /// never per message.
    ///
    /// How often: once per fill delivered to a mount (`dispatch_applied_fills_rounds`), in a backtest and live; once
    /// per holder of a forced close (`book_liquidation_with`).
    pub(crate) fn book_closed_trade(
        &mut self,
        index: usize,
        fill: &Fill,
        fx: Option<(vike_model::ContractValue, f64)>,
        value: vike_model::ContractValue,
        (series, bar_ms): (Option<usize>, i64),
    ) {
        let closed = series.map_or(&[][..], |id| self.hot.bars[id].closed.as_slice());
        let bar = bar_of(closed, bar_ms, fill.timestamp);
        // the mount's parked bar-step broker (found once) lends the ledger between steps: it lets go first, so the write
        // below copies nothing, and is lent the ledger as written after it (`MountBroker::lend_ledger`: a step asks
        // none); a broker out of its slot (a drain's) is lent the slot's when it is parked again (`park_mount_broker`)
        let mut parked = self.hot.mount_brokers.get_mut(index).and_then(Option::as_mut);
        if let Some(parked) = parked.as_mut() {
            parked.release_ledger();
        }
        let shared = self.hot.mount_closed[index].get_or_insert_with(new_closed_ledger);
        // The slot is asked first whether it is the ledger's only holder, which it is on every fill but the rare one a
        // broker out of its slot still holds the ledger at (`Arc::make_mut` then copies it, as it always did). Asked of
        // `Arc::make_mut` alone, the slot was read once more after the count's compare-exchange (1 instruction a fill)
        // whenever the compiler knew nothing of `Arc::drop_slow`, which `make_mut`'s copying end hands the slot (a
        // regroup of the crate's codegen units decides that); `Arc::get_mut` hands the slot to nothing (F0 2026-12-25).
        let ledger = match Arc::get_mut(shared) {
            Some(ledger) => ledger,
            None => Arc::make_mut(shared),
        };
        match fx {
            None => {
                ledger.apply(fill, "", bar, value, 1.0);
            }
            Some((value, charge)) => {
                ledger.apply(&Fill { commission: charge, ..fill.clone() }, "", bar, value, 1.0);
            }
        }
        if let Some(parked) = parked {
            parked.lend_ledger(Some(Arc::clone(shared)));
        }
        // a core with no archive (every history core) calls nothing: one test of the word
        if self.rare & RARE_CLOSED_ARCHIVE != 0 {
            self.archive_closed(index);
        }
    }
}
