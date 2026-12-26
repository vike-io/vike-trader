//! `ContractValue` — what ONE unit of an order's quantity is worth, as a KIND plus a factor, and
//! the money arithmetic that reads it (decision
//! `docs/decisions/0170-the-notional-of-an-order-carries-its-kind-linear-or-inverse-from-the-contract-to-every-consumer.md`).
//!
//! # Why a pair and not one `f64`
//!
//! A bare multiplier expresses a LINEAR contract (`value = qty · price · m`) and cannot express an
//! INVERSE one, whose quantity is already a quote-currency amount (`value = qty · u`, the price never
//! enters). Deribit's `BTC-PERPETUAL` is inverse: its `amount` is US dollars, so an order of 10 is
//! worth 10 USD, not `10 · 65,700 · 10`. This pair is the money path's one fact about a contract;
//! the word `multiplier` leaves the engine, the risk gate, the snapshot and the control door.
//!
//! * [`NotionalKind::Linear`] — `per_unit` is the BASE units one unit of quantity stands for
//!   (1.0 for spot, linear perpetuals and options; an exchange multiplier for IBKR futures).
//! * [`NotionalKind::Inverse`] — `per_unit` is the QUOTE-currency units one unit of quantity
//!   stands for (1.0 on deribit, whose amount is already dollars).
//!
//! # The arithmetic, one home each
//!
//! `u` is `per_unit`; `s` a signed size, `q` a quantity, `p` a price, `e` an entry price:
//!
//! | quantity | linear (bit-identical to the scalar helpers) | inverse |
//! |---|---|---|
//! | order notional | `\|q\|·\|p\|·\|u\|` | `\|q\|·\|u\|` |
//! | signed / gross position notional | `s·p·u` / `\|s\|·p·u` | `s·u` / `\|s\|·u` |
//! | initial / maintenance margin | `rate·u·p·q·initial_margin` / `\|q\|·p·u·rate·mm` | `rate·u·q·initial_margin` / `\|q\|·u·rate·mm` |
//! | realized and unrealized PnL | `(p−e)·s·u` | `(p−e)/e·s·u` |
//! | average entry on an add, an order's fill VWAP, a book walk ([`ContractValue::average_price`]); its running `qty × average` ([`ContractValue::add_quantity_price`]) | size-weighted arithmetic | harmonic: `Σ\|q\| / Σ(\|q\|/p)` |
//! | one contract's units as another's on the same asset ([`ContractValue::units_as`]) | `q·u_a/u_b` | by value at one price |
//! | one unit's worth in the account's money (sizing, `r` = 0183's factor) | `p·u·r` | `u·r` |
//! | a commission at `rate` (quote money) | `q·p·rate·u` | `\|q\|·\|u\|·rate` |
//! | funding at `rate` (settle money) | `s·p·rate·u` | `rate·s·u/p` coins |
//! | a settle amount in the quote | itself | `amount·p` |
//! | the loss of one unit moved from `b` to `t` | `\|b−t\|·u` | `\|u·(1/t − 1/b)\|·b` |
//! | a cross liquidation mark (GUI badge) | the pool's linear solution | none (`0.0`) |
//!
//! Every LINEAR arm calls the `crate::scalar` / `crate::money::margin` / `crate::money::fill`
//! helper that spells it, so a linear instrument is bit-identical to a world without this type
//! (the frozen `fixtures/r0/` bytes pin the fill). The inverse PnL is quoted in the quote currency
//! at the exit or the mark: it equals the coin PnL `s·u·(1/e − 1/p)` times `p`.
//!
//! # One home for contract money, each product in the factor order its consumer pins
//!
//! Every money product on a contract is a method here (owner, 2026-11-09: it is universal for
//! stocks, spot crypto and every derivative, and it keeps a contract's kind from being dropped at a
//! site). f64 multiplication is not associative, so where two consumers fold the same quantity in
//! different orders each order is its own method, named for what it is, and the frozen fixtures
//! keep their bits: [`ContractValue::commission`] and [`ContractValue::funding`] are the simulator's
//! `q·p·rate·u` (the `fixtures/r1/` broker_sim bytes), [`ContractValue::gross_by_unit`] is the
//! simulator gate's `|s|·(p·u)` beside [`ContractValue::gross_notional`]'s `(|s|·p)·u`, and
//! [`ContractValue::cross_liquidation_price`] keeps the badge's `(s·u)·p`. `crates/vike-ops/tests/hygiene/duplicate_shape_gate.rs`'s `ContractMoney`
//! shape fails a new product of a quantity or a price with a contract unit spelled anywhere else.

