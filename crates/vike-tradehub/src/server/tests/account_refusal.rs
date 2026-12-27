//! [`account_refusal`] in isolation — the pure verdict for the fault
//! [`venue_refusal`]'s evidence cannot see. The symptom this closes is the one the spec opens
//! with: `vike-trader trade order submit binance/NOSUCH BTCUSDT buy 1` answered `accepted`,
//! because the node Acked the frame and the core refused the order out of band, on the far side
//! of the single-writer lane where no wire response can be reached.
//!
//! ⚠ **Two planes, one sentence.** The mount plane (`CommandWire::MountStrategy`) was a
//! declared residual when this suite was written and is checked now; its tests are below,
//! beside the submit ones, because the only thing that differs between the two verdicts is the
//! sentence's SUBJECT — and a suite that proved one plane and inferred the other would leave
//! exactly the arm this gate had already been wrong about once.
//!
//! ⚠ The roster these tests are written against is the ROUTE-KEY one
//! ([`crate::publish::PublisherHandle::engine_route_keys`]), not the venue one — a two-account
//! node publishes `binance` twice under `venues[].venue` and `["binance", "binance#ALT"]` under
//! `venues[].route_key`, and only the second can tell the two books apart.

use vike_model::TradingState;
use vike_model::Venue;
use vike_model::test_support::table;
use vike_tradehub_client::wire::CommandWire;
use vike_tradehub_core::ReconcileFirstBalance;

// The gates' WORDS, which every assertion below is about: each gate answers the refusal frame, whose id
// `venue_refusal.rs`'s `the_venue_gate_answers_the_frame_of_its_door_id` pins.
fn account_refusal(cmd: &CommandWire, route_keys: &[String]) -> Option<String> {
    // The rosters below name each engine by its key's word, as the frame does.
    let keys: Vec<vike_model::accounts::account_keys::AccountRef> =
        route_keys.iter().map(|k| vike_execution::testing::account_key(k)).collect();
    super::refusal::account_refusal(cmd, &keys).map(|refusal| refusal.text)
}

fn venue_refusal(cmd: &CommandWire, engines: &[String]) -> Option<String> {
    super::refusal::venue_refusal(cmd, engines).map(|refusal| refusal.text)
}

fn not_running_refusal(
    cmd: &CommandWire,
    not_running: &[vike_execution::ArmingNotRunningView],
) -> Option<String> {
    super::refusal::not_running_refusal(cmd, not_running).map(|refusal| refusal.text)
}

