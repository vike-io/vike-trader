//! [`SymbolPropertiesCacheKeyed`] over IG's spec (`vike_ig::symbol_properties`): the per-epic keep times, the single flight, the fetch budget and the table bound. No
//! network: the fetch is a counting closure.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use vike_bridge_core::quote_rate::SymbolPropertiesQuote;
use vike_bridge_core::transport::ErrorKind;
use vike_gatewayhub_client::proto::{
    PROPERTIES_BUSY, PROPERTIES_RATE_UNAVAILABLE, SymbolPropertiesRefusalCode,
};
use vike_ig::refusals::{RefusalIgRate, RefusalIgSymbol};
use vike_ig::{IgProperties, IgPropertiesError, QuoteRateReading};
use vike_model::{AccountPerQuote, ContractValue, QuoteRate, SymbolProperties};

use vike_ig::symbol_properties::{MAX_EPICS, SymbolPropertiesKeyedSpecIg};

use super::super::symbol_facts::{ManualFactsClock, SESSION_FAILED_TTL, verdict};
use super::{
    NO_RATE_KEEP, RATE_READ_FAILED_KEEP, SymbolPropertiesCacheKeyed,
    SymbolPropertiesCacheKeyedRateMemory,
};

const HOUR: Duration = Duration::from_secs(3600);

fn facts() -> IgProperties {
    IgProperties {
        properties: SymbolProperties {
            tick_size: 0.0001,
            step_size: 0.1,
            min_qty: 0.1,
            ..SymbolProperties::default()
        },
        contract_value: ContractValue::linear(10_000.0),
        margin_rate: None,
    }
}

/// What a fetch answers.
type Answer = Result<IgProperties, IgPropertiesError>;

fn counter() -> (Arc<AtomicUsize>, impl Fn(Answer) -> Answer) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    (calls, move |answer| {
        seen.fetch_add(1, Ordering::SeqCst);
        answer
    })
}

/// An answer carries the grid AND the contract value (IG's is `Some`, never the default), and is kept for
/// the TTL: the second ask is the first's answer and fetches nothing.
#[test]
fn an_answer_is_kept_and_carries_the_contract_value() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let (calls, count) = counter();
    let first = ig.facts("CS.D.EURUSD.MINI.IP", || count(Ok(facts()))).expect("facts");
    assert_eq!(first.properties, facts().properties);
    assert_eq!(first.contract_value, Some(ContractValue::linear(10_000.0)));
    let second = ig.facts("CS.D.EURUSD.MINI.IP", || count(Ok(facts()))).expect("kept");
    assert_eq!(second, first);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    ig.facts("CS.D.GBPUSD.MINI.IP", || count(Ok(facts()))).expect("another epic");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the keep is per epic");
}

/// IG's own margin rate for an epic rides the wire answer of both asks (the plain one and the converting one), and an
/// epic that states none sends none (the node then margins it at the engine's rate, as before).
///
/// MUTATION PROOF: drop `margin_rate` from `wire`'s literal - both asks answer `None`.
#[test]
fn the_epics_own_margin_rate_rides_the_wire() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let stated = IgProperties { margin_rate: Some(0.0333), ..facts() };
    let plain = ig.facts("CS.D.EURUSD.MINI.IP", || Ok(stated)).expect("facts");
    assert_eq!(plain.margin_rate, Some(0.0333));
    let quoted = ig
        .facts_other("CS.D.GBPUSD.MINI.IP", || Ok(quoted(stated, None, "USD")))
        .expect("quoted facts");
    assert_eq!(quoted.margin_rate, Some(0.0333));
    let silent = ig.facts("CS.D.USDCAD.MINI.IP", || Ok(facts())).expect("facts");
    assert_eq!(silent.margin_rate, None, "an epic that states none sends none");
}

/// A stale answer is fetched again; a REFUSAL is kept only for the failed keep time.
#[test]
fn a_stale_answer_and_an_expired_refusal_are_asked_again() {
    let (calls, count) = counter();
    let stale = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        Duration::ZERO,
        HOUR,
        100,
        HOUR,
    );
    stale.facts("E", || count(Ok(facts()))).expect("first");
    stale.facts("E", || count(Ok(facts()))).expect("second");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a zero keep time keeps nothing");

    let (calls, count) = counter();
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let said = RefusalIgSymbol::MarketReadFailed {
        epic: "E".into(),
        why: "IG error 404: error.public-api.epic-not-found".into(),
    };
    for _ in 0..3 {
        let why = ig
            .facts("E", || count(Err(IgPropertiesError::Refused(said.clone()))))
            .expect_err("refused");
        assert_eq!(why, verdict(said.carried()));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "a refusal is remembered, not re-asked");
}

