//! `server::refusal` — the node-edge ROUTING gates a control command passes before it is lowered:
//! the venue gate ([`venue_refusal`]), the account gate within it ([`account_refusal`], with its
//! bracket arm `bracket_book_refusal`) and a bracket's own verdict (`bracket_refusal`, values
//! first via `check_bracket`, then what its one engine can hold via `bracket_engine_refusal`), and a
//! combo's (`combo_refusal`, its values via `model_combo`). A plain Submit's symbol is
//! `super::symbol_admission`'s.
//!
//! Split out of `server.rs` as a pure move. The gates are pure functions over the published engine
//! roster, which is what lets the Preview verb make the SAME calls
//! `super::control::accept_command` makes, so a preview and a command cannot answer one frame
//! differently.
//!
//! Every gate answers its refusal as the refusal FRAME (`vike_hub_protocol::refusal::HubRefusal`) of a
//! [`RefusalTradehubDoor`] id, which the session sends as `Response::Refused`.

use vike_hub_protocol::refusal::HubRefusal;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::orders::client_id::OrderSessions;
use vike_tradehub_client::wire::{CommandWire, OrderBracketWire, OrderComboWire};

use super::symbol_admission::account_of;
use crate::refusals::RefusalTradehubDoor;

/// **REFUSE a command that names a venue this node runs no engine for** — the routing gate, and the
/// reason it exists is that without it the command does NOT fail, it lands somewhere else.
///
/// # What went wrong without it
///
/// Every order-carrying wire variant names a venue and always has ([`CommandWire::addressed_venue`]
/// is the one reading of it). [`super::control::lowering::lower_command`] copies that string onto
/// `vike_model::OrderRequest::venue`, and `vike_core`'s `CoreThread::route_of` resolves it to an
/// engine index — `.unwrap_or(0)` when it resolves to none. Engine 0 is the PRIMARY. So a control
/// peer naming a venue this process runs no engine for (an operator's DOM on a second exchange, a
/// `vike-trader submit okx …` against a binance-primary daemon, a typo) had its order risk-gated,
/// signed and sent by the PRIMARY venue's `ExecutionClient`, answered `Ack`, and appeared in the
/// snapshot — with no error anywhere. Worse than mere misrouting: `CoreThread::capabilities_venue` falls
/// back to the PAYLOAD's venue when nothing routed, so the capability preflight
/// (`vike_venues::preflight_order_at`) was run against the row of the venue the order never reached.
///
/// # Why REFUSE rather than pick a default
///
/// Refusing costs the operator one retry and a message naming the venues this node actually runs.
/// Guessing costs them a position on a book they did not name, discovered on a statement. There is
/// no third answer available here: nothing in the frame says which of several engines was meant,
/// and "the primary" is not an inference from the operator's input, it is the absence of one.
///
/// # The three inputs, and the one that is a trap
///
/// * `cmd`'s address. `None` (an order-scoped, account-wide, or non-book verb) is never refused —
///   see [`CommandWire::addressed_venue`] for why `None` is a claim rather than an omission. In
///   particular the UNSCOPED panic button (`MarketExit { venue: None }`) reaches every engine and
///   can never be refused by this gate.
/// * `engines` — the venues this node runs an engine for
///   ([`crate::publish::PublisherHandle::engine_venues`]).
/// * ⚠ **An EMPTY `engines` means the core has not published yet, and is treated as UNKNOWN — the
///   command is NOT refused.** This is the one place this function deliberately does not bias
///   toward refusing, and the reason is that the opposite is a deadlock, not a conservative choice:
///   a core publishes when its state goes dirty, a refused command never reaches the core, so a
///   feed-less daemon that refused on an empty set would refuse every command it ever received, for
///   ever. The residual is the window between a node accepting connections and its first publish,
///   in which routing is exactly as unchecked as it was before this function existed.
///
/// The match is EXACT, never case-folded or trimmed, because exact is what the core does: engine
/// selection is a string comparison against `Engine::route_key`, so accepting `"BINANCE"`
/// here would hand the core a string it then fails to route and silently sends to engine 0 — this
/// gate's own defect, reintroduced by being helpful. The refusal message names the roster, which is
/// what makes a case or spelling slip obvious in one line.
pub fn venue_refusal(cmd: &CommandWire, engines: &[String]) -> Option<HubRefusal> {
    let venue = cmd.addressed_venue()?;
    // ⚠ The SENTENCE is `crate::config::no_engine_refusal`'s, not this function's, and the move is
    // the point rather than tidying: 0057's Phase 0 names the mount path as "the mount-side twin of
    // the defect the order path had fixed", so the profile path refuses an engine-less venue in
    // these exact words. Two spellings of one refusal is how an operator learns to read two
    // different faults into one situation.
    crate::config::no_engine_refusal(venue, engines, "The command").map(HubRefusal::from)
}

