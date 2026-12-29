//! Valuation reads: unrealized PnL, equity, margin in use, net/gross notional, ledger value.

use super::{
    Account, BalanceMode, LINEAR_SCAN_ROWS, PositionEntry, PositionKey, PositionProbe,
    PositionProbeLookup,
};
use indexmap::IndexMap;
use std::hash::BuildHasherDefault;
use vike_marketdata::{Symbol, WordHash};
use vike_model::events::PositionSide;
use vike_model::{InstrumentKey, Venue};

impl Account {
    /// Mark-to-market PnL on the open position `key` names, at this account's own mark of its instrument. 0.0 if flat
    /// or no mark recorded yet. Same shape as compute_fill's realized line evaluated at the mark:
    /// `(mark - average_price) * size * unit` on a linear contract (sign rides in the signed size), and
    /// `(mark - average_price) / average_price * size * unit` on an inverse one, in the quote currency at the mark
    /// (`ContractValue::unrealized_pnl`). Allocation-free and intern-free: the form the `equity_all` fold and the
    /// margin sweep use; a caller holding text builds the key once (`InstrumentKey::new`).
    pub fn unrealized_of_key(&self, key: &PositionKey) -> f64 {
        let (instrument, _side) = key;
        match (self.positions.get(key), self.marks.get(instrument)) {
            (Some(p), Some(m)) => self.contract_value_of_key(instrument.symbol).unrealized_pnl(
                p.average_price,
                *m,
                p.size,
            ),
            _ => 0.0,
        }
    }

    /// Unrealized PnL for a position valued at an externally-supplied `px` (e.g. resolver output):
    /// `unrealized_of_key`'s `(px - average_price) * size * unit`, trusting an already-signed `size`,
    /// with the price and `size`/`average_price` as parameters so a caller holding the `PositionEntry`
    /// skips the re-lookup. Byte-identical to `unrealized_of_key` when `px` is the instrument's mark. By
    /// the INTERNED symbol (an account position's key): the value read by handle
    /// ([`Self::contract_value_of_key`]). No text is read; cold path only — no logging.
    #[inline]
    pub fn unrealized_at_key(&self, symbol: Symbol, size: f64, avg_px: f64, px: f64) -> f64 {
        self.contract_value_of_key(symbol).unrealized_pnl(avg_px, px, size)
    }

    /// Mode-aware total equity across ALL open positions (sparse full recompute, no cache).
    /// delta:         seed + balance + realized_pnl + Σ_open unrealized
    /// authoritative: [`Self::authoritative_equity`].
    ///
    /// A COIN LEDGER (decision 0258) values its coin at its mounted contract's mark in this account's slot
    /// ([`Self::coin_equity`]; no mark values the coin at nothing).
    pub fn equity_all(&self, seed: f64) -> f64 {
        // Neumaier (compensated_sum) in IndexMap insertion order — bit-parity of the fold AND the
        // algorithm.
        let unreal = vike_math::summation::compensated_sum(
            self.positions.keys().map(|k| self.unrealized_of_key(k)),
        );
        if let Some(rate) = self.coin_mark_rate() {
            return self.coin_equity(seed, unreal, rate);
        }
        if self.balance_mode == BalanceMode::Authoritative {
            return self
                .authoritative_equity(unreal, self.gone_pnl(|k, _| self.unrealized_of_key(k)));
        }
        super::delta_equity(seed, self.balance, self.realized_pnl, unreal)
    }

    /// **An `Authoritative` balance's equity**: balance + `unrealized` − `gone_pnl` ([`Self::gone_pnl`], at the
    /// caller's prices) + [`Self::realized_since_balance_sync`] + [`Self::paid_at_balance_sync`] (the venue balance is
    /// absolute, so the seed and the realized PnL it was set with are in it, and the holdings it paid for are not). The
    /// one expression [`Self::equity_all`] and `Engine::mode_equity` share; the hot one reaches it on a
    /// `std::hint::cold_path` branch (its doc says why).
    #[inline]
    pub fn authoritative_equity(&self, unrealized: f64, gone_pnl: f64) -> f64 {
        self.balance + unrealized - gone_pnl
            + self.realized_since_balance_sync()
            + self.paid_at_balance_sync
    }

    /// A COIN LEDGER's rate at this account's own mark of its mounted contract (`0.0` with no usable mark: an
    /// unpriced coin counts nothing), `None` for every other ledger: [`Self::equity_all`]'s rate.
    #[inline]
    pub fn coin_mark_rate(&self) -> Option<f64> {
        let key = self.coin_key()?;
        Some(self.mark_of(key).filter(|m| m.is_finite() && *m > 0.0).unwrap_or(0.0))
    }

    /// **The realized PnL an `Authoritative` balance does not hold yet**: `realized_pnl` since the
    /// balance was last set from, or rolled to, a venue figure. A close moves a position's PnL out of
    /// unrealized at the fill and nothing moves `balance` until the next wallet frame or reconcile
    /// pass, up to a minute later (on a venue with no pass, until the next start), while the margin
    /// sweep runs every 30 s: without this term a winning close reads as a loss of the whole gain and
    /// sells a healthy account, and a losing close leaves the gate admitting against money that is gone.
    ///
    /// It is the term `vike_execution::recon`'s `diff_balance` adds to get `expected`, so equity already
    /// reads what the next roll-forward writes, and that roll moves no bit of it: nothing is counted
    /// twice. Zero without an anchor: a restored account's balance is its snapshot's until the first
    /// pass adopts the venue's figure (`Self::restore`), because the anchor is not in a `Snapshot`.
    #[inline]
    pub fn realized_since_balance_sync(&self) -> f64 {
        self.realized_pnl_at_balance_sync.map_or(0.0, |at| self.realized_pnl - at)
    }

