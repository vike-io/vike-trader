//! **The one-shot WRITE engine** — everywhere `vike-trader trade order submit/cancel/modify/
//! mass-cancel` and `vike-trader trade position flatten/close-all` actually reach a node (task 7 of
//! the trade-CLI-plane). One function, [`execute_write`], is the WHOLE of it: every one of those six
//! verbs parses its own words into a `vike_client::verbs::Verb` (the SAME construction site the
//! REPL and the `vike-mcp`'s write tools already share — see that module's doc for why a second one is
//! exactly the drift it was built to end) and hands it here.
//!
//! # Reused, not re-implemented
//!
//! This module invents no second preview, no second confirm prompt and no second send loop:
//! - the preview line is [`crate::cmd::trade`]'s own `describe_command` (private to that module,
//!   reached through `super::` because this file is one of its descendants — the same access
//!   [`crate::cmd::trade::render`] already relies on for `side_word`/`opt_number`);
//! - the guardrail line is [`vike_client::verbs::guardrail_check`], the ONE client-side
//!   check both the REPL and the `mcp` tools already render off, and the one order gate both doors
//!   call before the confirm (`vike_client::order_gate::judge`: the notional cap and the routing rule)
//!   is this surface's too;
//! - the confirm prompt is [`crate::cmd::trade`]'s `confirm_stdin` — the plain blocking stdin read
//!   the one-shot `halt`/`resume` verbs already use, and for the same reason stated there:
//!   `rustyline` has no terminal to own when this binary is piped or run from a unit file;
//! - the order client id mint is [`vike_client::verbs::fill_order_client_id`] (source `C`), run before the preview so
//!   the id shown is the id sent, off the one frame read the guardrail uses too;
//! - the send + outcome fold is new HERE, because nothing else needed to turn a
//!   `vike_tradehub_client::CommandOutcome` into an [`crate::exit::Exit`] rung — the REPL's own
//!   `send_and_report` prints and returns the `halt`/`resume` rungs only (accepted, unknown,
//!   failed), which cannot carry the distinction between "the far side said no"
//!   ([`crate::exit::Exit::Venue`]) and every other not-accepted outcome that this surface's `main`
//!   needs.
//!
//! # Report the TICKET's outcome, never a latch
//!
//! [`vike_tradehub_client::TradehubControlHandle::await_outcome`] is asked about the EXACT ticket the
//! send returned — never `last_error`, which LATCHES on the handle and would report a PREVIOUS
//! command's refusal for a write that the node actually accepted. A one-shot verb's whole answer is
//! its exit code, which makes it MORE exposed to that bug than the REPL ever was, not less.
//!
//! # After the Ack: the look at the node's recent events
//!
//! `accepted` means the node RECEIVED the command; its core applies it afterwards, and a denial or a
//! rejection shows only in the node's recent events. So after an Ack of a `submit`, `cancel`,
//! `mass-cancel` or `close-all`, [`look_for_outcome`] reads those events for up to 2 s and adds one
//! `outcome:` line (human) or `node_event` and `waited_ms` (`--json`). `--no-wait` skips it. The
//! answer is otherwise unchanged and the exit code never depends on it.
//!
//! # How the account reaches the wire — a labelled book reaches THIS module again, and who refuses it
//!
//! ⚠ **This section has said three different things, each measured one layer deeper than the
//! last.** It first described a working pass-through: every write verb's parser puts `book.label`
//! on its [`vike_client::verbs::Verb`], `AccountLabel`'s `Display` is the wire spelling
//! `vike_model::accounts::account_keys::parse_wire_account` reads back, and the client's capability gate
//! (`vike_tradehub_client::tradehub_control`'s `required_feature`, with `names_an_account` in its `capability` child) refuses what a
//! node cannot route. True of the wire and of the advertised capability, and false of the node,
//! whose `lower_command` then built a `vike_model::OrderRequest` with no `account` field and dropped
//! the label on all four order-carrying commands. It was then corrected to say a labelled book never
//! reaches this module, because each of the four write parsers called
//! `crate::cmd::trade::selector`'s `refuse_an_unroutable_account` on it first.
//!
//! **That refusal is DELETED** — stage 5 of
//! `docs/superpowers/specs/2026-09-22-the-order-payload-names-its-account-design.md`, 2026-09-26 —
//! and the first description is the true one again, for reasons that are now measured rather than
//! assumed. A `Verb` reaching [`execute_write`] carries `None` (no book, or a BARE venue), the positive
//! `"DEFAULT"` (`<venue>/DEFAULT`), or a real label; this module still touches no `Book` and
//! re-implements no check. What refuses what:
//!
//! - **`submit`** naming an account must pass the client's gate on
//!   `crates/vike-tradehub-client/src/proto.rs`'s `FEATURE_ACCOUNT_SCOPED_SUBMIT`. A node that
//!   advertises it ROUTES the order to the engine its account names, and refuses an account it does
//!   not hold at its edge before the Ack (`crates/vike-tradehub/src/server/refusal.rs`'s
//!   `account_refusal`), which folds onto [`crate::exit::Exit::Venue`] below. A node that does not
//!   is refused client-side, nothing sent — [`crate::exit::Exit::Refused`].
//!
//!   ⚠ **This bullet first named `FEATURE_ACCOUNT_ROUTING` as the gate, and the stage-5 deletion
//!   was verified against the merged tree's OWN node alone.** A review then measured the release
//!   tags: every `vike-tradehub` from `v0.1.27` through `v0.1.32` advertises `account-routing`
//!   while discarding the account, so against those six releases the deletion had left a labelled
//!   submit with no refusal anywhere — the CLI printed `accepted by the node` over an order the
//!   node had routed by venue alone. The client gate now demands the new string instead;
//!   `crates/vike-trader/tests/shipped_cli/trade_plane_cli/writes.rs`'s
//!   `a_labelled_submit_to_a_released_node_that_drops_the_account_is_refused_client_side` pins it
//!   over the shipped binary. One consequence is deliberate: EVERY one-shot submit to a node
//!   released before the string existed — `v0.1.33` and `v0.1.34` included, which DO route the
//!   account — is refused client-side until that node is upgraded. That is the permitted direction,
//!   and the only one open to a client facing two releases it cannot tell apart by any string.
//!
//!   ⚠ **One window is inherited rather than closed, and inside it this surface PRINTS SUCCESS.**
//!   The edge gate treats an EMPTY engine roster (a core that has not published yet) as unknown, so
//!   there an unheld account is Acked and then refused by the core out of band: the CLI prints
//!   `accepted by the node` and exits `0` for an order that was never placed. On a feed-less node
//!   the roster fills on the first command that reaches the core, so the window can stay open
//!   indefinitely. The order-payload design's §5 names the closure — seed the roster from the
//!   mount's own engine list — as a separate change on the node; before stage 5 this surface
//!   refused every labelled submit locally and so never entered the window, at the cost of never
//!   reaching a held labelled account either.
//! - **`mass-cancel` / `flatten` / `close-all`** naming an account are refused by
//!   `crates/vike-tradehub-client/src/tradehub_control.rs`'s `required_feature` BEFORE anything is
//!   enqueued: it answers `FEATURE_ACCOUNT_SCOPED_REDUCE` for them, and a node advertises that only
//!   once it can confine the verb to that one account. That is
//!   [`ControlRejected::UnsupportedByHub`], folded onto [`crate::exit::Exit::Refused`] below.
//!
//! - **A BARE venue sends no account, and the owner ruled what it may reach** (2026-11-07, decision 0254: "we
//!   must close orders and send new orders only for a specified account or a unique account label"). The node's
//!   door takes it only where the venue has ONE account, and otherwise refuses it before the Ack, naming the
//!   books (`crates/vike-tradehub/src/server/refusal.rs`'s `one_account_addressed`), which folds onto
//!   [`crate::exit::Exit::Venue`]. On a lane twin's venue the account-less frame is what reaches both lanes of the
//!   one account, so a bare `close-all binance` closes the perpetual too and `binance/DEFAULT` does not. A
//!   bare reducing verb owes `FEATURE_ONE_ACCOUNT_VENUE`: a node without it would fan it over every account of the
//!   venue, so it is refused client-side, [`crate::exit::Exit::Refused`]. The unscoped `close-all` and
//!   `mass-cancel` name no venue, carry no account and stay the node-wide panic button.
//!
//! `crate::cmd::trade::strategy`'s `mount` is unchanged by all of it: it never goes through
//! [`crate::cmd::trade::selector`]'s `venue/LABEL` grammar (its `--account` is a separate flag, read
//! straight off `vike_model::accounts::account_keys::parse_wire_account`), so its label keeps reaching
//! [`CommandWire::MountStrategy`], and a node's capability refusal of THAT field folds onto
//! [`crate::exit::Exit::Refused`] through the same arm.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use vike_model::orders::client_id::OrderClientIdSource;
use vike_tradehub_client::wire::{CommandWire, CoreSnapshotWire};
use vike_tradehub_client::{
    CommandOutcome, ControlRejected, FrameAge, TradehubControlHandle, UnansweredCommand,
    preview_command,
};

