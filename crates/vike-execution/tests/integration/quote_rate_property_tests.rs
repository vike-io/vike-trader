//! Property suite for the multi-currency money seam (phase 1): a symbol QUOTED in a currency other
//! than the account's books its money in the account's currency through one rate per quote currency
//! (`crates/vike-execution/src/account/fx.rs`'s module doc is the contract; `Account::admit_quoted` is the
//! one writer). The rate `r` is account-currency units per ONE unit of the quote currency (1/150 for
//! JPY on a USD account, never 150).
//!
//! The laws, in the order of the design's test strategy (section 7):
//!
//! 1. IDENTITY: a symbol quoted in the account's currency folds bit-identically beside an untouched
//!    foreign-quoted one (`to_bits` on every ledger field).
//! 2. RELABEL INVARIANCE (metamorphic): a JPY-quoted symbol at a constant rate books the same realized
//!    PnL, equity, margin in use and notional as an account-quoted symbol whose every price is `r`
//!    times as large. The two sides associate one product differently, so they agree to
//!    `SCALE_TOLERANCE` times the product's scale, not exactly.
//! 3. ROUND TRIP IN TWO CURRENCIES: interleaved fills on a JPY- and a GBP-quoted symbol with the rate
//!    refreshed between fills realize what a hand-written oracle (each closing fill at its own
//!    rate-at-fold) realizes; at constant rates the total is the sum of the single-currency runs.
//! 4. ORDER INDEPENDENCE: refreshes of different currencies commute, the newest `as_of` wins for one
//!    currency whatever the arrival order, and a refresh never changes what an earlier fill booked.
//! 5. FAIL CLOSED: a rate that is stale, jump-refused, missing or invalid never opens an order, never
//!    admits a symbol and never changes a standing state; a covered reduce is never held up.
//! 6. ORIENTATION: an admitted rate reads back as account units per quote unit (the real admission
//!    path), and a flipped rate is refused by the jump cap (outside the band the cap cannot see).
//! 7. SNAPSHOT: a restore reproduces the effective grid bit for bit and re-snapshots equal; an account
//!    or engine with no foreign symbol serializes with no `fx` key at all.
//!
//! No wall clock is read: every `now_ms` is passed in. FAILURE POLICY: a counterexample is a REAL
//! finding about the engine (never adjust a bound here to make it pass, decision 0021): commit the
//! seed beside the failing law's file as `<file stem>.proptest-regressions` (proptest reads it from beside the
//! source, so it moves WITH that file): laws 5 to 7 live in `quote_rate_engine_property_tests.rs`, a child of
//! this module. A module of the `integration` binary since 2026-10-31.

use vike_model::Venue;
use vike_order_sessions::test_support::key;

use proptest::prelude::*;
use vike_execution::{Account, BalanceMode, MarkSource, PositionEntry};
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_model::{ContractValue, NotionalKind};

const VENUE: Venue = Venue::Oanda;
const ACCOUNT_CURRENCY: &str = "USD";
const MOUNTED: &str = "BTCUSD";
/// The one instant every fixture is built at; each test moves time explicitly from it.
const NOW: i64 = 1_700_000_000_000;

/// Two evaluations of one product that differ only in association agree within a few ULP of the
/// product's scale (`|p|·|q|·u·r`): `f64::EPSILON` is 2.2e-16, so 1e-12 is ~4,500 ULP, far above any
/// honest rounding of a 40-fill fold and far below a real conversion error (a 0.01% one is 1e-4).
const SCALE_TOLERANCE: f64 = 1e-12;

type Check = Result<(), TestCaseError>;

// ---- fixtures ---------------------------------------------------------------------------------