    /// **`balance` was just written from a VENUE figure stamped `as_of_ms`** (a wallet frame's own stamp; a frame a
    /// reconcile pass proposes, by its balance read; `0` unstamped): anchor what that figure holds, the realized PnL
    /// booked so far ([`Self::realized_since_balance_sync`] restarts at zero) and the cost of the holdings it paid for
    /// ([`Self::paid_at_balance_sync`], [`Self::paid_holdings_cost`] of the book as it stands), less what the fills it
    /// does not hold moved (`Account::recent_fills`): their commission stays off `balance`, their PnL in the realized PnL since
    /// and their cost out of what the figure paid. On a venue whose frames carry its own time
    /// (`vike_venues::balance_figure_stamped_by_venue`) a fill stamped after the figure is one it does not hold; on a
    /// paying venue without such frames the stamp is our clock's (a pass's), and a fill that reached the core at or
    /// after it may or may not be held, so it is counted the way that reads the LOWER equity (the module doc). An
    /// unstamped figure holds every fill folded so far. A ROLL of the local figure is not a venue figure (`vike_core`'s
    /// `apply_reconcile_balance`). Cold: once per venue figure.
    pub fn anchor_venue_balance(&mut self, as_of_ms: i64) {
        let order = match as_of_ms {
            0 => FigureOrder::All,
            at if vike_venues::balance_figure_stamped_by_venue(self.venue) => {
                FigureOrder::Stamp(at)
            }
            at => FigureOrder::Read { at, own: u64::MAX },
        };
        self.anchor_figure(order);
    }

    /// [`Self::anchor_venue_balance`] for a RECONCILE PASS's figure, the cash its balance read returned at `read_ms` on
    /// our clock (`0`: unknown, the figure holds every fill folded so far). A fill that reached the core before the
    /// read is in it, as is one the pass folded itself from the history it read first (a row from `own_from` on,
    /// [`Self::fills_noted`] before that fold); one that reached the core after the read began may or may not be, and is
    /// counted the way that reads the LOWER equity. The figure is the unified wallet's read, so a venue whose paid
    /// holdings wait for it counts them from here (`Account::holdings_unproven`). Cold: once per pass.
    pub fn anchor_pass_balance(&mut self, read_ms: i64, own_from: u64) {
        self.holdings_unproven = false;
        let order = match read_ms {
            0 => FigureOrder::All,
            at => FigureOrder::Read { at, own: own_from },
        };
        self.anchor_figure(order);
    }

    /// The anchor both venue figures share: `balance` holds the figure, and `order` says which of
    /// [`Self::recent_fills`] it holds and orders a fill that lands later ([`Self::figure_as_of_ms`]). A figure that
    /// would need a row the cap dropped takes the figure alone (its whole realized PnL anchored, nothing paid). Cold.
    fn anchor_figure(&mut self, order: FigureOrder) {
        self.note_valuation_write();
        if self.fills_dropped.is_some_and(|dropped| order.needs(dropped)) {
            self.realized_pnl_at_balance_sync = Some(self.realized_pnl);
            // The lower reading of what it paid: a short's proceeds (they raised the cash) in it, a long's cost not.
            self.paid_at_balance_sync = if self.holdings_unproven {
                0.0
            } else {
                self.net_notional_priced(|(k, _), p| {
                    (p.size < 0.0 && self.figure_rule_pays_whole(k.symbol, p))
                        .then_some(p.average_price)
                })
            };
            (self.figure_as_of_ms, self.figure_by_read) = (0, false);
            return;
        }
        let (mut charge, mut realized, mut paid) = (0.0, 0.0, 0.0);
        for f in &self.recent_fills {
            if !order.holds(f).unwrap_or(f.cash_moved() >= 0.0) {
                (charge, realized, paid) =
                    (charge + f.charge, realized + f.realized, paid + f.paid);
            }
        }
        self.balance -= charge;
        self.realized_pnl_at_balance_sync = Some(self.realized_pnl - realized);
        self.paid_at_balance_sync =
            if self.holdings_unproven { 0.0 } else { self.paid_holdings_cost() - paid };
        (self.figure_as_of_ms, self.figure_by_read) = match order {
            FigureOrder::All => (0, false),
            FigureOrder::Stamp(at) => (at, false),
            FigureOrder::Read { at, .. } => (at, true),
        };
    }

    /// **A reconcile pass ROLLS the local figure forward** to `expected` (`vike_execution::recon::diff_balance`'s: the
    /// figure plus the realized PnL since it, less what the holdings it pays whole cost more since): the realized
    /// anchor moves to the realized PnL and what the figure paid to [`Self::paid_holdings_cost`], so equity moves by no
    /// more than rounding and the next pass's `expected` not at all. A pass read the figure, so a venue whose paid
    /// holdings wait for one counts them from here. Not a venue figure: no stamp moves. Cold.
    pub fn roll_local_figure(&mut self, expected: f64) {
        self.note_valuation_write();
        self.holdings_unproven = false;
        self.balance = expected;
        self.realized_pnl_at_balance_sync = Some(self.realized_pnl);
        self.paid_at_balance_sync = self.paid_holdings_cost();
    }

    /// How many fills `Account::recent_fills` has taken so far: a pass reads it before it folds its own history, and
    /// names those rows by it ([`Self::anchor_pass_balance`]'s `own_from`).
    #[inline]
    pub fn fills_noted(&self) -> u64 {
        self.fills_noted
    }

    /// The money the venue figure holds, before a fold [`Self::keep_in_figure`] may find it already holds. Cold.
    pub fn figure_mark(&self) -> crate::account::FigureMark {
        let paid_book = self.paid_book_cost();
        crate::account::FigureMark {
            balance: self.balance,
            realized_pnl: self.realized_pnl,
            anchor: self.realized_pnl_at_balance_sync,
            paid_cost: paid_book - self.paid_gone_cost(),
            paid_book,
            paid_at_sync: self.paid_at_balance_sync,
        }
    }