/// **REFUSE a submit — or a runtime MOUNT, or a mass-cancel / flatten / market exit — naming an
/// ACCOUNT of that venue this node runs no engine for** — [`venue_refusal`]'s account-level
/// sibling, and the answer to the question that gate cannot pose.
///
/// # What went wrong without it
///
/// `vike-trader trade order submit binance/NOSUCH BTCUSDT buy 1` printed `accepted`. The node Acked
/// the frame and refused the order OUT OF BAND, as a recent-events note nobody was watching, so the
/// client reported success over an order that never existed. The core's own refusal is real and
/// stays — `crates/vike-core/src/runtime/cold/routing.rs`'s `route_for_payload_account` composes
/// the key of `venue`'s `account` and refuses when no engine carries it, rather than falling
/// through to that venue's default book — but it happens AFTER the Ack, on the other side of the
/// single-writer lane, which is a place a wire response can no longer be reached from. This gate
/// is the same verdict moved to where the client is still listening: the node ANSWERS before it
/// Acks. The core's copy is defence in depth for the callers this edge cannot cover (a journal
/// replay, a strategy-minted order, the GUI's own lane) and is not made redundant by this one.
///
/// # Why this is a SECOND function and not a WIDER [`venue_refusal`]
///
/// The two ask different questions, and only one of them has an answer the other could stand in
/// for. [`venue_refusal`] asks *does this node run this EXCHANGE at all*, compares against
/// [`crate::publish::PublisherHandle::engine_venues`], and its whole exactness argument is written
/// about venue ids. Re-pointing it at route keys would change what an existing refusal MEANS —
/// `binance` would stop matching a node that runs only `binance#ALT`, and the sentence an operator
/// reads would still say *"this node runs no engine for venue `binance`"* while the node plainly
/// runs one. So the venue gate keeps its slice and this one takes
/// [`crate::publish::PublisherHandle::engine_route_keys`] beside it.
///
/// The ORDER is load-bearing and is the other half of that argument: [`super::control::accept_command`] runs the
/// venue gate FIRST, so a venue this node does not run is refused in the venue's own words and can
/// never reach this function. What is left for this one is exactly the case the venue gate passes
/// and the router then misroutes — the venue IS run, the ACCOUNT is not. When no route key belongs
/// to `venue` at all this returns `None` for the same reason: that is the venue question wearing
/// account clothing, and two spellings of one refusal is how an operator learns to read two faults
/// into one situation (`crate::config::no_engine_refusal`'s own doc makes that argument for the
/// sentence it owns).
///
/// # `DEFAULT` is a NAME, and it resolves through the one composer
///
/// The wire admits `"account":"DEFAULT"`, meaning *the unlabelled account, deliberately* — a claim,
/// never an omission ([`vike_tradehub_client::wire::OrderRequestWire::account`] states the three
/// wire states). ⚠ That account's key is its venue's DEFAULT account, whose word is the BARE VENUE ID
/// (`AccountRef::word`), so `binance#DEFAULT` is a key no engine anywhere carries, and a gate that suffixed
/// the label text unconditionally would turn the one spelling that addresses the original book into a refusal.
/// This reads the key as the core does (the venue and the parsed label, `AccountRef { venue, label }`, the key
/// `route_for_payload_account` resolves by, so the edge and the core cannot disagree about it) and then asks
/// whether the roster holds it.
/// A two-account node publishes `["binance", "binance#ALT"]`, so `DEFAULT` matches; a node whose
/// binance accounts are ALL labelled publishes neither, so `DEFAULT` names a book it does not have
/// and is refused by name. `vike_core`'s
/// `naming_default_resolves_the_unlabelled_engine_of_a_two_engine_venue` and
/// `a_payload_naming_default_on_an_unmounted_venue_refuses_while_its_account_less_twin_does_not`
/// pin the same two rows one plane down.
///
/// # The three inputs, and the two that are traps
///
/// * `cmd`. [`CommandWire::Submit`] and [`CommandWire::MountStrategy`] are checked — the two
///   variants that NAME a book they will trade — and the match below has no wildcard arm so that a
///   new variant is classified rather than defaulted. The mount arm is the same verdict one plane
///   up, and it was a declared residual until it landed: its stakes are a rung HIGHER than an
///   order's (a misrouted mount is every order that strategy will ever place), and until it was
///   checked here the node Acked the frame and `vike_core`'s `CoreThread::mount_strategy_runtime`
///   refused it out of band, which is the exact defect the submit arm above exists to delete. The
///   two share this function's sentence and differ only in its SUBJECT — see the `RefusalTradehubDoor::NoAccount` below.
///   The three RISK-REDUCING verbs ([`CommandWire::MassCancel`], [`CommandWire::Flatten`],
///   [`CommandWire::MarketExit`]) are the THIRD plane, checked ONLY when they NAME an account — owner
///   ruling "B" (2026-09-26). An account-LESS reduce is never this gate's: the risk-direction law of
///   `docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md` §4.5 is
///   that a reducing venue verb naming no account FANS OUT to every account of that venue, and
///   [`venue_refusal`]'s own doc records that the UNSCOPED panic button can never be refused by a
///   gate of this family. Narrowing a way OUT of a position is the one thing an account-routing
///   change must not do, and naming an account is an opt-in narrowing, never a precondition.
///   ⚠ Decision 0254 overrode that law for every remote surface: [`one_account_addressed`] runs ahead of this
///   gate and refuses an account-less venue-scoped verb unless the venue has one account, running or not, so the fan-out left
///   here is that one account's (a lane twin's two engines) and the core's own callers.
///   ⚠ One reducing-plane refusal does NOT consult the roster at all: an account named with NO
///   venue (`MassCancel`/`MarketExit`, whose venue is optional). It cannot resolve on any roster — a
///   label names one book OF a venue — and the arm it would otherwise reach is the GLOBAL one, so it
///   is refused even while the roster is UNKNOWN; there is no publish that could make it valid.
///   [`CommandWire::Bracket`] is the FOURTH plane. Naming an account it is checked like a submit
///   (`OrderBracketWire::account`); naming none, [`bracket_book_refusal`] answers it. It is the one
///   arm here that refuses on an EMPTY roster, in both shapes.
/// * `route_keys` — one per engine ([`crate::publish::PublisherHandle::engine_route_keys`]).
/// * ⚠ **An EMPTY `route_keys` means the core has not published yet, and is treated as UNKNOWN —
///   the command is NOT refused.** Inherited from [`venue_refusal`] rather than re-decided, and the
///   argument there is a deadlock rather than a preference: a core publishes when its state goes
///   dirty and a refused command never reaches the core, so a feed-less daemon that refused on an
///   empty roster would refuse every command it ever received, for ever. The inheritance is also
///   STRUCTURAL — both rosters are projections of one `portfolio.venues`, so they are empty
///   together and this gate cannot be armed while the venue gate is blind. ⚠ **A BRACKET is the
///   one exception**: it is refused on an empty roster, because its verdict is a POSITIVE claim
///   about the roster that an empty one cannot back, and refusing it alone leaves every other
///   command free to make the core publish — so the deadlock argument does not reach it.
/// * ⚠ **A MALFORMED account is not this gate's refusal.** `parse_wire_account` owns the charset,
///   the length bound and the case-sensitivity that makes `alt` a different string from `ALT`, and
///   [`super::control::lowering::lower_command`] already refuses on it — before the Ack, since it runs inside
///   [`super::control::accept_command`]. Answering here too would put two sentences on one fault, so a label this
///   gate cannot parse falls through to the parser that can.
///
/// The membership test is EXACT, never case-folded or trimmed, for [`venue_refusal`]'s reason
/// applied one field along: engine selection is a string comparison against
/// `vike_execution::Engine::route_key`, so being helpful here hands the core a key it then
/// fails to route. The refusal NAMES the accounts of that venue this node does hold, rendered with
/// `AccountLabel`'s own `Display` (so the unlabelled one reads `DEFAULT`, the one spelling a client
/// can send back), sorted and deduplicated exactly as the venue roster is — which is what makes a
/// spelling slip obvious in one line.
pub fn account_refusal(cmd: &CommandWire, route_keys: &[AccountRef]) -> Option<HubRefusal> {
    // NO WILDCARD ARM, for `CommandWire::addressed_venue`'s reason: a new order-carrying variant
    // must be CLASSIFIED here rather than fall into the not-checked column by default, which is
    // exactly where a new risk-INCREASING verb would land silently.
    let (venue, account, subject) = match cmd {
        CommandWire::Submit(req) => (req.venue.as_str(), req.account.as_deref()?, "The command"),
        // THE RISK-REDUCING PLANE — owner ruling "B", 2026-09-26. These three returned `None`
        // whatever account they named, and the reason was sound while it held: `lower_command`
        // DROPPED the account and the core fanned the verb over every account of the venue, so the
        // refusal lived CLIENT-side behind `FEATURE_ACCOUNT_SCOPED_REDUCE`, which no node
        // advertised — refusing here would have refused a verb the node's own capability claimed.
        // Both halves moved together: `lower_command` carries the field, `vike_core`'s reducing
        // arms narrow to the named account (`CoreThread::reduce_route_for_account`), and
        // `served_features` advertises the string. So a NAMED account this node does not hold is
        // now exactly the out-of-band refusal this gate exists to move in front of the Ack.
        //
        // ⚠ An ABSENT account is still never this gate's (`as_deref()?`) — §4.5's fan-out, and the
        // UNSCOPED panic button, which names neither a venue nor an account.
        CommandWire::MassCancel { venue: Some(venue), account: Some(account), .. } => {
            (venue.as_str(), account.as_str(), "The mass-cancel")
        }
        CommandWire::Flatten { venue, account, .. } => {
            (venue.as_str(), account.as_deref()?, "The flatten")
        }
        CommandWire::MarketExit { venue: Some(venue), account: Some(account) } => {
            (venue.as_str(), account.as_str(), "The market exit")
        }
        // ⚠ AN ACCOUNT WITH NO VENUE — refused here, BEFORE the roster is consulted, because no
        // roster could resolve it: an account label names one book OF a venue. And the arm a
        // venue-less `MassCancel`/`MarketExit` reaches in the core is the GLOBAL one, every engine
        // on the node, so reading the account as ignorable would turn the narrowest request an
        // operator can make into the widest action the node can take. The core refuses it too
        // (defence in depth for the callers this edge does not stand in front of); this is the
        // answer the client hears.
        CommandWire::MassCancel { venue: None, account: Some(account), .. } => {
            return Some(venueless_account_refusal(account, "The mass-cancel").into());
        }
        CommandWire::MarketExit { venue: None, account: Some(account) } => {
            return Some(venueless_account_refusal(account, "The market exit").into());
        }
        // Account-less: the venue-wide fan-out and the unscoped panic button. Never refused here.
        CommandWire::MassCancel { account: None, .. }
        | CommandWire::MarketExit { account: None, .. } => return None,
        // THE MOUNT PLANE — this arm was a DECLARED RESIDUAL (`return None`) and is now checked.
        // `MountStrategy` names an account too, and its own wire doc rates the stakes a rung HIGHER
        // than an order's: a misrouted order is one order on the wrong book, a misrouted mount is
        // every order that strategy will ever place, sized against a book nobody named. The
        // out-of-band shape was identical to the one this gate deletes for orders — the node Acked
        // the frame and `vike_core`'s `CoreThread::mount_strategy_runtime` refused it on the far
        // side of the single-writer lane as a recent-events note — and NOTHING else at this edge
        // had anything to say about it: `crate::mount_factory::validate_spec` validates the PROFILE
        // (the strategy name, the params keys, the name-XOR-rhai) and never the account, so a
        // `buy_hold` mount onto `binance#NOSUCH` was a well-formed spec and a plain `Ack`.
        //
        // ⚠ It is a WIDENING of what this gate refuses, and every one of its silences is INHERITED
        // rather than re-decided, which is what keeps it cheap: an account-less mount is untouched
        // (`as_deref()?`), an empty roster is UNKNOWN, a venue with no engine at all is
        // `venue_refusal`'s sentence, and an unparseable label is `lower_command`'s. So the only
        // frames that newly refuse are the ones the core was already refusing out of band.
        CommandWire::MountStrategy { venue, account, .. } => {
            (venue.as_str(), account.as_deref()?, "The mount")
        }
        // THE ACCOUNT-SCOPED TRADING STATE: the core refuses an unknown book out of band, after the `Ack`,
        // which is the defect this gate exists to delete. A state change that lands on no book is the worse
        // silence: a `halt` the operator believes took. (An absent account is `one_account_addressed`'s.)
        CommandWire::SetAccountTradingState { venue, account, .. } => {
            (venue.as_str(), account.as_deref()?, "The trading-state change")
        }
        // THE GIVE-BACK OF AN ADMITTED SYMBOL: the core would refuse an unknown book out of band after the
        // `Ack` too (decision 0205).
        CommandWire::UnadmitSymbol { venue, account, .. } => {
            (venue.as_str(), account.as_deref()?, "The give-back")
        }
        // THE BRACKET. One that NAMES an account is judged like a submit naming one: the key must be on
        // the roster (the common path below; an EMPTY roster refuses, `bracket_roster_unknown`), and
        // `bracket_refusal` then judges that account's ENGINE. One that names NONE is accepted only on
        // a venue whose one account is the default (`bracket_book_refusal`), exactly as before the field.
        CommandWire::Bracket(b) => match b.account.as_deref() {
            None => return bracket_book_refusal(&b.venue, route_keys).map(HubRefusal::from),
            Some(_) if route_keys.is_empty() => {
                return Some(bracket_roster_unknown(&b.venue).into());
            }
            Some(account) => (b.venue.as_str(), account, "The bracket"),
        },
        // THE ORDER LIST, a submit's twin: a named account must be on the roster. One that names none was settled by
        // `one_account_addressed` (the venue's one account); an EMPTY roster passes here and is refused by
        // `order_list_refusal`, which finds no published engine to judge the list by.
        CommandWire::OrderList(l) => (l.venue.as_str(), l.account.as_deref()?, "The order list"),
        // THE COMBO, the order list's twin: a named account must be on the roster; one that names none was settled by
        // `one_account_addressed`, and on an EMPTY roster the core's own ambiguity gate judges it.
        CommandWire::Combo(c) => (c.venue.as_str(), c.account.as_deref()?, "The combo"),
        // Verbs that name no account at all: order-scoped (the order client id resolves the engine), the
        // account-wide kill switch, the mount-keyed verbs, and the one verb that never enters the
        // core.
        CommandWire::Cancel(_)
        | CommandWire::Modify { .. }
        | CommandWire::SetTradingState(_)
        | CommandWire::UpdateParams { .. }
        | CommandWire::UnmountStrategy { .. }
        | CommandWire::ReconcileConfirm { .. }
        // A held row names its own book, like the confirm above.
        | CommandWire::ReconcileCancel { .. }
        // Names a VENUE and no account: `venue_refusal` is its whole routing question (it releases
        // the link dead-man's halt of every account of that exchange).
        | CommandWire::ResumeVenue { .. }
        // A mount is named by its id (decision 0239): the mount rows are the gate's evidence (`plan_unlatch`).
        | CommandWire::UnlatchMount { .. }
        // …and a resume names one too (decision 0305): the core judges it.
        | CommandWire::ResumeMount { .. }
        | CommandWire::SetSetting { .. } => return None,
    };
    if route_keys.is_empty() {
        return None;
    }
    // A label this gate cannot parse belongs to `lower_command`'s refusal, not to a second one.
    let label = vike_model::accounts::account_keys::parse_wire_account(account).ok()?;
    // THE KEY THE CORE RESOLVES: the venue and the label, typed. The default account is its venue's
    // default key here, which is why `DEFAULT` matches a single-account roster rather than minting
    // `venue#DEFAULT` and refusing the book it names. A venue no build knows runs no engine: the venue question.
    let wanted = account_of(venue, label)?;
    if route_keys.contains(&wanted) {
        return None;
    }
    let mut held: Vec<String> = route_keys
        .iter()
        .filter(|k| k.venue == wanted.venue)
        .map(|k| k.label.to_string())
        .collect();
    // No engine of this venue at all ⇒ the VENUE question, which `venue_refusal` answers first and
    // in its own words. Reachable here only by a caller that runs this gate alone.
    if held.is_empty() {
        return None;
    }
    held.sort_unstable();
    held.dedup();
    // ⚠ ONE SENTENCE, THREE PLANES, and `subject` is the whole of the difference — the shape
    // `crate::config::no_engine_refusal` already carries for the venue question, where the order
    // path passes "The command" and the profile path passes its mount row. Two spellings of one
    // refusal is how an operator learns to read two different faults into one situation, so only
    // the SUBJECT varies and the order plane's sentence is byte-identical to before the mount and
    // reducing arms existed. The tail stays order-shaped for a mount too, exactly as
    // `no_engine_refusal`'s does for its mount caller: what a mount misroutes IS orders, every one
    // it will ever place. For a reducing verb it is order-shaped for the reason its own arm gives:
    // a flatten IS an order, and a cancel or exit applied to "another book of that venue" is the
    // venue-wide fan-out the named account was sent to prevent.
    //
    // It is bound in the match above rather than taken as a PARAMETER, which is where this gate
    // diverges from that one and has to: `no_engine_refusal` has two callers on two planes, while
    // this gate has one caller (`accept_command`) carrying every plane, so a caller-supplied
    // subject could only ever be a constant that was wrong for all but one of them.
    Some(
        RefusalTradehubDoor::NoAccount {
            account: account.to_string(),
            venue: venue.to_string(),
            held: held.join(", "),
            subject,
        }
        .into(),
    )
}

