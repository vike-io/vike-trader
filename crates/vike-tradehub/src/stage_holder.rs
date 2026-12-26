//! **The `journal-stage-holder` verb, and whether this process's journal is held** (journal fix C): the process this
//! daemon's journal starts so a crash of the daemon loses nothing it framed (`vike_journal::run_stage_holder` is its
//! whole body; `vike_journal`'s `Journal::open_held` and its `hold` module say what it holds and when it exits).
//!
//! Both binaries answer the verb, `vike-backend journal-stage-holder <dir>` (the multicall's `TOOLS` row) and the
//! standalone `vike-tradehub journal-stage-holder <dir>`, because the journal starts `current_exe()` with it
//! (`vike_journal::StageHolder::multicall`), whichever of the two the daemon runs as. Nobody types it. It boots
//! nothing, reads no settings and no credential, and logs its errors on stderr (the supervisor's log) at warn and
//! above, with no file.
//!
//! ⚠ Only the daemon's entry point (`crate::tradehub_cli::run`) chooses to hold ([`hold_this_process`]): a test that
//! builds a core in-process runs inside a test binary, which answers no such verb, so its journal holds nothing.

use std::process::ExitCode;
use std::sync::OnceLock;

/// This process's holder, chosen once by the daemon's entry point; unset, nothing is held.
static THIS_PROCESS: OnceLock<Option<vike_journal::StageHolder>> = OnceLock::new();

/// The daemon's entry point: this executable holds its journal's stages (the first call wins). An executable whose
/// path cannot be read holds nothing: its journal runs as before journal fix C.
pub(crate) fn hold_this_process() {
    let _ = THIS_PROCESS.set(vike_journal::StageHolder::multicall().ok());
}

/// The holder [`hold_this_process`] chose, if it ran.
pub(crate) fn this_process() -> Option<vike_journal::StageHolder> {
    THIS_PROCESS.get().cloned().flatten()
}

/// The holder process, `args` the verb's tail (`<journal-dir>`, or `-h`).
pub fn run(args: &[String]) -> ExitCode {
    let _log = vike_log::init(vike_log::LogConfig {
        console_level: "warn".to_string(),
        file_enabled: false,
        ..vike_log::LogConfig::default()
    });
    vike_journal::run_stage_holder(args)
}