/// The node remembers a refusal and must NOT remember a "not now": only the second is coded as one.
#[test]
fn a_failure_to_read_is_worded_as_not_now_and_a_no_is_not() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let busy = ig
        .facts("A", || {
            Err(IgPropertiesError::Unavailable(
                RefusalIgSymbol::LoginFailed { why: "timeout".into() },
                ErrorKind::Timeout,
            ))
        })
        .expect_err("down");
    assert!(busy.reason.starts_with("ig: ") && busy.reason.contains("ig login: timeout"), "{busy}");
    assert_eq!(busy.code, SymbolPropertiesRefusalCode::ListUnavailable, "{busy}");
    let no = ig.facts("B", || {
        Err(IgPropertiesError::Refused(RefusalIgSymbol::NoContractSize { epic: "B".into() }))
    });
    assert_eq!(no.expect_err("refused").code, SymbolPropertiesRefusalCode::Verdict);
}

/// A flood of distinct epics costs IG `budget` fetches per window and no more; the rest are "busy"
/// (not-now), a kept answer costs nothing, and the window rolls. On the test's clock, so a CI pause
/// longer than the window cannot roll it between the asks.
#[test]
fn the_fetch_budget_bounds_a_flood_of_made_up_epics() {
    let (calls, count) = counter();
    let time = ManualFactsClock::new();
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR,
        HOUR,
        2,
        Duration::from_millis(150),
    )
    .with_clock(time.clock());
    ig.facts("A", || count(Ok(facts()))).expect("A");
    ig.facts("B", || count(Ok(facts()))).expect("B");
    let busy = ig.facts("C", || count(Ok(facts()))).expect_err("over the budget");
    assert!(
        busy.reason.contains(PROPERTIES_BUSY) && busy.code == SymbolPropertiesRefusalCode::Busy,
        "{busy}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the third never reached IG");
    ig.facts("A", || count(Ok(facts()))).expect("a kept answer costs no budget");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    time.advance(Duration::from_millis(150));
    ig.facts("C", || count(Ok(facts()))).expect("the window rolled");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

/// Two askers of one epic share ONE fetch: the second waits on the slot and reads the first's answer.
#[test]
fn concurrent_askers_of_one_epic_share_one_fetch() {
    let ig = Arc::new(SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    ));
    let calls = Arc::new(AtomicUsize::new(0));
    let askers: Vec<_> = (0..4)
        .map(|_| {
            let (ig, calls) = (Arc::clone(&ig), Arc::clone(&calls));
            std::thread::spawn(move || {
                ig.facts("E", || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(100));
                    Ok(facts())
                })
            })
        })
        .collect();
    for asker in askers {
        asker.join().expect("asker").expect("facts");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// The table is bounded: at the cap a new epic is "busy" while every slot is fresh, and expired slots are
/// dropped to make room.
#[test]
fn the_table_of_epics_is_bounded_and_drops_the_expired() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR,
        HOUR,
        usize::MAX,
        HOUR,
    );
    for n in 0..MAX_EPICS {
        ig.facts(&format!("E{n}"), || Ok(facts())).expect("fits");
    }
    let busy = ig.facts("ONE.TOO.MANY", || Ok(facts())).expect_err("full");
    assert_eq!(busy.code, SymbolPropertiesRefusalCode::Busy, "{busy}");
    assert!(busy.reason.contains(PROPERTIES_BUSY), "{busy}");

    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        Duration::ZERO,
        Duration::ZERO,
        usize::MAX,
        HOUR,
    );
    for n in 0..=MAX_EPICS {
        ig.facts(&format!("E{n}"), || Ok(facts())).expect("expired slots make room");
    }
}

// ---- a symbol quoted in another currency than the account's (decision 0183) ----------------------------

/// The converting ask's answer over `facts`, built as `vike_ig::quoted_market_facts` builds it.
fn quoted(
    facts: IgProperties,
    quote: Option<(QuoteRate, QuoteRateReading)>,
    account_ccy: &str,
) -> SymbolPropertiesQuote<(QuoteRate, QuoteRateReading)> {
    SymbolPropertiesQuote {
        properties: facts.properties,
        contract_value: Some(facts.contract_value),
        margin_rate: facts.margin_rate,
        quote,
        account_currency: account_ccy.to_string(),
    }
}