/// **A venue-scoped command that names no account reaches exactly ONE account, or it does not go**: the
/// owner's ruling of 2026-11-07 (decision 0254), in his words *"we must close orders and send new orders only for
/// a specified account or a unique account label."* The one enforcement of it: the door, so a raw wire client
/// meets it too. It overrides, for every remote surface, the reducing half of the law the core still keeps for
/// its own callers (`vike_core`'s `lower_flatten` quotes it): the margin call and the dead-man never come
/// through here.
///
/// `Ok` is the command as the door addresses it, and `Err` the refusal naming the books to choose from. Run BEFORE
/// `symbol_admission/lane_twin.rs`'s `lane_addressed`, which writes `DEFAULT` onto an account-less spot order whenever a
/// twin is up and would hide the omission from this gate.
///
/// - **It counts ACCOUNTS, not engines.** A lane twin is one account's second lane (`symbol_admission/lane_twin.rs`'s
///   `is_lane_twin_engine`), so a bare `close-all binance` passes, stays account-less and reaches both lanes
///   through the core's fan-out. An operator's real account under the twin's label counts.
/// - **It counts every account CONFIGURED, running or not**: the rows as the account watcher last read them
///   ([`AccountReadiness::configured_accounts`](super::symbol_admission::AccountReadiness::configured_accounts)), beside what
///   runs. Stopping one account must not change what the same words reach: with bybit at DEMO and LIVE and DEMO
///   stopped, a bare `bybit` went to LIVE. Rows that cannot be read refuse. A source that follows no rows counts what
///   the node lists NOT RUNNING.
/// - **A venue with no engine and no row passes**: that is [`venue_refusal`]'s question, in its own words.
/// - **The one account being LABELLED, an opening command is written out to it**: the core would hand an
///   account-less order to engine 0, possibly another exchange. So is a verb of one engine (`trade account`):
///   it would otherwise lower to the default account's route key. A reducing verb needs no writing, because its
///   fan-out over the venue's engines reaches that one.
/// - **An EMPTY roster splits the verbs.** A reducing verb is refused, because "this venue has one account, running or not" is a
///   positive claim an empty roster cannot back, the fan-out is what the ruling forbids, and refusing it leaves
///   every other command free to make the core publish, so [`venue_refusal`]'s deadlock does not reach it. An
///   opening one passes under that deadlock argument: the core refuses it on a venue with several engines.
///
/// ⚠ The node-wide panic button names no venue and is untouched; so are `cancel` and `modify`, whose client order
/// id already names one account.
pub fn one_account_addressed(
    mut cmd: CommandWire,
    route_keys: &[AccountRef],
    not_running: &[vike_execution::ArmingNotRunningView],
    blocks: &[vike_execution::VenueBlock],
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Result<CommandWire, HubRefusal> {
    let Some((venue, subject)) = cmd.names_no_account() else { return Ok(cmd) };
    // The wire's venue word, read once here (`Venue::from_word`, exact). A word this build does not know names no
    // configured account and no engine, and rows that cannot be read are still said for it, as when the rows were
    // keyed by text.
    let typed = vike_model::Venue::from_word(venue);
    let rows_of = |source: &dyn super::symbol_admission::SymbolAdmitter| match typed {
        Some(typed) => source.configured_accounts(typed),
        // Any venue's answer carries the rows' state; its accounts are dropped, none can be this word's.
        None => {
            source.configured_accounts(vike_model::Venue::Sim).map(|rows| rows.map(|_| Vec::new()))
        }
    };
    let configured: Vec<AccountRef> = match facts.and_then(rows_of) {
        Some(Err(why)) => {
            return Err(RefusalTradehubDoor::AccountRowsUnreadable {
                why,
                venue: venue.to_string(),
                subject,
            }
            .into());
        }
        Some(Ok(rows)) => rows,
        // No rows to ask, so what the node itself lists NOT RUNNING: the accounts it booted without.
        None => not_running
            .iter()
            .filter_map(vike_execution::ArmingNotRunningView::account_key)
            .filter(|key| typed == Some(key.venue))
            .collect(),
    };
    let opens = matches!(
        cmd,
        CommandWire::Submit(_)
            | CommandWire::Bracket(_)
            | CommandWire::OrderList(_)
            | CommandWire::Combo(_)
            | CommandWire::MountStrategy { .. }
    );
    let one_engine = matches!(
        cmd,
        CommandWire::SetAccountTradingState { .. } | CommandWire::UnadmitSymbol { .. }
    );
    if route_keys.is_empty() {
        if opens {
            return Ok(cmd);
        }
        return Err(RefusalTradehubDoor::AccountsNotPublished {
            venue: venue.to_string(),
            subject,
        }
        .into());
    }
    let engines: Vec<AccountRef> =
        route_keys.iter().copied().filter(|k| typed == Some(k.venue)).collect();
    let is_twin = |key: AccountRef| {
        // The watcher's word first: a profile can mount a derived twin off the table's symbol, so no shape says it.
        facts.is_some_and(|source| source.derived_lane_twin(key))
            || blocks.iter().rfind(|b| b.route_key == key).is_some_and(|block| {
                super::symbol_admission::lane_twin::is_lane_twin_engine(key, block, facts)
            })
    };
    let mut accounts: Vec<AccountRef> =
        engines.iter().copied().filter(|key| !is_twin(*key)).collect();
    accounts.extend(configured.iter().copied());
    accounts.sort_unstable();
    accounts.dedup();
    let sole_label = match accounts.as_slice() {
        [] => None,
        [only] => (opens || one_engine).then_some(only.label),
        _ => {
            let mut books = engines;
            books.extend(accounts);
            books.sort_unstable();
            books.dedup();
            // The sentence names each book by its key's word.
            let words: Vec<String> = books.iter().map(AccountRef::word).collect();
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let why = vike_tradehub_client::wire::names_no_account_refusal(subject, venue, &words);
            return Err(RefusalTradehubDoor::AccountNotNamed { why }.into());
        }
    };
    if let Some(label) = sole_label.filter(|l| !l.is_default()).map(|l| l.to_string()) {
        match &mut cmd {
            CommandWire::Submit(req) => req.account = Some(label),
            CommandWire::Bracket(b) => b.account = Some(label),
            CommandWire::OrderList(l) => l.account = Some(label),
            CommandWire::Combo(c) => c.account = Some(label),
            CommandWire::MountStrategy { account, .. }
            | CommandWire::SetAccountTradingState { account, .. }
            | CommandWire::UnadmitSymbol { account, .. } => *account = Some(label),
            _ => {}
        }
    }
    Ok(cmd)
}

/// **REFUSE a `Submit` whose order client id an order of this node already carries**, naming that
/// order's status — the door's answer to an order client id that is not new.
///
/// # What went wrong without it
///
/// The node Acked such a command and then lost it, with no word to the operator. The core registers a
/// submitted order under its order client id over whatever order held that order client id before (`Engine`'s
/// `gate_and_register` inserts into its registry), and the gatewayhub's per-account dedup
/// (`vike-gatewayhub`'s `trade::dedup`) reads an order client id it has already seen as a retry: acknowledged and
/// never sent. So `trade order submit … --order-client-id <the id of a FILLED order>` printed `accepted by the node`,
/// the repeat never reached the venue, the new registry entry sat `INITIALIZED`, and the stuck-order
/// watchdog rejected it about 30 s later with a reason that named nothing (measured 2026-10-26: FXCM
/// account 9, order client id `b93fxent`; Dukascopy, order client id `b93dsent`). The same happens to an order that is still
/// LIVE: its registry entry is replaced by an `INITIALIZED` one while the venue still holds it.
///
/// # Why REFUSE rather than echo the old order
///
/// A refusal is the one answer that is true for every status: a FILLED order cannot be placed again,
/// and `accepted` was the lie. For a live order an echo would be true only if the new terms are the
/// old terms, and judging that needs a comparison of two shapes (the published order and the wire
/// request). The cost is that a script which re-sends one pinned `--order-client-id` as its idempotency device
/// now reads a refusal that names the order's state, instead of a no-op that looked like success.
/// A command whose order client id no order carries is untouched, as is the retry of one the node never received
/// (`CommandOutcome::NeverSent`). A `Submit`, every leg of an order list and a combo bring ids of their
/// own to this node (a list or a combo is refused WHOLE); a bracket's legs and a mounted strategy's
/// orders are minted core-side.
///
/// # What it does not cover
///
/// * `orders` is the published snapshot, whose publish is coalesced: two commands for one order client id inside
///   one publish interval see the same snapshot and both pass this door. The core backs it with its own
///   refusal of an order client id its engine holds ANSWERED or FINISHED
///   (`crates/vike-core/src/runtime/refusals/unroutable.rs`'s `answered_order_client_id_status`, called by `lower_submit`), so
///   the repeat that still gets through is the one whose first order the venue has not answered yet: the
///   in-flight retry, which the gatewayhub's dedup drops and which the latency harness's submit hop
///   relies on (`crates/vike-core/tests/runtime_latency.rs`'s `run_submit_hop`).
/// * After a restart the registry holds what the boot restored, so a terminal order client id of the previous
///   process is not known here (the gatewayhub's dedup set is bounded and per adapter as well).
/// * An order client id a RiskGate veto turned away never entered the registry (`OrderDenied` only), so it may be
///   sent again with other terms; that is the one reuse that was always a working retry.
///
/// # An order the NODE holds itself (decision 0207's amendment of 2026-11-26)
///
/// A held bracket exit or release (`held_exits`), an emulated order (`emulated_orders`: a working parent's order
/// client id, a trigger kind's arm id) and a core-held stop (`core_held_stops`: its arm id and the operator's own id
/// beside it) are in no row of `orders`. The publisher hands the door a view of each id a command names
/// (`crate::publish::PublisherHandle::orders_named_by`), stated `EMULATED` (an order held client-side), and the door
/// refuses its reuse in one sentence, `RefusalTradehubDoor::OrderClientIdHeldByThisNode`. The core asks the same stores
/// (`crates/vike-core/src/runtime/apply/modify.rs`'s `core_holds_key`) and stays the backstop for the publish window.
///
/// # The LATE retry (decision 0270, D7)
///
/// `recent` is the node's late-retry memory (`ControlLimits::with_boot_order_client_ids`): the ids its orders used before its
/// last restart, within 24 h, which the registry no longer holds. An id there is refused in the core's sentence
/// ("order client id X was used by an order before this node's last restart (within 24 h): pick a new order client id"), for a
/// `Submit`, every order-list leg, a combo, and a BRACKET's stem: its three leg ids (`…EN`, `…SL`, `…TP1`) under
/// every intent, because the intent the core stamps is read from the position, which a fill may have moved since
/// (the core's own `stem_in_use` asks the same set). An order the snapshot holds is said first, by its status.
///
/// Each id is looked up once in `sessions`, the core's table the rows' keys are said in (`ControlLimits::order_sessions`),
/// never added to it, and the rows are compared by key.
pub fn order_client_id_reuse_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
    recent: &std::collections::HashSet<String>,
) -> Option<HubRefusal> {
    let (order_client_ids, whole) = command_order_client_ids(cmd)?;
    let said = order_client_ids.iter().find_map(|order_client_id| {
        let known = sessions
            .lookup(order_client_id)
            .and_then(|key| orders.iter().find(|o| o.order_client_id == key));
        if let Some(known) = known {
            let (order_client_id, status) =
                (order_client_id.clone(), known.status.as_str().to_string());
            return Some(if known.status == vike_model::OrderStatus::Emulated {
                RefusalTradehubDoor::OrderClientIdHeldByThisNode { order_client_id }
            } else if known.status.is_terminal() {
                RefusalTradehubDoor::OrderClientIdUsedByEndedOrder { order_client_id, status }
            } else {
                RefusalTradehubDoor::OrderClientIdUsedByLiveOrder { order_client_id, status }
            });
        }
        recent.contains(order_client_id).then(|| {
            RefusalTradehubDoor::OrderClientIdUsedBeforeRestart {
                order_client_id: order_client_id.clone(),
            }
        })
    })?;
    // The verb's word `command_order_client_ids` returns picks the sentence: a group's is refused whole.
    let refusal = match whole {
        "order list" => RefusalTradehubDoor::OrderListOrderClientIdUsed { said: said.to_string() },
        "combo" => RefusalTradehubDoor::ComboOrderClientIdUsed { said: said.to_string() },
        "bracket" => RefusalTradehubDoor::BracketOrderClientIdUsed { said: said.to_string() },
        _ => said,
    };
    Some(refusal.into())
}

