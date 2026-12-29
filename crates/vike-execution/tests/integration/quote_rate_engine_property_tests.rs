//! Laws 5 to 7 of `quote_rate_property_tests` (its module doc), on an engine: fail closed,
//! orientation and the snapshot. Its failure-persistence seed sits beside this file.

use super::*;
use std::collections::BTreeSet;
use vike_execution::testing::RecordingClient;
use vike_execution::{
    AdmitOutcome, DEFAULT_QUOTE_RATE_TTL_MS, Engine, EngineSnapshot, EngineSnapshotAccount,
    EventBusFold, EventBusOutbox, EventHandler, MAX_QUOTE_RATE_STEP, SymbolAdmission, state_hash,
};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType, RiskLimits, SymbolGrid};
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

// ---- law 5: fail closed -----------------------------------------------------------------------

fn engine(now_ms: i64) -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits {
        tick_size: Some(0.01),
        lot_size: Some(1.0),
        deny_unadmitted_symbols: true,
        ..RiskLimits::new()
    };
    let mut e = Engine::new(
        account(),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        MOUNTED,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.quote_asset = vike_model::Asset::from_word(ACCOUNT_CURRENCY).expect("an asset");
    e.now_ms = now_ms;
    e
}

/// A complete admission of `symbol` quoted in the account's own currency, seeded with a mark.
fn admission(symbol: &str) -> SymbolAdmission {
    SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
        symbol: symbol.into(),
        grid: SymbolGrid { tick_size: Some(0.01), lot_size: Some(1.0), ..SymbolGrid::default() },
        contract_value: None,
        initial_mark: Some(100.0),
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }
}

fn foreign_adm(symbol: &str, currency: &str, unit: f64, rate: f64, as_of: i64) -> SymbolAdmission {
    SymbolAdmission {
        contract_value: Some(ContractValue::linear(unit)),
        quote_currency: vike_model::currency_asset(currency),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(as_of),
        ..admission(symbol)
    }
}

fn order(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    reduce_only: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty,
        order_type: OrderType::Limit,
        price: Some(100.0),
        reduce_only,
        timestamp: 1,
        ..Default::default()
    }
}

/// The reason the gate denied `req` at `now_ms`, or `None` when it let the order through to the
/// client. Exactly one of the two must happen.
fn verdict(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    req: &OrderRequest,
    now_ms: i64,
) -> Option<String> {
    let mut outbox = EventBusOutbox::default();
    let sent = e.client.submissions.len();
    e.submit_order(req, now_ms, &mut outbox);
    let denied: Vec<String> = std::mem::take(&mut outbox.0)
        .into_iter()
        .filter_map(|event| match event {
            Event::OrderDenied(d) => Some(vike_execution::testing::said(
                d.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )),
            _ => None,
        })
        .collect();
    match denied.as_slice() {
        [] => {
            assert_eq!(
                e.client.submissions.len(),
                sent + 1,
                "an undenied order reaches the client"
            );
            None
        }
        [one] => {
            assert_eq!(e.client.submissions.len(), sent, "a denied order never reaches the client");
            Some(one.clone())
        }
        many => panic!("one order, several denials: {many:?}"),
    }
}

/// Give `symbol` a long position of `qty` (folded straight into the account, the way a venue fill
/// would be).
fn hold(e: &mut Engine<RecordingClient<OrderSessions>>, symbol: &str, qty: f64) {
    e.account.apply_fill(&fill(900, symbol, 1, qty, 100.0));
}

