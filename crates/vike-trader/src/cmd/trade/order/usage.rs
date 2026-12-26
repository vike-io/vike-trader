//! The write verbs' usage lines and long help: the shape a refusal prints, and the prose `--help` shows.

use vike_model::accounts::account_keys::BOOK_FORMS;

use crate::cmd::trade::selector;

/// The shape line of a refusal for the wrong NUMBER of tokens (the verb's arity rule is
/// [`submit_verb`]'s own, not `clap`'s, because the `@price` token may sit among the positionals).
const SUBMIT_SHAPE: &str = "usage: vike-trader trade order submit <account> <symbol> <buy|sell> \
                            <qty> (@<price>|@market) [--reduce-only] [--order-client-id <id>] \
                            [--type stop|stop-limit|take-profit --trigger <price> | --type \
                            trailing|trailing-limit --trail <price>|--trail-percent <p> [--offset \
                            <price>] [--trigger <activation>] | --type trailing-take-profit --trail \
                            <price>|--trail-percent <p> [--offset <price>] | --type market-to-limit \
                            | --type pegged --peg best|mid|market|primary [--offset <price>]] \
                            [--adjust-at <price> --adjust-to stop|stop-limit|trailing --adjust-stop \
                            <price> [--adjust-limit <price> | --adjust-trail <price> | \
                            --adjust-trail-percent <p>]] \
                            [--time-in-force day|gtc|ioc|fok|gtd|at-open|at-close [--expires \
                            <when>] | --post-only] [--display <qty>] [--all-or-none] \
                            [--sweep-to-fill] [--discretion <amount>] [--at <when> [--when-price \
                            above|below:[<symbol>:]<price> [--when-price-on <venue>]]] \
                            --node <host:port> [--yes] [--json] [--reason <text to end of line>]";

/// `submit`'s long help, and the second half of its arity refusal ([`submit_usage`]). A function
/// rather than a `const`, so the forms it names come from [`BOOK_FORMS`] itself (stable Rust
/// has no `const`-time string concatenation without pulling in a crate to do it) — two of this
/// file's own tests exist because a hand-typed COPY of that list once fell out of step with it.
pub(super) fn submit_prose() -> String {
    format!(
        "<account> is REQUIRED: an order goes to exactly one venue account. {} The forms are: {}\n\n\
         Naming an account needs a node advertising `account-scoped-submit`; a node without it \
         may discard the account, so the submit is refused here before anything is sent (exit \
         4) — upgrade the node.\n\n\
         A native trigger order is `--type stop|stop-limit|take-profit --trigger <price>`: the two \
         flags come together, `stop-limit` also takes the limit price as `@<price>`, \
         `take-profit` takes `@<price>` (a limit-if-touched) or `@market` (a market-if-touched), \
         and `stop` takes none. `--type market-to-limit` takes neither flag nor price: a market \
         order whose unfilled remainder rests as a limit at the price of its first fill. Without \
         `--type` the order is a limit (`@<price>`) or a market order (`@market`).\n\n\
         The price token is REQUIRED wherever it alone tells a limit from a market order (no \
         `--type`, or `--type take-profit`): a line with neither `@<price>` nor `@market` is \
         refused, never sent as a market order. PowerShell drops an unquoted `@60000`, so quote \
         it there: '@60000'.\n\n\
         A TRAILING stop is `--type trailing --trail <price>`: its stop keeps that distance, in \
         price, from the best price since it activated, and fires as a market order; \
         `--trail-percent <p>` in place of `--trail` keeps that percent of the best price instead \
         (above 0 and below 100). `--type trailing-limit` also takes `--offset <price>` (zero or \
         more): its limit is the stop less the offset for a sell, plus it for a buy. Neither takes \
         an `@<price>`; `--trigger <price>` is the optional ACTIVATION (nothing trails until the \
         price reaches it). A modify changes a trailing order's size only. Naming a trail needs a \
         node advertising `order-trailing`: against an older node the submit is refused here \
         before anything is sent (exit 4).\n\n\
         A TRAILING TAKE-PROFIT is `--type trailing-take-profit --trail <price>` (or \
         `--trail-percent <p>`): a sell tracks the lowest price since it rests and fires when the \
         price rises its trail above it (a buy mirrors it), as a market order, or with `--offset \
         <price>` as a limit that far beyond its trigger. It takes no `@<price>` and no \
         `--trigger`: an activation would run the other way from a trailing stop's, and this \
         build refuses one.\n\n\
         An ADJUSTABLE stop is a `--type stop` or `stop-limit` order with `--adjust-at <price> \
         --adjust-to stop|stop-limit|trailing --adjust-stop <price>`: once the price reaches the \
         level, on the protected side of the stop (a sell stop's above it, a buy stop's below), \
         the order becomes the target, once: a stop at `--adjust-stop`, a stop-limit with \
         `--adjust-limit`, or a trailing stop from `--adjust-stop` by `--adjust-trail` or \
         `--adjust-trail-percent`. The target's stop sits on the near side of the level.\n\n\
         A PEGGED order is `--type pegged --peg best|mid|market|primary [--offset <price>]`: it is \
         kept at its own side of the touch (`best`), the midpoint (`mid`), the far side \
         (`market`) or its own side of the national best bid and offer (`primary`), moved by the \
         offset (default 0; positive is aggressive, a buy pays more). It takes no `@<price>` and no \
         `--trigger`. A venue that holds the peg keeps it itself; on any other the node EMULATES \
         it, one plain limit at a time re-priced on every move of its anchor, and the order is \
         labelled emulated. An IOC or FOK lifetime, polymarket and aster are still refused by \
         name. Naming a peg needs a node advertising `order-peg`: against an older node the submit \
         is refused here before anything is sent (exit 4).\n\n\
         A limit order's LIFETIME is `--time-in-force day|gtc|ioc|fok|gtd` (default gtc; `gtd` \
         also takes `--expires`, a UTC instant like 2026-11-01T12:00:00Z or epoch milliseconds) \
         or `--post-only`, a maker-only order that the venue REFUSES, and never executes, if it \
         would take liquidity. A lifetime belongs to a limit order (`@<price>`); a venue that \
         cannot do the one you name refuses it by name, never sends a plain limit order in its \
         place. Naming one needs a node advertising `order-tif`: against an older node the \
         submit is refused here before anything is sent (exit 4). `--time-in-force \
         at-open|at-close` is an AUCTION: a market or limit order that takes part once, in the \
         auction that opens or closes the next session; `--time-in-force at-open` also takes a \
         `--type market-to-limit`, whose remainder rests as a limit at the auction's price.\n\n\
         `--display <qty>` shows only that much of a limit order at the venue (an iceberg): \
         zero or more and below the order's qty (0 is a HIDDEN order). A venue that shows a \
         visible size takes it natively; on any other the node EMULATES it, one plain limit of \
         the visible size at a time at the order's price, and the order is labelled emulated. A \
         hidden order, an IOC or FOK lifetime, polymarket and aster are still refused by name. A \
         limit order's ATTRIBUTES: `--all-or-none` fills \
         whole in one execution or not at all (it rests, so not with `--time-in-force ioc|fok`), \
         `--sweep-to-fill` takes every venue's liquidity at once up to its price (not with \
         `--post-only`), and `--discretion <amount>` lets an order the market sees at \
         `@<price>` execute up to that price plus the amount for a buy, less it for a sell; a \
         venue that cannot do one refuses the order by name. `--at <when>` holds the order on \
         the node and sends it then (a UTC instant or epoch milliseconds, in the future); \
         `--when-price above:<price>` or `below:<price>` beside it holds it also until the price \
         is there (`above:ETHUSDT:3500` reads another symbol the account's engine trades), and \
         `--when-price-on <venue>` reads it on another venue (a venue id, exact and lower case; \
         the condition names its symbol, `above:BTCUSDT:100000`, since the venues spell one \
         instrument differently, and the node refuses a venue none of its accounts trades it \
         on). Each needs a node advertising its word (`order-display`, `order-release`; \
         `order-attributes` for an attribute, a percent trail, an adjustment or a price venue): \
         against an older node the submit is refused here before anything is sent (exit 4).\n\n\
         ⚠ --reason must be LAST — everything after it, to end of line, is taken verbatim as the \
         recorded rationale.",
        selector::ONE_ACCOUNT_RULE,
        BOOK_FORMS
    )
}

