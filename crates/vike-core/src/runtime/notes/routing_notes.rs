//! **What the core says about routing** (a symbol admitted into one account's engine or given back, a venue event
//! no account can own): [`NoteCoreRouting`], each line a runtime note (`CoreThread::say`), its ring line the catalog
//! id's word and its twin the id and typed params. Every template is the line's old words, byte for byte, pinned per
//! variant by `crates/vike-core/src/runtime/tests/notes/notes_render_back.rs`.

use super::*;
use vike_marketdata::Symbol;
use vike_model::Venue;

vike_errors::error_enum! {
    /// The core's notes about routing, each with its catalog id (the module doc). `symbol` of a refused admission or
    /// release is the command's own text (decision 0173's journaled `SymbolAdmission`), never interned for a refusal;
    /// of an admitted or given-back one it is the engine's own `Symbol`, a typed param; `why` is the engine's stable
    /// refusal word (`vike_execution::AdmitOutcome::Refused`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRouting with ids NoteCoreRoutingId {
        /// An admission names an account no engine of this core carries.
        AdmitNoEngine { account: AccountRef } => "core.routing.admit.no_engine":
            "AdmitSymbol REFUSED: no engine for route key {account}",
        /// The engine refused the admission.
        AdmitRefused { symbol: String, account: AccountRef, why: &'static str } => "core.routing.admit.refused":
            "AdmitSymbol REFUSED: {symbol} on {account} ({why})",
        /// The symbol is admitted.
        Admitted { symbol: Symbol, account: AccountRef } => "core.routing.admit.admitted":
            "AdmitSymbol: {symbol} admitted on {account}",
        /// A release names an account no engine of this core carries.
        ReleaseNoEngine { account: AccountRef } => "core.routing.release.no_engine":
            "AdmitSymbol release REFUSED: no engine for route key {account}",
        /// The symbol is given back.
        GivenBack { symbol: Symbol, account: AccountRef } => "core.routing.release.given_back":
            "AdmitSymbol: {symbol} given back by {account}",
        /// The engine refused the release.
        ReleaseRefused { symbol: String, account: AccountRef, why: &'static str }
            => "core.routing.release.refused":
            "AdmitSymbol release REFUSED: {symbol} on {account} ({why})",
        /// A fill no order of ours names and no single account of its venue can own: nothing folded.
        UnattributedFill { venue: Venue, symbol: Symbol } => "core.routing.unattributed.fill":
            "UNATTRIBUTED fill on {venue} {symbol}: names no order of ours and no single account can own it \
             (nothing folded)",
        /// The same, a funding payment.
        UnattributedFunding { venue: Venue, symbol: Symbol } => "core.routing.unattributed.funding":
            "UNATTRIBUTED funding on {venue} {symbol}: names no order of ours and no single account can own it \
             (nothing folded)",
        /// The same, a liquidation.
        UnattributedLiquidation { venue: Venue, symbol: Symbol } => "core.routing.unattributed.liquidation":
            "UNATTRIBUTED liquidation on {venue} {symbol}: names no order of ours and no single account can own it \
             (nothing folded)",
        /// The same, an account state (it names no symbol).
        UnattributedAccountState { venue: Venue } => "core.routing.unattributed.account_state":
            "UNATTRIBUTED account state on {venue} : names no order of ours and no single account can own it \
             (nothing folded)",
        /// The same, a commission adjustment.
        UnattributedCommissionCorrection { venue: Venue, symbol: Symbol } => "core.routing.unattributed.fee_adjustment":
            "UNATTRIBUTED event on {venue} {symbol}: names no order of ours and no single account can own it \
             (nothing folded)",
        /// The same, any other event (it names neither a venue nor a symbol here).
        UnattributedOther => "core.routing.unattributed.other":
            "UNATTRIBUTED event on  : names no order of ours and no single account can own it (nothing folded)",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Say one [`NoteCoreRouting`] (`CoreThread::say`).
    #[cold]
    #[inline(never)]
    pub(crate) fn say_routing(&mut self, note: NoteCoreRouting) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
