//! The account's folds: a fill (idempotent per `trade_id`), a commission adjustment, funding, a venue
//! account state and a liquidation, and the commission conversions a fill books by.

use vike_model::InstrumentKey;
use vike_model::events::{
    AccountState, CommissionCorrectionEvent, FillEvent, FundingEvent, PositionLiquidated,
    PositionSide,
};
use vike_model::orders::client_id::OrderSessionsRender;

use crate::execution_engine::AppliedLiquidation;

use super::{
    Account, BalanceMode, CommissionBooked, CommissionFold, FillFold, PRINT_UNKNOWN, PositionEntry,
    PositionKey, UNFOLDED_CASH_PASSES, fill_print, fx, long_asset_stated,
};

impl Account {
    /// Fold one venue execution into the money: position, realized PnL, cash and per-asset commissions.
    ///
    /// **IDEMPOTENT PER `trade_id`.** The dedup ledger is this type's own field, checked HERE before
    /// anything moves, so the guarantee holds for every caller. A repeat returns
    /// [`FillFold::Duplicate`] having mutated nothing but [`Self::duplicate_fills_refused`]; see
    /// the module doc for the key choice, the collision detector and why the set is unbounded.
    ///
    /// **REFUSED, never panicking.** Several venues re-deliver executions by design, and the one
    /// live caller (`Engine::on_event`) runs on the fold thread the `p99 < 10µs` gate
    /// measures, where no invariant violation may take the process down (`refuse_nonfinite` is the
    /// precedent: count, log the fault, drop the event). Panicking on a double-counted fill is
    /// defensible for a library whose caller can catch it, wrong for a daemon holding live
    /// positions and resting orders. That includes a fill of ANOTHER venue (a routing fault):
    /// [`FillFold::ForeignVenue`], logged at ERROR, before anything is read or moved.
    ///
    /// **Hot-path cost:** one ledger lookup on the fill's typed `trade_id` (borrowed, no allocation on
    /// the duplicate path: a keyed hash for the shard, then that shard's std map), plus a copy of the id
    /// on the accept path (no heap block for a paper id or a text of up to 24 bytes). No text is written.
    /// No logging.
    ///
    /// The entry is stamped day `0`; the engine's fold stamps its own clock's day
    /// ([`Self::apply_fill_on_day`]), which is what a bounded snapshot windows the ledger by. The id is held in the form
    /// its producer handed it (`trade_id_ledger`'s module doc).
    ///
    /// **A fill on an `Authoritative` book whose figure pays holdings is kept beside the figure**
    /// (`Account::recent_fills`): what it moved, its stamp and when it reached the core (`0` here: this fold names no
    /// clock; [`Self::apply_fill_on_day`] does), so a figure that lands after it is anchored on what it holds of it
    /// ([`Self::anchor_venue_balance`]). A fill the venue stamped before the frame that landed ahead of it is one that
    /// frame holds (`Account::figure_as_of_ms`, [`Self::keep_in_figure`]), so a wallet frame and its fill give one equity
    /// whichever lands first; before a figure OUR clock stamped (a pass's read), and stamped with the frame that landed
    /// ahead of it (a tie), it is counted the way that reads the lower equity ([`Self::keep_unproven_in_figure`]). A
    /// `Delta` book (every history and paper book) pays one compare.
    pub fn apply_fill(&mut self, fill: &FillEvent) -> FillFold {
        if self.balance_mode == BalanceMode::Authoritative {
            return self.apply_fill_beside_figure(fill, 0, None, 0);
        }
        self.apply_fill_as(fill, 0, Some(&None))
    }

    /// [`Self::apply_fill`]'s fold beside a venue figure that pays holdings: the money before it, the fold, the row
    /// kept, then the stamps decide whether the figure that landed already holds it (a tie: the lower way; an unstamped
    /// fill: it does not). Any other venue's book folds as ever. Out of line and cold: a live `Authoritative` book's fill
    /// only.
    #[cold]
    #[inline(never)]
    fn apply_fill_beside_figure(
        &mut self,
        fill: &FillEvent,
        day: u32,
        sessions: Option<&dyn OrderSessionsRender>,
        folded_ms: i64,
    ) -> FillFold {
        if vike_venues::balance_paid_holdings(self.venue) == vike_venues::BalancePaidHoldings::None
        {
            return self.apply_fill_as(fill, day, Some(&sessions));
        }
        let mark = self.figure_mark();
        let key: PositionKey = (
            InstrumentKey { venue: self.venue, symbol: fill.symbol },
            vike_model::events::PositionSide::Both,
        );
        let size = |a: &Self| a.positions.get(&key).map_or(0.0, |p| p.size);
        let before = size(self);
        let fold = self.apply_fill_as(fill, day, Some(&sessions));
        if fold == FillFold::Applied {
            let qty = size(self) - before;
            self.shift_paid_shortfall(fill.symbol, fill.timestamp, qty);
            self.note_recent_fill(&mark, fill.timestamp, folded_ms, (fill.symbol, qty));
            if fill.timestamp != 0 && fill.timestamp <= self.figure_as_of_ms {
                // Our clock's figure is not the venue's, and a tie with the venue's is either: the stamp orders nothing
                // for sure, so the lower equity (a tied sale held, a tied buy not).
                if self.figure_by_read || fill.timestamp == self.figure_as_of_ms {
                    self.keep_unproven_in_figure(mark, 0.0);
                } else {
                    self.keep_in_figure(mark);
                }
            }
        }
        fold
    }