fn yen() -> SymbolPropertiesQuote<(QuoteRate, QuoteRateReading)> {
    quoted(
        facts(),
        Some((
            QuoteRate {
                quote_currency: vike_model::Asset::from_word("JPY").expect("a currency"),
                account_per_quote: AccountPerQuote::new(1.0 / 150.0).expect("a rate"),
                as_of_ms: 1_700_000_000_123,
            },
            QuoteRateReading::QuoteRow,
        )),
        "USD",
    )
}

/// **The wire carries the rate in the engine's orientation**: a yen is a FRACTION of a dollar, with the moment
/// the market details were asked, beside the grid and IG's contract value. A dollar quote carries no currency
/// and no rate (the node reads that as "the account's own").
#[test]
fn a_quoted_answer_carries_the_currency_the_rate_and_the_moment() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let wire = ig.facts_other("CS.D.USDJPY.MINI.IP", || Ok(yen())).expect("converted");
    assert_eq!(wire.quote_currency.as_ref().map(vike_model::Asset::word), Some("JPY"));
    assert_eq!(wire.quote_rate, Some(1.0 / 150.0));
    assert!(wire.quote_rate.is_some_and(|r| r < 0.01), "dollars per yen, never yen per dollar");
    assert_eq!(wire.rate_as_of_ms, Some(1_700_000_000_123));
    assert_eq!(wire.contract_value, Some(ContractValue::linear(10_000.0)));

    let plain = quoted(facts(), None, "USD");
    let wire = ig.facts_other("CS.D.EURUSD.MINI.IP", || Ok(plain)).expect("not converted");
    assert_eq!((wire.quote_currency, wire.quote_rate, wire.rate_as_of_ms), (None, None, None));
}

/// **Every converted answer states the ledger it is expressed in** (`account_currency`), the account's own money
/// whatever it is (a pound account's yen epic is `GBP` per yen), so the node refuses it against an engine anchored
/// to another currency; the PLAIN ask (a node that does not convert) states none, as it never did.
///
/// MUTATION PROOF: drop `account_currency` from `wire`'s literal - the converted ask answers `None` and the node's
/// door cannot tell a pound answer from the dollar engine it was never built for.
#[test]
fn a_quoted_answer_states_its_ledger_and_the_plain_one_does_not() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let pounds = SymbolPropertiesQuote { account_currency: "GBP".to_string(), ..yen() };
    let wire = ig.facts_other("CS.D.USDJPY.MINI.IP", || Ok(pounds)).expect("converted");
    assert_eq!(wire.account_currency.as_ref().map(vike_model::Asset::word), Some("GBP"));
    let own = quoted(facts(), None, "EUR");
    let wire =
        ig.facts_other("CS.D.EURGBP.MINI.IP", || Ok(own)).expect("in the account's own money");
    assert_eq!(
        (wire.quote_currency, wire.account_currency.as_ref().map(vike_model::Asset::word)),
        (None, Some("EUR"))
    );
    let plain = ig.facts("CS.D.EURUSD.MINI.IP", || Ok(facts())).expect("plain");
    assert_eq!(plain.account_currency, None, "the plain ask states no ledger");
}

/// **A rate is never served from the listing's keep time**: with a keep of an hour a second ask inside the
/// rate's own moment shares the first read (a look and its commit are one read), but with no keep at all every
/// ask reads again.
#[test]
fn a_rate_is_kept_for_a_moment_only() {
    let calls = Arc::new(AtomicUsize::new(0));
    let read = |calls: &Arc<AtomicUsize>| -> Result<
        SymbolPropertiesQuote<(QuoteRate, QuoteRateReading)>,
        IgPropertiesError,
    > {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(yen())
    };
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    ig.facts_other("Y", || read(&calls)).expect("first");
    ig.facts_other("Y", || read(&calls)).expect("a moment later");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "inside the rate keep: one read");

    calls.store(0, Ordering::SeqCst);
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        Duration::ZERO,
        HOUR,
        100,
        HOUR,
    );
    for _ in 0..3 {
        ig.facts_other("Y", || read(&calls)).expect("always asked again");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3, "no keep time keeps no rate");
}