    /// **The venue figure already holds what the folds since `mark` moved** (a fill stamped before the frame that
    /// landed ahead of it; a fill the first reconcile sync's figure was read after): they moved the position and the
    /// realized PnL, not the cash. `balance` goes back to the mark, the realized anchor moves with their PnL, and what
    /// the figure paid for ([`Self::paid_at_balance_sync`]) by what they moved [`Self::paid_holdings_cost`], so equity
    /// counts their commission and PnL once and their cost once. Each field is SET from the mark, so a second call with the
    /// same mark changes nothing. Cold.
    pub fn keep_in_figure(&mut self, mark: crate::account::FigureMark) {
        self.keep_part_in_figure(mark, 1.0);
    }

    /// [`Self::keep_in_figure`] for the share `part` (`0.0..=1.0`) of what the folds since `mark` moved: the rest stays
    /// as folded, one the figure does not hold. Cold.
    fn keep_part_in_figure(&mut self, mark: crate::account::FigureMark, part: f64) {
        self.note_valuation_write();
        self.balance = mark.balance - (1.0 - part) * (mark.balance - self.balance);
        if let Some(anchor) = mark.anchor {
            self.realized_pnl_at_balance_sync =
                Some(anchor + part * (self.realized_pnl - mark.realized_pnl));
        }
        let moved =
            if self.holdings_unproven { 0.0 } else { self.paid_holdings_cost() - mark.paid_cost };
        self.paid_at_balance_sync = mark.paid_at_sync + part * moved;
    }

    /// **A fold since `mark` no venue trade proves** (a reconcile confirm's position leg: a withdrawal, a deposit or a
    /// hand trade the book was told of only by the venue's position): the figure may hold what it moved or not, so it
    /// counts the way that reads the LOWER equity (a shrink of a long in the figure, its growth out of it), except the
    /// share `paid_part` the first sync's figure is known to have paid for (`Account::keep_part_in_figure`). An
    /// `Authoritative` book only: a `Delta` one has no figure. A fold that moved no paid holding of the BOOK (a
    /// perpetual's leg) is left as folded, as before the cost was counted; one whose cost a shortfall had taken out
    /// already (`Account::paid_shortfall`) moved one. Cold: an operator's confirm.
    pub fn keep_unproven_in_figure(&mut self, mark: crate::account::FigureMark, paid_part: f64) {
        if self.balance_mode != BalanceMode::Authoritative
            || self.paid_book_cost() == mark.paid_book
        {
            return;
        }
        let paid_moved = self.paid_holdings_cost() - mark.paid_cost;
        let cash_moved =
            (self.realized_pnl - mark.realized_pnl) - (mark.balance - self.balance) - paid_moved;
        let part = if cash_moved >= 0.0 { 1.0 } else { paid_part.clamp(0.0, 1.0) };
        if part > 0.0 {
            self.keep_part_in_figure(mark, part);
        }
    }

    /// A fill folded since `mark`, stamped `timestamp_ms` and folded at `folded_ms` on the engine's clock, that moved
    /// `symbol`'s `Both` position by `qty`: kept, so a figure that lands after it counts what it moved by what it holds of
    /// it ([`Self::anchor_venue_balance`], [`Self::note_frame_shortfall`]). Cold.
    pub(crate) fn note_recent_fill(
        &mut self,
        mark: &crate::account::FigureMark,
        timestamp_ms: i64,
        folded_ms: i64,
        (symbol, qty): (Symbol, f64),
    ) {
        if self.recent_fills.len() == crate::account::RECENT_FILLS_MAX
            && let Some(old) = self.recent_fills.pop_front()
        {
            let dropped = self.fills_dropped.get_or_insert(crate::account::DroppedFills {
                timestamp_ms: i64::MIN,
                folded_ms: i64::MIN,
            });
            dropped.timestamp_ms = dropped.timestamp_ms.max(old.timestamp_ms);
            dropped.folded_ms = dropped.folded_ms.max(old.folded_ms);
        }
        self.recent_fills.push_back(crate::account::RecentFill {
            seq: self.fills_noted,
            timestamp_ms,
            folded_ms,
            charge: mark.balance - self.balance,
            realized: self.realized_pnl - mark.realized_pnl,
            paid: self.paid_holdings_cost() - mark.paid_cost,
            symbol,
            qty,
        });
        self.fills_noted += 1;
    }

    /// What the venue figure has paid for the holdings since it was last anchored, as `vike_execution::recon`'s
    /// `diff_balance` takes it out of `expected`: nothing while this venue's paid holdings wait for a pass
    /// (`Account::holdings_unproven`). Cold: per pass.
    pub fn paid_since_balance_sync(&self) -> f64 {
        if self.holdings_unproven {
            return 0.0;
        }
        self.paid_holdings_cost() - self.paid_at_balance_sync
    }

    /// **What the venue's cash figure has PAID for the open holdings**: each holding the figure paid whole
    /// ([`Self::figure_pays_whole`]'s rule), its signed notional at its average price (a short's proceeds raise the cash,
    /// so it counts negative), less what the venue no longer holds of them (`Account::paid_shortfall`). `0.0` on a venue
    /// whose figure pays nothing, with no walk. Cold: [`Self::anchor_venue_balance`]'s, and a fold of a fill the figure
    /// already holds ([`Self::keep_in_figure`]).
    pub fn paid_holdings_cost(&self) -> f64 {
        self.paid_book_cost() - self.paid_gone_cost()
    }

    /// [`Self::paid_holdings_cost`] of the book as it stands, what the venue no longer holds of it included. Cold.
    fn paid_book_cost(&self) -> f64 {
        if vike_venues::balance_paid_holdings(self.venue) == vike_venues::BalancePaidHoldings::None
        {
            return 0.0;
        }
        self.net_notional_priced(|(k, _), p| {
            self.figure_rule_pays_whole(k.symbol, p).then_some(p.average_price)
        })
    }

