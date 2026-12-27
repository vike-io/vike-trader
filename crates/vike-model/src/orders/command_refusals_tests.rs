//! Every refusal of an order client id and of an account renders back to the words the core's ring wrote before its
//! notes were typed, byte for byte, at the edges its holes take (`checked_error()`: `render(error) == reason`).

use super::*;
use crate::accounts::account_keys::AccountLabel;

/// Ids at their edges: empty, non-ASCII, a labelled account's.
const IDS: [&str; 4] = ["b6lim", "", "ордер-1", "bybit#ALT"];

/// **Each id refusal is the core's sentence**, for every id and status shape, and renders back to it.
#[test]
fn every_order_client_id_refusal_renders_back_to_the_cores_words() {
    for text in IDS {
        let id = OrderClientId::from(text);
        let mut said = vec![
            (
                RefusalOrderClientId::UsedByEndedOrder { order: id.clone(), status: "FILLED" },
                format!(
                    "order {id} REFUSED, nothing sent: order client id {id} is already used by an order that is FILLED: \
                     pick a new order client id"
                ),
            ),
            (
                RefusalOrderClientId::UsedByLiveOrder { order: id.clone(), status: "ACCEPTED" },
                format!(
                    "order {id} REFUSED, nothing sent: order client id {id} is already used by an order that is \
                     ACCEPTED (still live): pick a new order client id, or change that order by this id with modify \
                     or cancel"
                ),
            ),
            (
                RefusalOrderClientId::UsedBeforeRestart { order: id.clone() },
                format!(
                    "order {id} REFUSED, nothing sent: order client id {id} was used by an order before this node's \
                     last restart (within 24 h): pick a new order client id"
                ),
            ),
            (
                RefusalOrderClientId::HeldForRelease { order: id.clone() },
                format!(
                    "order {id} REFUSED, nothing sent: order client id {id} is already used by an order held for its \
                     release (still live): pick a new order client id, or change that order by this id with modify or \
                     cancel"
                ),
            ),
            (
                RefusalOrderClientId::OfThisNodesSpace { verb: "submit", order: id.clone() },
                format!(
                    "submit of {id} REFUSED, nothing sent: order client id {id} is of the id space this node mints its \
                     own orders in (a later order of its own may be given it): pick an order client id of your own"
                ),
            ),
        ];
        for books in [
            vec![],
            vec!["binance".to_string()],
            vec!["bybit".to_string(), "bybit#ALT".to_string()],
        ] {
            said.push((
                RefusalOrderClientId::OnSeveralAccounts {
                    verb: "cancel",
                    order: id.clone(),
                    books: vike_errors::List::texts(&books),
                },
                format!(
                    "cancel of {id} REFUSED, nothing sent: order client id {id} names an order on each of {}: the id \
                     alone names neither (`mass-cancel <book> <symbol>` names one account)",
                    books.join(", ")
                ),
            ));
        }
        let held_by = [
            (
                RefusalOrderClientId::HeldByLeg { order: id.clone() },
                "a leg this node holds until its parent fills",
            ),
            (
                RefusalOrderClientId::HeldByEmulated { order: id.clone() },
                "an emulated order this node works itself",
            ),
            (
                RefusalOrderClientId::HeldByStop { order: id.clone() },
                "a stop this node holds itself",
            ),
            (
                RefusalOrderClientId::HeldByConditional { order: id.clone() },
                "a conditional order this node holds itself",
            ),
            (
                RefusalOrderClientId::HeldBySpentStop { order: id.clone() },
                "a stop this node held (its stop fired or ended, and an order client id names one order)",
            ),
            (
                RefusalOrderClientId::HeldByArmIdForm { order: id.clone() },
                "an arm id this node mints for its own conditional orders",
            ),
        ];
        for (refusal, holder) in held_by {
            said.push((
                refusal,
                format!(
                    "order {id} REFUSED, nothing sent: order client id {id} is already used by {holder}: pick a new \
                     order client id"
                ),
            ));
        }
        assert_eq!(said.len(), RefusalOrderClientIdId::ALL.len() + 2, "every id is built here");
        for (refusal, words) in said {
            assert_eq!(refusal.to_string(), words, "{refusal:?}");
            assert!(refusal.checked_error().is_some(), "{refusal:?} renders back to {words}");
            assert_eq!(
                refusal.id().failure_outcome(),
                vike_utility::errors::FailureOutcome::NotSent
            );
        }
    }
}

