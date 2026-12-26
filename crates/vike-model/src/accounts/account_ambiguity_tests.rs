use super::*;

fn key(word: &str) -> crate::accounts::account_keys::AccountRef {
    crate::accounts::account_keys::AccountRef::from_word(word)
        .unwrap_or_else(|e| panic!("a test's account key: {e}"))
}

#[test]
fn a_single_account_process_has_nothing_to_say() {
    use crate::Venue::{Binance, Bybit, Okx};
    let engines = [(Binance, key("binance")), (Bybit, key("bybit")), (Okx, key("okx"))];
    assert!(ambiguous_venues(engines).is_empty());
    assert_eq!(ambiguity_warning(&[]), None);
}

/// ⚠ **The ambiguity is scoped to the VENUE, never to the node** — §4.2: *"a box running
/// forty-nine binance accounts and one okx account keeps serving every account-less okx command
/// unchanged, and refuses only the binance ones."*
#[test]
fn ambiguity_is_per_venue_not_per_node() {
    use crate::Venue::{Binance, Okx};
    let engines = [(Binance, key("binance")), (Okx, key("okx")), (Binance, key("binance#ALT"))];
    let found = ambiguous_venues(engines);
    assert_eq!(found.len(), 1, "okx has one account and must not appear: {found:?}");
    assert_eq!(found[0].0, "binance");
    assert_eq!(
        found[0].1,
        vec!["binance".to_string(), "binance#ALT".to_string()],
        "engine order, so the DEFAULT account is listed first"
    );
}

#[test]
fn the_warning_names_the_rows_the_keys_and_every_account() {
    use crate::Venue::{Binance, Bybit};
    let found = ambiguous_venues([
        (Binance, key("binance")),
        (Binance, key("binance#ALT")),
        (Bybit, key("bybit")),
    ]);
    let text = ambiguity_warning(&found).expect("two binance accounts is something to say");
    assert!(!text.contains(".toml"), "no settings file may be named: {text}");
    assert!(text.contains("account table"), "names the ROW space: {text}");
    assert!(
        text.contains("unlabelled binance account row"),
        "names the default account's ROW: {text}"
    );
    assert!(text.contains("binance account row labelled ALT"), "names the labelled ROW: {text}");
    assert!(text.contains("binance#ALT"), "names the second ACCOUNT: {text}");
    assert!(!text.contains("bybit"), "a single-account venue is not named at all: {text}");
    assert!(text.contains("REFUSES"), "says what will happen: {text}");
    assert!(text.contains("market_exit"), "…and what still works: {text}");
}

/// The paste-safety rule, asserted rather than trusted: no credential key name can appear,
/// because nothing but a route key and a settings path is ever interpolated.
#[test]
fn the_warning_prints_no_credential_key_name() {
    const VENUE: &str = "binance";
    let venue = crate::Venue::Binance;
    let found = ambiguous_venues([(venue, key(VENUE)), (venue, key("binance#ALT"))]);
    let text = ambiguity_warning(&found).expect("something to say");
    // ⚠ The venue's credential-key PREFIX is DERIVED rather than spelled out. Written as a
    // literal it would be an ENV-SHAPED string — the upper-cased venue id with a trailing
    // underscore — which `vike-ops`' settings-registry scanner reads as a credential key this
    // module reads. It reads none, and that gate's exception tables are for the gate's OWN
    // machinery (`scan.rs`, `settings.rs`, its own test file), never for a test needle.
    // Deriving it also keeps the needle correct if `VENUE` ever changes.
    let key_prefix = format!("{}_", VENUE.to_uppercase());
    for needle in ["_API_KEY", "_API_SECRET", "_API_PASSPHRASE", key_prefix.as_str()] {
        assert!(!text.contains(needle), "{needle} must never be pasted: {text}");
    }
}

#[test]
fn a_refusal_names_every_candidate_and_the_one_it_used_to_pick() {
    let said = refusal(
        "submit",
        crate::Venue::Binance,
        &["binance".to_string(), "binance#ALT".to_string(), "binance#HEDGE".to_string()],
    );
    let crate::RefusalOrderAccount::Ambiguous { count, ref accounts, ref first, .. } = said else {
        panic!("an ambiguous refusal: {said:?}")
    };
    assert_eq!(count, 3, "{said}");
    assert_eq!(
        accounts.to_string(),
        "binance, binance#ALT, binance#HEDGE",
        "every candidate, in engine order"
    );
    assert_eq!(first, "binance", "the account the misroute reached");
    let text = said.to_string();
    assert!(text.contains("binance#ALT"), "{text}");
    assert!(text.contains("binance#HEDGE"), "{text}");
    assert!(text.contains("3 accounts"), "{text}");
    assert!(text.contains("Nothing was sent"), "{text}");
    assert!(
        text.contains("used to reach `binance`"),
        "names the account the misroute reached, so an operator can tell whether they were \
             relying on it: {text}"
    );
}