proptest! {
    /// LAW 5a. A rate older than the window denies every order that is not a covered reduce, with
    /// the reason `quote-rate-stale`; a covered reduce (and everything at an age inside the window)
    /// goes through. The boundary is exact: age == window is fresh, one ms more is stale.
    #[test]
    fn a_rate_that_has_aged_out_denies_every_opening_order_and_no_covered_reduce(
        u in unit(),
        r in any_rate(),
        held in 2u8..=9,
        age in prop_oneof![
            Just(0i64),
            Just(DEFAULT_QUOTE_RATE_TTL_MS),
            Just(DEFAULT_QUOTE_RATE_TTL_MS + 1),
            0i64..400_000,
        ],
        reduce_only in any::<bool>(),
    ) {
        let mut e = engine(NOW);
        prop_assert_eq!(e.admit_symbol(&foreign_adm("USDJPY", "JPY", u, r, NOW)), AdmitOutcome::Admitted);
        let held = f64::from(held);
        hold(&mut e, "USDJPY", held);
        let at = NOW + age;
        let open = verdict(&mut e, &order("o1", "USDJPY", 1, 1.0, false), at);
        let flip = verdict(&mut e, &order("o2", "USDJPY", -1, held + 1.0, false), at);
        let reduce = verdict(&mut e, &order("o3", "USDJPY", -1, 1.0, reduce_only), at);
        if age > DEFAULT_QUOTE_RATE_TTL_MS {
            prop_assert_eq!(open.as_deref(), Some("quote-rate-stale"));
            prop_assert_eq!(flip.as_deref(), Some("quote-rate-stale"));
        } else {
            prop_assert_eq!(open, None);
            prop_assert_eq!(flip, None);
        }
        prop_assert_eq!(reduce, None, "a stale rate must never trap a position");
    }

    /// LAW 5b. A rate refused as a jump leaves the standing rate and the valuation exactly where
    /// they were and does NOT renew it: a stream of jump offers (each a fresh, distinct rate, so none
    /// is "the same rate sent again") cannot keep the symbol tradable once the standing rate ages out.
    #[test]
    fn a_stream_of_jump_refusals_neither_moves_nor_renews_the_standing_rate(
        u in unit(),
        r in any_rate(),
        big in 1.5001f64..1e3,
        down in any::<bool>(),
        n in 1usize..20,
    ) {
        let mut e = engine(NOW);
        prop_assert_eq!(e.admit_symbol(&foreign_adm("USDJPY", "JPY", u, r, NOW)), AdmitOutcome::Admitted);
        hold(&mut e, "USDJPY", 3.0);
        let value = e.account.contract_value_of_key("USDJPY".into());
        let leg = e.account.quote_leg("USDJPY".into(), NOW);
        for i in 0..n {
            e.now_ms = NOW + 1_000 * (i as i64 + 1);
            let step = big * 1.01f64.powi(i as i32);
            let wild = if down { r / step } else { r * step };
            let out = e.admit_symbol(&foreign_adm("USDJPY", "JPY", u, wild, e.now_ms));
            prop_assert_eq!(out, AdmitOutcome::Refused("quote-rate-jump"));
            let after = e.account.contract_value_of_key("USDJPY".into());
            prop_assert_eq!(after.per_unit.to_bits(), value.per_unit.to_bits());
            prop_assert_eq!(after.kind, value.kind);
            let now = e.account.quote_leg("USDJPY".into(), NOW);
            prop_assert_eq!(now.0.to_bits(), leg.0.to_bits());
        }
        let (_, rows) = e.account.quote_rate_table(e.now_ms);
        prop_assert_eq!(rows[0].as_of_ms, NOW, "a refused offer renews nothing");
        prop_assert_eq!(rows[0].rate.to_bits(), r.to_bits());
        let at = NOW + DEFAULT_QUOTE_RATE_TTL_MS + 1;
        e.now_ms = at;
        let open = verdict(&mut e, &order("o1", "USDJPY", 1, 1.0, false), at);
        prop_assert_eq!(open.as_deref(), Some("quote-rate-stale"));
        prop_assert_eq!(verdict(&mut e, &order("o2", "USDJPY", -1, 1.0, true), at), None);
    }
}

/// Every way an admission can fail on the rate (or the currency), with the word the engine owes.
#[derive(Debug, Clone, Copy)]
enum Bad {
    RateAbsent,
    AsOfAbsent,
    Nan,
    PosInf,
    NegInf,
    Zero,
    Negative,
    Tiny,
    Huge,
    StaleOnArrival,
    CurrencyAbsent,
    /// Only a FIRST admission can overflow the product: against a standing rate the jump cap speaks
    /// first (a 1e11 rate is a jump from any rate a test holds).
    Overflow,
    /// Only a symbol already held can have its currency changed.
    CurrencyChanged,
    CurrencyIsAccount,
}

/// The refusals both a first admission and a refresh meet.
const SHARED: [Bad; 11] = [
    Bad::RateAbsent,
    Bad::AsOfAbsent,
    Bad::Nan,
    Bad::PosInf,
    Bad::NegInf,
    Bad::Zero,
    Bad::Negative,
    Bad::Tiny,
    Bad::Huge,
    Bad::StaleOnArrival,
    Bad::CurrencyAbsent,
];

fn first_admission_kinds() -> Vec<Bad> {
    let mut all = SHARED.to_vec();
    all.push(Bad::Overflow);
    all
}

fn held_symbol_kinds() -> Vec<Bad> {
    let mut all = SHARED.to_vec();
    all.extend([Bad::CurrencyChanged, Bad::CurrencyIsAccount]);
    all
}

