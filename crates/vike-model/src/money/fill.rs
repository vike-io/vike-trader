//! The ONE cost-basis primitive: how a fill transitions a position.
//!
//! Exact port of `core/fill.py` (origin/main). `compute_fill` is pure — it computes the
//! open / add / reduce / close / flip transition and returns a [`FillOutcome`]. Callers keep
//! their own cash / commission / trade-record bookkeeping and only delegate this shared math, so the
//! backtest engines and the live read-model can never drift.
//!
//! PARITY: the branch math and every arithmetic expression mirror the Python source in the same
//! order (bit-identical f64 gate — see fixtures/r0/compute_fill.json). Do NOT reorder operations,
//! introduce `mul_add`, or "simplify" expressions.

use serde::{Deserialize, Serialize};

const EPS: f64 = 1e-12;

/// `kind` of a position transition. Serialized as the Python strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FillKind {
    Open,
    Add,
    Reduce,
    Flip,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FillOutcome {
    pub kind: FillKind,
    /// position size after the fill
    pub new_size: f64,
    /// average price after the fill
    pub new_average_price: f64,
    /// units of the prior position retired (0 for open/add)
    pub closing_qty: f64,
    /// avg price BEFORE the fill (for the closed portion's trade record; 0 for open/add)
    pub entry_average_price: f64,
    /// gross price PnL on closing_qty (signed; 0 for open/add)
    pub realized_pnl: f64,
    /// closing_qty / abs(prior_size) — for entry-fee apportionment (0 for open/add)
    pub portion: f64,
    /// qty opened on the opposite side after a flip (0 otherwise)
    pub leftover: f64,
}

impl FillOutcome {
    /// **The position after the fill, on its `lot`** (the owner's ruling of 2026-12-22): a new size within dust of a
    /// whole number of lots IS that number of lots ([`crate::position_on_lot`]), so a book holds 0.2 where the raw sum
    /// left `0.19999999999999998` (long 0.3, 0.1 sold, on a 0.1 lot). A size truly off the lot, and any size with no
    /// lot, stays. A size within dust of NO lot is flat, as [`compute_fill`]'s close leaves a position: size `+0.0`,
    /// no average, and a reduce or a flip that left only that dust a close. Answers whether it moved the size.
    ///
    /// The transition's own numbers are [`compute_fill`]'s, untouched (`fixtures/r0/compute_fill.json` freezes them):
    /// the snap is applied AFTER it, by every fold that books a fill into a position.
    #[inline]
    pub fn on_lot(&mut self, lot: Option<f64>) -> bool {
        // no lot: one test of the tag, the size not read
        let Some(lot) = lot else {
            return false;
        };
        let Some((size, average)) = held_on_lot(self.new_size, self.new_average_price, lot) else {
            return false;
        };
        if size == 0.0 && self.closing_qty > 0.0 {
            self.kind = FillKind::Close;
            self.leftover = 0.0;
        }
        self.new_size = size;
        self.new_average_price = average;
        true
    }
}

/// **A held position of `size` at `average_price` put on its `lot`** ([`FillOutcome::on_lot`]'s law, for a book that
/// folded the fill as it was and puts what it holds on the lot after): the size on the lot and its average, flat with
/// no average for a size within dust of no lot, or `None` when the size is already on it or truly off it.
/// `inline(always)`: the account's and the mount's book each ask it once a fill, and under `#[inline]` a build's unit
/// merge left them one copy to call (F0 2026-12-25, `sampled-core 100000 rules`: 59 instructions a call, +1.37
/// instr/bar; -0.06 with the mark).
#[inline(always)]
pub fn held_on_lot(size: f64, average_price: f64, lot: f64) -> Option<(f64, f64)> {
    let on = crate::position_on_lot(size, Some(lot));
    if on == size {
        return None;
    }
    Some(if on == 0.0 { (0.0, 0.0) } else { (on, average_price) })
}

