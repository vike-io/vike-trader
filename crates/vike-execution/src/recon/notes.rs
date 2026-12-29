//! **What a held reconcile divergence says** ([`super::ReconAlert::detail`]), by catalog id and typed params: the
//! alert carries the note's words as its `detail` and the note itself as its twin (`ReconAlert::detail_says`), which the
//! observe wire carries beside the words (`ReconcileAlertViewWire::detail_says`) and a screen puts back into words
//! (`vike_errors_table::words_of`). Each template is the sentence the `format!` wrote before, byte for byte
//! (`crates/vike-execution/src/recon/notes_tests.rs` keeps the old `format!`s and proves it per variant), so the
//! words, and the held row's identity built from them (`vike_core`'s `ReconcileHeldId::new`), do not move.
//!
//! [`NoteExecutionRecon`] is a held alert's whole detail; [`NoteExecutionReconWhat`] is what one divergence is
//! ([`super::ReconcileDivergence::describe`]), a held generic alert's first part, then another instance's note
//! ([`NoteExecutionReconForeign`]) and an unpriced row's ([`NoteExecutionReconHold`]) when they apply.

use vike_errors::List;
use vike_marketdata::Symbol;
use vike_model::events::PositionSide;
use vike_model::{OrderClientId, Venue};

vike_errors::error_enum! {
    /// **A held reconcile alert's detail**: a divergence `resolve` holds (what it is, and the notes that apply), a
    /// cash drift, a local position or local orders the venue does not report, an order the venue holds and the node
    /// does not, and the core's two witnesses (a refused reduce-only close, a fill it cannot prove new).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionRecon with ids NoteExecutionReconId {
        /// A held divergence, said as what it is.
        Held { what: NoteExecutionReconWhat } => "execution.recon.held": "{what}",
        /// A held divergence that names another instance's order.
        HeldForeign { what: NoteExecutionReconWhat, foreign: NoteExecutionReconForeign }
            => "execution.recon.held_foreign": "{what} — {foreign}",
        /// A held position row with no usable price.
        HeldNoted { what: NoteExecutionReconWhat, hold: NoteExecutionReconHold }
            => "execution.recon.held_noted": "{what}{hold}",
        /// Both notes (no divergence takes both today: a position row names no order).
        HeldForeignNoted {
            what: NoteExecutionReconWhat,
            foreign: NoteExecutionReconForeign,
            hold: NoteExecutionReconHold,
        } => "execution.recon.held_foreign_noted": "{what} — {foreign}{hold}",
        /// A held cash drift: the venue's figure, the expected one and the difference.
        BalanceDrift { venue: String, asset: String, venue_balance: f64, expected: f64, unexplained: f64 }
            => "execution.recon.balance_drift":
            "balance drift {venue} {asset}: venue {venue_balance} vs expected {expected} ({unexplained:+} \
             unexplained)",
        /// A local position the venue's report carries no row for.
        OrphanPosition { venue: String, symbol: String, side: PositionSide, local: f64 }
            => "execution.recon.orphan_position":
            "local {venue} {symbol} {side} position {local} has NO venue position row this pass — the venue never \
             reported it (not a drift: there is no venue qty to compare against). Nothing is auto-applied: verify \
             at the venue whether the position is genuinely flat or simply unreported.",
        /// `count` live local orders absent from the venue's order report, every one in `sample`.
        OrphanOrders { count: usize, sample: List } => "execution.recon.orphan_orders":
            "{count} live LOCAL order(s) absent from this pass's venue order report: {sample}. Nothing is \
             auto-applied and there is nothing to confirm INTO an action: an absent row is equally consistent with \
             a terminal we missed, an order still in flight to the venue, and an order report that does not echo \
             our client id. Verify at the venue, then cancel or re-sync by hand.",
        /// As [`Self::OrphanOrders`], `more` of them past the `sample`.
        OrphanOrdersMore { count: usize, sample: List, more: usize } => "execution.recon.orphan_orders_more":
            "{count} live LOCAL order(s) absent from this pass's venue order report: {sample} (+{more} more). \
             Nothing is auto-applied and there is nothing to confirm INTO an action: an absent row is equally \
             consistent with a terminal we missed, an order still in flight to the venue, and an order report \
             that does not echo our client id. Verify at the venue, then cancel or re-sync by hand.",
        /// A venue order the registry does not hold, under an adoption context.
        UnknownOrder {
            venue_order_id: String,
            venue: Venue,
            symbol: Symbol,
            status: &'static str,
            filled: f64,
            qty: f64,
        } => "execution.recon.unknown_order":
            "unknown venue order {venue_order_id} ({venue} {symbol}) status {status} filled {filled}/{qty}",
        /// The venue refused a reduce-only close of a local position: it holds nothing to reduce
        /// (`vike_core`'s `hold_nothing_to_reduce`).
        NothingToReduce { venue: Venue, symbol: Symbol, side: PositionSide, local: f64, order: OrderClientId }
            => "execution.recon.nothing_to_reduce":
            "local {venue} {symbol} {side} position {local}: the VENUE refused a reduce-only close of it (order \
             client id {order}) because it holds nothing in that direction to reduce. The book and the venue \
             disagree (the venue closed it without telling this node, or it never held it). Nothing is \
             auto-applied: look at the account at the venue, then `trade reconcile confirm` drops the local \
             position at its own average price (zero PnL, no commission).",
        /// A fill with no timestamp under an id the account's windowed ledger does not hold
        /// (`vike_core`'s `hold_unproven_fills`).
        UnprovenFill { trade: String, venue: Venue, symbol: Symbol, side: i32, qty: f64, px: f64 }
            => "execution.recon.unproven_fill":
            "fill {trade} ({venue} {symbol} side {side} qty {qty} px {px}) carries NO timestamp and its trade id is \
             not in the days of fills this account's ledger keeps (restored from a bounded journal Snapshot): it \
             cannot be told from a fill booked before them, so it was NOT booked. Read the account at the venue; a \
             confirm books nothing.",
    }
}