fn fill(id: usize, symbol: &str, side: i32, qty: f64, px: f64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("T", id),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 0,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

fn account() -> Account {
    Account::new(1.0, VENUE, None, BalanceMode::Delta)
}

/// A currency code as the account holds it.
fn ccy(code: &str) -> vike_model::Asset {
    vike_model::Asset::from_word(code).expect("a currency code")
}

/// Admit `symbol` as quoted in `currency` at `rate`, observed at `NOW`.
fn quote(a: &mut Account, symbol: &str, currency: &str, unit: f64, rate: f64) {
    let admitted = a.admit_quoted(
        symbol.into(),
        ccy(currency),
        Some(ContractValue::linear(unit)),
        Some((rate, NOW)),
        ccy(ACCOUNT_CURRENCY),
        NOW,
    );
    assert_eq!(admitted, Ok(()), "a fresh, in-range first rate is admitted");
}

fn mark(a: &mut Account, symbol: &str, px: f64) {
    a.set_mark_from(VENUE, symbol, px, MarkSource::TradeTick, NOW);
}

fn position(a: &Account, symbol: &str) -> Option<PositionEntry> {
    a.positions.get(&(vike_model::InstrumentKey::new(VENUE, symbol), PositionSide::Both)).copied()
}

/// `|a - b|` within `SCALE_TOLERANCE` of a SCALE the caller names (the cancelling terms' size).
fn close(a: f64, b: f64, scale: f64) -> bool {
    (a - b).abs() <= SCALE_TOLERANCE * scale
}

/// Two evaluations of ONE non-cancelling product: relative to their own size.
fn rel_close(a: f64, b: f64) -> bool {
    (a - b).abs() <= SCALE_TOLERANCE * a.abs().max(b.abs())
}

// ---- generators -------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Step {
    symbol: usize,
    side: i32,
    qty: f64,
    price: f64,
}

/// A fill on one of `nsym` symbols. Quantities are small whole numbers so that adds, partial
/// reduces, flips and exact closes all occur and every size is exact: position state then never
/// depends on rounding, only prices do.
fn step(nsym: usize) -> impl Strategy<Value = Step> {
    (0..nsym, prop_oneof![Just(1i32), Just(-1i32)], 1u8..=6, 0.5f64..500.0)
        .prop_map(|(symbol, side, q, px)| Step { symbol, side, qty: f64::from(q), price: px })
}

/// Account units per quote unit: yen-like, pound-like, near par, and exactly par.
fn any_rate() -> impl Strategy<Value = f64> {
    prop_oneof![
        4 => 1e-4f64..1e2,
        3 => (1.0f64 / 400.0)..(1.0f64 / 50.0),
        2 => 0.5f64..2.0,
        1 => Just(1.0f64),
    ]
}

fn unit() -> impl Strategy<Value = f64> {
    1e-2f64..1e3
}

fn any_value() -> impl Strategy<Value = ContractValue> {
    prop_oneof![unit().prop_map(ContractValue::linear), unit().prop_map(ContractValue::inverse)]
}

// ---- law 1: identity --------------------------------------------------------------------------

/// Every ledger field and every valuation read of two accounts, to the bit.
fn same_ledger(a: &Account, b: &Account) -> Check {
    prop_assert_eq!(a.positions.len(), b.positions.len());
    for ((ka, pa), (kb, pb)) in a.positions.iter().zip(b.positions.iter()) {
        prop_assert_eq!(ka, kb);
        prop_assert_eq!(pa.size.to_bits(), pb.size.to_bits());
        prop_assert_eq!(pa.average_price.to_bits(), pb.average_price.to_bits());
        prop_assert_eq!(pa.margin_mode, pb.margin_mode);
        prop_assert_eq!(pa.isolated_margin.map(f64::to_bits), pb.isolated_margin.map(f64::to_bits));
    }
    prop_assert_eq!(a.realized_pnl.to_bits(), b.realized_pnl.to_bits());
    prop_assert_eq!(a.closed_pnls.len(), b.closed_pnls.len());
    for (x, y) in a.closed_pnls.iter().zip(&b.closed_pnls) {
        prop_assert_eq!(x.to_bits(), y.to_bits());
    }
    prop_assert_eq!(a.balance.to_bits(), b.balance.to_bits());
    prop_assert_eq!(a.commissions_paid.to_bits(), b.commissions_paid.to_bits());
    prop_assert_eq!(a.funding_paid.to_bits(), b.funding_paid.to_bits());
    prop_assert_eq!(a.commissions_by_asset.len(), b.commissions_by_asset.len());
    for ((ka, x), (kb, y)) in a.commissions_by_asset.iter().zip(b.commissions_by_asset.iter()) {
        prop_assert_eq!(ka, kb);
        prop_assert_eq!(x.to_bits(), y.to_bits());
    }
    prop_assert_eq!(a.equity_all(1_000.0).to_bits(), b.equity_all(1_000.0).to_bits());
    let margin = |account: &Account| {
        account.margin_in_use_priced(|(k, _), _| account.mark_of(*k), |_, _| Some(0.05))
    };
    prop_assert_eq!(margin(a).to_bits(), margin(b).to_bits());
    let net = |account: &Account| account.net_notional_priced(|(k, _), _| account.mark_of(*k));
    prop_assert_eq!(net(a).to_bits(), net(b).to_bits());
    let gross = |account: &Account| account.gross_notional_priced(|(k, _), _| account.mark_of(*k));
    prop_assert_eq!(gross(a).to_bits(), gross(b).to_bits());
    Ok(())
}