/// Compute the position transition for a fill of `qty` at `price` on `side` (+1/-1).
pub fn compute_fill(
    prior_size: f64,
    prior_avg_px: f64,
    side: i32,
    qty: f64,
    price: f64,
    multiplier: f64,
) -> FillOutcome {
    let delta = side as f64 * qty;
    // open from flat; EXACT-zero check, matching the engines' `== 0` — a closed position is
    // hard-set to 0.0, never an epsilon residue. Do NOT change to abs()<EPS (parity).
    if prior_size == 0.0 {
        return FillOutcome {
            kind: FillKind::Open,
            new_size: delta,
            new_average_price: price,
            closing_qty: 0.0,
            entry_average_price: 0.0,
            realized_pnl: 0.0,
            portion: 0.0,
            leftover: 0.0,
        };
    }
    if (prior_size > 0.0) == (delta > 0.0) {
        // add in the same direction
        let new_size = prior_size + delta;
        let new_average = (prior_avg_px * prior_size.abs() + price * delta.abs()) / new_size.abs();
        return FillOutcome {
            kind: FillKind::Add,
            new_size,
            new_average_price: new_average,
            closing_qty: 0.0,
            entry_average_price: 0.0,
            realized_pnl: 0.0,
            portion: 0.0,
            leftover: 0.0,
        };
    }
    // opposite direction: reduce / fully close / close-and-flip
    let sign = if prior_size > 0.0 { 1.0 } else { -1.0 };
    let closing = delta.abs().min(prior_size.abs());
    let portion = closing / prior_size.abs();
    let realized = (price - prior_avg_px) * (sign * closing) * multiplier; // signed -> shorts ok
    let remaining = prior_size.abs() - closing;
    if remaining > EPS {
        // partial reduce: remainder keeps cost basis
        return FillOutcome {
            kind: FillKind::Reduce,
            new_size: sign * remaining,
            new_average_price: prior_avg_px,
            closing_qty: closing,
            entry_average_price: prior_avg_px,
            realized_pnl: realized,
            portion,
            leftover: 0.0,
        };
    }
    let leftover = delta.abs() - closing;
    if leftover > EPS {
        // crossed zero -> open opposite at fill price
        let new_size = (if delta > 0.0 { 1.0 } else { -1.0 }) * leftover;
        return FillOutcome {
            kind: FillKind::Flip,
            new_size,
            new_average_price: price,
            closing_qty: closing,
            entry_average_price: prior_avg_px,
            realized_pnl: realized,
            portion,
            leftover,
        };
    }
    FillOutcome {
        kind: FillKind::Close,
        new_size: 0.0,
        new_average_price: 0.0,
        closing_qty: closing,
        entry_average_price: prior_avg_px,
        realized_pnl: realized,
        portion,
        leftover: 0.0,
    } // flat
}

/// [`compute_fill`] for a contract with a KIND: the transition `Account` folds a fill through.
///
/// `Linear` is [`compute_fill`] with `value.per_unit` as the multiplier, bit for bit (the frozen
/// `fixtures/r0/` bytes pin it). `Inverse` keeps every structural field (kind, sizes, closing
/// quantity, portion, leftover) and changes two numbers: an ADD averages the entry HARMONICALLY,
/// `Σ|q| / Σ(|q|/p)` (a coin-margined position's cost basis is its coin outlay, so the price that
/// averages is the reciprocal one), and the realized PnL of the closed portion is
/// `(p − e)/e · s · u`, in the quote currency at the exit price (the coin PnL `s·u·(1/e − 1/p)`
/// times `p`). A non-positive entry or fill price has no reciprocal: the arithmetic average and the
/// linear-shaped number stand, never a NaN into the ledger.
pub fn compute_fill_value(
    prior_size: f64,
    prior_avg_px: f64,
    side: i32,
    qty: f64,
    price: f64,
    value: crate::money::contract_value::ContractValue,
) -> FillOutcome {
    use crate::money::contract_value::NotionalKind;
    match value.kind {
        NotionalKind::Linear => {
            compute_fill(prior_size, prior_avg_px, side, qty, price, value.per_unit)
        }
        NotionalKind::Inverse => {
            let mut out = compute_fill(prior_size, prior_avg_px, side, qty, price, 1.0);
            match out.kind {
                FillKind::Open => {}
                FillKind::Add => {
                    // The one averaging law; with no reciprocal price it is the arithmetic
                    // average `compute_fill` already booked, bit for bit.
                    let (held, added) = (prior_size.abs(), (side as f64 * qty).abs());
                    out.new_average_price = value.average_price(held, prior_avg_px, added, price);
                }
                FillKind::Reduce | FillKind::Flip | FillKind::Close => {
                    if prior_avg_px > 0.0 {
                        // `out.realized_pnl` is `(p − e)·s` here (unit 1.0 above).
                        out.realized_pnl = out.realized_pnl / prior_avg_px * value.per_unit;
                    }
                }
            }
            out
        }
    }
}

/// The closed-portion round-trip a reduce / close / flip fill produces — everything a caller
/// needs to build a full `Trade` EXCEPT the site-specific `symbol` and `mae`/`mfe` fields (the
/// simulator measures them over the run's bars after it, by the shared law `vike_analytics::excursions::mae_mfe`;
/// the core-based backtest and the vector path leave them `0.0`).
///
/// PARITY: field-for-field the same values the three fold sites used to compute inline
/// (`OrderBrokerSimulator::apply_fill`, `fast_portfolio_backtest`, `reconstruct_trades`). `is_long` is the
/// direction of the position being CLOSED — the pre-fill sign, exactly the value every site read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TradeFoldClose {
    pub entry_price: f64,
    pub exit_price: f64,
    pub size: f64,
    pub pnl: f64,
    pub commissions: f64,
    pub entry_timestamp: i64,
    pub exit_timestamp: i64,
    pub is_long: bool,
}

