//! The table's operations: each MCP tool, its `vike-trader` command and the fields the two share.

use super::*;

fn order_types() -> Vec<String> {
    vike_model::OrderType::KNOWN.iter().map(|kind| kind.as_str().to_owned()).collect()
}
fn lifetimes() -> Vec<String> {
    vike_model::TimeInForce::ALL.iter().map(|tif| tif.as_word().to_owned()).collect()
}
fn peg_anchors() -> Vec<String> {
    vike_model::OrderPegAnchor::ALL.iter().map(|anchor| anchor.as_word().to_owned()).collect()
}
fn rank_metrics() -> Vec<String> {
    vike_model::run_request::flag_vocab::RANK_METRICS.iter().map(|w| (*w).to_owned()).collect()
}
fn search_methods() -> Vec<String> {
    vike_model::run_request::search_methods::SEARCH_METHODS
        .iter()
        .map(|w| (*w).to_owned())
        .collect()
}

const BOOK: &str =
    "the CLI's `<account>` is `<venue>[/<LABEL>]`: ONE token for MCP's `venue` and `account`";
const BOOK_LABEL: &str =
    "the label is the optional half of the CLI's one required `<account>` token";
const SIDE: &str = "the CLI's side is a word (`buy|sell`), MCP's an integer (1 buy / -1 sell)";
const ONE_ID: &str = "the CLI reads the id as a positional list (`clap` requires none) and refuses \
                      anything but one after the parse; MCP names the argument and requires it";
const NEW_VALUE: &str =
    "MCP prefixes what a modify changes with `new_`; on the CLI the verb says it";
const OFFSET: &str = "ONE CLI flag, `--offset`, for two MCP arguments: a trailing-limit's \
                      `limit_offset` and a pegged order's `peg_offset`";
const RELEASE: &str = "the CLI's `--at` family holds an order until a moment; MCP prefixes the same \
                       three `release_`";
const INSTANT: &str =
    "the CLI takes a UTC instant or epoch milliseconds, MCP epoch milliseconds only";
const LIST_PRICE: &str =
    "MCP names an order list's leg prices `*_price`; the CLI's flag names the leg";
const ENTRY: &str = "the CLI's entry limit is the `@<price>` token; MCP names it `entry_price`";
const PRICE_TOKEN: &str = "the CLI requires `@<price>` or `@market` and refuses a line with neither \
                           (PowerShell drops an unquoted `@60000`); MCP's typed price is optional";
const LEG_IDS: &str = "the CLI repeats `--order-client-id`, one leg's id each; MCP's \
                       `order_client_ids` is one comma-separated string";
const LEGS: &str = "the CLI repeats `--leg <symbol>:<ratio>[@<limit>]` and refuses fewer than two \
                    after the parse; MCP's `legs` is one required array of leg objects";
const PROFILE: &str = "the CLI's `--profile` is a PATH to a base the other flags override, and \
                       optional (flags BUILD a profile); MCP's `profile` is the whole TOML text, required";
const SCRIPT_FILE: &str = "the `backtest` read verbs share one flag set, so `clap` takes `--script` \
                           as optional and the verb refuses its absence; and it is a FILE to read, \
                           where MCP's `script` is the Rhai source itself";
const MOUNT_FILE: &str = "`clap` takes `--strategy` as optional and the verb refuses its absence \
                          after the parse (`crates/vike-trader/src/cmd/trade/strategy.rs`'s \
                          `mount_verb`); MCP requires it";
const ACCOUNT_SOURCE: &str = "the CLI's live source is ONE token, `account:<venue>/<LABEL>`, for MCP's \
                              `venue` and `account`";
const DAY_OR_MS: &str =
    "the CLI takes epoch-ms or a YYYY-MM-DD day (its start; `--to` its end), MCP epoch-ms only";
const HIST_SHARED: &str = "every `data history` verb reads ONE flag set, so `clap` takes it as optional \
                           and `rm` refuses its absence after the parse; MCP requires it";