    /// What of [`Self::paid_book_cost`] the venue no longer holds (`Account::paid_shortfall`): `0.0` with no shortfall,
    /// with no walk. Cold.
    fn paid_gone_cost(&self) -> f64 {
        if self.paid_shortfall.is_empty() {
            return 0.0;
        }
        self.paid_shortfall
            .iter()
            .filter_map(|s| self.gone_of(s))
            .map(|(symbol, p, gone)| {
                self.contract_value_of_key(symbol).signed_notional(gone, p.average_price)
            })
            .sum()
    }

    /// The paid long `s` is on and how much of it is gone: no more than the book holds, nothing of a long the figure
    /// does not pay whole. Cold.
    fn gone_of(&self, s: &crate::account::PaidShortfall) -> Option<(Symbol, &PositionEntry, f64)> {
        let key = (InstrumentKey { venue: self.venue, symbol: s.symbol }, PositionSide::Both);
        let p = self.positions.get(&key).filter(|p| p.size > 0.0)?;
        let gone = s.qty.min(p.size);
        (gone > 0.0 && self.figure_rule_pays_whole(s.symbol, p)).then_some((s.symbol, p, gone))
    }

    /// **What equity may not count of a gone holding's PnL**: its gain (the lower way: a loss counts until the
    /// confirm), or all of it, loss too, where a pass found the venue holds none of it (`PaidShortfall::holds_none`:
    /// the cash holds what it became). The gone part of each paid long, valued by `unrealized_of` (the caller's own prices for the
    /// whole position). `0.0` with no shortfall, with no walk. Cold: the `Authoritative` equity arm.
    pub fn gone_pnl(&self, unrealized_of: impl Fn(&PositionKey, &PositionEntry) -> f64) -> f64 {
        if self.paid_shortfall.is_empty() {
            return 0.0;
        }
        let pnl = |s: &crate::account::PaidShortfall| {
            let (symbol, p, gone) = self.gone_of(s)?;
            let key = (InstrumentKey { venue: self.venue, symbol }, PositionSide::Both);
            let part = unrealized_of(&key, p) * gone / p.size;
            Some(if s.holds_none { part } else { part.max(0.0) })
        };
        self.paid_shortfall.iter().filter_map(pnl).sum()
    }

    /// The share of `entry` on `symbol` the venue still holds (`1.0` but for a paid long with a shortfall): what the gate
    /// charges of a holding valued whole (`Engine::cross_margin_in_use`), since equity counts nothing of the rest. Cold.
    pub fn paid_kept_fraction(&self, symbol: Symbol, entry: &PositionEntry) -> f64 {
        let gone = self
            .paid_shortfall
            .iter()
            .find(|s| s.symbol == symbol)
            .and_then(|s| self.gone_of(s))
            .map_or(0.0, |(.., gone)| gone);
        if entry.size > 0.0 { 1.0 - gone / entry.size } else { 1.0 }
    }

    /// **A reconcile pass's position report finds a paid long BELOW the book** (`positions`: its rows, a symbol's
    /// summed; `unread`: the symbols it did not read, [`crate::recon::diff_scoped`]'s): the coin was withdrawn or sold
    /// by hand, or the option expired, and the book drops it only at an operator's confirm. Until then no figure may
    /// count the missing part as paid (`Account::paid_shortfall`, replaced here), and what the figure paid
    /// ([`Self::paid_at_balance_sync`]) moves with it, so `diff_balance` raises nothing for it. A long the report says
    /// the venue holds NONE of (no row, or only flat ones) is gone whole and counts its PnL at nothing
    /// (`crate::recon::venue_holds_none`, the premise on which `diff` raises it); one on an unread symbol with no row
    /// keeps what was found before. A
    /// gap a wallet frame found is never shrunk by a pass whose position read began (`started_ms`, our clock; `0`:
    /// unknown) no later than the frame landed, nor when either moment is unknown: that report is older than the frame
    /// (`PaidShortfall::frame_landed_ms`). Cold: once per pass.
    pub fn note_paid_shortfall(
        &mut self,
        started_ms: i64,
        positions: &[vike_model::PositionStatusReport],
        unread: &[String],
    ) {
        let before = self.paid_holdings_cost();
        let shortfall = self
            .positions
            .iter()
            .filter(|((k, side), p)| {
                *side == PositionSide::Both
                    && p.size > 0.0
                    && self.figure_rule_pays_whole(k.symbol, p)
            })
            .filter_map(|((k, side), p)| {
                let kept = self.paid_shortfall.iter().find(|s| s.symbol == k.symbol).copied();
                let holds_none =
                    crate::recon::venue_holds_none(positions, unread, k.symbol.as_str(), *side);
                let mut rows =
                    positions.iter().filter(|r| r.symbol == k.symbol).map(|r| r.qty).peekable();
                let q: f64 = match (holds_none, rows.peek()) {
                    (true, _) => 0.0,
                    (false, None) => return kept,
                    (false, Some(_)) => rows.sum(),
                };
                let read = crate::account::PaidShortfall {
                    symbol: k.symbol,
                    qty: p.size - q.max(0.0),
                    at: 0,
                    frame_landed_ms: None,
                    holds_none,
                };
                let newer_frame = |s: &crate::account::PaidShortfall| {
                    s.frame_landed_ms.is_some_and(|landed| landed == 0 || started_ms <= landed)
                };
                Some(kept.filter(|s| newer_frame(s) && s.qty >= read.qty).unwrap_or(read))
            })
            .filter(|s| s.qty > crate::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE)
            .collect();
        self.paid_shortfall = shortfall;
        self.move_paid_with_shortfall(before);
    }

