//! `vike-support` — collect the perishable evidence of a run into ONE masked zip the user sends to
//! support (decision 0306).
//!
//! The forensic trail is perishable: the command journal ([`vike_journal`], segments PRUNE), the logs
//! ([`vike_log`], ROLL), the [`vike_config::ProfileRun`] (the active `run` row of the settings database,
//! editable between runs) and the process environment (gone at exit). Over a window ([`DEFAULT_SINCE`],
//! two hours, unless the user names another), [`plan`] collects into one `support-<UTC>.zip`:
//!   - every program's log lines inside the window, the NEWEST first: every slot and part of every prefix
//!     in the log directory (`vike_log::log_files::in_window`, never a slot's `.lock` dotfile), counted by
//!     age, and ONE span kept for all of them, walking back from the window's end until
//!     [`LOG_BUDGET_BYTES`] is spent; a file that lost its oldest lines says from when to when
//!     ([`FileWindow`]),
//!   - the journal segments whose last write overlaps the window and the engines of the journal's latest
//!     `Snapshot` with its `state_hash` (the server),
//!   - the MCP agent transcript's records of the window, cut the same way by their `ts_ms` (the PC),
//!   - the active `run` row, rendered to the TOML its loader parses, + its FNV-1a64 hash,
//!   - `processes.txt`, vike's own processes and their sockets at the moment of collection (the server),
//!   - the user's `note.txt` and the text parts a door hands in (`config_show.txt`, `health.json`, ...),
//!   - `manifest.json`: every other file with its size, what it is and how it was masked, the window, the
//!     build (the door's binary and its compile-time identity, [`SupportBuild::of`]; never a `git` run),
//!     the `preferences.log_file_level` row, and the environment, secret values masked ([`redact_env`]).
//!
//! ## The contract
//! - **One library, its callers are the doors** (decision 0306, verdict 2): the CLI on the server, the CLI
//!   on the PC and the GUI's button make one [`Options`] each, call [`plan`] and show [`Plan::listing`],
//!   then [`pack`]. No bin of its own: the `incident` bin it came with is retired. Layer 30: its highest
//!   normal edge is `vike-journal` (25), so the CLI (35) and the GUI can name it.
//! - **[`plan`] reads no process environment and no setting.** The door hands in the environment it swept,
//!   the clock, the directories, the run profile row, the log level and its credential store's values; it
//!   links no `vike-trader` and no `vike-client`, so the door's own outputs (`config show`, `trade health`)
//!   arrive as [`Part`]s. The doors share three helpers so they cannot disagree: [`active_run_profile`],
//!   their one read of the run row (out of the settings directory the door names), [`os_host_name`], their
//!   one read of the kernel's host name ([`Options::host_name`]), and [`parse_since`], the window's one
//!   spelling. ⚠ It reads no credential store: only a binary does, so the credential
//!   values ([`Options::secret_values`]) are the door's own read, handed in.
//! - **Masked by default** (`src/mask.rs`'s one masking, over every text part, the manifest included):
//!   secrets ALWAYS, by value ([`Options::secret_values`], the door's credential store), by name (the
//!   strict rule, `vike_venues::secret_names::matches_secret_rule`) and by shape (webhook and bot tokens,
//!   `Bearer`, a JWT, a private key, a token in a URL), e-mail addresses always; addresses, accounts,
//!   wallets and the machine's host and user names unless [`Options::keep_addresses`]. [`mask_text`] is
//!   that masking with no value handed in. `processes.txt` shows a command line only for a vike program.
//!   The journal's segments are binary and go in unmasked; [`Options::without_journal`] leaves them out
//!   with the snapshot and the transcript.
//! - **[`plan`] writes nothing; [`pack`] writes one file, whole, or nothing.** The zip is built in memory,
//!   so the list a door prints is exact. Once it passes [`BUNDLE_CAP_BYTES`] (19 MiB, a Discord upload)
//!   nothing more is compressed or masked (the rest is listed with raw sizes), and [`pack`] refuses with
//!   [`SupportError::OverCap`], whose words say what to leave out; never a partial file.
//! - **It never sends anything** (verdict 9): no network code, no network dependency. The door prints the
//!   path and [`SEND_HINT`]; the GUI's webhook post is the GUI's, on the user's click.
//! - **Read-only, additive, bounded.** It opens the journal only through the lock-free
//!   [`vike_journal::Journal::read_from_latest_snap_located`] (from the newest `Snapshot` on, never the
//!   whole journal), never the writer, so it is safe against a live node; a source it cannot read is
//!   warned, listed in the manifest's `skipped` and left out, never fatal.
//!
//! ## Purity for testability
//! Pure and unit-tested: [`select_overlapping`] (window→file), [`redact_env`] and [`mask_text`]
//! (masking), [`build_manifest`] (redacts internally: safe by construction), [`Plan::listing`].

mod bundle;
mod collect;
mod manifest;
mod mask;
mod processes;
mod pure;
mod run_row;

pub use bundle::{PackedBundle, Plan, SupportError, pack};
pub use collect::{
    BUNDLE_CAP_BYTES, DEFAULT_SINCE, LOG_BUDGET_BYTES, Options, Part, SEND_HINT, os_host_name, plan,
};
pub use manifest::{
    BundleFile, FileWindow, SupportBuild, SupportEngineState, SupportEngineSummary,
    SupportManifest, SupportProfile, SupportProfileRunRow, SupportWindow, build_manifest,
};
pub use mask::{ADDRESS, mask_text};
pub use pure::{parse_since, redact_env, select_overlapping, utc_stamp_compact};
pub use run_row::active_run_profile;

#[cfg(test)]
mod lib_tests;