use crate::cmd::args;
use crate::exit::CliError;
use vike_client::first_frame::stale_frame_warning;
use vike_client::hubkeys::{self, HubKeyring};
use vike_client::order_gate::{self, NodeLink};
use vike_client::verbs::{self, Verb};

use super::{NoControl, accepted_tail, confirm_stdin, connect_observe, describe_command};

mod outcome;

use outcome::{Target, look_for_outcome, ring_now};

// The wrapper flags shared by every one-shot WRITE verb — `--node`, `--yes`/`-y`, `--json` and the
// `--reason` rationale — declared ONCE and flattened into each verb's `clap` struct, so
// `crate::cmd::trade::order`, `crate::cmd::trade::position` and `crate::cmd::trade::strategy`
// cannot teach these four spellings eight slightly different ways between them. (`-h`/`--help` is
// `clap`'s.)
//
// Every flag is recognised ANYWHERE among the verb's positionals, in both the `--flag value` and
// the `--flag=value` spelling. `--node`, `--yes` and `--json` given twice are accepted (the last
// wins), as they always were.
//
// ⚠ **`--reason` swallows the rest of the argv, deliberately.** It is declared with
// `allow_hyphen_values` and no value bound, so every element after it — a flag included — is part
// of the rationale, joined with a single space: its documented "runs to end of line" contract,
// approximated the only way an argv walk can. An UNQUOTED multi-word reason was already split by
// the shell before this process saw it, so nothing more can be preserved there (exactly as
// `crate::cmd::trade::split_reason` already accepts for the REPL); a QUOTED `--reason "a  b"`
// survives with its own internal whitespace intact. It must therefore be given LAST, for the same
// reason it must be last at the REPL prompt. `--reason=TEXT` (inline) is ONE element and ends the
// value, so a flag may follow it. ⚠ Every OTHER flag takes exactly the ONE next element as its
// value, verbatim, never reassembled: joining and re-splitting the argv, which an earlier round
// of this reader did, silently collapsed a properly quoted `--params '{"note":"a  b"}'` to
// `"a b"` — the OS hands this process each element's boundaries and whitespace intact, and
// throwing that away cannot be undone.
#[derive(clap::Args, Debug)]
pub(crate) struct WrapperArgs {
    // `--node <host:port>`, else `config.node_addr`. Resolved by `run_verb` AFTER the verb's own rules
    // have run, exactly like `crate::cmd::trade`'s one-shot `halt`/`resume` — a bad book or a bad qty
    // should be reported before a missing node, not after.
    #[arg(
        long,
        value_name = "HOST:PORT",
        overrides_with = "node",
        help = "the node's control address [default: config.node_addr]"
    )]
    pub(crate) node: Option<String>,
    #[arg(
        short = 'y',
        long,
        overrides_with = "yes",
        help = "skip the confirm? [y/N] prompt (see the warning in `trade halt --help`)"
    )]
    pub(crate) yes: bool,
    #[arg(
        long,
        overrides_with = "json",
        help = "print the accepted outcome, or an unknown one with its order_client_id (exit 8), as \
                one JSON object on stdout (without --yes, the preview and the confirm prompt go to \
                stderr)"
    )]
    pub(crate) json: bool,
    // Read by the verbs that look at the node's recent events after the acknowledgement (`submit`,
    // `cancel`, `mass-cancel`, `close-all`); the others accept it and have nothing to skip.
    #[arg(
        long,
        overrides_with = "no_wait",
        help = "do not look for the node's event after the acknowledgement (submit, cancel, \
                mass-cancel and close-all look for up to 2 s)"
    )]
    pub(crate) no_wait: bool,
    #[arg(
        long,
        value_name = "TEXT",
        num_args = 0..,
        allow_hyphen_values = true,
        help = "operator rationale, recorded in the node's audit trail; MUST be last — \
                everything after it, to end of line, is taken verbatim"
    )]
    reason: Vec<String>,
}

