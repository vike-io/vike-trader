//! `vike-trader trade order` — the ORDER group's router. `ls` (the working-set read) and, since task 7
//! of the trade-CLI-plane, the four WRITE verbs (`submit` / `cancel` / `modify` / `mass-cancel`) are
//! wired; the node-lifecycle verbs stay elsewhere.
//!
//! # `ls`
//!
//! `vike-trader trade order ls [<account>] [--symbol SYM] --node <host:port> [--json]` — the working
//! order set read off the node's OBSERVE snapshot, optionally narrowed to one book
//! (`crate::cmd::trade::selector`) and/or one symbol, each row naming its account. Human (default):
//! an aligned table whose header survives an empty result. `--json`: the flat array
//! `crate::cmd::trade::render` documents.
//!
//! A book that names an account (`binance/ALT`, `binance/DEFAULT`) narrows to that account's orders.
//! ⚠ A BARE venue (`binance`) lists EVERY account of it, as it always has and as `position ls` does:
//! the rows name theirs, so nothing is mixed unattributed. A WRITE's bare venue is another word: it
//! names no account at all (`selector::addressed`).
//!
//! ⚠ **A book that names an account REFUSES rather than guessing when the frame cannot attribute an
//! order of the venue** (a node that predates `OrderViewWire::account` sends labelled orders without
//! it): `crate::cmd::trade::selector::refuse_an_unaddressable_book`, so an operator never sees a table
//! it did not actually narrow. That needs the frame, so unlike a malformed book it costs a dial.
//!
//! Connects the OBSERVE half only — this is a read — through
//! [`crate::cmd::trade::connect_observe`], the same "connect, subscribe, wait up to
//! `FIRST_FRAME_WAIT` for a frame the node pushed" sequence the REPL's own reads use, so a one-shot
//! group verb and the REPL cannot disagree about how fresh a snapshot has to be before it is
//! trusted. A frame carrying nothing built yet is marked on stderr rather than read as an empty
//! working set (`crate::cmd::trade::pre_fold_line`).
//!
//! # The WRITE verbs, and the risk-direction law that shapes each one
//!
//! An act that ADDS risk names exactly one book; an act that REDUCES risk may name a venue, or
//! nothing (`docs/superpowers/specs/2026-09-13-the-wire-names-an-account-from-the-misroute.md`
//! §4.5). That is why `submit`'s book is REQUIRED while `mass-cancel`'s is OPTIONAL, and it is not a
//! per-verb style choice — it is the same law `crate::cmd::trade::position`'s `flatten`/`close-all`
//! read off the other side of the ledger.
//!
//! - `submit <account> <symbol> <buy|sell> <qty> (@<price>|@market) [--reduce-only] [--order-client-id <id>]
//!   [--type stop|stop-limit|take-profit --trigger <price>] [--type trailing|trailing-limit --trail <price>
//!   [--offset <price>] [--trigger <activation>]] [--type trailing-take-profit --trail <price>
//!   [--offset <price>]] [--type pegged --peg <anchor> [--offset <price>]] [--adjust-at <price> --adjust-to
//!   <target> …] [--all-or-none] [--sweep-to-fill] [--discretion <amount>] --node <host:port> [--yes] [--json]
//!   [--no-wait] [--reason <text>]` — book REQUIRED, mirrors `crate::cmd::trade`'s own REPL grammar
//!   with the book moved to the front. `--type`/`--trigger` (the REPL's `submit` takes the same two,
//!   through the same `trigger_order`) set the wire's `order_type` and `trigger_price`; the rules
//!   are `trigger_order`'s. `--trail`/`--trail-percent`/`--offset` set the wire's `trail`, `trail_percent`
//!   and `limit_offset` (`trail_flags`); `--peg` with `--offset` the wire's `peg` (`peg_flag`); the three
//!   attribute flags its `attributes` (`attributes_flag`), the `--adjust-*` flags its `adjust`
//!   (`adjust_flag`), and `--when-price-on` the release's price venue (`release_flag`).
//! - `bracket <account> <symbol> <buy|sell> <qty> (@<price>|@market) --stop-loss <price> --take-profit
//!   <price> [--order-client-id <stem>] --node <host:port> [--yes] [--json] [--no-wait] [--reason <text>]` —
//!   ONE TP/SL bracket, the `CommandWire::Bracket` the desktop's TP/SL ticket sends, book REQUIRED like
//!   `submit`'s (it opens risk). A verb of its own rather than `submit --stop-loss/--take-profit` because it
//!   is a different wire command whose one id is a group STEM, with no `--reduce-only` and no `--type`:
//!   folding it into `submit` would need refusals for flags that mean nothing together, and a `Verb::Submit`
//!   that is sometimes not one. Where the node offers `bracket-stem` the client mints the STEM
//!   (`vike_client::verbs::fill_order_client_id`) or `--order-client-id` pins it (a retry's, judged by
//!   `vike_client::verbs::bracket_stem_refusal`), the preview prints it as `group=<stem>` and the core derives
//!   the three legs' ids from it, so a retry under the same stem is refused whole by the door; an older node's
//!   core mints them itself. Either way the legs' ids are made AFTER the node's answer, so the answer's
//!   `outcome:` look (`crate::cmd::trade::oneshot`'s `Target::of`) is what prints them, with the core's own
//!   refusal words when a venue cannot hold a leg.
//! - `oco` / `oto` / `ladder` — ONE order list (`CommandWire::OrderList`), book REQUIRED like `submit`'s;
//!   `crate::cmd::trade::order::list`'s module doc has the three grammars.
//! - `combo` — ONE combo (`CommandWire::Combo`), book REQUIRED; `crate::cmd::trade::order::combo`'s module doc has it.
//! - `cancel <order client id> --node … [--yes] [--json] [--reason <text>]` — no book: an order's own
//!   order-client-id already names the engine that owns it, so there is nothing left to address.
//! - `modify <order client id> [--qty Q] [--price P] [--trigger P] --node … […]` — same reasoning as `cancel`.
//! - `mass-cancel [<account>] [<symbol>] --node … […]` — book OPTIONAL: wider is safer for a
//!   risk-REDUCING act, so naming nothing reaches every account of every venue this node runs.
//! - `decode <id> [--node …] [--json]` — a READ, no node needed: what an order client id says, in
//!   words; `crate::cmd::trade::order::decode`'s module doc has it.
//!
//! `clap` reads the argv (the plane's one parser, `crate::cmd::trade`'s `Cli`: [`OrderVerb`] is this
//! group's enum); every one of the four then resolves to a [`vike_client::verbs::Verb`] through its
//! own rules (`submit_verb`/`cancel_verb`/`modify_verb`/`mass_cancel_verb`, all pure — no network)
//! and is executed by [`crate::cmd::trade::oneshot::execute_write`], which previews, gates on
//! `--yes`, sends, and folds the node's verdict onto an exit rung.
//!
//! ⚠ **A LABELLED book REACHES THE WIRE again on `submit`/`mass-cancel`, and this paragraph has now
//! said three different things.** It first read "a book's account reaches the wire directly …
//! these parsers do not re-implement that check" — true of the wire, false of the node, whose
//! `lower_command` built a `vike_model::OrderRequest` with no `account` field and dropped the label,
//! so a labelled book was routed by venue alone, silently. It then said both parsers REFUSE a
//! labelled book, through `crate::cmd::trade::selector`'s `refuse_an_unroutable_account`, called on
//! a `Some` book right after parsing it. Stage 5 of
//! `docs/superpowers/specs/2026-09-22-the-order-payload-names-its-account-design.md` DELETED that
//! function on 2026-09-26, once this branch carried main's node half, and each verb's labelled case
//! is now refused somewhere else rather than nowhere:
//!
//! - `submit` — refused CLIENT-side, before anything is enqueued, unless the node advertises
//!   `crates/vike-tradehub-client/src/proto.rs`'s `FEATURE_ACCOUNT_SCOPED_SUBMIT` (reported as
//!   [`crate::exit::Exit::Refused`]); a node that does reads the account back and routes to the
//!   engine it names, and refuses one it does not hold at its own edge before the Ack
//!   (`crates/vike-tradehub/src/server/refusal.rs`'s `account_refusal`), which this surface reports as
//!   [`crate::exit::Exit::Venue`]. ⚠ This bullet named only the node's edge until a review measured
//!   the release tags: six released nodes advertise the string the client gate then trusted
//!   (`account-routing`) while discarding the account, and against them it was the NODE that routed
//!   a labelled submit by venue alone. [`crate::cmd::trade::oneshot`]'s module doc carries it, and
//!   the empty-roster window in which even a new node Acks an unheld account.
//! - `mass-cancel` naming a book — refused CLIENT-side before anything is enqueued
//!   (`crates/vike-tradehub-client/src/tradehub_control.rs`'s `required_feature`) until a node
//!   advertises `crates/vike-tradehub-client/src/proto.rs`'s `FEATURE_ACCOUNT_SCOPED_REDUCE`,
//!   reported as [`crate::exit::Exit::Refused`]. A BARE venue names NO account: it owes
//!   `FEATURE_ONE_ACCOUNT_VENUE`, and the node's door takes it only where the venue has one account, running or not
//!   (decision 0254, [`crate::cmd::trade::oneshot`]'s module doc).
//!
//! `refuse_an_unaddressable_book` (above, in `crate::cmd::trade::selector`) stays READ-side only
//! and is never called by a write verb.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use vike_tradehub_client::wire::OrderRequestWire;

