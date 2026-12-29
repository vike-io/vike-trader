//! `fills_from_journal` — read the account-affecting `FillEvent`s out of a command journal
//! directory, preserving journal (chronological) order.
//!
//! The journal records every exec-lane message; only the bare `Ingest::Event(Event::Fill(_))`
//! records affect the account (this is exactly the filter `vike_execution::Account::fold` applies —
//! `OrderSubmitted`/`Accepted`/`Filled` lifecycle events are journaled too but carry no
//! position math, so they are dropped here). The extracted fills feed the tearsheet fold,
//! `vike_analytics::trading_results_table_from_fills` with `TradingResultsTableFillOrder::AsHeld`: this crate does the READ and
//! names no analytics, the fold names no journal, and each caller composes the two. ⚠ No shipped binary
//! calls it since 2026-11-24: its last two doors, the `tearsheet` CLI and the tradehub's live-journal report
//! verb, are retired (a live account's report reads the datahub, `vike_client::account_report`), and what reads
//! it now is the two-doors pin (`crates/vike-datahub/tests/default_build/execution_fills_two_doors.rs`).
//!
//! The journal is the ONE source of fills on THIS door, and its directory is named by the caller:
//! the `tearsheet` CLI's `--journal DIR`, or the directory a daemon resolved from its
//! `config.journal_dir` row. There is no store FALLBACK here: `fills_from_store` and its row
//! converter were deleted on 2026-10-10 (`docs/decisions/0117-there-are-no-migrations.md`), as no
//! binary ever called them. This crate names no store at all; the desktop's Tearsheet reads the
//! datahub's `kind=exec_fill` rows itself, converts them with
//! `vike_data::ExecFillRow::fill_events` and folds them through
//! `vike_analytics::trading_results_table_from_fills` with `TradingResultsTableFillOrder::ByTime`. The two doors fold a commission correction
//! through one `vike_model::events::CommissionCorrections` and keep `position_side`, so one journal gives one
//! sheet (`crates/vike-datahub/tests/default_build/execution_fills_two_doors.rs`).
//!
//! ⚠ This was the `vike-report` crate's `journal_read.rs` until 2026-10-12 (`vike-report` was
//! dissolved; the reader lives in the journal crate itself).

use std::fmt;
use std::path::Path;

use vike_model::events::{Event, FillEvent};
use vike_model::orders::client_id::OrderSessionsRead;

use crate::{Journal, JournalRecord};

/// Error reading fills from a journal directory.
#[derive(Debug)]
pub enum JournalReadError {
    /// The underlying [`Journal::read_all`] I/O / format error.
    Io(std::io::Error),
}

impl fmt::Display for JournalReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JournalReadError::Io(e) => write!(f, "reading command journal: {e}"),
        }
    }
}

impl std::error::Error for JournalReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            JournalReadError::Io(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for JournalReadError {
    fn from(e: std::io::Error) -> Self {
        JournalReadError::Io(e)
    }
}

/// Read every account-affecting `FillEvent` from the journal segments under `dir`, in journal
/// (chronological) order. Non-fill records (lifecycle events, snapshots, strategy submits,
/// commands) are skipped. A torn journal tail stops the read cleanly (that is
/// `Journal::read_all`'s contract) — the fills up to the tear are returned.
///
/// **Each execution ONCE**, its first record by journal order: a venue delivers one fill again (a
/// stream and a history replay, a replay window after window: bybit#DEMO, 2026-11-25, one fill 65
/// times) and every delivery is journaled, while the ledger folds the first and refuses the rest. The
/// identity is `(venue, symbol, trade_id)`, the stored door's series and id (`vike_data::ExecFillRow`'s
/// `superseded`), so the two doors still read one journal alike.
///
/// Its order keys are a table of this read's own (as `vike_data::ExecFillRow::fill_events`' are), a new one of type
/// `S` (the host's, `vike_order_sessions::OrderSessions`): two fills name one order exactly when their keys are equal.
pub fn fills_from_journal<S: OrderSessionsRead + Default>(
    dir: &Path,
) -> Result<Vec<FillEvent>, JournalReadError> {
    let sessions = std::sync::Arc::<S>::default();
    let records = Journal::read_all(dir, &sessions)?;
    let mut fills = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut commissions = vike_model::events::CommissionCorrections::default();
    for r in records {
        // `venue_event`, not an `Ingest::Event` pattern: a fill that came over a gateway's trade
        // link is journaled as an `Ingest::GatewayEvent` (v18) and is a fill all the same.
        if let JournalRecord::Command { message: msg, .. } = r {
            match msg.venue_event() {
                Some(Event::Fill(f)) => {
                    // typed: under this read's one table two trade ids are equal exactly when their texts are
                    if seen.insert((f.venue, f.symbol, f.trade_id.clone())) {
                        fills.push(f.clone());
                    }
                }
                Some(Event::CommissionCorrection(a)) => commissions.note(a),
                _ => {}
            }
        }
    }
    commissions.fold_into(&mut fills);
    Ok(fills)
}

// The fold of the corrections is `vike_model::events::CommissionCorrections`, shared with the stored door.

#[path = "fills_tests.rs"]
#[cfg(test)]
mod fills_tests;