proptest! {
    /// LAW 1. A random fill sequence (commissions and rebates, linear and inverse contracts) on a symbol quoted
    /// in the account's currency folds to the same bits whether or not the account also holds a
    /// foreign-quoted symbol it never trades. A LINEAR contract's commissions are in the account's currency or
    /// in none; a commission in a third currency is the one thing a foreign symbol on the book changes for it
    /// (it converts at the book's rate, F3: `quote_money`'s test owns that), but an INVERSE contract's
    /// coin commission keeps its own conversion, so the inverse run still draws every currency.
    #[test]
    fn a_symbol_quoted_in_the_account_currency_folds_bit_identically_beside_an_untouched_foreign_one(
        value in any_value(),
        foreign_unit in unit(),
        foreign_rate in any_rate(),
        steps in prop::collection::vec((step(1), -0.5f64..2.0, 0usize..4), 1..40),
    ) {
        let assets: &[&str] = if value.kind == NotionalKind::Inverse {
            &["", "USD", "JPY", "BNB"]
        } else {
            &["", "USD"]
        };
        let mut plain = account();
        plain.admit_contract_value("EURUSD", value);
        let mut with_fx = plain.clone();
        quote(&mut with_fx, "USDJPY", "JPY", foreign_unit, foreign_rate);
        mark(&mut with_fx, "USDJPY", 150.0);
        for (i, (s, commission, asset)) in steps.iter().enumerate() {
            let f = FillEvent {
                commission: *commission,
                commission_asset: vike_model::Asset::from_word(assets[*asset % assets.len()]),
                ..fill(i, "EURUSD", s.side, s.qty, s.price)
            };
            prop_assert_eq!(plain.apply_fill(&f), with_fx.apply_fill(&f));
            mark(&mut plain, "EURUSD", s.price);
            mark(&mut with_fx, "EURUSD", s.price);
        }
        same_ledger(&plain, &with_fx)?;
        prop_assert_eq!(with_fx.commissions_unconverted(), 0);
    }
}

// ---- law 2: relabel invariance ----------------------------------------------------------------

