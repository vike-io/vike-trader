//! The `impl` blocks of one reconcile divergence ([`super::ReconcileDivergence`]); the enum itself
//! stays in the parent so this file adds no codegen unit (`crates/vike-execution/CLAUDE.md`'s "Layout").

use vike_model::orders::client_id::{
    OrderClientIdReading, OrderClientIdWords, OrderSessions, describe_order_client_id,
    parse_order_client_id,
};
use vike_model::{OrderClientId, ReconcileDivergenceKind, ReconcileDivergenceOrigin};

use crate::recon::notes::{NoteExecutionReconForeign, NoteExecutionReconWhat, side_debug};

#[cfg(doc)]
use super::ReconcilePolicy;
use super::{ReconcileDivergence, drifted_terms, rendered};

impl ReconcileDivergence {
    /// One line naming WHAT diverged — the symbol, the quantity, the id — for an operator who has
    /// only this. It replaced a `format!("{:?}", d.kind())` fallback, which renders a kind as its
    /// own name: the live held-divergence log line read
    /// `kind=PositionOnlyExternal detail=PositionOnlyExternal`, answering *which* with *the same*.
    ///
    /// The words of [`Self::says`], a TOTAL match, deliberately: a new [`ReconcileDivergence`] variant is a compile
    /// error there rather than a variant that silently inherits an empty description.
    ///
    /// No secret can reach it: every field below is a symbol, a side, a quantity, an asset or a
    /// order client id. There is no credential on `ReconcileDivergence` to leak.
    ///
    /// An `UnknownOrder` whose order client id is a v2 id ends with that id's words (source, strategy, account,
    /// intent, and the group and role of a leg: [`describe_order_client_id`]), after ` — `. A LABEL
    /// (decision 0270's D6): nothing links the order to its group by it, [`Self::identity_detail`]
    /// leaves it out, and every other id prints exactly as before.
    ///
    /// A report's key prints as its text, rendered by `sessions` (the table it was parsed into).
    #[must_use]
    pub fn describe(&self, sessions: &OrderSessions) -> String {
        self.says(sessions).to_string()
    }

    /// [`Self::describe`] by catalog id and typed params: what a held alert's twin carries
    /// (`ReconAlert::detail_says`), its words the description. A TOTAL match, as `describe`'s was.
    #[must_use]
    pub fn says(&self, sessions: &OrderSessions) -> NoteExecutionReconWhat {
        use NoteExecutionReconWhat as W;
        match self {
            ReconcileDivergence::MissingFill(f) => {
                let (venue, symbol, qty, px) = (f.venue, f.symbol, f.last_qty, f.last_price);
                match rendered(sessions, f.order_client_id) {
                    Some(order) => W::MissingFill { venue, symbol, qty, px, order },
                    None => W::MissingFillNoOrder { venue, symbol, qty, px },
                }
            }
            ReconcileDivergence::MissingTerminal { order: o } => {
                let (venue, symbol, status) = (o.venue, o.symbol, o.status.as_str());
                match rendered(sessions, o.order_client_id) {
                    Some(order) => W::MissingTerminal { venue, symbol, order, status },
                    None => W::MissingTerminalNoOrder { venue, symbol, status },
                }
            }
            ReconcileDivergence::OrphanLocalOrder { order_client_id } => {
                W::OrphanLocalOrder { order: order_client_id.clone() }
            }
            ReconcileDivergence::UnknownOrder(o) => {
                let (venue, symbol, status) = (o.venue, o.symbol, o.status.as_str());
                match (rendered(sessions, o.order_client_id), self.v2_words(sessions)) {
                    (Some(order), Some(words)) => W::UnknownOrderWords {
                        venue,
                        symbol,
                        order,
                        status,
                        words: words.to_string(),
                    },
                    (Some(order), None) => W::UnknownOrder { venue, symbol, order, status },
                    (None, _) => W::UnknownOrderNoOrder { venue, symbol, status },
                }
            }
            ReconcileDivergence::PositionDrift { report, local_quantity } => W::PositionDrift {
                venue: report.venue,
                symbol: report.symbol,
                side: side_debug(report.position_side),
                venue_qty: report.qty,
                local_qty: *local_quantity,
            },
            ReconcileDivergence::PositionOnlyExternal(p) => W::PositionOnlyExternal {
                venue: p.venue,
                symbol: p.symbol,
                side: side_debug(p.position_side),
                qty: p.qty,
                average_price: p.average_price,
            },
            ReconcileDivergence::OrphanLocalPosition {
                venue,
                symbol,
                position_side,
                local_quantity,
            } => W::OrphanLocalPosition {
                venue: venue.clone(),
                symbol: symbol.clone(),
                side: *position_side,
                local_qty: *local_quantity,
            },
            ReconcileDivergence::BalanceDrift { venue, asset, local, venue_balance, .. } => {
                W::BalanceDrift {
                    venue: venue.clone(),
                    asset: asset.clone(),
                    local: *local,
                    venue_balance: *venue_balance,
                }
            }
            ReconcileDivergence::JournalDivergence { detail, .. } => {
                W::Journal { journal: detail.clone() }
            }
            ReconcileDivergence::OrderTermsDrift {
                venue,
                symbol,
                order_client_id,
                price,
                trigger_price,
                qty,
                ..
            } => {
                let (venue, symbol, order) =
                    (venue.clone(), symbol.clone(), order_client_id.clone());
                match drifted_terms(*price, *trigger_price, *qty) {
                    Some(terms) => W::OrderTermsDrift { venue, symbol, order, terms },
                    None => W::OrderTermsDriftNoTerms { venue, symbol, order },
                }
            }
        }
    }