/// The plain ask and the quoted ask of ONE epic are two answers: a node that does not convert is refused
/// the yen epic and a node that does is not, over the same account.
#[test]
fn the_plain_and_the_quoted_answers_of_one_epic_never_answer_for_each_other() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let refused = ig
        .facts("CS.D.USDJPY.MINI.IP", || {
            Err(IgPropertiesError::Refused(RefusalIgSymbol::QuotedInAnotherCurrency {
                epic: "CS.D.USDJPY.MINI.IP".into(),
                quote: "JPY".into(),
                account_currency: "USD".into(),
            }))
        })
        .expect_err("the fence");
    assert!(refused.reason.contains("quoted in JPY"));
    ig.facts_other("CS.D.USDJPY.MINI.IP", || Ok(yen())).expect("the kept refusal does not answer");
    let again = ig.facts("CS.D.USDJPY.MINI.IP", || panic!("kept")).expect_err("still the fence");
    assert_eq!(again, refused, "...and the converted answer does not unfence the plain ask");
}

/// **A rate IG cannot give, or that no price confirms, is "not now" about the RATE**: the node must not
/// remember it as a verdict on the epic (its code is `RateUnavailable`, worded with `PROPERTIES_RATE_UNAVAILABLE`),
/// and a hard refusal is not transient.
#[test]
fn no_rate_is_worded_as_a_failure_of_the_rate_and_a_refusal_is_not() {
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let said = RefusalIgRate::NoQuoteCurrency { epic: "Y".into(), quote: String::new() };
    let no_rate = ig
        .facts_other("Y", || Err(IgPropertiesError::NoRate(Box::new(said.clone()))))
        .expect_err("no rate");
    assert!(
        no_rate.reason.starts_with("ig: ") && no_rate.reason.contains(PROPERTIES_RATE_UNAVAILABLE),
        "{no_rate}"
    );
    assert!(no_rate.reason.contains(&said.to_string()), "{no_rate}");
    assert_eq!(no_rate.code, SymbolPropertiesRefusalCode::RateUnavailable, "{no_rate}");
    let no = ig
        .facts_other("Z", || {
            Err(IgPropertiesError::Refused(RefusalIgSymbol::NoContractSize { epic: "Z".into() }))
        })
        .expect_err("refused");
    assert_eq!(no.code, SymbolPropertiesRefusalCode::Verdict, "{no}");
}

// ---- a failure on the RATE path is remembered for seconds, never minutes ---------------------------------

/// A quoted read that counts itself and answers `answer`.
fn read_quoted(
    calls: &Arc<AtomicUsize>,
    answer: Result<SymbolPropertiesQuote<(QuoteRate, QuoteRateReading)>, IgPropertiesError>,
) -> Result<SymbolPropertiesQuote<(QuoteRate, QuoteRateReading)>, IgPropertiesError> {
    calls.fetch_add(1, Ordering::SeqCst);
    answer
}

fn brief() -> SymbolPropertiesCacheKeyedRateMemory {
    SymbolPropertiesCacheKeyedRateMemory {
        read_failed: Duration::from_millis(40),
        no_rate: Duration::from_millis(400),
    }
}

/// **A blip on a rate read does not outlive the node's retry**: a 503 (or a timeout, a closed pair) was served
/// from memory for `failed_ttl` (five minutes) without asking IG again, while the node retried every 10 s and
/// the engine denied opening orders once the rate was 120 s old: about three minutes of denied orders per epic
/// after one blip. Now a failed read is remembered for a moment (a burst of orders shares one failing read),
/// and the retry after it asks IG again and is answered.
#[test]
fn a_failed_rate_read_is_asked_again_after_a_moment_and_not_after_minutes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let time = ManualFactsClock::new();
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    )
    .with_rate_memory(brief())
    .with_clock(time.clock());
    let down = ig
        .facts_other("Y", || {
            read_quoted(
                &calls,
                Err(IgPropertiesError::Unavailable(
                    RefusalIgSymbol::MarketReadFailed {
                        epic: "Y".into(),
                        why: "IG error 503".into(),
                    },
                    ErrorKind::ServerError,
                )),
            )
        })
        .expect_err("503");
    assert!(down.reason.contains("503") && down.code.is_transient(), "{down}");
    ig.facts_other("Y", || read_quoted(&calls, Ok(yen()))).expect_err("a moment: the same failure");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "inside the memory, IG is not asked again");

    time.advance(brief().read_failed);
    let ok = ig.facts_other("Y", || read_quoted(&calls, Ok(yen()))).expect("IG answers now");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "after the memory, IG is asked again");
    assert_eq!(ok.quote_currency.as_ref().map(vike_model::Asset::word), Some("JPY"));

    // The plain ask of the same account still remembers a failed read for the failed keep time: there a
    // failure is a login that failed, and repeating it is what that keep time protects.
    let plain = Arc::new(AtomicUsize::new(0));
    for _ in 0..2 {
        let seen = Arc::clone(&plain);
        ig.facts("P", || {
            seen.fetch_add(1, Ordering::SeqCst);
            Err(IgPropertiesError::Unavailable(
                RefusalIgSymbol::LoginFailed { why: "timeout".into() },
                ErrorKind::Timeout,
            ))
        })
        .expect_err("down");
        time.advance(brief().read_failed);
    }
    assert_eq!(plain.load(Ordering::SeqCst), 1, "the plain path keeps its failure for failed_ttl");
}