proptest! {
    /// LAW 2. A JPY-quoted linear symbol at constant `r` and an account-quoted symbol with every
    /// price (fills and marks) multiplied by `r` agree on realized PnL, every closed PnL, equity,
    /// margin in use and both notionals. Sizes do not depend on a price, so they are bit-equal.
    #[test]
    fn a_foreign_quoted_symbol_books_what_the_relabelled_account_quoted_one_books(
        u in unit(),
        r in any_rate(),
        steps in prop::collection::vec(step(1), 1..40),
        m in 0.5f64..500.0,
    ) {
        let mut fx_account = account();
        quote(&mut fx_account, "XYZJPY", "JPY", u, r);
        let mut loc_account = account();
        loc_account.admit_contract_value("XYZJPY", ContractValue::linear(u));
        let mut scale = 0.0;
        for (i, s) in steps.iter().enumerate() {
            fx_account.apply_fill(&fill(i, "XYZJPY", s.side, s.qty, s.price));
            loc_account.apply_fill(&fill(i, "XYZJPY", s.side, s.qty, s.price * r));
            scale += s.qty * s.price * u * r;
        }
        mark(&mut fx_account, "XYZJPY", m);
        mark(&mut loc_account, "XYZJPY", m * r);
        let f = position(&fx_account, "XYZJPY").expect("a fill leaves a row");
        let l = position(&loc_account, "XYZJPY").expect("a fill leaves a row");
        prop_assert_eq!(f.size.to_bits(), l.size.to_bits());
        prop_assert!(close(f.average_price * r, l.average_price, l.average_price.abs()), "avg {} vs {}", f.average_price * r, l.average_price);
        let scale_all = scale + f.size.abs() * m * u * r;
        prop_assert!(
            close(fx_account.realized_pnl, loc_account.realized_pnl, scale),
            "realized {} vs {}", fx_account.realized_pnl, loc_account.realized_pnl
        );
        prop_assert_eq!(fx_account.closed_pnls.len(), loc_account.closed_pnls.len());
        for (x, y) in fx_account.closed_pnls.iter().zip(&loc_account.closed_pnls) {
            prop_assert!(close(*x, *y, scale), "closed {x} vs {y}");
        }
        let (ef, el) = (fx_account.equity_all(0.0), loc_account.equity_all(0.0));
        prop_assert!(close(ef, el, scale_all), "equity {ef} vs {el}");
        let margin = |a: &Account| {
            a.margin_in_use_priced(|(k, _), _| a.mark_of(*k), |_, _| Some(0.05))
        };
        prop_assert!(rel_close(margin(&fx_account), margin(&loc_account)));
        let net = |a: &Account| a.net_notional_priced(|(k, _), _| a.mark_of(*k));
        prop_assert!(rel_close(net(&fx_account), net(&loc_account)));
        let gross = |a: &Account| a.gross_notional_priced(|(k, _), _| a.mark_of(*k));
        prop_assert!(rel_close(gross(&fx_account), gross(&loc_account)));
    }
}

// ---- law 3: round trip in two currencies ------------------------------------------------------

const SYMS: [(&str, &str); 2] = [("USDJPY", "JPY"), ("EURGBP", "GBP")];

/// The textbook position fold, written from the formulas and not from `compute_fill`: whole-number
/// quantities keep every size exact, so only the average price carries rounding.
#[derive(Debug, Clone, Copy, Default)]
struct Oracle {
    size: f64,
    avg: f64,
}

impl Oracle {
    /// `(closed quantity, entry average, sign of the position closed)` when the fill closes any.
    fn fold(&mut self, side: i32, qty: f64, px: f64) -> Option<(f64, f64, f64)> {
        let delta = f64::from(side) * qty;
        if self.size == 0.0 {
            *self = Oracle { size: delta, avg: px };
            return None;
        }
        if (self.size > 0.0) == (delta > 0.0) {
            let n = self.size + delta;
            self.avg = (self.avg * self.size.abs() + px * qty) / n.abs();
            self.size = n;
            return None;
        }
        let sign = if self.size > 0.0 { 1.0 } else { -1.0 };
        let closed = qty.min(self.size.abs());
        let entry = self.avg;
        let remaining = self.size.abs() - closed;
        if remaining > 0.0 {
            self.size = sign * remaining;
        } else if qty > closed {
            *self = Oracle { size: delta.signum() * (qty - closed), avg: px };
        } else {
            *self = Oracle::default();
        }
        Some((closed, entry, sign))
    }
}

type Leg = (Step, Option<f64>, Option<f64>);

struct Played {
    account: Account,
    /// The oracle's realized PnL, and the size of the terms it sums.
    oracle: f64,
    scale: f64,
    /// Per closing fill, in order: the oracle's PnL and its own scale.
    closes: Vec<(f64, f64)>,
}

