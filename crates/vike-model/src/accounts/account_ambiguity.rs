//! **Which venues of this process have more than one ACCOUNT mounted, and what to say about it** —
//! the pure half of the account-routing seam
//! (`docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md`, Stage 0).
//!
//! # The fact these functions are about
//!
//! `vike_tradehub_core::make_engine_accounts` mounts one `vike_execution::Engine` per ACTIVE account of
//! a venue, stamping each with a distinct `route_key` (`vike_model::accounts::account_keys::route_key_of` —
//! the bare venue id for the default account, `venue#LABEL` for a labelled one) while leaving every
//! engine's `venue` the canonical exchange id. So a process holding two accounts of one venue holds two
//! engines whose `venue` is that venue's id, and a command that names that id and nothing else
//! names BOTH of them.
//!
//! That is the ambiguity. `CoreThread::route_of`'s fallthrough resolved it by picking the venue's
//! DEFAULT account, silently, for the whole life of the command plane — which is the one
//! disposition the spec's ONE RULE names by name: *"not through a default that was correct when
//! there was one account."*
//!
//! # Why the WARNING is a pure function and the `tracing::warn!` is elsewhere
//!
//! The message is RETURNED rather than logged, deliberately, so the decision is testable with no
//! subscriber. A message builder that takes
//! `(venue, route_key)` pairs and NOTHING else can be driven by a unit test at full strength, while
//! an emission that reaches a real two-account core needs two credential sets and two live sockets.
//!
//! # ⚠ The denominator is the ENGINE set, and it has to be the SAME one the refusal counts
//!
//! §4.2 of the spec states the count as `engines_of_venue(venue).len()`, and Stage 1's refusal
//! reads exactly that. This warning reads the same set — it is built from the assembled core's own
//! engines rather than from the mount's arming rows — because the alternative has already cost this
//! tree an incident: `vike_execution::ReconcileReports::route_key`'s producer counted LEGS while
//! `CoreThread::reconcile_reports` counted ENGINES, and a venue with two engines and one leg
//! refused the surviving account's own legitimate pass every interval until the predicate was
//! corrected. One set, one answer, or the warning promises a refusal that does not come (or stays
//! silent before one that does).
//!
//! ⚠ **A consequence worth stating rather than discovering**: a venue whose adapter ONE account of
//! the process holds exclusively is NOT named by this warning, even with two credential sets stored
//! for it. `crates/vike-gatewayhub/src/trade/adapters/exclusive.rs`'s `pick_holder` picks ONE
//! account before anything is mounted
//! and the other declines to paper by name, so the venue never produces two ENGINES in one process
//! — and a warning scoped to armed CREDENTIALS rather than to mounted engines would name a venue
//! Stage 1 can never refuse. The venues this reaches are the ones whose mount addresses several
//! accounts through the `__LABEL` key grammar (each bridge's
//! `VenueAdapterDeclaration::addresses_accounts`).

/// **Every venue this process runs MORE THAN ONE account of**, and each one's route keys.
///
/// `engines` is `(venue, route_key)` in the core's own engine order — primary first, then the
/// extras in registration order, which is the order `vike_tradehub_core::assemble_runtime` binds them in and the
/// order an operator reading a snapshot sees.
///
/// Venues are returned in a stable (sorted) order so a log line and a test cannot disagree about
/// it; the route keys inside a venue keep ENGINE ORDER, so the venue's default account is listed
/// first — it is the account every account-less command reached before Stage 1, which is the one
/// an operator reading the refusal is most likely to have meant.
///
/// Empty for every single-account process, which is every process whose account table arms no
/// LABELLED account.
#[must_use]
pub fn ambiguous_venues(
    engines: impl IntoIterator<Item = (crate::Venue, crate::accounts::account_keys::AccountRef)>,
) -> Vec<(String, Vec<String>)> {
    // grouped by the typed venue, in first-seen order
    let mut by_venue: Vec<(crate::Venue, Vec<String>)> = Vec::new();
    for (venue, route_key) in engines {
        // the words a warning names: text from here on, at the boundary the report is
        match by_venue.iter_mut().find(|(v, _)| *v == venue) {
            Some((_, keys)) => keys.push(route_key.word()),
            None => by_venue.push((venue, vec![route_key.word()])),
        }
    }
    // the report's order is the venues' words (stable, so a log line and a test agree)
    by_venue.sort_by_key(|(venue, _)| venue.word());
    by_venue
        .into_iter()
        .filter(|(_, keys)| keys.len() > 1)
        .map(|(venue, keys)| (venue.word().to_string(), keys))
        .collect()
}