fn awaiting_balance_refusal(
    cmd: &CommandWire,
    blocks: &[vike_execution::VenueBlock],
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Option<String> {
    awaiting_balance_refusal_of(cmd, &[], blocks, facts)
}

/// [`awaiting_balance_refusal`] with the node's published open `orders`, their ids looked up in the test table.
fn awaiting_balance_refusal_of(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    blocks: &[vike_execution::VenueBlock],
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Option<String> {
    let sessions = table();
    super::refusal::awaiting_balance_refusal(cmd, orders, &sessions, blocks, facts)
        .map(|refusal| refusal.text)
}

/// A node running TWO accounts of one exchange plus a single-account venue — the configuration
/// `docs/decisions/0041-an-unmountable-venue-is-refused-at-the-preview.md`'s *What would reopen
/// this* named in advance, and the only one in which this gate has anything to say.
fn roster() -> Vec<String> {
    vec!["binance".to_string(), "binance#ALT".to_string(), "polymarket".to_string()]
}

fn submit(venue: &str, account: Option<&str>) -> CommandWire {
    CommandWire::Submit(vike_tradehub_client::wire::OrderRequestWire {
        order_client_id: "c-1".into(),
        venue: venue.into(),
        symbol: "SYM".into(),
        side: 1,
        qty: 1.0,
        order_type: "limit".into(),
        price: Some(1.0),
        trigger_price: None,
        reduce_only: false,
        account: account.map(str::to_string),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    })
}

/// The SECOND plane this gate answers for. Its account field has the same three wire states a
/// submit's does, and `CommandWire::MountStrategy`'s own doc rates a miss a rung WORSE: a
/// misrouted order is one order on the wrong book, a misrouted mount is every order that
/// strategy will ever place.
fn mount(venue: &str, account: Option<&str>) -> CommandWire {
    CommandWire::MountStrategy {
        venue: venue.into(),
        account: account.map(str::to_string),
        symbol: "SYM".into(),
        interval: "1m".into(),
        controller_id: None,
        file: Some("buy_hold.rhai".into()),
        name: None,
        rhai: None,
        params: serde_json::json!({}),
    }
}

/// A submit naming an account this node does not run is REFUSED ON THE WIRE, naming the
/// accounts that do exist. Before this it was Acked and refused out of band as a recent-events
/// note, so the client printed `accepted` over an order that never existed.
#[test]
fn a_submit_naming_an_unheld_account_is_refused_naming_the_roster() {
    let msg = account_refusal(&submit("binance", Some("NOSUCH")), &roster()).expect("refused");
    assert!(msg.contains("NOSUCH"), "the refusal quotes what was asked for: {msg}");
    assert!(msg.contains("binance"), "…and the venue it was asked for on: {msg}");
    assert!(msg.contains("ALT"), "…and the labelled account that DOES exist: {msg}");
    assert!(
        msg.contains("DEFAULT"),
        "…and the unlabelled one, under the one spelling a client can send back: {msg}"
    );
    // ⚠ The VENUE gate is silent on exactly this frame, which is why a second gate exists at
    // all rather than a wider first one: `binance` IS a venue this node runs.
    assert_eq!(
        venue_refusal(&submit("binance", Some("NOSUCH")), &["binance".to_string()]),
        None,
        "the venue question has a different, correct answer here — this is a second question"
    );
}

/// A submit naming an account this node DOES run is untouched — both spellings, because the
/// unlabelled account's key is the BARE VENUE ID and a gate that suffixed the label text
/// unconditionally would refuse the one book it names.
#[test]
fn a_submit_naming_a_held_account_is_not_refused() {
    assert_eq!(account_refusal(&submit("binance", Some("ALT")), &roster()), None);
    assert_eq!(account_refusal(&submit("binance", Some("DEFAULT")), &roster()), None);
    assert_eq!(
        account_refusal(&submit("polymarket", Some("DEFAULT")), &roster()),
        None,
        "a single-account venue's route key IS its venue id, so `DEFAULT` addresses it"
    );
}

/// ⚠ INHERITED FROM [`venue_refusal`]: an EMPTY roster means the core has not published yet and
/// is treated as UNKNOWN. Refusing here is a DEADLOCK, not a conservative default — a core
/// publishes when its state goes dirty and a refused command never reaches the core, so a
/// feed-less daemon that refused on an empty roster would refuse every command for ever.
///
/// The inheritance is structural as well as asserted: `engine_venues` and `engine_route_keys`
/// both project one `portfolio.venues`, so a caller can never hold one populated roster and one
/// empty one — which is what keeps this gate from being armed while the venue gate is blind.
/// ⚠ Every verb but a BRACKET — see `a_bracket_is_refused_while_the_roster_is_empty`.
#[test]
fn an_empty_roster_refuses_nothing() {
    assert_eq!(account_refusal(&submit("binance", Some("NOSUCH")), &[]), None);
    assert_eq!(account_refusal(&submit("anything-at-all", Some("ALT")), &[]), None);
    assert_eq!(account_refusal(&submit("binance", Some("DEFAULT")), &[]), None);
}

/// ⚠ A submit naming NO account is unchanged on every roster shape, including a multi-account
/// one. Its case belongs to `vike_core`'s `CoreThread::ambiguous_accounts` — a sender that
/// named NOTHING on a venue with several accounts — and this gate must not take it over: the
/// refusals read differently (*which book did you mean* against *you named a book I do not
/// have*), and folding them would tell an operator to name an account while this gate had no
/// account to check.
#[test]
fn a_submit_naming_no_account_is_never_refused_by_this_gate() {
    for roster in [roster(), vec!["binance".to_string()], Vec::new()] {
        assert_eq!(account_refusal(&submit("binance", None), &roster), None, "{roster:?}");
        assert_eq!(account_refusal(&submit("okx", None), &roster), None, "{roster:?}");
    }
}

/// ⚠ **THE RULING ON `DEFAULT`, and it is the same one the core made.** `DEFAULT` is a NAME,
/// never an omission, and it resolves through `route_key_of` — which renders the unlabelled
/// account as the BARE VENUE ID. So it matches a roster holding that id and is refused by a
/// roster that does not, which is the sharp edge: a node whose binance accounts are ALL
/// labelled runs no `binance` key, so `DEFAULT` names a book it does not have.
///
/// `vike_core`'s `naming_default_resolves_the_unlabelled_engine_of_a_two_engine_venue` and
/// `a_payload_naming_default_on_an_unmounted_venue_refuses_while_its_account_less_twin_does_not`
/// pin the two halves one plane down, and this gate composes the key with the SAME function
/// `CoreThread::route_for_payload_account` composes it with, so the two planes cannot disagree
/// about a spelling.
#[test]
fn naming_default_resolves_the_bare_venue_key_exactly_as_the_core_resolves_it() {
    // Held: the two-account node publishes the bare id beside the labelled one.
    assert_eq!(account_refusal(&submit("binance", Some("DEFAULT")), &roster()), None);
    // NOT held: every account of this venue is labelled, so there is no bare key to match.
    let all_labelled = vec!["binance#A".to_string(), "binance#B".to_string()];
    let msg = account_refusal(&submit("binance", Some("DEFAULT")), &all_labelled).expect("refused");
    assert!(msg.contains("`DEFAULT`"), "names the account that was asked for: {msg}");
    assert!(msg.contains("it runs: A, B"), "…and the two that exist: {msg}");
    // ⚠ …and `binance#DEFAULT` is NOT the key that was looked for. A gate that suffixed the
    // label text unconditionally would MATCH this roster and REFUSE the held one above — both
    // wrong, and both wrong silently. The key is unmintable (`route_key_of` never produces it,
    // because `AccountLabel::parse` refuses the reserved spelling), so the account beside it is
    // what the refusal names.
    // `binance#DEFAULT` is no key at all now (`AccountRef::from_word` refuses it): the roster holds `ALT` only.
    let decoy = vec!["binance#ALT".to_string(), "binance#ALT".to_string()];
    let msg = account_refusal(&submit("binance", Some("DEFAULT")), &decoy).expect("refused");
    assert!(
        msg.contains("it runs: ALT"),
        "the unmintable key names no account at all, so only `ALT` is held: {msg}"
    );
}

/// The venue is the OTHER half of the key, and a submit on a venue this roster knows nothing
/// about is [`venue_refusal`]'s refusal, not this one's. Answering here too would put two
/// sentences on one fault — `crate::config::no_engine_refusal` makes that argument for the
/// sentence it owns.
#[test]
fn a_venue_with_no_engine_at_all_is_the_venue_gates_refusal_not_this_ones() {
    assert_eq!(account_refusal(&submit("okx", Some("ALT")), &roster()), None);
    assert!(
        venue_refusal(&submit("okx", Some("ALT")), &["binance".to_string()]).is_some(),
        "…and the venue gate, which runs FIRST in `accept_command`, does answer it"
    );
}

/// ⚠ EXACT match, never case-folded or trimmed — [`venue_refusal`]'s rule one field along.
/// A label this gate cannot PARSE is deliberately not its refusal either: `parse_wire_account`
/// owns the charset, the length bound and the case-sensitivity that makes `alt` a different
/// string from `ALT`, and `lower_command` refuses on it INSIDE `accept_command`, before the
/// Ack. So `alt` is still refused at the edge — by the parser, in one sentence rather than two.
#[test]
fn the_match_is_exact_and_an_unparseable_label_belongs_to_the_parser() {
    let msg = account_refusal(&submit("binance", Some("ALTX")), &roster()).expect("refused");
    assert!(msg.contains("ALTX"), "a well-formed label that names no book is ours: {msg}");
    for slip in ["alt", "Alt", " ALT", "ALT "] {
        assert_eq!(
            account_refusal(&submit("binance", Some(slip)), &roster()),
            None,
            "`{slip}` is not readable as `ALT` here, and its refusal is `lower_command`'s"
        );
        assert!(
            vike_model::accounts::account_keys::parse_wire_account(slip).is_err(),
            "…which is only true because the PARSER refuses it: `{slip}`"
        );
    }
}

/// The printed roster is SORTED and DEDUPLICATED, like the venue gate's, and it names ONLY the
/// accounts of the venue that was asked about — a node running forty other books must not
/// answer a binance typo with all of them.
#[test]
fn the_named_accounts_are_scoped_to_the_venue_sorted_and_deduplicated() {
    let wide = vec![
        "binance#ALT".to_string(),
        "binance".to_string(),
        "binance#ALT".to_string(),
        "okx#TREASURY".to_string(),
        "polymarket".to_string(),
    ];
    let msg = account_refusal(&submit("binance", Some("NOSUCH")), &wide).expect("refused");
    assert!(msg.contains("ALT, DEFAULT"), "sorted, and deduped: {msg}");
    assert_eq!(
        msg,
        "this node runs no account `NOSUCH` of venue `binance` — it runs: ALT, DEFAULT. The \
         command was REFUSED rather than applied to another book of that venue: an order names \
         the book it is for, and a node that cannot honour the name must not choose one",
        "binance's accounts alone: no other venue's accounts, nor another venue at all"
    );
}

/// **THE MOUNT PLANE — the same defect one rung worse, and the reason this gate grew a
/// subject.** A `MountStrategy` naming an account this node does not run was Acked at the edge
/// and refused by `vike_core`'s `CoreThread::mount_strategy_runtime` as a recent-events note,
/// which is precisely the out-of-band shape this gate exists to delete for orders — except
/// that what is silently mis-Acked here is not one order but a strategy's whole future order
/// flow, sized against a book nobody named.
///
/// The refusal must NAME the account and the venue, exactly as the order plane's does: an
/// operator reading it learns which book they asked for and that this node does not hold it.
#[test]
fn a_mount_naming_an_unheld_account_is_refused_naming_the_roster() {
    let msg = account_refusal(&mount("binance", Some("NOSUCH")), &roster()).expect("refused");
    assert!(msg.contains("NOSUCH"), "the refusal quotes what was asked for: {msg}");
    assert!(msg.contains("binance"), "…and the venue it was asked for on: {msg}");
    assert!(msg.contains("ALT"), "…and the labelled account that DOES exist: {msg}");
    assert!(
        msg.contains("DEFAULT"),
        "…and the unlabelled one, under the one spelling a client can send back: {msg}"
    );
    // ⚠ The SUBJECT is what makes this sentence about a MOUNT rather than about an order. It is
    // `crate::config::no_engine_refusal`'s parameter one gate along, and it is the whole of the
    // wording change — the rest of the sentence is shared, because two spellings of one refusal
    // teach an operator to read two different faults into one situation.
    // ...and so not the order plane's subject, which would make a mount read as one order.
    assert!(msg.contains("The mount was REFUSED"), "the subject names the MOUNT: {msg}");
}

/// The mount plane inherits every one of this gate's silences, and none of them is re-decided
/// for it: a HELD account (both spellings), an account-less mount, and an EMPTY roster are all
/// byte-identical to before the arm existed. The last is the deadlock rule — a core publishes
/// when it goes dirty and a refused command never reaches the core.
#[test]
fn a_mount_is_refused_only_for_the_one_fault_this_gate_owns() {
    assert_eq!(account_refusal(&mount("binance", Some("ALT")), &roster()), None);
    assert_eq!(
        account_refusal(&mount("binance", Some("DEFAULT")), &roster()),
        None,
        "`DEFAULT` NAMES the unlabelled book, whose route key is the bare venue id"
    );
    assert_eq!(
        account_refusal(&mount("binance", None), &roster()),
        None,
        "an account-less mount is unchanged: absence is not this gate's subject"
    );
    assert_eq!(
        account_refusal(&mount("binance", Some("NOSUCH")), &[]),
        None,
        "an EMPTY roster is UNKNOWN, never `no engines` — refusing would deadlock the node"
    );
    assert_eq!(
        account_refusal(&mount("okx", Some("ALT")), &roster()),
        None,
        "a venue with no engine at all is `venue_refusal`'s sentence, not this one's"
    );
}

/// The three risk-REDUCING verbs, each naming `account` on `venue`, beside the SUBJECT each
/// one's refusal must carry.
fn reducers(venue: &str, account: Option<&str>) -> Vec<(&'static str, CommandWire)> {
    let account = account.map(str::to_string);
    vec![
        (
            "The mass-cancel",
            CommandWire::MassCancel {
                venue: Some(venue.into()),
                symbol: None,
                account: account.clone(),
            },
        ),
        (
            "The flatten",
            CommandWire::Flatten {
                venue: venue.into(),
                symbol: "SYM".into(),
                account: account.clone(),
            },
        ),
        ("The market exit", CommandWire::MarketExit { venue: Some(venue.into()), account }),
    ]
}

/// ⚠ **THE REDUCING PLANE — owner ruling "B", 2026-09-26.** A reducing verb naming an account
/// this node does not run is REFUSED ON THE WIRE, naming the accounts it does run, in the
/// sentence the submit and mount planes already share with only the SUBJECT changed.
///
/// This gate used to return `None` for all three, and the reason it gave was a ruling rather
/// than a gap: the core DROPPED the account and fanned the verb over every account of the
/// venue, so refusing a named one here would have refused a verb whose capability said it was
/// supported. The core honours the account now (`vike_core`'s reducing arms resolve it through
/// `route_for_payload_account`), and with that the named-but-unheld case became exactly the
/// misroute this gate exists for: Acked, then refused out of band by a core whose refusal no
/// wire response can reach.
#[test]
fn a_reducing_verb_naming_an_unheld_account_is_refused_naming_the_roster() {
    for (subject, cmd) in reducers("binance", Some("NOSUCH")) {
        let msg = account_refusal(&cmd, &roster()).unwrap_or_else(|| panic!("{subject}"));
        assert!(msg.contains("NOSUCH"), "{subject}: quotes what was asked for: {msg}");
        assert!(msg.contains("binance"), "{subject}: …and the venue: {msg}");
        assert!(msg.contains("ALT, DEFAULT"), "{subject}: …and the held roster: {msg}");
        assert!(
            msg.contains(&format!("{subject} was REFUSED")),
            "{subject}: the SUBJECT names the verb, not an order: {msg}"
        );
    }
}

/// …and every one of the gate's existing silences is INHERITED for the reducing plane rather
/// than re-decided: a HELD account (both spellings), an EMPTY roster (the deadlock rule), and a
/// venue with no engine at all (`venue_refusal`'s sentence).
#[test]
fn a_reducing_verb_is_refused_only_for_the_fault_this_gate_owns() {
    for account in ["ALT", "DEFAULT"] {
        for (subject, cmd) in reducers("binance", Some(account)) {
            assert_eq!(account_refusal(&cmd, &roster()), None, "{subject} naming {account}");
        }
    }
    for (subject, cmd) in reducers("binance", Some("NOSUCH")) {
        assert_eq!(account_refusal(&cmd, &[]), None, "{subject}: an EMPTY roster is UNKNOWN");
    }
    for (subject, cmd) in reducers("okx", Some("ALT")) {
        assert_eq!(account_refusal(&cmd, &roster()), None, "{subject}: the VENUE's question");
    }
}

/// ⚠ **A reducing verb naming NO account is never this gate's.** Decision 0254's door judges a venue-scoped
/// one ahead of it (`one_account_door.rs`), and the UNSCOPED panic button names neither a venue nor an account
/// and must reach every engine: a way OUT of a position that needed an argument to work would be worse than the
/// misroute the arm above closes.
#[test]
fn an_account_less_reducing_verb_and_the_panic_button_are_never_refused() {
    for roster in [roster(), Vec::new()] {
        for (subject, cmd) in reducers("binance", None) {
            assert_eq!(account_refusal(&cmd, &roster), None, "{subject}: {roster:?}");
        }
        for cmd in [
            CommandWire::MarketExit { venue: None, account: None },
            CommandWire::MassCancel { venue: None, symbol: None, account: None },
        ] {
            assert_eq!(account_refusal(&cmd, &roster), None, "{cmd:?} is the panic button");
        }
    }
}

/// ⚠ **An account named with NO venue is refused BY NAME, and the roster does not enter into
/// it.** An account label names one book OF a venue, so on its own it names nothing — and the
/// arm such a frame would otherwise reach is the GLOBAL one, every engine on the node. Unlike
/// the unheld-account refusal this is not a question the roster answers, so an empty roster
/// (UNKNOWN) refuses it too: there is no publish that could make it resolvable.
#[test]
fn an_account_named_with_no_venue_is_refused_whatever_the_roster() {
    for roster in [roster(), Vec::new()] {
        for (subject, cmd) in [
            (
                "The mass-cancel",
                CommandWire::MassCancel { venue: None, symbol: None, account: Some("ALT".into()) },
            ),
            (
                "The market exit",
                CommandWire::MarketExit { venue: None, account: Some("ALT".into()) },
            ),
        ] {
            let msg = account_refusal(&cmd, &roster)
                .unwrap_or_else(|| panic!("{subject} with no venue must refuse: {roster:?}"));
            assert!(msg.contains("`ALT`"), "{subject}: names the account: {msg}");
            assert!(msg.contains("no venue"), "{subject}: names what is missing: {msg}");
            assert!(msg.contains(&format!("{subject} was REFUSED")), "{subject}: {msg}");
        }
    }
}

/// The verbs that name NO account at all are not this gate's — order-scoped by order client id, or the
/// account-wide kill switch.
#[test]
fn a_verb_with_no_account_field_is_not_this_gates() {
    let roster = roster();
    for cmd in [
        CommandWire::Cancel("c-1".into()),
        CommandWire::Modify {
            order_client_id: "c-1".into(),
            new_qty: None,
            new_price: None,
            new_trigger_price: None,
        },
        CommandWire::SetTradingState(TradingState::Halted),
    ] {
        assert_eq!(account_refusal(&cmd, &roster), None, "{cmd:?} is not this gate's");
    }
}

/// A bracket on `venue` that names NO account — the shape the tests below start from ([`bracket_on`]
/// names one).
fn bracket(venue: &str) -> CommandWire {
    CommandWire::Bracket(vike_tradehub_client::wire::OrderBracketWire {
        order_client_id: None,
        venue: venue.into(),
        symbol: "SYM".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(1.0),
        stop_loss: 0.9,
        take_profit: 1.1,
        account: None,
    })
}

/// ⚠ **A bracket goes ONLY to a venue whose one account is the default one.** On the two-account
/// venue the core would refuse it as ambiguous, but AFTER this node's `Ack`, so the client would
/// print success over a bracket that never existed. This gate says so before the `Ack`, and it names
/// the accounts.
#[test]
fn a_bracket_goes_only_to_a_venue_whose_one_account_is_the_default() {
    assert_eq!(account_refusal(&bracket("polymarket"), &roster()), None, "one default account");
    let msg = account_refusal(&bracket("binance"), &roster()).expect("two accounts: refused");
    assert!(msg.contains("binance"), "the refusal names the venue: {msg}");
    assert!(msg.contains("ALT") && msg.contains("DEFAULT"), "...and both accounts: {msg}");
    assert!(msg.contains("bracket"), "...and says what was refused: {msg}");
    // ⚠ ONE ORDER across the gate: the rendered labels sorted as strings, exactly as the
    // submit/mount/reduce sentence above prints them (`ALT, DEFAULT`), never `AccountLabel`'s own
    // `Ord`, which would put `DEFAULT` first.
    assert!(msg.contains("ALT, DEFAULT"), "...in the gate's one order: {msg}");
}

/// ⚠ **A venue whose ONLY account is labelled refuses too**, and this is the one shape that is a
/// silent misroute without this gate. The core looks for a bare `binance` route key, finds none, and
/// falls back to engine 0, which may be another exchange's book.
#[test]
fn a_bracket_on_a_venue_whose_only_account_is_labelled_is_refused() {
    let roster = vec!["binance#ALT".to_string(), "polymarket".to_string()];
    let msg = account_refusal(&bracket("binance"), &roster).expect("refused");
    assert!(msg.contains("ALT"), "{msg}");
}

/// A venue whose accounts are ALL labelled refuses whatever their number, naming every one: with
/// two of them the core would refuse it as ambiguous after the `Ack`, and with neither labelled
/// account the default there is no book this frame could mean.
#[test]
fn a_bracket_on_a_venue_with_two_labelled_accounts_is_refused_naming_both() {
    let roster = vec!["binance#A".to_string(), "binance#B".to_string(), "polymarket".to_string()];
    let msg = account_refusal(&bracket("binance"), &roster).expect("refused");
    assert!(msg.contains("A, B"), "{msg}");
    assert_eq!(
        msg,
        "venue `binance` runs these accounts on this node: A, B. A bracket that names no account \
         goes only to a venue whose one account is the default one; name the account it is for. \
         The bracket was REFUSED rather than applied to one of them",
        "the two labelled accounts and no unlabelled one"
    );
}

/// ⚠ The bracket gate decides which keys are a venue's by the key's VENUE: the command's venue word read once,
/// exactly (`Venue::from_word`), and compared with each typed key, over the whole roster: each venue's default and
/// labelled keys are its own, and no other roster venue's are.
#[test]
fn the_route_key_predicate_agrees_with_route_key_of_for_every_roster_venue() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let alt = AccountLabel::parse("ALT").expect("a legal label");
    for &owner in vike_model::VENUES {
        let venue_of = Venue::from_word(owner).expect("a roster venue");
        for label in [AccountLabel::Default, alt] {
            let key = AccountRef { venue: venue_of, label };
            for &venue in vike_model::VENUES {
                assert_eq!(
                    Venue::from_word(venue) == Some(key.venue),
                    venue == owner,
                    "is `{key}` a key of `{venue}`?"
                );
            }
        }
    }
}

/// ⚠ **The venue's route keys are counted RAW**, because the core counts ENGINES
/// (`vike_core`'s `CoreThread::engines_of_venue`) and never parses a label to do it. A gate that
/// deduplicated, or dropped a key whose label it could not parse, could answer "exactly one" where
/// the core answers "several" — and the core's answer arrives after the `Ack`. Neither shape is
/// mintable today (`route_key_of` renders only parsed labels, and the publisher documents one key
/// per engine), which is why it is pinned here rather than left to hold by accident.
#[test]
fn a_brackets_venue_is_counted_raw_as_the_core_counts_engines() {
    for roster in [
        vec!["binance".to_string(), "binance".to_string()],
        vec!["binance".to_string(), "binance#NOTALABEL".to_string()],
    ] {
        assert!(
            account_refusal(&bracket("binance"), &roster).is_some(),
            "two keys of one venue are two engines, whatever they spell: {roster:?}"
        );
    }
    // ...and a key of ANOTHER venue that merely starts with this one's name is not this venue's.
    let roster = vec!["binance".to_string(), "bybit".to_string()];
    assert_eq!(account_refusal(&bracket("binance"), &roster), None, "{roster:?}");
}

/// ⚠ **The one verb an EMPTY roster refuses.** Every other verb treats empty as UNKNOWN
/// (`an_empty_roster_refuses_nothing` above), because refusing them all would stop a feed-less core
/// from ever publishing. A refused bracket leaves every other command flowing, and "this venue's one
/// account is the default" is a claim an empty roster cannot back.
#[test]
fn a_bracket_is_refused_while_the_roster_is_empty() {
    let msg = account_refusal(&bracket("binance"), &[]).expect("refused, unlike every other verb");
    assert!(msg.contains("not published"), "{msg}");
    assert!(msg.contains("first snapshot"), "...and says what ends the window: {msg}");
}

/// A venue this node runs NO engine for is the venue gate's sentence, not this one's: two sentences
/// on one fault teach an operator to read two faults into it.
#[test]
fn a_bracket_on_a_venue_this_node_does_not_run_is_the_venue_gates() {
    assert_eq!(account_refusal(&bracket("okx"), &roster()), None);
    assert!(
        venue_refusal(&bracket("okx"), &["binance".to_string(), "polymarket".to_string()])
            .is_some()
    );
}

/// [`bracket`] naming `account` (the wire spelling: a label, or `DEFAULT`).
fn bracket_on(venue: &str, account: &str) -> CommandWire {
    match bracket(venue) {
        CommandWire::Bracket(mut b) => {
            b.account = Some(account.to_string());
            CommandWire::Bracket(b)
        }
        other => other,
    }
}

/// ⚠ **A bracket that NAMES an account is judged like a submit naming one**: the key must be on the
/// roster, `DEFAULT` is the bare venue id, and a miss is the plane's one sentence naming the books the
/// node does run. The account-less bracket keeps today's refusal on the very same rosters: naming an
/// account is an opt-in, never a loosening for the bracket that names none.
#[test]
fn a_bracket_naming_an_account_is_judged_like_a_submit_naming_one() {
    assert_eq!(account_refusal(&bracket_on("binance", "ALT"), &roster()), None, "a held account");
    assert_eq!(account_refusal(&bracket_on("binance", "DEFAULT"), &roster()), None, "the bare key");
    let msg = account_refusal(&bracket_on("binance", "NOSUCH"), &roster()).expect("refused");
    assert!(
        msg.contains("NOSUCH") && msg.contains("ALT, DEFAULT"),
        "names the books it runs: {msg}"
    );
    assert!(msg.contains("The bracket was REFUSED"), "{msg}");
    // A venue whose accounts are ALL labelled: naming one is accepted (the account-less bracket was
    // refused there, because the core's engine-0 fallback may be another exchange's book).
    let labelled = vec!["binance#ALT".to_string(), "polymarket".to_string()];
    assert_eq!(account_refusal(&bracket_on("binance", "ALT"), &labelled), None);
    assert!(account_refusal(&bracket_on("binance", "DEFAULT"), &labelled).is_some(), "not held");
    // ...and the ACCOUNT-LESS bracket is refused on both rosters, as it always was.
    assert!(account_refusal(&bracket("binance"), &roster()).is_some());
    assert!(account_refusal(&bracket("binance"), &labelled).is_some());
    // A label this gate cannot parse is `lower_command`'s refusal, as for a submit.
    assert_eq!(account_refusal(&bracket_on("binance", "bad label!"), &roster()), None);
}

/// A named bracket is still the one verb an EMPTY roster refuses: "this account runs" is a claim an
/// empty roster cannot back, and the refusal leaves every other command flowing.
#[test]
fn a_named_bracket_is_refused_while_the_roster_is_empty() {
    let msg = account_refusal(&bracket_on("binance", "ALT"), &[]).expect("refused");
    assert!(msg.contains("not published") && msg.contains("first snapshot"), "{msg}");
}

/// The two gates that read an ACCOUNT of a command read a bracket's own: a named bracket for an
/// account that does not run, or that waits for its balance, is refused naming THAT account, while the
/// default account's account-less bracket beside it is not (it used to be judged as the default
/// account whatever it named, which would let `ALT`'s bracket past the hold on `ALT`).
#[test]
fn the_not_running_and_waiting_gates_read_a_brackets_account() {
    let not_running = [vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label"),
        ),
        tier: Some(vike_model::AccountTier::Demo),
        reason: "no credentials".into(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let msg = not_running_refusal(&bracket_on("binance", "ALT"), &not_running).expect("refused");
    assert!(
        msg.contains("account `ALT` of venue `binance`") && msg.contains("The bracket"),
        "{msg}"
    );
    assert_eq!(not_running_refusal(&bracket("binance"), &not_running), None, "the default runs");

    let (facts, _synced) = facts_waiting();
    let held = awaiting(&bracket_on("binance", "ALT"), Some(&facts));
    let msg = held.expect("held");
    assert!(
        msg.contains("account `ALT` of venue `binance`") && msg.contains("The bracket"),
        "{msg}"
    );
    assert_eq!(
        awaiting(&bracket("binance"), Some(&facts)),
        None,
        "the default account does not wait"
    );
}

/// **An order to an FX account the closed market holds is refused, naming the open** (owner ruling 2026-11-13;
/// decision 0156 item 2): the NOT RUNNING entry the gatewayhub's `fx_market_closed` refusal becomes carries the words
/// (`vike_tradehub_core::ArmingNotRunning::view_at`, on a fixed Saturday), and the door's refusal says them.
#[test]
fn an_order_to_an_fx_account_the_closed_market_holds_is_refused_naming_the_open() {
    let saturday =
        vike_model::time::parse_utc_timestamp_ms("2026-11-14T12:00:00Z").expect("an instant");
    let held = vike_tradehub_core::ArmingNotRunning {
        venue: "fxcm".to_string(),
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier: Some(vike_model::AccountTier::Demo),
        block: vike_model::ArmingBlock::FxMarketClosed,
    }
    .view_at(saturday);
    let msg = not_running_refusal(&submit("fxcm", None), &[held]).expect("refused");
    assert!(msg.contains("does NOT RUN"), "{msg}");
    assert!(msg.contains("FX market closed: login at 2026-11-15T21:00:00Z"), "{msg}");
    assert!(msg.contains("The command") && msg.contains("tier `demo`"), "{msg}");
}

/// **An order to an account the node stopped in its OWN words shows ONE id, the door's**: the row's id
/// (`ArmingNotRunningView::refusal_id`) is for the row's readers, and the door's refusal holds the row's bare words.
#[test]
fn an_order_to_an_account_stopped_in_the_nodes_own_words_shows_one_id() {
    let restart = crate::refusals::RefusalTradehubNotRunning::RestartRequired;
    let not_running = [vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label"),
        ),
        tier: Some(vike_model::AccountTier::Demo),
        reason: restart.to_string(),
        block: None,
        refusal_id: restart.checked_error().map(Into::into),
    }];
    let refused =
        super::refusal::not_running_refusal(&submit("binance", Some("ALT")), &not_running)
            .expect("refused");
    let shown = vike_utility::errors::render_refusal(&refused.id, &refused.text);
    assert_eq!(shown.matches("error [").count(), 1, "ONE id: {shown}");
    assert!(
        shown.starts_with(
            "error [tradehub.door.account_not_running]: account `ALT` of venue `binance`"
        ),
        "{shown}"
    );
    assert!(shown.contains("does NOT RUN on this node: restart required to start."), "{shown}");
}