impl WrapperArgs {
    /// The `--reason` rationale: the elements after the flag joined with a single space, then the
    /// SAME canonicalization `crate::cmd::trade::split_reason` applies for the REPL (strip one
    /// optional layer of surrounding quotes, trim, treat blank as no rationale), so the two
    /// surfaces cannot come to disagree about what counts as an empty `--reason`.
    pub(crate) fn reason(&self) -> Option<String> {
        let joined_tail = self.reason.join(" ");
        let canonical = args::unquote(joined_tail.trim()).trim();
        if canonical.is_empty() { None } else { Some(canonical.to_string()) }
    }
}

/// Every flag the verb struct `C` defines (its own and the shared wrapper flags), long and short, read
/// off the `clap` definition so a flag added to the struct is covered without a second list. The
/// `--reason` flag is left out: a `--reason` inside the text is only more text.
pub(crate) fn flags_of<C: clap::Args>() -> Vec<String> {
    C::augment_args(clap::Command::new("verb"))
        .get_arguments()
        .filter(|arg| arg.get_id().as_str() != "reason")
        .flat_map(|arg| {
            let long = arg.get_long().map(|l| format!("--{l}"));
            long.into_iter().chain(arg.get_short().map(|s| format!("-{s}")))
        })
        .collect()
}

/// Refuse a `--reason` text that holds a flag of `C` as a whole word, or in its `--flag=value`
/// spelling. `--reason` takes everything after it, so such a flag never reaches the command: a dropped
/// `--reduce-only` would OPEN risk, a dropped `--price` changes only the qty, and a dropped `--params`
/// starts a strategy on defaults nobody chose. `verb` and `what` are this verb's words in the refusal.
/// PURE.
pub(crate) fn refuse_swallowed_flag<C: clap::Args>(
    verb: &str,
    what: &str,
    reason: Option<&str>,
) -> Result<(), CliError> {
    let flags = flags_of::<C>();
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    refuse_flag_in_reason(verb, what, reason, &flags)
}

/// [`refuse_swallowed_flag`] over a written list: the REPL's, whose lines have no wrapper flags.
pub(super) fn refuse_flag_in_reason(
    verb: &str,
    what: &str,
    reason: Option<&str>,
    flags: &[&str],
) -> Result<(), CliError> {
    let swallowed = reason.and_then(|text| {
        text.split_whitespace().find_map(|word| {
            flags.iter().find(|flag| {
                word == **flag
                    || (flag.starts_with("--")
                        && word.strip_prefix(**flag).is_some_and(|r| r.starts_with('=')))
            })
        })
    });
    match swallowed {
        None => Ok(()),
        Some(flag) => Err(CliError::usage(format!(
            "{verb}: `{flag}` appears after --reason, which takes everything after it as the \
             rationale, so it would be ignored and {what} would go out without it. Put `{flag}` \
             BEFORE --reason"
        ))),
    }
}

/// What the preview of a `close-all` or a `mass-cancel` adds when its `--reason` text names
/// the narrowing it does not have, or `None`. PURE.
///
/// `close-all --node H --yes --reason why binance` reads `binance` as rationale, so the command reaches
/// every account of every venue, and `mass-cancel binance --reason why BTCUSDT` cancels every symbol of
/// the book. It is a note and never a refusal: this is the panic button, and an operator who means the
/// widest spelling while explaining a venue's or a symbol's trouble must get it.
pub(super) fn reason_scope_note(cmd: &CommandWire, reason: Option<&str>) -> Option<String> {
    let reason = reason?;
    let named = |looks: fn(&str) -> bool| reason.split_whitespace().find(|word| looks(word));
    let note = |word: &str, effect: &str, fix: &str| {
        format!(
            "⚠ `{word}` is in the --reason text, so it is only rationale: {effect}. To narrow it, put \
             {fix} BEFORE --reason"
        )
    };
    const EVERYWHERE: &str =
        "this command names no book and reaches EVERY account of EVERY venue this node runs";
    match cmd {
        CommandWire::MassCancel { venue: Some(_), symbol: None, .. } => named(names_a_symbol)
            .map(|w| note(w, "this cancels EVERY symbol of the book it names", "the symbol")),
        CommandWire::MassCancel { venue: None, .. } => named(names_a_venue)
            .or_else(|| named(names_a_symbol))
            .map(|w| note(w, EVERYWHERE, "the book")),
        CommandWire::MarketExit { venue: None, .. } => {
            named(names_a_venue).map(|w| note(w, EVERYWHERE, "the book"))
        }
        _ => None,
    }
}

/// Whether a `--reason` word is a venue of the roster, in any case, a book's tail or punctuation on it.
fn names_a_venue(word: &str) -> bool {
    let word = word.split(['/', '#']).next().unwrap_or(word);
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
    vike_model::VENUES.contains(&word.as_str())
}

/// Whether a `--reason` word has the shape of a symbol: upper case with at least one letter
/// (`BTCUSDT.P`, `BTC-USDT-SWAP`, `EUR/USD`, `EUR_USD`), or a Polymarket outcome token id
/// (`vike_catalog::is_outcome_token`).
///
/// shortcut: read by shape, so a mixed-case symbol (hyperliquid's `kPEPE`) goes unnoted and `CPI` is noted;
/// the note is true either way. Upgrade if this preview ever reads the frame, which a panic verb does not wait on.
fn names_a_symbol(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let token = vike_catalog::is_outcome_token(word);
    let upper = word.len() >= 3
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && word.bytes().all(|b| {
            b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_' | b'/')
        });
    token || upper
}