    /// [`Self::apply_fill`], the ledger entry stamped with the engine `day` that folds it
    /// (`fill_window::day_of(now_ms)`). A ledger holding a FLOOR (`fill_window`'s module doc) also refuses a
    /// fill whose id it does not hold when the fill is stamped before the floor, as a [`FillFold::Duplicate`]
    /// (counted, nothing moved, the id not burned: the window left out the ids of that time), and when it is
    /// stamped NOT AT ALL, as [`FillFold::Unproven`] (nothing proves it new, so it never books; the engine
    /// parks it for the operator). One `Option` test on the accept path; `None` on every ledger that left
    /// nothing out. `sessions` is the table the fill's order key is in (the engine's registry's): it renders a paper
    /// trade id for a collision's log line. `now_ms` is the engine's clock at the
    /// fold: when the fill reached the core, which a figure our clock stamps is ordered against.
    pub fn apply_fill_on_day<S: OrderSessionsRender>(
        &mut self,
        fill: &FillEvent,
        day: u32,
        sessions: &S,
        now_ms: i64,
    ) -> FillFold {
        let sessions: &dyn OrderSessionsRender = sessions;
        if self.balance_mode == BalanceMode::Authoritative {
            return self.apply_fill_beside_figure(fill, day, Some(sessions), now_ms);
        }
        self.apply_fill_as(fill, day, Some(&Some(sessions)))
    }

    /// [`Self::apply_fill_on_day`] for a fill whose trade id its producer MINTED ONCE and never delivers again (a
    /// history core's own paper book: `ExecutionClient::mints_unique_trade_ids`), which no ledger can find
    /// folded: it is folded without asking or filling [`Self::seen_fill_ids`] (no hash, no copy of the id). So a
    /// later question by that id ([`Self::has_folded_fill`], a commission correction, a reconcile) does not find it. A ledger
    /// holding a FLOOR takes the full path, so the floor's refusals stand. No live engine calls it. The ledger's day of
    /// `now_ms` is computed only then: no other path reads it (the owner's «yes» of 2026-12-15, -18 instructions an
    /// order).
    pub fn apply_unique_fill_at(&mut self, fill: &FillEvent, now_ms: i64) -> FillFold {
        let day = if self.fill_floor_ms.is_some() { super::fill_window::day_of(now_ms) } else { 0 };
        self.apply_fill_as(fill, day, None)
    }