/// The result of folding one fill: its [`FillKind`] plus, on reduce/close/flip, the closed
/// round-trip. `Open`/`Add` carry `closed == None`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TradeFoldStep {
    pub kind: FillKind,
    pub closed: Option<TradeFoldClose>,
}

/// The ONE trade round-trip reconstruction: the running position state (`size`/`average_price`/
/// `entry_commission`/`entry_timestamp`) that folds a chronological fill stream into closed [`TradeFoldClose`]s
/// with entry/exit commission apportionment. Extracted so `OrderBrokerSimulator::apply_fill`, the vector kernel
/// `fast_portfolio_backtest`, and `reconstruct_trades` share ONE implementation and can never
/// drift.
///
/// PARITY: this is a LITERAL move of the arithmetic those three sites carried — the naive `+=`
/// entry-fee accumulation, the `entry_commission * portion` / `fee * (closing_qty / qty)` commission split, and
/// the flip leftover-fee + `entry_timestamp` reset — in the same order (bit-identical f64 gate: r1
/// fixtures, `engine_kernel_parity`). Do NOT reorder additions or "simplify" any expression.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TradeFold {
    /// signed position size (0 == flat)
    pub size: f64,
    /// average entry price of the open position
    pub average_price: f64,
    /// accumulated entry-side commission for the currently-open position (apportioned out on close)
    pub entry_commission: f64,
    /// fill timestamp of the opening order (epoch ms)
    pub entry_timestamp: i64,
}

impl TradeFold {
    /// Fold one fill of `qty` at `price` on `side` (+1/-1) with signed `fee`, timestamp `ts`, and
    /// contract `multiplier`. Mutates the running state and returns the [`TradeFoldStep`] (a closed
    /// round-trip on reduce/close/flip; nothing on open/add).
    pub fn apply(
        &mut self,
        side: i32,
        qty: f64,
        price: f64,
        commission: f64,
        ts: i64,
        multiplier: f64,
    ) -> TradeFoldStep {
        let value = crate::money::contract_value::ContractValue::linear(multiplier);
        self.apply_value(side, qty, price, commission, ts, value)
    }

    /// [`Self::apply`] for a contract with a KIND (decision 0170): the transition is
    /// [`compute_fill_value`]'s (an inverse add averages harmonically), and a closed round trip's PnL
    /// is booked in the money the contract SETTLES in, `ContractValue::in_settle` at the exit price:
    /// coins on an inverse contract, the law `vike_execution::Account` books a coin ledger by (decision
    /// 0258), so a fill folded here and there books the same coin. `fee` is taken as given, in that
    /// same money.
    ///
    /// LINEAR is [`Self::apply`] bit for bit: `compute_fill_value`'s linear arm is [`compute_fill`]
    /// and `in_settle` returns a linear amount unchanged.
    pub fn apply_value(
        &mut self,
        side: i32,
        qty: f64,
        price: f64,
        commission: f64,
        ts: i64,
        value: crate::money::contract_value::ContractValue,
    ) -> TradeFoldStep {
        self.fold_value::<false>(side, qty, price, commission, ts, value, 0.0).0
    }

    /// [`Self::apply_value`] with the position held on `lot` ([`FillOutcome::on_lot`], applied after the transition,
    /// before the state moves, so a reduce that leaves only dust closes), and whether the lot moved its size (the
    /// simulator's equity log says it, so its rebuild folds the fill on the same lot). Its own entry, out of line: a
    /// fold with no lot takes [`Self::apply_value`], which carries none of the snap (inlined, its call cost every fill
    /// a stack frame, lot or none: F0 of 2026-12-22).
    #[inline(never)]
    pub fn apply_value_on_lot(
        &mut self,
        side: i32,
        qty: f64,
        price: f64,
        commission: f64,
        ts: i64,
        value: crate::money::contract_value::ContractValue,
        lot: f64,
    ) -> (TradeFoldStep, bool) {
        self.fold_value::<true>(side, qty, price, commission, ts, value, lot)
    }