fn bad_admission(kind: Bad, symbol: &str, u: f64, r: f64) -> (SymbolAdmission, &'static str) {
    let ok = foreign_adm(symbol, "JPY", u, r, NOW);
    let with_rate = |x: f64| SymbolAdmission { quote_rate: Some(x), ..ok.clone() };
    match kind {
        Bad::RateAbsent => (SymbolAdmission { quote_rate: None, ..ok.clone() }, "no-quote-rate"),
        Bad::AsOfAbsent => (SymbolAdmission { rate_as_of_ms: None, ..ok.clone() }, "no-quote-rate"),
        Bad::Nan => (with_rate(f64::NAN), "no-quote-rate"),
        Bad::PosInf => (with_rate(f64::INFINITY), "no-quote-rate"),
        Bad::NegInf => (with_rate(f64::NEG_INFINITY), "no-quote-rate"),
        Bad::Zero => (with_rate(0.0), "no-quote-rate"),
        Bad::Negative => (with_rate(-r), "no-quote-rate"),
        Bad::Tiny => (with_rate(1e-13), "no-quote-rate"),
        Bad::Huge => (with_rate(1e13), "no-quote-rate"),
        Bad::StaleOnArrival => (
            SymbolAdmission {
                rate_as_of_ms: Some(NOW - DEFAULT_QUOTE_RATE_TTL_MS - 1),
                ..ok.clone()
            },
            "quote-rate-stale",
        ),
        Bad::Overflow => (
            SymbolAdmission {
                contract_value: Some(ContractValue::linear(1e300)),
                quote_rate: Some(1e11),
                ..ok.clone()
            },
            "quote-rate-range",
        ),
        Bad::CurrencyAbsent => {
            (SymbolAdmission { quote_currency: None, ..ok.clone() }, "quote-currency-missing")
        }
        Bad::CurrencyChanged => (
            SymbolAdmission { quote_currency: vike_model::Asset::from_word("EUR"), ..ok.clone() },
            "quote-currency-changed",
        ),
        Bad::CurrencyIsAccount => (
            SymbolAdmission {
                quote_currency: vike_model::Asset::from_word(ACCOUNT_CURRENCY),
                ..ok.clone()
            },
            "quote-currency-changed",
        ),
    }
}

proptest! {
    /// LAW 5c. A first admission with a missing, invalid, stale or unrepresentable rate (or no
    /// currency) is refused with its word, writes NOTHING, and leaves a symbol the engine does not
    /// accept, holds no row, reads as the unlisted default (never a foreign value at par), has its
    /// orders denied and its fills dropped.
    #[test]
    fn a_refused_first_admission_admits_nothing_and_values_nothing_at_par(
        kind in prop::sample::select(first_admission_kinds()),
        u in unit(),
        r in any_rate(),
    ) {
        let mut e = engine(NOW);
        let (adm, word) = bad_admission(kind, "USDJPY", u, r);
        let before = e.snapshot_state();
        prop_assert_eq!(e.admit_symbol(&adm), AdmitOutcome::Refused(word));
        prop_assert_eq!(e.snapshot_state(), before);
        prop_assert!(!e.accepts_symbol_key("USDJPY".into()));
        prop_assert!(e.extra_symbols().is_empty());
        prop_assert!(!e.account.has_foreign_quote());
        prop_assert!(!e.account.is_foreign_quoted("USDJPY".into()));
        prop_assert!(e.account.contract_value_grid().is_empty());
        prop_assert_eq!(e.account.contract_value_of_key("USDJPY".into()), e.account.contract_value_default());
        let denied = verdict(&mut e, &order("c1", "USDJPY", 1, 1.0, false), NOW);
        prop_assert_eq!(denied.as_deref(), Some("symbol-not-admitted"));
        let folded = e.on_event(&Event::Fill(fill(1, "USDJPY", 1, 1.0, 150.0)), &mut EventBusOutbox::default());
        prop_assert!(matches!(folded, EventBusFold::Dropped), "{folded:?}");
        prop_assert!(position(&e.account, "USDJPY").is_none());
    }

    /// LAW 5d. The same refusals against a symbol the engine already holds change nothing at all:
    /// the standing rate, the valuation and the snapshot are as they were, and a fresh opening order
    /// still passes while a stale one is denied exactly as before.
    #[test]
    fn a_refused_refresh_of_a_held_symbol_changes_nothing(
        kind in prop::sample::select(held_symbol_kinds()),
        u in unit(),
        r in any_rate(),
    ) {
        let mut e = engine(NOW);
        prop_assert_eq!(e.admit_symbol(&foreign_adm("USDJPY", "JPY", u, r, NOW)), AdmitOutcome::Admitted);
        hold(&mut e, "USDJPY", 3.0);
        let before = e.snapshot_state();
        let value = e.account.contract_value_of_key("USDJPY".into());
        let (adm, word) = bad_admission(kind, "USDJPY", u, r);
        prop_assert_eq!(e.admit_symbol(&adm), AdmitOutcome::Refused(word));
        prop_assert_eq!(e.snapshot_state(), before);
        prop_assert_eq!(e.account.contract_value_of_key("USDJPY".into()), value);
        prop_assert!(e.accepts_symbol_key("USDJPY".into()));
        prop_assert_eq!(verdict(&mut e, &order("o1", "USDJPY", 1, 1.0, false), NOW), None);
        let at = NOW + DEFAULT_QUOTE_RATE_TTL_MS + 1;
        let stale = verdict(&mut e, &order("o2", "USDJPY", 1, 1.0, false), at);
        prop_assert_eq!(stale.as_deref(), Some("quote-rate-stale"));
    }

    /// LAW 5e. A restored symbol whose currency has NO rate row is stale for ever: an opening order
    /// on it is refused at any age, and its rate reads as unusable, never as par.
    #[test]
    fn a_restored_symbol_with_no_rate_row_is_stale_for_ever(
        u in unit(),
        r in any_rate(),
        age in 0i64..1_000,
    ) {
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r);
        let mut snap = a.snapshot();
        snap.fx.as_mut().expect("a foreign symbol writes an fx table").rates.clear();
        let b = Account::restore(&snap).expect("the snapshot restores");
        prop_assert!(b.quote_leg("USDJPY".into(), NOW + age).1, "no rate is a stale rate");
        prop_assert!(b.quote_rate_of("USDJPY".into()).is_nan(), "no rate must not read as a number");
    }

    /// LAW 5f. A restored symbol whose rate row holds an UNUSABLE number (zero, negative, not
    /// finite, outside the representable band) is stale for ever too: `Account::rewrite_effective`
    /// documents it ("stale until it is admitted again with one"), and the alternative is a symbol
    /// valued in its own unit (the 150x defect) that still opens orders on a fresh `as_of`.
    #[test]
    fn a_restored_symbol_with_an_unusable_rate_is_stale_for_ever(
        u in unit(),
        r in any_rate(),
        bad in prop::sample::select(vec![
            0.0f64, -0.0, -1.0, -1e-9, 1e-13, 1e13, f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
        ]),
        age in 0i64..1_000,
    ) {
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r);
        let mut snap = a.snapshot();
        snap.fx.as_mut().expect("a foreign symbol writes an fx table").rates[0].rate = bad;
        let b = Account::restore(&snap).expect("the snapshot restores");
        prop_assert!(
            b.quote_leg("USDJPY".into(), NOW + age).1,
            "rate {bad} read back as {:?}: fresh, so an opening order would be admitted",
            b.quote_leg("USDJPY".into(), NOW + age)
        );
    }
}