use crate::cmd::args;
use crate::cmd::trade::oneshot::{self, WrapperArgs};
use crate::cmd::trade::render::{emulated_rows, emulated_table, order_rows, rows_json, rows_table};
use crate::cmd::trade::selector;
use crate::exit::CliError;
use vike_client::hubkeys::HubKeyring;
use vike_client::verbs::{self, Verb};

use super::side_arg;

// The group's verbs that are files of their own: the order lists, one combo, the core-held stops and
// the client-id decoder.
pub(super) mod combo;
pub(super) mod decode;
pub(super) mod list;
pub(super) mod stops;

mod bracket;
pub(super) mod flags;
mod usage;

use bracket::{bracket_prose, bracket_verb};
use flags::{
    AdjustTerms, adjust_flag, attributes_flag, display_flag, lifetime_flags, peg_flag,
    release_flag, submit_rules_usage, trail_flags, trigger_order,
};
use usage::{
    CANCEL_PROSE, MODIFY_PROSE, cancel_usage, mass_cancel_prose, mass_cancel_usage, modify_usage,
    submit_prose, submit_usage,
};

#[cfg(test)]
use vike_tradehub_client::wire::{OrderBracketWire, OrderPegWire, OrderReleaseWire};

const COMMAND: &str = "trade order";