    /// The fold [`Self::apply_value`] (`ON_LOT` false, `lot` unread) and [`Self::apply_value_on_lot`] share: one body,
    /// an instance each, so the fold with no lot is the fold as it was.
    #[inline]
    fn fold_value<const ON_LOT: bool>(
        &mut self,
        side: i32,
        qty: f64,
        price: f64,
        commission: f64,
        ts: i64,
        value: crate::money::contract_value::ContractValue,
        lot: f64,
    ) -> (TradeFoldStep, bool) {
        let mut out = compute_fill_value(self.size, self.average_price, side, qty, price, value);
        let on_lot = ON_LOT && out.on_lot(Some(lot));
        out.realized_pnl = value.in_settle(out.realized_pnl, price);
        // `delta` mirrors the fold sites' names; only its zero-check gates the exit commission split.
        let delta = side as f64 * qty;
        match out.kind {
            FillKind::Open => {
                self.size = out.new_size;
                self.average_price = out.new_average_price;
                self.entry_commission = commission;
                self.entry_timestamp = ts;
                (TradeFoldStep { kind: out.kind, closed: None }, on_lot)
            }
            FillKind::Add => {
                self.size = out.new_size;
                self.average_price = out.new_average_price;
                self.entry_commission += commission;
                (TradeFoldStep { kind: out.kind, closed: None }, on_lot)
            }
            kind => {
                // reduce / close / flip — the shared commission apportionment.
                let entry_commission_portion = self.entry_commission * out.portion;
                let exit_commission_portion =
                    if delta != 0.0 { commission * (out.closing_qty / qty) } else { 0.0 };
                // The direction of the position being CLOSED — `self.size` still holds the
                // pre-fill sign (updated below), exactly the value the sites read.
                let closed = TradeFoldClose {
                    entry_price: out.entry_average_price,
                    exit_price: price,
                    size: out.closing_qty,
                    pnl: out.realized_pnl,
                    commissions: entry_commission_portion + exit_commission_portion,
                    entry_timestamp: self.entry_timestamp,
                    exit_timestamp: ts,
                    is_long: self.size > 0.0,
                };
                self.size = out.new_size;
                self.average_price = out.new_average_price;
                match kind {
                    FillKind::Reduce => self.entry_commission -= entry_commission_portion,
                    FillKind::Flip => {
                        self.entry_commission = commission * (out.leftover / qty);
                        self.entry_timestamp = ts;
                    }
                    _ => {
                        // close -> flat
                        self.entry_commission = 0.0;
                        self.entry_timestamp = 0;
                    }
                }
                (TradeFoldStep { kind, closed: Some(closed) }, on_lot)
            }
        }
    }
}

#[cfg(test)]
mod tradefold_tests {
    use super::*;

    const M: f64 = 1.0;