use serde::{Deserialize, Serialize};

use crate::instrument::contract::{Contract, Margining};

/// How a quantity becomes a money value. See the module doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum NotionalKind {
    /// `value = qty · price · per_unit`. The default, and every instrument but a coin-margined
    /// future or perpetual.
    #[default]
    Linear,
    /// `value = qty · per_unit`, the price never entering: the quantity is a quote-currency amount.
    Inverse,
}

// A trade lease carries it as its place (`crate::lease_codes`), every other wire as its word.
crate::lease_coded_enum!(NotionalKind);

// The kind's word, the serde tag above (`linear` / `inverse`): what the observe wire's contract-value
// row carries as text. IMPL-ONLY, so the serde attributes stay on the literal block.
vike_utility::word_enum! {
    impl NotionalKind {
        Linear => "linear",
        Inverse => "inverse",
    }
}

/// The kind and the per-unit factor of one contract. `Copy`, 16 bytes, the value the fold looks up
/// where it used to look up a bare `f64`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ContractValue {
    /// Linear or inverse.
    pub kind: NotionalKind,
    /// Base units (linear) or quote-currency units (inverse) one unit of quantity stands for.
    pub per_unit: f64,
}

impl Default for ContractValue {
    /// Linear, 1.0: the ordinary instrument, and what an unlisted symbol reads.
    fn default() -> Self {
        ContractValue::linear(1.0)
    }
}

impl ContractValue {
    /// A linear value. The factor is stored AS GIVEN (the sim and paper wrap the multiplier they
    /// have today, byte for byte); only [`ContractValue::of`] folds a degenerate factor.
    #[must_use]
    pub const fn linear(per_unit: f64) -> Self {
        ContractValue { kind: NotionalKind::Linear, per_unit }
    }

    /// An inverse value; `per_unit` is quote-currency units per unit of quantity.
    #[must_use]
    pub const fn inverse(per_unit: f64) -> Self {
        ContractValue { kind: NotionalKind::Inverse, per_unit }
    }

    /// The value a contract's own row defines, with `per_unit` as the venue's amount convention
    /// gives it. A contract that [`Contract::is_inverse`] (a `Perp` or `Future` whose [`Margining`]
    /// is `Inverse`) is [`NotionalKind::Inverse`];
    /// every other class is `Linear`, an OPTION included: an option is priced `qty · premium`
    /// whichever currency it settles in. A `Quanto` contract yields `None` (no shipped venue
    /// lists one and a guess is the defect this type exists to remove): the caller refuses the
    /// mount with a reason.
    ///
    /// A degenerate `per_unit` (not finite, or not positive) folds to 1.0 HERE, the one rule
    /// `SymbolProperties::multiplier` applies, so a bad venue number can neither zero a notional
    /// nor invert it.
    #[must_use]
    pub fn of(contract: &Contract, per_unit: f64) -> Option<ContractValue> {
        let per_unit = if per_unit.is_finite() && per_unit > 0.0 { per_unit } else { 1.0 };
        if contract.margining() == Some(Margining::Quanto) {
            return None;
        }
        Some(if contract.is_inverse() {
            ContractValue::inverse(per_unit)
        } else {
            ContractValue::linear(per_unit)
        })
    }