/// **A rate nobody can give is remembered longer than a failed read, and still only for seconds**: no listed
/// conversion pair, a shut market that cannot witness the rate, or a table no reading of which agrees cannot
/// change within a moment, but a weekend answer must not hold the Sunday open back for the failed keep time.
#[test]
fn a_rate_nobody_can_give_is_remembered_longer_than_a_failed_read_but_not_for_minutes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let time = ManualFactsClock::new();
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    )
    .with_rate_memory(brief())
    .with_clock(time.clock());
    let no_rate = || {
        read_quoted(
            &calls,
            Err(IgPropertiesError::NoRate(Box::new(RefusalIgRate::CannotWitnessOwnRate {
                epic: "N".into(),
                why: "its market status is `CLOSED`, not TRADEABLE".into(),
            }))),
        )
    };
    let why = ig.facts_other("N", no_rate).expect_err("shut");
    assert_eq!(why.code, SymbolPropertiesRefusalCode::RateUnavailable, "{why}");
    assert!(why.reason.contains(PROPERTIES_RATE_UNAVAILABLE), "{why}");
    time.advance(brief().read_failed);
    ig.facts_other("N", no_rate).expect_err("still remembered (longer than a failed read)");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    time.advance(brief().no_rate - brief().read_failed);
    ig.facts_other("N", || read_quoted(&calls, Ok(yen()))).expect("the market opened");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "asked again once the memory ran out");
}

/// A definitive refusal (not an epic, a fence) keeps the long failed keep time: only the rate path is brief.
#[test]
fn a_refusal_on_the_quoted_door_keeps_the_long_time() {
    let calls = Arc::new(AtomicUsize::new(0));
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    )
    .with_rate_memory(brief());
    for _ in 0..2 {
        ig.facts_other("Z", || {
            read_quoted(
                &calls,
                Err(IgPropertiesError::Refused(RefusalIgSymbol::NoContractSize {
                    epic: "Z".into(),
                })),
            )
        })
        .expect_err("refused");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// **A failure only a CHANGE cures keeps the long failed time on the quoted door, and a blip still does not**:
/// a refused login (wrong details, a disabled key or account), an account row IG does not list, a currency it
/// does not state. Before, every `Unavailable` of the quoted door was a 5 s "not now", so a caller that kept
/// asking made one fresh login per 5 s per epic (capped at 6-12 a minute), against an account IG may lock on
/// repeated failed logins. The transient classes (a timeout, a 5xx, a 429) are still asked again after a moment.
#[test]
fn a_failure_only_a_change_cures_keeps_the_long_time_on_the_quoted_door_and_a_blip_does_not() {
    for (what, error, reads) in [
        (
            "a refused login",
            IgPropertiesError::Account(RefusalIgSymbol::LoginFailed {
                why: "IG error 401: error.security.invalid-details".into(),
            }),
            1,
        ),
        (
            "no account row",
            IgPropertiesError::Account(RefusalIgSymbol::AccountNotListed {
                account_id: String::new(),
            }),
            1,
        ),
        (
            "a timeout",
            IgPropertiesError::Unavailable(
                RefusalIgSymbol::LoginFailed { why: "network error: timed out".into() },
                ErrorKind::Network,
            ),
            2,
        ),
        (
            "a 503",
            IgPropertiesError::Unavailable(
                RefusalIgSymbol::MarketReadFailed {
                    epic: "Y".into(),
                    why: "IG error 503: x".into(),
                },
                ErrorKind::ServerError,
            ),
            2,
        ),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
            HOUR, HOUR, 100, HOUR,
        )
        .with_rate_memory(brief());
        for _ in 0..2 {
            let why =
                ig.facts_other("C", || read_quoted(&calls, Err(error.clone()))).expect_err(what);
            assert!(why.code.is_transient(), "{what}: the node does not remember it: {why}");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(calls.load(Ordering::SeqCst), reads, "{what}");
    }
    // the plain door words the same class the same way it always worded a failed login
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        HOUR, HOUR, 100, HOUR,
    );
    let why = ig
        .facts("P", || {
            Err(IgPropertiesError::Account(RefusalIgSymbol::LoginFailed {
                why: "IG error 401: x".into(),
            }))
        })
        .expect_err("refused");
    assert_eq!(why.code, SymbolPropertiesRefusalCode::ListUnavailable, "{why}");
}