/// **The Stage 0 startup warning** — one paste-ready block naming every ambiguous venue, every one
/// of its accounts, the account ROW that armed each, and what will happen to an account-less
/// command once Stage 1 lands.
///
/// `None` when nothing is ambiguous — the self-silencing property: a deployment with nothing to say
/// never sees a line, so the line means something when it appears.
///
/// # ⚠ Route keys and account labels only — never a credential key NAME
///
/// This text is designed to be pasted, and a paste-ready block that carries key names invites the
/// reply that carries values. A route key is already public — it is the `LIVE-<route_key>.lock`
/// sentinel filename on disk and the string the snapshot publishes — and an account label is the
/// operator's name for a role, not a secret.
#[must_use]
pub fn ambiguity_warning(ambiguous: &[(String, Vec<String>)]) -> Option<String> {
    if ambiguous.is_empty() {
        return None;
    }
    let mut out = String::from(
        "SEVERAL ACCOUNTS OF ONE VENUE ARE MOUNTED: a command that names only the EXCHANGE no \
         longer names one book on this node.\n\n\
         Each venue below runs more than one account, armed from the settings database's \
         account table (one ACTIVE row per account). Every account has its own wallet, its own \
         positions and its own \
         `LIVE-<route key>.lock` sentinel.\n\n",
    );
    for (venue, keys) in ambiguous {
        out.push_str(&format!("  {venue} — {} accounts:\n", keys.len()));
        for key in keys {
            let label = crate::accounts::account_keys::label_of_route_key(venue, key);
            let arming =
                match label.as_ref().and_then(crate::accounts::account_keys::AccountLabel::text) {
                    None => format!("the unlabelled {venue} account row"),
                    Some(l) => format!("the {venue} account row labelled {l}"),
                };
            out.push_str(&format!("      {key}   (armed by {arming})\n"));
        }
    }
    out.push_str(
        "\nUntil now an ORDER naming one of these venues and no account reached the venue's \
         DEFAULT account — the first route key listed above — whatever the sender meant. That is \
         the misroute this node now REFUSES: a risk-INCREASING command (a submit, a bracket, a \
         combo, a conditional arm) that names one of these venues and no account is refused by \
         name, and the refusal lists the candidates above.\n\n\
         A risk-REDUCING one is NOT refused and gets WIDER instead: `market_exit`, `mass_cancel` \
         and `flatten` naming no account reach EVERY account of the venue named, because \"close \
         everything on this exchange\" is the only reading of those verbs that is not a trap; \
         naming an account narrows any of the three to that account's book. (The trading-state \
         switch names no venue at all and has always reached every engine.)\n\n\
         A strategy MOUNT already names its account (its account row + the mount's own `account` \
         field), so mounted strategies are unaffected. `vike-trader account ls` prints the \
         rows the binaries will read.\n",
    );
    Some(out)
}

/// **The refusal for ONE ambiguous command** — the verb, the venue, and EVERY account it could
/// have meant (`vike_model::RefusalOrderAccount::Ambiguous`, whose literal is the words).
///
/// ⚠ **Both candidates, always.** A refusal that says "ambiguous" without saying which books it
/// could have meant tells an operator that something is wrong and not what to do about it, and this
/// message is the whole of what they see: it lands in `CoreThread::say_note` (the snapshot's
/// recent-events ring, by id, which a screen renders) as well as on `tracing::error!`.
///
/// `verb` is the intent's own name (`"submit"`, `"bracket"`) so the line reads as a sentence about
/// the thing the operator did, and `candidates` is `ambiguous_venues`' list for the venue — engine
/// order, so the account the command USED to reach is named first.
///
/// ⚠ **The advice at the end has to be true for every verb that reaches here** (`submit`,
/// `bracket`, `ArmConditional`, `combo`, and a restored conditional's fire, which is a `submit`).
/// A submit's ticket and a bracket's and a combo's spec carry `account`, while a conditional arm cannot name one yet. The reducing
/// verbs narrow to a NAMED account and fan out over every account only when they name none.
///
/// Until 2026-09-26 this text said an operator command "cannot name one yet" and that the
/// reducing verbs "reach EVERY account of the venue", unqualified. That steered an operator who
/// wanted out of one book toward an account-less `flatten`, which closes every book, on a node
/// that honours the labelled one. The test
/// `a_refusal_steers_a_one_account_reduce_to_the_verb_that_names_it` pins the corrected advice.
#[must_use]
pub fn refusal(
    verb: &'static str,
    venue: crate::Venue,
    candidates: &[String],
) -> crate::RefusalOrderAccount {
    crate::RefusalOrderAccount::Ambiguous {
        verb,
        venue,
        count: candidates.len(),
        accounts: vike_errors::List::texts(candidates),
        first: candidates.first().cloned().unwrap_or_default(),
    }
}

