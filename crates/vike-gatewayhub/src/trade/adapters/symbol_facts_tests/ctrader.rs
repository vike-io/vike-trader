//! ctrader: the account's own symbol list fenced by its deposit currency, and the quoted answer with its ledger stamp.

use super::*;

// --- ctrader: the account's own symbol list, fenced by its deposit currency ---------------------

/// A ctrader row: `symbol` quoted in `quote`, a forex pair (`fx`) or an index CFD, on a volume grid whose
/// minimum is `min`.
fn ctrader_row(symbol: &str, base: &str, quote: &str, fx: bool, min: f64) -> Instrument {
    use vike_model::{ContractCfdUnderlying, ContractFx};
    if fx {
        let fx = Contract::Fx(ContractFx {
            pip_size: Some(0.0001),
            lot_size: None,
            swap_long: None,
            swap_short: None,
        });
        return ctrader_instrument(symbol, base, quote, fx, min);
    }
    ctrader_cfd_row(symbol, base, quote, ContractCfdUnderlying::Index, min)
}

/// A ctrader CFD row of the broker's asset class `kind` (a measured class or not).
fn ctrader_cfd_row(
    symbol: &str,
    base: &str,
    quote: &str,
    kind: vike_model::ContractCfdUnderlying,
    min: f64,
) -> Instrument {
    use vike_model::{ContractCfd, ContractCfdExpiry, ContractCfdProduct};
    let contract = Contract::Cfd(ContractCfd {
        underlying_kind: kind,
        underlying: None,
        product: ContractCfdProduct::Cfd,
        expiry: ContractCfdExpiry::Unknown,
        margin_rate: None,
        swap_long: None,
        swap_short: None,
    });
    ctrader_instrument(symbol, base, quote, contract, min)
}

fn ctrader_instrument(
    symbol: &str,
    base: &str,
    quote: &str,
    contract: Contract,
    min: f64,
) -> Instrument {
    Instrument::new(Venue::Ctrader, symbol, base, quote, contract).with_properties(
        SymbolProperties {
            tick_size: 0.00001,
            step_size: 1000.0,
            min_qty: min,
            max_qty: 100_000_000.0,
            ..Default::default()
        },
    )
}

/// The account's listing, under the broker's names; the USER names the facts are asked by (decision 0290) are
/// `EURUSD`, `GBPJPY`, `NOMUSD` (the broker's `NOMIN`, a pair with no minimum), `US500.CFD` and `WHEAT.CFD`.
fn ctrader_rows() -> Vec<Instrument> {
    vec![
        ctrader_row("EURUSD", "EUR", "USD", true, 1000.0),
        ctrader_row("GBPJPY", "GBP", "JPY", true, 1000.0),
        ctrader_row("NOMIN", "NOM", "USD", true, 0.0),
        ctrader_row("US500", "US500", "USD", false, 1.0),
        // A dated futures wrapper (the broker's `Futures Commodities` class): a class nobody measured.
        ctrader_cfd_row("Wheat_H6", "WHEAT", "USD", vike_model::ContractCfdUnderlying::Other, 1.0),
    ]
}

/// **Hold the ctrader kept list every test of this binary reads** (`vike_catalog::hold_kept_list`): the bridge's spec
/// reads the USER name a fact is asked by through its kept row to the broker's name the listing keys (decision 0290).
/// [`ctrader_rows`] and the two crosses some tests add, the account's listing as the datahub keeps it. Process-wide and
/// the tests run as threads, so every caller holds THESE rows; a second call changes nothing.
fn hold_ctrader_kept_rows() {
    let mut rows = ctrader_rows();
    rows.push(ctrader_row("GBPEUR", "GBP", "EUR", true, 1000.0));
    rows.push(ctrader_row("EURGBP", "EUR", "GBP", true, 1000.0));
    vike_catalog::hold_kept_list("ctrader", rows);
}

/// A lister that serves `(deposit, rows)` and counts how often the account was asked.
fn ctrader_lister(deposit: &str, rows: Vec<Instrument>) -> (CurrencyLister, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let deposit = deposit.to_string();
    let lister: CurrencyLister = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok((deposit.clone(), rows.clone()))
    });
    (lister, calls)
}

