//! Fold-thread FRESHNESS of the held-alert store: what a completed reconcile pass says about the
//! rows already held, and the log line an operator confirm leaves.
//!
//! A held row a later pass no longer raises must not stay listed (`trade recon ls`) and confirmable: a pass that
//! omitted `AAPL` held an `OrphanLocalPosition`, the next pass reported `AAPL` correctly, and a confirm would still
//! have closed the local position while the venue held it. So each pass stamps the account's [`ReconcilePassMark`]
//! (a sequence number and what the pass could say about each kind), every row it raises or refreshes carries that
//! sequence, and a row whose kind the pass COVERED but did not raise is stale: [`CoreThread::prune_stale_reconcile`]
//! removes it at the end of `hold_reconcile_alerts`, and `confirm_reconcile` refuses it through
//! `refuse_stale_confirm`.
//!
//! ## What a pass can say ([`ReconcilePassCover::covers`]) - and what it cannot
//! Only a DELIVERED pass reaches the fold (`ReconcileManager` sends nothing on a failed or not-ready
//! fetch), so a failed pass touches nothing here. A delivered pass is still silent about some kinds:
//! - **positions**: `OrphanLocalPosition` is judged by every delivered pass on each symbol it read:
//!   `vike_execution::recon::diff` reads an empty report as a flat account (`venue_holds_none`) and raises each read
//!   local position the venue holds none of, so an orphan a pass no longer raises (the book closed it, or the venue
//!   reports it again) is stale. A held `PositionDrift` or `PositionOnlyExternal` is cleared by a pass that
//!   carried at least one position row, or by one that found the venue holding none of the row's figure
//!   ([`CoreThread::prune_gone_position_rows`], on the same premise). A pass judges none of them on a symbol its
//!   client was not told about ([`ReconcilePassMark::unread`], [`pass_judges`]): the row stands, and blocks a deposit.
//!   Nor does it judge an order row (`UnknownOrder`, `MissingTerminal`, `OrderTermsDrift`) on such a symbol, since a
//!   venue may read its orders per symbol.
//! - **orders**: judged by every delivered pass on each symbol it read: an empty order report is the venue's own
//!   answer.
//! - **balance**: judged only when `reconcile_balance` is on AND the venue reported a figure.
//! - **journal**: `JournalDivergence` is judged only with a journal view provider set.
//! - **A held `MissingFill` is never cleared by absence** ([`pass_judges`] judges none). A missed fill is a
//!   historical venue fact: it ages out of the reconcile lookback while it stays true and unbooked, and the venue
//!   ceasing to report it is exactly what that looks like. Its confirm is idempotent (the fill ledger refuses a
//!   trade id it has seen), so a stale row costs nothing, and clearing it would destroy the
//!   operator's only route to booking a fill that really happened
//!   (`crates/vike-core/src/runtime/tests/recon_held/freshness.rs`'s
//!   `a_missed_fill_the_venue_stops_reporting_keeps_its_row`).
//!   It is cleared by PRESENCE instead ([`CoreThread::clear_folded_missing_fills`]): a pass that read
//!   the venue's fill before the exec stream delivered it raised a row the book then folded, and the
//!   next pass removes it once the book holds that very fill. A confirm of the position row beside it removes it too
//!   ([`CoreThread::supersede_missed_fills`]): the venue's figure that confirm books already holds its fill.
//!
//! ## The streak (decision 0043 as amended 2026-11-21)
//! The mark also carries what the pass raised ([`ReconcilePassMark::streak`]), which the next pass reads: a
//! divergence reaches `resolve`, the held store and the announcement only on its second pass in a row
//! (`vike_execution::recon::persist`). A sighting is judged by the law a held row is ([`judges`]): a pass that did not
//! read its symbol does not break it, so the deposit guard still sees it pending. For that filter a pass
//! judges `MissingFill` too, on each symbol whose fills it read (a told one, or an unread one a delivered fill row
//! names: [`ReconcilePassCover::fills_read`]): a missed fill it no longer raises there was delivered in between. A
//! held row an earlier pass raised is stale once a covering pass does not raise it, even while another reading of its
//! kind is pending ([`is_stale`]): that reading is held on its own second pass, never confirmed through the old row.
//! Only a row filed between passes (`hold_nothing_to_reduce`'s claim) stands while its kind is pending, since no
//! streak confirmed it.
//!
//! On a symbol a pass did not read, a pending sighting (a missed fill's too, unless a delivered fill row names its
//! symbol) stands and blocks a deposit, and a paid-position hold keeps its quantity: `judges` is one law for the
//! prune, the streak, the hold trim and the deposit guard.
//!
//! Cold path only (a reconcile pass, an operator command), never the per-message fold.
//!
//! **The operator confirm's verdict is on its own target.** `log_confirm` and the unknown-id refusal log
//! `reconcile confirm applied` (INFO) / `REFUSED` (WARN) on `CONFIRM_VERDICT_TARGET` (`vike_core::reconcile::confirm`,
//! a CHILD of `vike_core::reconcile`, so a filter naming the parent still matches). `vike-tradehub` pins it onto the
//! log file at `info` (`vike_tradehub::audit::CONFIRM_VERDICT_PIN`): the hub's audit line says only that the confirm
//! reached the queue, and the core's own verdict has to be findable beside it at the `warn` level the shipped units
//! run. Do not move these lines onto the parent target, and do not pin the parent: it carries the per-pass
//! `reconcile pass folded` INFO lines.