/// Fold `legs` on an account holding both symbols. Before a fill, either currency's rate may be
/// refreshed to `r0 * factor` (always inside the jump cap, always newer, always fresh).
fn play(units: [f64; 2], r0: [f64; 2], legs: &[Leg]) -> Played {
    let mut account_under_test = account();
    for (k, (symbol, currency)) in SYMS.iter().enumerate() {
        quote(&mut account_under_test, symbol, currency, units[k], r0[k]);
    }
    let mut rate = r0;
    let mut oracle = [Oracle::default(); 2];
    let mut out = Played { account: account(), oracle: 0.0, scale: 0.0, closes: Vec::new() };
    for (i, (s, rj, rg)) in legs.iter().enumerate() {
        let t = NOW + 1_000 * (i as i64 + 1);
        for (k, factor) in [rj, rg].into_iter().enumerate() {
            if let Some(f) = factor {
                rate[k] = r0[k] * f;
                let sent = account_under_test.admit_quoted(
                    SYMS[k].0.into(),
                    ccy(SYMS[k].1),
                    None,
                    Some((rate[k], t)),
                    ccy(ACCOUNT_CURRENCY),
                    t,
                );
                assert_eq!(sent, Ok(()), "a refresh inside the step cap is taken");
            }
        }
        account_under_test.apply_fill(&fill(i, SYMS[s.symbol].0, s.side, s.qty, s.price));
        if let Some((closed, entry, sign)) = oracle[s.symbol].fold(s.side, s.qty, s.price) {
            let pnl = closed * sign * (s.price - entry) * units[s.symbol] * rate[s.symbol];
            let scale = closed * (s.price.abs() + entry.abs()) * units[s.symbol] * rate[s.symbol];
            out.oracle += pnl;
            out.scale += scale;
            out.closes.push((pnl, scale));
        }
    }
    out.account = account_under_test;
    out
}

fn many_legs() -> impl Strategy<Value = Vec<Leg>> {
    prop::collection::vec(
        (step(2), prop::option::of(0.85f64..1.17), prop::option::of(0.85f64..1.17)),
        1..40,
    )
}

proptest! {
    /// LAW 3a. Each closing fill converts at the rate in force when it folds: the account's realized
    /// PnL, and every entry of `closed_pnls`, equal the oracle's sum of
    /// `closed · (exit - entry average) · unit · rate`.
    #[test]
    fn realized_pnl_converts_each_closing_fill_at_its_own_rate_at_fold(
        units in [unit(), unit()],
        r0 in [any_rate(), any_rate()],
        legs in many_legs(),
    ) {
        let p = play(units, r0, &legs);
        prop_assert!(
            close(p.account.realized_pnl, p.oracle, p.scale),
            "realized {} vs oracle {}", p.account.realized_pnl, p.oracle
        );
        prop_assert_eq!(p.account.closed_pnls.len(), p.closes.len());
        for (got, (want, scale)) in p.account.closed_pnls.iter().zip(&p.closes) {
            prop_assert!(close(*got, *want, *scale), "closed {got} vs oracle {want}");
        }
    }

    /// LAW 3b. With the rates held constant (a refresh at the same rate is a no-op) the two-currency
    /// account is the two single-currency accounts: every closed PnL and every position bit for bit,
    /// the total up to the order the same terms are added in.
    #[test]
    fn at_constant_rates_the_total_is_the_sum_of_the_single_currency_runs(
        units in [unit(), unit()],
        r0 in [any_rate(), any_rate()],
        steps in prop::collection::vec((step(2), any::<bool>(), any::<bool>()), 1..40),
    ) {
        let mut both = account();
        let mut solo = [account(), account()];
        for (k, (symbol, currency)) in SYMS.iter().enumerate() {
            quote(&mut both, symbol, currency, units[k], r0[k]);
            quote(&mut solo[k], symbol, currency, units[k], r0[k]);
        }
        let mut closes: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
        for (i, (s, rj, rg)) in steps.iter().enumerate() {
            let t = NOW + 1_000 * (i as i64 + 1);
            for (k, again) in [rj, rg].into_iter().enumerate() {
                if *again {
                    let sent = both.admit_quoted(SYMS[k].0.into(), ccy(SYMS[k].1), None, Some((r0[k], t)), ccy(ACCOUNT_CURRENCY), t);
                    prop_assert_eq!(sent, Ok(()));
                }
            }
            let f = fill(i, SYMS[s.symbol].0, s.side, s.qty, s.price);
            let before = both.closed_pnls.len();
            both.apply_fill(&f);
            if both.closed_pnls.len() > before {
                closes[s.symbol].push(*both.closed_pnls.last().expect("it just grew"));
            }
            solo[s.symbol].apply_fill(&f);
        }
        let mut scale = 0.0;
        for (k, (symbol, _)) in SYMS.iter().enumerate() {
            prop_assert_eq!(closes[k].len(), solo[k].closed_pnls.len());
            for (x, y) in closes[k].iter().zip(&solo[k].closed_pnls) {
                prop_assert_eq!(x.to_bits(), y.to_bits());
                scale += y.abs();
            }
            let (a, b) = (position(&both, symbol), position(&solo[k], symbol));
            prop_assert_eq!(a.map(|p| p.size.to_bits()), b.map(|p| p.size.to_bits()));
            prop_assert_eq!(a.map(|p| p.average_price.to_bits()), b.map(|p| p.average_price.to_bits()));
        }
        let sum = solo[0].realized_pnl + solo[1].realized_pnl;
        // The same terms added in another order: the bound is the size of the terms, not of the sum.
        prop_assert!(close(both.realized_pnl, sum, scale), "{} vs {}", both.realized_pnl, sum);
    }

    /// LAW 3c (commissions, the rule in `Account::fx_commission`). On a foreign-quoted symbol a commission stated in
    /// the account's currency or in none is booked as stated, one stated in the symbol's quote
    /// currency is booked times that symbol's rate, one in a THIRD currency the book holds a rate for
    /// (GBP, the quote of a second symbol) is booked times THAT rate, and one in a third currency the
    /// book has no rate for is left out of the ledger (counted, never booked at par); the per-asset
    /// tally keeps the venue's raw number.
    #[test]
    fn a_commission_is_booked_in_the_account_currency_or_not_at_all(
        u in unit(),
        r in any_rate(),
        r_gbp in any_rate(),
        commission in -0.5f64..2.0,
        asset in 0usize..5,
        s in step(1),
    ) {
        const ASSETS: [&str; 5] = ["", ACCOUNT_CURRENCY, "JPY", "BNB", "GBP"];
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r);
        quote(&mut a, "EURGBP", "GBP", u, r_gbp);
        let f = FillEvent {
            commission,
            commission_asset: vike_model::Asset::from_word(ASSETS[asset]),
            ..fill(0, "USDJPY", s.side, s.qty, s.price)
        };
        a.apply_fill(&f);
        let (booked, left_out) = match asset {
            0 | 1 => (commission, 0),
            2 => (commission * r, 0),
            4 => (commission * r_gbp, 0),
            _ => (0.0, 1),
        };
        prop_assert_eq!(a.balance.to_bits(), (0.0 - booked).to_bits());
        prop_assert_eq!(a.commissions_paid.to_bits(), (0.0 + booked).to_bits());
        prop_assert_eq!(a.commissions_unconverted(), left_out);
        if asset != 0 {
            let key = vike_model::Asset::from_word(ASSETS[asset]).expect("a non-empty asset");
            let raw = a.commissions_by_asset.get(&key).copied();
            prop_assert_eq!(raw.map(f64::to_bits), Some((0.0 + commission).to_bits()));
        }
    }
}