/// ⚠ **The refusal's advice has to match what this node does with the reducing verbs.** Naming an
/// account narrows them to that account's book, and only naming NONE reaches every account.
///
/// The old text said they "reach EVERY account of the venue", unqualified, and that an operator
/// command "cannot name" an account. An operator who wanted out of `ALT` alone followed it, sent
/// an account-less `flatten`, and closed the DEFAULT account too. That happened on a node that
/// honours `flatten binance BTCUSDT ALT` and advertises the capability. "Cannot name one yet" is
/// also false for a submit, whose ticket carries `account`, and now for a bracket and a combo,
/// whose specs carry one; it is still true for a conditional arm.
#[test]
fn a_refusal_steers_a_one_account_reduce_to_the_verb_that_names_it() {
    let said = refusal(
        "submit",
        crate::Venue::Binance,
        &["binance".to_string(), "binance#ALT".to_string()],
    );
    assert_eq!(said.id(), crate::RefusalOrderAccountId::Ambiguous);
    let text = said.to_string();
    assert!(
        text.contains("name it on `market_exit` / `mass_cancel` / `flatten`"),
        "names the narrowing: {text}"
    );
    assert!(text.contains("that account's book"), "…and what it narrows to: {text}");
    assert!(
        text.contains("naming NO account reach EVERY account"),
        "the fan-out is stated with its condition, never bare: {text}"
    );
    assert!(
        !text.contains("an operator command cannot name one yet"),
        "a submit CAN name its account: {text}"
    );
    assert!(text.contains("a submit's own `account`"), "…and the text says so: {text}");
    assert!(
        text.contains("a bracket and a combo (each its spec's `account`)"),
        "…and a bracket's and a combo's too: {text}"
    );
    assert!(
        text.contains("a conditional arm cannot name one yet"),
        "…while the one that cannot is named: {text}"
    );
}

/// The unheld-account refusal names the two facts that identify it — and, asserted just as
/// hard, does NOT name the books this node holds. That omission is the ruling (the edge
/// renders that list, before the Ack), so it is pinned rather than left to drift back in.
#[test]
fn an_unheld_account_refusal_names_the_account_and_lists_no_others() {
    let alt = crate::accounts::account_keys::AccountLabel::parse("NOSUCH").expect("a legal label");
    let said = unheld_account_refusal("submit", crate::Venue::Binance, &alt, None);
    assert_eq!(said.id(), crate::RefusalOrderAccountId::NotHeld);
    let text = said.to_string();
    assert!(text.contains("NOSUCH"), "names the account that was asked for: {text}");
    assert!(text.contains("binance"), "names the venue: {text}");
    assert!(text.contains("Nothing was sent"), "{text}");
    assert!(
        !text.contains("binance#"),
        "no route key of another account may appear — enumerating the node's books is the \
             EDGE's rendering, and a second copy here is the one nobody reads: {text}"
    );
}

/// …and the DEFAULT account has a spelling here too, through [`AccountLabel`]'s `Display`.
/// It is reachable: a payload may name `DEFAULT` on a venue this core runs no engine for at
/// all, which is an unheld account like any other.
#[test]
fn the_default_account_is_nameable_in_an_unheld_refusal() {
    let said = unheld_account_refusal(
        "submit",
        crate::Venue::Okx,
        &crate::accounts::account_keys::AccountLabel::Default,
        None,
    );
    assert_eq!(said.id(), crate::RefusalOrderAccountId::NotHeld);
    let text = said.to_string();
    assert!(text.contains("DEFAULT"), "the wire's spelling of the unlabelled account: {text}");
    assert!(text.contains("okx"), "{text}");
}

/// **An account that does NOT RUN is refused with its reason** (decision 0156): the composition
/// root named it and why, so the refusal says the account does not run and names that reason —
/// and says the order went to no paper book instead. With no reason (an account nobody named) the
/// sentence is the one it always was.
#[test]
fn a_not_running_account_is_refused_with_its_reason() {
    let alt = crate::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label");
    let said =
        unheld_account_refusal("submit", crate::Venue::Bybit, &alt, Some("no live credentials"));
    assert_eq!(said.id(), crate::RefusalOrderAccountId::NotRunning);
    let text = said.to_string();
    assert!(text.contains("submit REFUSED"), "{text}");
    assert!(text.contains("`ALT`") && text.contains("bybit"), "{text}");
    assert!(text.contains("does NOT RUN"), "{text}");
    assert!(text.contains("(no live credentials)"), "names the reason: {text}");
    assert!(text.contains("Nothing was sent"), "{text}");
    assert!(text.contains("not filled by a paper book"), "{text}");
    let unnamed = unheld_account_refusal("submit", crate::Venue::Bybit, &alt, None);
    assert_eq!(unnamed.id(), crate::RefusalOrderAccountId::NotHeld);
    let unnamed = unnamed.to_string();
    assert!(!unnamed.contains("does NOT RUN"), "{unnamed}");
    assert!(unnamed.contains("runs no engine for that account"), "{unnamed}");
}

/// The venue-less refusal names the account, says the venue is what is missing, and says the
/// command was NOT widened — the one sentence an operator who sent a narrowed panic button
/// needs in order to know their other books were not touched.
#[test]
fn an_account_without_a_venue_refusal_names_the_account_and_refuses_the_widening() {
    let alt = crate::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label");
    let said = account_without_venue_refusal("market_exit", &alt);
    assert_eq!(said.id(), crate::RefusalOrderAccountId::WithoutVenue);
    let text = said.to_string();
    assert!(text.contains("market_exit REFUSED"), "{text}");
    assert!(text.contains("`ALT`"), "names the account: {text}");
    assert!(text.contains("no venue"), "names what is missing: {text}");
    assert!(text.contains("Nothing was sent"), "{text}");
    assert!(text.contains("NOT widened"), "{text}");
}