/// ctrader's account-listed facts: the generic per-account facts over the bridge's spec (its plain fence is
/// `vike_ctrader::catalog::any_symbol_refusal`, its converting one `quoted_symbol_refusal`), with the kept list its
/// spec reads a USER name through held ([`hold_ctrader_kept_rows`]).
fn ctrader_facts() -> SymbolPropertiesCacheAccountListed<
    vike_ctrader::symbol_properties::SymbolPropertiesAccountSpecCtrader,
> {
    hold_ctrader_kept_rows();
    SymbolPropertiesCacheAccountListed::default()
}

/// A forex pair quoted in the account's deposit currency is answered from the account's OWN listing, on
/// its own grid, linear (`contract_value` None), asked by its USER name (decision 0290: read without case, the
/// broker's name off its kept row); the broker's own name of a CFD (`US500`, the user name `US500.CFD`) is no user
/// name and is refused in words; and one listing serves every ask meanwhile.
#[test]
fn ctrader_answers_a_deposit_quoted_forex_pair_by_its_user_name() {
    let (lister, calls) = ctrader_lister("USD", ctrader_rows());
    let facts = ctrader_facts();
    let eur = facts.facts("EURUSD", Arc::clone(&lister)).expect("a USD-quoted pair");
    assert_eq!((eur.properties.tick_size, eur.properties.step_size), (0.00001, 1000.0));
    assert_eq!(eur.properties.min_qty, 1000.0, "the row's own minimum travels");
    assert_eq!(eur.contract_value, None, "forex in the deposit currency: linear, multiplier 1");
    facts.facts("eurusd", Arc::clone(&lister)).expect("the user name, typed without case");
    let wire = facts.facts("US500", Arc::clone(&lister)).expect_err("the broker's name");
    assert!(wire.reason.contains("`US500` is no user name of a ctrader instrument"), "{wire}");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one listing session for every ask");
}

/// **The lister holds the account's grant, so nothing keeps it past the ask**: after an answered ask, a
/// kept-listing ask and a failed ask, the only holder of what the lister captured is the test.
#[test]
fn ctrader_drops_the_lister_when_the_ask_returns() {
    let grant = Arc::new(());
    let holding = |inner: CurrencyLister| -> CurrencyLister {
        let grant = Arc::clone(&grant);
        Arc::new(move || {
            std::hint::black_box(&grant);
            inner()
        })
    };
    let (served, calls) = ctrader_lister("USD", ctrader_rows());
    let facts = ctrader_facts();
    facts.facts("EURUSD", holding(Arc::clone(&served))).expect("answered");
    assert_eq!(Arc::strong_count(&grant), 1, "the lister is dropped after a listing ask");
    facts.facts("EURUSD", holding(served)).expect("kept listing");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second ask is served from the kept listing");
    assert_eq!(Arc::strong_count(&grant), 1, "and after an ask that read nothing");

    let failing: CurrencyLister = Arc::new(|| Err("ctrader symbols: auth refused".to_string()));
    ctrader_facts().facts("EURUSD", holding(failing)).expect_err("failed");
    assert_eq!(Arc::strong_count(&grant), 1, "and after a failed ask");
}

/// **A CFD of a MEASURED class is answered like a forex pair** (metals, indices, oil and commodities, crypto:
/// `vike_ctrader::catalog::MEASURED_CFD_CLASSES`): the account's own listing, the row's own grid and minimum,
/// linear with a multiplier of 1 (`contract_value` None) because one unit of volume is `volume / 100` of the
/// symbol's own unit (measured on the demo account, 2026-10-26). The same row on a different quote currency
/// is refused as a pair is. Asked by its USER name `US500.CFD` (decision 0290), the broker's `US500` off its kept row.
#[test]
fn ctrader_answers_a_measured_cfd_class_like_a_forex_pair() {
    let (lister, _) = ctrader_lister("USD", ctrader_rows());
    let facts = ctrader_facts();
    let us500 = facts.facts("US500.CFD", Arc::clone(&lister)).expect("an index CFD in USD");
    assert_eq!(us500.properties.min_qty, 1.0, "the row's own minimum travels");
    assert_eq!(us500.contract_value, None, "measured: linear, multiplier 1");
    assert_eq!(us500.quote_currency, None, "quoted in the deposit currency: nothing to convert");
    let (eur, _) = ctrader_lister("EUR", ctrader_rows());
    let why = ctrader_facts().facts("US500.CFD", eur).expect_err("USD index, EUR account");
    assert!(why.reason.contains("quoted in USD but this account's currency is EUR"), "{why}");
}