/// The oracle of law 3 can tell the rate in force when a fill folds from the rate the position was
/// opened at: a crafted run where they differ by 20% books the CLOSE-time number, and the entry-rate
/// number is further from it than the tolerance (so law 3a would fail on a book that used it).
#[test]
fn the_round_trip_oracle_separates_the_close_time_rate_from_the_entry_rate() {
    let (u, r1) = (100.0, 0.0075);
    let r2 = r1 * 1.2;
    let mut a = account();
    quote(&mut a, "USDJPY", "JPY", u, r1);
    a.apply_fill(&fill(0, "USDJPY", 1, 4.0, 100.0));
    let sent = a.admit_quoted(
        "USDJPY".into(),
        ccy("JPY"),
        None,
        Some((r2, NOW + 1_000)),
        ccy(ACCOUNT_CURRENCY),
        NOW + 1_000,
    );
    assert_eq!(sent, Ok(()));
    a.apply_fill(&fill(1, "USDJPY", -1, 4.0, 110.0));
    let at_close = 4.0 * 10.0 * u * r2;
    let at_entry = 4.0 * 10.0 * u * r1;
    assert!(close(a.realized_pnl, at_close, at_close.abs()));
    assert!(!close(a.realized_pnl, at_entry, at_entry.abs()));
}

// ---- law 4: order independence ----------------------------------------------------------------

const THREE: [(&str, &str); 3] = [("USDJPY", "JPY"), ("EURGBP", "GBP"), ("USDCHF", "CHF")];

/// `(factor on the base rate, age in ms at NOW)` of one refresh.
type Refresh = (f64, i64);