/// **The refusal for a command naming an account this process runs no engine for** — the
/// sibling of [`refusal`], for the other way a destination can fail to be determined.
///
/// [`refusal`] is about a sender who named too LITTLE (an exchange this node runs several books
/// of); this is about one who named something that is not here at all.
///
/// # ⚠ It deliberately does NOT list the accounts this node DOES hold, and [`refusal`] does
///
/// The asymmetry is a ruling, not an oversight. An AMBIGUOUS command can only be repaired by
/// seeing the options, and the core's ring is the whole of what that operator sees — so
/// [`refusal`] must carry them. An UNHELD account on a SUBMIT is answered at the node's EDGE
/// instead, before the Ack, where the wire handler refuses the ticket outright and renders the
/// accounts it could have meant; a client learns `NOSUCH` is wrong there rather than from an
/// `accepted` followed by a log line. Rendering the same list twice would be two spellings of one
/// answer, and the one here is the one nobody is reading.
///
/// ⚠ **"At the edge" is narrower than it sounds, and this sentence used to claim all of it.** The
/// edge gate reads the roster the core PUBLISHES, so it covers a submit on a node that has
/// published at least once — and deliberately refuses nothing before that first publish, because a
/// core publishes when its state goes dirty and a refused command never reaches the core, so
/// refusing on an empty roster would refuse every command for ever. In that case this text is what
/// an operator gets, which is the next paragraph's point rather than an exception to it.
///
/// ⚠ **This used to name a SECOND hole — `MountStrategy`, "an account that nothing at the edge
/// checks yet" — and that hole is CLOSED.** `vike_tradehub::server::refusal::account_refusal` checks the
/// mount plane too now, in the same sentence the submit plane gets with its subject changed, so a
/// mount naming an unheld account is refused before the Ack like an order is. The core's own copy
/// (`CoreThread::mount_strategy_runtime`, which folds this refusal's sibling wording into a
/// recent-events note) stays and is not made redundant: an in-process mount, a topology replay and
/// a strategy-minted order all reach the core without passing that edge.
///
/// What this text is for is the case the edge cannot cover: the core has callers besides the wire
/// handler, and what it owes all of them is that an unheld account is never quietly turned into
/// the venue's default book. So the message states the refusal and the two facts that identify it,
/// and stops.
///
/// # An account that does NOT RUN says why (decision 0156)
///
/// An account the composition root knows and does not run has no engine — never a paper one in its
/// place — so an order addressed to it reaches exactly this refusal. `not_running` is the reason
/// WORD the mount gave it (`vike_model::ArmingBlock::as_str`, through
/// `vike_core::CoreConfig::not_running`), and the sentence names it, so the order is refused for the
/// reason the account does not run rather than for a bare absence. `None` is an account nobody
/// named at all, and keeps the sentence it always had.
#[must_use]
pub fn unheld_account_refusal(
    verb: &'static str,
    venue: crate::Venue,
    account: &crate::accounts::account_keys::AccountLabel,
    not_running: Option<&str>,
) -> crate::RefusalOrderAccount {
    let account = *account;
    match not_running {
        Some(reason) => crate::RefusalOrderAccount::NotRunning {
            verb,
            account,
            venue,
            reason: reason.to_string(),
        },
        None => crate::RefusalOrderAccount::NotHeld { verb, account, venue },
    }
}

/// **The refusal for a command naming an account and NO venue** — the third way a
/// destination can fail to be determined, and the one only a risk-REDUCING verb can reach
/// (`MassCancel`/`MarketExit` are the two whose venue is optional).
///
/// An account label names one book OF a venue, so on its own it names nothing. The hazard is where
/// such a command would otherwise LAND: a venue-less `MarketExit` or `MassCancel` is the GLOBAL
/// verb, every engine this process runs. Reading the account as ignorable would turn the narrowest
/// request an operator can make into the widest action the core can take, so the command is
/// refused and the sentence says what to send instead.
///
/// Like [`unheld_account_refusal`] it lists no candidates: the node's EDGE refuses this frame
/// before the Ack whatever its roster, and this is the core's own record for the callers that do
/// not pass through that edge.
#[must_use]
pub fn account_without_venue_refusal(
    verb: &'static str,
    account: &crate::accounts::account_keys::AccountLabel,
) -> crate::RefusalOrderAccount {
    crate::RefusalOrderAccount::WithoutVenue { verb, account: *account }
}

#[path = "account_ambiguity_tests.rs"]
#[cfg(test)]
mod account_ambiguity_tests;
