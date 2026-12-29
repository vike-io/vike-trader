//! The one-door rows: a tool, argument, flag, command or scope with no twin, and its reason.

/// MCP tools with no `vike-trader` command.
pub(super) const MCP_ONLY_TOOLS: &[(&str, &str)] = &[
    (
        "profile_template",
        "the backtest profile's tables and keys, read from the published `profile.json`, the release asset \
         beside this binary's `cli.json`; no `vike-trader` command prints it",
    ),
    (
        "settings_show",
        "the CLI reads THIS box's settings (`vike-trader config show`), never a running node's; its \
         `trade` REPL reads the node's only to preview a write \
         (`crates/vike-trader/src/cmd/trade/write.rs`'s `run_set_setting`)",
    ),
    (
        "set_setting",
        "on the CLI only the `trade` REPL's `set-setting` word, which no `clap` tree publishes \
         (`crates/vike-trader/src/cmd/trade/repl/grammar.rs`'s `parse_lifecycle`)",
    ),
    ("run_status", BACKGROUND),
    ("cancel_run", BACKGROUND),
    (
        "read_trades",
        "a summarized run's trades page by page off the backtesthub (`ReadTrades`); the CLI asks `--whole` for \
         every trade in one answer, and no `vike-trader` command pages them",
    ),
    (
        "quota",
        "a tariff's runs left are the research cloud's, whose users reach it through the door's MCP; an own install \
         has no quota, and no `vike-trader` command reads it",
    ),
    ("read_strategy_file", STRATEGY_FILES),
    ("save_strategy_file", STRATEGY_FILES),
    ("build_strategy_file", STRATEGY_FILES),
    ("migrate_strategy_file", STRATEGY_FILES),
    ("list_home_files", HOME_FILES),
    ("read_home_file", HOME_FILES),
    ("save_home_file", HOME_FILES),
    ("delete_home_file", HOME_FILES),
];

const STRATEGY_FILES: &str = "the backtest daemon's strategies/ folder, as the desktop Studio's Open, Save, \
                              Build and Migrate reach it; no `vike-trader` command reads or writes a file there (an \
                              operator edits the folder on the server box), and `strategy migrate` moves a file on \
                              the CLI's own machine through the same server walk";

/// The home file service (`HomeFile`, the research-cloud plan's row 11.5) is reached by MCP.
const HOME_FILES: &str = "the user's home on the backtest daemon (indicators, research, saved runs), reached through \
                          the daemon's `HomeFile` service; no `vike-trader` command lists, reads, writes or deletes a \
                          file there";

pub(super) const BACKGROUND: &str = "a CLI run waits in its shell, which backgrounds it (`&`), and Ctrl-C cancels its job on \
                          the backtesthub; MCP's background run is a job that outlives the call and the session, \
                          read and stopped by the run_id its start answered";

/// A run's price before it runs (`PriceRun`, the research-cloud plan's row 4.7) is asked by the Studio and MCP.
const PRICE: &str = "a run's price in runs is asked before the run by the Studio and MCP (`PriceRun`); no \
                     `vike-trader backtest` command asks it, the run itself prints what it ran";

/// The arguments of a tool that no command of its operations takes.
pub(super) const MCP_ONLY_ARGUMENTS: &[(&str, &[&str], &str)] = &[
    ("run_backtest", &["script"], SCRIPT_RETIRED),
    ("run_sweep", &["script"], SCRIPT_RETIRED),
    ("run_walk_forward", &["script"], SCRIPT_RETIRED),
    ("run_backtest", &["background"], BACKGROUND),
    ("run_sweep", &["background"], BACKGROUND),
    ("run_walk_forward", &["background"], BACKGROUND),
    ("run_backtest", &["price"], PRICE),
    ("run_sweep", &["price"], PRICE),
    ("run_walk_forward", &["price"], PRICE),
    (
        "run_walk_forward",
        &["include_curve"],
        "the CLI's `--json` prints a walk-forward's whole report, its stitched curve in it (its table \
         prints none); MCP leaves the curve out unless asked, as `run_sweep` answers none",
    ),
    (
        "submit_order_list",
        &["shape"],
        "the CLI names the shape by its verb: `trade order oco`, `oto`, `ladder`",
    ),
    (
        "set_trading_state",
        &["state"],
        "the CLI names the state by its verb, `trade halt` (halted) and `trade resume` (active); a \
         node-wide `reducing` has no verb (`trade account reduce` is one account's)",
    ),
    ("delete_series", &["reason"], "`data history rm` takes no rationale"),
    (
        "validate_strategy",
        &["strategy"],
        "`backtest script-check` sends a Rhai file's text to the backtest daemon's check (`CheckRhai`), as \
         MCP does; a `.rs` path is MCP's Build of that server's file, which no command asks for",
    ),
];