/// **Each account refusal is the core's sentence** (`crates/vike-model/src/accounts/account_ambiguity.rs`), for every shape,
/// and renders back to it.
#[test]
fn every_account_refusal_renders_back_to_the_cores_words() {
    let labels = [AccountLabel::Default, AccountLabel::parse("ALT").expect("a legal label")];
    for venue in [crate::Venue::Binance, crate::Venue::Bybit] {
        for candidates in [vec![], vec!["binance".to_string(), "binance#ALT".to_string()]] {
            let first = candidates.first().cloned().unwrap_or_default();
            let refusal = RefusalOrderAccount::Ambiguous {
                verb: "submit",
                venue,
                count: candidates.len(),
                accounts: vike_errors::List::texts(&candidates),
                first: first.clone(),
            };
            let words = format!(
                "submit REFUSED: it names venue `{venue}` and no account, and this process runs {n} accounts of it — \
                 {named}. Nothing was sent. This command used to reach `{first}` (the venue's default account) \
                 whichever account was meant; naming the exchange is not naming a book. A strategy mount names its \
                 account, and so may an order ticket (a submit's own `account`), a bracket and a combo (each its \
                 spec's `account`); a conditional arm cannot name one yet. To close or reduce ONE account, name it on \
                 `market_exit` / `mass_cancel` / `flatten`, which narrows the verb to that account's book — the same \
                 verbs naming NO account reach EVERY account of the venue.",
                n = candidates.len(),
                named = candidates.join(", "),
            );
            assert_eq!(refusal.to_string(), words);
            assert!(refusal.checked_error().is_some(), "{refusal:?}");
        }
        let big = RefusalOrderAccount::Ambiguous {
            verb: "combo",
            venue,
            count: usize::MAX,
            accounts: vike_errors::List::texts(["счёт"]),
            first: "счёт".to_string(),
        };
        assert!(big.checked_error().is_some(), "{big:?}");
        for account in labels {
            for reason in ["no live credentials", "", "нет ключей"] {
                let refusal = RefusalOrderAccount::NotRunning {
                    verb: "bracket",
                    account,
                    venue,
                    reason: reason.to_string(),
                };
                let words = format!(
                    "bracket REFUSED: it names account `{account}` of venue `{venue}`, which does NOT RUN on this node \
                     ({reason}). Nothing was sent. It is NOT routed to the venue's default account and not filled by a \
                     paper book instead: an account that does not run is not a spelling of one that does, and resolving \
                     it that way would place the order in a book the sender never named."
                );
                assert_eq!(refusal.to_string(), words);
                assert!(refusal.checked_error().is_some(), "{refusal:?}");
            }
            let refusal = RefusalOrderAccount::NotHeld { verb: "order list", account, venue };
            let words = format!(
                "order list REFUSED: it names account `{account}` of venue `{venue}`, and this process runs no engine \
                 for that account. Nothing was sent. It is NOT routed to the venue's default account instead: an account \
                 nobody mounted is not a spelling of the one that is, and resolving it that way would place the order in \
                 a book the sender never named."
            );
            assert_eq!(refusal.to_string(), words);
            assert!(refusal.checked_error().is_some(), "{refusal:?}");
            let refusal = RefusalOrderAccount::WithoutVenue { verb: "market_exit", account };
            let words = format!(
                "market_exit REFUSED: it names account `{account}` and no venue. Nothing was sent. An account label \
                 names one book OF a venue, so on its own it resolves to nothing — and it is NOT widened to every \
                 engine instead: name the venue the account belongs to, or name neither for the whole-process verb."
            );
            assert_eq!(refusal.to_string(), words);
            assert!(refusal.checked_error().is_some(), "{refusal:?}");
        }
    }
}