    /// The fill fold. `ledger` is `None` only for [`Self::apply_unique_fill_at`] (its book minted the id once: no
    /// ledger is asked, but a floor's); otherwise it holds the table a paper trade id's text is rendered in for a
    /// collision's log line (`None` in it: the table in scope). The ledger is asked by the id as the fill carries it
    /// (`trade_id_ledger`'s module doc: no text is read into a key). One word: the own book's fold passes as many as
    /// before the table moved (F0 of 2026-12-29: the face's two words beside the flag cost a history fill about four
    /// instructions, its one word beside the flag about one).
    /// How often: once per fill an account folds, so every fill of a run.
    fn apply_fill_as(
        &mut self,
        fill: &FillEvent,
        day: u32,
        ledger: Option<&Option<&dyn OrderSessionsRender>>,
    ) -> FillFold {
        self.note_valuation_write();
        if fill.venue != self.venue {
            return self.refuse_foreign_venue(fill);
        }
        // THE WELD. Consult the ledger before a single field moves, and record the id only on the
        // accept path so a refused fill never burns an id it did not fold. There is NO untagged
        // branch: `fill.trade_id` is a `TradeId`, which cannot be empty (#1341).
        if ledger.is_some() || self.fill_floor_ms.is_some() {
            let sessions = ledger.copied().flatten();
            let print = fill_print(fill);
            // `get` first, and `insert` (which copies the id) only on the accept path: an insert up
            // front would copy before it knows the answer, and on bybit/binance-perp the DUPLICATE
            // path is roughly half of all fills.
            // the typed id (a paper id is numbers: no text written) and its one hash, for the probe and the insert
            let id = &fill.trade_id;
            let id_hash = self.seen_fill_ids.hash_of(id);
            if let Some(&(folded, _)) = self.seen_fill_ids.get_hashed(id_hash, id) {
                if folded == print || folded == PRINT_UNKNOWN {
                    self.duplicate_fills_refused += 1;
                    return FillFold::Duplicate;
                }
                self.colliding_fills_refused += 1;
                // A FAULT TRANSITION, not per-message noise (re-deliveries took the silent branch
                // above): a REAL fill was just dropped, so it logs like
                // `Engine::refuse_nonfinite` does.
                tracing::error!(
                    target: "vike_execution::account",
                    venue = %self.venue,
                    symbol = %fill.symbol,
                    trade_id = %match sessions {
                        Some(sessions) => id.text_in(sessions).to_string(),
                        None => id.to_string(),
                    },
                    order_client_id = ?fill.order_client_id,
                    side = fill.side,
                    qty = fill.last_qty,
                    px = fill.last_price,
                    "REFUSED a fill whose trade_id was ALREADY FOLDED under a DIFFERENT \
                     (symbol, side, qty, px) — this is an id COLLISION, not a reconnect replay, so a \
                     GENUINE fill has been dropped and this account now understates the position. \
                     The producer of these ids is not unique per account (binance/aster `t` and okx \
                     `tradeId` are per-SYMBOL sequences). \
                     Reconcile this venue."
                );
                self.note_unfolded_cash();
                return FillFold::Collision;
            }
            if self.fill_floor_ms.is_some() {
                if self.before_fill_floor(fill.timestamp) {
                    self.duplicate_fills_refused += 1;
                    return FillFold::Duplicate;
                }
                if self.unprovable_fill(fill.timestamp) {
                    return FillFold::Unproven;
                }
            }
            self.seen_fill_ids.insert_hashed(id_hash, id.clone(), (print, day));
        }
        // The key is built from this account's own `venue` (the fill's was compared with it above), the fill's
        // ALREADY-interned `symbol` and its enum `position_side`: three `Copy` moves, zero allocation.
        let key: PositionKey =
            (InstrumentKey { venue: self.venue, symbol: fill.symbol }, fill.position_side);
        let value = self.contract_value_of_key(fill.symbol);
        self.fold(key, fill.side, fill.last_qty, fill.last_price, value);
        // Net the trade commission into cash, like apply_liquidation nets its commission. Signed:
        // commission > 0 is a charge (lowers balance), < 0 is a maker rebate (raises it).
        //
        // ⚠ On an INVERSE contract the commission is charged in the SETTLE COIN (deribit: BTC), and the
        // ledger is one currency, the engine's quote: the coin amount enters at the fill price, the
        // same conversion the inverse PnL takes (decision 0170, item 7). A commission already in a dollar
        // asset, or on any linear contract, enters as it always did.
        //
        // ⚠ With a foreign-quoted symbol on the books the commission also has to reach the ACCOUNT's
        // currency (`fx_commission`); the test is one `Option` check, so a single-currency account
        // takes exactly the expression it always did.
        //
        // ⚠ A COIN LEDGER (decision 0258) keeps the inverse contract's coin commission in the coin; a linear
        // fill fails the kind test first and takes the expression it always did.
        let charge = if self.fx.is_none() {
            if value.kind == vike_model::NotionalKind::Inverse && self.coin.is_some() {
                if fill.last_price > 0.0 {
                    self.coin_price = fill.last_price;
                }
                Self::commission_in_settle(value, fill)
            } else {
                Self::commission_in_quote(value, fill)
            }
        } else {
            self.fx_commission_booked(value, fill)
        };
        self.balance -= charge;
        self.commissions_paid += charge;
        // ADDITIVE per-asset commission attribution (parity law A1): the SAME signed commission into
        // `commissions_by_asset` when the venue surfaced the commission currency (empty = no-op). SEPARATE from
        // `balances_by_asset`, so the holdings never read a commission tally as a negative holding. The
        // commission asset is often the base asset or a discount token (BNB), so per-asset commissions
        // legitimately span assets the quote-denominated `commissions_paid` scalar collapses together.
        if let Some(asset) = fill.commission_asset {
            self.tally_commission(asset, fill.commission);
        }
        FillFold::Applied
    }

    /// `amount` (signed) into [`Self::commissions_by_asset`] under `asset`: one word hashed, no text read. Out of line, as the
    /// map's `entry` call was, so the fill fold around it keeps its shape. A long word is said on the ledger's FIRST
    /// tally in it (the vacant entry), so a fill in an asset already tallied pays nothing for the check.
    #[inline(never)]
    fn tally_commission(&mut self, asset: vike_model::Asset, amount: f64) {
        let tally = match self.commissions_by_asset.entry(asset) {
            indexmap::map::Entry::Occupied(held) => held.into_mut(),
            indexmap::map::Entry::Vacant(new) => {
                if asset.is_long() {
                    long_asset_stated(self.venue, asset, "commission");
                }
                new.insert(0.0)
            }
        };
        *tally += amount;
    }

    /// [`Self::apply_fill`]'s refusal of a fill of another venue: nothing moves and no id is burned.
    /// `#[cold]` and out of line, so the venue compare it follows (the one the old `assert_eq!` was)
    /// leaves the fill path as short as it was; the log is a fault transition, never per message.
    #[cold]
    #[inline(never)]
    fn refuse_foreign_venue(&self, fill: &FillEvent) -> FillFold {
        tracing::error!(
            target: "vike_execution::account",
            fill_venue = %fill.venue,
            account_venue = %self.venue,
            symbol = %fill.symbol,
            trade_id = %fill.trade_id,
            order_client_id = ?fill.order_client_id,
            "REFUSED a fill of another venue: it was routed to the wrong account, so NOTHING was \
             folded. The router answers an engine of the event's own venue, so this is a routing \
             fault; reconcile re-converges the account that traded it."
        );
        FillFold::ForeignVenue
    }