use std::collections::HashMap;

use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_model::orders::client_id::OrderIdExternal;

use super::*;

/// What one DELIVERED pass could say about the held kinds (see the module doc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReconcilePassCover {
    /// The pass carried at least one position row: it judges `PositionDrift` and `PositionOnlyExternal`.
    pub(crate) positions: bool,
    /// `reconcile_balance` was on and the venue reported a balance.
    pub(crate) balance: bool,
    /// A journal view provider was set, so the three-way check ran.
    pub(crate) journal: bool,
    /// The symbols the client was NOT told about whose fills this pass read all the same: each one a fill row it
    /// delivered names (an account-wide fill read, hyperliquid's `userFills`). A client states no fill read's scope,
    /// so only a delivered row proves one: an unread symbol the pass lists no fill on was not read ([`judges`]).
    pub(crate) fills_read: Vec<vike_marketdata::Symbol>,
}

impl ReconcilePassCover {
    /// Whether a pass with this cover would have raised `kind` had it still been true, on every symbol it read
    /// ([`judges`] asks which). A TOTAL match, so a new [`ReconcileDivergenceKind`] is a compile error here rather
    /// than a kind that silently inherits an answer.
    ///
    /// How often: once per held row or pending sighting a delivered reconcile pass or an operator's confirm judges
    /// (`judges`).
    pub(crate) fn covers(&self, kind: ReconcileDivergenceKind) -> bool {
        match kind {
            ReconcileDivergenceKind::MissingFill
            | ReconcileDivergenceKind::MissingTerminal
            | ReconcileDivergenceKind::OrphanLocalOrder
            | ReconcileDivergenceKind::UnknownOrder
            | ReconcileDivergenceKind::OrderTermsDrift
            | ReconcileDivergenceKind::OrphanLocalPosition => true,
            ReconcileDivergenceKind::PositionDrift
            | ReconcileDivergenceKind::PositionOnlyExternal => self.positions,
            ReconcileDivergenceKind::BalanceDrift => self.balance,
            ReconcileDivergenceKind::JournalDivergence => self.journal,
        }
    }
}

/// The latest delivered pass of ONE account: its sequence number, its [`ReconcilePassCover`] and how many passes
/// in a row raised each divergence (the streak: the module doc). The streak is in no `Snapshot`, so a restart costs
/// one extra pass before a divergence is held; a pass or a confirm that FOLDS writes a `Snapshot` at once
/// (`reconcile_reports`, `confirm_reconcile`), so a crash restore never re-runs a fold the streak decided.
#[derive(Debug, Clone)]
pub(crate) struct ReconcilePassMark {
    pub(crate) sequence: u64,
    pub(crate) cover: ReconcilePassCover,
    pub(crate) streak: vike_execution::recon::ReconcileStreak,
    /// The on-demand symbols this pass's client was NOT told about (`CoreThread::unread_symbols`): it never asked the
    /// venue about them, so a held position or order row on one is not contradicted by this pass ([`pass_judges`]).
    pub(crate) unread: Vec<vike_marketdata::Symbol>,
    /// The fills (symbol, trade id) whose cash the venue figure this account ADOPTED WHOLE at its first sync already
    /// holds: the rows that pass listed and the book had not folded (the history is read before the balance). A later
    /// pass that folds one moves the position and the PnL, not the cash (`reconcile.rs`'s `fold_reconciled`), and spends
    /// it. Written by the first sync only, so empty on every account that adopted with nothing missing.
    pub(crate) cash_holds: Vec<(vike_marketdata::Symbol, vike_model::events::TradeId)>,
    /// The symbols whose VENUE position the figure this account adopted whole at its first sync already paid for, each
    /// with the quantity it paid for: the ones that pass reported off the book's size, by how far. A confirmed position
    /// row on one moves the position and, up to that quantity, not the cash (`reconcile.rs`'s `confirm_reconcile`,
    /// `vike_execution::Account::keep_unproven_in_figure`), and spends what it used; a pass that judges a position on
    /// its symbol ([`judges`]) drops one the book has since met and keeps no more of one than is still off the book.
    /// Written by the first sync only, carried like `cash_holds`.
    pub(crate) position_holds: Vec<(vike_marketdata::Symbol, f64)>,
}

