//! The gatewayhub's USD default for an account whose venue states no currency (`assumed_currency`): a stated currency
//! passes through byte for byte, a silent read is USD flagged ASSUMED and said once per state change, and the
//! start and each venue's rate source share ONE memory of what was said.

use vike_log::capture::{CapturedEvent, captured};

use super::*;

const SILENT: &str = "the account summary carries no currency";

/// A silent read, and what a start over one answers while the venue never stated a currency: USD, assumed, with
/// the read's own reason.
fn silent() -> AccountCurrency {
    AccountCurrency::Assumed { why: SILENT.into() }
}

/// `code` as a venue's read states it.
fn asset(code: &str) -> Asset {
    Asset::from_word(code).expect("a currency")
}

fn stated_as(code: &str) -> AccountCurrency {
    AccountCurrency::Stated(asset(code))
}

/// The warn lines of an assumption among `events`.
fn assumption_warns(events: &[CapturedEvent]) -> Vec<&str> {
    events
        .iter()
        .filter(|e| e.level == tracing::Level::WARN && e.message.contains("assuming USD"))
        .map(|e| e.message.as_str())
        .collect()
}

/// **A venue that STATES a currency is passed through untouched** (the golden): the same code, no flag, no line,
/// whichever reader asks, for the currencies the owner's accounts and the odd ones alike.
#[test]
fn a_stated_currency_passes_through_unflagged_and_says_nothing() {
    let said = AssumedCurrencySaid::default();
    let (_, events) = captured(|| {
        for (venue, currency) in [
            ("oanda", "USD"),
            ("ctrader", "EUR"),
            ("ig", "USD"),
            ("dukascopy", "GBP"),
            ("ibkr", "JPY"),
        ] {
            assert_eq!(
                start_currency(&said, venue, "DEFAULT", stated_as(currency)),
                stated_as(currency),
                "{venue}"
            );
            assert_eq!(
                source_currency(&said, venue, "DEFAULT", Ok(asset(currency))),
                stated_as(currency),
                "{venue}"
            );
        }
    });
    assert!(events.is_empty(), "a stated currency says nothing: {events:?}");
}

/// **A silent read is USD, ASSUMED**, for the start's reply and for a rate source alike, said at `warn` in FXCM's
/// words naming the venue and why; a read that FAILED is the same silence (the ruling: "or the read fails").
#[test]
fn a_silent_read_is_assumed_usd_flagged_and_warned_in_fxcms_words() {
    let said = AssumedCurrencySaid::default();
    let (told, events) = captured(|| start_currency(&said, "ctrader", "DEFAULT", silent()));
    assert_eq!(told, silent());
    assert_eq!((told.word(), told.is_assumed()), ("USD", true), "the wire's two fields");
    let warns = assumption_warns(&events);
    assert_eq!(warns.len(), 1, "{events:?}");
    assert!(
        warns[0].starts_with("ctrader account currency not reported by the venue: assuming USD"),
        "{warns:?}"
    );
    assert!(warns[0].contains(SILENT), "the venue's own reason travels in the line: {warns:?}");
    assert!(warns[0].contains("keeps refusing a symbol quoted in another currency"));

    let (told, events) = captured(|| {
        source_currency(&said, "oanda", "DEFAULT", Err("oanda /v3/summary: timed out".into()))
    });
    assert_eq!(told, AccountCurrency::Assumed { why: "oanda /v3/summary: timed out".into() });
    let warns = assumption_warns(&events);
    assert!(warns.len() == 1 && warns[0].starts_with("oanda account currency"), "{events:?}");
}