fn refreshes() -> impl Strategy<Value = Vec<Refresh>> {
    prop::collection::vec((0.3f64..3.0, 0i64..110_000), 0..5)
}

/// Three currencies admitted in a fixed order, so only the REFRESHES differ between two runs.
fn three(r0: [f64; 3]) -> Account {
    let mut a = account();
    for (k, (symbol, currency)) in THREE.iter().enumerate() {
        let first = Some((r0[k], NOW - 119_000));
        let value = Some(ContractValue::linear(10.0 + k as f64));
        assert_eq!(
            a.admit_quoted(
                (*symbol).into(),
                ccy(currency),
                value,
                first,
                ccy(ACCOUNT_CURRENCY),
                NOW
            ),
            Ok(())
        );
    }
    a
}

/// Merge the three per-currency sequences into one stream, `picks` choosing whose turn it is
/// (a currency with nothing left yields its turn). Each currency's own order is kept.
fn interleave(sequences: &[Vec<Refresh>; 3], picks: &[usize]) -> Vec<(usize, Refresh)> {
    let total: usize = sequences.iter().map(Vec::len).sum();
    let mut next = [0usize; 3];
    let mut out = Vec::with_capacity(total);
    let mut p = 0;
    while out.len() < total {
        let mut c = picks.get(p).copied().unwrap_or(0) % 3;
        p += 1;
        while next[c] == sequences[c].len() {
            c = (c + 1) % 3;
        }
        out.push((c, sequences[c][next[c]]));
        next[c] += 1;
    }
    out
}