/// **Whether a delivered pass with `cover`, whose client was not told `unread`, judges a divergence of `kind` on the
/// `symbol` it names** (`None`: a kind that names none): it would have raised it had it still been true. It covers the
/// kind ([`ReconcilePassCover::covers`]) and read the symbol: a pass never asked the venue about an unread one, save
/// a `MissingFill` on one whose fills it read all the same ([`ReconcilePassCover::fills_read`]). The ONE law of "this
/// pass judges this": a held row ([`pass_judges`]) and a sighting the streak keeps (`vike_execution::recon::persist`,
/// `ReconcileStreak::forget_explained`) are judged by it alike.
///
/// How often: once per held row or pending sighting a delivered reconcile pass or an operator's confirm judges.
pub(crate) fn judges(
    cover: &ReconcilePassCover,
    unread: &[vike_marketdata::Symbol],
    kind: ReconcileDivergenceKind,
    symbol: Option<vike_marketdata::Symbol>,
) -> bool {
    let read = |s: vike_marketdata::Symbol| {
        !unread.contains(&s)
            || (kind == ReconcileDivergenceKind::MissingFill && cover.fills_read.contains(&s))
    };
    cover.covers(kind) && symbol.is_none_or(read)
}

/// **Whether a delivered pass with `cover`, whose client was not told `unread`, judges `held`** ([`judges`], on the
/// symbol it names: `ReconcileHeldAlert::read_symbol`, a position's or a venue order's): a row it judges and does not
/// raise is about to go. [`is_stale`] reads it with the latest mark, and the deposit guard (`reconcile.rs`'s
/// `balance_adoption_is_blocked`) with the pass in hand, so a row this pass does not judge stands AND blocks. A held
/// `MissingFill` is judged by none: the silence of a pass that read its fills may be the fill ageing out of the
/// lookback (the module doc).
///
/// How often: once per held row of the account at a delivered reconcile pass's prune and deposit guard, and once
/// per operator confirm or reconcile cancel of a row.
pub(crate) fn pass_judges(
    cover: &ReconcilePassCover,
    unread: &[vike_marketdata::Symbol],
    held: &ReconcileHeldAlert,
) -> bool {
    held.kind != ReconcileDivergenceKind::MissingFill
        && judges(cover, unread, held.kind, held.read_symbol)
}