vike_errors::error_enum! {
    /// **What one divergence is** ([`super::ReconcileDivergence::describe`]): the symbol, the quantity, the id, for an
    /// operator who has only this. An order client id the evidence may lack has a variant for each case, as the
    /// `Option`'s `Debug` printed it (`Some("…")`, `None`); a position side the `Debug` printed is its variant's name.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionReconWhat with ids NoteExecutionReconWhatId {
        /// A venue fill this process never folded, naming its order.
        MissingFill { venue: Venue, symbol: Symbol, qty: f64, px: f64, order: OrderClientId }
            => "execution.recon.what.missing_fill":
            "{venue} {symbol} qty={qty} px={px} order_client_id=Some({order:?})",
        /// As [`Self::MissingFill`], the fill naming no order.
        MissingFillNoOrder { venue: Venue, symbol: Symbol, qty: f64, px: f64 }
            => "execution.recon.what.missing_fill_no_order":
            "{venue} {symbol} qty={qty} px={px} order_client_id=None",
        /// A venue terminal of a live local order.
        MissingTerminal { venue: Venue, symbol: Symbol, order: OrderClientId, status: &'static str }
            => "execution.recon.what.missing_terminal":
            "{venue} {symbol} order_client_id=Some({order:?}) status={status:?}",
        /// As [`Self::MissingTerminal`], the report naming no order.
        MissingTerminalNoOrder { venue: Venue, symbol: Symbol, status: &'static str }
            => "execution.recon.what.missing_terminal_no_order":
            "{venue} {symbol} order_client_id=None status={status:?}",
        /// A live local order the venue's report omits.
        OrphanLocalOrder { order: OrderClientId } => "execution.recon.what.orphan_local_order":
            "order_client_id={order}",
        /// A venue order the registry does not hold.
        UnknownOrder { venue: Venue, symbol: Symbol, order: OrderClientId, status: &'static str }
            => "execution.recon.what.unknown_order":
            "{venue} {symbol} order_client_id=Some({order:?}) status={status:?}",
        /// As [`Self::UnknownOrder`], the report naming no order.
        UnknownOrderNoOrder { venue: Venue, symbol: Symbol, status: &'static str }
            => "execution.recon.what.unknown_order_no_order":
            "{venue} {symbol} order_client_id=None status={status:?}",
        /// As [`Self::UnknownOrder`], its v2 id's `words` after it (`describe_order_client_id`'s label).
        UnknownOrderWords {
            venue: Venue,
            symbol: Symbol,
            order: OrderClientId,
            status: &'static str,
            words: String,
        } => "execution.recon.what.unknown_order_words":
            "{venue} {symbol} order_client_id=Some({order:?}) status={status:?} — {words}",
        /// A venue position of another size than the local one.
        PositionDrift { venue: Venue, symbol: Symbol, side: &'static str, venue_qty: f64, local_qty: f64 }
            => "execution.recon.what.position_drift":
            "{venue} {symbol} {side} venue_qty={venue_qty} local_qty={local_qty}",
        /// A venue position this process holds no book for.
        PositionOnlyExternal {
            venue: Venue,
            symbol: Symbol,
            side: &'static str,
            qty: f64,
            average_price: f64,
        } => "execution.recon.what.position_only_external":
            "{venue} {symbol} {side} qty={qty} average_price={average_price} — the venue holds a position this \
             process has no book for",
        /// A local position the venue reports none of.
        OrphanLocalPosition { venue: String, symbol: String, side: PositionSide, local_qty: f64 }
            => "execution.recon.what.orphan_local_position":
            "{venue} {symbol} {side} local_qty={local_qty} — the venue reports none",
        /// A venue cash figure other than the expected one.
        BalanceDrift { venue: String, asset: String, local: f64, venue_balance: f64 }
            => "execution.recon.what.balance_drift": "{venue} {asset} local={local} venue={venue_balance}",
        /// The journal holds what live state lost.
        Journal { journal: NoteExecutionReconJournal } => "execution.recon.what.journal": "{journal}",
        /// A live local order the venue holds at other terms.
        OrderTermsDrift { venue: String, symbol: String, order: OrderClientId, terms: NoteExecutionReconTerms }
            => "execution.recon.what.order_terms_drift":
            "{venue} {symbol} order_client_id={order} {terms} — the venue's order rests at other terms than the \
             book's (a modify whose answer was lost, or an edit at the venue)",
        /// As [`Self::OrderTermsDrift`] naming no drifted term (`diff_order_terms` raises none such).
        OrderTermsDriftNoTerms { venue: String, symbol: String, order: OrderClientId }
            => "execution.recon.what.order_terms_drift_no_terms":
            "{venue} {symbol} order_client_id={order}  — the venue's order rests at other terms than the book's \
             (a modify whose answer was lost, or an edit at the venue)",
    }
}

vike_errors::error_enum! {
    /// **Which terms of an order drifted** ([`NoteExecutionReconWhat::OrderTermsDrift`]'s `terms`): each `local` and
    /// `venue` figure, in the order price, trigger, size.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionReconTerms with ids NoteExecutionReconTermsId {
        /// The limit price.
        Price { local: f64, venue: f64 } => "execution.recon.terms.price": "price local={local} venue={venue}",
        /// The trigger price.
        Trigger { local: f64, venue: f64 } => "execution.recon.terms.trigger":
            "trigger local={local} venue={venue}",
        /// The size.
        Qty { local: f64, venue: f64 } => "execution.recon.terms.qty": "qty local={local} venue={venue}",
        /// The limit and the trigger price.
        PriceTrigger { price_local: f64, price_venue: f64, trigger_local: f64, trigger_venue: f64 }
            => "execution.recon.terms.price_trigger":
            "price local={price_local} venue={price_venue} trigger local={trigger_local} venue={trigger_venue}",
        /// The limit price and the size.
        PriceQty { price_local: f64, price_venue: f64, qty_local: f64, qty_venue: f64 }
            => "execution.recon.terms.price_qty":
            "price local={price_local} venue={price_venue} qty local={qty_local} venue={qty_venue}",
        /// The trigger price and the size.
        TriggerQty { trigger_local: f64, trigger_venue: f64, qty_local: f64, qty_venue: f64 }
            => "execution.recon.terms.trigger_qty":
            "trigger local={trigger_local} venue={trigger_venue} qty local={qty_local} venue={qty_venue}",
        /// All three.
        PriceTriggerQty {
            price_local: f64,
            price_venue: f64,
            trigger_local: f64,
            trigger_venue: f64,
            qty_local: f64,
            qty_venue: f64,
        } => "execution.recon.terms.price_trigger_qty":
            "price local={price_local} venue={price_venue} trigger local={trigger_local} venue={trigger_venue} \
             qty local={qty_local} venue={qty_venue}",
    }
}

vike_errors::error_enum! {
    /// **What the journal holds that live local state lost** (`ReconcileDivergence::JournalDivergence`'s detail,
    /// `diff`'s three-way check): a fill, or an order it records live.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionReconJournal with ids NoteExecutionReconJournalId {
        /// A fill the journal recorded.
        Fill { trade: String, venue: Venue, symbol: Symbol } => "execution.recon.journal.fill":
            "trade_id {trade} ({venue} {symbol}) is recorded in the journal but missing from live local state — \
             possible restore/persistence bug",
        /// An order the journal records live.
        Order { order: OrderClientId, venue: Venue, symbol: Symbol } => "execution.recon.journal.order":
            "order {order} ({venue} {symbol}) is recorded live in the journal but missing from live local state — \
             possible restore/persistence bug",
    }
}

vike_errors::error_enum! {
    /// **A divergence that names another instance's order** (`ReconcileDivergence::foreign_instance_note`): their tag
    /// when the divergence's own words do not name it already, and this instance's.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionReconForeign with ids NoteExecutionReconForeignId {
        /// Their tag named here.
        Theirs { theirs: String, local: String } => "execution.recon.foreign.theirs":
            "placed by ANOTHER INSTANCE (origin={theirs}, this instance is {local}) — two deployments are trading \
             this venue account; nothing was folded into local books",
        /// Their tag named by the divergence's own words (a tagged v2 id's words end `instance <tag>`).
        Named { local: String } => "execution.recon.foreign.named":
            "placed by ANOTHER INSTANCE (this instance is {local}) — two deployments are trading this venue \
             account; nothing was folded into local books",
    }
}

vike_errors::error_enum! {
    /// **Why a position row with no usable average price is held, and what its confirm does** (`resolve`'s
    /// `unpriced_position_hold`), said after what the row is.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteExecutionReconHold with ids NoteExecutionReconHoldId {
        /// A flat venue row: the confirm closes the local remainder at its own average price.
        Flat => "execution.recon.hold.flat":
            " — the venue row is flat and carries no average price: a confirm closes the LOCAL remainder at the \
             local position's own average price (zero PnL, no commission), never at a price the venue did not report",
        /// A spot wallet holding less than the book: the confirm shrinks the local position.
        SpotShrink => "execution.recon.hold.spot_shrink":
            " — the spot wallet holds less of the coin than the strategy bought (sold or withdrawn by hand): it is \
             held for the operator under every policy, and a confirm shrinks the LOCAL position to the wallet's \
             figure at the local position's own average price (zero PnL, no commission); the wallet's coins beyond the \
             strategy's are the user's and never adopted",
        /// Netted against a missed fill of the pass: the confirm folds nothing.
        Netted => "execution.recon.hold.netted":
            " — the venue row carries no usable average price, and a missed fill of this pass nets into it: there \
             is no price to book at, so a confirm folds nothing; confirm the missed fill and the next pass \
             re-checks what is left",
        /// Not flat: the confirm refuses.
        Unpriced => "execution.recon.hold.unpriced":
            " — the venue row carries no usable average price (0 or not a number) and is not flat: resolving it \
             would book the difference at that price, and no price of ours is safe to use, so a confirm REFUSES \
             and books nothing; read the position at the venue and fix it there (the next pass raises it again \
             while the row stays unpriced)",
    }
}

/// A position side as its `Debug` printed it (the variant's name): what a position divergence's words said.
pub(crate) fn side_debug(side: PositionSide) -> &'static str {
    match side {
        PositionSide::Both => "Both",
        PositionSide::Long => "Long",
        PositionSide::Short => "Short",
    }
}

#[path = "notes_tests.rs"]
#[cfg(test)]
mod notes_tests;

impl NoteExecutionRecon {
    /// The alert's twin ([`super::ReconAlert::detail_says`]): this note's code with its words kept, shared, so the
    /// core's held row and every publish copy a refcount.
    #[must_use]
    pub fn kept(&self) -> std::sync::Arc<vike_errors::KeptError> {
        std::sync::Arc::new(vike_errors::KeptError::from(self.error_code()))
    }
}
