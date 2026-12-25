//! **The total conversions between the gatewayhub's mirror DTOs and the fold's own types** — and the
//! two tables the tradehub derives for itself when the gatewayhub is not there.
//!
//! The wire carries typed rows, grids and static facts (`vike_gatewayhub_client::proto`'s `backend_dto`; the
//! venue, the label, the facts, the grid source and the withhold reason are `vike_model`'s own types on both
//! sides, so they need no conversion). An `ArmingBlock` crosses as `vike_model::ArmingBlockWire`, its word: an
//! UNKNOWN word from a newer gatewayhub is **"adapter failed", never armed** ([`block_of`]).
//!
//! # The two derived tables
//!
//! * [`unavailable_table`] — the gatewayhub did not answer: every `paper` account keeps the rows a
//!   paper-only box shows, every `demo`/`live` account is NOT RUNNING with
//!   [`ArmingBlock::GatewayUnavailable`] (decision 0164, D7; never a paper stand-in, decision 0156).
//!   It starts from `VenueBackendPaper`'s table, which already answers from the `account` rows alone, and
//!   re-words the one block that differs, so the two cannot disagree about which account is paper.
//! * [`with_data_only`] — a venue declared `data_only` keeps its feed credentials and loses its exec
//!   ones: the gatewayhub is told so per start (`Withhold::DataOnly`), and this lays the same answer
//!   over the table so the armed set, the reconcile gate and the venue-arming journal read what the
//!   start will do (a `LocalBackend` got this by stripping the credentials from its own policy).

use std::collections::{BTreeMap, HashSet};

use vike_config::ArmingAccount;
use vike_gatewayhub_client::proto;
use vike_model::{AccountTier, ArmingBlock, ArmingBlockWire, VenueAdapterDeclarationView};
use vike_secrets::account_directory::AccountDirectory;
use vike_tradehub_core::{ArmingRow, ArmingTable, VenueBackend as _};

/// The block a wire word names; an unknown word is [`ArmingBlock::AdapterFailed`] (logged with the
/// raw word), never a block that runs.
pub(super) fn block_of(wire: &ArmingBlockWire, context: &str) -> ArmingBlock {
    match wire {
        ArmingBlockWire::Known(block) => *block,
        ArmingBlockWire::Unknown(word) => {
            tracing::error!(
                word = %word,
                "{context}: the gatewayhub answered an arming word this build does not know — read as \
                 `adapter failed`, never as armed (a newer gatewayhub than this tradehub?)"
            );
            ArmingBlock::AdapterFailed
        }
    }
}

/// The block a NOT RUNNING reply carries. A word that names a block which RUNS (`none`,
/// `paper_tier`, `orders_held`) in a refusal is a protocol violation and reads as `adapter failed`
/// too: a refusal must never be the way an account gets armed.
pub(super) fn refusal_block(wire: &ArmingBlockWire, context: &str) -> ArmingBlock {
    let block = block_of(wire, context);
    if block.runs() {
        tracing::error!(
            word = %wire,
            "{context}: the gatewayhub refused a start with a word that names a RUNNING block — \
             read as `adapter failed`"
        );
        return ArmingBlock::AdapterFailed;
    }
    block
}

/// One wire row as the fold's [`ArmingRow`], or `None` for a venue this build's roster carries no bridge for —
/// logged, and the account is simply absent from the table, which the fold reads as "no row for this account" (NOT
/// RUNNING, `adapter failed`). A row naming a venue or a label this build cannot read never gets here: the table's
/// decode skips it (`proto::ArmingTableWire`'s `rows`).
fn row_of_wire(row: &proto::ArmingRowWire) -> Option<ArmingRow> {
    let Some(typed) = Some(row.venue).filter(|v| v.has_bridge()) else {
        tracing::warn!(
            venue = %row.venue,
            "the gatewayhub's arming table names a venue this build's roster does not carry — row skipped"
        );
        return None;
    };
    let venue = typed.word();
    let block = block_of(&row.block_word, venue);
    // A row whose word this build does not know does NOT RUN, whatever tier the daemon claims for it.
    let effective =
        if matches!(row.block_word, ArmingBlockWire::Known(_)) { row.effective } else { None };
    Some(ArmingRow {
        arming: ArmingAccount {
            venue: typed,
            label: row.label,
            tier: row.tier,
            effective,
            block,
            account_ids: row.account_ids.clone(),
        },
        // The wire carries the book as text (frozen); `BookId::new` is idempotent over it.
        book: row.book.as_deref().and_then(|text| vike_model::BookId::new(venue, text)),
    })
}

/// The fold's arming table for the wire's. Rows come out in the daemon's order; the facts are
/// `vike_model::VenueAdapterDeclarationView` on both sides and cross as they are, under the venue's word the
/// fold still keys them by.
pub(crate) fn table_of_wire(table: &proto::ArmingTableWire) -> ArmingTable {
    let rows: Vec<ArmingRow> = table.rows.iter().filter_map(row_of_wire).collect();
    let facts =
        table.properties.iter().map(|(venue, facts)| (venue.word().to_string(), facts.clone()));
    ArmingTable::new(facts.collect(), rows)
}

/// The table of a tradehub that has no gatewayhub to ask. See the module doc.
pub(super) fn unavailable_table(accounts: &AccountDirectory) -> ArmingTable {
    let paper = vike_tradehub_core::VenueBackendPaper::new(accounts)
        .arming_table()
        .expect("the paper backend answers from the account rows alone");
    rebuild(&paper, |row| {
        if row.arming.block == ArmingBlock::LiveSwitchOff {
            row.arming.block = ArmingBlock::GatewayUnavailable;
        }
    })
}

/// `table` with each row of a `data_only` venue that RUNS at `demo`/`live` read as the start will
/// leave it: NOT RUNNING for want of exec credentials (`no credentials` at `demo`, `no live
/// credentials` at `live` — the words a `LocalBackend` over the credential-stripped policy gave).
pub(super) fn with_data_only(table: &ArmingTable, data_only: &HashSet<String>) -> ArmingTable {
    if data_only.is_empty() {
        return table.clone();
    }
    rebuild(table, |row| {
        let a = &mut row.arming;
        if !data_only.contains(a.venue.word()) || !a.block.runs() {
            return;
        }
        let tier = match a.tier {
            Some(tier @ (AccountTier::Demo | AccountTier::Live)) => tier,
            Some(AccountTier::Paper) | None => return,
        };
        a.effective = None;
        a.block = match tier {
            AccountTier::Live => ArmingBlock::LiveCredentialsAbsent,
            AccountTier::Demo | AccountTier::Paper => ArmingBlock::NoCredentials,
        };
    })
}

/// `table` with `edit` applied to every row; the facts are carried over untouched.
fn rebuild(table: &ArmingTable, mut edit: impl FnMut(&mut ArmingRow)) -> ArmingTable {
    let facts: BTreeMap<String, VenueAdapterDeclarationView> = vike_model::VENUES
        .iter()
        .filter_map(|v| table.facts_of(v).map(|f| ((*v).to_string(), f.clone())))
        .collect();
    let rows: Vec<ArmingRow> = table
        .rows()
        .iter()
        .cloned()
        .map(|mut row| {
            edit(&mut row);
            row
        })
        .collect();
    ArmingTable::new(facts, rows)
}

#[path = "wire_tests.rs"]
#[cfg(test)]
mod wire_tests;