    /// Baseline capture of the shared fold over a representative round-trip sequence:
    /// open -> add -> partial-close (reduce) -> full close -> open -> flip, all with commissions.
    /// Every asserted value is pinned with the SAME f64 arithmetic the three fold sites carried,
    /// so this test freezes the extracted behavior bit-for-bit. Any drift in `TradeFold::apply`
    /// (reordered adds, changed commission split, changed average_price) fails here.
    #[test]
    fn open_add_reduce_close_open_flip_capture() {
        let mut f = TradeFold::default();

        // 1) OPEN: buy 2 @ 100, commission 0.4, ts 1.
        let s = f.apply(1, 2.0, 100.0, 0.4, 1, M);
        assert_eq!(s.kind, FillKind::Open);
        assert!(s.closed.is_none());
        assert_eq!(
            (f.size, f.average_price, f.entry_commission, f.entry_timestamp),
            (2.0, 100.0, 0.4, 1)
        );

        // 2) ADD: buy 1 @ 130, commission 0.3, ts 2. avg = (100*2 + 130*1) / 3.
        let s = f.apply(1, 1.0, 130.0, 0.3, 2, M);
        assert_eq!(s.kind, FillKind::Add);
        assert!(s.closed.is_none());
        let ef_after_add = 0.4_f64 + 0.3; // naive fold — pinned
        assert_eq!(f.size, 3.0);
        assert_eq!(f.average_price, (100.0 * 2.0 + 130.0 * 1.0) / 3.0);
        assert_eq!(f.entry_commission, ef_after_add);
        assert_eq!(f.entry_timestamp, 1);
        let average3 = f.average_price;

        // 3) REDUCE: sell 1 @ 150, commission 0.2, ts 3. Closes 1 of 3; remainder keeps basis.
        let s = f.apply(-1, 1.0, 150.0, 0.2, 3, M);
        assert_eq!(s.kind, FillKind::Reduce);
        let c = s.closed.expect("reduce yields a closed trade");
        let portion = 1.0_f64 / 3.0;
        let efp = ef_after_add * portion;
        let exfp = 0.2_f64 * (1.0 / 1.0);
        assert_eq!(c.entry_price, average3);
        assert_eq!(c.exit_price, 150.0);
        assert_eq!(c.size, 1.0);
        assert_eq!(c.pnl, 40.0); // (150 - 110) * 1
        assert_eq!(c.commissions, efp + exfp);
        assert_eq!(c.entry_timestamp, 1);
        assert_eq!(c.exit_timestamp, 3);
        assert!(c.is_long);
        assert_eq!(f.size, 2.0);
        assert_eq!(f.average_price, average3);
        assert_eq!(f.entry_commission, ef_after_add - efp);
        assert_eq!(f.entry_timestamp, 1);
        let ef_after_reduce = ef_after_add - efp;

        // 4) CLOSE: sell 2 @ 140, commission 0.5, ts 4. Fully flat.
        let s = f.apply(-1, 2.0, 140.0, 0.5, 4, M);
        assert_eq!(s.kind, FillKind::Close);
        let c = s.closed.expect("close yields a closed trade");
        assert_eq!(c.entry_price, average3);
        assert_eq!(c.exit_price, 140.0);
        assert_eq!(c.size, 2.0);
        assert_eq!(c.pnl, 60.0); // (140 - 110) * 2
        assert_eq!(c.commissions, ef_after_reduce * 1.0 + 0.5 * (2.0 / 2.0));
        assert!(c.is_long);
        assert_eq!(
            (f.size, f.average_price, f.entry_commission, f.entry_timestamp),
            (0.0, 0.0, 0.0, 0)
        );

        // 5) OPEN (short): sell 1 @ 120, commission 0.1, ts 5.
        let s = f.apply(-1, 1.0, 120.0, 0.1, 5, M);
        assert_eq!(s.kind, FillKind::Open);
        assert!(s.closed.is_none());
        assert_eq!(
            (f.size, f.average_price, f.entry_commission, f.entry_timestamp),
            (-1.0, 120.0, 0.1, 5)
        );

        // 6) FLIP: buy 3 @ 110, commission 0.9, ts 6. Closes short 1, opens long 2.
        let s = f.apply(1, 3.0, 110.0, 0.9, 6, M);
        assert_eq!(s.kind, FillKind::Flip);
        let c = s.closed.expect("flip yields a closed trade");
        assert_eq!(c.entry_price, 120.0);
        assert_eq!(c.exit_price, 110.0);
        assert_eq!(c.size, 1.0);
        assert_eq!(c.pnl, 10.0); // short: (110 - 120) * -1
        // entry_commission_portion = 0.1 * 1.0; exit_commission_portion = 0.9 * (1/3).
        assert_eq!(c.commissions, 0.1 * 1.0 + 0.9 * (1.0 / 3.0));
        assert_eq!(c.entry_timestamp, 5);
        assert_eq!(c.exit_timestamp, 6);
        assert!(!c.is_long);
        // leftover 2 opens long at the fill price; entry_commission = commission * (leftover/qty).
        assert_eq!(f.size, 2.0);
        assert_eq!(f.average_price, 110.0);
        assert_eq!(f.entry_commission, 0.9 * (2.0 / 3.0));
        assert_eq!(f.entry_timestamp, 6);
    }

    /// A short round-trip: shorts profit when price falls, and `is_long` reflects the closed side.
    #[test]
    fn short_open_close_signs() {
        let mut f = TradeFold::default();
        assert!(f.apply(-1, 1.0, 110.0, 0.0, 1, M).closed.is_none());
        let c = f.apply(1, 1.0, 100.0, 0.0, 2, M).closed.expect("close");
        assert_eq!(c.pnl, 10.0); // short profits as price falls: (100 - 110) * -1
        assert!(!c.is_long);
        assert_eq!(f.size, 0.0);
    }
}

#[cfg(test)]
mod value_tests {
    use super::*;
    use crate::money::contract_value::ContractValue;

    /// Linear through `compute_fill_value` is `compute_fill`, field for field and bit for bit.
    #[test]
    fn linear_value_is_compute_fill_bit_for_bit() {
        let cases = [
            (0.0, 0.0, 1, 3.0, 100.0),
            (3.0, 100.0, 1, 2.0, 110.0),
            (3.0, 100.0, -1, 1.0, 120.0),
            (3.0, 100.0, -1, 3.0, 90.0),
            (-3.0, 100.0, 1, 5.0, 95.0),
        ];
        for (ps, pa, side, q, px) in cases {
            for m in [1.0, 10.0, 0.0001] {
                let a = compute_fill(ps, pa, side, q, px, m);
                let b = compute_fill_value(ps, pa, side, q, px, ContractValue::linear(m));
                assert_eq!(a.kind, b.kind);
                assert_eq!(a.new_size.to_bits(), b.new_size.to_bits());
                assert_eq!(a.new_average_price.to_bits(), b.new_average_price.to_bits());
                assert_eq!(a.realized_pnl.to_bits(), b.realized_pnl.to_bits());
                assert_eq!(a.portion.to_bits(), b.portion.to_bits());
                assert_eq!(a.leftover.to_bits(), b.leftover.to_bits());
            }
        }
    }