/// **The order client ids a command brings to this node of its own**, and the verb's word (`"submit"`,
/// `"order list"`, `"combo"`, `"bracket"`: a group is refused whole by it): the core's own table,
/// `OrderIntent::order_client_ids_brought`, read off the lowered command (a bracket brings every leg id its stem can
/// name). `None` for every other verb. ONE function behind [`order_client_id_reuse_refusal`], [`minted_space_refusal`]
/// and the orders the publisher hands the door for those verbs (`crate::publish::named_orders`), so they cannot
/// disagree with each other or with the core.
pub(crate) fn command_order_client_ids(cmd: &CommandWire) -> Option<(Vec<String>, &'static str)> {
    // a key here never leaves this function: the ids go in as text and come out as text
    let table = OrderSessions::new();
    let (verb, ids) = lowered_intent(cmd, &table)?.order_client_ids_brought(&table)?;
    // the door's rows and refusals are text (the published read model)
    Some((ids.into_iter().map(|id| table.render(id).as_str().to_owned()).collect(), verb))
}

/// **REFUSE a command that brings an order client id of the id space the core mints its own orders in** (decision
/// 0207's amendment of 2026-11-28, point 3): the core would refuse it after the `Ack`
/// (`vike_core`'s `refuse_minted_space_ids`), so the door says it first, in the core's sentence. The ids are
/// [`command_order_client_ids`]'s; the space is `vike_model::orders::client_id::order_client_id_in_session_space` of
/// the core's session (`ControlLimits::with_order_client_id_session`; a surface never handed one refuses nothing on
/// that ground). Asked after [`order_client_id_reuse_refusal`], which has refused an id any order carries: an id
/// an order holds is the holder rules' business, at the core too.
pub fn minted_space_refusal(cmd: &CommandWire, session: Option<&str>) -> Option<HubRefusal> {
    let session = session?;
    let (ids, verb) = command_order_client_ids(cmd)?;
    let ours = ids
        .into_iter()
        .find(|id| vike_model::orders::client_id::order_client_id_in_session_space(id, session))?;
    Some(RefusalTradehubDoor::OrderClientIdOfThisNodesSpace { verb, order_client_id: ours }.into())
}

/// The [`vike_model::OrderIntent`] `cmd` lowers to (`super::control::lowering::lower_command`), for a door gate that reads one
/// of its verb tables (`crates/vike-model/src/orders/intent_rules.rs`), the tables the core reads: `None` for a
/// command that is no order verb or does not lower (its refusal is the lowering's, said in its place). A submit's id
/// is keyed in `sessions`.
pub(crate) fn lowered_intent(
    cmd: &CommandWire,
    sessions: &OrderSessions,
) -> Option<vike_model::OrderIntent> {
    match super::control::lowering::lower_command(cmd.clone(), sessions).ok()?.0 {
        vike_execution::Command::Order(intent) => Some(intent),
        vike_execution::Command::OrderOn(routed) => Some(routed.intent),
        _ => None,
    }
}

/// **REFUSE a verb that names an order by its id alone when orders of two accounts carry that id** (decision 0207's
/// amendment of 2026-11-28): the id names neither order, and the core would refuse the verb after the `Ack`
/// (`vike_core`'s `refuse_order_on_several_engines`), so the door says it first, in the core's sentence. WHICH verbs
/// name an order so is the core's own table, `OrderIntent::order_client_ids_named_by_text`, read off the lowered
/// command; `orders` are the published rows the command names (`crate::publish::named_orders`), counted by their
/// route key. Advice: a row the coalesced publish has not carried yet passes, and the core is the last word.
pub fn order_on_several_accounts_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
) -> Option<HubRefusal> {
    // the ids it names, keyed in a table of its own (the lowering adds to the table it is handed), each text then
    // looked up once in the rows' table (`sessions`) and the rows compared by key
    let table = OrderSessions::new();
    let intent = lowered_intent(cmd, &table)?;
    let (verb, ids) = intent.order_client_ids_named_by_text()?;
    ids.iter().map(|&key| table.render(key)).find_map(|id| {
        let key = sessions.lookup(id.as_str())?;
        let mut books: Vec<AccountRef> =
            orders.iter().filter(|o| o.order_client_id == key).filter_map(order_account).collect();
        books.sort_unstable();
        books.dedup();
        (books.len() > 1).then(|| {
            let books: Vec<String> = books.iter().map(AccountRef::word).collect();
            RefusalTradehubDoor::OrderOnSeveralAccounts {
                verb,
                order_client_id: id.as_str().to_owned(),
                books: books.join(", "),
            }
            .into()
        })
    })
}

/// **REFUSE a release whose price condition reads a symbol the order's engine does not trade**: the core reads the
/// condition's price off that engine, so on a symbol it does not trade the order would be HELD FOREVER behind an
/// `Ack`. The engine is the one the order names (its venue and account); a condition on the order's own
/// symbol, or naming none, is the order's other gates' business and passes. A blank symbol, and a symbol with no
/// condition, are `lower_command`'s refusals. An engine the frame does not say the trades of refuses too: nobody
/// could check the symbol. A condition read on ANOTHER venue is not this engine's to read and passes here:
/// [`release_venue_refusal`] judges it.
pub fn release_symbol_refusal(
    cmd: &CommandWire,
    blocks: &[vike_execution::VenueBlock],
) -> Option<HubRefusal> {
    use vike_model::accounts::account_keys::{AccountLabel, parse_wire_account, route_key_of};
    let CommandWire::Submit(req) = cmd else { return None };
    let release = req.release.as_ref()?;
    if release.venue.as_deref().is_some_and(|venue| venue != req.venue) {
        return None;
    }
    let named = release.symbol.as_deref()?.trim();
    if named.is_empty() || named == req.symbol {
        return None;
    }
    let label = match req.account.as_deref().map(parse_wire_account) {
        None => AccountLabel::Default,
        Some(Ok(label)) => label,
        // `lower_command` refuses a label that does not parse, in its own words.
        Some(Err(_)) => return None,
    };
    let key = account_of(&req.venue, label);
    let Some(engine) = blocks.iter().find(|v| Some(v.route_key) == key && !v.symbol.is_empty())
    else {
        // The word the order names, for the sentence (a venue no build knows has no key).
        let key = route_key_of(&req.venue, &label);
        return Some(
            RefusalTradehubDoor::ReleaseEngineUnknown { key, named: named.to_string() }.into(),
        );
    };
    let key = engine.route_key;
    if engine.trades(named) {
        return None;
    }
    let trades = std::iter::once(&engine.symbol)
        .chain(engine.extra_symbols.iter())
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(
        RefusalTradehubDoor::ReleaseSymbolNotTraded { named: named.to_string(), key, trades }
            .into(),
    )
}

/// The engine a release's price condition read on ANOTHER venue is read off: [`release_venue_refusal`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceVenueEngine {
    /// That engine's route key, the one the door's committing price ask and the lane keeper name.
    pub route_key: AccountRef,
    /// The condition's venue (a roster id).
    pub venue: String,
    /// The condition's symbol, as the release names it.
    pub symbol: String,
}

/// **REFUSE a release whose price condition reads ANOTHER venue that no account of this node trades the symbol on**
/// (decision 0267's 2.13): the core reads such a condition off the price board of an engine of that venue, so with
/// none that trades the symbol the order would be HELD FOREVER behind an `Ack`. The venue's engines are the published
/// blocks of it, the newest block of each route key, the default account first; the first `demo` or `live` one that
/// trades the symbol (`VenueBlock::trades`: its started symbol or an admitted one; a `paper` account feeds no price
/// lane, and is refused in its own words) is `Ok(Some(..))`, the engine the door then asks
/// for the price (`accept_command`; never the Preview, which subscribes nothing). `Ok(None)` is not this rule's: no
/// release, no condition, a condition on the order's own venue ([`release_symbol_refusal`]'s), and a venue that is no
/// roster id or a condition with no symbol (`lower_command`'s refusals, in their words). An empty roster refuses:
/// nobody could check the symbol.
pub fn release_venue_refusal(
    cmd: &CommandWire,
    blocks: &[vike_execution::VenueBlock],
) -> Result<Option<PriceVenueEngine>, HubRefusal> {
    let CommandWire::Submit(req) = cmd else { return Ok(None) };
    let Some(release) = req.release.as_ref().filter(|r| r.price.is_some()) else { return Ok(None) };
    let Some(word) = release.venue.as_deref() else { return Ok(None) };
    // The condition's venue read once, here; a word that is no roster id is `lower_command`'s refusal.
    let Ok(venue) = vike_model::price_source(word) else { return Ok(None) };
    let symbol = release.symbol.as_deref().map(str::trim).unwrap_or_default();
    if vike_model::Venue::from_word(&req.venue) == Some(venue) || symbol.is_empty() {
        return Ok(None);
    }
    let mut engines: Vec<&vike_execution::VenueBlock> =
        crate::publish::current_venue_blocks(blocks)
            .filter(|b| b.venue == venue && b.trades(symbol))
            .collect();
    engines.sort_by_key(|b| !b.route_key.is_default());
    // Only a `demo` or `live` account has a lease whose lane feeds a price, and only such a lane is the keeper's to
    // hold (`crate::readmit::release_price_holds`): a `paper` account of the venue reads no price here.
    let fed = engines.iter().find(|b| {
        matches!(b.tier, Some(vike_model::AccountTier::Demo | vike_model::AccountTier::Live))
    });
    match fed {
        Some(engine) => Ok(Some(PriceVenueEngine {
            route_key: engine.route_key,
            venue: venue.to_string(),
            symbol: symbol.to_string(),
        })),
        None if !engines.is_empty() => Err(RefusalTradehubDoor::ReleaseVenuePaperOnly {
            symbol: symbol.to_string(),
            venue: venue.to_string(),
        }
        .into()),
        None => Err(RefusalTradehubDoor::ReleaseVenueNotTraded {
            symbol: symbol.to_string(),
            venue: venue.to_string(),
        }
        .into()),
    }
}

