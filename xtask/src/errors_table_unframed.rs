//! The catalogs a hub's frame does not read (`crate::errors_table::Framing`): `crate::errors_table::rows` marks
//! every catalog FRAMED unless a row here names it, and the generated `framed` column
//! (`crates/vike-errors-table/src/generated/table.rs`'s `UNFRAMED_IDS`) is that mark. Framed is the default on
//! purpose: a new catalog is framed the day it is written, and a catalog no hub ever frames ends with a row here and
//! its reason, never with a silence. `crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs` fails a row that names
//! nothing.

use super::Framing;

/// One row: `target` is a catalog's enum name, or a directory (it ends in `/`) above the files that declare the
/// catalogs; `reason` is why no frame, pipe or journal carries their codes as OUR typed fields.
pub(super) struct Unframed {
    pub target: &'static str,
    pub framing: Framing,
    pub reason: &'static str,
}

const fn out(target: &'static str, reason: &'static str) -> Unframed {
    Unframed { target, framing: Framing::Unframed, reason }
}

const CLIENT_LOCAL: &str = "client-local: built in the process that shows it";
const START_ONLY: &str =
    "start, probe or log only: the process says it at its own start and no frame carries it";
const DISPLAY_EDGE: &str =
    "a display edge (the browser door, the MCP door): a person reads its words";

/// The rows, a directory before the single catalogs.
pub(super) const UNFRAMED: &[Unframed] = &[
    Unframed {
        target: "crates/bridges/",
        framing: Framing::Bridge,
        reason: "a bridge's: its codes ride a frame nested in ours, and the bridge errors plan types them",
    },
    out("crates/vike-simulator/", "vike-simulator's: the frame's work never edits it"),
    out("crates/vike-trader/", "a CLI catalog: the CLI's own refusals reach no wire"),
    out("crates/vike-client/", "a CLI catalog: the CLI's own refusals reach no wire"),
    out("crates/vike-telegram/", "a display edge: the bot's own words for a person"),
    out("RefusalDatahubDelete", CLIENT_LOCAL),
    out("RefusalDoorAddress", CLIENT_LOCAL),
    out("RefusalDialSlot", CLIENT_LOCAL),
    out("RefusalBacktesthubAuthoring", CLIENT_LOCAL),
    out("RefusalBacktesthubMigrateCall", CLIENT_LOCAL),
    out("RefusalBacktesthubDial", CLIENT_LOCAL),
    out("RefusalGatewayhubGridStart", START_ONLY),
    out("RefusalGatewayhubUrlProbe", START_ONLY),
    out("RefusalDatahubRecorderProfile", START_ONLY),
    out("RefusalBuilderDevice", START_ONLY),
    out("RefusalBuilderStart", START_ONLY),
    out("NoteBacktesthubJobLimits", START_ONLY),
    out("RefusalAccesshubStart", START_ONLY),
    out("RefusalWs", DISPLAY_EDGE),
    out("RefusalPass", DISPLAY_EDGE),
    out("RefusalDevice", DISPLAY_EDGE),
];