    /// An inverse ADD averages harmonically: 10 at 100 plus 10 at 200 is 20 / (0.1 + 0.05).
    #[test]
    fn an_inverse_add_averages_harmonically() {
        let v = ContractValue::inverse(1.0);
        let out = compute_fill_value(10.0, 100.0, 1, 10.0, 200.0, v);
        assert_eq!(out.kind, FillKind::Add);
        assert_eq!(out.new_size, 20.0);
        assert!((out.new_average_price - 20.0 / (10.0 / 100.0 + 10.0 / 200.0)).abs() < 1e-12);
        // …and the arithmetic mean is NOT what it books
        assert!((out.new_average_price - 150.0).abs() > 10.0);
    }

    /// Open then close at one price realizes exactly zero; long and short are exact negatives.
    #[test]
    fn an_inverse_round_trip_at_one_price_is_flat_and_long_short_mirror() {
        let v = ContractValue::inverse(1.0);
        let close = compute_fill_value(30.0, 65_700.0, -1, 30.0, 65_700.0, v);
        assert_eq!(close.kind, FillKind::Close);
        assert_eq!(close.realized_pnl, 0.0);
        let long = compute_fill_value(30.0, 60_000.0, -1, 30.0, 66_000.0, v);
        let short = compute_fill_value(-30.0, 60_000.0, 1, 30.0, 66_000.0, v);
        assert_eq!(long.realized_pnl, -short.realized_pnl);
        // 30 USD long from 60k closed at 66k: 30 * (66000 - 60000) / 60000 = 3 USD
        assert!((long.realized_pnl - 3.0).abs() < 1e-12, "{}", long.realized_pnl);
    }

    /// The coin identity `pnl_quote = s·u·(1/e − 1/p)·p`; two different expressions, so a stated
    /// relative tolerance rather than bit equality.
    #[test]
    fn an_inverse_reduce_matches_the_coin_pnl_at_the_exit() {
        let v = ContractValue::inverse(1.0);
        let out = compute_fill_value(40.0, 50_000.0, -1, 15.0, 55_000.0, v);
        assert_eq!(out.kind, FillKind::Reduce);
        let want = 15.0 * (1.0 / 50_000.0 - 1.0 / 55_000.0) * 55_000.0;
        assert!(
            (out.realized_pnl - want).abs() <= 1e-12 * want.abs(),
            "{} vs {want}",
            out.realized_pnl
        );
        assert_eq!(out.new_size, 25.0);
        assert_eq!(out.new_average_price, 50_000.0, "the remainder keeps its cost basis");
    }

    /// The shared trade fold with a linear value is the scalar fold, field for field and bit for bit,
    /// over a sequence that opens, adds, reduces, closes and flips.
    #[test]
    fn a_linear_trade_fold_is_the_scalar_fold_bit_for_bit() {
        let fills = [
            (1, 2.0, 100.0, 0.4, 1),
            (1, 1.0, 130.0, 0.3, 2),
            (-1, 1.0, 150.0, 0.2, 3),
            (-1, 2.0, 140.0, 0.5, 4),
            (-1, 1.0, 120.0, 0.1, 5),
            (1, 3.0, 110.0, 0.9, 6),
        ];
        for m in [1.0, 10.0, 0.0001] {
            let (mut a, mut b) = (TradeFold::default(), TradeFold::default());
            for (side, qty, px, commission, ts) in fills {
                let sa = a.apply(side, qty, px, commission, ts, m);
                let sb = b.apply_value(side, qty, px, commission, ts, ContractValue::linear(m));
                assert_eq!(sa.kind, sb.kind);
                let bits = |c: Option<TradeFoldClose>| {
                    c.map(|c| (c.pnl.to_bits(), c.commissions.to_bits()))
                };
                assert_eq!(bits(sa.closed), bits(sb.closed));
                assert_eq!(a.average_price.to_bits(), b.average_price.to_bits());
                assert_eq!(a.entry_commission.to_bits(), b.entry_commission.to_bits());
                assert_eq!(
                    (a.size.to_bits(), a.entry_timestamp),
                    (b.size.to_bits(), b.entry_timestamp)
                );
            }
        }
    }