/// **REFUSE a modify that moves a PRICE the order cannot take**: `vike_model::modified_prices` lands a
/// `new_trigger_price` on a trigger kind only, so on a limit or a market order it would move nothing behind an
/// `Ack`; and a TRAILING order (`trailing`, `trailing_limit`) is modified in its size only, so a `new_price` or a
/// `new_trigger_price` (its activation) on one lands nowhere either. Judged against the published OPEN order the
/// order client id names; an order client id the snapshot does not hold passes, and the core is the authority there.
pub fn modify_price_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
) -> Option<HubRefusal> {
    let CommandWire::Modify { order_client_id, new_price, new_trigger_price, .. } = cmd else {
        return None;
    };
    if new_price.is_none() && new_trigger_price.is_none() {
        return None;
    }
    let order = open_order_named(orders, sessions, order_client_id)?;
    if order.order_type.is_trailing() {
        let named = if new_price.is_some() { "new_price" } else { "new_trigger_price" };
        return Some(
            RefusalTradehubDoor::ModifyTrailingPrice {
                named,
                order_client_id: order_client_id.clone(),
                order_type: order.order_type.to_string(),
            }
            .into(),
        );
    }
    (new_trigger_price.is_some() && !order.order_type.is_trigger()).then(|| {
        HubRefusal::from(RefusalTradehubDoor::ModifyNoTrigger {
            order_client_id: order_client_id.clone(),
            order_type: order.order_type.to_string(),
        })
    })
}

/// **REFUSE a command addressed to an account this node knows and does NOT run — naming WHY**
/// (decision 0156 item 2: an account runs at its tier or not at all, and an order to one that does
/// not run is refused with its reason; it is never routed to another book or filled by a paper
/// simulator in its place).
///
/// `not_running` is the node's own list (`crate::publish::PublisherHandle::not_running`, from
/// `vike_tradehub_core::RuntimeAssembly::not_running`), each entry carrying the reason word the mount gave it. It runs
/// FIRST among the routing gates, so the operator hears the reason rather than [`venue_refusal`]'s
/// "no engine for this venue" or [`account_refusal`]'s list of the books that DO run — both true,
/// neither the answer to *why*.
///
/// What a command addresses, verb by verb — [`account_refusal`]'s classification, with one change:
/// a risk-INCREASING verb that names no account (`Submit`, `MountStrategy`, `Bracket`) addresses
/// the venue's DEFAULT account, and since decision 0156 that account may not run. Before the
/// decision it always had an engine (a paper one when it did not arm); now an account-less order
/// for a venue whose default account does not run would otherwise reach the core, which refuses it
/// after the `Ack`. An account-less `MassCancel`, `Flatten` or `MarketExit` is never refused here (it
/// reaches this gate only on a venue running one account, [`one_account_addressed`]); one that NAMES an
/// account is checked like an order. For the ORDER verbs the classification is the core's own table,
/// `vike_model::OrderIntent::account_address`, read off the lowered command: the core asks the same verbs the same
/// question (`vike_core`'s `refuse_default_not_running`, `refuse_unheld_account`).
pub fn not_running_refusal(
    cmd: &CommandWire,
    not_running: &[vike_execution::ArmingNotRunningView],
) -> Option<HubRefusal> {
    if not_running.is_empty() {
        return None;
    }
    // (venue, the account it names — `None` = the default one, explicitly or by absence —, subject)
    let (venue, account, subject): (&str, Option<&str>, &'static str) = match cmd {
        // The ORDER verbs: which book each addresses is the core's own table (`OrderIntent::account_address`), read
        // off the lowered command, so the door and the core cannot list different verbs. A verb that opens names one
        // book (the account it names, or the default one by absence); the reducing plane is checked only when it
        // NAMES an account (its fan-out otherwise); a verb naming orders by id has its order's account
        // (`named_order_on_stopped_account_refusal` reads it off the order's published row).
        CommandWire::Submit(_)
        | CommandWire::Bracket(_)
        | CommandWire::OrderList(_)
        | CommandWire::Combo(_)
        | CommandWire::MassCancel { .. }
        | CommandWire::Flatten { .. }
        | CommandWire::MarketExit { .. }
        | CommandWire::Cancel(_)
        | CommandWire::Modify { .. } => return order_verb_not_running(cmd, not_running),
        CommandWire::MountStrategy { venue, account, .. } => {
            (venue.as_str(), account.as_deref(), "The mount")
        }
        // It names its book, and a halt or a resume of an account that does not run is moot: the
        // account's reason is what the operator needs to read.
        CommandWire::SetAccountTradingState { venue, account, .. } => {
            (venue.as_str(), account.as_deref(), "The trading-state change")
        }
        // A symbol cannot be given back by an account that does not run: its reason is what the operator reads.
        CommandWire::UnadmitSymbol { venue, account, .. } => {
            (venue.as_str(), account.as_deref(), "The give-back")
        }
        CommandWire::SetTradingState(_)
        | CommandWire::UpdateParams { .. }
        | CommandWire::UnmountStrategy { .. }
        | CommandWire::ReconcileConfirm { .. }
        // It names a held row, which carries its own book.
        | CommandWire::ReconcileCancel { .. }
        // It names a VENUE and no account (it releases the dead-man's halt of every account of
        // that exchange), so there is no account to be "not running".
        | CommandWire::ResumeVenue { .. }
        // It names a mount by id; a stopped account's mount is the core's refusal (decision 0239).
        | CommandWire::UnlatchMount { .. }
        | CommandWire::ResumeMount { .. }
        | CommandWire::SetSetting { .. } => return None,
    };
    // A label this gate cannot parse belongs to `lower_command`'s refusal, as in `account_refusal`.
    let label = match account {
        None => vike_model::accounts::account_keys::AccountLabel::Default,
        Some(text) => vike_model::accounts::account_keys::parse_wire_account(text).ok()?,
    };
    account_not_running(venue, label, not_running, subject)
}

/// [`not_running_refusal`] of an ORDER verb: the book its lowered intent addresses (`OrderIntent::account_address`). A
/// command that does not lower is `lower_command`'s refusal, said in its place.
fn order_verb_not_running(
    cmd: &CommandWire,
    not_running: &[vike_execution::ArmingNotRunningView],
) -> Option<HubRefusal> {
    use vike_model::OrderIntentAccount as A;
    use vike_model::accounts::account_keys::AccountLabel;
    // its account is read, never its key
    let intent = lowered_intent(cmd, &OrderSessions::new())?;
    let (venue, label) = match intent.account_address() {
        A::OneBook { venue, account, .. } => {
            (venue, account.copied().unwrap_or(AccountLabel::Default))
        }
        A::Reducing { venue: Some(venue), account: Some(account) } => (venue, *account),
        A::Reducing { .. } | A::EachLeg | A::ByOrder | A::ByArm => return None,
    };
    account_not_running(venue.word(), label, not_running, not_running_subject(&intent))
}

/// The subject [`not_running_refusal`]'s sentence names an order verb by. The door lowers only the wire's verbs; every
/// other one is named all the same.
fn not_running_subject(intent: &vike_model::OrderIntent) -> &'static str {
    use vike_model::OrderIntent as I;
    match intent {
        I::Submit(_) => "The command",
        I::SubmitBatch(_) => "The batch",
        I::Bracket(_) => "The bracket",
        I::OrderList(_) => "The order list",
        I::Combo(_) => "The combo",
        I::ArmConditional(_) => "The arm",
        I::Exercise(_) => "The exercise",
        I::MassCancel { .. } => "The mass-cancel",
        I::Flatten { .. } => "The flatten",
        I::MarketExit { .. } => "The market exit",
        I::Cancel(_) => "The cancel",
        I::CancelBatch(_) => "The cancel batch",
        I::Modify { .. } => "The modify",
        I::Confirm(_) => "The confirm",
        I::DisarmConditional { .. } => "The disarm",
        I::Rebalance(_) => "The rebalance",
    }
}

/// **REFUSE a verb naming orders by id, of a kind a STOPPED account refuses, for an order whose account does NOT
/// run** (decision 0169; decision 0305's verb table, `amend`: refused): a stopped account's client stays attached only
/// for the stop's cancels, so the core refuses the verb after the `Ack` (`vike_core`'s `modify_resting`) and the door
/// says it first, with the account's reason. WHICH verbs is the core's own tables, read off the lowered command: one
/// that names orders by id (`OrderIntent::account_address`'s `ByOrder`) and that a stopped account refuses
/// (`OrderIntent::on_stopped_account`), a modify today; a cancel and a confirm go on. The account is each named id's
/// OPEN published row's (`orders`: `crate::publish::named_orders`); a row the coalesced publish has not carried yet
/// passes, and the core is the last word. `not_running_refusal`'s sibling.
pub fn named_order_on_stopped_account_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
    not_running: &[vike_execution::ArmingNotRunningView],
) -> Option<HubRefusal> {
    use vike_model::{OrderIntentAccount, OrderIntentOnStoppedAccount};
    if not_running.is_empty() {
        return None;
    }
    // the ids it names, keyed in a table of its own and compared as the rows' text
    let table = OrderSessions::new();
    let intent = lowered_intent(cmd, &table)?;
    if intent.account_address() != OrderIntentAccount::ByOrder
        || intent.on_stopped_account() != OrderIntentOnStoppedAccount::Refused
    {
        return None;
    }
    let (_, ids) = intent.order_client_ids_named_by_text()?;
    ids.iter().map(|&key| table.render(key)).find_map(|id| {
        let order = open_order_named(orders, sessions, id.as_str())?;
        account_not_running(
            &order.venue.to_string(),
            order.account.unwrap_or_default(),
            not_running,
            not_running_subject(&intent),
        )
    })
}

/// **The account whose book `order` rests in, typed**: its venue and its label (`None` is how a snapshot spells the
/// DEFAULT account, `OrderView::account`'s doc). `None` for a row whose venue this build does not read, which no
/// engine of this node holds: it names no account here.
pub(crate) fn order_account(order: &vike_execution::OrderView) -> Option<AccountRef> {
    order.venue.get().map(|venue| AccountRef { venue, label: order.account.unwrap_or_default() })
}

/// **The OPEN (not terminal) row of `orders` a command's TEXT id names**: the text looked up once in `sessions` (the core's
/// table the rows' keys are said in, `ControlLimits::order_sessions`), never added to it, and the rows compared by key.
/// `None` for a text that table holds no key for: no row names it. Every door gate that judges the order a verb names
/// asks it.
pub(crate) fn open_order_named<'a>(
    orders: &'a [vike_execution::OrderView],
    sessions: &OrderSessions,
    order_client_id: &str,
) -> Option<&'a vike_execution::OrderView> {
    let key = sessions.lookup(order_client_id)?;
    orders.iter().find(|o| o.order_client_id == key && !o.status.is_terminal())
}

/// The NOT RUNNING refusal of a command `subject` addressed to `label` of `venue`, when `not_running` lists it.
fn account_not_running(
    venue: &str,
    label: vike_model::accounts::account_keys::AccountLabel,
    not_running: &[vike_execution::ArmingNotRunningView],
    subject: &'static str,
) -> Option<HubRefusal> {
    let stopped = crate::publish::stopped_row(not_running, account_of(venue, label)?)?;
    let tier = stopped.tier.map_or_else(|| "no tier".to_string(), |t| format!("tier `{t}`"));
    Some(
        RefusalTradehubDoor::AccountNotRunning {
            label: label.to_string(),
            venue: venue.to_string(),
            tier,
            reason: stopped.reason.clone(),
            subject,
        }
        .into(),
    )
}