/// The tail every one-shot WRITE verb shares once `clap` has read its argv: report the verb's own
/// rule refusal (`built` is the [`Verb`] its rules resolved, or the refusal), then resolve the node
/// (`--node`, else `config.node_addr`: `super::node_or_refusal`) — in that order, so a bad book or a
/// bad qty is reported before a missing node — and hand the verb to [`run_write`].
///
/// `command` is the calling group's `trade order` / `trade position` / `trade strategy`; together
/// with `verb_word` it is the `vike-trader <command> <verb>:` prefix of every line this prints.
pub(crate) fn run_verb(
    command: &str,
    verb_word: &str,
    built: Result<Verb, CliError>,
    wrap: &WrapperArgs,
    keys: &HubKeyring,
    policy_max_notional: Option<f64>,
    ack_wait: Duration,
) -> ExitCode {
    let verb = match built {
        Ok(v) => v,
        Err(e) => {
            eprintln!("vike-trader {command} {verb_word}: {}", e.message);
            return e.exit.into();
        }
    };
    let node = match super::node_or_refusal(wrap.node.clone(), keys.node_addr()) {
        Ok(node) => node,
        Err(why) => return args::refuse(&format!("vike-trader {command} {verb_word}"), why),
    };
    run_write(command, verb, node, keys, policy_max_notional, ack_wait, wrap, verb_word)
}

/// Everything a one-shot WRITE verb needs beyond the parsed [`Verb`] itself — the connection target,
/// the credential source, the advisory ceiling, and the three flags every one of the six verbs
/// takes the same way. One struct rather than five parameters so a new verb's `run_*` function reads
/// as "parse, then build a `WriteCtx`, then call [`execute_write`]" and cannot forget a field
/// `execute_write` actually needs.
pub(crate) struct WriteContext<'a> {
    /// `host:port` — resolved from `--node` or `config.node_addr` by every caller before this is built.
    pub(crate) node: String,
    /// This box's device key, resolved once by the dispatcher (same object the REPL's `Session` and
    /// `trade order`/`trade position`'s read verbs already borrow).
    pub(crate) keys: &'a HubKeyring,
    /// This machine's `order_value_max` policy ceiling — the same value
    /// `crate::cmd::trade::run` threads into the REPL's own `Session`, passed here instead so a
    /// one-shot invocation (which never builds a `Session`) still renders the identical guardrail
    /// line.
    pub(crate) policy_max_notional: Option<f64>,
    /// How long to wait for the node's verdict on the command once it is sent —
    /// `config.node_ack_wait_ms`, resolved once by the dispatcher and threaded here like
    /// [`WriteContext::policy_max_notional`]. A DEADLINE, not a sleep: `await_outcome` returns the instant
    /// the reply lands. Running out of it is "outcome NOT yet known", never a refusal and never a
    /// cancel.
    pub(crate) ack_wait: Duration,
    /// `--yes`: skip the `confirm? [y/N]` prompt.
    pub(crate) yes: bool,
    /// `--json`: the accepted outcome renders as one JSON object instead of the human lines — the
    /// same "human table vs. flat JSON" split `order ls`/`position ls` already draw. A REFUSAL is
    /// always plain text on stderr regardless of this flag, exactly like every read verb's own error
    /// paths: `--json` governs the SUCCESS payload's shape, not where a diagnostic goes. The one
    /// exception is an OUTCOME UNKNOWN (exit 8): beside its stderr line it prints
    /// `{"outcome":"outcome_unknown","order_client_id":…}`, the id a script reads the book by before a
    /// resend (decision 0303; `""` for a command with no one id, `sent_order_client_id`). The preview and
    /// the `confirm?` prompt of a run without `--yes` go to stderr too, so stdout stays that one object.
    pub(crate) json: bool,
    /// `--no-wait`: skip the look at the node's recent events after the acknowledgement
    /// ([`look_for_outcome`]) — the answer then ends where it always did.
    pub(crate) no_wait: bool,
    /// The optional `--reason` rationale, already split off the line by
    /// [`crate::cmd::trade::split_reason`] before either verb's own grammar saw it.
    pub(crate) reason: Option<String>,
}

/// Build a [`WriteContext`] and hand `verb` to [`execute_write`], folding its result onto the process
/// exit code — the ONE tail every one-shot WRITE verb's `run_*` function shares once its own grammar
/// has resolved a `Verb` and a `--node` (`crate::cmd::trade::order`'s, `position`'s and
/// `strategy`'s alike).
///
/// `command` is the calling group's own `COMMAND` (`trade order` / `trade position` / `trade
/// strategy`) and `verb_word` is the verb; together they are the `vike-trader <command> <verb>:`
/// prefix of the one stderr line a failure prints. They are the ONLY things the three copies of
/// this tail differed in, and the reason it takes `command` as a parameter rather than reading a
/// module-level `COMMAND` each copy had its own of.
pub(crate) fn run_write(
    command: &str,
    verb: Verb,
    node: String,
    keys: &HubKeyring,
    policy_max_notional: Option<f64>,
    ack_wait: Duration,
    wrap: &WrapperArgs,
    verb_word: &str,
) -> ExitCode {
    let ctx = WriteContext {
        node,
        keys,
        policy_max_notional,
        ack_wait,
        yes: wrap.yes,
        json: wrap.json,
        no_wait: wrap.no_wait,
        reason: wrap.reason(),
    };
    match execute_write(verb, &ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vike-trader {command} {verb_word}: {}", e.message);
            e.exit.into()
        }
    }
}