/// The fields every write carries on both doors, wherever both sides have them.
pub(super) const DOOR_PAIRS: &[Pair] = &[
    pair("reason", "reason", &[]),
    pair(
        "yes",
        "confirm",
        &[(
            Aspect::Name,
            "one confirmation, two gates: `--yes` skips the human's y/N prompt, `confirm: true` \
             executes only with the preview's token",
        )],
    ),
];

/// The CLI flags that belong to the CLI door itself, on whichever command has them.
pub(super) const CLI_DOOR: &[(&str, &str)] = &[
    (
        "node",
        "MCP dials the ONE node named at its launch (`vike-mcp --node`, else `config.node_addr`), never one per \
         call",
    ),
    (
        "addr",
        "MCP dials the daemons named at its launch (`--addr`, `--backtest-addr`), never one per call",
    ),
    ("json", "MCP answers JSON, always"),
    (
        "no-wait",
        "MCP's answer is the node's acknowledgement: it never looks for the event after it, so \
         there is nothing to skip",
    ),
];

/// The MCP arguments that belong to the MCP door itself.
pub(super) const MCP_DOOR: &[(&str, &str)] = &[(
    "preview_token",
    "the preview gate (`crates/vike-mcp/src/preview.rs`): an agent confirms by sending back the token \
     its preview returned; a human confirms at the CLI's y/N prompt",
)];