/// **HOLD an OPENING command for an account whose engine has not yet been given the venue's balance**
/// (decisions 0169 and 0246: the hot start, and the boot).
///
/// An engine is judged on `seed_cash` until the reconcile driver's first pass over its leg lands the venue's
/// figure, and that pass can be a whole pass of every other account's fetches away (17 s and 21 s on the CI box
/// after two hot starts of the 2026-10-18 okx drill, whose order three seconds after the start was denied
/// `insufficient-margin` on a seed of 1000 against a balance of 4999.6). The seed is wrong in both
/// directions: a rich account's order is refused for want of margin it has, and a POOR account's is admitted
/// against equity it does not have. A start therefore waits (bounded) for the venue's answer before the door
/// opens for the account, and until the balance lands the door answers the operator in words, with the
/// leg's last reason, and does not guess.
///
/// `facts` answers per account ([`super::symbol_admission::AccountReadiness::awaiting_balance`]): only an
/// account a start announced a wait for is ever held, so `paper` accounts and venues whose start gave the
/// driver no leg are never touched. `None` (a surface with no source) holds nothing.
///
/// What it holds is the risk-INCREASING plane `not_running_refusal` names: a `Submit` that does not close
/// (`super::symbol_admission::held_grid::order_closes`), a `MountStrategy` (its orders would be judged on the seed with no
/// door in front of them), a `Bracket`, and a `Modify` that GROWS its order (`orders`, the node's published open orders,
/// say which order and account it is) past what still closes the position (`modify_closes`: decision 0246's amendment
/// of 2026-12-20, the owner's В3 and В6, judged here and not in the core, whose replay re-applies an operator's
/// command). A close, a cancel, a modify that shrinks an order or moves its price, a mass-cancel, a flatten and a market
/// exit are never held: nothing is ever trapped in a position by waiting for a balance.
pub fn awaiting_balance_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
    blocks: &[vike_execution::VenueBlock],
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Option<HubRefusal> {
    let facts = facts?;
    let (venue, account, subject): (&str, Option<&str>, &'static str) = match cmd {
        CommandWire::Modify { order_client_id, new_qty: Some(qty), .. } => {
            let order = open_order_named(orders, sessions, order_client_id)?;
            let grows_open = *qty > order.qty
                && !super::symbol_admission::held_grid::modify_closes(
                    order_client_id,
                    *qty,
                    orders,
                    sessions,
                    blocks,
                );
            let key = order_account(order).filter(|_| grows_open)?;
            let waited = facts.awaiting_balance(key)?;
            return Some(
                RefusalTradehubDoor::AwaitingBalance {
                    label: key.label.to_string(),
                    venue: key.venue.word().to_string(),
                    since_secs: waited.since.as_secs(),
                    why: waited.why,
                    subject: "The modify",
                }
                .into(),
            );
        }
        CommandWire::Submit(req) if !super::symbol_admission::held_grid::order_closes(req, blocks) => {
            (req.venue.as_str(), req.account.as_deref(), "The order")
        }
        CommandWire::MountStrategy { venue, account, .. } => {
            (venue.as_str(), account.as_deref(), "The mount")
        }
        CommandWire::Bracket(b) => (b.venue.as_str(), b.account.as_deref(), "The bracket"),
        // A list that opens is held like a bracket; one whose every leg reduces is a close, never held.
        CommandWire::OrderList(l) if super::order_list::order_list_opens(l) => {
            (l.venue.as_str(), l.account.as_deref(), "The order list")
        }
        // A combo is held like a bracket: the door cannot tell a combo that closes from one that opens (its legs are
        // instruments the engine may not trade yet), and its legs one by one close through plain orders, never held.
        // The one rule the drain and the simulator read too: `vike_model::OrderIntentKind::opens_whatever_its_legs`.
        CommandWire::Combo(c)
            if const { vike_model::OrderIntentKind::Combo.opens_whatever_its_legs() } =>
        {
            (c.venue.as_str(), c.account.as_deref(), "The combo")
        }
        // Every other verb reduces risk, only reads, or only tunes: none is held (the list is spelled out, as
        // `not_running_refusal`'s is, so a verb added to the wire is a decision here).
        CommandWire::Submit(_)
        | CommandWire::OrderList(_)
        | CommandWire::Combo(_)
        | CommandWire::MassCancel { .. }
        | CommandWire::Flatten { .. }
        | CommandWire::MarketExit { .. }
        | CommandWire::Cancel(_)
        | CommandWire::Modify { .. }
        | CommandWire::SetTradingState(_)
        | CommandWire::UpdateParams { .. }
        | CommandWire::UnmountStrategy { .. }
        | CommandWire::ReconcileConfirm { .. }
        // It sends a cancel and never opens an order.
        | CommandWire::ReconcileCancel { .. }
        | CommandWire::ResumeVenue { .. }
        // It reduces risk or resumes a book, and never opens an order: nothing is trapped by waiting.
        | CommandWire::SetAccountTradingState { .. }
        // It gives a slot back and opens nothing.
        | CommandWire::UnadmitSymbol { .. }
        // It opens no order itself (a mount that is flat and quiet may trade again, through the ordinary gates).
        | CommandWire::UnlatchMount { .. }
        // Nor does a resume: the mount's orders meet the status and the gates as ever (decision 0305).
        | CommandWire::ResumeMount { .. }
        | CommandWire::SetSetting { .. } => return None,
    };
    // A label this gate cannot parse belongs to `lower_command`'s refusal, as in `account_refusal`.
    let label = match account {
        None => vike_model::accounts::account_keys::AccountLabel::Default,
        Some(text) => vike_model::accounts::account_keys::parse_wire_account(text).ok()?,
    };
    let waited = facts.awaiting_balance(account_of(venue, label)?)?;
    Some(
        RefusalTradehubDoor::AwaitingBalance {
            label: label.to_string(),
            venue: venue.to_string(),
            since_secs: waited.since.as_secs(),
            why: waited.why,
            subject,
        }
        .into(),
    )
}

/// **REFUSE an OPENING command for a lane twin that is kept up only to be closed** (v0.1.80 review b).
///
/// A twin whose derived row is gone (the operator un-stated the margin leverage) while it still holds a position
/// or an order is not stopped, because the ordinary stop would cancel its protective orders and leave the
/// position with nothing watching ([`crate::account_follow`]'s `follow_lane_twins`). It stays up to be CLOSED,
/// not to trade on: an operator who took the figure away asked for the lane to go, and a new position there
/// is the opposite. So the risk-INCREASING plane [`awaiting_balance_refusal`] names is refused for it, in words,
/// and every reducing verb (a reduce-only order, a cancel, a modify, a mass-cancel, a flatten, a market exit)
/// is untouched. `facts` answers per account ([`super::symbol_admission::AccountReadiness::lane_twin_closing_only`]);
/// `None` (a surface with no source) holds nothing.
///
/// ⚠ **A combo is judged as OPENING, whatever its legs do**, a bracket's way: its legs are instruments the engine may
/// not trade yet and its side is the combo's, so the door cannot tell a combo that closes from one that opens, and a
/// combo is refused on a twin kept up only to be closed (and held by [`awaiting_balance_refusal`]). Its legs close one
/// by one through plain reduce-only orders, which are never refused here.
///
/// ⚠ **A `Modify` is a reducing verb only while it stays one.** It names an order client id and nothing else, so
/// `orders` (the node's published open orders) say which account's order it is, and `blocks` the position that
/// account holds. A modify that makes an OPENING order larger or more aggressive (a buy priced up, a sell priced
/// down), or a closing order larger than the position it closes, is refused like the opening order it extends;
/// anything else (a smaller order, a moved stop, a price eased) goes. (Closing-only is a door rule: a strategy
/// already mounted on the twin trades inside the engine and never reaches it, which the engine-level hold
/// covers: the account watcher puts the twin's engine under `Command::HoldAccount`.)
pub fn lane_twin_closing_refusal(
    cmd: &CommandWire,
    orders: &[vike_execution::OrderView],
    sessions: &OrderSessions,
    blocks: &[vike_execution::VenueBlock],
    facts: Option<&dyn super::symbol_admission::SymbolAdmitter>,
) -> Option<HubRefusal> {
    let facts = facts?;
    let (venue, account, subject): (&str, Option<&str>, &'static str) = match cmd {
        CommandWire::Submit(req) if !super::symbol_admission::held_grid::order_closes(req, blocks) => {
            (req.venue.as_str(), req.account.as_deref(), "The order")
        }
        CommandWire::MountStrategy { venue, account, .. } => {
            (venue.as_str(), account.as_deref(), "The mount")
        }
        // ⚠ The bracket's OWN account, never the default's: the door addresses a `.P` bracket of the default
        // account to the twin (`lane_addressed`), and a bracket for a twin kept up only to be closed that was
        // judged against `binance` would pass this gate and OPEN a position there.
        CommandWire::Bracket(b) => (b.venue.as_str(), b.account.as_deref(), "The bracket"),
        // The list's own account, as the bracket's; one whose every leg reduces is a close and goes.
        CommandWire::OrderList(l) if super::order_list::order_list_opens(l) => {
            (l.venue.as_str(), l.account.as_deref(), "The order list")
        }
        // A combo is judged as opening, the bracket's way (`awaiting_balance_refusal`'s arm says why, and reads the same
        // one rule).
        CommandWire::Combo(c)
            if const { vike_model::OrderIntentKind::Combo.opens_whatever_its_legs() } =>
        {
            (c.venue.as_str(), c.account.as_deref(), "The combo")
        }
        CommandWire::Modify { order_client_id, new_qty, new_price, .. } => {
            let order = open_order_named(orders, sessions, order_client_id)?;
            let key = order_account(order)?;
            if !facts.lane_twin_closing_only(key)
                || !modify_opens(order, *new_qty, *new_price, net_position(blocks, key, &order.symbol))
            {
                return None;
            }
            return Some(closing_only_words(key, "The modify").into());
        }
        // Every other verb reduces risk, only reads, or only tunes (spelled out, as in
        // `awaiting_balance_refusal`, so a verb added to the wire is a decision here).
        CommandWire::Submit(_)
        | CommandWire::OrderList(_)
        | CommandWire::Combo(_)
        | CommandWire::MassCancel { .. }
        | CommandWire::Flatten { .. }
        | CommandWire::MarketExit { .. }
        | CommandWire::Cancel(_)
        | CommandWire::SetTradingState(_)
        | CommandWire::UpdateParams { .. }
        | CommandWire::UnmountStrategy { .. }
        | CommandWire::ReconcileConfirm { .. }
        // It sends a cancel and opens nothing.
        | CommandWire::ReconcileCancel { .. }
        | CommandWire::ResumeVenue { .. }
        // It opens nothing (a halt, a reduce or a resume of a book the engine floors anyway).
        | CommandWire::SetAccountTradingState { .. }
        // It gives a slot back and opens nothing.
        | CommandWire::UnadmitSymbol { .. }
        // It opens nothing itself; a kept-up twin's engine is held closing-only whatever the mount's latch says.
        | CommandWire::UnlatchMount { .. }
        | CommandWire::ResumeMount { .. }
        | CommandWire::SetSetting { .. } => return None,
    };
    let label = match account {
        None => vike_model::accounts::account_keys::AccountLabel::Default,
        Some(text) => vike_model::accounts::account_keys::parse_wire_account(text).ok()?,
    };
    let key = account_of(venue, label)?;
    facts.lane_twin_closing_only(key).then(|| HubRefusal::from(closing_only_words(key, subject)))
}

/// The refusal a closing-only lane twin answers an opening verb with.
fn closing_only_words(key: AccountRef, subject: &'static str) -> RefusalTradehubDoor {
    RefusalTradehubDoor::LaneTwinClosingOnly {
        key,
        subject,
        book: key.word().replacen('#', "/", 1),
    }
}