// ---- law 6: orientation -----------------------------------------------------------------------

const BOOK: [&str; 6] = ["USD", "JPY", "GBP", "EUR", "CHF", "AUD"];

proptest! {
    /// LAW 6a (REPOINTED at the real admission path: it ran over a conversion table no production code
    /// called, so it proved nothing about the engine). For any two distinct currency codes and any
    /// usable rate, the rate `admit_quoted` takes IS account units per ONE unit of the quote currency, as
    /// the engine reads it back: `quote_rate_of`, the effective contract value (a unit of 1.0 times the
    /// rate) and the published table's currency all return it unchanged, bit for bit, and a symbol in
    /// the account's own currency stays at par beside it.
    #[test]
    fn an_admitted_rate_is_read_back_as_account_units_per_quote_unit(
        picks in Just((0..BOOK.len()).collect::<Vec<usize>>()).prop_shuffle(),
        r in any_rate(),
    ) {
        let (quote_ccy, account_ccy) = (BOOK[picks[0]], BOOK[picks[1]]);
        let mut account_under_test = account();
        let sent = account_under_test.admit_quoted("SYM".into(), ccy(quote_ccy), None, Some((r, NOW)), ccy(account_ccy), NOW);
        prop_assert_eq!(sent, Ok(()));
        prop_assert_eq!(account_under_test.quote_rate_of("SYM".into()).to_bits(), r.to_bits());
        prop_assert_eq!(account_under_test.contract_value_of_key("SYM".into()).per_unit.to_bits(), r.to_bits());
        prop_assert_eq!(account_under_test.quote_rate_table(NOW).0, account_ccy.to_string());
        prop_assert_eq!(account_under_test.quote_rate_of("ACCOUNT_QUOTED".into()), 1.0);
        prop_assert_eq!(account_under_test.contract_value_of_key("ACCOUNT_QUOTED".into()), account_under_test.contract_value_default());
    }

    /// LAW 6b. A rate sent in the wrong direction (`1/r` after `r`) for `r` outside `[1/1.5, 1.5]` is
    /// a step of at least 2.25x, so the jump cap refuses it; a single repeat of the good rate does
    /// not make it acceptable (the good rate clears the memory of the refused one), so alternating
    /// `flipped, good, flipped, good, ...` never moves the standing rate by a bit.
    #[test]
    fn a_flipped_rate_is_refused_and_a_repeat_of_the_good_rate_never_lets_it_in(
        u in unit(),
        r in prop_oneof![1e-4f64..0.66, 1.51f64..1e3],
        rounds in 1usize..10,
    ) {
        let flipped = 1.0 / r;
        prop_assert!(r.max(flipped) / r.min(flipped) > MAX_QUOTE_RATE_STEP);
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r);
        let value = a.contract_value_of_key("USDJPY".into());
        for i in 0..rounds {
            let t = NOW + 2_000 * (i as i64 + 1);
            let bad = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((flipped, t - 1_000)), ccy(ACCOUNT_CURRENCY), t);
            prop_assert_eq!(bad, Err("quote-rate-jump"));
            prop_assert_eq!(a.quote_rate_of("USDJPY".into()).to_bits(), r.to_bits());
            let good = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((r, t)), ccy(ACCOUNT_CURRENCY), t);
            prop_assert_eq!(good, Ok(()));
            prop_assert_eq!(a.quote_rate_of("USDJPY".into()).to_bits(), r.to_bits());
            prop_assert_eq!(a.contract_value_of_key("USDJPY".into()).per_unit.to_bits(), value.per_unit.to_bits());
            let pending = a.snapshot().fx.expect("an fx table").rates[0].pending;
            prop_assert_eq!(pending, None, "the good rate clears what the refused one left");
        }
    }

    /// LAW 6c (the other half of the cap's contract, pinned). The SAME jump sent twice in a row is a
    /// real move and is taken: the cap is a defence against ONE wrong rate, not against a sustained
    /// one, so two consecutive flipped rates DO get in. That is why orientation is the node's rate
    /// builder's to get right.
    #[test]
    fn the_same_jump_sent_twice_in_a_row_is_taken_as_a_real_move(
        u in unit(),
        r in prop_oneof![1e-4f64..0.66, 1.51f64..1e3],
        wobble in -5e-4f64..5e-4,
    ) {
        let flipped = 1.0 / r;
        let mut a = account();
        quote(&mut a, "USDJPY", "JPY", u, r);
        let first = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((flipped, NOW + 1_000)), ccy(ACCOUNT_CURRENCY), NOW + 1_000);
        prop_assert_eq!(first, Err("quote-rate-jump"));
        let again = flipped * (1.0 + wobble);
        let second = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((again, NOW + 2_000)), ccy(ACCOUNT_CURRENCY), NOW + 2_000);
        prop_assert_eq!(second, Ok(()));
        prop_assert_eq!(a.quote_rate_of("USDJPY".into()).to_bits(), again.to_bits());
    }

    /// LAW 6d (a stated LIMIT, pinned). For `r` inside `[1/sqrt(1.5), sqrt(1.5)]` the flipped rate
    /// `1/r` is a step of at most 1.5x, so the engine takes it: it CANNOT detect an inverted rate
    /// near par (USDCHF, EURGBP...). The node's rate builder is the orientation test home for that
    /// band; nothing in the engine can see it.
    #[test]
    fn a_flipped_rate_near_par_is_taken_because_the_engine_cannot_see_it(
        u in unit(),
        r in 0.8206f64..1.2186,
    ) {
        let flipped = 1.0 / r;
        let mut a = account();
        quote(&mut a, "USDCHF", "CHF", u, r);
        let sent = a.admit_quoted("USDCHF".into(), ccy("CHF"), None, Some((flipped, NOW + 1_000)), ccy(ACCOUNT_CURRENCY), NOW + 1_000);
        prop_assert_eq!(sent, Ok(()));
        prop_assert_eq!(a.quote_rate_of("USDCHF".into()).to_bits(), flipped.to_bits());
    }
}