/// Decision 0156 item 2: a command to an account this node knows and does NOT run is REFUSED ON
/// THE WIRE with the reason the mount gave it — never Acked into the core, never routed to another
/// book of the venue, never filled by a paper simulator standing in for it. The node here runs
/// binance's `ALT` account; its DEFAULT account and okx's do not run.
#[test]
fn a_command_to_an_account_that_does_not_run_is_refused_naming_its_reason() {
    let not_running = [
        vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "binance",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: Some(vike_model::AccountTier::Live),
            reason: "no credentials".into(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        },
        vike_execution::ArmingNotRunningView {
            account: vike_model::accounts::account_keys::AccountNamed::of(
                "okx",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: Some(vike_model::AccountTier::Demo),
            reason: "flags.tradehub_live off".into(),
            block: Some(vike_model::ArmingBlock::LiveSwitchOff),
            refusal_id: None,
        },
    ];
    // An account-less order addresses the DEFAULT account: it does not run, so it is refused —
    // before the decision it would have reached a paper engine standing in for it.
    for (cmd, subject) in [
        (submit("binance", None), "The command"),
        (submit("binance", Some("DEFAULT")), "The command"),
        (mount("binance", None), "The mount"),
    ] {
        let msg = not_running_refusal(&cmd, &not_running).expect("refused");
        assert!(msg.contains("does NOT RUN") && msg.contains("no credentials"), "{msg}");
        assert!(msg.contains("tier `live`") && msg.contains(subject), "{msg}");
        assert!(msg.contains("no paper simulator stands in"), "{msg}");
    }
    let okx = not_running_refusal(&submit("okx", None), &not_running).expect("refused");
    assert!(okx.contains("flags.tradehub_live off") && okx.contains("tier `demo`"), "{okx}");
    // CONTROL: the account that runs passes this gate, and so does a venue it knows nothing of
    // (the venue gate's business).
    assert_eq!(not_running_refusal(&submit("binance", Some("ALT")), &not_running), None);
    assert_eq!(not_running_refusal(&submit("polymarket", None), &not_running), None);
    // The reducing plane keeps its fan-out: an account-less cancel-all reaches what runs.
    let cancel_all =
        CommandWire::MassCancel { venue: Some("binance".into()), account: None, symbol: None };
    assert_eq!(not_running_refusal(&cancel_all, &not_running), None);
    // No list, no verdict: a node with every account running.
    assert_eq!(not_running_refusal(&submit("binance", None), &[]), None);
}

// ---- an account still waiting for its venue balance (decisions 0169 and 0246) ----

/// The source a start of `binance`'s `ALT` account and `polymarket`'s default one announced a wait to.
fn facts_waiting() -> (
    crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry,
    std::sync::Arc<ReconcileFirstBalance>,
) {
    let facts = crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry::default();
    let synced = ReconcileFirstBalance::new();
    facts.engine_awaiting_balance(vike_execution::testing::account_key("binance#ALT"), &synced);
    facts.engine_awaiting_balance(vike_execution::testing::account_key("polymarket"), &synced);
    (facts, synced)
}

/// [`awaiting_balance_refusal`] on a node whose blocks show nothing held.
fn awaiting(
    cmd: &CommandWire,
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Option<String> {
    awaiting_balance_refusal(cmd, &[], facts)
}

/// **A close is one by what the position says**: a plain sell the book covers is not held for a balance, nothing is
/// trapped by waiting; the same sell past the position opens, and is.
#[test]
fn an_account_awaiting_its_balance_is_not_stopped_from_closing_with_no_flag() {
    let (facts, _synced) = facts_waiting();
    let sell = |qty| {
        let CommandWire::Submit(mut req) = submit("binance", Some("ALT")) else { unreachable!() };
        (req.side, req.qty) = (-1, qty);
        CommandWire::Submit(req)
    };
    let blocks = [vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance#ALT"),
        symbol: "SYM".into(),
        positions: vec![vike_execution::PositionView {
            venue: "binance".into(),
            symbol: "SYM".into(),
            position_side: vike_model::events::PositionSide::Both,
            size: 2.0,
            average_price: 1.0,
            unrealized: 0.0,
            mark_source: None,
            leverage: 0.0,
            liquidation_price: 0.0,
            margin_mode: vike_model::MarginMode::Cross,
            isolated_margin: None,
            shares: Vec::new(),
        }],
        ..vike_execution::VenueBlock::default()
    }];
    assert_eq!(awaiting_balance_refusal(&sell(2.0), &blocks, Some(&facts)), None);
    assert!(awaiting_balance_refusal(&sell(3.0), &blocks, Some(&facts)).is_some());
}

/// **An operator's modify that GROWS its order past a covered close is refused at the door until the cell lands**
/// (decision 0246's amendment of 2026-12-20, the owner's В3 and В6): the core's replay re-applies an operator's
/// command, so the door judges it. A buy grown is refused; a buy shrunk, a price moved and a sell grown inside the
/// long it closes go; the sell grown past the long is refused; once the balance lands the growth goes.
#[test]
fn an_operator_growing_modify_is_refused_at_the_door_until_the_cell_lands() {
    let (facts, synced) = facts_waiting();
    let modify = |id: &str, qty: Option<f64>, price: Option<f64>| CommandWire::Modify {
        order_client_id: id.to_string(),
        new_qty: qty,
        new_price: price,
        new_trigger_price: None,
    };
    let open_buy = published("OPEN_BUY", Some("ALT"), vike_model::OrderStatus::Accepted);
    let mut close_sell =
        (*published("CLOSE_SELL", Some("ALT"), vike_model::OrderStatus::Accepted)).clone();
    close_sell.side = -1;
    let orders = [(*open_buy).clone(), close_sell];
    let blocks = [vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance#ALT"),
        symbol: "BTCUSDT".into(),
        positions: vec![vike_execution::PositionView {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            position_side: vike_model::events::PositionSide::Both,
            size: 2.0,
            average_price: 100.0,
            unrealized: 0.0,
            mark_source: None,
            leverage: 0.0,
            liquidation_price: 0.0,
            margin_mode: vike_model::MarginMode::Cross,
            isolated_margin: None,
            shares: Vec::new(),
        }],
        ..vike_execution::VenueBlock::default()
    }];
    let judged =
        |cmd: &CommandWire| awaiting_balance_refusal_of(cmd, &orders, &blocks, Some(&facts));
    let refused = judged(&modify("OPEN_BUY", Some(3.0), None)).expect("a buy grown opens more");
    assert!(refused.contains("The modify was REFUSED"), "{refused}");
    assert!(refused.contains("awaiting the venue balance"), "{refused}");
    assert_eq!(judged(&modify("OPEN_BUY", Some(0.5), None)), None, "a shrink goes");
    assert_eq!(judged(&modify("OPEN_BUY", None, Some(101.0))), None, "a price move goes");
    assert_eq!(judged(&modify("CLOSE_SELL", Some(2.0), None)), None, "covered by the long");
    assert!(judged(&modify("CLOSE_SELL", Some(3.0), None)).is_some(), "past the long it opens");
    assert_eq!(judged(&modify("NO_SUCH", Some(3.0), None)), None, "no open row: the core decides");
    synced.land();
    assert_eq!(judged(&modify("OPEN_BUY", Some(3.0), None)), None, "the balance landed");
}