/// **One warn per account per state change**: the same silence again says nothing more; the venue stating the
/// currency in between is a change (said at `info`), and the next silence is said again. The start and a rate
/// source of one account share the memory (one line, not two), and two accounts do not.
#[test]
fn the_assumption_is_warned_once_per_account_and_state_change() {
    let said = AssumedCurrencySaid::default();
    let (_, events) = captured(|| {
        start_currency(&said, "ctrader", "A", silent());
        start_currency(&said, "ctrader", "A", silent());
        source_currency(&said, "ctrader", "A", Err(SILENT.into()));
    });
    assert_eq!(assumption_warns(&events).len(), 1, "{events:?}");

    let (_, events) = captured(|| start_currency(&said, "ctrader", "B", silent()));
    assert_eq!(assumption_warns(&events).len(), 1, "another account is its own: {events:?}");

    let (_, events) = captured(|| start_currency(&said, "ctrader", "A", stated_as("USD")));
    assert!(
        events.iter().any(|e| e.level == tracing::Level::INFO
            && e.message.contains("now states the account's currency (USD)")),
        "{events:?}"
    );
    // ...and once stated it stays stated (review 2, HIGH-1): a later silence is answered with the currency the
    // venue gave, flagged nothing and said nothing, so there is no "change back" to say
    let (again, events) = captured(|| start_currency(&said, "ctrader", "A", silent()));
    assert_eq!(again, stated_as("USD"));
    assert!(assumption_warns(&events).is_empty(), "{events:?}");
}

/// What the lane's reconcile balance reads is what the last START told the node: an account is ASSUMED from the
/// first start whose read was silent until a start states a currency, and only that account.
#[test]
fn an_account_is_assumed_from_its_first_silent_start_until_a_start_states_it() {
    let said = AssumedCurrencySaid::default();
    assert!(!said.is_assumed("oanda", "A"), "nothing said yet");
    start_currency(&said, "oanda", "A", silent());
    assert!(said.is_assumed("oanda", "A"));
    assert!(!said.is_assumed("oanda", "B"), "another account");
    assert!(!said.is_assumed("ig", "A"), "another venue");
    start_currency(&said, "oanda", "A", stated_as("USD"));
    assert!(!said.is_assumed("oanda", "A"), "a start stated it");
    // a rate source that is silent and no start behind it tells the node nothing: nothing is withheld for it
    source_currency(&said, "oanda", "B", Err(SILENT.into()));
    assert!(!said.is_assumed("oanda", "B"), "only a start writes what the balance gate reads");
}

/// **A RATE SOURCE's read never clears what the START told the node** (review 2, HIGH-1): the engine was anchored
/// to an assumed USD at its start (the summary timed out), and the lister now reads the summary for itself and
/// gets EUR. The engine is still on the assumed USD until it is started again, so the reconcile balance (the
/// account's real EUR cash) must stay withheld; before, the lister's read marked the account "stated" and the next
/// pass adopted the EUR figure as dollars.
#[test]
fn a_rate_sources_read_never_clears_what_the_start_told() {
    let said = AssumedCurrencySaid::default();
    assert_eq!(start_currency(&said, "oanda", "A", silent()), silent());
    assert!(said.is_assumed("oanda", "A"));
    assert_eq!(
        source_currency(&said, "oanda", "A", Ok(asset("EUR"))),
        stated_as("EUR"),
        "the source passes what the venue stated"
    );
    assert!(said.is_assumed("oanda", "A"), "the engine is still the start's assumed USD");
    // the START that reads the venue next is what moves this belt: EUR, stated (the NODE's gate over its own
    // engine's binding does not follow it: `gateway_restart_wire`'s re-teach test)
    assert_eq!(start_currency(&said, "oanda", "A", silent()), stated_as("EUR"));
    assert!(!said.is_assumed("oanda", "A"));
}

/// **A currency the venue STATED is never downgraded to an assumption by a later silent read** (review 2, HIGH-1
/// (c), and its M5/M6): a transient failure of the lister, or of a later start, on an account the venue already
/// told us is EUR is answered EUR, unflagged and unwarned, whoever asks and whoever stated it first. It must not
/// flip a correctly stated account to "assumed" (which withholds its balance and says "assuming USD" falsely),
/// nor, for ig, walk past the refusal of a non-USD account.
#[test]
fn a_stated_currency_is_never_downgraded_by_a_later_silent_read() {
    let said = AssumedCurrencySaid::default();
    let (got, events) = captured(|| {
        let started = start_currency(&said, "oanda", "A", stated_as("EUR"));
        let lister = source_currency(&said, "oanda", "A", Err(SILENT.into()));
        let again = start_currency(&said, "oanda", "A", silent());
        (started, lister, again)
    });
    assert_eq!(got.0, stated_as("EUR"));
    assert_eq!(got.1, stated_as("EUR"), "the lister's failure is answered with the stated EUR");
    assert_eq!(got.2, stated_as("EUR"), "so is a later silent start");
    assert!(!said.is_assumed("oanda", "A"), "never flipped to assumed");
    assert!(assumption_warns(&events).is_empty(), "no false 'assuming USD': {events:?}");

    // whoever stated it first: a rate source states GBP, then a START that reads nothing is told GBP
    let (got, events) = captured(|| {
        source_currency(&said, "ctrader", "B", Ok(asset("GBP")));
        start_currency(&said, "ctrader", "B", silent())
    });
    assert_eq!(got, stated_as("GBP"));
    assert!(!said.is_assumed("ctrader", "B"));
    assert!(assumption_warns(&events).is_empty(), "{events:?}");

    // the memory is per account: another account of the same venue is still assumed when it is silent
    assert_eq!(start_currency(&said, "oanda", "C", silent()), silent());
}