/// The signed net position of `symbol` in the published block of `route_key` (long positive).
pub(super) fn net_position(
    blocks: &[vike_execution::VenueBlock],
    route_key: AccountRef,
    symbol: &str,
) -> f64 {
    blocks.iter().rfind(|b| b.route_key == route_key).map_or(0.0, |b| {
        b.positions
            .iter()
            .filter(|p| p.symbol.as_str() == symbol)
            .map(|p| p.position_side.signed_size(p.size))
            .sum()
    })
}

/// Whether modifying `order` to `new_qty`/`new_price` adds risk to a lane that may only close. An order on the
/// side that CLOSES the net `position` stays reducing while it cannot exceed it; any other order (an opening
/// one, or any order of a flat lane) opens more when it grows or its price moves toward the market (a buy up, a
/// sell down).
fn modify_opens(
    order: &vike_execution::OrderView,
    new_qty: Option<f64>,
    new_price: Option<f64>,
    position: f64,
) -> bool {
    let closes = vike_model::is_reducing_direction(order.side, position);
    if closes {
        return new_qty.is_some_and(|q| q > position.abs() + 1e-12);
    }
    let bigger = new_qty.is_some_and(|q| q > order.qty);
    let worse = match (new_price, order.price) {
        (Some(new), Some(old)) => (order.side > 0 && new > old) || (order.side < 0 && new < old),
        _ => false,
    };
    bigger || worse
}

/// [`account_refusal`]'s sentence for a risk-REDUCING verb that names an account and NO venue —
/// the one refusal on this gate the roster has no part in (see that function's doc for why it is
/// refused even while the roster is UNKNOWN).
///
/// It keeps the plane sentence's shape — the fault, then `{subject} was REFUSED rather than …` —
/// with the tail that fits this fault: what it would otherwise have been is not "another book of
/// that venue" but EVERY book on the node, and the fix is a word the operator can add.
fn venueless_account_refusal(account: &str, subject: &'static str) -> RefusalTradehubDoor {
    RefusalTradehubDoor::AccountWithoutVenue { account: account.to_string(), subject }
}

/// [`account_refusal`]'s BRACKET arm for a bracket that NAMES NO account (one that names one is
/// judged like a submit naming one, and by its engine, [`bracket_engine_refusal`]).
///
/// [`vike_tradehub_client::wire::OrderBracketWire`] may leave `account` out. The core then lowers the
/// bracket with `EngineRoute::Payload` and no account, which leaves two outcomes:
/// - on a venue with several engines, `vike_core`'s `CoreThread::ambiguous_accounts` refuses it
///   AFTER this node's `Ack`, as a recent-events note;
/// - on a venue whose only engine is LABELLED, `CoreThread::route_of` finds no bare-venue key and
///   falls back to engine 0, which may be another exchange's book.
///
/// So this cut accepts an account-less bracket exactly when it can mean only one book: the venue's
/// published route keys are the bare venue id and nothing else. Every other shape is refused here,
/// before the `Ack`, naming the accounts the venue does have (in `AccountLabel`'s own `Display`, so
/// the unlabelled one reads `DEFAULT`, sorted as strings exactly as [`account_refusal`]'s sentence
/// sorts them) and saying to name one.
///
/// ⚠ **The venue's keys are counted RAW** — no dedup here, and a key whose label does not parse still
/// counts. The core counts ENGINES (`CoreThread::engines_of_venue` compares each engine's venue and
/// never parses a label), and a gate that answered "exactly one" where the core answers "several"
/// would hand the core its after-the-`Ack` refusal back. The core counts LIVE engines only ("a STOPPED
/// account is no longer an account of the exchange"), so the roster this is handed is one key per engine
/// that RUNS ([`crate::publish::running_route_keys`]): a restarted account's old block and a stopped
/// lane twin's do not make a bracket refuse. Which keys are this venue's is read off the typed key: the command's
/// word is read once, exactly (`vike_model::Venue::from_word`), and compared with each key's venue.
///
/// ⚠ **An EMPTY roster REFUSES. This is the one place this gate family departs from
/// [`venue_refusal`]'s UNKNOWN rule.** That rule is a deadlock argument: refusing EVERY command on
/// an empty roster would stop a feed-less core from ever publishing. A refused bracket leaves every
/// other command flowing, so the core still publishes on the first of them that changes its state.
/// And "this venue's one account is the default one" is a positive claim that an empty roster
/// cannot back.
///
/// A venue with no engine at all answers `None`: that is [`venue_refusal`]'s question, asked first
/// and in its own words.
///
/// What this gate establishes — exactly one engine, the default account's — is the premise of the
/// next one: [`bracket_refusal`] then judges the bracket by THAT engine's published block (does it
/// trade the bracket's symbol, and can its own lane hold a stop-loss), because the adapter places
/// every order on its engine's instrument, whatever the frame names.
fn bracket_book_refusal(venue: &str, route_keys: &[AccountRef]) -> Option<RefusalTradehubDoor> {
    if route_keys.is_empty() {
        return Some(bracket_roster_unknown(venue));
    }
    let typed = vike_model::Venue::from_word(venue);
    let of_venue: Vec<AccountRef> =
        route_keys.iter().copied().filter(|k| typed == Some(k.venue)).collect();
    match of_venue.as_slice() {
        [] => None,
        [only] if only.is_default() => None,
        _ => {
            let mut held: Vec<String> = of_venue.iter().map(|k| k.label.to_string()).collect();
            held.sort_unstable();
            Some(RefusalTradehubDoor::BracketAccountNotNamed {
                venue: venue.to_string(),
                held: held.join(", "),
            })
        }
    }
}

/// The EMPTY-roster refusal of a bracket, named or not: the core has not published, and what a bracket
/// needs is a POSITIVE claim an empty roster cannot back (the account it names runs, or the venue's one
/// account is the default one). See [`bracket_book_refusal`] for why this verb alone refuses on an empty
/// roster.
fn bracket_roster_unknown(venue: &str) -> RefusalTradehubDoor {
    RefusalTradehubDoor::BracketAccountsNotPublished { venue: venue.to_string() }
}

/// A bracket's VALUES, refused before the `Ack` — [`bracket_refusal`]'s first half, and the one
/// [`super::control::lowering::lower_command`] repeats for a caller that lowers a frame without that gate.
///
/// ⚠ **Nothing here reads the venue's lane or the symbol.** That question is about the ENGINE the
/// bracket reaches, not about the frame, and this function holds no roster: it is
/// [`bracket_engine_refusal`]'s, which reads the engine's published block. (It lived here once,
/// read off the frame's symbol, and admitted a `.P` bracket that a spot-mounted engine then signed
/// on the spot lane — that function's doc carries the scenario.)
///
/// # Why the node checks what a client already should
///
/// The core HOLDS a bracket's two exits and first examines them at RELEASE, when the entry has
/// filled, and a covered reduce bypasses the risk gate's price collar and floors by design. So an
/// exit the venue cannot accept fails AFTER the position is open, and the operator holds it without
/// the protection they asked for. A plain `Submit` carrying the same value fails with no position,
/// so without this check a bracket would have a failure mode its three legs sent one by one do not.
/// A client may validate first — the desktop's ticket plans a bracket through
/// `OrderEntryDispatchPlanner::admit_bracket` (`crates/vike-order-entry/src/dispatch/planner.rs`) — but this edge
/// is the one every client meets, whatever it checked.
///
/// # What is refused, each naming the field
///
/// * `side` not exactly `1` or `-1`. The adapters read anything `<= 0` as a SELL, and
///   `vike_model::build_bracket` gives the exits `-side`, so a `0` would make all three legs sells.
/// * `qty`, a priced `entry_price`, `stop_loss` or `take_profit` that is not finite and above zero.
///   This check is the ONLY one at this edge that catches a NaN: [`super::control::ControlLimits`]' notional cap
///   runs BEFORE it in [`super::control::accept_command`] and cannot see one (`NaN > max` is false). For `qty` it
///   is the only guard this edge has. For a PRICE it also runs before the ordering checks below, and
///   there the order buys the field's NAME rather than the refusal: a NaN price makes every
///   ordering comparison false, so it would still be refused — but as an "inverted" bracket, which
///   sends an operator looking at the wrong field.
/// * An INVERTED bracket. With a priced entry a buy needs `stop_loss < entry_price < take_profit`
///   and a sell `take_profit < entry_price < stop_loss`, strictly. With a MARKET entry
///   (`entry_price: None`) there is no price to order the exits around, but their order against
///   EACH OTHER is still checkable with no false positive: a buy needs `stop_loss < take_profit`, a
///   sell `take_profit < stop_loss`.
///
/// # ⚠ DECLARED RESIDUAL: the inversion check compares against the LIMIT price, not the fill
///
/// This edge holds no book, so it cannot know where a limit entry will FILL. A MARKETABLE limit —
/// a buy limit at 200 with the market at 100 — fills near 100, and its stop-loss at 150 passes the
/// check above yet sits ABOVE the fill when it is released. A stop that would trigger immediately
/// is refused by some venues outright (Binance perp answers `-2021` to such a `STOP_MARKET`), which
/// leaves the position unprotected. Nothing here can see that; the same is true of a market entry's
/// exits against wherever the market happens to be. Passing this check is therefore a statement
/// about the frame, never a promise that both exits will rest.
/// **An order whose side is neither buy nor sell is refused by name, in the preview and on the send.** A raw
/// frame reaches this door with any integer: it used to preview as accepted, take an `Ack`, and be denied after it
/// by `vike_execution`'s `RiskGate` as `invalid-side`, a word only the node's recent events showed. That denial stays,
/// for what comes through no door; [`check_bracket`] is the bracket's own twin of this check.
pub fn submit_side_refusal(cmd: &CommandWire) -> Option<HubRefusal> {
    let CommandWire::Submit(req) = cmd else { return None };
    (req.side != 1 && req.side != -1)
        .then(|| HubRefusal::from(RefusalTradehubDoor::SubmitSide { side: req.side }))
}

pub(super) fn check_bracket(b: &OrderBracketWire) -> Result<(), HubRefusal> {
    if b.side != 1 && b.side != -1 {
        return Err(RefusalTradehubDoor::BracketSide { side: b.side }.into());
    }
    let positive = |field: &'static str, value: f64| {
        if value.is_finite() && value > 0.0 {
            Ok(())
        } else {
            Err(HubRefusal::from(RefusalTradehubDoor::BracketNotPositive { field, value }))
        }
    };
    positive("qty", b.qty)?;
    // A priced entry's own sentence says that null is a market entry.
    if let Some(entry) = b.entry_price
        && positive("entry_price", entry).is_err()
    {
        return Err(RefusalTradehubDoor::BracketEntryNotPositive { value: entry }.into());
    }
    positive("stop_loss", b.stop_loss)?;
    positive("take_profit", b.take_profit)?;
    let (stop_loss, take_profit) = (b.stop_loss, b.take_profit);
    let dir = if b.side == 1 { "long" } else { "short" };
    match b.entry_price {
        Some(entry) => {
            let ordered = if b.side == 1 {
                stop_loss < entry && entry < take_profit
            } else {
                take_profit < entry && entry < stop_loss
            };
            if !ordered {
                let rule = if b.side == 1 {
                    "stop_loss < entry_price < take_profit"
                } else {
                    "take_profit < entry_price < stop_loss"
                };
                return Err(RefusalTradehubDoor::BracketInverted {
                    dir,
                    rule,
                    stop_loss,
                    entry,
                    take_profit,
                }
                .into());
            }
        }
        None => {
            let ordered =
                if b.side == 1 { stop_loss < take_profit } else { take_profit < stop_loss };
            if !ordered {
                let rule =
                    if b.side == 1 { "stop_loss < take_profit" } else { "take_profit < stop_loss" };
                return Err(RefusalTradehubDoor::BracketInvertedMarketEntry {
                    dir,
                    rule,
                    stop_loss,
                    take_profit,
                }
                .into());
            }
        }
    }
    Ok(())
}