pub(super) fn submit_usage() -> String {
    format!("{SUBMIT_SHAPE}\n\n{}", submit_prose())
}

const CANCEL_SHAPE: &str = "usage: vike-trader trade order cancel <order client id> --node <host:port> [--yes] \
                            [--json] [--reason <text to end of line>]";

pub(super) const CANCEL_PROSE: &str =
    "No book: the order-client-id already names the engine that owns it.";

pub(super) fn cancel_usage() -> String {
    format!("{CANCEL_SHAPE}\n\n{CANCEL_PROSE}")
}

const MODIFY_SHAPE: &str = "usage: vike-trader trade order modify <order client id> [--qty Q] [--price P] \
                            [--trigger P] --node <host:port> [--yes] [--json] [--reason <text to \
                            end of line>]";

pub(super) const MODIFY_PROSE: &str = "No book, same reason as `cancel`. At least one of \
                            --qty/--price/--trigger is required. --price is the TRIGGER of a stop \
                            and the limit price of a limit order. --trigger is the trigger price \
                            of a stop, stop-limit or take-profit (on a stop it wins over --price); \
                            the node refuses it on an order with no trigger, and it needs a node \
                            advertising `order-modify-trigger` (exit 4 against an older one). A \
                            trailing order takes --qty only: the node refuses --price and --trigger \
                            on one (cancel it and place a new one). A \
                            venue that cannot change a resting order in place has \
                            it cancelled and placed again under a new order client id that stays \
                            linked to this one (`cancel <order client id>` and `modify <order client id>` keep reaching \
                            it): a reduce-only stop is placed FIRST and the old one cancelled once \
                            the new one is acknowledged, so the position is never without a stop; \
                            a limit order is cancelled first and LOSES ITS PLACE IN THE QUEUE. A \
                            refused change leaves the old order standing and the node says why in \
                            its recent events.";

pub(super) fn modify_usage() -> String {
    format!("{MODIFY_SHAPE}\n\n{MODIFY_PROSE}")
}

const MASS_CANCEL_SHAPE: &str = "usage: vike-trader trade order mass-cancel [<account>] [<symbol>] \
                                 --node <host:port> [--yes] [--json] [--reason <text to end of \
                                 line>]";

/// See [`submit_prose`] for why this is a function rather than a `const`. Written against the
/// CAPABILITIES, so it stays true of whichever node answers.
pub(super) fn mass_cancel_prose() -> String {
    format!(
        "<account> is OPTIONAL. Naming none is the panic button's sibling: every account of every \
         venue this node runs, and no capability gate refuses it. {} A book needs a node \
         advertising `one-account-venue` (bare) or `account-scoped-reduce` (naming an account): \
         against a node that does not, it is refused here before anything is sent (exit 4). The \
         forms are: {}",
        selector::ONE_ACCOUNT_RULE,
        BOOK_FORMS
    )
}

pub(super) fn mass_cancel_usage() -> String {
    format!("{MASS_CANCEL_SHAPE}\n\n{}", mass_cancel_prose())
}