const SCRIPT_RETIRED: &str = "both doors refuse an inline source (`backtest.script_unsupported`): the \
                              CLI's `--script` is hidden on `backtest run` and refused there, and MCP \
                              still publishes `script` to refuse it by name";

/// The flags of a command that no tool of its operations takes.
pub(super) const CLI_ONLY_FLAGS: &[(&str, &[&str], &str)] = &[
    (
        "backtest run",
        &[
            "set",
            "venue",
            "symbol",
            "interval",
            "from",
            "to",
            "kind",
            "strategy",
            "sdk",
            "cash",
            "decide",
            "param",
            "preset",
            "explain-data",
            "require-coverage",
            "max-gap",
            "on-gap",
            "universe",
        ],
        "writes one profile key (`cli.json`'s `flags[].profile_key`); MCP takes the whole profile \
         TOML, which writes it",
    ),
    (
        "backtest run",
        &["local", "engine"],
        "runs the engine on THIS box; MCP runs every backtest on the backtesthub",
    ),
    (
        "backtest run",
        &["write-profile", "show-effective"],
        "writes or prints the resolved profile instead of running: an authoring aid of the CLI's",
    ),
    ("backtest script-check", &["positionals"], READ_VERBS),
    ("backtest params", &["positionals"], READ_VERBS),
    (
        "backtest params",
        &["strategy"],
        "reads the declared params of a strategy FILE of the backtest daemon's folder; MCP's \
         `discover_params` reads Rhai source only",
    ),
    (
        "backtest templates",
        &["positionals"],
        "one starter, by id; MCP's `list_templates` answers every starter with its code",
    ),
    (
        "backtest templates",
        &["write-strategy"],
        "writes the starter to a file on this box; MCP returns the code",
    ),
    ("backtest strategies", &["positionals"], READ_VERBS),
    (
        "report",
        &[
            "compare",
            "breakdown",
            "mark-to-market",
            "interval",
            "without-foreign",
            "name",
            "html",
            "schema",
        ],
        "the CLI also reports a saved run (`run:<selector>`), compares two sources, marks an account \
         to market, leaves its foreign fills out, retitles it, writes HTML and prints the schema; MCP's \
         `report` answers one live account's realized document as JSON \
         (`crates/vike-mcp/src/node_reads.rs`'s `tool_report`)",
    ),
    (
        "trade order submit",
        &["post-only"],
        "MCP's maker-only lifetime is `time_in_force: post_only`",
    ),
    (
        "trade strategy unmount",
        &["close"],
        "stop-and-close is the CLI's alone: MCP's `unmount_strategy` keeps the position (the owner's default \
         stop) and sends no `position` field",
    ),
    (
        "data history rm",
        &["dry-run"],
        "MCP's preview IS the dry run: without `confirm` and its token nothing is deleted",
    ),
    (
        "data history rm",
        &["lane"],
        "narrows the delete to one `source=` lane; MCP's selector has no lane dimension",
    ),
    (
        "data history ls",
        &["symbol", "limit"],
        "flags of the one `data history` flag set that `ls` refuses: `--symbol` is an EXACT name (`rm`, \
         `repair`, `rename`, `import`) and `--limit` is `get`'s row ceiling. `ls` filters a name with \
         `--name`, MCP's `symbol`, and MCP's list is cut at `crates/vike-mcp/src/data_tools.rs`'s \
         `LIST_SERIES_LIMIT`",
    ),
];

const READ_VERBS: &str =
    "the `backtest` read verbs share one positional list; this verb reads none";

/// The commands whose sub-verbs read ONE flag set and refuse a foreign flag after the parse, so a flag
/// is held to the table only where a pair or a row names it.
pub(super) const SHARED_FLAG_SETS: &[&str] = &["data history"];