/// **THE bracket verdict past the account gate** — `Some(reason)` when this node refuses the
/// bracket, `None` for an admissible one and for every other verb: its VALUES ([`check_bracket`]),
/// then what the ONE engine it reaches can hold ([`bracket_engine_refusal`]), in that order.
///
/// ⚠ **One call, two places, and that is the point.** [`super::control::accept_command`] makes it at its step 1d,
/// and the `Request::Preview` arm (`super::preview::preview_verdict`) makes it after
/// [`account_refusal`]. A Preview and a Command therefore cannot answer one frame differently,
/// because there is no second composition of these checks to drift from the first.
///
/// `blocks` is the node's published engine blocks
/// ([`crate::publish::PublisherHandle::engine_blocks`]); see [`bracket_engine_refusal`] for what
/// an empty one means.
pub(crate) fn bracket_refusal(
    cmd: &CommandWire,
    blocks: &[vike_execution::VenueBlock],
) -> Option<HubRefusal> {
    let CommandWire::Bracket(b) = cmd else { return None };
    check_bracket(b).err().or_else(|| bracket_engine_refusal(b, blocks))
}

/// The model's `vike_model::OrderCombo` for a wire combo, or the refusal naming the field: a malformed account, a venue
/// word this build does not know (`lower_venue`), and
/// every shape `OrderCombo::validate` refuses in its own words (fewer than two legs, a zero ratio, an empty leg symbol, a
/// side other than ±1, a size that is not a finite number above zero, a non-finite net, a net beside leg limits, a leg
/// with no limit while another has one, a non-finite leg limit); a lifetime that is no word, or one the combo's order
/// cannot carry (`vike_model::lifetime_refusal` on the `limit` or `market` it lowers to: a `gtd` names no expiry on
/// this wire, a lifetime other than `gtc` needs a priced combo); a post-only one, priced or not (no book models a
/// maker-only combo, the client doors' words); and a combo that names no order client id of its own
/// (a remote submit's rule: a retry under the same id is then refused whole, `order_client_id_reuse_refusal`). PURE: it holds no
/// roster. Which lifetimes a book or a venue takes is theirs to say. Its id is parsed into `sessions` (the lowering's).
pub(super) fn model_combo(
    c: OrderComboWire,
    sessions: &OrderSessions,
) -> Result<vike_model::OrderCombo, HubRefusal> {
    let account = c
        .account
        .as_deref()
        .map(vike_model::accounts::account_keys::parse_wire_account)
        .transpose()
        .map_err(|e| HubRefusal::from(RefusalTradehubDoor::ComboAccount { why: e.to_string() }))?;
    let time_in_force = c
        .time_in_force
        .as_deref()
        .map(vike_model::TimeInForce::parse)
        .transpose()
        .map_err(|e| {
            HubRefusal::from(RefusalTradehubDoor::ComboTimeInForce { why: e.to_string() })
        })?
        .unwrap_or_default();
    let order_client_id = c
        .order_client_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| sessions.parse(id));
    let spec = vike_model::OrderCombo {
        venue: super::control::lowering::lower_venue("combo", &c.venue)?,
        side: c.side,
        qty: c.qty,
        legs: c.legs,
        net_limit: c.net_limit,
        time_in_force,
        account,
        order_client_id,
    };
    // Every `ComboError` already opens with the word `combo`.
    spec.validate()
        .map_err(|e| HubRefusal::from(RefusalTradehubDoor::ComboInvalid { why: e.to_string() }))?;
    // The client doors' rule (`vike_client::verbs::combo_of`), held here for a raw wire client: priced or not.
    if time_in_force == vike_model::TimeInForce::PostOnly {
        return Err(RefusalTradehubDoor::ComboPostOnly.into());
    }
    let priced = spec.net_limit.is_some() || spec.legs.iter().any(|leg| leg.limit.is_some());
    let kind = if priced { vike_model::OrderType::Limit } else { vike_model::OrderType::Market };
    if let Some(why) =
        vike_model::lifetime_refusal(&kind, time_in_force, None, None, vike_model::now_ms())
    {
        return Err(RefusalTradehubDoor::ComboTimeInForce { why: why.to_string() }.into());
    }
    if spec.order_client_id.is_none() {
        return Err(RefusalTradehubDoor::ComboOrderClientIdMissing.into());
    }
    Ok(spec)
}

/// **THE combo verdict past the account gate**: its values ([`model_combo`]), `None` for an admissible combo and for
/// every other verb. ONE call for the command and the Preview, so they cannot answer one frame differently.
///
/// ⚠ It reads no engine block, unlike [`bracket_refusal`]: a combo's legs are instruments the core admits into the
/// engine itself (`vike_core`'s `lower_combo`), so "does the engine trade it" has no answer here, and whether the
/// venue takes a combo (only deribit's row does) or a limit per leg (only a paper book fills one) is the core's
/// terminal reject by name after the mint, so the operator reads it on the order.
pub(crate) fn combo_refusal(cmd: &CommandWire) -> Option<HubRefusal> {
    let CommandWire::Combo(c) = cmd else { return None };
    model_combo(c.clone(), &OrderSessions::new()).err()
}

/// [`bracket_refusal`]'s ENGINE half: whether the ONE engine a bracket reaches can hold it, judged
/// from that engine's PUBLISHED block, never from the frame.
///
/// # Why the engine and not the frame
///
/// A venue adapter takes its instrument from its ENGINE, not from the order. Binance's exec picks
/// its spot or perp loop ONCE, from the symbol the engine was mounted on
/// (`crates/bridges/binance/src/execution/mod.rs`'s `run`), and then signs every order on that symbol
/// (`crates/bridges/binance/src/execution/rest/spot.rs`'s `VenueRestBinanceSpot::build_order_params`); okx's client is
/// bound to one SWAP instrument the same way. Nothing downstream refuses an order naming a symbol
/// its engine was not mounted on — it is placed on the engine's instrument. So a check that read
/// the lane off the FRAME's symbol admitted `BTCUSDT.P` against a spot-mounted binance engine and
/// signed all three legs on binance SPOT: the entry filled, the stop-loss leg was rejected at
/// release, and the position was left with its take-profit only — the failure the check exists to
/// stop, reached by following the old refusal's own advice to "use `BTCUSDT.P`".
///
/// # What is refused, each naming what the engine trades
///
/// * **No engine to judge.** [`account_refusal`]'s bracket arm admitted the bracket only when its
///   venue's one route key is the default account's (or, naming an account, that account's key is on the
///   roster), so the engine is the block keyed by the venue and the account. A
///   caller that hands this an empty or a stale roster, or a block that names no symbol (an engine
///   that did not say), gets a REFUSAL rather than a bracket nobody checked: like the account
///   gate's empty-roster arm, admitting one is a positive claim this function cannot back. On
///   [`super::control::accept_command`]'s path the account gate has already refused both shapes in its own words.
/// * ⚠ **An engine on the SPOT lane of binance or aster** (`vike_catalog::engine_lane_holds_stop`
///   answers `false`), WHATEVER symbol the frame names. Their `vike_venues::capabilities_for` rows list
///   `stop` as the spot+perp UNION, while the spot order builder sends `type=STOP` with no stop
///   price, so the core preflight passes the stop-loss leg and the venue rejects it at release. The
///   lane is read off the ENGINE's mounted symbol — `vike_execution::VenueBlock::symbol`, the one the
///   adapter routes on — so `.p` in lower case is the SPOT lane, exactly as the adapter reads it.
///   No perp symbol is suggested: an engine mounted on the spot lane places nothing on the perp
///   lane, so the only fix is a perp engine. Refused here rather than fixed in the caps table, whose
///   per-lane row is the capability playbook's STEP 1 and not this cut; a paper mount fills stops on
///   either lane and cannot show the defect. ⚠ The rule lives in `vike-catalog` since the Trade
///   window needed it too (its final review, slice B, I-1): ONE predicate below both sides, so the
///   desktop's dispatcher and ticket refuse and explain the same bracket before the click, and the
///   two cannot disagree about a lane; its pin to the commission table's dual-lane set
///   (`vike_venues::commission_schedule_for_row`) moved there with it.
/// * **A symbol the engine does not trade** (`vike_execution::VenueBlock::trades`, the projection the
///   node publishes as `VenueBlockWire::symbols`) — the node-side twin of the desktop's
///   `vike_order_entry::dispatch::tradable`. The refusal names the engine's own symbols, and that is the only
///   place a perp `BASE.P` is ever suggested: when the engine trades it.
///
/// So TP/SL works on the engine the bracket names (the default account's when it names none, and then
/// only on a venue the node runs exactly ONE engine for), for a symbol that engine trades, and on binance
/// and aster only when that engine is a perp: a lane twin's `.P` engine is one, the spot engine is not.
pub(super) fn bracket_engine_refusal(
    b: &OrderBracketWire,
    blocks: &[vike_execution::VenueBlock],
) -> Option<HubRefusal> {
    let venue = b.venue.as_str();
    // THE ENGINE THE BRACKET NAMES: the venue and the label, the key the core resolves by, so the venue's
    // default account when it names none (or names `DEFAULT`) and `venue#LABEL` otherwise. A label that does
    // not parse is `lower_command`'s refusal, said here in its words so a Preview agrees.
    let label =
        match b.account.as_deref().map(vike_model::accounts::account_keys::parse_wire_account) {
            None => vike_model::accounts::account_keys::AccountLabel::Default,
            Some(Ok(label)) => label,
            Some(Err(e)) => {
                return Some(RefusalTradehubDoor::BracketAccount { why: e.to_string() }.into());
            }
        };
    let key = account_of(venue, label);
    let Some(engine) = blocks.iter().find(|v| Some(v.route_key) == key && !v.symbol.is_empty())
    else {
        return Some(
            RefusalTradehubDoor::BracketEngineUnknown {
                // The word the bracket names, for the sentence (a venue no build knows has no key).
                key: vike_model::accounts::account_keys::route_key_of(venue, &label),
                venue: venue.to_string(),
                label: label.to_string(),
            }
            .into(),
        );
    };
    let key = engine.route_key;
    let trades = std::iter::once(&engine.symbol)
        .chain(engine.extra_symbols.iter())
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if !vike_catalog::engine_lane_holds_stop(venue, &engine.symbol) {
        return Some(
            RefusalTradehubDoor::BracketSpotLane {
                key,
                trades,
                venue: venue.to_string(),
                perp_suffix: vike_venues::PERP_SUFFIX,
            }
            .into(),
        );
    }
    if !engine.trades(&b.symbol) {
        return Some(
            RefusalTradehubDoor::BracketSymbolNotTraded { key, trades, symbol: b.symbol.clone() }
                .into(),
        );
    }
    None
}