    /// An inverse round trip books its PnL in the settle coin, as `vike_execution::Account` books a coin
    /// ledger's: the dollars at the exit over the exit price, the same division bit for bit. Deribit
    /// `BTC-PERPETUAL`, the research's worked example: 1,000 USD long from 60,000 closed at 66,000 is
    /// `1,000·(1/60,000 − 1/66,000)` = 0.0015151515 BTC.
    #[test]
    fn an_inverse_trade_fold_books_the_coin_pnl_at_the_exit() {
        let v = ContractValue::inverse(1.0);
        let mut f = TradeFold::default();
        assert!(f.apply_value(1, 1_000.0, 60_000.0, 0.000_005_833_3, 1, v).closed.is_none());
        let c = f.apply_value(-1, 1_000.0, 66_000.0, 0.000_005_303_0, 2, v).closed.unwrap();
        let live = compute_fill_value(1_000.0, 60_000.0, -1, 1_000.0, 66_000.0, v).realized_pnl;
        assert_eq!(c.pnl.to_bits(), (live / 66_000.0).to_bits(), "the live coin ledger's division");
        let coin = 1_000.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
        assert!((c.pnl - coin).abs() <= 1e-12 * coin, "{} vs {coin}", c.pnl);
        assert!(
            (c.commissions - (0.000_005_833_3 + 0.000_005_303_0)).abs() < 1e-18,
            "commissions as given"
        );
        assert_eq!((f.size, f.average_price), (0.0, 0.0));

        // An add averages harmonically: 1,000 at 60,000 and 1,000 at 66,000 cost 2,000 dollars of coin.
        let mut g = TradeFold::default();
        g.apply_value(1, 1_000.0, 60_000.0, 0.0, 1, v);
        g.apply_value(1, 1_000.0, 66_000.0, 0.0, 2, v);
        let harmonic = 2_000.0 / (1_000.0 / 60_000.0 + 1_000.0 / 66_000.0);
        assert!((g.average_price - harmonic).abs() < 1e-9, "{}", g.average_price);
    }
}

#[cfg(test)]
mod on_lot_tests {
    use super::*;
    use crate::money::contract_value::ContractValue;

    const LOT: Option<f64> = Some(0.1);

    /// `compute_fill`'s transition of a fill on `prior`, then put on `lot`.
    fn folded(prior: f64, side: i32, qty: f64, lot: Option<f64>) -> FillOutcome {
        let mut out = compute_fill(prior, 100.0, side, qty, 110.0, 1.0);
        out.on_lot(lot);
        out
    }

    /// The owner's ruling of 2026-12-22: long 0.3, 0.1 sold, on a 0.1 lot IS 0.2, not `0.19999999999999998`; a short
    /// too; 0.1 bought onto 0.2 is 0.3, not `0.30000000000000004`. Every other number of the transition is
    /// `compute_fill`'s.
    #[test]
    fn a_fill_within_dust_of_its_lot_is_that_many_lots() {
        let raw = compute_fill(0.3, 100.0, -1, 0.1, 110.0, 1.0);
        assert_ne!(raw.new_size, 0.2, "the raw sum is dust off the lot");
        let out = folded(0.3, -1, 0.1, LOT);
        assert_eq!(out.new_size.to_bits(), 0.2f64.to_bits());
        assert_eq!(
            (out.kind, out.closing_qty, out.realized_pnl),
            (raw.kind, raw.closing_qty, raw.realized_pnl)
        );
        assert_eq!(folded(-0.3, 1, 0.1, LOT).new_size.to_bits(), (-0.2f64).to_bits());
        assert_eq!(folded(0.2, 1, 0.1, LOT).new_size.to_bits(), 0.3f64.to_bits());
        assert_eq!(folded(0.1, 1, 0.2, LOT).new_size.to_bits(), 0.3f64.to_bits());
    }

    /// A size truly off its lot stays (a fractional share, a lot that changed), and with no lot every size is the raw
    /// sum, bit for bit.
    #[test]
    fn a_size_off_its_lot_or_with_no_lot_stays() {
        let off = folded(0.3, -1, 0.05, LOT);
        assert_eq!(off.new_size.to_bits(), (0.3f64 - 0.05).to_bits(), "0.25 on a 0.1 lot");
        for lot in [None, Some(0.0), Some(-0.1)] {
            let out = folded(0.3, -1, 0.1, lot);
            assert_eq!(out.new_size.to_bits(), (0.3f64 - 0.1).to_bits(), "{lot:?}");
        }
    }

