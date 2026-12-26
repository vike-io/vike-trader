//! CLI <-> MCP PARITY: one operation has one shape, whichever door an operator or an agent uses.
//!
//! `vike-trader` and `vike-mcp` are two doors over one client and may not name each other, dev edges
//! included (`docs/decisions/0252-the-cli-and-the-mcp-server-are-two-doors-over-one-client-and-every-hub-has-its-own-client.md`).
//! So this compares what each door PUBLISHES, the way its reader sees it:
//!
//! * the CLI's `cli.json`, rendered in-process by `vike_trader::surface::rendered_files`: its `commands`
//!   are the `clap` tree, its `flags` and `rosters` the `backtest` plane's defaults, words and which
//!   sub-verb takes which flag (`applies_to`);
//! * the MCP server's `tools/list` and its refusals, from the goldens `tools_list.full.json` and
//!   `tools.errors.json` (`crates/vike-mcp/tests/shipped_mcp/mcp_wire_snapshot.rs` holds them equal to
//!   what the server serves; `xtask/src/ci/tables/gate_crates.rs`'s `MCP_INSTRUCTIONS_INPUTS` selects
//!   this crate when they change);
//! * the CLI's refusals, from the shipped binary.
//!
//! The comparison is a TABLE, written out: [`OPERATIONS`] (operation -> CLI command -> MCP tool) and,
//! per operation, its [`Pair`]s (field -> CLI flag -> MCP argument). It checks three things:
//!
//! 1. the same SET of operations: every MCP tool and every CLI command is an operation, or a declared
//!    one-door row with its reason ([`MCP_ONLY_TOOLS`], [`CLI_ONLY_COMMANDS`], [`CLI_ONLY_SCOPES`]);
//! 2. the same FIELDS: every MCP argument and every CLI flag of an operation is a pair or a declared
//!    one-door row, and a pair agrees on its word (`--reduce-only` is `reduce_only`), its kind (a bare
//!    switch is a boolean), whether it is required, its default and its value words ([`Aspect`]);
//! 3. the same REFUSAL, by exact text once each door's own prefix and an argument's spelling
//!    (`--symbol`, `` `symbol` ``) are set aside ([`REFUSALS`]); by id once the refusal ids land.
//!
//! Every difference that exists today is DECLARED with its reason, and a declaration that stops being
//! true fails as stale, so the harness is tightened by DELETING rows: P1 (#1 the MCP argument structs
//! parse the call, #2 and #3 `profile.json` and `cli.json` from the types) and P3 (the naming pass of
//! decision 0252) each delete the rows they settle. P4 #11b deleted its whole table, the decisions both
//! programs made in copies of their own, with its last row: each is now made once below both, in
//! `vike-client` or `vike-model`, and pinned there.
//!
//! shortcut: a default is compared only where a [`Pair`] declares one, and a value word only where it
//! names the typed vocabulary; a door that publishes a default or a word nobody declared is not seen.
//! Declare the field's default or vocabulary when one is added.
//! shortcut: the `data history` verbs share ONE flag set ([`SHARED_FLAG_SETS`]), so their CLI flags are
//! held to the table only where a pair or a row names them; `applies_to` narrows the `backtest` ones.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::common;

use comparison::{cli_argument, measured, pairs_of, report, under};
use one_door::{
    BACKGROUND, CLI_ONLY_COMMANDS, CLI_ONLY_FLAGS, CLI_ONLY_SCOPES, MCP_ONLY_ARGUMENTS,
    MCP_ONLY_TOOLS, SHARED_FLAG_SETS,
};
use operations::{CLI_DOOR, DOOR_PAIRS, MCP_DOOR, OPERATIONS};
use refusals::{NO_CLI_TWIN, REFUSALS};
use surfaces::{cli_surface, mcp_surface};

/// The published `tools/list` under the `full` scope, and every refusal the goldens pin.
const TOOLS_LIST: &str =
    include_str!("../../../vike-mcp/tests/fixtures/mcp_wire/tools_list.full.json");
const TOOL_ERRORS: &str =
    include_str!("../../../vike-mcp/tests/fixtures/mcp_wire/tools.errors.json");