    /// **A fill or a liquidation this account refused moved the venue's wallet and nothing here**, so
    /// the next reconcile passes may take the venue's figure rather than hold it for an operator
    /// (`vike_core`'s `adopt_cash_the_book_left_out`). A store of one byte, on the refusals only.
    #[inline]
    pub fn note_unfolded_cash(&mut self) {
        self.unfolded_cash_passes = UNFOLDED_CASH_PASSES;
    }

    /// Whether a recent refusal ([`Self::note_unfolded_cash`]) explains a balance drift.
    pub fn has_unfolded_cash(&self) -> bool {
        self.unfolded_cash_passes > 0
    }

    /// One pass that reported a balance has looked: the leave runs out after
    /// [`UNFOLDED_CASH_PASSES`] of them, so a later move with nothing behind it is held again.
    pub fn spend_unfolded_cash_pass(&mut self) {
        self.unfolded_cash_passes = self.unfolded_cash_passes.saturating_sub(1);
    }

    /// Fold a LATER correction of the commission of a fill this account already folded ([`CommissionCorrectionEvent`]):
    /// the one way a commission reaches the ledger after its fill, because [`Self::apply_fill`] is idempotent
    /// per `trade_id` and a second fill with another commission is a duplicate that moves nothing.
    ///
    /// **Booked once, by the difference.** The event states how much MORE the execution's commission is than
    /// its fill carried, IN TOTAL; this ledger remembers the total it has booked under the `trade_id`
    /// ([`CommissionBooked`]) and books the CHANGE into `balance`, `commissions_paid` and `commissions_by_asset`, converted
    /// exactly as a fill's commission is (the inverse-contract coin and the foreign-quoted account's
    /// rate: `commission_in_quote`, `fx_commission_booked`). The same event again, or IB repeating a
    /// commission it already sent, states the booked total and books nothing ([`CommissionFold::Unchanged`]);
    /// a later one with another total books the difference; one whose predecessor was lost still lands
    /// the right total. A `trade_id` no fill was folded under books nothing
    /// ([`CommissionFold::UnknownFill`]).
    ///
    /// **Not the hot path**: an adjustment is rare, and the fill path's cost is untouched (nothing in
    /// [`Self::apply_fill`] reads the adjustment ledger).
    pub fn apply_commission_correction(
        &mut self,
        event: &CommissionCorrectionEvent,
    ) -> CommissionFold {
        self.note_valuation_write();
        if event.venue != self.venue {
            return self.refuse_foreign_commission(event);
        }
        if !self.has_folded_fill(&event.trade_id) {
            return CommissionFold::UnknownFill;
        }
        let trade_id = event.trade_id.text();
        let trade_id = trade_id.as_str();
        let prior = self.commission_corrected.get(trade_id).copied();
        // A fill that was never corrected has booked an extra of nothing.
        let (booked_extra, booked_asset, booked_charge) = match prior {
            Some(p) => (p.extra, p.asset, p.charge),
            None => (0.0, event.commission_asset, 0.0),
        };
        if event.extra_commission == booked_extra && event.commission_asset == booked_asset {
            return CommissionFold::Unchanged;
        }
        let fill = event.as_commission_only_fill();
        let value = self.contract_value_of_key(fill.symbol);
        let total = if self.fx.is_none() {
            if value.kind == vike_model::NotionalKind::Inverse && self.coin.is_some() {
                Self::commission_in_settle(value, &fill)
            } else {
                Self::commission_in_quote(value, &fill)
            }
        } else {
            self.fx_commission_booked(value, &fill)
        };
        let charge = total - booked_charge;
        self.balance -= charge;
        self.commissions_paid += charge;
        // The per-asset tally follows the same signed amount; a correction that changes the currency
        // takes the old amount back from the old currency.
        if let Some(p) = prior
            && let Some(asset) = p.asset
        {
            self.tally_commission(asset, -p.extra);
        }
        if let Some(asset) = event.commission_asset {
            self.tally_commission(asset, event.extra_commission);
        }
        self.commission_corrected.insert(
            trade_id.to_string(),
            CommissionBooked {
                extra: event.extra_commission,
                asset: event.commission_asset,
                charge: total,
            },
        );
        CommissionFold::Applied { charge }
    }

    /// [`Self::apply_commission_correction`]'s refusal of an adjustment of another venue: a routing fault,
    /// nothing moves. `#[cold]` and out of line, a fault transition like [`Self::refuse_foreign_venue`].
    #[cold]
    #[inline(never)]
    fn refuse_foreign_commission(&self, event: &CommissionCorrectionEvent) -> CommissionFold {
        tracing::error!(
            target: "vike_execution::account",
            adjustment_venue = %event.venue,
            account_venue = %self.venue,
            symbol = %event.symbol,
            trade_id = %event.trade_id,
            order_client_id = ?event.order_client_id,
            "REFUSED a commission adjustment of another venue: it was routed to the wrong account, so \
             NOTHING was booked. The router answers an engine of the event's own venue, so this is \
             a routing fault."
        );
        CommissionFold::ForeignVenue
    }