fn reducing(venue: &str, account: Option<&str>) -> CommandWire {
    match submit(venue, account) {
        CommandWire::Submit(mut req) => {
            req.reduce_only = true;
            CommandWire::Submit(req)
        }
        other => other,
    }
}

/// The 2026-10-18 okx drill: an order three seconds after a hot start was judged on the engine's SEED cash.
/// While the account's venue balance has not landed the door holds its OPENING orders, in words that say what
/// to do, and holds nothing else: a reducing order, a cancel, a flatten and a market exit still go.
#[test]
fn an_account_awaiting_its_balance_is_refused_an_opening_order_and_nothing_that_reduces_risk() {
    let (facts, _synced) = facts_waiting();
    let held = |cmd: &CommandWire| awaiting(cmd, Some(&facts));

    for (cmd, subject) in [
        (submit("binance", Some("ALT")), "The order"),
        (mount("binance", Some("ALT")), "The mount"),
        (bracket("polymarket"), "The bracket"),
    ] {
        let msg = held(&cmd).unwrap_or_else(|| panic!("{cmd:?} must be held"));
        assert!(msg.contains("awaiting the venue balance after the account start"), "{msg}");
        assert!(msg.contains("retry in a few seconds"), "the operator is told what to do: {msg}");
        assert!(msg.contains(subject) && msg.contains("REFUSED"), "{msg}");
        assert!(msg.contains("Reducing orders, cancels"), "...and what is NOT held: {msg}");
    }
    let msg = held(&submit("binance", Some("ALT"))).expect("held");
    assert!(msg.contains("account `ALT` of venue `binance`"), "it names the book: {msg}");

    let reducing_plane = [
        reducing("binance", Some("ALT")),
        CommandWire::Cancel("c-1".into()),
        CommandWire::Modify {
            order_client_id: "c-1".into(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        CommandWire::MassCancel {
            venue: Some("binance".into()),
            account: Some("ALT".into()),
            symbol: None,
        },
        CommandWire::Flatten {
            venue: "binance".into(),
            symbol: "SYM".into(),
            account: Some("ALT".into()),
        },
        CommandWire::MarketExit { venue: Some("binance".into()), account: Some("ALT".into()) },
    ];
    for cmd in reducing_plane {
        assert_eq!(held(&cmd), None, "{cmd:?} reduces risk and is never held");
    }
}

/// Only the account that waits is held: its sibling of the same venue, another venue, a surface with no
/// source, and an account no start ever announced (a `paper` account, a venue with no reconcile leg) are not.
#[test]
fn only_the_account_that_waits_is_held() {
    let (facts, synced) = facts_waiting();
    assert_eq!(awaiting(&submit("binance", None), Some(&facts)), None, "DEFAULT");
    assert_eq!(awaiting(&submit("binance", Some("BOB")), Some(&facts)), None);
    assert_eq!(awaiting(&submit("okx", None), Some(&facts)), None);
    assert_eq!(awaiting(&submit("binance", Some("ALT")), None), None, "no source");
    let unannounced =
        crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry::default();
    assert_eq!(
        awaiting(&submit("binance", Some("ALT")), Some(&unannounced)),
        None,
        "a start that announced nothing holds nothing"
    );
    // A label the gate cannot parse is `lower_command`'s refusal, not this gate's.
    assert_eq!(awaiting(&submit("binance", Some("bad label!")), Some(&facts)), None);

    // And once the balance has landed, the account is released.
    synced.land();
    assert_eq!(awaiting(&submit("binance", Some("ALT")), Some(&facts)), None);
}

/// **The BOOT's accounts wait like a hot start's, each on its OWN cell** (decision 0246): two accounts of one
/// node, one whose venue answered and one whose balance read failed. The door lets the first trade and refuses
/// the second BY NAME, with the leg's reason in words, and releases it only when its own balance lands. Nothing
/// the failed account says touches the other.
#[test]
fn a_failed_balance_read_refuses_that_account_by_name_and_leaves_the_other_open() {
    let facts = crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry::default();
    let (good, bad) = (ReconcileFirstBalance::new(), ReconcileFirstBalance::new());
    facts.engine_awaiting_balance(vike_execution::testing::account_key("binance"), &good);
    facts.engine_awaiting_balance(vike_execution::testing::account_key("binance#ALT"), &bad);

    // Before either answered: both are held, each with the premise "not reached yet".
    for account in [None, Some("ALT")] {
        let msg = awaiting(&submit("binance", account), Some(&facts)).expect("not landed: held");
        assert!(msg.contains("the first reconcile pass has not reached this account yet"), "{msg}");
    }

    // The default account's venue answers; the ALT account's balance read fails.
    good.land();
    bad.fail("balance fetch failed: HTTP 401 invalid API-key");
    assert_eq!(
        awaiting(&submit("binance", None), Some(&facts)),
        None,
        "the account whose balance landed trades"
    );
    let msg = awaiting(&submit("binance", Some("ALT")), Some(&facts))
        .expect("the failed read keeps its account refused");
    assert!(msg.contains("account `ALT` of venue `binance`"), "it names the book: {msg}");
    assert!(
        msg.contains("Why it has not landed: balance fetch failed: HTTP 401 invalid API-key."),
        "and says why, in the leg's words: {msg}"
    );
    assert!(msg.contains("REFUSED") && msg.contains("Reducing orders, cancels"), "{msg}");
    // The reducing plane of the refused account is untouched: nothing is trapped by waiting.
    assert_eq!(awaiting(&reducing("binance", Some("ALT")), Some(&facts)), None);

    // The pass that finally answers releases it.
    bad.land();
    assert_eq!(awaiting(&submit("binance", Some("ALT")), Some(&facts)), None);
}

/// The hold reaches the order THROUGH `accept_command`, the production call the table above bypasses: an
/// opening order is refused before anything is lowered or sent, the same order is accepted the moment the
/// flag rises, and a reducing order was never in the way. The paper core exists only to supply a real
/// `CommandSink`.
///
/// ⚠ KILL PROOF: drop the `awaiting_balance_refusal` call from `accept_command` and the first
/// `expect_err` finds an accepted order.
#[test]
fn accept_command_holds_an_opening_order_until_the_balance_lands() {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        "AWAITING_BALANCE_TOKEN",
        Some(3_000_000_000),
    );
    let sink = mount.handle.command_sink();
    let (facts, synced) = facts_waiting();
    let mut limits = super::control::ControlLimits::new(super::control::ControlLimitsConfig {
        max_notional: None,
        rate_per_sec: 1e9,
    });
    let mut accept = |cmd: CommandWire| {
        super::control::accept_command(
            cmd,
            None,
            &mut limits,
            &sink,
            None,
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            Some(&facts),
            None,
            None,
        )
    };

    let err = accept(submit("binance", Some("ALT"))).expect_err("held: the balance has not landed");
    let msg = err.message();
    assert!(msg.contains("awaiting the venue balance after the account start"), "{msg}");
    assert!(!err.is_fatal(), "a hold never closes the surface");
    // The reducing order is not in the way of the account that waits.
    assert!(accept(reducing("binance", Some("ALT"))).is_ok(), "a reducing order goes");

    synced.land();
    assert!(accept(submit("binance", Some("ALT"))).is_ok(), "the balance landed: accepted");
    mount.handle.shutdown_and_join();
}

/// A published order of `account` of binance, under `order_client_id`, in `status`.
fn published(
    order_client_id: &str,
    account: Option<&str>,
    status: vike_model::OrderStatus,
) -> std::sync::Arc<vike_execution::OrderView> {
    std::sync::Arc::new(vike_execution::OrderView {
        data_delay: None,
        order_client_id: vike_model::test_support::key(order_client_id),
        venue: Venue::Binance.into(),
        account: account
            .map(|a| vike_model::accounts::account_keys::AccountLabel::parse(a).expect("a label")),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    })
}

/// A MODIFY of an order whose account does not run is refused at the door, naming the account and its reason
/// (decision 0305's verb table, `amend`: refused; the owner's A1 of 2026-11-29): the account is the order's OPEN
/// published row's. The core refuses it too (`vike_core`'s `modify_resting`), after the `Ack`; the door says it first.
/// A modify of the running default account's order goes on, and so does one whose only row ended (no open row names
/// an account: the core is the last word).
///
/// ⚠ KILL PROOF: drop the `named_order_on_stopped_account_refusal` call from `accept_command` and the first
/// `expect_err` finds an accepted modify.
#[test]
fn accept_command_refuses_a_modify_of_an_order_on_an_account_that_does_not_run() {
    use vike_model::OrderStatus;
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        "MODIFY_ON_A_STOPPED_ACCOUNT_TOKEN",
        Some(3_000_000_000),
    );
    let sink = mount.handle.command_sink();
    let mut limits = super::control::ControlLimits::new(super::control::ControlLimitsConfig {
        max_notional: None,
        rate_per_sec: 1e9,
    });
    let not_running = [vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a label"),
        ),
        tier: Some(vike_model::AccountTier::Demo),
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    let rows = [
        published("m-alt", Some("ALT"), OrderStatus::Accepted),
        published("m-default", None, OrderStatus::Accepted),
        published("m-ended", Some("ALT"), OrderStatus::Filled),
    ];
    // the rows are keyed in the test table, the core's and the door's: the door looks a modify's id up there
    let modify = |order_client_id: &str| CommandWire::Modify {
        order_client_id: order_client_id.into(),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    };
    let mut accept = |cmd: CommandWire| {
        let named = crate::publish::named_orders(&cmd, &rows, &table());
        super::control::accept_command(
            cmd,
            None,
            &mut limits,
            &sink,
            None,
            &[],
            &[],
            &not_running,
            &[],
            &named,
            &[],
            &[],
            None,
            None,
            None,
        )
    };

    let err = accept(modify("m-alt")).expect_err("refused: its account does not run");
    let msg = err.message();
    assert!(
        msg.contains("account `ALT` of venue `binance`")
            && msg.contains("account inactive")
            && msg.contains("The modify was REFUSED"),
        "{msg}"
    );
    assert!(!err.is_fatal(), "a refusal never closes the surface");
    assert!(accept(modify("m-default")).is_ok(), "the running account's order is modified");
    assert!(accept(modify("m-ended")).is_ok(), "an ended row names no account to refuse by");
    mount.handle.shutdown_and_join();
}