/// Preview, gate, confirm, send, and fold the node's verdict onto an [`crate::exit::CliError`].
///
/// `verb` must be a WRITE verb (every producer here is one of the six one-shot verbs); a read/meta
/// verb has no [`Verb::to_wire_command`] and this function has nothing to send it to.
///
/// The rungs on the way out, and why each is the one it is:
/// - `Ok(())` — the node ACCEPTED the command ([`crate::exit::Exit::Ok`]).
/// - [`crate::exit::Exit::Refused`] — the connected node does not advertise a capability this
///   command needs ([`ControlRejected::UnsupportedByHub`]), or the one order gate refused it
///   (`vike_client::order_gate::judge`: the order's notional is over this box's
///   `policy.order_value_max`, or its venue or account is one the node's frame shows it does not
///   run, or a node that cannot route it): refused CLIENT-side, nothing of the command went on the wire.
/// - [`crate::exit::Exit::Connect`] — the control connection could not be opened at all
///   ([`super::NoControl::Unreachable`]), or it was already closed when this command reached the
///   sender ([`CommandOutcome::NeverSent`], [`ControlRejected::Gone`] — "nothing went to the node" is
///   the same claim a failed connect makes, just discovered one step later), or the queue to the node
///   was full ([`ControlRejected::Busy`]), or the node answered NOT NOW ([`CommandOutcome::NotNow`]:
///   the node is still starting, or its core is busy) — nothing executed, and the same command is
///   taken shortly.
/// - [`crate::exit::Exit::Venue`] — the node or venue ACCEPTED the connection, read the frame, and
///   said no ([`CommandOutcome::Refused`]). The far side spoke; a wrapper should not blindly retry
///   this exact command.
/// - [`crate::exit::Exit::OutcomeUnknown`] — the command was SENT and no verdict came back: the
///   connection died before the reply was read ([`CommandOutcome::Disconnected`]) or the node has
///   not answered within [`WriteContext::ack_wait`] (`None`). It may have executed, so a script
///   reads the book before resending; never [`crate::exit::Exit::Venue`] (the far side did not
///   speak) and never [`crate::exit::Exit::Failed`] (a re-run there may be a second order). It was
///   `Failed` until the error-handling plan's Q9 (the owner, 2026-11-23).
/// - [`crate::exit::Exit::Failed`] — everything else: no device key on this box, the node
///   refused the control SCOPE at connect time ([`super::NoControl::Refused`]) or answered in a way
///   this build cannot use ([`super::NoControl::Incompatible`]: an older node, a version skew) — "a
///   configuration fact about a reachable node, not a socket to retry", in the same words
///   `crate::cmd::trade::run_set_mode_once` states it), or the confirm prompt was declined. None of
///   these may be reported as the sharper [`crate::exit::Exit::Refused`] or
///   [`crate::exit::Exit::Venue`] — this is the SAME classification `crate::cmd::trade`'s one-shot
///   `halt`/`resume` already use for the identical pre-send failures, kept deliberately consistent
///   rather than drifting a second ladder for one surface.
pub(crate) fn execute_write(verb: Verb, ctx: &WriteContext<'_>) -> Result<(), CliError> {
    let Some((key, origin)) = ctx.keys.control() else {
        return Err(CliError::failed(NoControl::NoKey.refusal_line()));
    };
    let control = match TradehubControlHandle::connect_with_reply_timeout(
        vike_client::resolved::hub_dial(&ctx.node, ctx.keys.hub_proxy()),
        key,
        ctx.keys.patience().control_reply,
    ) {
        Ok(h) => h,
        Err(e) => {
            // A node that ANSWERED is a configuration fact about a reachable node, not a socket to
            // retry — the same rule `run_set_mode_once` states for `halt`/`resume`.
            let cause = NoControl::from_connect_error(&e);
            return Err(CliError { exit: cause.exit(), message: cause.refusal_line() });
        }
    };
    if !ctx.json {
        println!("connected: CONTROL (write) to {} [key from the {}]", ctx.node, origin.label());
    }

    let cmd = verb
        .to_wire_command()
        .expect("execute_write is called with a WRITE verb, which always resolves a command");
    // MINT before anything prints: the id the operator (or a script parsing --json) is shown must
    // be the id that goes on the wire. Verbs with no id to fill pass through unchanged. The frame
    // gives the id the shape and account code of the block the order reaches, and its intent; read
    // once, for the mint and the guardrail both.
    let (frame, age) = match frame_read(&cmd, ctx) {
        Ok((frame, age)) => (Ok(frame), age),
        Err(why) => (Err(why), None),
    };
    let cmd = verbs::fill_order_client_id(
        cmd,
        &mut verbs::order_client_id_minter(OrderClientIdSource::Cli),
        frame.as_deref().ok(),
        |c| control.takes(c),
    );

    // `--json` keeps stdout one JSON document, so what is read before the answer goes to stderr there: a `y`
    // must not confirm something unseen. `--json --yes` waits for no reader, so it prints no preview; only the note
    // a panic verb owes is printed, and an order over the notional cap is still refused below.
    let say = |line: String| {
        if ctx.json {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    };
    // THE ONE ORDER GATE, the REPL's and the MCP's: refused in every mode, `--json --yes` included (a ceiling is not
    // a preview line), on the refused rung, before the preview and before a second connection is opened.
    let capabilities = verbs::guardrail_capabilities(ctx.policy_max_notional);
    let frame_or_why = frame.as_deref().map_err(String::as_str);
    let (guard, _) = order_gate::judge(&cmd, capabilities, frame_or_why, NodeLink::of(&control))
        .map_err(|refusal| CliError::refused(super::write::gate_refusal_line(&refusal)))?;
    if !ctx.json || !ctx.yes {
        say(format!("preview: {}", describe_command(&cmd)));
        say(format!("  {}", guard.line()));
        // The frame the gate just judged on, when it is old: the REPL's line and the MCP preview's `frame_stale`.
        if let Some(w) = age.and_then(stale_frame_warning) {
            say(format!("  ⚠ {w}"));
        }
        if let Some(w) = verbs::order_client_id_charset_warning(&cmd) {
            say(format!("  {w}"));
        }
        if let Some(why) = &ctx.reason {
            say(format!("  reason (recorded in the node's audit trail): {why}"));
        }
        // What the NODE says of the order, ahead of the question it answers: that it would refuse it, in the door's own
        // words beside this box's estimate, or what it will go out as. `--yes` asks no question, and the node's answer to
        // the send carries the same sentence. A preview that fails says nothing here: the node judges the order at the
        // send either way. Only a verb that states a size asks, so `close-all`, `flatten` and `cancel` wait on no
        // second connection.
        if !ctx.yes
            && verbs::states_a_size(&cmd)
            && let Ok((_, refused, notes)) = preview_command(
                vike_client::resolved::hub_dial(&ctx.node, ctx.keys.hub_proxy()),
                key,
                &cmd,
            )
        {
            if let Some(why) = refused {
                say(format!("  the node would refuse this: {}", why.rendered()));
            }
            for note in &notes {
                say(format!("  note: {note}"));
            }
        }
    }
    if let Some(note) = reason_scope_note(&cmd, ctx.reason.as_deref()) {
        say(format!("  {note}"));
    }

    if !ctx.yes && !confirm_stdin(ctx.json) {
        return Err(CliError::failed("aborted — nothing was sent".to_string()));
    }

    send_and_classify(&control, cmd, ctx, frame.as_deref().ok())
}

/// How long a `--json --yes` write waits for the frame it mints from. That path read no frame before the v2 mint
/// needed one, so a node that does not answer the observe handshake may cost it this, never the handshake's own 10 s
/// deadline; past it the id takes the full shape and account `00`, which every venue still takes.
const MINT_FRAME_WAIT: Duration = Duration::from_secs(1);

/// One short read of the node's frame for `cmd`'s mint and the order gate, or why there is none. A failed read is the
/// guardrail line's to say: an order this box cannot price is not held to its notional cap, and a venue a frame
/// could not show is refused only by a node that does not route by venue (`vike_client::order_gate`'s rule 4); the
/// mint then takes the full shape and account `00`. ⚠ Only a verb that names a venue or states a size reads
/// (`vike_client::order_gate::reads_the_frame`), so `cancel` and the venue-less `close-all` do not wait on a second
/// connection. `--json --yes` prints no guardrail, so there the read is the mint's and the gate's: it is bounded by
/// [`MINT_FRAME_WAIT`], and a read that fails or runs out says so in one stderr line. The frame comes with its age.
fn frame_read(cmd: &CommandWire, ctx: &WriteContext<'_>) -> Result<NodeFrame, String> {
    if !order_gate::reads_the_frame(cmd) {
        return Err("this verb names no venue and states no size".to_string());
    }
    if ctx.keys.observe().is_none() {
        return Err(format!("no {} for the node's frame", hubkeys::DEVICE_KEY_WORDS));
    }
    let stall = ctx.keys.patience().observe_stall;
    if !(ctx.json && ctx.yes) {
        return read_node_frame(&ctx.node, ctx.keys, stall);
    }
    // On a thread of its own, so the wait can be given up on: the copy of the keyring and the half-open socket
    // live until the handshake's own deadline or this process's exit, whichever is first.
    let (tx, rx) = std::sync::mpsc::channel();
    let (node, keys) = (ctx.node.clone(), ctx.keys.clone());
    let spawned = std::thread::Builder::new().name("mint-frame".into()).spawn(move || {
        let _ = tx.send(read_node_frame(&node, &keys, stall));
    });
    let frame = match spawned {
        Ok(_) => rx.recv_timeout(MINT_FRAME_WAIT).unwrap_or_else(|_| {
            Err(format!(
                "the node's frame did not arrive within {}",
                verbs::wait_seconds_text(MINT_FRAME_WAIT)
            ))
        }),
        Err(e) => Err(format!("the node's frame could not be read: {e}")),
    };
    if let Err(why) = &frame {
        eprintln!(
            "vike-trader trade: {why}; an order client id minted for this command takes the full shape and account 00"
        );
    }
    frame
}

/// A frame of the node's and how old it was when read (`None`: it carries no stamp).
type NodeFrame = (Arc<CoreSnapshotWire>, Option<FrameAge>);

/// One read of the node's frame over a fresh observe connection, or why there is none.
fn read_node_frame(node: &str, keys: &HubKeyring, stall: Duration) -> Result<NodeFrame, String> {
    let (key, _) = keys.observe().ok_or_else(|| format!("no {}", hubkeys::DEVICE_KEY_WORDS))?;
    connect_observe(&vike_client::resolved::hub_dial(node, keys.hub_proxy()), key, stall)
        .map(|(handle, frame)| (frame, handle.frame_age()))
        .map_err(|e| format!("the node's frame could not be read: {e}"))
}

/// What `trade account halt|reduce|resume` prints once the node acknowledged the command: `sent`, never `accepted`, and
/// where the applied state is read. The Ack is for the command; the state the core applied (it may be a
/// stricter one) is only in its recent events and `trade status`.
const ACCOUNT_STATE_SENT: &str = "sent: the node queued the command; it answers before it applies it, \
     and it may apply a stricter state than you asked (a latch, a node-wide halt, a link-held venue). \
     Check `vike-trader trade status` (halted venues, reducing venues) for the state it applied";

/// What `trade account remove-symbol` prints once the node acknowledged the command: `sent`, never `accepted`. The Ack is for
/// the COMMAND; the engine decides afterwards (it refuses a symbol it still holds a position or an order in, a
/// symbol started on or declared), and its verdict is a note in the node's recent events and a log line.
const UNADMIT_SENT: &str = "sent: the node queued the give-back; it answers before the engine decides. \
     The engine's verdict is a line in the node's recent events (the REPL's `recent`) and in its log \
     (`AdmitSymbol: <symbol> given back by <book>`, or `AdmitSymbol release REFUSED: ...` with the cause); \
     the slot is free once the published account lists the symbol no more";

/// What `trade strategy reset-budget` prints once the node acknowledged the command: `sent`, never `accepted`. The Ack is for
/// the COMMAND; the core decides afterwards (it refuses a mount that still holds a position, a live order or an
/// armed conditional, which the published rows do not all show), and says so, or says the NEW BASE of the loss
/// budget, in the node's recent events and a log line (decision 0239).
const UNLATCH_SENT: &str = "sent: the node queued the un-latch; it answers before the core decides. \
     The core's verdict is a line in the node's recent events (the REPL's `recent`) and in its log: \
     `MOUNT BUDGET UNLATCHED by the operator: ...` with the new loss base, or `MOUNT UNLATCH REFUSED: ...` \
     with the cause (a position or a live order still open); `trade strategy ls` shows whether the mount is latched";

/// What `trade strategy resume` prints once the node acknowledged the command: `sent`, never `accepted`. The core
/// decides afterwards (it refuses a mount it does not run and one that is not stopped) and says so in the node's
/// recent events (decision 0305).
const RESUME_MOUNT_SENT: &str = "sent: the node queued the resume; it answers before the core decides. \
     The core's verdict is a line in the node's recent events (the REPL's `recent`) and in its log: \
     `MOUNT RESUMED: ...`, or `MOUNT RESUME REFUSED: ...` with the cause (no such mount, or not stopped)";

/// What `trade reconcile confirm` prints once the node acknowledged the command: `sent`, never `accepted`. The core
/// folds or refuses afterwards (an id it does not hold folds nothing), and says which in its recent events and log.
const RECONCILE_CONFIRM_SENT: &str = "sent: the node queued the confirm; it answers before the core decides. \
     The core's verdict is a line in the node's recent events (the REPL's `recent`): `RECON confirmed #<id> ...`, \
     or `RECON confirm: unknown alert id <id>` or `RECON confirm #<id> ... REFUSED` with nothing folded. \
     Run `trade reconcile ls` to see what is left";

/// What `trade reconcile cancel` prints once the node acknowledged the command: `sent`, never `accepted`. The core
/// refuses afterwards (an account that is not `demo`, a row of another kind, an id it does not hold).
const RECONCILE_CANCEL_SENT: &str = "sent: the node queued the cancel; it answers before the core decides. \
     The core's verdict is a line in the node's recent events (the REPL's `recent`): `RECON cancel #<id>: cancel SENT ...`, \
     or `RECON cancel #<id>: REFUSED, nothing sent: ...` with the cause. The row clears at the next reconcile \
     pass if the venue cancelled the order";

/// What `trade venue resume` prints once the node acknowledged the command: `sent`, never `accepted`. The core
/// refuses afterwards while a link of the venue is still down (unless `--force`).
const RESUME_VENUE_SENT: &str = "sent: the node queued the resume; it answers before the core decides, and \
     it refuses while a link of the venue is still down (unless --force). The core's verdict is a note in the \
     node's recent events (the REPL's `recent`) and a log line, on the node's box: \
     `bin/vikectl logs | grep 'OPERATOR RESUME'` (system units: `journalctl -u vike-tradehub`)";

/// The line a command prints when the node's Ack is only the receipt, and where its `--json` says the verdict is
/// read, or `None` for a command whose Ack is its answer. The core decides these after the Ack and says so only
/// in its recent events: a clamp or a refusal of an account's state, a give-back, an un-latch (decisions 0205 and
/// 0239), a confirm or a cancel of a held row, a resume of a venue with a link down.
fn sent_answer(cmd: &CommandWire) -> Option<(&'static str, &'static str)> {
    match cmd {
        CommandWire::SetAccountTradingState { .. } => {
            Some((ACCOUNT_STATE_SENT, "vike-trader trade status"))
        }
        CommandWire::UnadmitSymbol { .. } => Some((UNADMIT_SENT, "recent")),
        CommandWire::UnlatchMount { .. } => Some((UNLATCH_SENT, "recent")),
        CommandWire::ResumeMount { .. } => Some((RESUME_MOUNT_SENT, "recent")),
        CommandWire::ReconcileConfirm { .. } => Some((RECONCILE_CONFIRM_SENT, "recent")),
        CommandWire::ReconcileCancel { .. } => Some((RECONCILE_CANCEL_SENT, "recent")),
        CommandWire::ResumeVenue { .. } => Some((RESUME_VENUE_SENT, "recent")),
        _ => None,
    }
}

/// The order client id `cmd` goes out under, the key of the read that settles it when its outcome is unknown and what
/// a retry pins (a bracket's is its group stem, `--order-client-id <stem>`); `""` for a command with no one id of its
/// own (an account-wide verb, an order list, a bracket to a node that takes no stem).
fn sent_order_client_id(cmd: &CommandWire) -> &str {
    match cmd {
        CommandWire::Submit(order) => &order.order_client_id,
        CommandWire::Cancel(order_client_id) | CommandWire::Modify { order_client_id, .. } => {
            order_client_id
        }
        CommandWire::Combo(combo) => combo.order_client_id.as_deref().unwrap_or_default(),
        CommandWire::Bracket(bracket) => bracket.order_client_id.as_deref().unwrap_or_default(),
        _ => "",
    }
}

/// Send one resolved [`CommandWire`] and fold the outcome of ITS OWN ticket onto a [`CliError`] —
/// the classification half of [`execute_write`], split out only so the function above reads as one
/// straight line (connect, preview, confirm, send). `frame` is the frame [`execute_write`] read for the mint and the
/// order gate (`None`: it read none), a submit's baseline.
pub(super) fn send_and_classify(
    control: &TradehubControlHandle,
    cmd: CommandWire,
    ctx: &WriteContext<'_>,
    frame: Option<&CoreSnapshotWire>,
) -> Result<(), CliError> {
    let (json, ack_wait) = (ctx.json, ctx.ack_wait);
    // These verbs say `sent` and where to read the core's verdict, and `accepted` stays for what is accepted.
    let sent = sent_answer(&cmd);
    // An Ack is the command's receipt, not what the core then does with it (see `accepted_tail`).
    let tail = accepted_tail(&cmd, "trade order ls", "trade position ls");
    // What to look for in the node's recent events once the Ack is in; taken from `cmd` before it is sent.
    let mut target = if ctx.no_wait { None } else { Target::of(&cmd) };
    // A bracket's legs carry order client ids nobody knows yet, so the ring is read BEFORE the send and the
    // look takes only what is new (`Target::take_baseline`). A submit's id may already be in the ring (a
    // resend under an id the node refuses as used): its earlier `OrderFilled <id>` is never this answer, so a
    // submit takes the baseline too, from the frame already read (no second dial, no wait past its bound).
    // shortcut: a twin naming the id that lands between that read and the send (a slow confirm) counts as new;
    // read the ring at the send if a resend's old order is seen finishing during its own confirm.
    if let Some(t) = target.as_mut() {
        if matches!(cmd, CommandWire::Submit(_)) {
            if let Some(frame) = frame {
                t.take_baseline(frame);
            }
        } else if t.baseline
            && let Some(frame) = ring_now(ctx)
        {
            t.take_baseline(&frame);
        }
    }
    // An OUTCOME UNKNOWN is settled by a read keyed by the order client id (decision 0303), so `--json` names it
    // there as well as on an Ack; the stderr line and exit 8 stay the error's.
    let sent_id = sent_order_client_id(&cmd).to_string();
    let unknown = |unanswered: UnansweredCommand, read: &str| {
        if json {
            println!(
                "{}",
                serde_json::json!({ "outcome": "outcome_unknown", "order_client_id": sent_id })
            );
        }
        CliError::outcome_unknown(format!("{unanswered} {read}"))
    };
    match control.try_command_with_reason(cmd, ctx.reason.clone()) {
        Ok(ticket) => match control.await_outcome(ticket, ack_wait) {
            Some(CommandOutcome::Accepted { order_client_id, notes }) => {
                if let Some((line, verify)) = sent {
                    if json {
                        let doc = serde_json::json!({ "outcome": "sent", "order_client_id": order_client_id, "verify": verify });
                        println!("{doc}");
                    } else {
                        println!("{line}");
                    }
                    return Ok(());
                }
                if !json {
                    let named = if order_client_id.is_empty() {
                        String::new()
                    } else {
                        format!(" (order client id {order_client_id})")
                    };
                    println!("accepted by the node{named} — {tail}");
                    // What the node says about a command it SENT (a closed market, a flatten of nothing).
                    for note in &notes {
                        println!("  note: {note}");
                    }
                }
                // The look comes AFTER the command was sent and acknowledged, so it can delay
                // nothing but this process's own exit; the receipt line above is already out.
                let look = target.map(|t| look_for_outcome(ctx, t));
                if json {
                    let mut doc = serde_json::json!({ "outcome": "accepted", "order_client_id": order_client_id });
                    if !notes.is_empty() {
                        doc["notes"] = serde_json::json!(notes);
                    }
                    if let Some(look) = &look {
                        look.add_to(&mut doc);
                    }
                    println!("{doc}");
                } else if let Some(look) = &look {
                    println!("{}", look.line());
                    for leg in look.legs() {
                        println!("  leg: {leg}");
                    }
                }
                Ok(())
            }
            // NOT NOW — a node still starting, or its core busy: nothing was executed and the same
            // command is taken shortly, so the retry rung, never Exit::Venue's "do not resend".
            Some(CommandOutcome::NotNow(refusal)) => Err(CliError::connect(refusal.to_string())),
            // THE FAR SIDE SAID NO — Exit::Venue, and the only outcome that gets it.
            Some(CommandOutcome::Refused(refusal)) => {
                Err(CliError::venue(format!("node rejected the command: {refusal}")))
            }
            // Genuinely UNKNOWN: the frame was written but the reply never arrived. Never Venue —
            // that would claim the far side spoke, which is exactly what did not happen here.
            Some(CommandOutcome::Disconnected) => Err(unknown(
                UnansweredCommand::LinkDropped,
                "Reconnect and read `trade order ls`/`trade position ls`.",
            )),
            // The link was ALREADY dead when this reached the sender — nothing went to the node,
            // the same claim a failed connect makes, discovered one step later.
            Some(CommandOutcome::NeverSent) => Err(CliError::connect(format!(
                "{} Reconnect and issue it again.",
                UnansweredCommand::LinkAlreadyClosed
            ))),
            None => Err(unknown(
                UnansweredCommand::NoAnswerWithin(ack_wait),
                "Read `trade order ls`/`trade position ls`.",
            )),
        },
        // A CAPABILITY refusal — CLIENT-side, nothing enqueued and nothing on the wire. This is the
        // gate an old node (or one running with the feature this command needs unadvertised) is
        // caught by; see this module's doc for why the account field never needs a check of its own
        // here.
        //
        // ⚠ Since stage 5 it is also the ONLY refusal a book-scoped `mass-cancel`/`flatten`/
        // `close-all` meets (this module's doc), and that capability is not one a newer node has
        // and an older one lacks — a node advertises it only once it can confine the verb to one
        // account. So this message used to read "(an older vike-tradehub) … Upgrade the node" and
        // no longer may: for THAT case the advice is false, the same false blame this surface's
        // account refusals were corrected for once already. It names both causes instead, and
        // offers no bare-venue remedy for the second — see the module doc for why none is safe.
        //
        // ⚠ And a `submit` reaches it too, now, against every node released before
        // `account-scoped-submit` existed (the module doc's `submit` bullet). For THAT case the
        // "predates" advice is the true one — the string is served by every node built since — so
        // the sentence names it among the first cause rather than beside the reducing verbs.
        Err(rejected @ ControlRejected::UnsupportedByHub) => Err(CliError::refused(format!(
            "{rejected} Either the node predates the command (upgrade it, or send a command it \
             already speaks) — a `submit` naming an account needs `account-scoped-submit`, \
             without which a node may discard the account and route the order by venue alone — \
             or the capability is one a node advertises only once it can honour it: \
             `mass-cancel`/`flatten`/`close-all` naming an account need `account-scoped-reduce`, \
             which a node serves only once it can confine the verb to that one account, and \
             naming a bare venue they need `one-account-venue`, without which a node would reach \
             every account of the venue: name the book there, `<venue>/<LABEL>` or \
             `<venue>/DEFAULT`, which such a node can confine. A `bracket` naming an account \
             needs `bracket-account`, and one pinning its group stem (`--order-client-id`) \
             `bracket-stem`."
        ))),
        // NOT SENT, on the retry rung as a never-sent is: nothing was enqueued for this command.
        Err(rejected @ ControlRejected::Gone) => {
            Err(CliError::connect(format!("{rejected} Reconnect and issue it again.")))
        }
        Err(rejected @ ControlRejected::Busy) => Err(CliError::connect(rejected.to_string())),
    }
}

#[cfg(test)]
mod account_state_text_tests;
#[cfg(test)]
mod reason_scope_note_tests;
#[cfg(test)]
mod sent_answer_tests;
#[cfg(test)]
mod unadmit_text_tests;
#[cfg(test)]
mod unlatch_text_tests;