/// **The oanda lister's currency, WITH credentials** (review 2, MEDIUM-3: no test reached this branch): a summary
/// that fails is the ruling's USD, assumed and said once; one that states a currency passes untouched; and with
/// NO credentials nothing was asked, so there is nothing to assume over and the refusal stands.
#[test]
fn the_oanda_lister_assumes_over_a_silent_summary_only_with_credentials() {
    let said = AssumedCurrencySaid::default();
    let (got, events) = captured(|| {
        lister_currency(&said, "oanda", "L1", true, Err("oanda /v3/summary: timed out".into()))
    });
    assert_eq!(got, Ok("USD".to_string()));
    assert_eq!(assumption_warns(&events).len(), 1, "{events:?}");
    assert_eq!(
        lister_currency(&said, "oanda", "L2", true, Ok("EUR".into())),
        Ok("EUR".to_string())
    );
    assert_eq!(
        lister_currency(&said, "oanda", "L3", false, Err("oanda: no usable credentials".into())),
        Err("oanda: no usable credentials".to_string()),
        "no credentials: refused, never assumed"
    );
    assert_eq!(
        lister_currency(&said, "oanda", "L4", false, Ok("EUR".into())),
        Ok("EUR".to_string())
    );
}

/// **A word no `Asset` holds states no currency** (an empty one: no venue names it): a start's read is `None` (the
/// wire carries no currency and nothing is assumed), and a lister passes the word through as the venue wrote it,
/// remembering nothing and saying nothing.
#[test]
fn a_word_no_asset_holds_tells_nothing_and_assumes_nothing() {
    assert_eq!(read_as_asset(Ok(String::new())), None);
    assert_eq!(read_as_asset(Ok("EUR".into())), Some(Ok(asset("EUR"))));
    assert_eq!(read_as_asset(Err(SILENT.into())), Some(Err(SILENT.to_string())));
    let said = AssumedCurrencySaid::default();
    let (got, events) =
        captured(|| lister_currency(&said, "ctrader", "E", true, Ok(String::new())));
    assert_eq!(got, Ok(String::new()));
    assert!(assumption_warns(&events).is_empty(), "{events:?}");
    assert!(!said.has_stated("ctrader", "E", "USD"), "nothing remembered");
}

/// The fingerprint of a key set holding one api key (`secret`), as the lane takes it at every ask.
fn keys(secret: &str) -> Option<vike_secrets::account_credentials::CredentialFingerprint> {
    use vike_secrets::account_credentials::{AccountCredentials, CredentialFields};
    let account = CredentialFields::from_pairs([("API_KEY", secret)]);
    AccountCredentials::new(Some(1), Some(&account), None).fingerprint()
}