/// Every refusal names its cause, and none is transient (a verdict, not a retry): another quote currency,
/// a CFD of a class nobody measured (a mixed-case dated future, the broker's `Wheat_H6`), a missing minimum volume.
#[test]
fn ctrader_refuses_another_currency_an_unmeasured_cfd_and_a_missing_minimum_by_name() {
    let (lister, _) = ctrader_lister("USD", ctrader_rows());
    let facts = ctrader_facts();
    for (symbol, needle) in [
        ("GBPJPY", "quoted in JPY but this account's currency is USD"),
        ("WHEAT.CFD", "Wheat_H6 is a CFD of a class this adapter does not know"),
        ("NOMUSD", "no minimum volume"),
    ] {
        let why = facts.facts(symbol, Arc::clone(&lister)).expect_err(symbol);
        assert!(why.reason.contains(needle), "{symbol}: {why}");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::Verdict, "{symbol}: a verdict: {why}");
    }
}

/// The fence follows the ACCOUNT's currency: on a EUR account the USD-quoted pair is refused, and the
/// EUR-quoted one is the admitted kind.
#[test]
fn ctrader_fences_on_the_accounts_own_deposit_currency() {
    let mut rows = ctrader_rows();
    rows.push(ctrader_row("GBPEUR", "GBP", "EUR", true, 1000.0));
    let (lister, _) = ctrader_lister("EUR", rows);
    let facts = ctrader_facts();
    let why = facts.facts("EURUSD", Arc::clone(&lister)).expect_err("USD quote, EUR account");
    assert!(why.reason.contains("quoted in USD but this account's currency is EUR"), "{why}");
    facts.facts("GBPEUR", lister).expect("a EUR-quoted pair on a EUR account");
}

/// A failed listing is the lister's own words, transient (never a verdict about the instrument).
#[test]
fn ctrader_listing_failure_is_transient_and_a_public_list_never_answers_ctrader() {
    let failing: CurrencyLister = Arc::new(|| Err("ctrader symbols: auth refused".to_string()));
    let err = ctrader_facts().facts("EURUSD", failing).expect_err("failed");
    assert!(err.reason.starts_with("ctrader: ") && err.reason.contains("auth refused"), "{err}");
    assert_eq!(err.code, SymbolPropertiesRefusalCode::ListUnavailable, "{err}");

    // A PUBLIC source (no account behind it) must not answer ctrader from whatever rows it was given:
    // the currency fence is the account's.
    let (list, calls) = counting(ctrader_rows());
    let public =
        SymbolPropertiesCache::new(list).facts("ctrader", "EURUSD").expect_err("not served");
    assert_eq!(public, verdict(NOT_ANSWERED));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// **A session-costing source remembers its failure for the long keep time**: ctrader's listing is a whole
/// authenticated session, so an outage must not dial one every 30 s. The default is `SESSION_FAILED_TTL`
/// (five minutes, longer than the public sources' `FAILED_TTL`): two asks make ONE session; a zero keep
/// time (the plumbing's proof that the knob is the one in use) asks again.
#[test]
fn ctrader_remembers_a_failed_listing_for_the_session_keep_time() {
    use super::super::{FAILED_TTL, SESSION_FAILED_TTL};
    assert!(SESSION_FAILED_TTL >= Duration::from_secs(300) && SESSION_FAILED_TTL > FAILED_TTL);
    let sessions = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&sessions);
    let failing: CurrencyLister = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        Err("ctrader symbols: auth refused".to_string())
    });
    let facts = ctrader_facts();
    facts.facts("EURUSD", Arc::clone(&failing)).expect_err("down");
    facts.facts("EURUSD", Arc::clone(&failing)).expect_err("the remembered failure");
    assert_eq!(sessions.load(Ordering::SeqCst), 1, "one session for two asks");

    let forgetful = SymbolPropertiesCacheAccountListed::<
        vike_ctrader::symbol_properties::SymbolPropertiesAccountSpecCtrader,
    >::with_failed_ttl(Duration::ZERO);
    forgetful.facts("EURUSD", Arc::clone(&failing)).expect_err("down");
    forgetful.facts("EURUSD", failing).expect_err("down again");
    assert_eq!(sessions.load(Ordering::SeqCst), 3, "a zero keep time dials again");
}