/// Whether `held` is contradicted by its account's latest pass: that pass judged it ([`pass_judges`]) and did
/// not raise it (a raised row carries the pass's sequence in `raised_sequence`). `false` for an account with no
/// pass yet. A divergence of the row's kind the pass keeps PENDING (its streak) spares only a row filed BETWEEN passes
/// (`ReconcileHeldAlert::filed_between_passes`): no streak confirmed it, so that pending sighting may be its
/// own first. A row a pass raised was confirmed, and its reading raised again stays confirmed, so a pending
/// one is ANOTHER reading (a `PositionDrift` whose gap moved, another orphan order inside the one row):
/// confirming the row would write the old one, so it is stale, and the new reading is held on its own
/// second pass.
///
/// How often: once per held row of the account at a delivered reconcile pass's prune, and once per operator confirm
/// or reconcile cancel of a row.
pub(crate) fn is_stale(
    marks: &HashMap<AccountRef, ReconcilePassMark>,
    held: &ReconcileHeldAlert,
) -> bool {
    marks.get(&held.route_key).is_some_and(|m| {
        held.raised_sequence != m.sequence
            && pass_judges(&m.cover, &m.unread, held)
            && !(held.filed_between_passes && m.streak.pending(|kind| kind == held.kind))
    })
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Open this account's next pass. Returns the sequence the pass's raised rows must carry. `cash_holds` and
    /// `position_holds` start empty: the pass writes back its own.
    ///
    /// How often: once per delivered reconcile pass, from `hold_reconcile_alerts`.
    pub(in crate::runtime) fn open_reconcile_pass(
        &mut self,
        account_key: AccountRef,
        cover: ReconcilePassCover,
        streak: vike_execution::recon::ReconcileStreak,
        unread: Vec<vike_marketdata::Symbol>,
    ) -> u64 {
        let seq = self.cold.reconcile_pass.get(&account_key).map_or(0, |m| m.sequence) + 1;
        let mark = ReconcilePassMark {
            sequence: seq,
            cover,
            streak,
            unread,
            cash_holds: Vec::new(),
            position_holds: Vec::new(),
        };
        self.cold.reconcile_pass.insert(account_key, mark);
        seq
    }

    /// The confirm door's own re-validation of the row it just took out of the store: `true` (and a
    /// ring note and a WARN, nothing folded) when its account's latest pass contradicts it
    /// ([`is_stale`]). The prune after every pass already removes such rows, so this is the door
    /// checking for itself rather than relying on it.
    ///
    /// How often: once per operator confirm of a held row.
    pub(in crate::runtime) fn refuse_stale_confirm(
        &mut self,
        id: u64,
        held: &ReconcileHeldAlert,
    ) -> bool {
        if !is_stale(&self.cold.reconcile_pass, held) {
            return false;
        }
        let (kind, account) = (held.kind, held.route_key);
        self.say_recon(&NoteCoreRecon::ConfirmRefusedStale { id, kind, account });
        log_confirm(
            true,
            id,
            held.route_key,
            held.kind,
            "stale: the latest pass no longer raises it",
        );
        true
    }

    /// Remove this account's held rows its latest pass contradicts ([`is_stale`]), one ring note
    /// each. The announcer needs nothing from here: it already reports an identity the pass did not
    /// raise as cleared.
    ///
    /// How often: once per delivered reconcile pass, at the end of `hold_reconcile_alerts`.
    pub(in crate::runtime) fn prune_stale_reconcile(&mut self, account_key: AccountRef) {
        let gone: Vec<u64> = self
            .cold
            .reconcile_alerts
            .iter()
            .filter(|(_, h)| h.route_key == account_key && is_stale(&self.cold.reconcile_pass, h))
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            if let Some(h) = self.cold.reconcile_alerts.shift_remove(&id) {
                let (kind, account) = (h.kind, account_key);
                self.say_recon(&NoteCoreRecon::ClearedNotRaised { id, kind, account });
            }
        }
    }

    /// **A held position row whose venue figure the venue no longer holds is gone**
    /// (`vike_execution::recon::venue_holds_none`, the premise `diff` and the paid figure read): this pass read its
    /// symbol and the venue sent no row for its side, or a flat one, so `diff` cannot raise it again. Any non-flat
    /// figure goes: a priced row's confirm would book the figure the venue held then (an external position, a drift to
    /// more or less than the book), and an unpriced one's (`ReconcileHeldAlert::confirm_refused`) books nothing, so the
    /// row would stand, keeping the account's deposits out, until an operator confirmed it away. A row whose figure is
    /// flat (a drift to 0) is still true and stays; a flat unpriced row names no figure
    /// (`ReconcileHeldAlert::resize_from` is `None`, its `orphan_position` names the book) and is cleared by a pass
    /// that carried a position row and read its symbol, or by its own confirm. A symbol this pass did not read
    /// (`unread`) is judged by none of this. One ring note each, as [`Self::prune_stale_reconcile`].
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    pub(in crate::runtime) fn prune_gone_position_rows(
        &mut self,
        account_key: AccountRef,
        positions: &[vike_model::PositionStatusReport],
        unread: &[String],
    ) {
        let gone: Vec<u64> = self
            .cold
            .reconcile_alerts
            .iter()
            .filter(|(_, h)| {
                h.route_key == account_key
                    && matches!(
                        h.kind,
                        ReconcileDivergenceKind::PositionOnlyExternal
                            | ReconcileDivergenceKind::PositionDrift
                    )
                    && h.resize_from.as_ref().is_some_and(|f| {
                        f.venue_qty.abs() > LOCAL_VIEW_QUANTITY_TOLERANCE
                            && vike_execution::recon::venue_holds_none(
                                positions,
                                unread,
                                &f.symbol,
                                f.position_side,
                            )
                    })
            })
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            if let Some(h) = self.cold.reconcile_alerts.shift_remove(&id) {
                let (kind, account) = (h.kind, account_key);
                self.say_recon(&NoteCoreRecon::ClearedNotRaised { id, kind, account });
            }
        }
    }

    /// **A held `MissingFill` whose very fill the book has since folded is cleared by the pass**
    /// (`fills` is this pass's venue fill report). The race it ends: a pass reads the venue's fill
    /// before the exec stream delivers it (cTrader, measured 2026-11-09), raises a `MissingFill`, and
    /// the book folds the same trade a moment later; the row stood until a confirm or a restart.
    ///
    /// ⚠ **Presence, never absence.** The row goes only when ALL of these name the same execution:
    /// the book's fill ledger holds the row's trade id with the row's own fill fingerprint (symbol,
    /// side, qty, price: `Account::has_folded_this_fill`, so a colliding binance or okx trade id that
    /// folded another symbol's fill does not match), and this pass's venue report still lists that
    /// trade on the same venue and symbol under the order the row names (its order client id, or for an
    /// order-client-id-less row the venue order id its `EXT-` id is minted from) and, for our own order, the venue
    /// order id the book knows that order by. An order the restore spent as FILLED WHILE DOWN
    /// (`CoreThread::spent_filled_of_key`) is in no registry, so for it the order client id, the trade id and the
    /// fingerprint are the match (bybit#DEMO, 2026-11-25: its row stood after the stream folded the fill 61 s
    /// later). A fill the ledger REFUSED as a collision is not in it
    /// under its own fingerprint, so its row, the only trace of it, stays; so does a row whose fill
    /// aged out of the report, or re-encoded its price. Its confirm stays idempotent either way.
    ///
    /// The order a row names is matched by KEY, each row of a held fill's trade keyed once where the report enters: the
    /// row's own (the bridge parsed it), or an order-client-id-less row's `EXT-` key LOOKED UP by its typed parts (the
    /// row's venue and the venue's own id, `vike_model::orders::client_id::OrderIdExternal`), no text built or parsed:
    /// the key a fill of that order carries, and none for a venue order no fill of ours names (added to no table). The
    /// registry is asked by key.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    pub(in crate::runtime) fn clear_folded_missing_fills(
        &mut self,
        index: usize,
        account_key: AccountRef,
        fills: &[vike_model::FillReport],
    ) {
        let held = |h: &ReconcileHeldAlert| {
            h.route_key == account_key && h.kind == ReconcileDivergenceKind::MissingFill
        };
        let held_trades: Vec<&vike_model::events::TradeId> = self
            .cold
            .reconcile_alerts
            .values()
            .filter(|h| held(h))
            .flat_map(|h| &h.proposed_events)
            .filter_map(|e| match e {
                vike_model::events::Event::Fill(f) => Some(&f.trade_id),
                _ => None,
            })
            .collect();
        if held_trades.is_empty() {
            return;
        }
        let engine = self.engine(index);
        // a coid-less row's EXT- key, by its parts (the venue's id stays its text): looked up, adding nothing
        let sessions = engine.registry.sessions();
        let rows: Vec<(&vike_model::FillReport, Option<OrderIdKey>)> = fills
            .iter()
            .filter(|r| held_trades.contains(&&r.trade_id))
            .map(|r| {
                let key = r.order_client_id.or_else(|| {
                    sessions.lookup_external(OrderIdExternal::VenueOrder {
                        venue: r.venue,
                        venue_order_id: &r.venue_order_id,
                    })
                });
                (r, key)
            })
            .collect();
        let folded = |f: &vike_model::events::FillEvent| {
            if !engine.account.has_folded_this_fill(f) {
                return false;
            }
            let key = f.order_client_id;
            rows.iter().any(|&(r, row_key)| {
                r.trade_id == f.trade_id
                    && r.venue == f.venue
                    && r.symbol == f.symbol
                    && row_key == Some(key)
                    // our own order: the venue order the book knows it by
                    && (r.order_client_id.is_none()
                        || match engine.registry.get(&key) {
                            Some(o) => {
                                o.venue_order_id.as_ref() == Some(&r.venue_order_id)
                            }
                            // the restore spent it as filled while down: in no registry
                            None => self.spent_filled_of_key(key),
                        })
            })
        };
        let gone: Vec<u64> = self
            .cold
            .reconcile_alerts
            .iter()
            .filter(|(_, h)| {
                h.route_key == account_key
                    && h.kind == ReconcileDivergenceKind::MissingFill
                    && h.proposed_events
                        .iter()
                        .any(|e| matches!(e, vike_model::events::Event::Fill(f) if folded(f)))
            })
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            if self.cold.reconcile_alerts.shift_remove(&id).is_some() {
                self.say_recon(&NoteCoreRecon::ClearedFillFolded { id, account: account_key });
            }
        }
    }

    /// **A confirmed position resize SUPERSEDES the held missed fills its figure already holds.** Under `quarantine` a
    /// held `MissingFill` stands beside the held position row of its instrument (117 beside bybit#DEMO's BTCUSDT.P
    /// drift, 2026-12-13). The row's confirm moves the book to the venue's figure (`ReconcileHeldAlert::resize_from`),
    /// which counts every fill the venue had listed by then: confirming one of those fills after it counted that fill
    /// twice, and each row, never cleared by absence, blocked the account's deposit adoption for good.
    ///
    /// A row goes when ALL of these hold: a `MissingFill` of the same account, raised by a pass (one filed between
    /// passes is a fill no stamp vouches for, and its confirm books nothing anyway), on the position row's symbol and
    /// side (a missed fill is always `Both`, so a hedge-mode bucket supersedes nothing, as `resolve` nets none into
    /// one), and last raised by a pass no later than the position row's own (`raised_sequence`). A pass reads the fills
    /// before the positions (`vike_execution::recon::ReconcileClient::fetch_mass_status`'s order), so such a fill is in
    /// the figure; a fill first listed by a later pass that left the position row standing (one with no position rows
    /// keeps a row whose figure is flat, [`Self::prune_gone_position_rows`]) may not be, and stays held. Nothing goes
    /// unless the book now holds the venue's figure.
    ///
    /// Each row leaves the store and the announcer, and its fill's trade id enters the money ledger
    /// (`Engine::mark_fills_a_resize_holds`): no pass raises it again (`diff` reads that ledger), no door books it again,
    /// and the `Snapshot` the confirm writes carries it. A later confirm of its id is refused
    /// (`CoreCold::reconcile_superseded`, said as `NoteCoreReconWhy::Superseded`). `hybrid` holds no position row, so
    /// nothing here runs there.
    ///
    /// How often: once per operator confirm of a position row that resized the book.
    pub(in crate::runtime) fn supersede_missed_fills(
        &mut self,
        index: usize,
        id: u64,
        account_key: AccountRef,
        from: &vike_execution::recon::ReconcileOrphanPosition,
        raised_sequence: u64,
    ) {
        let engine = self.engine(index);
        let key =
            (engine.instrument(vike_marketdata::Symbol::new(&from.symbol)), from.position_side);
        let now = engine.account.positions.get(&key).map_or(0.0, |p| p.size);
        if (now - from.venue_qty).abs() > LOCAL_VIEW_QUANTITY_TOLERANCE {
            return;
        }
        let gone: Vec<u64> = self
            .cold
            .reconcile_alerts
            .iter()
            .filter(|(_, h)| {
                h.route_key == account_key
                    && h.kind == ReconcileDivergenceKind::MissingFill
                    && !h.filed_between_passes
                    && h.raised_sequence <= raised_sequence
                    && h.proposed_events.iter().any(|e| {
                        matches!(e, vike_model::events::Event::Fill(f)
                            if f.symbol == key.0.symbol && f.position_side == key.1)
                    })
            })
            .map(|(&id, _)| id)
            .collect();
        if gone.is_empty() {
            return;
        }
        let mut trade_ids = Vec::with_capacity(gone.len());
        for row in &gone {
            let Some(h) = self.cold.reconcile_alerts.shift_remove(row) else { continue };
            self.cold.reconcile_announce.forget(&h.identity);
            self.cold.reconcile_superseded.insert(*row, (id, account_key));
            trade_ids.extend(h.proposed_events.into_iter().filter_map(|e| match e {
                vike_model::events::Event::Fill(f) => Some(f.trade_id),
                _ => None,
            }));
        }
        self.engine_mut(index).mark_fills_a_resize_holds(&trade_ids);
        self.say_recon(&NoteCoreRecon::ConfirmSupersededMissedFills {
            id,
            rows: gone.len(),
            symbol: key.0.symbol,
            side: from.position_side,
            row_ids: vike_errors::List::texts(gone.iter().map(|row| format!("#{row}"))),
            account: account_key,
        });
        tracing::info!(
            target: CONFIRM_VERDICT_TARGET, id, account = %account_key, superseded = gone.len(),
            symbol = %from.symbol, "reconcile confirm superseded held missed fills"
        );
    }

    /// The fold half of an `OrphanLocalPosition` confirm (and of a flat-unpriced `PositionDrift`
    /// one, which carries the same `ReconcileOrphanPosition`): drop the LOCAL position the venue never
    /// reported by booking ONE closing `Fill` through the ordinary event fold, and return what
    /// happened as a catalog value ([`NoteCoreReconOutcome`], the confirm note carries it), or why it
    /// REFUSED as one ([`super::refusals::RefusalCoreOrphanDrop`]), so the verdict is read off the `Err`.
    ///
    /// ⚠ **What is booked, exactly.** A fill on the opposite side for the position's whole size, at
    /// the position's OWN `average_price`, with no commission: `compute_fill` realizes `(px - average_price) * qty
    /// = 0`, so realized PnL, cash and commissions do not move, and no price is invented (the reason the
    /// kind folds nothing under any policy). The one residue is a `0.0` entry in `closed_pnls`
    /// (every closing fill appends its realized PnL), which counts as a flat trade in the stats.
    /// The trade id is minted from the pass clock (`EXT-DROP-…`), so a replayed confirm is the same
    /// fill and a repeat is refused by the fill ledger.
    ///
    /// A spot wallet holding LESS than the book (the spot rule, owner 2026-11-11) names the wallet's figure
    /// in `o.venue_qty`: the same fill then closes only the difference, so the book SHRINKS to the wallet at
    /// its own average price, zero PnL. `venue_qty` `0.0` (every other case) is the whole position.
    ///
    /// ⚠ **It refuses what it cannot prove is still the phantom.** The qty must STILL be the one
    /// the pass saw (`o.local_quantity`): a strategy fill since then means the row describes a book that
    /// no longer exists, and sweeping the new qty away unseen would be the destructive flatten the
    /// rollout rule exists to prevent. The refusal leaves the position, and the next pass re-raises
    /// the divergence against the real number. The result is verified by reading the book again:
    /// an engine that refuses the symbol (`accepts_symbol_key`) drops the fill silently.
    ///
    /// How often: once per operator confirm of a row that carries an orphan position.
    pub(in crate::runtime) fn drop_orphan_position(
        &mut self,
        index: usize,
        o: &vike_execution::recon::ReconcileOrphanPosition,
    ) -> Result<NoteCoreReconOutcome, super::refusals::RefusalCoreOrphanDrop> {
        use super::refusals::RefusalCoreOrphanDrop as Refused;
        let engine = self.engine(index);
        let venue = engine.venue;
        // the row's symbol, interned once: the key, and the refusals' words (its text, byte for byte)
        let symbol = vike_marketdata::Symbol::new(&o.symbol);
        let key = (engine.instrument(symbol), o.position_side);
        let Some(pos) = engine.account.positions.get(&key).copied().filter(|p| p.size != 0.0)
        else {
            return Ok(NoteCoreReconOutcome::AlreadyFlat);
        };
        if pos.size != o.local_quantity {
            return Err(Refused::QuantityMoved { symbol, now: pos.size, saw: o.local_quantity });
        }
        if !(pos.average_price.is_finite() && pos.average_price > 0.0) {
            return Err(Refused::UnusablePrice { average_price: pos.average_price });
        }
        let ts = self.hot.engine.now_ms;
        let side = vike_model::closing_side(pos.size);
        let fill = vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::prefixed(
                "EXT-DROP-",
                format_args!("{venue}-{}-{}-{ts}", o.symbol, o.position_side),
            ),
            order_client_id: self.hot.engine.registry.sessions().key_of_external(
                OrderIdExternal::PositionDrop { venue, symbol, position_side: o.position_side, ts },
            ),
            venue,
            symbol: key.0.symbol,
            side,
            last_qty: (pos.size - o.venue_qty).abs(),
            last_price: pos.average_price,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: vike_model::events::LiquiditySide::Unknown,
            timestamp: ts,
            mark_price: None,
            position_side: o.position_side,
        };
        // No trade the venue proves (a withdrawal, a hand sale): the venue's figure may hold what it moved or not, so the
        // way that reads the lower equity, a long's cost out of what the figure paid (`Account::keep_unproven_in_figure`),
        // less what the frame or pass that found it missing took out already (`Account::settle_confirmed_leg`).
        let account = &self.engine(index).account;
        let (mark, from_seq, gap) =
            (account.figure_mark(), account.fills_noted(), account.paid_shortfall_of(symbol));
        if self.publish_reconciled(index, vike_model::events::Event::Fill(fill))
            == vike_execution::EventBusFold::Applied
        {
            let account = &mut self.engine_mut(index).account;
            account.settle_confirmed_leg(symbol, from_seq, gap);
            account.keep_unproven_in_figure(mark, 0.0);
        }
        let left = self.engine(index).account.positions.get(&key).map_or(0.0, |p| p.size);
        let (side, average_price) = (o.position_side, pos.average_price);
        if o.venue_qty == 0.0 && left == 0.0 {
            Ok(NoteCoreReconOutcome::Dropped { symbol, side, qty: o.local_quantity, average_price })
        } else if o.venue_qty != 0.0 && (left - o.venue_qty).abs() <= LOCAL_VIEW_QUANTITY_TOLERANCE
        {
            let from = o.local_quantity;
            Ok(NoteCoreReconOutcome::Shrank { symbol, side, from, to: left, average_price })
        } else {
            Err(Refused::FillRefused { symbol, left })
        }
    }
}