/// The program name a refusal of this group's own rules prints under.
const BIN: &str = "vike-trader trade order";

// The `order` group's verbs. A group needs a verb: a bare `trade order` is refused by `clap`, and
// the roster in that refusal and in `--help` is `clap`'s own — derived from this enum, so it
// cannot name a different set than the parser accepts.
//
// The four WRITE verbs flatten [`WrapperArgs`] (`--node`, `--yes`/`-y`, `--json`, `--reason`,
// recognised anywhere among the verb's own tokens); each resolves to a [`Verb`] through its own
// PURE rules ([`submit_verb`] and its siblings) once `clap` has read the argv.
#[derive(clap::Subcommand, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "one parsed command line per process; boxing buys nothing"
)]
pub(super) enum OrderVerb {
    #[command(about = "list the working order set from the node's latest snapshot")]
    Ls(selector::LsCommand),
    #[command(
        about = "list the reduce-only stops the NODE holds (not the venue): armed, held, re-armed",
        long_about = stops::PROSE
    )]
    Stops(stops::StopsCommand),
    #[command(
        about = "place one order — the book is REQUIRED (an act that adds risk names exactly one)",
        long_about = submit_prose(),
        override_usage = "vike-trader trade order submit <ACCOUNT> <SYMBOL> <buy|sell> <QTY> \
                          <@PRICE|@market> [OPTIONS]"
    )]
    Submit(SubmitCommand),
    #[command(
        about = "place one TP/SL bracket: an entry with a stop-loss and a take-profit",
        long_about = bracket_prose(),
        override_usage = "vike-trader trade order bracket <ACCOUNT> <SYMBOL> <buy|sell> <QTY> \
                          <@PRICE|@market> --stop-loss <PRICE> --take-profit <PRICE> [OPTIONS]"
    )]
    Bracket(BracketCommand),
    #[command(
        about = "place one OCO pair: a limit and a stop, the first to fill cancels the other",
        long_about = list::oco_prose(),
        override_usage = "vike-trader trade order oco <ACCOUNT> <SYMBOL> <buy|sell> <QTY> --limit <PRICE> \
                          --stop <PRICE> [--stop-limit <PRICE>] [--reduce-only] [OPTIONS]"
    )]
    Oco(list::OcoCommand),
    #[command(
        about = "place one OTO: an entry and one exit held until it fills",
        long_about = list::oto_prose(),
        override_usage = "vike-trader trade order oto <ACCOUNT> <SYMBOL> <buy|sell> <QTY> \
                          <@PRICE|@market> (--stop <PRICE> | --limit <PRICE>) [OPTIONS]"
    )]
    Oto(list::OtoCommand),
    #[command(
        about = "place one ladder: an entry, one stop for its whole size and partial targets",
        long_about = list::ladder_prose(),
        override_usage = "vike-trader trade order ladder <ACCOUNT> <SYMBOL> <buy|sell> <QTY> \
                          <@PRICE|@market> --stop-loss <PRICE> --take-profit <PRICE:QTY>... [OPTIONS]"
    )]
    Ladder(list::LadderCommand),
    #[command(
        about = "place one combo: two legs or more traded as one order, priced by its net or by its legs",
        long_about = combo::combo_prose(),
        override_usage = "vike-trader trade order combo <ACCOUNT> <buy|sell> <QTY> --leg <SYMBOL:RATIO[@LIMIT]>... \
                          [--net <PRICE>] [OPTIONS]"
    )]
    Combo(combo::ComboCommand),
    #[command(
        about = "cancel one order by its order-client-id",
        long_about = CANCEL_PROSE,
        override_usage = "vike-trader trade order cancel <ORDER CLIENT ID> [OPTIONS]"
    )]
    Cancel(CancelCommand),
    #[command(
        about = "change one resting order's qty and/or price",
        long_about = MODIFY_PROSE,
        override_usage = "vike-trader trade order modify <ORDER CLIENT ID> [OPTIONS]"
    )]
    Modify(ModifyCommand),
    #[command(
        about = "cancel every working order; a named account needs a node serving account-scoped-reduce",
        long_about = mass_cancel_prose(),
        override_usage = "vike-trader trade order mass-cancel [ACCOUNT] [SYMBOL] [OPTIONS]"
    )]
    MassCancel(MassCancelCommand),
    #[command(
        about = "read an order client id back in words: who placed it, for what, in which group",
        long_about = decode::PROSE,
        override_usage = "vike-trader trade order decode <ID> [--node <HOST:PORT>] [--json]"
    )]
    Decode(decode::DecodeCommand),
}