/// The production memory is seconds, strictly below the node's own freshness (a rate is called stale at 120 s)
/// and the long keep time, and a failed read is remembered no longer than the node's retry interval.
#[test]
fn the_default_rate_memory_is_seconds() {
    let memory = SymbolPropertiesCacheKeyedRateMemory::default();
    assert_eq!(
        memory,
        SymbolPropertiesCacheKeyedRateMemory {
            read_failed: RATE_READ_FAILED_KEEP,
            no_rate: NO_RATE_KEEP
        }
    );
    assert!(memory.read_failed <= Duration::from_secs(10), "{memory:?}: the node retries at 10 s");
    assert!(memory.read_failed < memory.no_rate, "{memory:?}");
    assert!(
        memory.no_rate <= Duration::from_secs(10),
        "{memory:?}: the node retries a rate at 10 s (RATE_RETRY_AFTER); a longer memory refuses past the retry"
    );
    assert!(memory.no_rate < SESSION_FAILED_TTL);
}

// ---- the budget keeps a reserve for the refresh of a held position's rate --------------------------------

/// **A flood of first looks cannot starve the refresh**: of a budget of 4, first looks at new epics may spend 2,
/// and the re-read of an epic that has answered with a rate may spend the rest. (The node re-reads every held
/// rate about once a minute; the engine denies opening orders once one is 120 s old.)
#[test]
fn the_refresh_of_a_rated_epic_has_a_reserve_a_flood_of_first_looks_cannot_spend() {
    // a rate is kept for the shorter of the listing keep and `RATE_KEEP`: 30 ms here
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(
        Duration::from_millis(30),
        HOUR,
        4,
        HOUR,
    )
    .with_refresh_reserve(2);
    let calls = Arc::new(AtomicUsize::new(0));
    let ask = |epic: &str| ig.facts_other(epic, || read_quoted(&calls, Ok(yen())));
    ask("A").expect("first look 1");
    ask("B").expect("first look 2");
    let busy = ask("C").expect_err("a third first look: the reserve is not its to spend");
    assert!(
        busy.reason.contains(PROPERTIES_BUSY) && busy.code == SymbolPropertiesRefusalCode::Busy,
        "{busy}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    std::thread::sleep(Duration::from_millis(60));
    ask("A").expect("the refresh of a rated epic spends the reserve");
    ask("B").expect("...both of them");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    std::thread::sleep(Duration::from_millis(60));
    let busy = ask("A").expect_err("the whole budget is now spent");
    assert_eq!(busy.code, SymbolPropertiesRefusalCode::Busy, "{busy}");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

/// With no reserve (`with_bounds`, the tests' and every other venue's) the budget is one pool, as it was.
#[test]
fn without_a_reserve_the_budget_is_one_pool() {
    let ig =
        SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::with_bounds(HOUR, HOUR, 2, HOUR);
    ig.facts_other("A", || Ok(yen())).expect("1");
    ig.facts_other("B", || Ok(yen())).expect("2");
    ig.facts_other("C", || Ok(yen())).expect_err("spent");
}

/// The production default keeps the reserve for the refresh, and half the budget at most.
#[test]
fn the_default_budget_reserves_half_for_the_refresh() {
    use vike_ig::symbol_properties::{FETCH_BUDGET, RATE_REFRESH_RESERVE};
    assert_eq!(FETCH_BUDGET, 12);
    assert_eq!(RATE_REFRESH_RESERVE, 6);
    let ig = SymbolPropertiesCacheKeyed::<SymbolPropertiesKeyedSpecIg>::default();
    for n in 0..RATE_REFRESH_RESERVE {
        ig.facts_other(&format!("E{n}"), || Ok(yen())).expect("a first look under the reserve");
    }
    ig.facts_other("ONE.MORE", || Ok(yen())).expect_err("the other half is the refresh's");
}