    /// The CHURN-FREE half of [`Self::describe`] — what this divergence IS, with every quantity and
    /// price left out.
    ///
    /// ⚠ **It exists because `vike_core`'s `ReconcileHeldId::new` builds an un-keyed alert's identity out of
    /// the alert's `detail` STRING**, so the detail decides "same divergence, refresh the row"
    /// versus "new divergence, add one". A detail carrying `qty=` and `average_price=` makes a drifting
    /// position a NEW alert every pass — the measured production bug
    /// `crates/vike-core/src/runtime/tests/recon_held.rs` exists to prevent (60 rows and 60 confirm
    /// ids per hour). Splitting the two beats impoverishing the detail: an operator needs the
    /// quantity, and the identity must not see it. Anything added below must be stable pass to
    /// pass for an UNCHANGED divergence — venue, instrument, side, an id. Never a number the venue
    /// recomputes.
    #[must_use]
    pub fn identity_detail(&self, sessions: &OrderSessions) -> String {
        match self {
            ReconcileDivergence::MissingFill(f) => {
                format!(
                    "{} {} order_client_id={:?} trade={}",
                    f.venue,
                    f.symbol,
                    rendered(sessions, f.order_client_id),
                    f.trade_id
                )
            }
            ReconcileDivergence::MissingTerminal { order } => {
                format!(
                    "{} {} order_client_id={:?}",
                    order.venue,
                    order.symbol,
                    rendered(sessions, order.order_client_id)
                )
            }
            ReconcileDivergence::OrphanLocalOrder { order_client_id } => {
                format!("order_client_id={order_client_id}")
            }
            ReconcileDivergence::UnknownOrder(o) => {
                let id = rendered(sessions, o.order_client_id);
                format!("{} {} order_client_id={id:?}", o.venue, o.symbol)
            }
            ReconcileDivergence::PositionDrift { report, .. } => {
                format!("{} {} {:?}", report.venue, report.symbol, report.position_side)
            }
            ReconcileDivergence::PositionOnlyExternal(p) => {
                format!("{} {} {:?}", p.venue, p.symbol, p.position_side)
            }
            ReconcileDivergence::OrphanLocalPosition { venue, symbol, position_side, .. } => {
                format!("{venue} {symbol} {position_side}")
            }
            ReconcileDivergence::BalanceDrift { venue, asset, .. } => format!("{venue} {asset}"),
            ReconcileDivergence::JournalDivergence { detail, .. } => detail.to_string(),
            ReconcileDivergence::OrderTermsDrift { venue, symbol, order_client_id, .. } => {
                format!("{venue} {symbol} order_client_id={order_client_id}")
            }
        }
    }
    pub fn kind(&self) -> ReconcileDivergenceKind {
        match self {
            ReconcileDivergence::MissingFill(_) => ReconcileDivergenceKind::MissingFill,
            ReconcileDivergence::MissingTerminal { .. } => ReconcileDivergenceKind::MissingTerminal,
            ReconcileDivergence::OrphanLocalOrder { .. } => {
                ReconcileDivergenceKind::OrphanLocalOrder
            }
            ReconcileDivergence::UnknownOrder(_) => ReconcileDivergenceKind::UnknownOrder,
            ReconcileDivergence::PositionDrift { .. } => ReconcileDivergenceKind::PositionDrift,
            ReconcileDivergence::PositionOnlyExternal(_) => {
                ReconcileDivergenceKind::PositionOnlyExternal
            }
            ReconcileDivergence::OrphanLocalPosition { .. } => {
                ReconcileDivergenceKind::OrphanLocalPosition
            }
            ReconcileDivergence::BalanceDrift { .. } => ReconcileDivergenceKind::BalanceDrift,
            ReconcileDivergence::JournalDivergence { .. } => {
                ReconcileDivergenceKind::JournalDivergence
            }
            ReconcileDivergence::OrderTermsDrift { .. } => ReconcileDivergenceKind::OrderTermsDrift,
        }
    }