    /// **A wallet frame lists the coin of a paid spot long** (binance, aster and bybit list each coin a trade or a
    /// transfer moved): what the book holds above it is gone, less what the fills stamped after the frame added (the
    /// book holds them, its coin row does not yet). A fill the frame holds and the book has not folded closes the gap
    /// when it lands ([`Self::shift_paid_shortfall`]). Only a symbol whose base coin the frame lists, against `quote`
    /// ([`Self::spot_base`]); what the figure paid moves with it, as at a pass. `landed_ms`: when the frame reached the
    /// engine, on our clock. Cold: a frame on a book holding a paid long or a shortfall.
    pub(crate) fn note_frame_shortfall(
        &mut self,
        event: &vike_model::events::AccountState,
        quote: vike_model::Asset,
        landed_ms: i64,
    ) {
        if vike_venues::balance_paid_holdings(self.venue) != vike_venues::BalancePaidHoldings::Spot
        {
            return;
        }
        let at = event.timestamp;
        let mut symbols: Vec<Symbol> = self
            .positions
            .iter()
            .filter(|((k, side), p)| {
                *side == PositionSide::Both
                    && p.size > 0.0
                    && self.figure_rule_pays_whole(k.symbol, p)
            })
            .map(|((k, _), _)| k.symbol)
            .collect();
        for s in &self.paid_shortfall {
            if !symbols.contains(&s.symbol) {
                symbols.push(s.symbol);
            }
        }
        if symbols.is_empty() {
            return;
        }
        let before = self.paid_holdings_cost();
        for symbol in symbols {
            let Some(base) = self.spot_base(symbol, quote) else { continue };
            let Some(&(_, coin)) = event.balances.iter().find(|(asset, _)| *asset == base) else {
                continue;
            };
            let key = (InstrumentKey { venue: self.venue, symbol }, PositionSide::Both);
            let size = self.positions.get(&key).map_or(0.0, |p| p.size.max(0.0));
            // The fills this frame does not hold, as its cash does not (`FigureOrder::Stamp`: a tie that landed first in it).
            let after: f64 = self
                .recent_fills
                .iter()
                .filter(|f| f.symbol == symbol && f.timestamp_ms > at)
                .map(|f| f.qty)
                .sum();
            self.set_paid_shortfall(crate::account::PaidShortfall {
                symbol,
                qty: size - coin.max(0.0) - after,
                at,
                frame_landed_ms: Some(landed_ms),
                holds_none: false,
            });
        }
        self.move_paid_with_shortfall(before);
    }

    /// A fill of `qty` on `symbol`, stamped `timestamp_ms`, just folded: one the frame its shortfall was read off holds
    /// (stamped before it; a tie as its cash takes it, `Account::apply_fill`: a sale held, a buy not) moved the book
    /// toward the venue's coin, so the gap moves with it. Cold: an `Authoritative` book's fill beside a shortfall.
    pub(crate) fn shift_paid_shortfall(&mut self, symbol: Symbol, timestamp_ms: i64, qty: f64) {
        let Some(s) = self.paid_shortfall.iter().find(|s| s.symbol == symbol).copied() else {
            return;
        };
        let held =
            timestamp_ms != 0 && (timestamp_ms < s.at || (timestamp_ms == s.at && qty < 0.0));
        if s.at != 0 && held {
            self.set_paid_shortfall(crate::account::PaidShortfall { qty: s.qty + qty, ..s });
        }
    }

    /// Write `s` over its symbol's shortfall, or drop it once nothing is missing either way.
    fn set_paid_shortfall(&mut self, s: crate::account::PaidShortfall) {
        self.paid_shortfall.retain(|old| old.symbol != s.symbol);
        if s.qty.abs() > crate::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE {
            self.paid_shortfall.push(s);
        }
    }

    /// What the figure paid moves by what the shortfall just took out of [`Self::paid_holdings_cost`] (`before`), so the
    /// equity it counts and `diff_balance`'s `expected` move together. Not while unproven: nothing is paid then.
    fn move_paid_with_shortfall(&mut self, before: f64) {
        if self.balance_mode == BalanceMode::Authoritative && !self.holdings_unproven {
            self.paid_at_balance_sync -= before - self.paid_holdings_cost();
        }
    }

    /// The base coin of the spot pair `symbol` against `quote` (`BTCUSDT` and `USDT`: `BTC`), read off its word once
    /// per pair and quote and kept (`Account::spot_bases`). Cold: a wallet frame.
    fn spot_base(&mut self, symbol: Symbol, quote: vike_model::Asset) -> Option<vike_model::Asset> {
        if let Some(&(.., base)) =
            self.spot_bases.iter().find(|(s, q, _)| *s == symbol && *q == quote)
        {
            return base;
        }
        let base = symbol
            .as_str()
            .strip_suffix(quote.word())
            .filter(|b| !b.is_empty())
            .and_then(vike_model::Asset::from_word);
        self.spot_bases.push((symbol, quote, base));
        base
    }

    /// **A confirmed leg brought `symbol`'s book to the venue's report** (`vike_core`'s `confirm_reconcile` and its spot
    /// shrink, its fill folded from row `from_seq` on): the gap before it (`gap_before`, [`Self::paid_shortfall_of`])
    /// closes by what the leg moved, never past nothing (`Account::paid_shortfall`): a frame newer than the held row
    /// that found more gone keeps the rest out. Each row the leg folded is no trade of the venue's: it moved the
    /// venue's coin by nothing, and a figure that does not hold it adds back no cost it took out (the lower way; a grow
    /// keeps its cost out). The caller marks the figure before the fold and keeps what it moved after this, so the part
    /// the shortfall took out is not taken out again. Cold.
    pub fn settle_confirmed_leg(&mut self, symbol: Symbol, from_seq: u64, gap_before: f64) {
        let mut moved = 0.0;
        for row in self.recent_fills.iter_mut().filter(|r| r.seq >= from_seq) {
            if row.symbol == symbol {
                moved += row.qty;
            }
            (row.qty, row.paid) = (0.0, row.paid.max(0.0));
        }
        // A leg toward the venue closes the gap, never past nothing; one away from it leaves the gap as it was.
        let qty = match (gap_before > 0.0, moved < 0.0) {
            (true, true) => (gap_before + moved).max(0.0),
            (false, false) => (gap_before + moved).min(0.0),
            _ => gap_before,
        };
        let rest = match self.paid_shortfall.iter().find(|s| s.symbol == symbol) {
            Some(s) => crate::account::PaidShortfall { qty, ..*s },
            None => crate::account::PaidShortfall {
                symbol,
                qty,
                at: 0,
                frame_landed_ms: None,
                holds_none: false,
            },
        };
        self.set_paid_shortfall(rest);
    }