/// `vike-trader` commands with no MCP tool, inside the planes MCP serves.
pub(super) const CLI_ONLY_COMMANDS: &[(&str, &str)] = &[
    (
        "trade",
        "the interactive REPL over one node session (its `set-setting` word is MCP's `set_setting`); \
         an MCP session is one session already",
    ),
    ("trade links", "every venue's link sessions; no MCP tool reads them"),
    ("trade venue resume", "releases ONE venue's link dead-man halt early; no MCP tool"),
    ("trade account halt", ONE_ACCOUNT_STATE),
    ("trade account reduce", ONE_ACCOUNT_STATE),
    ("trade account resume", ONE_ACCOUNT_STATE),
    (
        "trade account remove-symbol",
        "gives back one admitted symbol of an account's engine; no MCP tool",
    ),
    (
        "trade account restart",
        "restarts ONE account's venue session or engine in the running tradehub, the \
         operator's verb of decision 0314; no MCP tool",
    ),
    (
        "trade order ls",
        "the working orders of the node's frame, which `node_snapshot` answers whole",
    ),
    ("trade position ls", "the positions of the node's frame, which `node_snapshot` answers whole"),
    ("trade order stops", "the reduce-only stops the NODE holds; no MCP tool lists them"),
    (
        "trade order bracket",
        "no MCP bracket tool: `submit_order_list`'s shapes are oco, oto and ladder",
    ),
    ("trade strategy reset-budget", "clears one mount's budget latch; no MCP tool"),
    (
        "trade strategy resume",
        "runs again one mount its not-active policy stopped (decision 0305); no MCP tool",
    ),
    ("trade reconcile ls", RECONCILE),
    ("trade reconcile confirm", RECONCILE),
    ("trade reconcile cancel", RECONCILE),
    ("trade venue balance", VENUE_READ),
    ("trade venue open-orders", VENUE_READ),
    ("trade venue positions", VENUE_READ),
    ("backtest ls", SAVED_RUNS),
    ("backtest show", SAVED_RUNS),
    ("backtest tag", SAVED_RUNS),
    ("backtest diff", SAVED_RUNS),
    ("backtest gate", SAVED_RUNS),
    ("backtest prune", SAVED_RUNS),
    (
        "backtest cancel",
        "stops a job of the backtesthub by the server's own id; MCP's `cancel_run` stops only a run its own \
         background start answered, by that run_id (`<tool>:<job id>`)",
    ),
    ("backtest script-api", "prints the scripting API reference; no MCP tool"),
    ("data history fetch", HISTORY),
    ("data history running", HISTORY),
    ("data history cancel", HISTORY),
    ("data history import", HISTORY),
    ("data history export", HISTORY),
    ("data history get", HISTORY),
    ("data history gaps", HISTORY),
    ("data history coverage", HISTORY),
    ("data history health", HISTORY),
    ("data history universe", HISTORY),
    ("data history gate", HISTORY),
    ("data history repair", HISTORY),
    ("data history rename", HISTORY),
];

const ONE_ACCOUNT_STATE: &str = "ONE account's trading state; MCP's `set_trading_state` sets every \
                                 account on the node and takes no account";
const VENUE_READ: &str = "asks an account's VENUE what it holds or has open; no MCP tool";
const RECONCILE: &str = "a held reconcile divergence is an operator's decision about the venue's real \
                         account; no MCP tool";
const SAVED_RUNS: &str = "reads, marks, compares or prunes the backtesthub's saved runs; MCP answers each run in \
                          its tool's reply and has no saved-run tool";
const HISTORY: &str = "fills, inspects, renames or repairs the history store; MCP reads \
                       `list_series` and deletes with `delete_series` only";

/// Whole `vike-trader` planes or groups with no MCP tool: every command under them.
pub(super) const CLI_ONLY_SCOPES: &[(&str, &str)] = &[
    (
        "access",
        "the hubs' access lists of device keys: who may read or command a hub is decided on the box",
    ),
    (
        "account",
        "THIS box's account table, the rows a credential is filed against: \
         `docs/decisions/0065-accounts-are-managed-and-the-barrier-is-declared.md` keeps every account \
         write off MCP",
    ),
    ("backend", "starts and sets up this box's daemons"),
    (
        "config",
        "THIS box's settings database; MCP reads a running node's (`settings_show`) and writes one row \
         there (`set_setting`)",
    ),
    (
        "connect",
        "attaches THIS box to its server (`backend connect` behind one target word); an MCP session is \
         already attached",
    ),
    ("data catalog", NOT_OFFERED),
    ("data instruments", NOT_OFFERED),
    ("data realtime", NOT_OFFERED),
    ("data source", NOT_OFFERED),
    ("data splits", NOT_OFFERED),
    ("gatewayhub", "sets up this box's gatewayhub"),
    ("init", "creates a project on this box"),
    (
        "journal",
        "reads THIS box's command journal files, one line per record (decision 0316); MCP reads a node, never its \
         files",
    ),
    ("research", NOT_OFFERED),
    (
        "secrets",
        "the credential store: `docs/decisions/0036-credentials-are-read-only-from-the-cli-and-the-mcp-surface.md` \
         keeps every credential verb off MCP",
    ),
    (
        "strategy",
        "`strategy migrate` REWRITES a strategy file on the CLI's own machine (MCP's \
         `migrate_strategy_file` moves a text of the server's folder and saves nothing) and `sdk-diff` runs two \
         backtests and compares them",
    ),
    (
        "support",
        "collects THIS box's logs, journal and settings into one file the user sends to support \
         (decision 0306); MCP sends nothing and collects no bundle",
    ),
    ("surface", "writes this binary's own reference, `cli.json`"),
    (
        "completions",
        "a shell's tab completion of this binary's own verbs; an agent reads `tools/list`",
    ),
];

const NOT_OFFERED: &str = "not offered to agents: no MCP tool was built for it";