/// **Keys re-pointed under one label start the memory afresh** (A52 (a)): what the venue stated, what the engine
/// was told and that a warning was said all belonged to the OLD account, so a silent read of the NEW one is the
/// ruling's USD again (not the old account's EUR) and is warned once more. The same keys change nothing, another
/// account's memory is its own, and a memory that held nothing forgets nothing (and says nothing).
#[test]
fn keys_re_pointed_under_a_label_start_the_memory_afresh() {
    let said = AssumedCurrencySaid::default();
    said.bind("oanda", "A", keys("old"));
    start_currency(&said, "oanda", "A", stated_as("EUR"));
    start_currency(&said, "oanda", "B", silent());
    said.bind("oanda", "B", keys("b"));

    let (_, events) = captured(|| said.bind("oanda", "A", keys("old")));
    assert!(said.has_stated("oanda", "A", "EUR"), "the same keys forget nothing");
    assert!(events.is_empty(), "{events:?}");

    let (_, events) = captured(|| said.bind("oanda", "A", keys("new")));
    assert!(!said.has_stated("oanda", "A", "EUR"), "the stated EUR belonged to the old account");
    assert!(
        events.iter().any(|e| e.level == tracing::Level::WARN
            && e.message.contains("credentials changed under its label")),
        "the operator is told the memory was dropped: {events:?}"
    );
    assert!(said.is_assumed("oanda", "B"), "another account's memory is its own");

    // ...so the new account's silence is the ruling's USD, warned about once more
    let (told, events) = captured(|| start_currency(&said, "oanda", "A", silent()));
    assert_eq!(told, silent());
    assert_eq!(assumption_warns(&events).len(), 1, "{events:?}");
    // ...and an assumption of the old keys goes the same way
    said.bind("oanda", "A", keys("third"));
    assert!(!said.is_assumed("oanda", "A"), "the old keys' assumption is forgotten");

    // an account that never held anything forgets nothing and says nothing
    let (_, events) = captured(|| {
        said.bind("oanda", "C", None);
        said.bind("oanda", "C", keys("c"));
    });
    assert!(events.is_empty(), "{events:?}");
}

/// **A statement of the very currency the engine assumed ends the belt; any other currency does not, and an
/// assumption is never a statement** (A52 (b)): the proof a rate stamp lacks is `has_stated`, and the gatewayhub's
/// balance belt (`is_assumed`) lets go together with the node's own lift only for the assumed USD itself.
#[test]
fn only_a_statement_of_the_assumed_currency_ends_the_belt() {
    let said = AssumedCurrencySaid::default();
    assert_eq!(start_currency(&said, "oanda", "A", silent()), silent());
    assert!(!said.has_stated("oanda", "A", "USD"), "an assumed USD is not a statement");
    assert!(said.is_assumed("oanda", "A"));

    source_currency(&said, "oanda", "A", Err(SILENT.into()));
    assert!(!said.has_stated("oanda", "A", "USD"), "a failed read proves nothing either");

    source_currency(&said, "oanda", "A", Ok(asset("EUR")));
    assert!(said.has_stated("oanda", "A", "EUR") && said.has_stated("oanda", "A", " eur "));
    assert!(!said.has_stated("oanda", "A", "USD"), "the venue named EUR, not USD");
    assert!(said.is_assumed("oanda", "A"), "EUR cash under a USD label: still withheld");

    source_currency(&said, "oanda", "A", Ok(Asset::USD));
    assert!(said.has_stated("oanda", "A", "usd"));
    assert!(!said.is_assumed("oanda", "A"), "the venue confirms the label: the cash is in USD");
    // ...for that account only
    assert!(!said.has_stated("oanda", "B", "USD") && !said.has_stated("ig", "A", "USD"));
}

/// **A dukascopy account that STATES EUR stays EUR all the way to the node, with no false "not stated" line**
/// (review HIGH-1): the start's reply carries the stated currency unflagged, however the mounted pair is quoted, and
/// the only thing said is nothing at all. The read is the bridge's (`vike_dukascopy::ledger::currency_read`), over a
/// scripted sidecar that states EUR.
#[test]
fn a_eur_stating_dukascopy_account_is_told_as_eur_and_never_warned_about() {
    use vike_dukascopy::feed::{FEATURE_TICK_ACKS, FEATURE_TICKS};
    let (eur, _) =
        vike_dukascopy::test_support::attached(&[FEATURE_TICKS, FEATURE_TICK_ACKS], Some("EUR"));
    let said = AssumedCurrencySaid::default();
    let (told, events) = captured(|| {
        let read = vike_dukascopy::ledger::currency_read(&eur, "EURUSD")
            .expect("an attached sidecar that states EUR answers a currency");
        start_currency(&said, "dukascopy", "DEFAULT", read)
    });
    assert_eq!(told, stated_as("EUR"));
    assert!(events.iter().all(|e| e.level != tracing::Level::WARN), "{events:?}");
    assert!(!said.is_assumed("dukascopy", "DEFAULT"));
}