/// The `tracing` target of the operator confirm's VERDICT lines, a child of `vike_core::reconcile` (a filter naming
/// the parent still matches). Its own target so `vike-tradehub` can PIN it onto the log file at `info`
/// (`vike_tradehub::audit::CONFIRM_VERDICT_PIN`) without raising the per-pass `reconcile pass folded` lines.
pub const CONFIRM_VERDICT_TARGET: &str = "vike_core::reconcile::confirm";

/// The structured line an operator confirm leaves, on [`CONFIRM_VERDICT_TARGET`]. `refused`
/// is a WARN (the book did not move and the operator should know why); an applied confirm is INFO.
/// (An id the store did not hold has no row to name: `confirm_reconcile` logs its own WARN on the same
/// target.) No credential can reach it: an id, a route key, a kind name and a sentence
/// this crate wrote.
///
/// How often: once per operator confirm of a held row, applied or refused.
pub(crate) fn log_confirm(
    refused: bool,
    id: u64,
    account: AccountRef,
    kind: ReconcileDivergenceKind,
    outcome: &str,
) {
    let kind = kind.word();
    if refused {
        tracing::warn!(
            target: CONFIRM_VERDICT_TARGET, id, account = %account, kind = %kind, outcome,
            "reconcile confirm REFUSED"
        );
    } else {
        tracing::info!(
            target: CONFIRM_VERDICT_TARGET, id, account = %account, kind = %kind, outcome,
            "reconcile confirm applied"
        );
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    /// The table the module doc states: what each cover can and cannot judge.
    #[test]
    fn a_pass_judges_only_the_kinds_it_carries_evidence_for() {
        let none = ReconcilePassCover {
            positions: false,
            balance: false,
            journal: false,
            fills_read: Vec::new(),
        };
        let all = ReconcilePassCover {
            positions: true,
            balance: true,
            journal: true,
            fills_read: Vec::new(),
        };
        let position_kinds =
            [ReconcileDivergenceKind::PositionDrift, ReconcileDivergenceKind::PositionOnlyExternal];
        for k in position_kinds {
            assert!(!none.covers(k) && all.covers(k), "{k:?}");
        }
        let orphan = ReconcileDivergenceKind::OrphanLocalPosition;
        assert!(
            none.covers(orphan) && all.covers(orphan),
            "an empty position report is the venue's flat account"
        );
        for k in [
            ReconcileDivergenceKind::MissingTerminal,
            ReconcileDivergenceKind::OrphanLocalOrder,
            ReconcileDivergenceKind::UnknownOrder,
            ReconcileDivergenceKind::OrderTermsDrift,
        ] {
            assert!(
                none.covers(k) && all.covers(k),
                "an order report is the venue's own answer: {k:?}"
            );
        }
        assert!(
            !none.covers(ReconcileDivergenceKind::BalanceDrift)
                && all.covers(ReconcileDivergenceKind::BalanceDrift)
        );
        assert!(!none.covers(ReconcileDivergenceKind::JournalDivergence));
        assert!(all.covers(ReconcileDivergenceKind::JournalDivergence));
        assert!(
            none.covers(ReconcileDivergenceKind::MissingFill)
                && all.covers(ReconcileDivergenceKind::MissingFill),
            "a delivered pass read the venue's fills on the symbols `judges` names"
        );
    }

    /// A pass judges a `MissingFill` on an unread symbol only where a delivered fill row proves it read that symbol's
    /// fills.
    #[test]
    fn a_missed_fill_on_an_unread_symbol_is_judged_only_where_a_delivered_row_proves_the_read() {
        let eth = vike_marketdata::Symbol::new("ETHUSDT");
        let btc = vike_marketdata::Symbol::new("BTCUSDT");
        let per_symbol = ReconcilePassCover {
            positions: true,
            balance: true,
            journal: false,
            fills_read: Vec::new(),
        };
        let account_wide = ReconcilePassCover { fills_read: vec![eth], ..per_symbol.clone() };
        let fill = ReconcileDivergenceKind::MissingFill;
        assert!(!judges(&per_symbol, &[eth], fill, Some(eth)), "no fill read on ETH");
        assert!(judges(&account_wide, &[eth], fill, Some(eth)), "a delivered ETH row");
        assert!(judges(&per_symbol, &[eth], fill, Some(btc)), "a told symbol is read");
        let drift = ReconcileDivergenceKind::PositionDrift;
        assert!(!judges(&account_wide, &[eth], drift, Some(eth)), "a fill row reads no position");
    }
}