    /// A close still ends at exactly `+0.0`, its average gone, from a position on the lot and from its dust alike; a
    /// reduce that leaves only dust of a lot is a close.
    #[test]
    fn a_close_ends_flat() {
        let close = folded(0.3 - 0.1, -1, 0.2, LOT);
        assert_eq!(
            (close.kind, close.new_size.to_bits(), close.new_average_price),
            (FillKind::Close, 0, 0.0)
        );
        let mut dust = compute_fill(1.0, 100.0, -1, 1.0 - 1e-11, 110.0, 1.0);
        assert_eq!(dust.kind, FillKind::Reduce, "past compute_fill's 1e-12, a reduce");
        assert!(dust.on_lot(Some(1.0)));
        assert_eq!(
            (dust.kind, dust.new_size.to_bits(), dust.new_average_price),
            (FillKind::Close, 0, 0.0)
        );
        let mut short = compute_fill(-1.0, 100.0, 1, 1.0 - 1e-11, 110.0, 1.0);
        short.on_lot(Some(1.0));
        assert_eq!(short.new_size.to_bits(), 0, "+0.0, never -0.0");
    }

    /// The trade fold puts its position on the lot it is handed, says so, and its closed round trips stay the
    /// transition's: the round trip 0.1 + 0.2 - 0.1 - 0.2 holds 0.3, then 0.2, then exactly nothing.
    #[test]
    fn the_trade_fold_holds_its_position_on_its_lot() {
        let v = ContractValue::linear(1.0);
        let mut f = TradeFold::default();
        let mut sizes = Vec::new();
        for (side, qty, ts) in [(1, 0.1, 1), (1, 0.2, 2), (-1, 0.1, 3), (-1, 0.2, 4)] {
            let (_, moved) = f.apply_value_on_lot(side, qty, 100.0, 0.01, ts, v, 0.1);
            sizes.push((f.size.to_bits(), moved));
        }
        let want = [(0.1f64, false), (0.3, true), (0.2, true), (0.0, false)];
        assert_eq!(sizes, want.map(|(s, moved)| (s.to_bits(), moved)));
        assert_eq!((f.average_price, f.entry_commission, f.entry_timestamp), (0.0, 0.0, 0));
        let mut raw = TradeFold::default();
        raw.apply_value(1, 0.1, 100.0, 0.0, 1, v);
        raw.apply_value(1, 0.2, 100.0, 0.0, 2, v);
        assert_eq!(raw.size.to_bits(), (0.1f64 + 0.2).to_bits(), "no lot: the raw sum");
    }

    /// On a 1e-8 lot (a coin sold in satoshis) 0.3 less 0.1 is 0.2 too: `position_on_lot`'s guard scales with the count
    /// of lots (four ulps of 2e7 lots, past the dust's 2.8e-17), where `lot * SNAP_GUARD_TICKS` alone was 1e-17.
    #[test]
    fn a_fill_within_dust_of_a_fine_lot_is_that_many_lots() {
        assert_eq!(folded(0.3, -1, 0.1, Some(1e-8)).new_size.to_bits(), 0.2f64.to_bits());
        let mut f = TradeFold::default();
        f.apply_value_on_lot(1, 0.3, 100.0, 0.0, 1, ContractValue::linear(1.0), 1e-8);
        let (_, moved) =
            f.apply_value_on_lot(-1, 0.1, 100.0, 0.0, 2, ContractValue::linear(1.0), 1e-8);
        assert_eq!((f.size.to_bits(), moved), (0.2f64.to_bits(), true));
    }

    /// A reduce reads its position and its size on the lot (`crate::reduce_on_lot`, the gate's reading): a close of 0.2
    /// covers `0.3 - 0.1` and one sized `0.1 + 0.2` covers 0.3; an add, or no lot, reads both as they stand.
    #[test]
    fn a_reduce_reads_its_position_and_its_size_on_the_lot() {
        let read = |side, position, qty, lot| {
            let (p, q) = crate::reduce_on_lot(side, position, qty, lot);
            (p.to_bits(), q.to_bits(), crate::is_covered_reduce(side, p, q))
        };
        let bits = |p: f64, q: f64, covered| (p.to_bits(), q.to_bits(), covered);
        assert_eq!(read(-1, 0.3 - 0.1, 0.2, LOT), bits(0.2, 0.2, true));
        assert_eq!(read(-1, 0.3, 0.1 + 0.2, LOT), bits(0.3, 0.3, true));
        assert_eq!(read(1, -(0.3 - 0.1), 0.2, LOT), bits(-0.2, 0.2, true), "a short");
        assert_eq!(read(1, 0.3 - 0.1, 0.1 + 0.2, LOT), bits(0.3 - 0.1, 0.1 + 0.2, false), "an add");
        assert_eq!(read(-1, 0.3 - 0.1, 0.2, None), bits(0.3 - 0.1, 0.2, false), "no lot");
    }
}