    /// Sole writer of position + realized PnL. `apply_fill` and `apply_liquidation` both call
    /// ONLY this for position/realized mutation (one compute_fill block, no drift); the engine puts what it
    /// leaves on the symbol's lot after ([`Self::put_position_on_lot`]).
    pub(super) fn fold(
        &mut self,
        key: PositionKey,
        side_sign: i32,
        qty: f64,
        px: f64,
        value: vike_model::ContractValue,
    ) {
        // Prior entry: `margin_mode`/`isolated_margin` are carried forward verbatim, so an
        // isolated position stays isolated across fills.
        //
        // ⚠ OPEN-FROM-FLAT takes the ASSET's ruling mode, not `PositionEntry::default()`: a bare
        // `unwrap_or_default()` books EVERY new position `Cross` (the type default), wrong at birth
        // on hyperliquid's isolated-only assets, and nothing corrects it — HL heals size through
        // `recon::diff`/`resolve`, which never reads `PositionStatusReport::margin_mode` and
        // synthesizes `Fill`s that re-enter HERE, and `Engine::apply_snapshot`'s
        // `ReconcileSnapshot::position_margin` overwrite has no hyperliquid producer. And it is
        // READ: the admitting gate's margin fold and `check_margin_call_priced`'s pool partition
        // key on `is_cross()`, and `vike_core`'s liquidation-price badge routes on it.
        //
        // COST: a fill into an EXISTING position (the steady state the p99 gate measures) is read
        // and rewritten whole through ONE probe of the map, or none when the last hashed lookup found
        // this key (`Self::position_hot`: the order's gate read, the fill before it); the index is kept
        // for the reads after the fill. The grid read happens only on the miss (a new key, inserted)
        // and short-circuits on an empty grid.
        let fill_value = |prior: &PositionEntry| {
            vike_model::compute_fill_value(
                prior.size,
                prior.average_price,
                side_sign,
                qty,
                px,
                value,
            )
        };
        let hot = self.position_hot.get();
        let at = if self.positions.get_index(hot).is_some_and(|(k, _)| *k == key) {
            Some(hot)
        } else {
            self.positions.get_index_of(&key)
        };
        let out = match at {
            Some(at) => {
                self.position_hot.set(at);
                let held = &mut self.positions[at];
                let out = fill_value(held);
                *held = PositionEntry {
                    size: out.new_size,
                    average_price: out.new_average_price,
                    margin_mode: held.margin_mode,
                    isolated_margin: held.isolated_margin,
                    lot: held.lot,
                };
                out
            }
            None => {
                let prior = PositionEntry {
                    margin_mode: self.default_margin_mode_of_key(key.0.symbol),
                    ..Default::default()
                };
                let out = fill_value(&prior);
                let (at, _) = self.positions.insert_full(
                    key,
                    PositionEntry {
                        size: out.new_size,
                        average_price: out.new_average_price,
                        margin_mode: prior.margin_mode,
                        isolated_margin: prior.isolated_margin,
                        lot: prior.lot,
                    },
                );
                self.position_hot.set(at);
                out
            }
        };
        if out.closing_qty > 0.0 {
            // a reduce / close / flip realized PnL on the closed portion; a COIN LEDGER books it in the
            // settle coin, the dollars at the exit divided by the exit price (`s·u·(1/e − 1/p)`, decision 0258)
            let pnl = if self.coin.is_some() {
                value.in_settle(out.realized_pnl, px)
            } else {
                out.realized_pnl
            };
            self.realized_pnl += pnl;
            self.closed_pnls.push(pnl);
        }
    }

    /// **The position at `key` put on `lot`** (the owner's ruling of 2026-12-22, `vike_model::held_on_lot`): a size
    /// within dust of a whole number of lots IS that many lots, so long 0.3 sold 0.1 on a 0.1 lot holds 0.2, not
    /// `0.19999999999999998`. The engine's one step after [`Self::fold`] booked a fill or a liquidation on a symbol it
    /// holds to a lot, which nothing between them reads; out of line, so a fold with no lot is the fold as it was (F0
    /// of 2026-12-22). The fold just found the key ([`Self::position_hot`]), so it finds it again with one compare.
    #[inline(never)]
    pub fn put_position_on_lot(&mut self, key: PositionKey, lot: f64) {
        let hot = self.position_hot.get();
        let at = if self.positions.get_index(hot).is_some_and(|(k, _)| *k == key) {
            Some(hot)
        } else {
            self.positions.get_index_of(&key)
        };
        let Some((_, held)) = at.and_then(|at| self.positions.get_index_mut(at)) else { return };
        // the lot read for this fill, kept on the row it published (`PositionEntry::lot`): a store, no find; before the
        // snap, which reads no `lot`, so it stores the register the snap's call loads (2 instructions a fill, not 4)
        held.lot = Some(lot);
        if let Some((size, average_price)) =
            vike_model::held_on_lot(held.size, held.average_price, lot)
        {
            held.size = size;
            held.average_price = average_price;
        }
    }