/// **A credential swap under one label is a different account**: the per-account map hands out the SAME
/// facts while the fingerprint is unchanged and FRESH ones (a new listing, a new currency) when it moves;
/// another label, and an account with no fingerprint, are their own entries.
#[test]
fn a_changed_credential_fingerprint_gets_fresh_facts() {
    hold_ctrader_kept_rows();
    let by_account = PerAccount::<
        SymbolPropertiesCacheAccountListed<
            vike_ctrader::symbol_properties::SymbolPropertiesAccountSpecCtrader,
        >,
    >::default();
    let (usd, usd_calls) = ctrader_lister("USD", ctrader_rows());
    let (eur, eur_calls) = ctrader_lister("EUR", ctrader_rows());
    let facts = by_account.of("ALT", Some(1));
    facts.facts("EURUSD", Arc::clone(&usd)).expect("a USD account");
    assert!(
        Arc::ptr_eq(&facts, &by_account.of("ALT", Some(1))),
        "the same account keeps its facts"
    );
    by_account.of("ALT", Some(1)).facts("EURUSD", Arc::clone(&usd)).expect("kept listing");
    assert_eq!(usd_calls.load(Ordering::SeqCst), 1, "one listing for the account");

    let swapped = by_account.of("ALT", Some(2));
    assert!(!Arc::ptr_eq(&facts, &swapped), "a changed fingerprint is a new account");
    let why = swapped.facts("EURUSD", eur).expect_err("USD quote on a EUR account");
    assert!(why.reason.contains("currency is EUR"), "{why}");
    assert_eq!(eur_calls.load(Ordering::SeqCst), 1, "the new account listed once");
    assert!(!Arc::ptr_eq(&by_account.of("OTHER", Some(1)), &by_account.of("ALT", Some(1))));
    assert!(Arc::ptr_eq(&by_account.of("", None), &by_account.of("", None)));
}

// --- ctrader, for a node that converts a quote currency (decision 0183, phase 1) ------------------------------

/// A rate source over `(quote currency, account per quote)`, the composition's closure in miniature
/// (`TradeLaneBridge::account_listed_facts`): it is called as `(quote currency, deposit currency)`, answers `Ok(None)`
/// for the deposit currency, `Ok(Some(rate))` for a priced one and `Err` for one it holds no rate for. Counts
/// the asks and remembers the last `(quote, deposit)` pair it was asked.
type LastAsked = Arc<std::sync::Mutex<(String, String)>>;

fn ctrader_rates(
    table: &[(&str, f64)],
    as_of_ms: i64,
) -> (RateSource, Arc<AtomicUsize>, LastAsked) {
    let asked = Arc::new(AtomicUsize::new(0));
    let last = Arc::new(std::sync::Mutex::new((String::new(), String::new())));
    let (seen, seen_last) = (Arc::clone(&asked), Arc::clone(&last));
    let table: Vec<(String, f64)> = table.iter().map(|(c, r)| ((*c).to_string(), *r)).collect();
    let source: RateSource = Arc::new(move |quote: &str, deposit: &str| {
        seen.fetch_add(1, Ordering::SeqCst);
        *seen_last.lock().expect("last") = (quote.to_string(), deposit.to_string());
        if quote == deposit {
            return Ok(None);
        }
        match table.iter().find(|(c, _)| c == quote) {
            Some((c, r)) => Ok(Some(quote_rate(c, *r, as_of_ms))),
            None => Err(verdict(format!("ctrader: no rate for {quote} in {deposit}"))),
        }
    });
    (source, asked, last)
}