/// The 150x golden, end to end: USDJPY on a USD account with `1 USD = 150 JPY`, so the rate is `1/150`
/// (account units per yen) and the 150 of the pair's own price is the WRONG orientation (the bridges'
/// one rule is `vike_model::AccountPerQuote::of_mid`, pinned there). Sent through the real admission path, the right one makes 100,000 units at 150 worth 100,000 USD (not
/// 15,000,000) and a 0.10 move realize 100,000 · 0.10 / 150 = 66.67 USD (not 10,000); the wrong one,
/// through the same door, is 22,500x off, so a swapped orientation can never pass as rounding.
#[test]
fn usdjpy_orientation_is_account_units_per_quote_unit() {
    let r = 1.0 / 150.0;
    let wrong = 150.0;
    let mut w = account();
    assert_eq!(
        w.admit_quoted(
            "USDJPY".into(),
            ccy("JPY"),
            None,
            Some((wrong, NOW)),
            ccy(ACCOUNT_CURRENCY),
            NOW
        ),
        Ok(())
    );
    w.apply_fill(&fill(0, "USDJPY", 1, 100_000.0, 150.0));
    mark(&mut w, "USDJPY", 150.0);
    let swapped = w.gross_notional_priced(|(k, _), _| w.mark_of(*k));
    assert!(
        rel_close(swapped, 100_000.0 * 150.0 * 150.0),
        "the flipped rate is 22,500x: {swapped}"
    );
    let mut a = account();
    assert_eq!(
        a.admit_quoted(
            "USDJPY".into(),
            ccy("JPY"),
            None,
            Some((r, NOW)),
            ccy(ACCOUNT_CURRENCY),
            NOW
        ),
        Ok(())
    );
    a.apply_fill(&fill(0, "USDJPY", 1, 100_000.0, 150.0));
    mark(&mut a, "USDJPY", 150.0);
    let notional = a.gross_notional_priced(|(k, _), _| a.mark_of(*k));
    assert!(rel_close(notional, 100_000.0), "{notional}");
    a.apply_fill(&fill(1, "USDJPY", -1, 100_000.0, 150.10));
    let want = 100_000.0 * 0.10 / 150.0;
    // 150.10 - 150.0 is 0.09999999999999432 in binary, 6e-14 off 0.10: inside SCALE_TOLERANCE.
    assert!(rel_close(a.realized_pnl, want), "{} vs {want}", a.realized_pnl);
    assert!(a.realized_pnl < 100.0, "the unconverted number is 10,000");
}