    /// This value with a DEGENERATE per-unit factor (not finite, or not positive) folded to 1.0, the
    /// kind kept. A zero unit would size every order at nothing and a negative one is a sign
    /// error: neither may reach the gate, so every place a value ENTERS the money path from outside
    /// this crate (the wire reply, the mount's grid, a restored snapshot, a remote observer's frame)
    /// passes it through here, the one rule [`ContractValue::of`] applies at its own door.
    #[inline]
    #[must_use]
    pub fn folded(self) -> Self {
        if self.per_unit.is_finite() && self.per_unit > 0.0 {
            self
        } else {
            ContractValue { kind: self.kind, per_unit: 1.0 }
        }
    }

    /// Whether this is the default (`Linear`, exactly 1.0): the value an unlisted symbol reads,
    /// and the only one a published grid leaves out.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.kind == NotionalKind::Linear && self.per_unit == 1.0
    }

    /// This value in the ACCOUNT's currency: `per_unit · r`, the kind kept, where `r` is the
    /// account-currency units one unit of the symbol's QUOTE currency is worth (USDJPY on a USD
    /// account: `r = 1/150`, never `150`). Every money product the table above spells is linear in
    /// `per_unit`, so scaling it here converts the notional, the margin, the unrealized PnL and the
    /// realized PnL of a fill at once, with no edit at a consumer (the multi-currency seam).
    ///
    /// * `r == 1.0` returns `self` unchanged, bit for bit: a symbol quoted in the account's own
    ///   currency is exactly what it was before this method existed.
    /// * A rate that is not finite and positive, or a product that is not (an overflow, an
    ///   underflow to zero), yields `None`. **Never fold such a rate to 1.0**:
    ///   [`ContractValue::folded`] and [`ContractValue::of`] turn a degenerate factor into `1.0`, which
    ///   for a rate is the forbidden "value an unpriced currency at par" shortcut, so the caller
    ///   validates through THIS method BEFORE any `folded` runs and refuses on `None`.
    #[inline]
    #[must_use]
    pub fn in_account(self, r: f64) -> Option<Self> {
        if r == 1.0 {
            return Some(self);
        }
        let per_unit = self.per_unit * r;
        (r.is_finite() && r > 0.0 && per_unit.is_finite() && per_unit > 0.0)
            .then_some(ContractValue { kind: self.kind, per_unit })
    }

    /// **What ONE unit of quantity is worth in the ACCOUNT's currency at `price`: the one sizing law**
    /// (decision 0170, item 9, amended 2026-11-08). It is [`Self::signed_notional`] of one unit of
    /// [`Self::in_account`]`(r)`, so the money arithmetic stays the table's: linear `price · per_unit · r`,
    /// inverse `per_unit · r` (the price never enters: one Deribit `BTC-PERPETUAL` contract is one dollar at
    /// any price). `r` is decision 0183's factor, account-currency units per ONE unit of the symbol's quote
    /// currency, taken from the caller and never read here: `1.0` for a symbol quoted in the account's own
    /// currency, where the answer is linear `price · per_unit` bit for bit.
    ///
    /// The money is the account's, the one an engine's equity is in; a coin ledger (decision 0258) values its
    /// coin there too, so an inverse face is already in that money and is never divided by the price.
    ///
    /// `None` when `r` is not a usable rate (a symbol quoted in a currency the engine holds no rate for): the
    /// caller sizes nothing, never at par.
    #[inline]
    #[must_use]
    pub fn unit_value(self, price: f64, r: f64) -> Option<f64> {
        Some(self.in_account(r)?.signed_notional(1.0, price))
    }

    /// How many units are worth `target` (account currency) at `price`: `target` over
    /// [`Self::unit_value`], `0.0` when one unit is not worth a positive amount (no usable price), `None`
    /// when `r` is not usable. A value sizer passes its value, a percent sizer `pct · equity`.
    #[inline]
    #[must_use]
    pub fn units_worth(self, target: f64, price: f64, r: f64) -> Option<f64> {
        let unit = self.unit_value(price, r)?;
        Some(if unit > 0.0 { target / unit } else { 0.0 })
    }

    /// **THE averaging law** (the table's "average entry on an add" row): the average price of `held`
    /// units averaging `held_price` joined by `qty` more at `px`, both MAGNITUDES with `held + qty > 0`.
    ///
    /// - linear: size-weighted arithmetic, `(held_price·held + px·qty) / (held + qty)`, the expression
    ///   `OrderRecord`'s fill VWAP and `crate::money::fill::compute_fill`'s add always spelled, bit for
    ///   bit (an empty `held` is that expression too, so a first fill keeps its old bits);
    /// - inverse: HARMONIC, `(held + qty) / (held/held_px + qty/px)`. A coin-margined position's cost
    ///   is its coin outlay `q/p`, so the price that averages is the reciprocal one: 1,000 USD at 50,000
    ///   and 1,000 at 60,000 average 54,545.45, not 55,000. An empty `held` is `px` itself, and a
    ///   non-positive price has no reciprocal, so the arithmetic average stands (never a NaN).
    ///
    /// Every running average of fills on a contract calls this: the cost-basis fold
    /// (`compute_fill_value`), an order's fill VWAP, a strategy's entry average, the book walk's taker
    /// price ([`Self::taker_price`]).
    #[inline]
    #[must_use]
    pub fn average_price(self, held: f64, held_price: f64, qty: f64, px: f64) -> f64 {
        let arithmetic = (held_price * held + px * qty) / (held + qty);
        match self.kind {
            NotionalKind::Linear => arithmetic,
            NotionalKind::Inverse if held == 0.0 => px,
            NotionalKind::Inverse if held_price > 0.0 && px > 0.0 => {
                (held + qty) / (held / held_price + qty / px)
            }
            NotionalKind::Inverse => arithmetic,
        }
    }

    /// `qty` units of THIS contract as units of `other`, a contract on the SAME asset, by value at
    /// `price`: what a hedge on another venue, or a leg sized in base units, must hold. The same value
    /// is `qty` itself, bit for bit; otherwise it is `other`'s [`Self::units_worth`] of this
    /// position's [`Self::signed_notional`] at the one price, so the sign is kept and linear
    /// `(q·u_a)/u_b`, inverse to linear `q·u/p` coins, linear to inverse `q·p/u` dollars. No usable
    /// price between two different values is `0.0`: the caller sizes nothing.
    #[inline]
    #[must_use]
    pub fn units_as(self, qty: f64, price: f64, other: ContractValue) -> f64 {
        if self == other {
            return qty;
        }
        if !(price.is_finite() && price > 0.0) {
            return 0.0;
        }
        other.units_worth(self.signed_notional(qty, price), price, 1.0).unwrap_or(0.0)
    }

    /// What `qty` units of `side` cost against the displayed `book`, at most `limit`: the book walk's
    /// taker price for THIS contract. `vike_marketdata::book_taker_price` decides whether the book
    /// can take the order at all (its refusals are this answer's) and IS the linear answer, bit for
    /// bit; an inverse contract averages the walked levels through [`Self::average_price`], harmonic.
    /// The walk sits below this crate and knows no contract, so it hands over its levels
    /// (`L2Book::for_each_take`, which collects nothing) and the average is taken here. Allocation
    /// free on both kinds, so the pre-trade impact veto can read it.
    #[must_use]
    pub fn taker_price(
        self,
        book: &vike_marketdata::L2Book,
        side: i32,
        qty: f64,
        limit: Option<f64>,
    ) -> Option<f64> {
        let px = vike_marketdata::book_taker_price(book, side, qty, limit)?;
        if self.kind == NotionalKind::Linear {
            return Some(px);
        }
        let (mut held, mut avg) = (0.0, 0.0);
        book.for_each_take(side, qty, |level| {
            avg = self.average_price(held, avg, level.qty, level.price);
            held += level.qty;
        });
        Some(avg)
    }

    /// The running `qty × average price` of `held` units whose sum so far is `held_quantity_price`, joined by
    /// `qty` more at `px` (magnitudes): what an order keeps per combo leg
    /// (`OrderRecord::combo_leg_fills`) and the simulator per order (`OrderCommissions::quantity_price`), so that the
    /// sum over the units is the [`Self::average_price`] of the fills.
    ///
    /// - linear: `held_quantity_price + qty·px`, the `Σ qty × px` both always kept, bit for bit;
    /// - inverse: `(held + qty)` times the HARMONIC average, so the same division reads it back. The
    ///   stored shape does not change: an older build dividing it reads the harmonic average too.
    #[inline]
    #[must_use]
    pub fn add_quantity_price(self, held: f64, held_quantity_price: f64, qty: f64, px: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => held_quantity_price + qty * px,
            NotionalKind::Inverse => {
                let held_price = if held > 0.0 { held_quantity_price / held } else { 0.0 };
                (held + qty) * self.average_price(held, held_price, qty, px)
            }
        }
    }

    /// ORDER notional magnitude — the order gate's number. Linear is
    /// [`crate::scalar::order_notional`] exactly (all three factors absolute); inverse is
    /// `|qty| · |per_unit|` and `ref_price` is not read.
    #[inline]
    #[must_use]
    pub fn order_notional(self, qty: f64, ref_price: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::scalar::order_notional(qty, ref_price, self.per_unit),
            NotionalKind::Inverse => qty.abs() * self.per_unit.abs(),
        }
    }

    /// SIGNED position notional (long +, short −). Linear is [`crate::scalar::signed_notional`].
    #[inline]
    #[must_use]
    pub fn signed_notional(self, size: f64, price: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::scalar::signed_notional(size, price, self.per_unit),
            NotionalKind::Inverse => size * self.per_unit,
        }
    }

    /// GROSS position notional (magnitude in the size). Linear is [`crate::scalar::gross_notional`].
    #[inline]
    #[must_use]
    pub fn gross_notional(self, size: f64, price: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::scalar::gross_notional(size, price, self.per_unit),
            NotionalKind::Inverse => size.abs() * self.per_unit,
        }
    }

    /// Signed initial margin of `qty` units. Linear is [`crate::money::margin::initial_margin`].
    #[inline]
    #[must_use]
    pub fn initial_margin(
        self,
        price: f64,
        qty: f64,
        rate: f64,
        initial_margin_requirement: f64,
    ) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::money::margin::initial_margin(
                price,
                qty,
                self.per_unit,
                rate,
                initial_margin_requirement,
            ),
            NotionalKind::Inverse => rate * self.per_unit * qty * initial_margin_requirement,
        }
    }

    /// Maintenance margin of a holding. Linear is [`crate::money::margin::maintenance_margin`].
    #[inline]
    #[must_use]
    pub fn maintenance_margin(self, price: f64, qty: f64, rate: f64, mm_request: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::money::margin::maintenance_margin(
                price,
                qty,
                self.per_unit,
                rate,
                mm_request,
            ),
            NotionalKind::Inverse => qty.abs() * self.per_unit * rate * mm_request,
        }
    }

    /// The margin a REVERSING order frees and re-opens (`2 · |size| · price · unit · initial_margin_requirement` on a
    /// linear contract, in that factor order; `2 · |size| · unit · initial_margin_requirement` on an inverse one).
    #[inline]
    #[must_use]
    pub fn margin_credit(self, size: f64, price: f64, initial_margin_requirement: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => {
                2.0 * size.abs() * price * self.per_unit * initial_margin_requirement
            }
            NotionalKind::Inverse => 2.0 * size.abs() * self.per_unit * initial_margin_requirement,
        }
    }

    /// Unrealized PnL of a signed `size` bought at `average_price`, valued at `px`: linear
    /// `(px − average_price) · size · u` (the expression `Account::unrealized_pnl` always spelled),
    /// inverse `(px − average_price) / average_price · size · u`, in the quote currency at `px`. A non-positive
    /// `average_price` has no inverse PnL and reads 0.
    #[inline]
    #[must_use]
    pub fn unrealized_pnl(self, avg_px: f64, px: f64, size: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => (px - avg_px) * size * self.per_unit,
            NotionalKind::Inverse => {
                if avg_px > 0.0 {
                    (px - avg_px) / avg_px * size * self.per_unit
                } else {
                    0.0
                }
            }
        }
    }

    /// A quote-currency `amount` valued at `px`, in the money this contract SETTLES in: the amount
    /// itself on a linear contract (it settles in its quote), `amount / px` coins on an inverse one,
    /// whose balance, PnL, commissions and funding every venue keeps in the settle coin (decision 0258). A
    /// non-positive `px` has no coin value and reads 0.0, as an inverse PnL with no entry does.
    ///
    /// The coin arm is the division `vike_execution::Account` books a coin ledger's realized PnL with (the
    /// dollars at the exit over the exit price), so a coin figure built here equals the live one bit
    /// for bit.
    #[inline]
    #[must_use]
    pub fn in_settle(self, amount: f64, px: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => amount,
            NotionalKind::Inverse => {
                if px > 0.0 {
                    amount / px
                } else {
                    0.0
                }
            }
        }
    }

    /// The CASH LEG of a signed `size` at `px`, in the settle money: what a cash ledger pays to take
    /// it on (`cash -= cash_leg(Δ, p)`) and what the holding is worth (`equity = cash + Σ cash_leg(s,
    /// p_now)`). Linear is [`crate::scalar::signed_notional`]. Inverse is `−s·u/p` coins: an inverse
    /// contract is a linear one on the reciprocal price `1/p` with size `−s·u` (long the dollar
    /// contract is short the coin), so a round trip from `e` to `p` leaves `s·u·(1/e − 1/p)` coins,
    /// the venues' own PnL.
    ///
    /// It is additive across marks, as the linear leg is: moving a position's basis from one mark to
    /// the next changes no equity, which a variation-margin sweep relies on.
    #[inline]
    #[must_use]
    pub fn cash_leg(self, size: f64, px: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => crate::scalar::signed_notional(size, px, self.per_unit),
            NotionalKind::Inverse => -self.in_settle(self.signed_notional(size, px), px),
        }
    }

    /// A settle-money `amount` in the QUOTE currency at `px`, the reverse of [`Self::in_settle`]:
    /// itself on a linear contract, `amount · px` on an inverse one (a coin commission, a coin funding, a coin
    /// ledger's equity valued at the contract's own price, decision 0258). No guard on `px`: the
    /// consumers it replaced (`vike_execution::Account::commission_in_quote`, the dollar ledger's coin
    /// funding, `vike_simulator::OrderBrokerSimulator`'s sizing equity) multiplied by it as it came.
    #[inline]
    #[must_use]
    pub fn in_quote(self, amount: f64, px: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => amount,
            NotionalKind::Inverse => amount * px,
        }
    }

    /// What a commission RATE is charged on, as the three factors `(q, p, m)` of `q · p · rate · m`: linear
    /// `(qty, px, u)`, the order at its price scaled by the unit; inverse `(|qty|·|u|, 1, 1)`, the
    /// order's dollars priced at one, price-free like its notional ([`Self::order_notional`]).
    /// [`Self::fee`] multiplies them in that order; `crate::CommissionSchedule::commission_on`'s notional cap
    /// and premium terms read them in their own.
    #[inline]
    #[must_use]
    pub(crate) fn commission_basis(self, qty: f64, px: f64) -> (f64, f64, f64) {
        match self.kind {
            NotionalKind::Linear => (qty, px, self.per_unit),
            NotionalKind::Inverse => (self.order_notional(qty, px), 1.0, 1.0),
        }
    }

    /// The commission at `rate` on what `qty` at `px` is worth, in the QUOTE currency: linear
    /// `qty · px · rate · u`, the factor order the frozen `fixtures/r1/` broker_sim bytes pin (it was
    /// `vike_fills::broker_sim::fee`); inverse `|qty| · |u| · rate`, the rate on the order's dollars,
    /// which is every venue's `rate·|q|·u/p` coins valued at the fill price `p` (a coin ledger divides
    /// it back by [`Self::in_settle`]).
    #[inline]
    #[must_use]
    pub fn commission(self, qty: f64, px: f64, rate: f64) -> f64 {
        let (q, p, m) = self.commission_basis(qty, px);
        q * p * rate * m
    }

    /// Perp funding of a held signed `size` at `mark`, in the money the contract SETTLES in (positive
    /// = paid: a long pays a positive rate, a short receives it):
    ///
    /// - linear: `size · mark · rate · u`, the factor order the frozen `fixtures/r1/` bytes pin (it was
    ///   `vike_fills::broker_sim::funding_charge`);
    /// - inverse: the rate on the position's dollars `size · u`, in coins at the mark,
    ///   `rate · size · u / mark`: bybit's "position value × funding rate, position value = quantity ÷
    ///   mark price", and okx's and binance COIN-M's the same. No mark, no coin value: `0.0`.
    #[inline]
    #[must_use]
    pub fn funding(self, size: f64, mark: f64, rate: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => size * mark * rate * self.per_unit,
            NotionalKind::Inverse => self.in_settle(self.signed_notional(size, mark) * rate, mark),
        }
    }

    /// A `charge` a commission schedule computed on `qty` units of a contract whose unit is ONE (an option's
    /// `crate::CommissionSchedule::commission_with_underlying`, which knows no contract), on THIS linear
    /// contract: `charge · u`, the factor every rate term of `crate::CommissionSchedule::commission_on` ends
    /// on. `None` on an inverse contract, whose quantity is dollars and has no such per-unit charge (an
    /// option is always linear, [`Self::of`]): the caller charges it as any other fill.
    #[inline]
    #[must_use]
    pub fn linear_charge(self, charge: f64) -> Option<f64> {
        match self.kind {
            NotionalKind::Linear => Some(charge * self.per_unit),
            NotionalKind::Inverse => None,
        }
    }

    /// GROSS notional with one unit's worth taken FIRST: linear `|size| · (price · u)`, the factor
    /// order the simulator's margin and exposure folds pin (`vike_simulator::OrderBrokerSimulator`'s gate), NOT
    /// [`Self::gross_notional`]'s `(|size| · price) · u`; inverse `|size| · |u|`, the price never
    /// entering ([`Self::order_notional`] of one unit). Decision 0170's 2026-11-07 amendment names the
    /// difference; this method keeps it so those folds stay bit for bit.
    #[inline]
    #[must_use]
    pub fn gross_by_unit(self, size: f64, price: f64) -> f64 {
        let unit = match self.kind {
            NotionalKind::Linear => price * self.per_unit,
            NotionalKind::Inverse => self.per_unit.abs(),
        };
        size.abs() * unit
    }

    /// **What a price move from the entry `basis` to `to` loses ONE unit**, in the money a sizer's
    /// context is in (the quote currency at par, a coin ledger's coin valued at `basis`):
    ///
    /// - linear: `|basis − to| · u`, the price distance times the unit, the expression the risk sizers
    ///   always spelled, bit for bit;
    /// - inverse: the contract's coin PnL of the move, `u·|1/to − 1/basis|` ([`Self::unrealized_pnl`]
    ///   through [`Self::in_settle`], the arithmetic every coin ledger books), valued at `basis`, so
    ///   risking 1% of the equity risks 1% of the coin.
    #[inline]
    #[must_use]
    pub fn move_risk(self, basis: f64, to: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => (basis - to).abs() * self.per_unit,
            NotionalKind::Inverse => {
                (self.in_settle(self.unrealized_pnl(basis, to, 1.0), to) * basis).abs()
            }
        }
    }

    /// [`Self::move_risk`] of a move of `distance` AGAINST a `side` position (+1 long, −1 short) from
    /// `basis`: linear `distance · u` (the volatility sizer's `atr · u`, which no `to` price spells bit
    /// for bit), inverse the move to `basis − side · distance`, `None` when that loses nothing (a move
    /// carrying the price to zero or past it), so the caller falls back.
    #[inline]
    #[must_use]
    pub fn move_risk_against(self, basis: f64, side: i32, distance: f64) -> Option<f64> {
        match self.kind {
            NotionalKind::Linear => Some(distance * self.per_unit),
            NotionalKind::Inverse => {
                let to = basis - f64::from(side) * distance;
                Some(self.move_risk(basis, to)).filter(|r| *r > 0.0)
            }
        }
    }

    /// What a held signed `size` loses if the price moves from `price` to its `stop`, in a sizer's
    /// money: linear `|price − stop| · |size| · u`, in the factor order the simulator's open-risk fold
    /// pins; inverse `|size| · move_risk(price, stop)`.
    #[inline]
    #[must_use]
    pub fn stop_risk(self, size: f64, price: f64, stop: f64) -> f64 {
        match self.kind {
            NotionalKind::Linear => (price - stop).abs() * size.abs() * self.per_unit,
            NotionalKind::Inverse => size.abs() * self.move_risk(price, stop),
        }
    }

    /// The GUI badge's estimate of a CROSS position's liquidation mark
    /// (`vike_risk::liquidation`'s law): the mark `P` of ONE position of signed `size` at `mark` at
    /// which the WHOLE cross pool first meets the law's condition 2, every other position frozen.
    /// Solving `pool_equity + (P − mark)·s·u = rate · (others_notional + |s|·u·P)` for `P`:
    ///
    /// `P = (rate·others_notional − pool_equity + s·u·mark) / (u·(s − rate·|s|))`
    ///
    /// with the own-position term folded `(s·u)·mark` as this estimate always folded it (NOT
    /// [`Self::signed_notional`]'s `(s·mark)·u`). Advisory only: the shared pool makes a
    /// per-position cross price an estimate, and the watchdog acts on the account-level law. The LEAN
    /// buffer arm is ignored (the badge marks where condition 2 first binds, the earlier line).
    ///
    /// `0.0` ("no liquidation by price") for a flat or degenerate input, a non-finite or non-positive
    /// solution, and every INVERSE contract: its notional does not contain the price (decision 0170),
    /// so the equation has no such mark and the badge is withheld rather than shown wrong.
    #[must_use]
    pub fn cross_liquidation_price(
        self,
        pool_equity: f64,
        size: f64,
        mark: f64,
        others_notional: f64,
        maint_rate: f64,
    ) -> f64 {
        let u = self.per_unit;
        if self.kind == NotionalKind::Inverse
            || size == 0.0
            || mark <= 0.0
            || u <= 0.0
            || maint_rate <= 0.0
        {
            return 0.0;
        }
        let denominator = u * (size - maint_rate * size.abs());
        if denominator == 0.0 {
            return 0.0;
        }
        let p = (maint_rate * others_notional - pool_equity + size * u * mark) / denominator;
        if p.is_finite() && p > 0.0 { p } else { 0.0 }
    }

    /// An ISOLATED position's liquidation mark: the linear closed form
    /// ([`crate::liquidation_price`], in which the unit cancels) on a linear contract, and `0.0` (no
    /// badge) on an inverse one, which that form does not describe.
    #[must_use]
    pub fn isolated_liquidation_price(
        self,
        avg_px: f64,
        side: i32,
        initial_margin: f64,
        mm: f64,
    ) -> f64 {
        match self.kind {
            NotionalKind::Linear => {
                crate::money::margin::liquidation_price(avg_px, side, initial_margin, mm)
            }
            NotionalKind::Inverse => 0.0,
        }
    }
}

#[path = "contract_value_tests.rs"]
#[cfg(test)]
mod tests;