/// Entry point [`crate::cmd::trade::run`] routes `trade order …` to, with the verb `clap` read.
/// `policy_max_notional` is threaded straight through to the WRITE verbs' guardrail — see
/// [`oneshot::WriteContext`] — and `ack_wait` (`config.node_ack_wait_ms`) with it, to the wait for the
/// node's verdict on the command a write verb sends. `settings_dir` is where `decode` looks for this
/// box's `strategy_code` rows.
pub(super) fn run(
    verb: OrderVerb,
    keys: &HubKeyring,
    policy_max_notional: Option<f64>,
    ack_wait: Duration,
    settings_dir: Option<&Path>,
) -> ExitCode {
    match verb {
        OrderVerb::Decode(c) => decode::run(c, keys, settings_dir),
        OrderVerb::Ls(cmd) => match cmd.into_args(keys.node_addr()) {
            Ok(a) => run_ls(a, keys),
            Err(msg) => args::refuse(BIN, msg),
        },
        OrderVerb::Stops(c) => stops::run_stops(c, keys),
        OrderVerb::Submit(c) => oneshot::run_verb(
            COMMAND,
            "submit",
            submit_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Bracket(c) => oneshot::run_verb(
            COMMAND,
            "bracket",
            bracket_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Oco(c) => oneshot::run_verb(
            COMMAND,
            "oco",
            list::oco_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Oto(c) => oneshot::run_verb(
            COMMAND,
            "oto",
            list::oto_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Ladder(c) => oneshot::run_verb(
            COMMAND,
            "ladder",
            list::ladder_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Combo(c) => oneshot::run_verb(
            COMMAND,
            "combo",
            combo::combo_verb(&c),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Cancel(c) => oneshot::run_verb(
            COMMAND,
            "cancel",
            cancel_verb(&c.ids),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::Modify(c) => oneshot::run_verb(
            COMMAND,
            "modify",
            modify_verb(
                &c.ids,
                (c.qty.as_deref(), c.price.as_deref(), c.trigger.as_deref()),
                c.wrap.reason().as_deref(),
            ),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
        OrderVerb::MassCancel(c) => oneshot::run_verb(
            COMMAND,
            "mass-cancel",
            mass_cancel_verb(&c.tokens),
            &c.wrap,
            keys,
            policy_max_notional,
            ack_wait,
        ),
    }
}

fn run_ls(a: selector::LsArgs, keys: &HubKeyring) -> ExitCode {
    let snap = match crate::cmd::trade::observe_read(COMMAND, &a.node, keys) {
        Ok(snap) => snap,
        Err(exit) => return exit,
    };
    let key = vike_tradehub_client::node_words::node_key(&a.node);
    let mut rows = order_rows(key, &snap, a.book.as_ref(), a.symbol.as_deref());
    let mut emulated = emulated_rows(&snap, a.book.as_ref(), a.symbol.as_deref());
    if let Some(book) = a.named_account() {
        if let Err(e) = selector::refuse_an_unaddressable_book(book, &rows) {
            eprintln!("vike-trader {COMMAND}: {}", e.message);
            return e.exit.into();
        }
        rows.retain(|r| book.holds(r.account));
        emulated.retain(|e| book.holds(e.account));
    }
    if a.json {
        println!("{}", rows_json(key, &rows, &emulated));
    } else {
        // Echo the book as it narrowed — human mode only, so `--json` stays a bare document a script
        // can pipe straight into `jq`.
        if let Some(line) = a.book_line() {
            println!("{line}");
        }
        println!("{}", rows_table(key, &rows));
        // Every order the node emulates, once, below the venue's orders; nothing when it emulates none.
        if !emulated.is_empty() {
            println!("{}", emulated_table(key, &emulated));
        }
    }
    ExitCode::SUCCESS
}

// ---- the WRITE verbs (task 7) ----------------------------------------------------------------

// `submit`'s tokens and flags. The order-shape tokens are `<account> <symbol> <buy|sell> <qty>` and
// a `@<price>`/`@market` (required unless the `--type` takes none), in the order written;
// [`submit_verb`] sorts the `@` token out wherever it sits, so the `clap` positional is one list of
// raw tokens.
#[derive(clap::Args, Debug)]
pub(super) struct SubmitCommand {
    #[arg(value_name = "TOKEN", help = "<account> <symbol> <buy|sell> <qty> (@<price>|@market)")]
    tokens: Vec<String>,
    #[arg(long, help = "the order may only reduce an open position")]
    reduce_only: bool,
    #[arg(
        long,
        value_name = "ID",
        help = "pin the order client id (1..=32 alphanumeric characters)"
    )]
    order_client_id: Option<String>,
    // `type` is a Rust keyword, hence the field name. The three words are the trigger kinds of
    // `vike_model::OrderType::is_trigger`, hyphenated as a flag value; a limit or market order is
    // still spelled by `@price` / `@market` and this flag does not take those words.
    #[arg(
        long = "type",
        value_name = "KIND",
        help = "a native trigger order: stop | stop-limit | take-profit (needs --trigger), trailing | trailing-limit (needs --trail or --trail-percent; --trigger is its optional activation), trailing-take-profit (needs --trail or --trail-percent; no --trigger, no @<price>), market-to-limit (no --trigger, no @<price>), or pegged (needs --peg; no --trigger, no @<price>)"
    )]
    kind: Option<String>,
    #[arg(
        long,
        value_name = "PRICE",
        help = "the trigger price of a --type order (a trailing order's activation)"
    )]
    trigger: Option<String>,
    #[arg(
        long,
        value_name = "PRICE",
        help = "a --type trailing, trailing-limit or trailing-take-profit order's trail: the distance in price its stop (a trailing take-profit's trigger) keeps from the extreme price it tracks"
    )]
    trail: Option<String>,
    #[arg(
        long,
        value_name = "P",
        help = "a --type trailing, trailing-limit or trailing-take-profit order's trail as a PERCENT of the extreme price it tracks, above 0 and below 100, in place of --trail"
    )]
    trail_percent: Option<String>,
    #[arg(
        long,
        value_name = "PRICE",
        help = "a --type trailing-limit order's limit offset in price, zero or more: its limit is the stop less it for a sell, plus it for a buy; a --type trailing-take-profit order's (optional: with it the order fires as a limit that far beyond its trigger); or a --type pegged order's distance in price from its anchor, positive aggressive (default 0)"
    )]
    offset: Option<String>,
    #[arg(
        long,
        value_name = "ANCHOR",
        help = "a --type pegged order's anchor, the price it is kept at (by the venue, or by the node where the venue holds no such peg): best | mid | market | primary"
    )]
    peg: Option<String>,
    // The LIFETIME of a limit order (`@<price>`). Three flags, one rule (`lifetime_flags`):
    // `--time-in-force` is the venue-neutral set the model has, `--expires` is the end of a `gtd`
    // order, and `--post-only` is its own lifetime (maker-only), so it does not combine with
    // `--time-in-force`.
    #[arg(
        long,
        value_name = "WORD",
        help = "how long a limit order lives: day | gtc | ioc | fok | gtd, or an auction for a market or limit order: at-open | at-close (at-open also for a --type market-to-limit; default gtc; a venue that cannot do it refuses by name)"
    )]
    time_in_force: Option<String>,
    // The retired spelling of `--time-in-force`, refused by name before any other rule.
    #[arg(long = "tif", hide = true, value_name = "WORD")]
    retired_tif: Option<String>,
    #[arg(
        long,
        value_name = "WHEN",
        help = "when a --time-in-force gtd order ends: a UTC instant like 2026-11-01T12:00:00Z, or epoch milliseconds"
    )]
    expires: Option<String>,
    #[arg(
        long,
        help = "a maker-only limit order: the venue refuses it, never executes it, if it would take liquidity (needs @<price>)"
    )]
    post_only: bool,
    #[arg(
        long,
        value_name = "QTY",
        help = "the quantity the venue SHOWS of a limit order (an iceberg's visible slice): zero (a HIDDEN order) or more, below the order's qty"
    )]
    display: Option<String>,
    // A limit order's ATTRIBUTES (`attributes_flag`): how it fills, never what kind it is.
    #[arg(
        long,
        help = "a limit order that fills whole in one execution or not at all: it rests until it can (all-or-none at once is --time-in-force fok)"
    )]
    all_or_none: bool,
    #[arg(
        long,
        help = "a limit order that takes every venue's liquidity at once up to its price (not with --post-only)"
    )]
    sweep_to_fill: bool,
    #[arg(
        long,
        value_name = "AMOUNT",
        help = "a limit order's discretionary amount, above zero: the market sees @<price>, and the order executes up to that price plus it for a buy, less it for a sell"
    )]
    discretion: Option<String>,
    // A stop's ADJUSTMENT (`adjust_flag`): what a `--type stop|stop-limit` order becomes, once, at a level.
    #[arg(
        long,
        value_name = "PRICE",
        help = "a --type stop or stop-limit order's adjustment level, on the protected side of its stop (a sell stop's above it): once the price reaches it, the order becomes --adjust-to, once"
    )]
    adjust_at: Option<String>,
    #[arg(
        long,
        value_name = "TARGET",
        help = "what an adjusted stop becomes at --adjust-at: stop (with --adjust-stop) | stop-limit (with --adjust-stop and --adjust-limit) | trailing (with --adjust-stop and --adjust-trail or --adjust-trail-percent)"
    )]
    adjust_to: Option<String>,
    #[arg(
        long,
        value_name = "PRICE",
        help = "the adjusted order's stop price, on the near side of --adjust-at (a sell's below it)"
    )]
    adjust_stop: Option<String>,
    #[arg(long, value_name = "PRICE", help = "an --adjust-to stop-limit order's limit price")]
    adjust_limit: Option<String>,
    #[arg(long, value_name = "PRICE", help = "an --adjust-to trailing order's trail, in price")]
    adjust_trail: Option<String>,
    #[arg(
        long,
        value_name = "P",
        help = "an --adjust-to trailing order's trail as a percent, above 0 and below 100, in place of --adjust-trail"
    )]
    adjust_trail_percent: Option<String>,
    #[arg(
        long,
        value_name = "WHEN",
        help = "hold the order on the node and send it at this moment: a UTC instant like 2026-11-01T12:00:00Z, or epoch milliseconds"
    )]
    at: Option<String>,
    #[arg(
        long = "when-price",
        value_name = "COND",
        help = "with --at, hold the order also until the price is above:<price> or below:<price>; above:<SYMBOL>:<price> reads another symbol's price (on another venue with --when-price-on)"
    )]
    when_price: Option<String>,
    #[arg(
        long = "when-price-on",
        value_name = "VENUE",
        help = "with --when-price, the venue whose price it reads when it is not the order's own: a venue id, exact and lower case (binance, okx, ...); the condition names its symbol, e.g. above:BTCUSDT:100000"
    )]
    when_price_on: Option<String>,
    #[command(flatten)]
    wrap: WrapperArgs,
}