/// Every ORDER verb of the wire on `venue`, naming `account` wherever the verb can name one.
fn every_wire_order_verb(venue: &str, account: Option<&str>) -> Vec<CommandWire> {
    use vike_tradehub_client::wire::{OrderComboWire, OrderListLegWire, OrderListWire};
    let named = account.map(str::to_string);
    let leg = |order_client_id: &str, linked: usize| OrderListLegWire {
        side: 1,
        qty: 1.0,
        order_type: "limit".into(),
        price: Some(1.0),
        trigger_price: None,
        trail: None,
        reduce_only: false,
        time_in_force: None,
        parent: None,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![linked],
        order_client_id: Some(order_client_id.into()),
    };
    let combo_leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit: None,
    };
    let bracket = match bracket(venue) {
        CommandWire::Bracket(mut b) => {
            b.account = named.clone();
            CommandWire::Bracket(b)
        }
        other => other,
    };
    vec![
        submit(venue, account),
        bracket,
        CommandWire::OrderList(OrderListWire {
            venue: venue.into(),
            symbol: "SYM".into(),
            account: named.clone(),
            legs: vec![leg("l-1", 1), leg("l-2", 0)],
        }),
        CommandWire::Combo(OrderComboWire {
            venue: venue.into(),
            side: 1,
            qty: 1.0,
            legs: vec![combo_leg("A-C", 1), combo_leg("B-C", -1)],
            net_limit: Some(0.01),
            account: named.clone(),
            time_in_force: None,
            order_client_id: Some("k-1".into()),
        }),
        CommandWire::MassCancel { venue: Some(venue.into()), symbol: None, account: named.clone() },
        CommandWire::Flatten { venue: venue.into(), symbol: "SYM".into(), account: named.clone() },
        CommandWire::MarketExit { venue: Some(venue.into()), account: named },
        CommandWire::Cancel("c-9".into()),
        CommandWire::Modify {
            order_client_id: "c-9".into(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
    ]
}

/// **THE RULE'S VERB TABLE, WALKED AT THE DOOR** (the owner's architecture of 2026-11-28, its A2 of 2026-11-29): every
/// order verb of the wire, naming `binance`'s `ALT` that does not run, and naming no account on `okx` whose default
/// account does not run, is refused by `not_running_refusal` for exactly the verbs whose lowered intent the core's own
/// table (`OrderIntent::account_address`) says address that book: a verb that opens, either way; a reducing one only
/// when it names the account; a verb naming orders by id never. The core asks the same table.
#[test]
fn the_not_running_gate_refuses_exactly_the_wire_verbs_the_cores_table_names() {
    use vike_model::OrderIntentAccount as A;
    use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
    let row = |venue: &str, label| vike_execution::ArmingNotRunningView {
        account: AccountNamed::of(venue, label),
        tier: Some(vike_model::AccountTier::Demo),
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    };
    let not_running = [
        row("binance", AccountLabel::parse("ALT").expect("a label")),
        row("okx", AccountLabel::Default),
    ];
    let walk = every_wire_order_verb("binance", Some("ALT"))
        .into_iter()
        .chain(every_wire_order_verb("okx", None));
    for cmd in walk {
        let intent = super::refusal::lowered_intent(&cmd, &table()).expect("every fixture lowers");
        let addressed = matches!(
            intent.account_address(),
            A::OneBook { .. } | A::Reducing { venue: Some(_), account: Some(_) }
        );
        let refused = not_running_refusal(&cmd, &not_running);
        assert_eq!(refused.is_some(), addressed, "{cmd:?}: {refused:?}");
    }
}

/// **THE STOPPED-ACCOUNT TABLE, WALKED AT THE DOOR** (decision 0169, `OrderIntent::on_stopped_account`): every order
/// verb of the wire, with its named order `c-9` resting on `binance`'s `ALT` that does not run, is refused by
/// `named_order_on_stopped_account_refusal` for exactly the verbs that name orders by id (`account_address`'s
/// `ByOrder`) and that a stopped account refuses: the modify, never the cancel (the stop's own cancels are what the
/// client stays attached for). The verbs that name a book are `not_running_refusal`'s.
#[test]
fn the_stopped_account_gate_refuses_exactly_the_named_order_verbs_the_cores_table_names() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
    use vike_model::{OrderIntentAccount, OrderIntentOnStoppedAccount};
    let not_running = [vike_execution::ArmingNotRunningView {
        account: AccountNamed::of("binance", AccountLabel::parse("ALT").expect("a label")),
        tier: Some(vike_model::AccountTier::Demo),
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    let rows = [published("c-9", Some("ALT"), vike_model::OrderStatus::Accepted)];
    for cmd in every_wire_order_verb("binance", Some("ALT")) {
        let intent = super::refusal::lowered_intent(&cmd, &table()).expect("every fixture lowers");
        let tabled = intent.account_address() == OrderIntentAccount::ByOrder
            && intent.on_stopped_account() == OrderIntentOnStoppedAccount::Refused;
        let named = crate::publish::named_orders(&cmd, &rows, &table());
        let refused = super::refusal::named_order_on_stopped_account_refusal(
            &cmd,
            &named,
            &table(),
            &not_running,
        )
        .map(|r| r.text);
        assert_eq!(refused.is_some(), tabled, "{cmd:?}: {refused:?}");
    }
}