    /// Per-INSTANCE origin: [`ReconcileDivergenceKind::origin`] refined by the evidence THIS divergence
    /// carries. One refinement exists today: a [`ReconcileDivergence::MissingFill`] whose
    /// `FillReport::order_client_id` is `None` reads [`ReconcileDivergenceOrigin::External`] — the order client id
    /// echo is the ONLY local linkage a fill report carries, so `None` means the fill names no
    /// local order (a foreign order's fill inside the lookback), the same predicate `resolve`'s
    /// `events_for` MissingFill arm keys its `external_order_client_id` synthesis on. An order-client-id-LINKED
    /// `MissingFill` keeps the kind's `ReconciliationMaterialized`: our own order's fill,
    /// materialized late.
    ///
    /// `MissingTerminal` needs no refinement BY CONSTRUCTION: `diff`'s order sweep raises it only
    /// from a report whose order client id matched a live local order (the unmatched side is `UnknownOrder`,
    /// already `External` per kind).
    ///
    /// Exhaustive (no `_` arm) for the same reason as [`ReconcileDivergenceKind::origin`]: a new variant
    /// fails to COMPILE until its instance-level evidence is classified. In production it is
    /// consumed only by [`crate::recon::mode_applies_divergence`]'s opt-in term
    /// ([`ReconcilePolicy::hold_external_instances`]); every other path classifies per kind.
    ///
    /// ⚠ This is the ORIGIN-BLIND answer: it never reads an instance tag, and the cross-instance
    /// hold does not go through it — [`crate::recon::mode_applies_divergence`] asks
    /// [`Self::is_foreign_instance`] FIRST and returns early. [`Self::origin_for`] is the
    /// instance-aware classification, and nothing in production calls it.
    pub fn origin(&self) -> ReconcileDivergenceOrigin {
        match self {
            ReconcileDivergence::MissingFill(f) => {
                if f.order_client_id.is_none() {
                    ReconcileDivergenceOrigin::External
                } else {
                    self.kind().origin()
                }
            }
            ReconcileDivergence::MissingTerminal { .. }
            | ReconcileDivergence::OrphanLocalOrder { .. }
            | ReconcileDivergence::UnknownOrder(_)
            | ReconcileDivergence::PositionDrift { .. }
            | ReconcileDivergence::PositionOnlyExternal(_)
            | ReconcileDivergence::OrphanLocalPosition { .. }
            | ReconcileDivergence::BalanceDrift { .. }
            | ReconcileDivergence::JournalDivergence { .. }
            | ReconcileDivergence::OrderTermsDrift { .. } => self.kind().origin(),
        }
    }

    /// The order client id this divergence's EVIDENCE carries, when it carries one. Exhaustive
    /// (no `_` arm): a new variant must state whether it names an order, because that answer is
    /// what [`Self::is_foreign_instance`] reads.
    ///
    /// `MissingFill`'s order client id echo is `Option`, and `None` is already the "foreign order's fill"
    /// signal [`Self::origin`] refines on. The position- and cash-shaped kinds name no order.
    /// `JournalDivergence` carries a recoverable venue order, but `resolve` decides its mode before
    /// any of this is consulted, so it deliberately answers `None` rather than invite a fold
    /// decision on it. A report's key is rendered by `sessions`, the table it was parsed into.
    pub fn order_client_id(&self, sessions: &OrderSessions) -> Option<OrderClientId> {
        match self {
            ReconcileDivergence::MissingFill(f) => rendered(sessions, f.order_client_id),
            ReconcileDivergence::MissingTerminal { order } => {
                rendered(sessions, order.order_client_id)
            }
            ReconcileDivergence::UnknownOrder(o) => rendered(sessions, o.order_client_id),
            ReconcileDivergence::OrphanLocalOrder { order_client_id }
            | ReconcileDivergence::OrderTermsDrift { order_client_id, .. } => {
                Some(order_client_id.clone())
            }
            ReconcileDivergence::PositionDrift { .. }
            | ReconcileDivergence::PositionOnlyExternal(_)
            | ReconcileDivergence::OrphanLocalPosition { .. }
            | ReconcileDivergence::BalanceDrift { .. }
            | ReconcileDivergence::JournalDivergence { .. } => None,
        }
    }