/// All or nothing across siblings: a refresh taken for one symbol that would push a SIBLING quoted in
/// the same currency out of the representable range is refused whole, and the symbol it was sent for
/// is not written either (no half-updated currency).
#[test]
fn a_refresh_that_overflows_a_sibling_is_refused_and_writes_nothing() {
    let mut a = account();
    let first = |unit: f64| Some(ContractValue::linear(unit));
    // S1's effective unit is 1.5e300 · 1e8 = 1.5e308, just under f64::MAX (1.797e308).
    assert_eq!(
        a.admit_quoted(
            "S1".into(),
            ccy("JPY"),
            first(1.5e300),
            Some((1e8, NOW)),
            ccy(ACCOUNT_CURRENCY),
            NOW
        ),
        Ok(())
    );
    assert_eq!(
        a.admit_quoted(
            "S2".into(),
            ccy("JPY"),
            first(1.0),
            Some((1e8, NOW)),
            ccy(ACCOUNT_CURRENCY),
            NOW
        ),
        Ok(())
    );
    let before = a.snapshot();
    // A 1.2x step is inside the cap; S1 would become 1.8e308, which is not a number.
    let sent = a.admit_quoted(
        "S2".into(),
        ccy("JPY"),
        None,
        Some((1.2e8, NOW + 1_000)),
        ccy(ACCOUNT_CURRENCY),
        NOW + 1_000,
    );
    assert_eq!(sent, Err("quote-rate-range"));
    assert_eq!(a.snapshot(), before);
}

// ---- law 7: snapshot --------------------------------------------------------------------------

const FSYMS: [&str; 4] = ["F1", "F2", "F3", "F4"];
const CURRENCY3: [&str; 3] = ["JPY", "GBP", "CHF"];

#[derive(Debug, Clone)]
enum Op {
    Fill(Step),
    Refresh { currency: usize, factor: f64 },
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => step(5).prop_map(Op::Fill),
        1 => (0usize..3, 0.85f64..1.17).prop_map(|(currency_value, factor)| Op::Refresh { currency: currency_value, factor }),
    ]
}

proptest! {
    /// LAW 7a. Restore of a snapshot with an fx table reproduces the EFFECTIVE grid exactly (same
    /// kind, bit-equal `per_unit`, every symbol) whatever mix of linear and inverse foreign symbols,
    /// rates and fills built it; re-snapshotting is equal, the JSON round trip is equal, the rate
    /// table and every symbol's `quote_leg` read the same, and the next fill folds to the same bits.
    #[test]
    fn a_restore_reproduces_the_effective_grid_and_resnapshots_equal(
        local in any_value(),
        specs in prop::collection::vec((0usize..3, any::<bool>(), unit()), 4),
        r0 in (any_rate(), any_rate(), any_rate()),
        ops in prop::collection::vec(op(), 0..40),
        next in step(5),
    ) {
        let r0 = [r0.0, r0.1, r0.2];
        let mut a = account();
        a.admit_contract_value("LOCAL", local);
        for (symbol, (currency_value, inverse, u)) in FSYMS.iter().zip(&specs) {
            let base = if *inverse { ContractValue::inverse(*u) } else { ContractValue::linear(*u) };
            let sent = a.admit_quoted((*symbol).into(), ccy(CURRENCY3[*currency_value]), Some(base), Some((r0[*currency_value], NOW)), ccy(ACCOUNT_CURRENCY), NOW);
            prop_assert_eq!(sent, Ok(()));
        }
        let names = ["LOCAL", "F1", "F2", "F3", "F4"];
        let mut t = NOW;
        for (i, o) in ops.iter().enumerate() {
            t += 1_000;
            match o {
                Op::Fill(s) => {
                    a.apply_fill(&fill(i, names[s.symbol], s.side, s.qty, s.price));
                    mark(&mut a, names[s.symbol], s.price);
                }
                Op::Refresh { currency: currency_value, factor } => {
                    if let Some(symbol) = FSYMS.iter().zip(&specs).find(|(_, s)| s.0 == *currency_value).map(|(n, _)| n) {
                        let sent = a.admit_quoted((*symbol).into(), ccy(CURRENCY3[*currency_value]), None, Some((r0[*currency_value] * factor, t)), ccy(ACCOUNT_CURRENCY), t);
                        prop_assert_eq!(sent, Ok(()));
                    }
                }
            }
        }
        let snap = a.snapshot();
        let mut b = Account::restore(&snap).expect("the snapshot restores");
        let grid = a.contract_value_grid();
        prop_assert_eq!(grid.len(), b.contract_value_grid().len());
        for (k, row) in grid.iter() {
            let got = b.contract_value_of_key(k.into());
            prop_assert_eq!(got.kind, row.kind, "{}", k);
            prop_assert_eq!(got.per_unit.to_bits(), row.per_unit.to_bits(), "{}", k);
        }
        prop_assert_eq!(b.snapshot(), snap.clone());
        let json = serde_json::to_string(&snap).expect("a snapshot serializes");
        let back: EngineSnapshotAccount = serde_json::from_str(&json).expect("and reads back");
        prop_assert_eq!(&back, &snap);
        prop_assert_eq!(a.quote_rate_table(t), b.quote_rate_table(t));
        for name in names {
            let (x, y) = (a.quote_leg(name.into(), t + 500), b.quote_leg(name.into(), t + 500));
            prop_assert_eq!(x.0.to_bits(), y.0.to_bits());
            prop_assert_eq!(x.1, y.1);
        }
        prop_assert_eq!(a.equity_all(0.0).to_bits(), b.equity_all(0.0).to_bits());
        let f = fill(1_000, names[next.symbol], next.side, next.qty, next.price);
        a.apply_fill(&f);
        b.apply_fill(&f);
        prop_assert_eq!(a.realized_pnl.to_bits(), b.realized_pnl.to_bits());
        prop_assert_eq!(a.closed_pnls.len(), b.closed_pnls.len());
        prop_assert_eq!(a.positions.len(), b.positions.len());
        for ((ka, pa), (kb, pb)) in a.positions.iter().zip(b.positions.iter()) {
            prop_assert_eq!(ka, kb);
            prop_assert_eq!(pa.size.to_bits(), pb.size.to_bits());
            prop_assert_eq!(pa.average_price.to_bits(), pb.average_price.to_bits());
        }
    }
}