// `bracket`'s tokens and flags. The order-shape tokens are `submit`'s `<account> <symbol>
// <buy|sell> <qty>` and a required `@<price>`/`@market` (the entry), in the order written; both
// exits are FLAGS so a stop-loss and a take-profit cannot be swapped by position.
#[derive(clap::Args, Debug)]
pub(super) struct BracketCommand {
    #[arg(value_name = "TOKEN", help = "<account> <symbol> <buy|sell> <qty> (@<price>|@market)")]
    tokens: Vec<String>,
    #[arg(
        long = "stop-loss",
        value_name = "PRICE",
        help = "the stop-loss trigger price (required)"
    )]
    stop_loss: Option<String>,
    #[arg(
        long = "take-profit",
        value_name = "PRICE",
        help = "the take-profit limit price (required)"
    )]
    take_profit: Option<String>,
    #[arg(
        long,
        value_name = "STEM",
        help = "pin the bracket's group stem, the `group=<stem>` a first send showed, so a retry names the same \
                three legs and the node refuses it whole if they exist; omitted, the client mints one"
    )]
    order_client_id: Option<String>,
    #[command(flatten)]
    wrap: WrapperArgs,
}

// `cancel`'s one token.
#[derive(clap::Args, Debug)]
pub(super) struct CancelCommand {
    #[arg(value_name = "ORDER_CLIENT_ID", help = "the order client id to cancel")]
    ids: Vec<String>,
    #[command(flatten)]
    wrap: WrapperArgs,
}