    /// What `symbol`'s [`Self::settle_confirmed_leg`] reads before the leg folds: the venue's gap below the book
    /// (`0.0`: none). Cold.
    pub fn paid_shortfall_of(&self, symbol: Symbol) -> f64 {
        self.paid_shortfall.iter().find(|s| s.symbol == symbol).map_or(0.0, |s| s.qty)
    }

    /// **Whether this venue's cash figure paid the holding `entry` on `symbol` whole**, by its
    /// `vike_venues::balance_paid_holdings` arm: every holding of a securities account, a spot pair the book holds
    /// `Cash`, and a contract whose whole price the figure pays at the trade ([`Self::note_premium_paid`]). A holding
    /// quoted in a currency other than the account's is not: another currency's cash paid it. THE one rule of what the
    /// figure paid ([`Self::paid_holdings_cost`]) and of what the gate charges whole ([`Self::margin_is_whole_value`]),
    /// which charges it so only once the figure's meaning is proven (`Account::holdings_unproven`).
    #[inline]
    pub fn figure_pays_whole(&self, symbol: Symbol, entry: &PositionEntry) -> bool {
        !self.holdings_unproven && self.figure_rule_pays_whole(symbol, entry)
    }

    /// [`Self::figure_pays_whole`]'s rule alone, proven or not.
    #[inline]
    fn figure_rule_pays_whole(&self, symbol: Symbol, entry: &PositionEntry) -> bool {
        let paid = vike_venues::balance_paid_holdings(self.venue);
        paid != vike_venues::BalancePaidHoldings::None
            && (paid == vike_venues::BalancePaidHoldings::Every
                || entry.margin_mode == vike_model::MarginMode::Cash
                || self.premium_paid.contains(&symbol))
            && !self.is_foreign_quoted(symbol)
    }

    /// **Type `symbol`'s premium fact where it enters the engine** (`vike_venues::balance_pays_premium`): read off its
    /// name ONCE, here, never on a fill or an order. A no-op for every other symbol and for one already typed. Cold.
    pub fn note_premium_paid(&mut self, symbol: Symbol) {
        if vike_venues::balance_pays_premium(self.venue, symbol.as_str())
            && !self.premium_paid.contains(&symbol)
        {
            self.premium_paid.push(symbol);
        }
    }

    /// **Whether a holding's margin is its whole value on this book**: an `Authoritative` (non coin) book's equity
    /// values a holding its figure paid whole at the mark ([`Self::paid_at_balance_sync`]), so the gate charges a `Cash`
    /// holding and a long whose premium was paid whole at rate 1, or that value would back new orders as well
    /// (`Engine::cross_margin_in_use`). A short premium and a security's own margin stay the position's rate. Cold:
    /// per order and per publish.
    #[inline]
    pub fn margin_is_whole_value(&self, symbol: Symbol, entry: &PositionEntry) -> bool {
        self.balance_mode == BalanceMode::Authoritative
            && self.coin.is_none()
            && (entry.margin_mode == vike_model::MarginMode::Cash
                || (entry.size > 0.0 && self.premium_paid.contains(&symbol)))
            && self.figure_pays_whole(symbol, entry)
    }

    /// **A reconcile pass states the collateral rate of the holdings it read** (`positions`, its rows): each row
    /// replaces its symbol's rate (`vike_model::PositionStatusReport::collateral_rate`; a stated rate is clamped to
    /// 0..=1 and kept, 0 too, and one that is not finite, or a row that states none, makes the symbol unstated again),
    /// and a symbol the pass has no row for keeps the rate it had. A failed read is no pass, so it changes no rate. A
    /// rate that moves the cross pool the margin clock judges (unstated reads 0 there) is said once, at `warn`.
    ///
    /// How often: once per reconcile pass, from `vike_core`'s `reconcile_reports`. Cold.
    #[cold]
    #[inline(never)]
    pub fn note_collateral_rates(&mut self, positions: &[vike_model::PositionStatusReport]) {
        for row in positions {
            let rate = row.collateral_rate.filter(|r| r.is_finite()).map(|r| r.clamp(0.0, 1.0));
            let was = self.collateral_rate_stated(row.symbol);
            if rate == was {
                continue;
            }
            let (was, now) = (was.unwrap_or(0.0), rate.unwrap_or(0.0));
            if was != now {
                tracing::warn!(
                    venue = %self.venue.word(),
                    symbol = %row.symbol,
                    was,
                    rate = now,
                    "a held coin's collateral rate moved: the margin clock's cross pool counts that share of it"
                );
            }
            self.collateral_rates.retain(|(s, _)| *s != row.symbol);
            if let Some(rate) = rate {
                self.collateral_rates.push((row.symbol, rate));
            }
        }
    }

    /// The share of `symbol`'s holding the venue takes as collateral, as the last pass that read its row stated it
    /// (`Account::collateral_rates`); `0.0`, not collateral, when none did. Cold.
    pub fn collateral_rate_of(&self, symbol: Symbol) -> f64 {
        self.collateral_rate_stated(symbol).unwrap_or(0.0)
    }

    /// The rate the last pass that read `symbol`'s row stated, 0 included; `None` while no pass has stated one. Cold:
    /// per row of a pass and per holding of a margin-call sweep.
    fn collateral_rate_stated(&self, symbol: Symbol) -> Option<f64> {
        self.collateral_rates.iter().find(|(s, _)| *s == symbol).map(|&(_, r)| r)
    }