pub(super) const OPERATIONS: &[Operation] = &[
    // ---- offline and backtest ----
    Operation {
        tool: "validate_strategy",
        command: "backtest script-check",
        pairs: &[pair(
            "script",
            "script",
            &[(Aspect::Required, SCRIPT_FILE), (Aspect::Meaning, SCRIPT_FILE)],
        )],
    },
    Operation {
        tool: "discover_params",
        command: "backtest params",
        pairs: &[pair(
            "script",
            "script",
            &[(Aspect::Required, SCRIPT_FILE), (Aspect::Meaning, SCRIPT_FILE)],
        )],
    },
    Operation { tool: "list_templates", command: "backtest templates", pairs: &[] },
    Operation {
        tool: "list_indicators",
        command: "indicators",
        pairs: &[pair("name", "name", &[]), pair("category", "category", &[])],
    },
    Operation {
        tool: "run_backtest",
        command: "backtest run",
        pairs: &[
            pair("profile", "profile", &[(Aspect::Required, PROFILE), (Aspect::Meaning, PROFILE)]),
            pair("fresh", "fresh", &[]),
            // Both answer the summary unless asked whole: `BacktesthubClient::run_backtest_answer`, the one choice.
            pair("whole", "whole", &[]),
        ],
    },
    Operation {
        tool: "run_sweep",
        command: "backtest run",
        pairs: &[
            pair("profile", "profile", &[(Aspect::Required, PROFILE), (Aspect::Meaning, PROFILE)]),
            pair("fresh", "fresh", &[]),
            Pair {
                default: Some("sharpe"),
                words: Some(rank_metrics),
                ..pair("rank-by", "rank_by", &[])
            },
            Pair {
                default: Some("grid"),
                words: Some(search_methods),
                ..pair("optimizer", "optimizer", &[])
            },
            Pair {
                default: Some("64"),
                ..pair(
                    "trials",
                    "trials",
                    &[(Aspect::Default, "MCP's description does not state tpe's 64 trials")],
                )
            },
            Pair {
                default: Some("0"),
                ..pair(
                    "seed",
                    "seed",
                    &[(
                        Aspect::Default,
                        "MCP's description does not state tpe's seed 0 (genetic requires one)",
                    )],
                )
            },
            Pair {
                default: Some("3"),
                ..pair(
                    "euler-depth",
                    "euler_depth",
                    &[(Aspect::Default, "MCP's description does not state euler's depth 3")],
                )
            },
        ],
    },
    Operation {
        tool: "run_walk_forward",
        command: "backtest run",
        pairs: &[
            pair("profile", "profile", &[(Aspect::Required, PROFILE), (Aspect::Meaning, PROFILE)]),
            pair("fresh", "fresh", &[]),
        ],
    },
    Operation { tool: "list_strategies", command: "backtest strategies", pairs: &[] },
    Operation {
        tool: "list_series",
        command: "data history ls",
        pairs: &[
            pair("kind", "kind", &[]),
            pair("venue", "venue", &[]),
            pair(
                "name",
                "symbol",
                &[(
                    Aspect::Name,
                    "the same substring over a series' label (a grouped series' group); MCP names it \
                     for the symbol an agent asks for, and its description says a group matches too",
                )],
            ),
        ],
    },
    Operation {
        tool: "delete_series",
        command: "data history rm",
        pairs: &[
            pair("kind", "kind", &[(Aspect::Required, HIST_SHARED)]),
            pair("venue", "venue", &[(Aspect::Required, HIST_SHARED)]),
            pair("symbol", "symbol", &[]),
            pair("group", "group", &[]),
            pair("interval", "interval", &[]),
            pair(
                "produced-by",
                "produced_by",
                &[(
                    Aspect::Required,
                    "MCP requires a provenance assertion on EVERY call; the CLI's is optional for \
                     a fully named series (MCP's description says why)",
                )],
            ),
        ],
    },
    // ---- node reads ----
    Operation { tool: "node_snapshot", command: "trade status", pairs: &[] },
    Operation { tool: "strategy_status", command: "trade strategy ls", pairs: &[] },
    Operation { tool: "health_node", command: "trade health", pairs: &[] },
    Operation {
        tool: "report",
        command: "report",
        pairs: &[
            pair("sources#<venue>", "venue", &[(Aspect::Meaning, ACCOUNT_SOURCE)]),
            pair(
                "sources#<LABEL>",
                "account",
                &[
                    (Aspect::Name, ACCOUNT_SOURCE),
                    (
                        Aspect::Required,
                        "the CLI's help spells `<LABEL>` unbracketed, yet `account:<venue>` alone names \
                         the unlabelled account, as MCP's omitted `account` does",
                    ),
                ],
            ),
            pair("from", "from", &[(Aspect::Meaning, DAY_OR_MS)]),
            pair("to", "to", &[(Aspect::Meaning, DAY_OR_MS)]),
            pair("cash", "cash", &[]),
            Pair { default: Some("365"), ..pair("periods-per-year", "periods_per_year", &[]) },
        ],
    },
    Operation {
        tool: "decode_order_id",
        command: "trade order decode",
        pairs: &[pair(
            "id",
            "order_client_id",
            &[(
                Aspect::Name,
                "the CLI's positional id; `submit` spells the same thing `--order-client-id`",
            )],
        )],
    },
    // ---- node writes ----
    Operation {
        tool: "submit_order",
        command: "trade order submit",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<symbol>", "symbol", &[]),
            pair("tokens#<buy|sell>", "side", &[(Aspect::Name, SIDE)]),
            pair("tokens#<qty>", "qty", &[]),
            pair("tokens#@<price>", "price", &[(Aspect::Required, PRICE_TOKEN)]),
            Pair {
                default: Some("market"),
                words: Some(order_types),
                ..pair(
                    "type",
                    "order_type",
                    &[
                        (Aspect::Name, "`--type` on the CLI, `order_type` on MCP"),
                        (
                            Aspect::Default,
                            "MCP states `market`; the CLI has no default: `@market` is a market \
                             order, a line with no `@` token is refused, and `--type` names the \
                             trigger kinds only",
                        ),
                        (
                            Aspect::Words,
                            "the CLI spells `market` and `limit` by its `@market` / `@<price>` token, \
                             never `--type`",
                        ),
                    ],
                )
            },
            pair(
                "trigger",
                "trigger_price",
                &[(Aspect::Name, "`--trigger` on the CLI, `trigger_price` on MCP")],
            ),
            pair("trail", "trail", &[]),
            pair("trail-percent", "trail_percent", &[]),
            pair("offset", "limit_offset", &[(Aspect::Name, OFFSET)]),
            Pair { default: Some("0"), ..pair("offset", "peg_offset", &[(Aspect::Name, OFFSET)]) },
            Pair { words: Some(peg_anchors), ..pair("peg", "peg", &[]) },
            Pair {
                default: Some("gtc"),
                words: Some(lifetimes),
                ..pair(
                    "time-in-force",
                    "time_in_force",
                    &[(
                        Aspect::Words,
                        "the CLI's maker-only lifetime is its own flag, `--post-only`; MCP's is \
                         the `time_in_force` word `post_only`",
                    )],
                )
            },
            pair(
                "expires",
                "gtd_expiry",
                &[
                    (Aspect::Name, "`--expires` on the CLI, `gtd_expiry` on MCP"),
                    (Aspect::Meaning, INSTANT),
                ],
            ),
            pair(
                "display",
                "display_qty",
                &[(Aspect::Name, "`--display` on the CLI, `display_qty` on MCP")],
            ),
            pair("all-or-none", "all_or_none", &[]),
            pair("sweep-to-fill", "sweep_to_fill", &[]),
            pair(
                "discretion",
                "discretionary_amount",
                &[(Aspect::Name, "`--discretion` on the CLI, `discretionary_amount` on MCP")],
            ),
            pair("adjust-at", "adjust_at", &[]),
            pair("adjust-to", "adjust_to", &[]),
            pair("adjust-stop", "adjust_stop", &[]),
            pair("adjust-limit", "adjust_limit", &[]),
            pair("adjust-trail", "adjust_trail", &[]),
            pair("adjust-trail-percent", "adjust_trail_percent", &[]),
            pair("at", "release_at", &[(Aspect::Name, RELEASE), (Aspect::Meaning, INSTANT)]),
            pair("when-price", "release_when_price", &[(Aspect::Name, RELEASE)]),
            pair("when-price-on", "release_when_price_on", &[(Aspect::Name, RELEASE)]),
            pair("reduce-only", "reduce_only", &[]),
            pair("order-client-id", "order_client_id", &[]),
        ],
    },
    Operation {
        tool: "submit_order_list",
        command: "trade order oco",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<symbol>", "symbol", &[]),
            pair("tokens#<buy|sell>", "side", &[(Aspect::Name, SIDE)]),
            pair("tokens#<qty>", "qty", &[]),
            pair("limit", "limit_price", &[(Aspect::Name, LIST_PRICE)]),
            pair("stop", "stop_price", &[(Aspect::Name, LIST_PRICE)]),
            pair("stop-limit", "stop_limit_price", &[(Aspect::Name, LIST_PRICE)]),
            pair("trail", "trail", &[]),
            pair("reduce-only", "reduce_only", &[]),
            pair("order-client-id", "order_client_ids", &[(Aspect::Name, LEG_IDS)]),
        ],
    },
    Operation {
        tool: "submit_order_list",
        command: "trade order oto",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<symbol>", "symbol", &[]),
            pair("tokens#<buy|sell>", "side", &[(Aspect::Name, SIDE)]),
            pair("tokens#<qty>", "qty", &[]),
            pair(
                "tokens#@<price>",
                "entry_price",
                &[(Aspect::Name, ENTRY), (Aspect::Required, PRICE_TOKEN)],
            ),
            pair("stop", "stop_price", &[(Aspect::Name, LIST_PRICE)]),
            pair("limit", "limit_price", &[(Aspect::Name, LIST_PRICE)]),
            pair("trail", "trail", &[]),
            pair("order-client-id", "order_client_ids", &[(Aspect::Name, LEG_IDS)]),
        ],
    },
    Operation {
        tool: "submit_order_list",
        command: "trade order ladder",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<symbol>", "symbol", &[]),
            pair("tokens#<buy|sell>", "side", &[(Aspect::Name, SIDE)]),
            pair("tokens#<qty>", "qty", &[]),
            pair(
                "tokens#@<price>",
                "entry_price",
                &[(Aspect::Name, ENTRY), (Aspect::Required, PRICE_TOKEN)],
            ),
            pair("stop-loss", "stop_loss", &[]),
            pair("trail", "trail", &[]),
            pair(
                "take-profit",
                "take_profit",
                &[(
                    Aspect::Meaning,
                    "the CLI repeats `--take-profit`, one PRICE:QTY target each; MCP's is one \
                     `price:qty,price:qty` string",
                )],
            ),
            pair("order-client-id", "order_client_ids", &[(Aspect::Name, LEG_IDS)]),
        ],
    },
    Operation {
        tool: "submit_combo",
        command: "trade order combo",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<buy|sell>", "side", &[(Aspect::Name, SIDE)]),
            pair("tokens#<qty>", "qty", &[]),
            pair("leg", "legs", &[(Aspect::Name, LEGS), (Aspect::Required, LEGS)]),
            pair("net", "net_limit", &[(Aspect::Name, "`--net` on the CLI, `net_limit` on MCP")]),
            pair("order-client-id", "order_client_id", &[]),
            pair("time-in-force", "time_in_force", &[]),
        ],
    },
    Operation {
        tool: "cancel_order",
        command: "trade order cancel",
        pairs: &[pair(
            "ids",
            "order_client_id",
            &[(Aspect::Name, ONE_ID), (Aspect::Required, ONE_ID)],
        )],
    },
    Operation {
        tool: "modify_order",
        command: "trade order modify",
        pairs: &[
            pair("ids", "order_client_id", &[(Aspect::Name, ONE_ID), (Aspect::Required, ONE_ID)]),
            pair("qty", "new_qty", &[(Aspect::Name, NEW_VALUE)]),
            pair("price", "new_price", &[(Aspect::Name, NEW_VALUE)]),
            pair("trigger", "new_trigger_price", &[(Aspect::Name, NEW_VALUE)]),
        ],
    },
    Operation {
        tool: "flatten",
        command: "trade position flatten",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("tokens#<symbol>", "symbol", &[]),
        ],
    },
    Operation {
        tool: "close_all",
        command: "trade position close-all",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[]),
        ],
    },
    Operation {
        tool: "mass_cancel",
        command: "trade order mass-cancel",
        pairs: &[
            pair("tokens#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("tokens#<account>", "account", &[]),
            pair("tokens#<symbol>", "symbol", &[]),
        ],
    },
    Operation { tool: "set_trading_state", command: "trade halt", pairs: &[] },
    Operation { tool: "set_trading_state", command: "trade resume", pairs: &[] },
    Operation {
        tool: "mount_strategy",
        command: "trade strategy mount",
        pairs: &[
            pair("positionals#<account>", "venue", &[(Aspect::Name, BOOK)]),
            pair("positionals#<account>", "account", &[(Aspect::Required, BOOK_LABEL)]),
            pair("positionals#<symbol>", "symbol", &[]),
            pair("positionals#<interval>", "interval", &[]),
            pair(
                "id",
                "mount_id",
                &[(Aspect::Name, "the mount id: `--id` on the CLI, `mount_id` on MCP")],
            ),
            pair("strategy", "strategy", &[(Aspect::Required, MOUNT_FILE)]),
            pair("params", "params", &[]),
        ],
    },
    Operation {
        tool: "unmount_strategy",
        command: "trade strategy unmount",
        pairs: &[pair(
            "ids",
            "mount_id",
            &[
                (Aspect::Name, "the CLI's positional mount id; MCP calls the mount id `mount_id`"),
                (Aspect::Required, ONE_ID),
            ],
        )],
    },
];