type Outcomes = [Vec<Result<(), &'static str>>; 3];

fn deliver(r0: [f64; 3], stream: &[(usize, Refresh)]) -> (Account, Outcomes) {
    let mut a = three(r0);
    let mut outcomes: Outcomes = Default::default();
    for (c, (factor, age)) in stream {
        let sent = a.admit_quoted(
            THREE[*c].0.into(),
            ccy(THREE[*c].1),
            None,
            Some((r0[*c] * factor, NOW - age)),
            ccy(ACCOUNT_CURRENCY),
            NOW,
        );
        outcomes[*c].push(sent);
    }
    (a, outcomes)
}

proptest! {
    /// LAW 4a. Refreshes of different currencies commute: any interleaving that keeps each
    /// currency's own order ends in the same grid bits, the same snapshot and the same per-refresh
    /// verdicts (accepted, kept, or jump-refused and remembered).
    #[test]
    fn refreshes_of_different_currencies_commute(
        r0 in (any_rate(), any_rate(), any_rate()),
        sequences in (refreshes(), refreshes(), refreshes()),
        picks in prop::collection::vec(0usize..3, 0..30),
    ) {
        let r0 = [r0.0, r0.1, r0.2];
        let sequences = [sequences.0, sequences.1, sequences.2];
        let in_blocks: Vec<(usize, Refresh)> =
            sequences.iter().enumerate().flat_map(|(c, v)| v.iter().map(move |r| (c, *r))).collect();
        let (a, out_a) = deliver(r0, &in_blocks);
        let (b, out_b) = deliver(r0, &interleave(&sequences, &picks));
        prop_assert_eq!(out_a, out_b);
        for (k, row) in a.contract_value_grid().iter() {
            let other = b.contract_value_of_key(k.into());
            prop_assert_eq!(row.kind, other.kind);
            prop_assert_eq!(row.per_unit.to_bits(), other.per_unit.to_bits());
        }
        prop_assert_eq!(a.quote_rate_table(NOW), b.quote_rate_table(NOW));
        prop_assert_eq!(a.snapshot(), b.snapshot());
    }

    /// LAW 4b. For one currency, whatever order refreshes arrive in, the one with the newest `as_of`
    /// stands, and it is written into EVERY symbol quoted in that currency.
    #[test]
    fn for_one_currency_the_newest_as_of_wins_whatever_the_arrival_order(
        (u1, u2) in (unit(), unit()),
        r0 in any_rate(),
        (factors, order) in prop::collection::vec(0.85f64..1.17, 1..8).prop_flat_map(|fs| {
            let n = fs.len();
            (Just(fs), Just((0..n).collect::<Vec<usize>>()).prop_shuffle())
        }),
    ) {
        let as_of0 = NOW - 119_000;
        let mut a = account();
        for (symbol, u) in [("S1", u1), ("S2", u2)] {
            let first = Some((r0, as_of0));
            let value = Some(ContractValue::linear(u));
            prop_assert_eq!(a.admit_quoted(symbol.into(), ccy("JPY"), value, first, ccy(ACCOUNT_CURRENCY), NOW), Ok(()));
        }
        for &i in &order {
            let sent = Some((r0 * factors[i], as_of0 + 1_000 * (i as i64 + 1)));
            prop_assert_eq!(a.admit_quoted("S1".into(), ccy("JPY"), None, sent, ccy(ACCOUNT_CURRENCY), NOW), Ok(()));
        }
        let newest = factors.len() - 1;
        let want = r0 * factors[newest];
        let (_, rows) = a.quote_rate_table(NOW);
        prop_assert_eq!(rows.len(), 1);
        prop_assert_eq!(rows[0].rate.to_bits(), want.to_bits());
        prop_assert_eq!(rows[0].as_of_ms, as_of0 + 1_000 * (newest as i64 + 1));
        for (symbol, u) in [("S1", u1), ("S2", u2)] {
            prop_assert_eq!(a.contract_value_of_key(symbol.into()).per_unit.to_bits(), (u * want).to_bits());
        }
    }

    /// LAW 4c. A refresh between two fills never changes what the first one booked, nor a position,
    /// the balance or an earlier closed PnL; the second fill converts at the new rate.
    #[test]
    fn a_refresh_between_two_fills_never_changes_what_the_first_one_booked(
        u in unit(),
        r1 in any_rate(),
        f in 0.85f64..1.17,
        dir in prop_oneof![Just(1i32), Just(-1i32)],
        held in 3u8..=9,
        first_close in 1u8..=2,
        (entry, exit1, exit2) in (0.5f64..500.0, 0.5f64..500.0, 0.5f64..500.0),
    ) {
        let (held, first_close) = (f64::from(held), f64::from(first_close));
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r1);
        a.apply_fill(&fill(0, "USDJPY", dir, held, entry));
        a.apply_fill(&fill(1, "USDJPY", -dir, first_close, exit1));
        let sign = f64::from(dir);
        let want1 = first_close * sign * (exit1 - entry) * u * r1;
        let scale1 = first_close * (exit1.abs() + entry.abs()) * u * r1;
        prop_assert!(close(a.realized_pnl, want1, scale1), "{} vs {}", a.realized_pnl, want1);
        let (realized, closed, balance) = (a.realized_pnl, a.closed_pnls.clone(), a.balance);
        let held_row = position(&a, "USDJPY").expect("still open");

        let r2 = r1 * f;
        let sent = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((r2, NOW + 1_000)), ccy(ACCOUNT_CURRENCY), NOW + 1_000);
        prop_assert_eq!(sent, Ok(()));
        prop_assert_eq!(a.realized_pnl.to_bits(), realized.to_bits());
        prop_assert_eq!(a.balance.to_bits(), balance.to_bits());
        prop_assert_eq!(a.closed_pnls.len(), closed.len());
        for (x, y) in a.closed_pnls.iter().zip(&closed) {
            prop_assert_eq!(x.to_bits(), y.to_bits());
        }
        let after = position(&a, "USDJPY").expect("still open");
        prop_assert_eq!(after.size.to_bits(), held_row.size.to_bits());
        prop_assert_eq!(after.average_price.to_bits(), held_row.average_price.to_bits());

        a.apply_fill(&fill(2, "USDJPY", -dir, held - first_close, exit2));
        let want2 = (held - first_close) * sign * (exit2 - entry) * u * r2;
        let scale2 = (held - first_close) * (exit2.abs() + entry.abs()) * u * r2;
        prop_assert_eq!(a.closed_pnls.len(), 2);
        prop_assert_eq!(a.closed_pnls[0].to_bits(), closed[0].to_bits());
        prop_assert!(close(a.closed_pnls[1], want2, scale2), "{} vs {}", a.closed_pnls[1], want2);
    }
}

#[path = "quote_rate_engine_property_tests.rs"]
mod engine_laws;