    /// **The lot `symbol`'s positions on this account's venue are held to**, stored on each (`PositionEntry::lot`), as the
    /// engine states it where it can change (`Engine::state_lot`: the assembly, a symbol joining, an admission's grid and
    /// the boot restore). Cold: never on the fold or a send.
    ///
    /// How often: once per lot statement, a few per boot and per admission; a walk of the positions, a handful.
    #[cold]
    #[inline(never)]
    pub fn note_lot(&mut self, symbol: vike_marketdata::Symbol, lot: Option<f64>) {
        let venue = self.venue;
        for ((key, _), held) in &mut self.positions {
            if key.symbol == symbol && key.venue == venue {
                held.lot = lot;
            }
        }
    }

    /// The fill's commission in the ledger's one currency. An INVERSE contract charges its commission in
    /// the settle coin: any commission asset that is not a dollar asset enters at the fill price. Everything
    /// else is the commission as the venue stated it.
    ///
    /// `pub` for the per-mount ledger (`vike-core`'s `dispatch_applied_fills`), which must book the
    /// SAME charge the account booked: a pure function of the fill and its contract value.
    #[inline]
    pub fn commission_in_quote(value: vike_model::ContractValue, fill: &FillEvent) -> f64 {
        // the kind test first, so a linear fill never reads the asset
        if value.kind == vike_model::NotionalKind::Inverse
            && !fill.commission_asset.is_some_and(vike_model::Asset::is_dollar)
        {
            value.in_quote(fill.commission, fill.last_price)
        } else {
            fill.commission
        }
    }

    /// The fill's commission in the money its contract SETTLES in ([`vike_model::ContractValue::in_settle`]):
    /// on an INVERSE contract the settle coin, so a commission stated in a dollar asset (the paper book's) is
    /// divided by the fill price and any other is the venue's coin as stated; on a linear contract the
    /// commission as stated, whatever its asset. A fill with no positive price keeps its figure as stated
    /// (`in_settle` would answer 0.0 there).
    ///
    /// The ONE coin-fee rule: a COIN LEDGER books its inverse commissions with it ([`Self::apply_fill`],
    /// [`Self::apply_commission_correction`]), and it is `pub` for the fill a STRATEGY hears (`vike-core`'s
    /// `dispatch_applied_fills`), whose own PnL fold, `vike_model::TradeFold::apply_value`, books an
    /// inverse contract's PnL in the settle coin and takes the commission in that same money (decision 0258), so
    /// the strategy and the ledger cannot disagree.
    #[inline]
    pub fn commission_in_settle(value: vike_model::ContractValue, fill: &FillEvent) -> f64 {
        if fill.commission_asset.is_some_and(vike_model::Asset::is_dollar) && fill.last_price > 0.0
        {
            value.in_settle(fill.commission, fill.last_price)
        } else {
            fill.commission
        }
    }

    /// Fold a periodic funding cashflow into the cash balance (signed: + received / - paid).
    pub fn apply_funding(&mut self, event: &FundingEvent) {
        self.note_valuation_write();
        if let Some(currency) = event.currency.filter(|c| c.is_long()) {
            long_asset_stated(self.venue, currency, "funding");
        }
        // ⚠ On a ledger that holds a FOREIGN-QUOTED symbol the amount converts by the currency the
        // event states (`FundingEvent::currency`): the account's books as stated, one the book holds a
        // rate for books times that rate, any other is left out. An event that states NO currency (every
        // producer today) is left out on a foreign-quoted symbol: its amount could be the account's,
        // the symbol's quote's or a third one's, and each reading is a different number (150x apart
        // for a JPY pair), so booking it at par is the guess this engine refuses to make. What is
        // left out is counted and said, the authoritative balance already holds it (reconcile
        // re-converges the rest).
        if self.fx.is_some() {
            match self.fx_stated(
                event.symbol,
                event.currency,
                event.amount,
                event.timestamp,
                "funding",
            ) {
                fx::AccountLedgerFxBooking::Plain => {}
                fx::AccountLedgerFxBooking::Converted(amount) => {
                    self.balance += amount;
                    self.funding_paid += amount;
                    return;
                }
                fx::AccountLedgerFxBooking::LeftOut => return,
            }
        }
        // On an INVERSE contract the amount is in the settle coin: a COIN LEDGER books it as stated
        // (decision 0258); any other ledger takes it at the event's mark when the venue stated one
        // (decision 0170, item 7).
        let amount = match event.mark_price {
            Some(mark) if self.coin.is_none() => {
                self.contract_value_of_key(event.symbol).in_quote(event.amount, mark)
            }
            _ => event.amount,
        };
        self.balance += amount;
        self.funding_paid += amount;
    }

    /// Set balance AUTHORITATIVELY from a venue AccountState event.
    /// Quote-asset selection: (1) the pair whose asset == `quote_asset`; (2) a single balance,
    /// only if it is a dollar label and so is `quote_asset` (any other lone asset is reported in
    /// `balances_by_asset` and adopts nothing); (3) the sum of all qty values (last resort). Sets
    /// `balance` absolutely (not +=) and flips `balance_mode` to Authoritative.
    pub fn apply_account_state(&mut self, event: &AccountState, quote_asset: vike_model::Asset) {
        self.apply_account_state_at(event, quote_asset, 0);
    }