/// A node no CLI refusal below ever reaches: each one refuses before anything is dialled.
const DEAD: &str = "127.0.0.1:1";

// ---- the table ------------------------------------------------------------------------------------

/// What a pair's two sides can disagree on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Aspect {
    /// The CLI's word, its dashes read as underscores, is not the MCP argument's.
    Name,
    /// One side is a bare switch and the other not a boolean, or the reverse.
    Kind,
    /// One door requires it and the other does not.
    Required,
    /// One door publishes the declared default and the other does not.
    Default,
    /// One door publishes a word of the typed vocabulary the other does not, or a word outside it.
    Words,
    /// The same word takes a different thing (a path and the text it holds). Declared, not measured.
    Meaning,
}

/// One field both doors take for one operation.
struct Pair {
    /// A flag's long name (`reduce-only`), a positional's id (`ids`), or ONE SLOT of a positional token
    /// list as `id#slot`, the slot spelled as that positional's help spells it (`tokens#<account>`).
    cli: &'static str,
    /// The MCP argument.
    mcp: &'static str,
    /// The default both doors should publish, in MCP's spelling.
    default: Option<&'static str>,
    /// The typed vocabulary of the field's value words, in the model's spelling.
    words: Option<fn() -> Vec<String>>,
    /// Every aspect on which the two disagree TODAY, with why. A difference not listed here fails, and
    /// so does one listed here that no longer differs.
    differs: &'static [(Aspect, &'static str)],
}

const fn pair(
    cli: &'static str,
    mcp: &'static str,
    differs: &'static [(Aspect, &'static str)],
) -> Pair {
    Pair { cli, mcp, default: None, words: None, differs }
}

/// One operation: the MCP tool, the `vike-trader` command (its words), and the fields they share. A tool
/// may have several commands (`submit_order_list` is `oco`, `oto` and `ladder`) and a command several
/// tools (`backtest run` is a backtest, a sweep and a walk-forward).
struct Operation {
    tool: &'static str,
    command: &'static str,
    pairs: &'static [Pair],
}

// ---- refusals -------------------------------------------------------------------------------------

/// One refusal both doors make: an MCP call `tools.errors.json` pins, and the same ask of the CLI.
struct Refusal {
    tool: &'static str,
    /// The call's `arguments` as JSON, as the golden sends them (compared parsed).
    arguments: &'static str,
    /// The same ask of the shipped CLI.
    argv: &'static [&'static str],
    /// A fragment of the CLI's refusal: proof the ask reached the rule this row is about, rather
    /// than a refusal that differs only because it is about something else.
    cli_says: &'static str,
    /// Why the two say different things today; `None`: they must say the same.
    differs: Option<&'static str>,
}

// ---- the published surfaces -----------------------------------------------------------------------

/// One argument as a door publishes it.
#[derive(Clone, Debug)]
struct Arg {
    /// A bare switch (`cli.json`'s `value: none`), or a `boolean` MCP argument.
    switch: bool,
    required: bool,
    positional: bool,
    /// The CLI's `help`, MCP's `description`.
    text: String,
    /// A CLOSED word list published as data: `possible_values`, a `backtest` roster's `members`, MCP's
    /// `enum`. Empty where only the text names the words.
    words: Vec<String>,
    /// A default published as data: `cli.json`'s `default`, or a `backtest` flag's `default.value`.
    default: Option<String>,
}

/// Each command (its words) or tool, and its arguments by name.
type Surface = BTreeMap<String, BTreeMap<String, Arg>>;

#[path = "cli_mcp_parity/checks.rs"]
mod checks;
#[path = "cli_mcp_parity/comparison.rs"]
mod comparison;
#[path = "cli_mcp_parity/one_door.rs"]
mod one_door;
#[path = "cli_mcp_parity/operations.rs"]
mod operations;
#[path = "cli_mcp_parity/order_gate.rs"]
mod order_gate;
#[path = "cli_mcp_parity/refusals.rs"]
mod refusals;
#[path = "cli_mcp_parity/surfaces.rs"]
mod surfaces;