    /// **What the cross pool's equity leaves out of equity: the part of each `Cash` holding the venue does not pledge**,
    /// `value at price_of × the share the venue still holds × (1 − collateral rate)`, for each holding equity counts
    /// whole ([`Self::margin_is_whole_value`], [`Self::paid_kept_fraction`]: the gate's own test and share, in the
    /// gate's fold [`Self::margin_in_use_priced`]). The margin clock (`crate::check_margin_call_priced`) and the
    /// liquidation badge (`vike_core`'s `snapshot::build`) take it out; equity, the gate and sizing do not (the gate
    /// already charges the holding whole). `0.0` with no walk on a book whose equity values no holding whole (every
    /// `Delta` book: paper and a backtest keep the coin in the pool, bit for bit). Non-generic: one copy for both callers.
    ///
    /// `unstated_whole`: a holding no pass has stated a rate for counts whole. The caller sets it in a restart window
    /// on a venue whose pass states rates (`vike_core`'s `sweep_margin_call_engine`: the start still waits for its
    /// first reconcile pass, decision 0246, and `vike_venues::collateral_rate_stated_by_venue`), as before 2026-12-28,
    /// by the owner's word of that day («as you offer»). A kept rate (a pass stated it before the restart, 0 included,
    /// and the snapshot kept it) judges the holding all the same, so the window holds only a coin no pass has ever
    /// stated.
    ///
    /// How often: once per engine per margin-call pass (only on a core with a margin call armed), and once per engine
    /// per publish with the margin gate armed. Cold.
    #[cold]
    #[inline(never)]
    pub fn collateral_excluded_priced(
        &self,
        price_of: &dyn Fn(&PositionKey, &PositionEntry) -> Option<f64>,
        unstated_whole: bool,
    ) -> f64 {
        if self.balance_mode != BalanceMode::Authoritative
            || self.coin.is_some()
            || self.holdings_unproven
            || vike_venues::balance_paid_holdings(self.venue)
                == vike_venues::BalancePaidHoldings::None
        {
            return 0.0;
        }
        let unstated = if unstated_whole { 1.0 } else { 0.0 };
        self.margin_in_use_priced(price_of, |(k, _), p| {
            (p.margin_mode == vike_model::MarginMode::Cash
                && self.margin_is_whole_value(k.symbol, p))
            .then(|| {
                let rate = self.collateral_rate_stated(k.symbol).unwrap_or(unstated);
                self.paid_kept_fraction(k.symbol, p) * (1.0 - rate)
            })
        })
    }

    /// THE margin-in-use fold — one authority for the `Σ_open |size|·px·unit·rate` sum
    /// the pre-trade gate, combo lowering, published snapshot and liquidation watchdog share.
    /// Only the PRICE BASIS and the RATE POLICY differ per caller; the fold (multiplier, order)
    /// lives here.
    ///
    /// `price_of(key, entry)` supplies each open position's valuation price; `None` is the
    /// unpriceable skip (the position contributes 0, LEAN's skip). Live callers pass the resolver
    /// (`Engine::resolved_margin_in_use_by`) so margin-in-use shares equity's price
    /// basis; a caller valuing at the account's own marks passes
    /// `|(instrument, _side), _p| account.mark_of(*instrument)`.
    ///
    /// `rate_of(key, entry)` supplies each open position's per-unit margin rate, seeing the whole
    /// `(PositionKey, PositionEntry)` so a caller can price by per-position state (the liquidation
    /// law's pool partition prices only `Cross` positions into the shared pool; an
    /// `Isolated`/`Cash` position returns `None`):
    /// - `Some(rate)` → the position contributes `|size|·px·unit·rate` (an INVERSE contract: `|size|·unit·rate`);
    /// - `None` → the position is EXCLUDED (LEAN's unpriceable-group skip).
    ///
    /// A flat position (`size == 0`) contributes 0. Folds in the `positions` IndexMap insertion
    /// order — the naive `+=` accumulation and left-to-right `|size|·px·mult·rate` association
    /// are load-bearing for bit-parity; do NOT reorder. Cold / per-order path only: no logging,
    /// no allocation in the loop.
    pub fn margin_in_use_priced(
        &self,
        price_of: impl Fn(&PositionKey, &PositionEntry) -> Option<f64>,
        rate_of: impl Fn(&PositionKey, &PositionEntry) -> Option<f64>,
    ) -> f64 {
        self.sum_priced(price_of, |key, p, px| {
            // `None`: the caller declined to price this position
            let rate = rate_of(key, p)?;
            Some(self.contract_value_of_key(key.0.symbol).gross_notional(p.size, px) * rate)
        })
    }

    /// The fold [`Self::margin_in_use_priced`], [`Self::net_notional_priced`] and
    /// [`Self::gross_notional_priced`] share: every position in the `positions` IndexMap insertion
    /// order, a flat one (`size == 0`) skipped, then `price_of` (`None`: unpriceable, contributes
    /// 0, LEAN's skip), then `term` at that price (`None`: excluded), with a naive `+=`.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row. The margin fold runs on every publish
    /// (`snapshot::build`), and each caller held this loop inline before it was shared.
    #[inline(always)]
    fn sum_priced(
        &self,
        price_of: impl Fn(&PositionKey, &PositionEntry) -> Option<f64>,
        term: impl Fn(&PositionKey, &PositionEntry, f64) -> Option<f64>,
    ) -> f64 {
        let mut sum = 0.0;
        for (key, p) in self.positions.iter() {
            if p.size == 0.0 {
                continue;
            }
            let Some(px) = price_of(key, p) else {
                continue;
            };
            let Some(t) = term(key, p, px) else {
                continue;
            };
            sum += t;
        }
        sum
    }