    /// Does this divergence's evidence carry ANOTHER instance's origin claim?
    ///
    /// The cross-MACHINE half of the duplicate-instance interlock
    /// (`crates/vike-journal/src/lock.rs` is the same-machine half, and its module doc lists what
    /// it cannot reach). Two deployments sharing one venue API key each hold their own journal lock
    /// and each believe they are alone; if both declare an [`vike_model::OrderClientIdOrigin`], every id
    /// they mint says which one placed it, and this is where that claim is read.
    ///
    /// `false` unless the answer is positively yes — `crates/vike-model/src/orders/client_id/origin.rs`'s
    /// `order_client_id_is_foreign` says why the asymmetry is the safety property. An UNTAGGED id is never
    /// foreign: an instance that turns the feature on while a sibling has not is no worse off than
    /// before.
    pub fn is_foreign_instance(
        &self,
        local: Option<&vike_model::OrderClientIdOrigin>,
        sessions: &OrderSessions,
    ) -> bool {
        match self.order_client_id(sessions) {
            Some(order_client_id) => {
                vike_model::orders::client_id::origin::order_client_id_is_foreign(
                    order_client_id.as_str(),
                    local,
                )
            }
            None => false,
        }
    }

    /// The operator-facing half of [`Self::is_foreign_instance`]: the sentence a held alert's
    /// detail carries when this divergence names another instance, and `None` when it does not.
    ///
    /// It names BOTH tags, because the useful question is "which of my deployments placed it" — an
    /// operator with three tagged instances needs that to know which box to look at. Neither tag is
    /// a secret: an origin already rides on the public wire inside every order client id. Where
    /// [`Self::describe`] already names THEIR tag (a tagged v2 id's words end `instance <tag>`), the
    /// note leaves `origin=` out, so the detail the two make names it once.
    #[must_use]
    pub fn foreign_instance_note(
        &self,
        local: Option<&vike_model::OrderClientIdOrigin>,
        sessions: &OrderSessions,
    ) -> Option<NoteExecutionReconForeign> {
        let local = local?;
        let order_client_id = self.order_client_id(sessions)?;
        let theirs = vike_model::orders::client_id::origin::origin_of_order_client_id(
            order_client_id.as_str(),
        )?;
        if theirs == local.as_str() {
            return None;
        }
        let local = local.to_string();
        Some(match self.v2_words(sessions) {
            Some(w) if w.origin.is_some() => NoteExecutionReconForeign::Named { local },
            _ => NoteExecutionReconForeign::Theirs { theirs: theirs.to_string(), local },
        })
    }

    /// The words [`Self::describe`] appends: an `UnknownOrder` whose order client id is a v2 id, `None` for
    /// every other divergence and id.
    fn v2_words(&self, sessions: &OrderSessions) -> Option<OrderClientIdWords> {
        let ReconcileDivergence::UnknownOrder(o) = self else { return None };
        match parse_order_client_id(sessions.render(o.order_client_id?).as_str())? {
            p @ OrderClientIdReading::V2(_) => Some(describe_order_client_id(&p)),
            OrderClientIdReading::V1 { .. } => None,
        }
    }

    /// [`Self::origin`] refined by WHOSE instance the evidence names: an order or fill carrying
    /// another instance's origin claim reads [`ReconcileDivergenceOrigin::External`] whatever its kind
    /// says, because "another process is trading this account" is exactly what External means.
    /// It can only ever move a divergence TOWARD External, never away from it. `local: None`
    /// (nothing configured — the default) is definitionally [`Self::origin`].
    ///
    /// ⚠ It classifies; it does not decide. No production code calls it (the pin test does):
    /// [`crate::recon::mode_applies_divergence`] reaches the same hold through
    /// [`Self::is_foreign_instance`] directly, under every policy.
    pub fn origin_for(
        &self,
        local: Option<&vike_model::OrderClientIdOrigin>,
        sessions: &OrderSessions,
    ) -> ReconcileDivergenceOrigin {
        if self.is_foreign_instance(local, sessions) {
            return ReconcileDivergenceOrigin::External;
        }
        self.origin()
    }
}
