//! `bracket`: the TP/SL bracket's usage and help, and its order-shape rules over what `clap` read.

use vike_client::verbs::{self, Verb};
use vike_model::accounts::account_keys::BOOK_FORMS;
use vike_tradehub_client::wire::OrderBracketWire;

use super::BracketCommand;
use super::flags::price_token_missing;
use crate::cmd::trade::{oneshot, selector};
use crate::exit::CliError;

/// The shape line of a refusal for a bracket that does not hang together.
const BRACKET_SHAPE: &str = "usage: vike-trader trade order bracket <account> <symbol> <buy|sell> \
                             <qty> (@<price>|@market) --stop-loss <price> --take-profit <price> \
                             [--order-client-id <stem>] [--node <host:port>] [--yes] [--json] \
                             [--no-wait] [--reason <text to end of line>]";

/// `bracket`'s long help, and the second half of its arity refusal. A function for the reason
/// [`submit_prose`] is one (`BOOK_FORMS` is named, not copied).
pub(super) fn bracket_prose() -> String {
    format!(
        "<account> is REQUIRED, as for `submit`: a bracket opens risk, so it goes to exactly one venue \
         account. {} The forms are: {}\n\n\
         The entry is a limit at `@<price>`, or a market order with `@market`; one of the two is \
         REQUIRED, and a line with neither is refused (PowerShell drops an unquoted `@60000`: \
         quote it, '@60000'). \
         --stop-loss and --take-profit are BOTH required: a buy needs stop-loss < take-profit (and \
         stop-loss < entry < take-profit for a limit entry), a sell the reverse, and the node \
         refuses an inverted bracket before it answers. The core sends the entry and HOLDS the two \
         exits until it fills, then releases them as reduce-only siblings.\n\n\
         A venue that cannot hold one of the exits refuses the WHOLE bracket and sends nothing: \
         three rejected legs, whose order client ids and reasons the answer prints under `outcome:` in the \
         core's own words.\n\n\
         The bracket's one order client id is its GROUP STEM, which the preview prints as `group=<stem>` and \
         the core derives the three legs' ids from: this client mints it, or --order-client-id <stem> pins \
         it ({}, and a group stem). A run without it mints a NEW stem, so a second run places a SECOND \
         bracket: after an OUTCOME UNKNOWN answer run `vike-trader trade order ls`, and send it again only \
         with --order-client-id <the stem it showed>, which the node refuses whole if the first one \
         landed. A stem needs a node advertising `bracket-stem` (an older node gets none and mints the \
         ids itself).\n\n\
         Naming an account needs a node advertising `bracket-account`, and the node takes the \
         bracket only on an engine that trades <symbol>.\n\n\
         --reason must be LAST: everything after it, to end of line, is taken verbatim as the \
         recorded rationale, so a --stop-loss or --take-profit written after it is missing and \
         refused, and so is an --order-client-id.",
        selector::ONE_ACCOUNT_RULE,
        BOOK_FORMS,
        verbs::ORDER_CLIENT_ID_CHARSET
    )
}

fn bracket_usage() -> String {
    format!("{BRACKET_SHAPE}\n\n{}", bracket_prose())
}

/// `bracket <account> <symbol> <buy|sell> <qty> (@<price>|@market) --stop-loss <px> --take-profit <px>`
/// — the order-shape rules ONLY (`--node`/`--yes`/`--json`/`--reason` are [`WrapperArgs`], read by
/// `clap`). `tokens` are the positionals in the order written, the `@price` token included wherever
/// it sat; `stop_loss`/`take_profit` are the RAW flag values. The book is REQUIRED and reads as
/// `submit`'s does ([`selector::addressed`]). PURE: no network.
///
/// The `@` token is REQUIRED: `@<price>` a limit entry, `@market` a market one. A line with neither is
/// [`price_token_missing`]'s refusal, never a market entry.
///
/// Every number must be finite and above zero, refused here as a usage error: a NON-FINITE entry
/// price would serialise as `null`, which the node reads as a MARKET entry
/// (`OrderBracketWire::entry_price`), so this is the guard the wire type leaves to the sender. What
/// is NOT judged here is the bracket's SHAPE (an exit on the wrong side of its entry, a symbol the
/// engine does not trade): the node's door refuses those in its own words before its Ack, and a
/// client copy would be a second rule to keep in step.
///
/// `--order-client-id` pins the GROUP STEM ([`verbs::bracket_stem_refusal`] judges it): a retry after an OUTCOME UNKNOWN
/// names its first send's stem, so the door refuses it whole when the first landed and never places a second bracket.
/// Unpinned, [`oneshot::execute_write`] mints one before the preview where the node takes it.
pub(super) fn bracket_verb(c: &BracketCommand) -> Result<Verb, CliError> {
    let (tokens, stop_loss, take_profit) =
        (&c.tokens, c.stop_loss.as_deref(), c.take_profit.as_deref());
    let mut positional: Vec<&str> = Vec::new();
    let mut entry_token: Option<&str> = None;
    for token in tokens {
        if let Some(p) = token.strip_prefix('@') {
            if entry_token.is_some() {
                return Err(CliError::usage("bracket: more than one @price token".to_string()));
            }
            entry_token = Some(p);
        } else {
            positional.push(token);
        }
    }
    if positional.len() != 4 {
        return Err(CliError::usage(bracket_usage()));
    }
    let (venue, account) = selector::addressed(positional[0])?;
    let side = super::side_arg(positional[2]).map_err(CliError::usage)?;
    let qty = bracket_number("qty", positional[3])?;
    let entry_price = match entry_token {
        None => return Err(price_token_missing("bracket")),
        Some("market") => None,
        Some(p) => Some(bracket_number("entry price", p)?),
    };
    let stop_loss = bracket_number("--stop-loss", bracket_flag("--stop-loss", stop_loss)?)?;
    let take_profit = bracket_number("--take-profit", bracket_flag("--take-profit", take_profit)?)?;
    // After the required exits, so a swallowed exit still reads as missing: a swallowed `--order-client-id` would
    // send a FRESH stem, the second bracket a retry exists to prevent.
    oneshot::refuse_swallowed_flag::<BracketCommand>(
        "bracket",
        "the bracket",
        c.wrap.reason().as_deref(),
    )?;
    if let Some(refusal) = c.order_client_id.as_deref().and_then(verbs::bracket_stem_refusal) {
        return Err(CliError::usage(format!("bracket: {}", refusal.rendered())));
    }
    Ok(Verb::Bracket(OrderBracketWire {
        order_client_id: c.order_client_id.clone(),
        venue,
        symbol: positional[1].to_string(),
        side,
        qty,
        entry_price,
        stop_loss,
        take_profit,
        account,
    }))
}

/// A bracket's required flag, or the usage error naming it.
fn bracket_flag<'a>(flag: &str, value: Option<&'a str>) -> Result<&'a str, CliError> {
    value.ok_or_else(|| {
        CliError::usage(format!(
            "bracket: {flag} <price> is required - a bracket is an entry WITH a stop-loss and a \
             take-profit"
        ))
    })
}

/// One bracket number, finite and above zero; `what` names it in the refusal.
fn bracket_number(what: &str, raw: &str) -> Result<f64, CliError> {
    let v: f64 = raw
        .parse()
        .map_err(|_| CliError::usage(format!("bracket: not a number for {what}: {raw:?}")))?;
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(CliError::usage(format!(
            "bracket: {what} must be a finite number above zero, got {raw:?}"
        )))
    }
}