/// **The quoted answer**: a node that converts is answered a forex pair quoted in another currency with its
/// quote currency and the rate, in the orientation the engine takes (a yen is a FRACTION of a dollar), the
/// rate asked for EVERY ask (the listing is kept, the rate is not), the source called as `(the row's quote
/// currency, the deposit currency)`; a pair in the deposit currency is answered as before with no rate; and
/// the plain ask of the same account still refuses the foreign pair.
#[test]
fn ctrader_answers_a_foreign_quoted_pair_with_its_quote_currency_and_rate_to_a_node_that_converts()
{
    let (lister, calls) = ctrader_lister("USD", ctrader_rows());
    let (rate, asked, last) = ctrader_rates(&[("JPY", 1.0 / 150.0)], 1_700_000_000_000);
    let facts = ctrader_facts();

    let jpy =
        facts.facts_quoted("GBPJPY", Arc::clone(&lister), &rate).expect("a priced foreign pair");
    assert_eq!(jpy.quote_currency.as_ref().map(vike_model::Asset::word), Some("JPY"));
    assert_eq!(jpy.quote_rate, Some(1.0 / 150.0), "account units per ONE yen, never the inverse");
    assert_eq!(jpy.rate_as_of_ms, Some(1_700_000_000_000));
    assert_eq!(jpy.properties.min_qty, 1000.0, "the row's own grid travels");
    assert_eq!(jpy.contract_value, None, "the unit is 1: the engine multiplies the rate in");
    assert_eq!(*last.lock().expect("last"), ("JPY".to_string(), "USD".to_string()));

    let own = facts
        .facts_quoted("EURUSD", Arc::clone(&lister), &rate)
        .expect("quoted in the deposit currency");
    assert_eq!((&own.quote_currency, own.quote_rate, own.rate_as_of_ms), (&None, None, None));
    assert_eq!(asked.load(Ordering::SeqCst), 2, "the source is asked for every ask");
    facts.facts_quoted("GBPJPY", Arc::clone(&lister), &rate).expect("again");
    assert_eq!(
        asked.load(Ordering::SeqCst),
        3,
        "a rate is never served from the listing's keep time"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one listing session for all three asks");

    let plain = facts.facts("GBPJPY", lister).expect_err("the interim fence stands");
    assert!(plain.reason.contains("quoted in JPY but this account's currency is USD"), "{plain}");
}

/// The rate is judged against the ACCOUNT's deposit currency: on a EUR account the USD-quoted EURUSD is the
/// foreign one (rate asked as `(USD, EUR)`) and a EUR-quoted pair needs none.
#[test]
fn ctrader_converts_against_the_accounts_own_deposit_currency() {
    let mut rows = ctrader_rows();
    rows.push(ctrader_row("GBPEUR", "GBP", "EUR", true, 1000.0));
    let (lister, _) = ctrader_lister("EUR", rows);
    let (rate, asked, last) = ctrader_rates(&[("USD", 0.92)], 1);
    let facts = ctrader_facts();
    let usd = facts
        .facts_quoted("EURUSD", Arc::clone(&lister), &rate)
        .expect("a USD quote on a EUR account");
    assert_eq!(
        (usd.quote_currency.as_ref().map(vike_model::Asset::word), usd.quote_rate),
        (Some("USD"), Some(0.92))
    );
    assert_eq!(*last.lock().expect("last"), ("USD".to_string(), "EUR".to_string()));
    let own = facts.facts_quoted("GBPEUR", lister, &rate).expect("EUR quote");
    assert_eq!(own.quote_currency, None);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// **No rate, no admission**, and the fence's other clauses stand: a currency the source holds no rate for and
/// a source that fails each refuse the pair in the source's own words; a CFD of an unmeasured class and a missing
/// minimum volume are refused by name before the source is asked at all; the broker's own name is no user name and
/// names no row.
#[test]
fn ctrader_refuses_a_pair_it_cannot_price_and_keeps_the_other_clauses_of_the_fence() {
    let (lister, _) = ctrader_lister("USD", ctrader_rows());
    let facts = ctrader_facts();

    let (no_jpy, asked, _) = ctrader_rates(&[("GBP", 1.35)], 1);
    let why = facts.facts_quoted("GBPJPY", Arc::clone(&lister), &no_jpy).expect_err("no JPY rate");
    assert!(why.reason.contains("no rate for JPY in USD"), "{why}");
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    let failing: RateSource =
        Arc::new(|_: &str, _: &str| Err(verdict("ctrader: the venue is down")));
    let down = facts.facts_quoted("GBPJPY", Arc::clone(&lister), &failing).expect_err("down");
    assert_eq!(down, verdict("ctrader: the venue is down"));

    for (symbol, needle) in [("WHEAT.CFD", "Wheat_H6 is a CFD"), ("NOMUSD", "no minimum volume")] {
        let why = facts.facts_quoted(symbol, Arc::clone(&lister), &no_jpy).expect_err(symbol);
        assert!(why.reason.contains(needle), "{symbol}: {why}");
        assert_eq!(why.code, SymbolPropertiesRefusalCode::Verdict, "{symbol}: a verdict: {why}");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1, "a refused row never reaches the rate source");

    // The broker's own name is no user name (decision 0290): read as one, upper case, it names no row.
    let wire = facts.facts_quoted("Wheat_H6", lister, &no_jpy).expect_err("the broker's name");
    assert!(wire.reason.contains("no instrument WHEAT_H6"), "{wire}");
}

/// **A deposit currency the broker's asset list does not name no longer refuses the WHOLE listing** (owner ruling
/// 2026-10-19: "the account currency is what the venue API states; if the API does not state it, or the read
/// fails: USD"): the lenient listing hands `None`, the account's currency is the ruling's USD, ASSUMED and said at
/// `warn` once, and the account LISTS (a USD-quoted pair is answered, which the strict listing refused with
/// everything else) and PRICES a cross (EURGBP: quoted in sterling, rate asked as `(GBP, USD)`). A broker that
/// DOES name its deposit (here EUR) is answered exactly as before: the golden, no assumption, no line.
#[test]
fn ctrader_with_an_unnamed_deposit_lists_and_prices_a_cross_on_an_assumed_usd_ledger() {
    use super::super::super::assumed_currency::AssumedCurrencySaid;
    use super::super::super::assumed_currency::lister_currency;
    use vike_ctrader::symbol_properties::deposit_named;

    let said = Arc::new(AssumedCurrencySaid::default());
    let mut rows = ctrader_rows();
    rows.push(ctrader_row("EURGBP", "EUR", "GBP", true, 1000.0));
    rows.push(ctrader_row("GBPEUR", "GBP", "EUR", true, 1000.0));
    let lister = |deposit: Option<&'static str>, account: &'static str| -> CurrencyLister {
        let (said, rows) = (Arc::clone(&said), rows.clone());
        Arc::new(move || {
            lister_currency(
                &said,
                "ctrader",
                account,
                true,
                deposit_named(deposit.map(str::to_string)),
            )
            .map(|currency| (currency, rows.clone()))
        })
    };

    let unnamed = lister(None, "UNNAMED");
    let (rate, _, last) = ctrader_rates(&[("GBP", 1.35)], 7);
    let facts = ctrader_facts();
    let cross = facts
        .facts_quoted("EURGBP", Arc::clone(&unnamed), &rate)
        .expect("listed and priced on the assumed USD ledger");
    assert_eq!(
        (cross.quote_currency.as_ref().map(vike_model::Asset::word), cross.quote_rate),
        (Some("GBP"), Some(1.35))
    );
    assert_eq!(*last.lock().expect("last"), ("GBP".to_string(), "USD".to_string()));
    facts
        .facts_quoted("EURUSD", Arc::clone(&unnamed), &rate)
        .expect("a USD-quoted pair is listed too");
    // ... and said at `warn`, once for the account, with the broker's own reason (read on THIS thread: the
    // lookups above may run the lister anywhere, and the account's line is said once, so a second account
    // is the one observed)
    let (listing, events) = vike_log::capture::captured(|| {
        lister_currency(&said, "ctrader", "UNNAMED2", true, deposit_named(None))
    });
    assert_eq!(listing.expect("assumed"), "USD");
    let warned: Vec<&str> = events
        .iter()
        .filter(|e| e.level == tracing::Level::WARN)
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(warned.len(), 1, "{events:?}");
    assert!(
        warned[0].starts_with("ctrader account currency not reported by the venue: assuming USD")
            && warned[0].contains("does not name this account's deposit currency"),
        "{warned:?}"
    );

    // the golden: the broker names EUR, and EUR it stays
    let named = lister(Some("EUR"), "NAMED");
    let (rate, _, last) = ctrader_rates(&[("USD", 0.92)], 7);
    let facts = ctrader_facts();
    let usd = facts
        .facts_quoted("EURUSD", Arc::clone(&named), &rate)
        .expect("a USD quote on a named EUR account");
    assert_eq!(
        (usd.quote_currency.as_ref().map(vike_model::Asset::word), usd.quote_rate),
        (Some("USD"), Some(0.92))
    );
    assert_eq!(*last.lock().expect("last"), ("USD".to_string(), "EUR".to_string()));
    facts.facts_quoted("GBPEUR", named, &rate).expect("EUR-quoted: no rate");
}

/// **A converted answer STATES the ledger its rate is in** (review 2, HIGH-1 (a)): oanda's facts stamp
/// `SymbolPropertiesWire::account_currency` with the currency the listing (and so the rate) was read in, for a symbol quoted
/// in another currency AND for one quoted in the account's own, so the node, which holds the engine at the
/// currency it was started with, refuses an answer in another one. Nothing is stamped for the plain answer.
#[test]
fn oanda_stamps_the_ledger_currency_its_answer_is_in() {
    let (lister, _) = oanda_lister("EUR", oanda_rows());
    let (rate, _) = rates(&[("GBP", 0.85), ("USD", 0.92)], 1);
    let facts = oanda_facts();
    let cross = facts.facts_quoted("EURGBP", Arc::clone(&lister), &rate).expect("a priced cross");
    assert_eq!(cross.quote_currency.as_ref().map(vike_model::Asset::word), Some("GBP"));
    assert_eq!(
        cross.account_currency.as_ref().map(vike_model::Asset::word),
        Some("EUR"),
        "the rate is in the listing's EUR"
    );
    let usd = facts.facts_quoted("GBPUSD", Arc::clone(&lister), &rate).expect("a priced USD pair");
    assert_eq!(usd.account_currency.as_ref().map(vike_model::Asset::word), Some("EUR"));

    // a symbol quoted in the account's own money carries no rate, and still says which ledger it is in
    let (lister, _) = oanda_lister("USD", oanda_rows());
    let own = oanda_facts().facts_quoted("GBPUSD", lister, &rate).expect("quoted in USD");
    assert_eq!((&own.quote_currency, own.quote_rate), (&None, None));
    assert_eq!(own.account_currency.as_ref().map(vike_model::Asset::word), Some("USD"));

    // the plain answer (a node that converts nothing) is as it was
    let (lister, _) = oanda_lister("USD", oanda_rows());
    assert_eq!(oanda_facts().facts("GBPUSD", lister).expect("plain").account_currency, None);
}

/// [`oanda_stamps_the_ledger_currency_its_answer_is_in`] for cTrader: the deposit currency of the listing the rate
/// was priced against.
#[test]
fn ctrader_stamps_the_ledger_currency_its_answer_is_in() {
    let (rate, _, _) = ctrader_rates(&[("JPY", 1.0 / 165.0)], 1);
    let (lister, _) = ctrader_lister("EUR", ctrader_rows());
    let facts = ctrader_facts();
    let jpy = facts
        .facts_quoted("GBPJPY", Arc::clone(&lister), &rate)
        .expect("a priced yen pair on a EUR account");
    assert_eq!(jpy.account_currency.as_ref().map(vike_model::Asset::word), Some("EUR"));
    let (lister, _) = ctrader_lister("USD", ctrader_rows());
    let own = ctrader_facts()
        .facts_quoted("EURUSD", lister, &rate)
        .expect("quoted in the deposit currency");
    assert_eq!((&own.quote_currency, own.quote_rate), (&None, None));
    assert_eq!(own.account_currency.as_ref().map(vike_model::Asset::word), Some("USD"));
}

/// **A transient failure at the start on a EUR account, through the gateway's own pieces** (review 2, HIGH-1 (d)):
/// the start's `/summary` timed out, so the engine is told USD ASSUMED; the lister reads the summary a moment
/// later and gets EUR. The facts it answers STATE EUR (the node, which holds the engine at USD, refuses them
/// whether the symbol is quoted in another currency or in the account's own), and the balance stays withheld
/// because only a start moves what the balance gate reads.
#[test]
fn a_start_that_missed_the_summary_on_a_eur_account_is_never_priced_in_eur_under_a_usd_label() {
    use super::super::super::assumed_currency::{
        AssumedCurrencySaid, lister_currency, start_currency,
    };
    use vike_model::AccountCurrency;

    let said = Arc::new(AssumedCurrencySaid::default());
    let timed_out = AccountCurrency::Assumed { why: "timed out".into() };
    assert_eq!(start_currency(&said, "oanda", "EURACC", timed_out.clone()), timed_out);
    let (inner, _) = oanda_lister("EUR", oanda_rows());
    let lister: CurrencyLister = {
        let said = Arc::clone(&said);
        Arc::new(move || {
            let currency = lister_currency(&said, "oanda", "EURACC", true, Ok("EUR".to_string()))?;
            inner().map(|(_, rows)| (currency, rows))
        })
    };
    let (rate, _) = rates(&[("GBP", 0.85)], 1);
    let facts = oanda_facts();
    let cross = facts.facts_quoted("EURGBP", Arc::clone(&lister), &rate).expect("priced in EUR");
    assert_eq!(cross.quote_rate, Some(0.85));
    assert_eq!(
        cross.account_currency.as_ref().map(vike_model::Asset::word),
        Some("EUR"),
        "the answer says it is NOT the start's USD"
    );
    assert!(
        said.is_assumed("oanda", "EURACC"),
        "the engine is still USD assumed: balance withheld"
    );
}

/// [`a_start_that_missed_the_summary_on_a_eur_account_is_never_priced_in_eur_under_a_usd_label`] for cTrader: the
/// start's handshake failed (so the engine is told USD assumed), the broker's asset list names EUR when the listing
/// is read a moment later. The answer states EUR, the rate is asked in EUR, and the balance gate still follows the
/// start.
#[test]
fn a_ctrader_start_that_missed_the_handshake_is_never_priced_in_eur_under_a_usd_label() {
    use super::super::super::assumed_currency::lister_currency;
    use super::super::super::assumed_currency::{AssumedCurrencySaid, start_currency};
    use vike_ctrader::symbol_properties::deposit_named;
    use vike_model::AccountCurrency;

    let said = Arc::new(AssumedCurrencySaid::default());
    let timed_out = AccountCurrency::Assumed { why: "handshake timed out".into() };
    assert_eq!(start_currency(&said, "ctrader", "CTEUR", timed_out.clone()), timed_out);
    let rows = ctrader_rows();
    let lister: CurrencyLister = {
        let said = Arc::clone(&said);
        Arc::new(move || {
            lister_currency(&said, "ctrader", "CTEUR", true, deposit_named(Some("EUR".to_string())))
                .map(|currency| (currency, rows.clone()))
        })
    };
    let (rate, _, last) = ctrader_rates(&[("JPY", 1.0 / 165.0)], 1);
    let wire = ctrader_facts().facts_quoted("GBPJPY", lister, &rate).expect("priced in EUR");
    assert_eq!(
        wire.account_currency.as_ref().map(vike_model::Asset::word),
        Some("EUR"),
        "the answer says it is not the start's USD"
    );
    assert_eq!(*last.lock().expect("last"), ("JPY".to_string(), "EUR".to_string()));
    assert!(said.is_assumed("ctrader", "CTEUR"), "the engine is still USD assumed");
}