fn keys(v: &serde_json::Value) -> BTreeSet<String> {
    v.as_object().expect("a JSON object").keys().cloned().collect()
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

/// The keys an `EngineSnapshotAccount` wrote before the multi-currency field existed.
fn account_keys(inverse: bool) -> BTreeSet<String> {
    let mut all = set(&[
        "venue",
        "mult",
        "mult_default",
        "balance_mode",
        "positions",
        "realized_pnl",
        "closed_pnls",
        "balance",
        "balances_by_asset",
        "marks",
        "funding_paid",
        "commissions_paid",
        "commissions_by_asset",
    ]);
    if inverse {
        all.insert("inverse".to_string());
    }
    all
}

proptest! {
    /// LAW 7b. An account that never held a foreign-quoted symbol serializes exactly the keys it did
    /// before the feature (no `fx`), whatever it folded; so does one that only had foreign
    /// admissions REFUSED.
    #[test]
    fn an_account_without_a_foreign_symbol_writes_no_fx_key(
        value in any_value(),
        steps in prop::collection::vec((step(1), -0.5f64..2.0), 1..40),
    ) {
        let mut a = account();
        a.admit_contract_value("EURUSD", value);
        for (i, (s, commission)) in steps.iter().enumerate() {
            let f = FillEvent { commission: *commission, ..fill(i, "EURUSD", s.side, s.qty, s.price) };
            a.apply_fill(&f);
            mark(&mut a, "EURUSD", s.price);
        }
        let refused = a.admit_quoted("USDJPY".into(), ccy("JPY"), None, Some((f64::NAN, NOW)), ccy(ACCOUNT_CURRENCY), NOW);
        prop_assert_eq!(refused, Err("no-quote-rate"));
        let snap = a.snapshot();
        prop_assert!(snap.fx.is_none());
        let json = serde_json::to_string(&snap).expect("serializes");
        let tree: serde_json::Value = serde_json::from_str(&json).expect("parses");
        prop_assert_eq!(keys(&tree), account_keys(value.kind == NotionalKind::Inverse));
        prop_assert!(!json.contains("\"fx\""), "{json}");
    }
}

#[derive(Debug, Clone)]
enum EOp {
    Admit { symbol: usize, factor: f64, dt: i64 },
    Fill(Step),
}

fn eop() -> impl Strategy<Value = EOp> {
    prop_oneof![
        3 => (0usize..4, 0.85f64..1.17, 0i64..30_000)
            .prop_map(|(symbol, factor, dt)| EOp::Admit { symbol, factor, dt }),
        3 => step(4).prop_map(EOp::Fill),
    ]
}

const ESYMS: [&str; 4] = ["E0", "E1", "E2", "E3"];

/// An engine fed `ops`: E0 is quoted in JPY and E1 in GBP (each admission refreshes its rate), E2 and
/// E3 are quoted in the account's currency (E3 says so, E2 says nothing); fills fold for every symbol
/// the engine accepts. `include_foreign` leaves E0 and E1 as plain symbols.
fn run_engine(
    ops: &[EOp],
    r0: [f64; 2],
    include_foreign: bool,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine(NOW);
    let admission_of = |symbol: usize, factor: f64, now: i64| -> SymbolAdmission {
        match symbol {
            0 if include_foreign => foreign_adm("E0", "JPY", 1_000.0, r0[0] * factor, now),
            1 if include_foreign => foreign_adm("E1", "GBP", 100.0, r0[1] * factor, now),
            3 => SymbolAdmission {
                quote_currency: vike_model::Asset::from_word(ACCOUNT_CURRENCY),
                ..admission("E3")
            },
            2 => SymbolAdmission {
                contract_value: Some(ContractValue::linear(10.0)),
                ..admission("E2")
            },
            other => admission(ESYMS[other]),
        }
    };
    for (i, o) in ops.iter().enumerate() {
        match o {
            EOp::Admit { symbol, factor, dt } => {
                e.now_ms += dt;
                let now = e.now_ms;
                e.admit_symbol(&admission_of(*symbol, *factor, now));
            }
            EOp::Fill(s) => {
                let name = ESYMS[s.symbol];
                if e.accepts_symbol_key(name.into()) {
                    let event = Event::Fill(fill(i, name, s.side, s.qty, s.price));
                    e.on_event(&event, &mut EventBusOutbox::default());
                }
            }
        }
    }
    e
}

proptest! {
    /// LAW 7c. The engine round trip: whatever admissions, refreshes (accepted or refused) and fills
    /// built it, `from_snapshot` of its snapshot snapshots equal, hashes equal, survives the JSON
    /// round trip the journal gives it, and values every symbol with the same bits.
    #[test]
    fn an_engine_with_foreign_symbols_survives_snapshot_restore_and_the_journal_json(
        r0 in (any_rate(), any_rate()),
        ops in prop::collection::vec(eop(), 0..30),
    ) {
        let e = run_engine(&ops, [r0.0, r0.1], true);
        let snap = e.snapshot_state();
        let back = Engine::from_snapshot(&snap, RecordingClient::<OrderSessions>::default(), &vike_order_sessions::test_support::table()).expect("the snapshot restores");
        prop_assert_eq!(back.snapshot_state(), snap.clone());
        prop_assert_eq!(vike_order_sessions::test_support::in_table(|| state_hash(&[back.snapshot_state()])), vike_order_sessions::test_support::in_table(|| state_hash(std::slice::from_ref(&snap))));
        let json = serde_json::to_string(&snap).expect("serializes");
        let parsed: EngineSnapshot = serde_json::from_str(&json).expect("reads back");
        prop_assert_eq!(&parsed, &snap);
        for name in ESYMS {
            let (x, y) = (e.account.contract_value_of_key(name.into()), back.account.contract_value_of_key(name.into()));
            prop_assert_eq!(x.kind, y.kind);
            prop_assert_eq!(x.per_unit.to_bits(), y.per_unit.to_bits());
        }
        prop_assert_eq!(back.quote_asset.word(), ACCOUNT_CURRENCY);
        prop_assert_eq!(e.account.quote_rate_table(e.now_ms), back.account.quote_rate_table(e.now_ms));
    }

    /// LAW 7d. An engine that only ever admitted symbols quoted in its own currency writes no `fx`
    /// key anywhere: the engine snapshot keeps exactly its pre-feature keys and so does the account.
    #[test]
    fn an_engine_without_a_foreign_symbol_serializes_with_no_fx_key(
        r0 in (any_rate(), any_rate()),
        ops in prop::collection::vec(eop(), 0..30),
    ) {
        let e = run_engine(&ops, [r0.0, r0.1], false);
        let snap = e.snapshot_state();
        prop_assert!(snap.account.fx.is_none());
        let mut tree = serde_json::to_value(&snap).expect("serializes");
        // Bare fills with no wrap: the FSM set's difference from the account's, written while not empty.
        let account_only = tree.as_object_mut().expect("an object").remove("account_only_trade_ids");
        prop_assert_eq!(account_only.is_some(), !snap.seen_trade_ids.is_empty());
        prop_assert_eq!(
            keys(&tree),
            set(&[
                "venue",
                "symbol",
                "quote_asset",
                "reduce_only_on_close",
                "extra_symbols",
                "trading_state",
                "limits",
                "gate_order_times",
                "registry",
                "account",
                "seen_trade_ids",
                "seen_liquidation_ids",
                "dropped_terminal_on_live",
                "equity_seed",
                "collect_applied_fills",
                "now_ms",
            ])
        );
        prop_assert_eq!(keys(&tree["account"]), account_keys(false));
        prop_assert!(!serde_json::to_string(&snap).expect("serializes").contains("\"fx\""));
    }
}