// `modify`'s order client id and its changes.
#[derive(clap::Args, Debug)]
pub(super) struct ModifyCommand {
    #[arg(value_name = "ORDER_CLIENT_ID", help = "the order client id to change")]
    ids: Vec<String>,
    #[arg(long, value_name = "Q", help = "the new quantity")]
    qty: Option<String>,
    #[arg(long, value_name = "P", help = "the new price")]
    price: Option<String>,
    #[arg(
        long,
        value_name = "P",
        help = "the new trigger price of a stop, stop-limit or take-profit order"
    )]
    trigger: Option<String>,
    #[command(flatten)]
    wrap: WrapperArgs,
}

// `mass-cancel`'s optional book and symbol.
#[derive(clap::Args, Debug)]
pub(super) struct MassCancelCommand {
    #[arg(
        value_name = "ACCOUNT|SYMBOL",
        help = "[<account>] [<symbol>] — the account is OPTIONAL"
    )]
    tokens: Vec<String>,
    #[command(flatten)]
    wrap: WrapperArgs,
}

/// `submit <account> <symbol> <buy|sell> <qty> (@<price>|@market) [--reduce-only] [--order-client-id <id>]` —
/// the order-shape rules ONLY over what `clap` read into [`SubmitCommand`] (`--node`/`--yes`/`--json`/`--reason`
/// are its [`WrapperArgs`]; every other flag is a raw field, judged by the helper the REPL calls too).
/// `tokens` are the positionals in the order written, `@price` token included wherever it sat.
/// Mirrors `crate::cmd::trade`'s own `parse_submit` with the book moved to the front — the
/// risk-direction law makes it REQUIRED here. PURE: no network.
///
/// A line with no `@` token where the token alone decides limit vs market (no `--type`, or
/// `--type take-profit`) is refused, never sent as a market order ([`trigger_order`]'s rule, the
/// REPL's too, worded by [`flags::price_token_missing`]).
///
/// The order client id is left EMPTY here, as the REPL's own parser leaves it (`--order-client-id` pins one):
/// [`oneshot::execute_write`] mints it before the preview ([`verbs::fill_order_client_id`]), off the
/// node's frame, so the id shown is the id sent and it carries the target account's shape and code.
///
/// An order that cannot be SIZED — a qty of zero, below or non-finite, a non-finite `@price` — is a
/// usage error here ([`verbs::unsizeable_submit_refusal`], the function the REPL's `parse_submit` and
/// the MCP `submit_order` tool call too), refused before the node is asked. A sizeable order over
/// every cap still parses: the write judges a cap (an order over the notional cap is not sent).
fn submit_verb(c: &SubmitCommand) -> Result<Verb, CliError> {
    let usage = || CliError::usage(submit_usage());
    if c.retired_tif.is_some() {
        return Err(CliError::usage(super::plane::renamed("--tif", "--time-in-force")));
    }
    // `--reason` takes EVERYTHING after it, flags included (`oneshot`'s `WrapperArgs`), so any flag
    // of this verb written after it is rationale text and never reaches the order: a `--type` or
    // `--trigger` would send a plain market order, and a dropped `--reduce-only` would OPEN risk.
    // Refused rather than sent: the operator meant the flag.
    oneshot::refuse_swallowed_flag::<SubmitCommand>(
        "submit",
        "the order",
        c.wrap.reason().as_deref(),
    )?;

    let mut positional: Vec<&str> = Vec::new();
    let mut price_token: Option<&str> = None;
    for token in &c.tokens {
        if let Some(p) = token.strip_prefix('@') {
            if price_token.is_some() {
                return Err(CliError::usage("submit: more than one @price token".to_string()));
            }
            price_token = Some(p);
        } else {
            positional.push(token);
        }
    }
    let order_client_id = match c.order_client_id.as_deref() {
        None => String::new(),
        Some(id) => match verbs::order_client_id_refusal(id) {
            None => id.to_string(),
            Some(refusal) => {
                return Err(CliError::usage(format!("submit: {}", refusal.rendered())));
            }
        },
    };
    // <account> <symbol> <buy|sell> <qty> — exactly four positionals, account first. A count that
    // would have satisfied the OLD (book-less) grammar exactly (three positionals) is the single
    // most likely authoring mistake, so the same usage error covers it and names the book forms.
    if positional.len() != 4 {
        return Err(usage());
    }
    let (venue, account) = selector::addressed(positional[0])?;
    // ⚠ No local account refusal here any more. A labelled book goes onto the wire; the CLIENT's
    // capability gate keeps it from a node that does not advertise `account-scoped-submit`, and a
    // node that does routes it to the account it names or refuses one it does not hold at its own
    // edge — this module's doc records the stage-5 deletion of the refusal this line used to call.
    // (This comment named only the node until the review that found six released nodes
    // advertising the string the gate then trusted while discarding the account.)
    let symbol = positional[1];
    let side = super::side_arg(positional[2]).map_err(CliError::usage)?;
    let qty: f64 = positional[3]
        .parse()
        .map_err(|_| CliError::usage(format!("submit: not a qty: {:?}", positional[3])))?;
    // A missing token is `trigger_order`'s to refuse where it alone decides limit vs market.
    let (order_type, price) = match price_token {
        None | Some("market") => ("market", None),
        Some(p) => {
            let px: f64 =
                p.parse().map_err(|_| CliError::usage(format!("submit: not a price: @{p}")))?;
            ("limit", Some(px))
        }
    };
    let trigger = trigger_order(c.kind.as_deref(), c.trigger.as_deref(), price_token)?;
    let order_type = trigger.map_or(order_type, |(word, _)| word);
    let (time_in_force, gtd_expiry) =
        lifetime_flags(c.time_in_force.as_deref(), c.expires.as_deref(), c.post_only)?;
    let release =
        release_flag((c.at.as_deref(), c.when_price.as_deref(), c.when_price_on.as_deref()))?;
    let display_qty = display_flag(c.display.as_deref())?;
    let (trail, limit_offset, trail_percent) = trail_flags(
        (c.trail.as_deref(), c.offset.as_deref(), c.trail_percent.as_deref()),
        order_type,
    )?;
    let peg = peg_flag((c.peg.as_deref(), c.offset.as_deref()))?;
    let attributes = attributes_flag((c.all_or_none, c.sweep_to_fill, c.discretion.as_deref()))?;
    let adjust = adjust_flag(AdjustTerms {
        at: c.adjust_at.as_deref(),
        to: c.adjust_to.as_deref(),
        stop: c.adjust_stop.as_deref(),
        limit: c.adjust_limit.as_deref(),
        trail: c.adjust_trail.as_deref(),
        trail_percent: c.adjust_trail_percent.as_deref(),
    })?;

    let req = OrderRequestWire {
        order_client_id,
        venue,
        symbol: symbol.to_string(),
        side,
        qty,
        order_type: order_type.to_string(),
        price,
        trigger_price: trigger.and_then(|(_, px)| px),
        reduce_only: c.reduce_only,
        time_in_force,
        gtd_expiry,
        // A bare venue names none, and the node's door takes it only where the venue has one
        // account (`selector::addressed`, `oneshot`'s module doc).
        account,
        display_quantity: display_qty,
        release,
        trail,
        limit_offset,
        peg,
        attributes,
        trail_percent,
        adjust,
    };
    // The REPL's refusal, by the same function and in this surface's own error type: an order that
    // cannot be SIZED is a usage error (exit 2) before a key resolves or a node is asked, so
    // `parse::<f64>` accepting `nan`/`inf` can no longer carry one into the preview.
    if let Some(why) = verbs::unsizeable_submit_refusal(&req) {
        return Err(CliError::usage(format!("submit: {why}")));
    }
    if let Some(why) = submit_rules_usage(&req) {
        return Err(CliError::usage(why));
    }
    Ok(Verb::Submit(req))
}