    /// [`Self::apply_account_state`] reaching the engine at `now_ms` on its clock (`0`: none named), the moment a pass
    /// whose position read began later must have seen it ([`Self::note_paid_shortfall`]).
    pub fn apply_account_state_at(
        &mut self,
        event: &AccountState,
        quote_asset: vike_model::Asset,
        now_ms: i64,
    ) {
        self.note_valuation_write();
        let balances = &event.balances;
        if balances.is_empty() {
            return;
        }
        // Per-asset ledger first (additive, upsert): partial venue frames (e.g. Binance
        // outboundAccountPosition carries only changed assets) merge instead of wiping.
        // The scalar collapse below stays byte-identical to the oracle.
        for (asset, qty) in balances {
            self.balances_by_asset.insert(*asset, *qty);
        }
        // A coin row below the book's paid long is gone, whether or not this frame writes the cash (a withdrawal's lists
        // the coin alone).
        self.note_frame_shortfall(event, quote_asset, now_ms);
        // ⚠ AN INVERSE CONTRACT'S WALLET IS A COIN AMOUNT (deribit: BTC). A COIN LEDGER (decision 0258)
        // adopts the row labelled with its own quote asset: the frame the node builds from a reconcile
        // pass, whose bare figure is by definition the ledger's money (the venue's settle-coin cash). A row
        // NAMING a coin is a venue's own frame and only reported, as on any other inverse ledger, whose
        // money is dollars (decision 0170, item 7): the scalar balance, the mode and the baseline stay.
        if self.trades_inverse() {
            if self.coin.is_some()
                && let Some((_, qty)) = balances.iter().find(|(asset, _)| *asset == quote_asset)
            {
                self.balance = *qty;
                self.balance_mode = BalanceMode::Authoritative;
                self.anchor_venue_balance(event.timestamp);
            }
            return;
        }
        // ⚠ SO IS A LEDGER WITH A FOREIGN-QUOTED SYMBOL: its `balance` is in the account's currency
        // and its PnL was converted into it, so a venue frame in ANY other currency (an IBKR
        // `CashBalance` is the mounted contract's, a multi-currency wallet lists one per currency)
        // cannot be adopted, and the fallbacks below — "a lone balance, whatever it is" and "the sum of
        // all balances" — would write yen and dollars into one number. Only the balance whose asset
        // IS `quote_asset` is the ledger; with none in the frame, the frame is reported above and
        // `balance` stays as it was. That no-match branch is a MISCONFIGURATION made loud: either the
        // engine was never told its account currency (`Engine::set_account_currency`, which a
        // foreign-quoted admission requires) or the venue's frame does not name it, and in both the
        // ledger stops following the venue until somebody fixes it, so it says so at `error!`.
        if self.fx.is_some() {
            if let Some((_, qty)) = balances.iter().find(|(asset, _)| *asset == quote_asset) {
                self.balance = *qty;
                self.balance_mode = BalanceMode::Authoritative;
                self.anchor_venue_balance(event.timestamp);
            } else {
                self.fx_balance_frame_unmatched(quote_asset);
            }
            return;
        }
        // ⚠ A LONE balance is the ledger only when it is the ledger's MONEY: the quote asset itself, or
        // a dollar label against a dollar label (`USD` for `USDT`: dukascopy's one `USD` frame, a
        // `USDC`-margined wallet, both on an engine whose `quote_asset` is still the constructor's
        // `USDT` guess). Any other lone asset is another wallet entirely: binance's ACCOUNT_UPDATE
        // lists only the CHANGED assets, so a commission paid in BNB arrives as `[BNB]` alone, and writing
        // 0.5 BNB into `balance` made the ledger read half a dollar until the next USDT row. It is
        // REPORTED in `balances_by_asset` above and adopts nothing: no balance, no mode flip and no
        // cash-reconcile baseline move (the frame is not "a reseed"). Silent on purpose: this runs
        // per frame on the fold thread. The SUM fallback below is untouched (see its comment).
        if let [(asset, _)] = balances.as_slice()
            && *asset != quote_asset
            && !(asset.is_dollar() && quote_asset.is_dollar())
        {
            return;
        }
        self.balance =
            if let Some((_, qty)) = balances.iter().find(|(asset, _)| *asset == quote_asset) {
                *qty
            } else if balances.len() == 1 {
                // Here a lone balance can only be a dollar label read as the dollar ledger (the guard above).
                balances[0].1
            } else {
                // shortcut: the sum of several non-quote assets is still adopted (the frozen
                // `account_state_fallbacks` fixture pins USDC+DAI+BUSD); upgrade: refuse a sum that mixes
                // a non-dollar asset, once the owner rules on the frozen fixture.
                vike_math::summation::compensated_sum(balances.iter().map(|(_a, q)| *q)) // builtin sum()
            };
        self.balance_mode = BalanceMode::Authoritative;
        // Cash-reconcile baseline: each genuine venue balance push IS a reseed, so "realized since sync" restarts at
        // zero and the cost of the holdings it paid for is taken with it, by the frame's own stamp.
        self.anchor_venue_balance(event.timestamp);
    }