    /// The position `(venue, symbol, position_side)` holds, `None` for none. The venue is the caller's typed one (an
    /// engine's own), so no read compares the venue's text. Up to `LINEAR_SCAN_ROWS` rows (every single-symbol engine)
    /// it scans them comparing the symbol's text, so a per-bar read interns nothing; past that, the interned and hashed
    /// lookup. Keys are unique, so both find the same entry.
    pub fn position_entry(
        &self,
        venue: Venue,
        symbol: &str,
        position_side: PositionSide,
    ) -> Option<&PositionEntry> {
        if self.positions.len() <= LINEAR_SCAN_ROWS {
            return self
                .positions
                .iter()
                .find(|((k, side), _)| {
                    *side == position_side && k.symbol.as_str() == symbol && k.venue == venue
                })
                .map(|(_, p)| p);
        }
        self.positions.get(&(InstrumentKey { venue, symbol: Symbol::from(symbol) }, position_side))
    }

    /// [`Self::position_entry`] by the typed key (an order's symbol, typed where its text entered, on its engine's
    /// venue): up to `LINEAR_SCAN_ROWS` rows the scan compares keys (the symbol's handle, then the venue's byte), past
    /// that the probe (`PositionProbeLookup::probe`): the index the last hashed lookup found when it holds this key
    /// (`Account::position_hot`), else the hash. No text is read or interned; the same entry.
    #[inline]
    pub fn position_entry_key(
        &self,
        key: InstrumentKey,
        position_side: PositionSide,
    ) -> Option<&PositionEntry> {
        if self.positions.len() <= LINEAR_SCAN_ROWS {
            return self
                .positions
                .iter()
                .find(|((k, side), _)| {
                    *side == position_side && k.symbol == key.symbol && k.venue == key.venue
                })
                .map(|(_, p)| p);
        }
        let key = PositionProbe((key, position_side));
        <IndexMap<PositionKey, PositionEntry, BuildHasherDefault<WordHash>> as PositionProbeLookup>::probe(
            self,
            &key,
        )
    }

    /// The index and entry of `key` in [`Self::positions`]: at [`Account::position_hot`] when it holds `key` (a fill's
    /// fold leaves its key there, so the fill's valuation right after hashes nothing), else by the hash. Its one caller
    /// is that valuation (`Engine::fill_unrealized_moved`), whose own `get_full` went out of line in two calls, +15
    /// instr a fill (F0 2026-12-22: folio-core 100 symbols +21 instr a bar, -371 reading the kept index).
    #[inline]
    pub(crate) fn position_indexed(&self, key: &PositionKey) -> Option<(usize, &PositionEntry)> {
        let hot = self.position_hot.get();
        if let Some((held, entry)) = self.positions.get_index(hot)
            && held == key
        {
            return Some((hot, entry));
        }
        self.positions.get_full(key).map(|(at, _, entry)| (at, entry))
    }

    /// Signed NET position size for `symbol` on this account — Σ of each side's folded size (a
    /// hedge-mode LONG+SHORT pair nets, a one-way `BOTH` leg stands alone). Pure position read, no
    /// price; 0.0 for a symbol the account holds nothing in. Cold path only.
    pub fn net_qty(&self, symbol: &str) -> f64 {
        let mut net = 0.0;
        for ((k, _side), p) in self.positions.iter() {
            if k.symbol.as_str() == symbol {
                net += p.size;
            }
        }
        net
    }

    /// SIGNED net notional across every open position (long +, short −), priced by the caller's
    /// `price_of`. The exposure twin of [`Self::margin_in_use_priced`]: same iteration order,
    /// flat-skip, unpriceable-skip and multiplier fold, with the signed term `size · px ·
    /// multiplier` and no rate. Naive `+=` fold (Rust-native, no bit-parity oracle). Cold /
    /// per-order path only.
    pub fn net_notional_priced(
        &self,
        price_of: impl Fn(&PositionKey, &PositionEntry) -> Option<f64>,
    ) -> f64 {
        self.sum_priced(price_of, |key, p, px| {
            Some(self.contract_value_of_key(key.0.symbol).signed_notional(p.size, px))
        })
    }

    /// GROSS notional across every open position — Σ `|size| · px · multiplier`, never netting a
    /// long against a short (a hedged pair sums to its two legs' notionals, not zero). The gross
    /// twin of [`Self::net_notional_priced`]; identical skips and fold. Cold / per-order path only.
    pub fn gross_notional_priced(
        &self,
        price_of: impl Fn(&PositionKey, &PositionEntry) -> Option<f64>,
    ) -> f64 {
        self.sum_priced(price_of, |key, p, px| {
            Some(self.contract_value_of_key(key.0.symbol).gross_notional(p.size, px))
        })
    }
}

/// **Which of `Account::recent_fills` a venue figure holds** (`Account::anchor_venue_balance`).
#[derive(Debug, Clone, Copy)]
enum FigureOrder {
    /// Every fill folded so far: an unstamped figure.
    All,
    /// The venue stamped the figure: a fill it stamped after the figure is not in it; one stamped before it, tied with
    /// it or not at all is (the module doc's tie).
    Stamp(i64),
    /// Our clock stamped the figure at `at` (a pass's balance read): a fill that reached the core before it is in it, as
    /// is a row from `own` on (the pass's own fills, read before its figure); any other may or may not be.
    Read { at: i64, own: u64 },
}

impl FigureOrder {
    /// Whether the figure holds `f`; `None`: it cannot tell.
    fn holds(self, f: &crate::account::RecentFill) -> Option<bool> {
        match self {
            Self::All => Some(true),
            Self::Stamp(at) => Some(f.timestamp_ms <= at),
            Self::Read { at, own } => (f.seq >= own || f.folded_ms < at).then_some(true),
        }
    }

    /// Whether a row the cap dropped could be one this figure does not hold.
    fn needs(self, dropped: crate::account::DroppedFills) -> bool {
        match self {
            Self::All => false,
            Self::Stamp(at) => dropped.timestamp_ms > at,
            Self::Read { at, .. } => dropped.folded_ms >= at,
        }
    }
}