/// `cancel <order client id>` — no book, same grammar as the REPL's `cancel <order client id>`. PURE.
fn cancel_verb(ids: &[String]) -> Result<Verb, CliError> {
    match ids {
        [id] => Ok(Verb::Cancel(id.clone())),
        _ => Err(CliError::usage(cancel_usage())),
    }
}

/// `modify <order client id> [--qty Q] [--price P] [--trigger P]` — no book, same reason as `cancel`. The three
/// changes are the RAW flag values, read here ([`modify_number`]); one that changes nothing is
/// `vike_client::verbs::modify_of`'s refusal, the MCP tool's too. Mirrors `crate::cmd::trade`'s own
/// `parse_modify`. PURE.
fn modify_verb(
    ids: &[String],
    (qty, price, trigger): (Option<&str>, Option<&str>, Option<&str>),
    reason: Option<&str>,
) -> Result<Verb, CliError> {
    oneshot::refuse_swallowed_flag::<ModifyCommand>("modify", "the change", reason)?;
    let order_client_id = ids.first().ok_or_else(|| CliError::usage(modify_usage()))?;
    if let Some(other) = ids.get(1) {
        return Err(CliError::usage(format!(
            "modify: unexpected token {other:?}\n{}",
            modify_usage()
        )));
    }
    let new_qty = qty.map(|v| modify_number("qty", v)).transpose()?;
    let new_price = price.map(|v| modify_number("price", v)).transpose()?;
    let new_trigger_price = trigger.map(|v| modify_number("trigger", v)).transpose()?;
    verbs::modify_of(order_client_id.clone(), new_qty, new_price, new_trigger_price)
        .map_err(|refusal| CliError::usage(format!("modify: {}", refusal.rendered())))
}