    /// **The commission [`Self::apply_liquidation`] books for `event`'s forced-close fee, in the ledger's money**: the
    /// fee as stated on a ledger with no foreign-quoted symbol; on one that holds any, by the currency the event states
    /// (`crates/vike-execution/src/account/fx.rs`'s `fx_stated_booking`): as stated, times that currency's rate, or
    /// `0.0` for an amount the ledger leaves out. The ONE rule: `apply_liquidation` books this number (the stated fee
    /// without the call, on a ledger with no foreign-quoted symbol) and hands it on in what it answers, which a
    /// mount's share of a live liquidation takes, and a restart's tail too, as its replay core's account answered; only
    /// an event of the tail no replay core stated, which has the journaled event alone
    /// (`crates/vike-core/src/runtime/cold/closed_trades.rs`'s `liquidation_of`), reads this. Pure: it books, counts
    /// and says nothing, and reads no position (a liquidation of a flat position books nothing at all).
    /// How often: once per venue liquidation of a journal's tail that no replay core stated, at a restart; never per
    /// fill or per bar.
    #[inline(never)]
    pub fn commission_of_liquidation(&self, event: &PositionLiquidated) -> f64 {
        self.fx_stated_booking(event.symbol, event.fee_currency, event.fee).booked(event.fee)
    }

    /// Forced close: realize PnL at the liq price, close min(ev.qty, held), deduct the liq commission.
    /// `event.qty` falsy (0.0) closes the WHOLE held size; qty is clamped so an over-reported frame
    /// can never flip the position. Idempotent on a flat position. Routes through `fold`.
    /// Answers what it booked ([`AppliedLiquidation`]: the clamped quantity and the fee as charged, the pair a mount's
    /// share takes for the event): a quantity of `0.0` for a position this ledger holds nothing of, `None` for
    /// another venue's event.
    pub fn apply_liquidation(&mut self, event: &PositionLiquidated) -> Option<AppliedLiquidation> {
        self.note_valuation_write();
        // Same allocation-free key construction as `apply_fill`: this account's own venue, once the event's
        // is its own, and the event's interned symbol and `Copy` side. Another venue's event finds no position
        // here, as it found none when the key held the event's word.
        let key: PositionKey =
            (InstrumentKey { venue: self.venue, symbol: event.symbol }, event.position_side);
        let held = if event.venue == self.venue { self.positions.get(&key) } else { None };
        let pos = match held {
            Some(p) if p.size != 0.0 => *p,
            _ => {
                // Nothing to liquidate here, and the venue's wallet moved: a position this book
                // does not hold (one a restart left held under `quarantine`).
                self.note_unfolded_cash();
                return (event.venue == self.venue).then(|| AppliedLiquidation {
                    symbol: event.symbol,
                    side: match event.position_side {
                        PositionSide::Long => 1,
                        PositionSide::Short => -1,
                        PositionSide::Both => 0,
                    },
                    qty: 0.0,
                    flat: true,
                    price: event.liquidation_price,
                    value: self.contract_value_of_key(event.symbol),
                    charge: 0.0,
                    timestamp: event.timestamp,
                });
            }
        };
        let close_side = vike_model::closing_side(pos.size); // close on the opposite side
        // `event.qty == 0.0` (NaN is not produced here) means the whole size.
        let close_quantity =
            if event.qty != 0.0 { event.qty.abs().min(pos.size.abs()) } else { pos.size.abs() };
        let value = self.contract_value_of_key(event.symbol);
        self.fold(key, close_side, close_quantity, event.liquidation_price, value);
        // ⚠ The forced-close fee converts by the currency the event states (`fee_currency`), for the
        // funding reason (see `apply_funding`): one that states none on a FOREIGN-QUOTED symbol is
        // not charged, counted and said. The position and its PnL above are converted either way.
        let charge = if self.fx.is_some() {
            // counted and said here (an amount left out, a stale rate); the rule runs once, and its own answer is
            // the number booked and handed on
            self.fx_stated(
                event.symbol,
                event.fee_currency,
                event.fee,
                event.timestamp,
                "liquidation fee",
            )
            .booked(event.fee)
        } else {
            event.fee
        };
        self.balance -= charge;
        // The forced-close fee is a commission like any other: `commissions_paid` (the figure the GUI, the summary
        // line and `resolved_own_pnl` read) and the per-asset tally take it with the SAME sign and
        // conversion `apply_fill` gives a trade commission. It used to reach `balance` alone, so every
        // liquidation under-stated `commissions_paid` and the drawdown latch's own-PnL by the commission.
        self.commissions_paid += charge;
        if let Some(currency) = event.fee_currency {
            self.tally_commission(currency, event.fee);
        }
        Some(AppliedLiquidation {
            symbol: event.symbol,
            side: -close_side,
            qty: close_quantity,
            flat: self.positions.get(&key).is_none_or(|p| p.size == 0.0),
            price: event.liquidation_price,
            value,
            charge,
            timestamp: event.timestamp,
        })
    }
}