/// One `modify` number; `what` names it in the refusal. The REPL's `parse_modify` calls it too. PURE.
///
/// ⚠ `parse::<f64>` accepts `nan` and `inf`, and `1e999` reads as inf. The JSON frame writes a non-finite
/// number as `null`, which the node reads as "no change", so `modify C --qty 5 --price 1e999` previewed
/// `price=inf` and changed only the qty. Refused, as `bracket_number` refuses one. A zero or a negative
/// value stays the node's to judge.
pub(super) fn modify_number(what: &str, raw: &str) -> Result<f64, CliError> {
    let v: f64 =
        raw.parse().map_err(|_| CliError::usage(format!("modify: not a {what}: {raw:?}")))?;
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CliError::usage(format!("modify: {what} must be a finite number, got {raw:?}")))
    }
}

/// `mass-cancel [<account>] [<symbol>]` — book OPTIONAL (wider is safer). Mirrors
/// `crate::cmd::trade`'s own REPL grammar. PURE.
fn mass_cancel_verb(tokens: &[String]) -> Result<Verb, CliError> {
    if tokens.len() > 2 {
        return Err(CliError::usage(mass_cancel_usage()));
    }
    let (venue, account) = selector::optional_book(tokens.first())?;
    let symbol = tokens.get(1).cloned();
    Ok(Verb::MassCancel { venue, symbol, account })
}

// ---- test seams: the same argv tails the tests always wrote, read through the plane's parser ----

/// `word` and `tokens` read as `trade order <word> <tokens…>` by the plane's one `clap` parser.
#[cfg(test)]
fn read(word: &str, tokens: &[&str]) -> Result<OrderVerb, CliError> {
    let argv = ["order", word].into_iter().chain(tokens.iter().copied()).map(String::from);
    match super::parse(argv).map_err(|stop| CliError::usage(stop.to_string()))?.sub {
        Some(super::Sub::Order { verb }) => Ok(verb),
        other => panic!("`trade order {word}` did not read as an order verb: {other:?}"),
    }
}

/// [`submit_verb`] over an argv tail (no `trade order submit` words), through the plane's parser.
#[cfg(test)]
pub(crate) fn parse_submit_args(tokens: &[&str]) -> Result<Verb, CliError> {
    match read("submit", tokens)? {
        OrderVerb::Submit(c) => submit_verb(&c),
        other => unreachable!("`submit` read as {other:?}"),
    }
}

/// [`bracket_verb`] over an argv tail, through the plane's parser.
#[cfg(test)]
fn parse_bracket_args(tokens: &[&str]) -> Result<Verb, CliError> {
    match read("bracket", tokens)? {
        OrderVerb::Bracket(c) => bracket_verb(&c),
        other => unreachable!("`bracket` read as {other:?}"),
    }
}

/// [`cancel_verb`] over an argv tail, through the plane's parser.
#[cfg(test)]
fn parse_cancel_args(tokens: &[&str]) -> Result<Verb, CliError> {
    match read("cancel", tokens)? {
        OrderVerb::Cancel(c) => cancel_verb(&c.ids),
        other => unreachable!("`cancel` read as {other:?}"),
    }
}

/// [`modify_verb`] over an argv tail, through the plane's parser.
#[cfg(test)]
fn parse_modify_args(tokens: &[&str]) -> Result<Verb, CliError> {
    match read("modify", tokens)? {
        OrderVerb::Modify(c) => modify_verb(
            &c.ids,
            (c.qty.as_deref(), c.price.as_deref(), c.trigger.as_deref()),
            c.wrap.reason().as_deref(),
        ),
        other => unreachable!("`modify` read as {other:?}"),
    }
}

/// [`mass_cancel_verb`] over an argv tail, through the plane's parser.
#[cfg(test)]
fn parse_mass_cancel_args(tokens: &[&str]) -> Result<Verb, CliError> {
    match read("mass-cancel", tokens)? {
        OrderVerb::MassCancel(c) => mass_cancel_verb(&c.tokens),
        other => unreachable!("`mass-cancel` read as {other:?}"),
    }
}

#[path = "order_tests.rs"]
#[cfg(test)]
mod order_tests;
