//! What makes each `vike-ops` gate run: one row per gate, read by [`super::super::ops_gates::select`].
//!
//! # Why this table exists
//!
//! `vike-ops` is selected WHOLE whenever a change can reach it (`gate_crates_for` force-adds it for any
//! `.rs`, any `.md`, any crate manifest ...), and each of its gates is a module of one nextest binary per
//! role folder, so a change that cannot affect 70 of them still paid for all 80. A row says which changes DO
//! affect a gate, and the `test` job's nextest filter then names only those gates' tests (`Plan::ops_gates`).
//! Nothing else about the plan moves: `vike-ops` stays in `crates=` and in the roster build, and every other
//! crate's tests are selected exactly as before.
//!
//! # How to add or change a row
//!
//! 1. The row's `gate` is the gate's name, its file stem (`crates/vike-ops/tests/<role>/<gate>.rs`, a
//!    `mod <gate>;` line of that folder's `main.rs`), character for character: no alias, no short name. A
//!    new gate has a new `mod` line there AND a row here, in the same PR.
//! 2. Pick the trigger by what the gate READS, never by what it is called:
//!    * [`Trigger::Always`] when the gate walks every tracked file, runs in well under a second, or its
//!      input set cannot be written down. A wrong "always" costs seconds; a wrong skip is a silent hole.
//!    * [`Trigger::On`] otherwise. A gate runs when ANY of its `paths` is a prefix of a changed file (a
//!      directory prefix ends in `/`; an exact file is spelled in full), OR any of its `suffixes` ends a
//!      changed file (`.rs`, `.md`, `Cargo.toml`), OR any of its `tokens` occurs in a line the diff ADDS
//!      or REMOVES. A gate that walks every `.rs` (or `.md`, or manifest) for a rule that a new file
//!      ANYWHERE can break gets the suffix, not a narrow path list.
//! 3. `why` is ONE line: what the gate reads, what it guards, and its measured test-seconds.
//! 4. Never name a `crates/vike-ops/tests/<folder>/` path in a mask: the folders are a layout, and the
//!    planner already selects a gate when its OWN sources change (the `.rs` file, or the directory beside
//!    it holding its children). Use the whole prefix `crates/vike-ops/tests/` when a gate reads other
//!    gates' sources.
//!
//! # What a row never has to say, because the planner already does
//!
//! `vike-ops` runs EVERY gate, whatever the rows say, when a file under `crates/vike-ops/src/`, the crate's
//! `Cargo.toml` or build script, or `crates/vike-ops/tests/common/` changed, when the plan is the full roster,
//! when no diff base resolves (`CI_FULL=1`, a tag, an unresolvable base), when the diff text cannot be read,
//! and when a root-manifest dependency edit reaches `vike-ops`. A gate whose own source changed always runs.
//! See `xtask/src/ci/ops_gates.rs`.
//!
//! # `links`: the second input, and why it is not a row's paths
//!
//! A gate is a test BINARY: it links the workspace crates its code names, so an edit of one of them (or of a
//! crate one of them depends on) can change its verdict although no FILE the row reads changed. That edit
//! used to select every gate, whichever crate it was. Now it selects the gates whose [`GateTrigger::links`]
//! meet the edit's reverse closure (`ops_gates::select`), UNION what the rows select as before. A gate that
//! links nothing is decided by its row alone, exactly as for an edit of a crate `vike-ops` does not link.
//!
//! `links` is written down and HELD: the drift gate re-derives it from the gate's sources (tokenized, so a
//! crate named only in a comment or a string is not a link) and fails on a difference. The table is not an
//! opinion about what a gate "really" needs. Where a gate depends on a crate through DATA rather than a
//! link, the dependence is a row's job; [`LINK_KEEPS`] is the two places where that was not trusted.
//!
//! ⚠ **A gate with NO row runs on every change** (the safe default), including a test binary that
//! `[[test]]` does not list (cargo auto-discovers the root files of a tests directory). `xtask/tests/gate_triggers_gate.rs`
//! nevertheless demands a row for every gate, so the default is a net under a mistake rather
//! than a way to skip the table; while `PENDING_ROWS_UNTIL_STAGE4` there still lists names, those are the
//! gates whose rows have not landed yet.
//!
//! ⚠ **The seed rows below were checked against what each gate opened** (`strace`, 2026-10-06) and its
//! module doc. They are working examples of the schema; the per-gate soundness read replaces or confirms
//! them row by row.

/// What makes a gate run. A gate with NO row runs on every change (the safe default); the drift gate
/// requires a row anyway, and [`Trigger::Always`] is how a row says "always" on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateTrigger {
    /// The gate's name ([`super::super::ops_gates::Gate::name`]), its file stem under `crates/vike-ops/tests/`.
    pub gate: &'static str,
    /// The workspace crates the gate's CODE names (`vike_model::`, `use vike_data`, `extern crate xtask`),
    /// in its root file, every file it reaches through `mod`, `#[path]` and `include!`, and the
    /// `tests/common/` helper behind each `vike_ops::NAME` it names (`vike-ops` itself is no link), comments and
    /// string literals excluded. A gate links exactly these, so a change that can alter one of them (or a
    /// crate depending on it, normally) can alter the gate's verdict even when no file its row names
    /// changed: see [`super::super::ops_gates::select`]. Empty = the gate links no workspace crate and its
    /// row alone decides. DERIVED, then written down: `xtask/tests/gate_triggers_gate.rs` re-derives it
    /// from the gate's sources with a real tokenizer and fails on any difference, so a gate that starts to
    /// name a crate fails there until this list says so. Sorted by crate name.
    pub links: &'static [&'static str],
    pub trigger: Trigger,
    /// ONE line: what the gate reads, what it guards, and its measured test-seconds.
    pub why: &'static str,
}

/// The inputs whose change selects a gate. See the module doc for how to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Always,
    On {
        /// A changed file whose path STARTS WITH one of these: a directory (`dir/`), an exact file, or a
        /// STEM naming a file and its directory together (`crates/x/src/scan` = `scan.rs` + `scan/`).
        paths: &'static [&'static str],
        /// A changed file whose path ENDS WITH one of these (`".rs"`, `".md"`, `"Cargo.toml"`).
        suffixes: &'static [&'static str],
        /// The diff's ADDED or REMOVED lines contain one of these substrings.
        tokens: &'static [&'static str],
    },
}

/// An edit that runs a gate although the gate's code does not link the crate: "not sure, so keep running".
/// It is added to the gate's [`GateTrigger::links`] by `ops_gates::select`; the drift gate holds that it
/// names a gate, names a workspace member, and is not already a derived link (a keep that repeats a link
/// says nothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkKeep {
    /// The gate's name ([`GateTrigger::gate`]).
    pub gate: &'static str,
    /// The crate whose edit runs the gate (or an edit of a crate it depends on, normally).
    pub edit_of: &'static str,
    /// Why the row alone is not trusted for an edit of that crate.
    pub why: &'static str,
}

/// The keeps. Both gates read pin tables that name files of `vike-secrets`; a token row sees an added or
/// removed writer CALL, but a pinned file that was deleted or renamed is seen only through the tokens of the
/// removed lines. Together the two gates cost about two test-seconds, so a row gap is not worth betting on.
pub const LINK_KEEPS: &[LinkKeep] = &[
    LinkKeep {
        gate: "credential_writer_gate",
        edit_of: "vike-secrets",
        why: "its pin tables name vike-secrets source files (src/store/journal.rs, src/db/create.rs, src/store/accounts.rs ...); a deleted or renamed pinned file shows only in removed-line tokens; 1.2 s",
    },
    LinkKeep {
        gate: "profile_writer_gate",
        edit_of: "vike-secrets",
        why: "its pin tables name vike-secrets source files (src/profile_store.rs and its directory, src/settings.rs ...); a deleted or renamed pinned file shows only in removed-line tokens; 0.8 s",
    },
];

/// One row per `vike-ops` gate. A gate missing here runs on every change.
pub const GATE_TRIGGERS: &[GateTrigger] = &[
    // ---- architecture ------------------------------------------------------------------------------------------------
    GateTrigger {
        gate: "layer_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &["Cargo.toml"], tokens: &[] },
        why: "reads only the root and every member Cargo.toml (layer rank, normal/dev/build edges, VIKE_FREE_CRATES, harness fence); guards down-only layering; 0.50 s",
    },
    GateTrigger {
        gate: "bridge_config_names_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &["crates/bridges/"],
            suffixes: &[],
            tokens: &["vike_config::"],
        },
        why: "reads every bridge's Cargo.toml and its src/, tests/, benches/ and examples/ (comments stripped): no bridge depends on vike-config or names a vike_config:: path (a resolved flag reaches a start as an AdapterFlags bool); about 0.2 test-s (estimated, not yet measured)",
    },
    GateTrigger {
        gate: "named_run_closure_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-rust-strategy/template/Cargo.toml.in",
                "docs/decisions/0064-a-named-run-carries-no-source.md",
                "docs/decisions/0089-the-user-code-fence-is-held-by-name-not-by-rank.md",
                "docs/decisions/0090-the-simulator-sits-alongside-the-live-core-by-name.md",
                "docs/decisions/0091-the-live-core-names-no-transport-and-no-node-client.md",
                "docs/decisions/0092-one-venue-client-per-process.md",
                "docs/decisions/0094-backfill-names-no-venue.md",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &[],
        },
        why: "reads every member Cargo.toml + the strategy file template Cargo.toml.in and stats the six fence decision records; guards the seven dependency-closure fences; 0.66 s",
    },
    GateTrigger {
        gate: "store_openers_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-model/src/scan", "crates/vike-utility/src/libm_walk.rs"],
            suffixes: &[],
            tokens: &["HistoryStoreDataFusion", "#[cfg(test)]", "#[cfg(all(test,"],
        },
        why: "walks every member src/**.rs for the store's open doors against STORE_OPENERS (test-module files exempt via cfg attrs); guards one reader for the only copy of the data, decision 0084; 2.25 s",
    },
    GateTrigger {
        gate: "sqlite_databases_gate",
        links: &["vike-model", "vike-paths", "vike-secrets", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-model/src/scan",
                "crates/vike-paths/src/databases.rs",
                "crates/vike-paths/src/state_path.rs",
                "crates/vike-secrets/src/cloud_devices.rs",
                "crates/vike-secrets/src/store_locator.rs",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &["Connection::open", "ATTACH", "VACUUM", "#[cfg(test)]", "#[cfg(all(test,"],
        },
        why: "walks every member src/**.rs for a SQLite open (rusqlite's constructors, ATTACH, VACUUM INTO) against SQLITE_OPENERS and holds vike-paths' SQLITE_DATABASES to the stores' own names; guards one list of every SQLite database the workspace opens (decision 0078's amendment of 2026-12-15); the member walk, about 2 s",
    },
    GateTrigger {
        gate: "test_surface_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "walks every member src/**.rs module tree (a new unreferenced file, a moved mod line or a dropped cfg breaks it) + every Cargo.toml; guards test doubles/test features out of shipped code; 15.49 s",
    },
    GateTrigger {
        gate: "paper_mount_arming_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-tradehub-core/src/",
                "crates/vike-paper/src/",
                "crates/vike-utility/src/libm_walk.rs",
                "crates/vike-model/src/scan.rs",
                "crates/vike-model/src/scan/",
            ],
            suffixes: &[],
            tokens: &["ExecutionClientPaper", "with_halt_path", "#[cfg(test)]", "#[cfg(all(test,"],
        },
        why: "scans crates/*/src/**.rs for ExecutionClientPaper constructions (SITES rows live in vike-tradehub-core/vike-paper src; test-module files exempt via cfg attrs); guards that every mount arms the HALT sentinel; 2.60 s",
    },
    GateTrigger {
        gate: "tradehub_data_path_gate",
        links: &["vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-tradehub/src/",
                "crates/vike-tradehub/Cargo.toml",
                "crates/vike-gatewayhub-client/Cargo.toml",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "reads crates/vike-tradehub/src/**.rs (comments masked, test files skipped) for the gatewayhub's data-path names plus the tradehub's and the client's Cargo.toml feature lists; guards that prices reach the tradehub over the datahub only; under 1 s",
    },
    GateTrigger {
        gate: "clock_pin",
        links: &["vike-config", "vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-utility/src/libm_walk.rs"],
            suffixes: &["Cargo.toml"],
            tokens: &[
                "Instant::now",
                "Local::now",
                "SystemTime::now",
                "UNIX_EPOCH.elapsed",
                "Utc::now",
                "now_unix_secs",
                "now_ms",
                "now_ns",
                "now_us",
                "#[cfg(test)]",
                "#[cfg(all(test,",
            ],
        },
        why: "scans every .rs of 11 determinism-critical crates for ambient clock reads (CLOCK_PIN) + their Cargo.toml for rand deps; guards backtest==paper==live; 3.79 s",
    },
    GateTrigger {
        gate: "parity_fold_gate",
        links: &["vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/bridges/polymarket/src/",
                "crates/vike-analytics/src/",
                "crates/vike-backtest-vectorized/src/",
                "crates/vike-backtest/src/",
                "crates/vike-backtesthub/src/",
                "crates/vike-execution/src/",
                "crates/vike-fills/src/",
                "crates/vike-indicators/src/",
                "crates/vike-marketdata/src/",
                "crates/vike-math/src/",
                "crates/vike-ml-agent-training/src/",
                "crates/vike-model/src/",
                "crates/vike-options/src/",
                "crates/vike-orderflow/src/",
                "crates/vike-simulator/src/",
                "crates/vike-strategy/src/",
                "crates/vike-trade-ledger/src/",
                "crates/vike-venues/src/",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "counts .sum::<f64>() per crate in the src/ trees of the NAIVE_FLOAT_FOLDS crates (cfg(test) regions/files skipped, vike-math's summation.rs must exist); ratchets naive float folds; 1.34 s",
    },
    GateTrigger {
        gate: "one_ladder_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-model/src/scan", "crates/vike-utility/src/libm_walk.rs"],
            suffixes: &[],
            tokens: &["<<", "checked_shl", "* 2)", "*= 2", "#[cfg(test)]", "#[cfg(all(test,"],
        },
        why: "walks every member src/**.rs (test-module files exempt via cfg attrs) for a hand-written doubling of a wait (a multiply by a shifted one, `(x * 2).min(cap)`, a wait `*= 2`) against OWN_LADDERS; guards the one reconnect ladder, vike_venues::reconnect::ReconnectBackoff (decision 0298); store_openers_gate's member walk (2.25 s there), not timed alone",
    },
    // ---- hygiene -----------------------------------------------------------------------------------------------------
    GateTrigger {
        gate: "duplicate_shape_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "masks and shape-matches every .rs under crates/ (closing-side ternary, qty*price*mult product, workspace_root re-spelling in vike-ops tests, a day-in-ms literal outside vike_model::MS_PER_DAY) against ALLOWLIST counts; 10.87 s",
    },
    GateTrigger {
        gate: "compile_time_path_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-backfill/src/cli.rs",
                "crates/vike-datahub/src/datahub_cli/boot.rs",
                "crates/vike-datahub/src/datahub_cli/store_cmd/root.rs",
                "crates/vike-desktop/src/main.rs",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &[
                "CARGO_MANIFEST_DIR",
                "resolve_store_root_from",
                "#[cfg(test)]",
                "#[cfg(all(test,",
            ],
        },
        why: "scans non-test member src/**.rs for the compile-time manifest-dir macro keyed (file, enclosing fn) against COMPILE_TIME_PATH_PIN + root/member/exclude Cargo.toml; 6.70 s",
    },
    GateTrigger {
        gate: "journal_scratch_gate",
        links: &["vike-model"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every .rs under crates/ for a temp_dir path minted without a self-deleting guard (strict for vike-core, TREE_PIN elsewhere); 11.12 s",
    },
    GateTrigger {
        gate: "mojibake_gate",
        links: &[],
        trigger: Trigger::Always,
        why: "reads EVERY git-tracked text file (any extension) for double-encoded UTF-8; 0.53 s, no input set short of the whole tree",
    },
    GateTrigger {
        gate: "shipped_wallet_gate",
        links: &["vike-hub-protocol", "vike-secrets"],
        trigger: Trigger::Always,
        why: "hashes every address-shaped token of EVERY tracked file outside docs/ against DENIED_WALLET_SHA256 and the store's values where one answers; 9.9 s, no input set short of the whole tree",
    },
    GateTrigger {
        gate: "path_key_gate",
        links: &["vike-model"],
        trigger: Trigger::Always,
        why: "resolves every module-level const path-key literal in tracked .rs against `git ls-files`; ANY add/delete/rename of ANY tracked file (or a new top-level dir) can strand a key; 5.49 s",
    },
    GateTrigger {
        gate: "planted_exec_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-agent-evaluation/tests/claude_cli.rs",
                "crates/vike-tradehub-core/tests/halt_default_path.rs",
                "crates/vike-trader/src/test_support.rs",
                "crates/vike-trader/tests/cli_verbs/secrets_cli/list.rs",
                "crates/vike-config/src/removed_tests/project_file.rs",
                "crates/vike-store/src/datafusion_hist/unwritable_root_tests.rs",
                "crates/vike-ops/tests/common/mod.rs",
                "crates/vike-secrets/tests/reads/profile_store.rs",
                "crates/vike-secrets/tests/store/read_only_store.rs",
                "crates/vike-strategy-builder/tests/child_env.rs",
                "crates/vike-telegram/src/ledger.rs",
            ],
            suffixes: &[],
            tokens: &["from_mode", "0o"],
        },
        why: "scans every .rs under crates/ for exec-bit Permissions::from_mode sites against SITES counts and checks the PlantedExecution rows name a cure; guards the ETXTBSY plant race; 7.36 s",
    },
    GateTrigger {
        gate: "system_temp_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-core/src/replay/refold.rs",
                "crates/vike-strategy-builder/src/render.rs",
                "crates/vike-tradehub-core/src/profile_apply/consumption_gate.rs",
                "crates/vike-core/src/runtime/tests/apply/combo.rs",
                "crates/vike-core/src/runtime/tests/safety/deadman.rs",
                "crates/vike-core/src/runtime/tests/mount/runtime_mount.rs",
                "crates/vike-core/src/runtime/tests/safe_state.rs",
                "crates/vike-execution/src/execution_engine/execution_engine_tests.rs",
                "crates/vike-market-making/src/tests/mod.rs",
                "crates/vike-tradehub/src/tradehub_cli/tests/feed_splice/deribit.rs",
                "crates/vike-catalog/src/persist.rs",
                "crates/vike-ml-training/src/train/cli.rs",
                "crates/vike-utility/src/libm_walk.rs",
                "crates/vike-paths/src/state_path.rs",
                "crates/vike-paths/src/state_path/",
                "crates/vike-paths/src/scratch.rs",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &["temp_dir", "#[cfg(test)]", "#[cfg(all(test,"],
        },
        why: "scans non-test member src/**.rs for env::temp_dir sites keyed (file, fn) against SYSTEM_TEMP_PIN, stats the cfg(test) canaries and the project_tmp_dir_from/ScratchDir homes, checks tempfile is never a normal dep; 3.96 s",
    },
    GateTrigger {
        gate: "bare_thread_spawn_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every non-test crates/**/src .rs (tests/ dirs, cfg(test) module files and cfg(test) ranges skipped) for a bare thread::spawn against a pin of 0; guards that a panic hook line names its thread; unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "panic_site_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "scans every non-test crates/**/src .rs of a workspace member (the bare_thread_spawn_gate reading, plus files named tests/testkit/test_support/testing/*_tests) for .unwrap()/.expect(/panic!/unreachable!/todo!/unimplemented! against a per-crate pin that only goes down; guards decision 0302; unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "cancel_cause_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every non-test crates/**/src .rs (the bare_thread_spawn_gate reading) for a producer naming CancelCause::Unstated outside its two readers; guards the owner's Q7 (SPEC_NO_TEXT §1); unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "stream_label_literal_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every non-test crates/**/src .rs (tests/ dirs, *_tests.rs, cfg(test) module files and ranges, and the file defining StreamLabel skipped) for a string literal equal to a vike_model::StreamLabel word at a stream-label position (a stream_status/data_delay/spawn_with argument, any literal handed to a StreamLabel:: function, a stream-named binding, comparison or match scrutinee) against a pin of 0; guards that a lane label is never typed past the exhaustive type; unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "temp_path_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every git-tracked .rs (tests/ files whole, src/ from the first cfg(test)) for a fixed-name path under the system temp root; guards cross-user /tmp collisions; 9.17 s",
    },
    GateTrigger {
        gate: "hub_port_dial_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "scans every git-tracked .rs (tests/ files whole, src/ from the first cfg(test)) for a string literal naming a hub's well-known loopback address (7878/7879/7880); guards the production hubs on the lane box from test dials",
    },
    GateTrigger {
        gate: "error_kind_match_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "masks every production crates/**/src .rs of a workspace member (the panic_site_gate reading, whose production_files it calls) for a read (==, !=, a pattern, matches!) of io::ErrorKind::{Unsupported, PermissionDenied, InvalidData, Other} against a per-crate pin that only goes down; guards decision 0301 (no decision on a kind our own code chose); unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "error_text_negation_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "masks every .rs of a workspace member below crates/ for a negated .contains/.starts_with/.ends_with on an error-named receiver inside an assertion macro (a // secret-absent line above exempts one) against a per-crate pin that only goes down; guards tests that pass once an error's words change; unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "inline_always_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "masks every production crates/**/src .rs of a workspace member (the panic_site_gate reading, whose production_files it calls) for inline(always) against a per-crate pin that only goes down, and demands the rule's `inline(always)`: doc line in the comment and attribute block above each mark (an UNEXPLAINED (file, function, count) row grandfathers an old one and only shrinks); guards crates/vike-core/CLAUDE.md's inline(always) rule (owner, 2026-12-08); unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "string_refusal_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "masks every production crates/**/src .rs of a workspace member (the panic_site_gate reading, whose production_files it calls) for a failure built from text (Err(, .ok_or(, a .map_err/.ok_or_else closure, an *Error/*Refusal constructor whose argument opens with format! or a literal; every Response::Error built; a // not-a-refusal line above exempts one) against a per-crate pin that only goes down; guards refusal step 5 (a refusal is a error_enum! id); unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "hub_frame_words_gate",
        links: &["vike-utility", "xtask"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "walks the payload types of every frame, pipe and journal writer (xtask::frame_walk over xtask::frame_tables' WRITER_SITES roots) and every framed error_enum! catalog (xtask::errors_table) for a field that can carry words of ours, and holds the result equal to its committed ledger of what is still owed; masks every production crates/**/src .rs (the panic_site_gate reading) for the sealed constructors against a per-crate pin that only goes down; guards the refusal frame's R6 (no words of ours on a wire); unmeasured, the type walk parses the crates the roots reach",
    },
    GateTrigger {
        gate: "hub_io_words_gate",
        links: &["xtask"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "masks the production .rs of the hub crates and of every crate holding a framed error_enum! catalog (xtask::errors_table, the same tree as its sibling hub_frame_words_gate, whose code_sites it calls) for an io::Error built from words of ours (io::Error::new, io::Error::other) against a per-file pin that only goes down; guards the refusal frame's R6 at the io boundary; unmeasured, text scan of the same tree as its siblings",
    },
    GateTrigger {
        gate: "teach_catalog_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "derives every binary target of a workspace member (src/main.rs, src/bin/, a manifest's [[bin]] path) and holds that each calls teach_catalog itself, hands off to a file that does, or has a row saying why it prints no code; guards a code rendering as its sentence in every process that can print one; unmeasured, reads the members' manifests and one file per binary",
    },
    GateTrigger {
        gate: "tracing_capture_gate",
        links: &["vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-log/src/capture.rs",
                "crates/vike-tradehub/tests/deadman_absent_warning.rs",
            ],
            suffixes: &[],
            tokens: &["with_default", "set_default", "with_subscriber", "Subscriber"],
        },
        why: "scans every .rs under crates/ for scoped tracing defaults and `impl Subscriber` outside the vike-log capture door (SUBSCRIBER_IMPL_PIN rows), checks the door's init order; 3.96 s",
    },
    GateTrigger {
        gate: "unsafe_and_toolchain_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "rust-toolchain.toml",
                ".github/workflows/",
                ".github/actions/",
                "crates/bridges/fxcm/build.rs",
                "crates/bridges/fxcm/tests/fxcm_reconcile_parse.rs",
                "crates/bridges/fxcm/src/transport/loader.rs",
                "crates/bridges/fxcm/src/transport/sys.rs",
                "crates/vike-desktop/src/chart_gpu.rs",
                "crates/vike-journal/src/segment.rs",
                "crates/vike-journal/src/writer.rs",
                "crates/vike-rust-strategy/src/abi.rs",
                "crates/vike-rust-strategy/src/fingerprint.rs",
                "crates/vike-rust-strategy/src/guest.rs",
                "crates/vike-rust-strategy/src/host.rs",
                "crates/vike-rust-strategy/src/host/book.rs",
                "crates/vike-rust-strategy/src/host/thunks.rs",
                "crates/vike-rust-strategy/src/loader.rs",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &["unsafe"],
        },
        why: "counts the `unsafe`/unsafe_code word per member src/ + build.rs (+ tests/ of exempt crates) against UNSAFE_SITES/EXEMPT, reads every [lints] posture, and reads the toolchain pin in rust-toolchain.toml/Cargo.toml/.github; 41.32 s",
    },
    GateTrigger {
        gate: "shipped_box_name_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["scripts/forbidden_tokens.ere"],
            suffixes: &[".rs"],
            tokens: &[],
        },
        why: "tokenizes every .rs under any crates/**/src (string literals only, cfg(test) skipped) for forbidden box names/paths/RFC-1918 quads, pinned to scripts/forbidden_tokens.ere; 8.03 s",
    },
    GateTrigger {
        gate: "test_registry_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "walks crates/vike-ops/tests/ and every member manifest with `autotests = false` plus its tests/ root files and [[test]] rows; guards that every gate file is registered, every child is #[path]-reached and no discovery-off test root builds into nothing; 0.36 s",
    },
    // ---- settings_secrets (c2) ---------------------------------------------------------------------------------------------
    GateTrigger {
        gate: "settings_registry",
        links: &["vike-config", "vike-model", "vike-utility", "vike-venues"],
        trigger: Trigger::On {
            paths: &[
                // compiled-in inputs of the gate binary (a change here changes what the gate COMPUTES, with no token in any scanned line)
                "crates/vike-config/src/settings", // all_settings(): SETTINGS rows + rows/ + the generated GENERATED_KEY_GRID
                "crates/vike-model/src/scan", // scan.rs + scan/: find_env_reads / find_map_lookups / resolve_arg / find_calls ...
                "crates/vike-utility/src/libm_walk.rs", // fold_test_module_files (the walk's test-module re-inlining)
                "crates/vike-venues/src/credential_keys.rs",
                "crates/vike-venues/src/credential_keys_tests.rs", // attribution_keys(): the key grid the generated-key direction demands rows for
                "crates/vike-model/src/venues/mod.rs", // VENUES: the roster the grid multiplies over
                "crates/vike-venues/src/attribution.rs", // attribution_for: which venues contribute attribution keys
                // the credential store's own files: the gate derives them (definer files + their top-level module family) and SKIPS them
                "crates/vike-secrets/src/store",
                "crates/vike-secrets/src/store_locator.rs",
                "crates/vike-secrets/src/store_locator_tests.rs",
                "crates/vike-boot/src/lib.rs", // defines `open_credential_store` (decision 0146), so a definer
                "crates/vike-boot/src/lib_tests.rs",
                "crates/vike-secrets/src/credentials.rs",
                // path-keyed exception tables (SOURCE_TEST_MODULE_OVERRIDES cuts at the file's trailing `#[cfg(test)]`; DYNAMIC_ALLOWLIST)
                "crates/bridges/bybit/src/execution/mod.rs",
                "crates/bridges/polymarket/src/execution/mod.rs",
                "crates/bridges/polymarket/src/transport/sign/l1.rs",
                "crates/bridges/polymarket/tests/polymarket_smokes/chain_settlement_smoke.rs",
                "crates/vike-trader/src/cmd/config.rs",
                "crates/vike-backfill/src/vike_archive.rs",
                "crates/vike-backfill/src/events_api.rs",
            ],
            suffixes: &[],
            tokens: &[
                // find_env_reads: `env::var(` / `env::var_os(` and the bare/aliased spellings a `use std::env…` line brings in
                "var(",
                "var_os(",
                "use std::env",
                // observed_process_env_sweeps: SWEEP_CALLS = ["env::vars_os()", "env::vars()"]
                "env::vars",
                // find_lookup_sites (a `.get(CONST)` whose const resolves to an env-shaped name) and const_table (crate-wide const resolution)
                ".get(",
                ": &str = \"",
                ": &'static str = \"",
                // generated_key_sites: a call of one of GENERATED_KEY_BUILDERS composes the whole key grid
                "attribution_key(",
                "credential_key(",
                "names_for_prefix(",
                // credential-store scan: CREDENTIAL_STORE_READERS (the location-choosing doors, decision 0146), then the hand-rolled shape (a credential file name)
                "open_credential_store",
                "workspace_settings_dir_from",
                "smoke_store",
                "smoke_vars",
                ".env\"",
                // find_map_lookups' env-shaped literals: every ENV_PREFIXES entry (quote + prefix) ...
                "\"VIKE_",
                "\"POLY_",
                "\"POLYMARKET_",
                "\"BINANCE_",
                "\"BYBIT_",
                "\"OKX_",
                "\"DERIBIT_",
                "\"ASTER_",
                "\"HYPERLIQUID_",
                "\"ALPACA_",
                "\"IG_",
                "\"OANDA_",
                "\"FXCM_",
                "\"DUKASCOPY_",
                "\"JFOREX_",
                "\"CTRADER_",
                "\"IBKR_",
                "\"IBAPI_",
                "\"DATABENTO_",
                "\"TARDIS_",
                "\"PMXT_",
                "\"EOD_",
                "\"GAMMA_",
                "\"RUST_LOG",
                "\"JAVA_HOME",
                "\"FCSDK_DIR",
                // ... and every ENV_EXACT_NAMES entry (whole literal)
                "\"HOME\"",
                "\"USERPROFILE\"",
                "\"XDG_DATA_HOME\"",
                "\"LOCALAPPDATA\"",
                "\"CARGO\"",
                // string_literals' quote-parity tracker does not understand a raw string holding a quote, nor `'\"'`: adding one flips every later literal
                "#\"",
                "'\\\"'",
            ],
        },
        why: "walks every crates/**/*.rs for env reads, env-shaped literals, const resolution, key-grid builders and credential-store readers against all_settings() + 3 pins (67.43 s); tokens/paths are the scan patterns of vike_model::scan, not a crate mask",
    },
    GateTrigger {
        gate: "settings_remedy_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[],
            suffixes: &[],
            tokens: &[
                "<project>/settings/",
                "vike-trader config compare",
                "vike-trader config adopt --undo",
            ],
        },
        why: "per-line ban over every crates/**/src non-comment line: a settings-file path after `<project>/settings/` or a deleted verb (3.01 s); exact — a line can only turn it red by carrying one of these",
    },
    GateTrigger {
        gate: "settings_row_writer_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-secrets/src/settings", // PRIMITIVE_MENTIONS parent + its folded test child (a dropped `mod` line re-attributes the child)
                "crates/vike-secrets/src/lib.rs",
                "crates/vike-config/src/write.rs",
                "crates/vike-model/src/scan",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &["write_setting_row", "unset_setting_row", "set_setting_within", "RowSync"],
        },
        why: "who may mention write_setting_row_in / call write_setting_row or unset_setting_row (+ 2 retired names) in crates/**/src, comment-stripped and test-folded against 3 pins (2.86 s)",
    },
    GateTrigger {
        gate: "profile_writer_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-model/src/scan"],
            suffixes: &[],
            tokens: &["store_profile", "set_active", "clear_active", "ProfileOperatorWrite::claim"],
        },
        why: "who may call the 4 profile-row writers in crates/**/src (find_calls) against WRITER_CALLERS, all under vike-trader (1.73 s)",
    },
    GateTrigger {
        gate: "run_profile_row_reader_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-secrets/src/profile_store", // ROW_READERS parent + render.rs + folded render_tests child
                "crates/vike-model/src/scan",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &["render_run_toml", "rows_to_run_profile"],
        },
        why: "who may turn stored rows into a run profile (render_run_toml / rows_to_run_profile mentions in crates/**/src) against ROW_READERS (5.84 s)",
    },
    GateTrigger {
        gate: "venue_fields_gate",
        links: &["vike-utility", "vike-venues"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-venues/src/venue_fields.rs", // VENUE_FIELDS, compiled in
                // FIELD_READERS / LOOKUP_HELPERS files, read verbatim by path (needle must still stand outside comments) ...
                "crates/vike-tradehub/src/feeds",
                "crates/bridges/binance/src/adapter.rs",
                "crates/bridges/binance/src/execution/user_data/perp.rs",
                "crates/bridges/bybit/src/adapter.rs",
                "crates/bridges/bybit/src/execution/user_data.rs",
                "crates/bridges/dukascopy/src/config.rs",
                "crates/bridges/fxcm/src/config.rs",
                "crates/bridges/vike-ibkr/src/config.rs",
                "crates/bridges/polymarket/src/transport/mod.rs",
                "crates/bridges/polymarket/src/feed/mod.rs",
                "crates/bridges/polymarket/src/adapter.rs",
                "crates/bridges/polymarket/src/execution/rest.rs",
                // ... and every other current user of `SettingTier::` (the lookup scan reads `SettingTier::X,` then the field's constant across newlines)
                "crates/vike-app-core/src/ui/windows/data_manager/inventory/polymarket_proxy.rs",
                "crates/vike-secrets/src/credentials.rs",
                "crates/vike-trader/src/cmd/config/show/venue.rs",
                "crates/vike-gatewayhub/src/data/venues.rs", // the moved `build_client`: reads `mark_streams` and `ws_tokens_per_socket`
                "crates/vike-secrets/src/venue_setting.rs",
            ],
            suffixes: &[],
            tokens: &["SettingTier::", "VenueFieldName::normalised("],
        },
        why: "VENUE_FIELDS vs 18 FIELD_READERS rows (each needle must still stand in its named file) + every `SettingTier::X, &NAME)` lookup and every hand-spelled `VenueFieldName::normalised(\"…\")` in crates/**/src (1.27 s)",
    },
    GateTrigger {
        gate: "bridge_inputs_gate",
        links: &["vike-utility", "vike-venues"],
        trigger: Trigger::On {
            paths: &[
                "Cargo.toml",      // [workspace].members -> which crates/bridges/* dirs are walked
                "crates/bridges/", // every bridge src/**.rs is scanned (env access, halt path, mount sentinel, legacy names)
                "crates/vike-boot/src/halt.rs", // every_halt_function_is_classified reads it
                "crates/vike-boot/src/halt/halt_tests.rs",
                "crates/vike-execution/src/halt.rs", // the_sentinel_check_in_vike_execution_takes_its_path_as_an_argument reads it
                "crates/vike-secrets/src/", // vike_secrets::venue_setting::declared_legacy_names (compiled in; pulls schema tiers)
                "crates/vike-venues/src/venue_fields.rs", // VENUE_FIELDS behind declared_legacy_names
                "crates/vike-venues/src/credential_keys.rs",
                "crates/vike-venues/src/credential_keys_tests.rs",
                "crates/vike-utility/src/libm_walk.rs", // cfg_test_ranges / cfg_test_module_rel_files
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "bridges read no env/process-global path, every live mount hands its client the halt path, no bridge reads a declared field from the credential map: scans crates/bridges/*/src (1.85 s)",
    },
    GateTrigger {
        gate: "credential_source_roster_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-secrets/", // the located owner crate: src (production cut) AND its Cargo.toml (STORE_CRATE_DEPENDENCIES)
                "crates/vike-secrets/src/credentials.rs", // ALSO_SCANNED
                "crates/vike-paths/src/state_path", // ALSO_SCANNED (state_path.rs + project_dirs.rs + project_root.rs)
                "crates/vike-model/src/scan",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &["= \"vike.db\""], // a SECOND crate declaring STORE_NAMES in a const table
        },
        why: "ingress sites, file-name spellings and creator resolvers of the credential-store crate (located by its const table declaring vike.db) vs SOURCES + STORE_CRATE_DEPENDENCIES (20.99 s)",
    },
    GateTrigger {
        gate: "credential_writer_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-model/src/scan"],
            suffixes: &[],
            tokens: &[
                "save_credentials",
                "create_store(",
                "set_venue_account_id",
                "edit_account",
                "retire_credential",
                "set_venue_setting_in",
            ],
        },
        why: "who may call the 15 credential writers (save_credentials*, create_store, set_venue_account_id*, edit_account*, retire_credential*, set_venue_setting_in*) in crates/**/src against WRITER_CALLERS (3.79 s)",
    },
    GateTrigger {
        gate: "credential_sweep_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                "scripts/creds_audit.sh",
                "scripts/qa_shots.sh",
                "scripts/marketing_shots.sh",
                "scripts/shots_common.sh",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "runs scripts/creds_audit.sh, qa_shots.sh and marketing_shots.sh (with the shots_common.sh both source) against planted databases, split and pre-split (they must see rows/settings.db, db/keys.db and db/vike.db and refuse a migrated root); reads nothing else in the repo (1.44 s)",
    },
    GateTrigger {
        gate: "hub_key_store_gate",
        links: &["vike-model", "vike-utility", "vike-venues"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-desktop/src/", // GUI_SHELL_DIR: every file there is judged for the credential-shell rule
                "crates/vike-utility/src/libm_walk.rs", // cfg_test_module_rel_files (which src files are test children)
                // every file that holds a hub-key constructor / a `.hub_keys(` probe today: the gate's cfg(test) skipper and its
                // 11-line argument window make a NON-token edit in such a file (a continuation line, a `#[cfg(test)]`) able to change the verdict
                "crates/vike-agent-evaluation/src/world/hub.rs", // its retired-key list, held equal to RETIRED_HUB_KEYS
                "crates/vike-app-core/src/backend/registry.rs",
                "crates/vike-backtesthub/src/backtest_cli/serve.rs",
                "crates/vike-backtesthub/src/binutil.rs",
                "crates/vike-client/src/hubkeys.rs",
                "crates/vike-client/src/hubkeys_tests.rs",
                "crates/vike-client/src/resolved.rs",
                "crates/vike-datahub-client/src/route.rs",
                "crates/vike-datahub/src/datahub_cli.rs",
                "crates/vike-datahub/src/datahub_cli/boot.rs", // the datahub's `Credentials::DeferredNoVenueKeys` arm (venue_value_rule)
                "crates/vike-datahub/src/datahub_cli/gateway.rs",
                "crates/vike-datahub/src/datahub_cli/store_cmd/export.rs",
                "crates/vike-gatewayhub/src/gatewayhub_cli/keys.rs",
                "crates/vike-hub-protocol/src/auth.rs",
                "crates/vike-hub-protocol/src/auth_tests.rs",
                "crates/vike-config/src/settings/rows/gui.rs",
                "crates/vike-studio/src/backend/backtesthub/",
                "crates/vike-tradehub-client/src/auth.rs",
                "crates/vike-tradehub/src/hub_server.rs",
                "crates/vike-tradehub/src/tradehub_cli/settings.rs", // the daemon's `Credentials::ReadNoVenueKeys` arm (venue_value_rule)
                "crates/vike-tradehub/src/tradehub_cli/tests",
            ],
            suffixes: &[],
            tokens: &[
                // CONSTRUCTORS
                "from_vars_named(",
                // VENUE_STORE_EXPRESSIONS (the ban list)
                "workspace_credentials(",
                ".read_all(",
                "smoke_vars(",
                // venue_value_rule: the doors a venue credential VALUE comes in by (neither the tradehub nor the datahub uses one)
                ".credential_registry(",
                ".account_field(",
                "Credentials::Read,",
                // probe rule: the `.hub_keys(` call and PROBE_TOKENS
                ".hub_keys(",
                "is_gatewayhub_daemon_key",
                "is_datahub_gatewayhub_client_key",
                "is_tradehub_gatewayhub_trade_client_key",
                "is_tradehub_datahub_trade_client_key",
                "is_platform_key",
                "is_hub_key",
            ],
        },
        why: "hub keys are built from the hub key store never the venue store: every hub-key constructor + its argument, every .hub_keys( probe, the GUI credential shell, in crates/**/src (14.64 s)",
    },
    GateTrigger {
        gate: "non_rust_credential_readers_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &["scripts/", "deploy/", ".github/", "docs/ops/", "justfile"],
            suffixes: &[],
            tokens: &[],
        },
        why: "every non-.rs file under scripts/ deploy/ .github/ docs/ops/ + justfile naming secrets.env/node.env/vike.db/settings/db/keys.db/settings.db/.cpcreds/strategy-builder.key against SITES (0.78 s)",
    },
    GateTrigger {
        gate: "smoke_guard_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                ".github/workflows/live-smokes.yml", // the lane: guard steps, env, the `--test NAME` lines
                ".github/actions/", // local composite actions are scanned for VIKE_SETTINGS_DIR / VIKE_NO_LIVE_KEYS
                "scripts/refuse_live_credentials.sh", // the guard under test (run against fixtures AND the real checkout)
                "crates/bridges/", // the real-lane scan reads the lane tests + the `mod` files they declare (all bridge tests today)
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "runs scripts/refuse_live_credentials.sh over fixtures and over the real lane tests named by live-smokes.yml (a live/real-money request in any of them is red) (9.86 s)",
    },
    GateTrigger {
        gate: "smoke_store_parity_gate",
        links: &["vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-secrets/src/store/backend.rs", // STORE_FRONT_DOORS
                "crates/vike-secrets/src/store/scoped.rs",
                "crates/vike-secrets/src/venue_setting.rs", // GRAMMAR (+ folded venue_setting_tests.rs)
                "crates/vike-secrets/src/credentials.rs", // OLD_HOME (no `pub use` of the moved items)
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &["venue_setting_names"],
        },
        why: "the two store front doors never fold a venue setting, the grammar has one home, venue_setting_names has no fourth caller in crates/**/*.rs (1.76 s)",
    },
    // ---- venues ----
    GateTrigger {
        gate: "modify_forwarded_gate",
        links: &["vike-model", "vike-utility", "vike-venues"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "Reads crates/vike-model/src/venues/mod.rs (the roster) and every production .rs under each supports_modify bridge crate's src/ for a `fn modify(` in its ExecutionClient impl, so any .rs edit can break it; sub-second.",
    },
    GateTrigger {
        gate: "new_venue_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["justfile", "scripts/new_venue.sh"],
            suffixes: &[".rs", "Cargo.toml"],
            tokens: &[],
        },
        why: "Walks every .rs and every Cargo.toml under crates/ plus the root manifest, justfile and scripts/new_venue.sh for scaffold markers, per-venue row sites and placeholder tags, so a new or edited file anywhere can break it; 45.6 test-s.",
    },
    GateTrigger {
        gate: "venue_subset_tables_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "Derives subset memberships from named consts/fns and crates/bridges/*/src/adapter.rs, and its UNREGISTERED ratchet scans every .rs under crates/ for venue-keyed consts, so any new .rs const can redden it; 6.0 test-s.",
    },
    GateTrigger {
        gate: "store_kind_gate",
        links: &["vike-data", "vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["docs/", "scripts/", "deploy/", ".github/"],
            suffixes: &[".rs"],
            tokens: &[],
        },
        why: "Text-scans every crates/*/src .rs for store write-verb callers and commit-key producers (typed STORE_KINDS from vike-data) and checks that paths cited in row prose under crates/, docs/, scripts/, deploy/, .github/ still exist; 4.0 test-s.",
    },
    GateTrigger {
        gate: "fixture_consumption_gate",
        links: &[],
        trigger: Trigger::On { paths: &["fixtures/"], suffixes: &[".rs"], tokens: &[] },
        why: "Every file under fixtures/ must be named by some .rs under crates/ (corpus = all of crates/**.rs), so a fixture add/delete/rename or any .rs edit can orphan one; 8.5 test-s.",
    },
    GateTrigger {
        gate: "collector_dispatch_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &[
                "crates/bridges/",
                "crates/vike-datahub/src/backfill.rs",
                "crates/vike-datahub/src/backfill_tests.rs",
                "crates/vike-gatewayhub/src/rest/kline_sources.rs", // the registry (KLINE_SOURCES, FUNDING_SOURCES)
                "crates/vike-gatewayhub-client/src/history.rs", // the typed rosters the datahub folds
                "crates/vike-model/src/venues/mod.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "Reads crates/bridges/<venue>/src for KlineSource impls, the gatewayhub's rest/kline_sources.rs KLINE_SOURCES and FUNDING_SOURCES, the client's KLINE_VENUES and FUNDING_VENUES (history.rs), the datahub's backfill.rs fold, and the compiled-in vike_model::VENUES (venues/mod.rs); 0.6 test-s.",
    },
    GateTrigger {
        gate: "kline_ingest_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "Producer rows are DERIVED from store_kind.rs's bar row (any crate's file) and five backtest-plane crates' src/ and manifests are scanned for venue bridges; hand-listed producers move, so any .rs/manifest; 0.2 test-s.",
    },
    GateTrigger {
        gate: "feed_stop_windows_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs"], tokens: &[] },
        why: "Scans crates/bridges and vike-bridge-core/src for feed-mounting files and the recorder.rs doc table whose cited files can be anywhere under crates/ (the table is hand-edited), so any .rs; 1.7 test-s.",
    },
    GateTrigger {
        gate: "feed_success_disclosure_gate",
        links: &["vike-model", "vike-venues"],
        trigger: Trigger::On {
            paths: &[
                "crates/bridges/",
                "crates/vike-bridge-core/",
                "crates/vike-tradehub/src/",
                "crates/vike-model/src/scan",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "Fixed SCAN_ROOTS (crates/bridges, vike-bridge-core/src, vike-tradehub/src), the market rows of vike_venues::venue_connection (linked) and vike_model::scan; 0.9 test-s.",
    },
    GateTrigger {
        gate: "transport_sites_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &["crates/vike-model/src/scan", "crates/vike-utility/src/libm_walk.rs"],
            suffixes: &[],
            tokens: &[
                "config_builder",
                "Config::builder",
                "max_redirects",
                "with_parts",
                "new_agent",
                "new_with_config",
                "new_with_defaults",
                "ureq::agent",
                "Agent::from",
                "ureq::run",
                "ureq::get",
                "ureq::post",
                "ureq::put",
                "ureq::delete",
                "ureq::head",
                "ureq::options",
                "ureq::connect",
                "ureq::patch",
                "ureq::trace",
                "ClientConfig::builder",
                "client_tls",
                "tungstenite::client",
                "tungstenite::connect",
                "connect_with_config",
                "client_with_config",
                "ClientHandshake",
                "from_raw_socket",
                "from_partially_read",
                "loopback_insecure",
                "TcpStream::connect",
                "#[cfg(test)]",
                "#[cfg(all(test,",
            ],
        },
        why: "walks every member src/**.rs (twice) for a hand-built ureq agent or a default-agent request, rustls client config, tungstenite handshake or own dial or bare TcpStream dial outside crates/vike-transport/src against DECLARED, and the loopback-insecure callers against their pins (test-module files exempt via cfg attrs); guards the one network layer, decision 0299; 3.1 test-s (1.7 + 1.3, the CI box lane 2026-11-22)",
    },
    GateTrigger {
        gate: "venue_connection_sites_gate",
        links: &["vike-model", "vike-utility", "vike-venues"],
        trigger: Trigger::On {
            paths: &["crates/bridges/", "crates/vike-bridge-core/src/websocket_session/"],
            suffixes: &[],
            tokens: &[],
        },
        why: "Every .rs under crates/bridges (no bare tungstenite dial) and its production src (a file stepping a ReconnectBackoff is a venue_connection OwnLoop/NativeSession site, both ways; every reporting venue writes the one link cell, by its path_report; the table is linked), plus the shared pumps' definitions and their stream link; 2.0 test-s.",
    },
    GateTrigger {
        gate: "wallet_frame_venues_gate",
        links: &["vike-model"],
        trigger: Trigger::On { paths: &["crates/bridges/"], suffixes: &[], tokens: &[] },
        why: "Reads only crates/bridges/*/Cargo.toml and every .rs under crates/bridges/*/src to derive which venues receive a live wallet frame; 6.0 test-s.",
    },
    GateTrigger {
        gate: "confirm_forwarded_gate",
        links: &["vike-utility", "vike-venues"],
        trigger: Trigger::On { paths: &["crates/bridges/"], suffixes: &[], tokens: &[] },
        why: "Reads every .rs under crates/bridges/*/src (a bridge calling .with_confirm( must define fn confirm( in each production impl ExecutionClient) and asks vike_venues' order-client-id lookup column, linked (a looks_up venue needs such a bridge); about 0.5 test-s (estimated, not yet measured).",
    },
    GateTrigger {
        gate: "submit_age_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &["crates/bridges/"], suffixes: &[], tokens: &[] },
        why: "Reads every .rs under crates/bridges/*/src (an arm over a Submit command names its queue stamp and asks too_old_to_send, or sits in a file that says why not); about 0.5 test-s (estimated, not yet measured).",
    },
    GateTrigger {
        gate: "live_mount_line_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "Cargo.toml",
                "crates/bridges/",
                "crates/vike-model/src/venues/mod.rs",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "Reads the root [workspace].members, crates/bridges/*/Cargo.toml and */src .rs mount files, and the compiled-in vike_model::VENUES; 1.8 test-s.",
    },
    GateTrigger {
        gate: "polymarket_egress_declared_gate",
        links: &["vike-utility"],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "Derives the vike-polymarket dependency closure from EVERY workspace manifest and reads the binaries/sources of whichever crates that closure contains, so any manifest or .rs edit can move it; 0.7 test-s.",
    },
    // ---- gui ----  (the three GUI rows below are sound ONLY with the companion drift check; fallback rows follow)
    GateTrigger {
        gate: "ui_glyph_coverage",
        links: &["vike-ui-theme", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-account-window/src/",
                "crates/vike-app-core/src/",
                "crates/vike-calendar/src/",
                "crates/vike-chart/src/",
                "crates/vike-account-manager/src/",
                "crates/vike-data-manager/src/",
                "crates/vike-desktop/src/",
                "crates/vike-news/src/",
                "crates/vike-order-entry/src/",
                "crates/vike-studio/src/",
                "crates/vike-ui-theme/",
                "assets/fonts/",
                "Cargo.lock",
                "crates/vike-utility/src/libm_walk.rs",
                "crates/vike-ops/tests/",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &["FontDefinitions", "set_fonts"],
        },
        why: "Prints every non-ASCII literal of the egui crates' src/ against the bundled fonts (assets/fonts, vike-ui-theme, the egui pin in Cargo.lock) and bans FontDefinitions::default()/.set_fonts( in any .rs under crates/ (the two tokens); 12.0 test-s.",
    },
    GateTrigger {
        gate: "ui_literal_ratchet",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-account-window/src/",
                "crates/vike-app-core/src/",
                "crates/vike-calendar/src/",
                "crates/vike-chart/src/",
                "crates/vike-account-manager/src/",
                "crates/vike-data-manager/src/",
                "crates/vike-desktop/src/",
                "crates/vike-news/src/",
                "crates/vike-order-entry/src/",
                "crates/vike-studio/src/",
                "crates/vike-ui-theme/ui-theme.toml",
                "crates/vike-utility/src/libm_walk.rs",
                "crates/vike-ops/tests/",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &[],
        },
        why: "Counts raw colours, literal sizes, weights, spacing and strokes in the egui crates' src/ (theme crate excluded) against per-file pins and the [[weight_use]] ids of vike-ui-theme/ui-theme.toml; scope derived from manifests; 22.2 test-s.",
    },
    GateTrigger {
        gate: "sentinel_fold_ratchet",
        links: &["vike-utility", "xtask"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-chart/src/",
                "crates/vike-studio/src/",
                "xtask/src/",
                "crates/vike-utility/src/libm_walk.rs",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &[],
        },
        why: "Pins every sentinel-seeded fold in the egui_plot crates' src/ (scope = manifests declaring egui_plot) and asserts via xtask::ci::selection/tables::roster that a plot-crate change still selects vike-ops; 5.1 test-s.",
    },
    GateTrigger {
        gate: "studio_backtest_key_reach_gate",
        links: &["vike-model", "vike-utility"],
        trigger: Trigger::On {
            paths: &[
                "crates/vike-studio/",
                "crates/vike-desktop/",
                "crates/vike-app-core/",
                "crates/vike-config/src/settings/",
                "crates/vike-ops/tests/",
                "crates/vike-utility/src/libm_walk.rs",
                "crates/vike-model/src/scan",
            ],
            suffixes: &[],
            tokens: &["BACKTEST_KEY", "backtest_key", "hub_keys", "connect_authed"],
        },
        why: "Text-scans all .rs under crates/ for the retired Studio backtest key coming back (tokens), Studio's one plane-guarded Write dial, its one device-key seeding and the desktop crates' one HubKeys construction; 17.1 test-s.",
    },
    GateTrigger {
        gate: "studio_tunnel_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                "justfile",
                "scripts/studio.ps1",
                "docs/ops/backtesthub.md",
                "crates/vike-strategy-builder/src/builder.rs",
                "crates/vike-strategy-builder/src/builder_tests.rs",
                "crates/vike-strategy-builder/src/client.rs",
                "crates/vike-config/src/config.rs",
                "crates/vike-config/src/config_tests",
                "crates/vike-tradehub/src/server",
                "crates/vike-studio/src/backend/backtesthub/",
                "crates/vike-studio/src/studio",
                "crates/vike-app-core/src/backend/registry.rs",
                "crates/vike-app-core/src/backend/registry_tests.rs",
                "crates/vike-app-core/src/backend/connection.rs",
                "crates/vike-client/src/attach.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "Compares the justfile studio recipes, scripts/studio.ps1 and docs/ops/backtesthub.md against the one connect (vike-client attach.rs) and the bind-port constants and dial-default witness files; closed read-set; 0.4 test-s.",
    },
    GateTrigger {
        gate: "ci_excluded_gui_shell_ratchet",
        links: &["xtask"],
        trigger: Trigger::On {
            paths: &["crates/vike-desktop/", "xtask/src/"],
            suffixes: &[],
            tokens: &[],
        },
        why: "Ratchets code lines of every .rs in crates/vike-desktop (tests/ skipped) and asserts via xtask::ci that vike-desktop stays in EXCLUDE_FROM_CI and a main.rs-only change still selects vike-ops; 0.3 test-s.",
    },
    // ---- docs ----
    GateTrigger {
        gate: "citation_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &["Cargo.lock"],
            suffixes: &[".rs", ".md", ".toml", ".sh", ".py", ".java", ".kts", ".yml", ".yaml"],
            tokens: &[],
        },
        why: "walks every file in the tree (index), reads comments/literals of every .rs under a workspace root, every authoritative .md and every .github/**/*.yml for `path`'s `SYMBOL`, path:NNN and \"Heading\" citations; a symbol rename, a deleted/renamed/added file of a cited extension or a moved heading reddens it; 26.11 s",
    },
    GateTrigger {
        gate: "unrun_command_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &["Cargo.toml", "Cargo.lock"],
            suffixes: &[".rs", ".md"],
            tokens: &[],
        },
        why: "harvests command-plus-claim pairs from every authoritative .md and every .rs comment (corpus from root Cargo.toml workspace tables) and RUNS 11 `git grep`/`git ls-files` rows whose answers (crate-page count, symbol rosters) move with any .rs/.md add/remove/rename; 31.42 s",
    },
    GateTrigger {
        gate: "skills_gate",
        links: &["vike-paths"],
        trigger: Trigger::On {
            paths: &[
                "skills/",
                "scripts/skills/",
                "scripts/gen_skills.sh",
                "crates/vike-mcp/tests/fixtures/tool_facts.tsv",
                "crates/vike-trader/tests/fixtures/skill_facts.tsv",
                "crates/vike-paths/src/scratch.rs",
                "crates/vike-paths/src/scratch_tests.rs",
            ],
            suffixes: &[],
            tokens: &["skills", "Skills", "SKILLS", "procedures", "Procedures", "PROCEDURES"],
        },
        why: "re-renders skills/ with gen_skills.sh from its templates + the 2 committed facts files (each held equal to its crate by a test there) and compares bytes; plus a git-ls-files scan for a written skill-count (an added line naming skills/procedures); 5.83 s",
    },
    GateTrigger {
        gate: "errors_table_gate",
        links: &["xtask"],
        trigger: Trigger::On {
            paths: &["crates/vike-mcp/src/refusals.json"],
            suffixes: &[".rs", "Cargo.toml"],
            tokens: &[],
        },
        why: "re-renders crates/vike-errors-table/src/generated/table.rs and crates/vike-mcp/src/refusals.json from every error_enum! table under crates/ (xtask::errors_table, a text lexer: any .rs can add or change a table; a Cargo.toml names a catalog row's crate) and compares bytes; unmeasured",
    },
    GateTrigger {
        gate: "decision_index_gate",
        links: &[],
        trigger: Trigger::On { paths: &["docs/decisions/"], suffixes: &[], tokens: &[] },
        why: "reads only docs/decisions/ (README.md index rows vs every NNNN-*.md Status line, flat and recursive walk); 0.20 s",
    },
    GateTrigger {
        gate: "one_authority_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &[".md"], tokens: &[] },
        why: "walks every .md in the tree (minus superpowers/research/content/skills trees it excludes itself) for an (identifier, number) fact spelled in two authoritative pages; 3.64 s",
    },
    GateTrigger {
        gate: "root_claude_md_size_gate",
        links: &[],
        trigger: Trigger::On { paths: &["CLAUDE.md"], suffixes: &[], tokens: &[] },
        why: "measures the byte size of the root CLAUDE.md against a ratchet in its own source (both directions); 0.04 s",
    },
    GateTrigger {
        gate: "book_text_gate",
        links: &[],
        trigger: Trigger::On { paths: &["content/book/"], suffixes: &[], tokens: &[] },
        why: "the book's pages under content/book/: Rust blocks only include listings (anchors exist), every Listing N.M exists, spelling against content/book/spelling/; not yet measured",
    },
    GateTrigger {
        gate: "superpowers_index_gate",
        links: &[],
        trigger: Trigger::On { paths: &["docs/superpowers/"], suffixes: &[], tokens: &[] },
        why: "docs/superpowers/README.md rows and counts vs the .md stems in docs/superpowers/plans and /specs; 0.09 s",
    },
    GateTrigger {
        gate: "user_strategy_surface_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                "Cargo.toml",
                "Cargo.lock",
                "crates/vike-rust-strategy/template/Cargo.toml.in",
                "crates/vike-rust-strategy/template/lib.rs.in",
                "crates/vike-strategy-builder/src/render.rs",
                "crates/vike-trader/src/cmd/init/content/",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "parses the strategy file template and the root manifest (the hand-copied `toml`/`libm` pins) and states every template [dependencies] row; reads the template's lib.rs, the builder's renderer and the init scaffolds as text; toml-crate semantics matter; 0.07 s",
    },
    GateTrigger {
        gate: "docs_constants_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", ".md"], tokens: &[] },
        why: "CLAIMS table pins a documented default (7 authoritative pages) to a literal in ~10 .rs files; suffixes rather than the table's file list so a new CLAIMS row cannot outrun its trigger; 0.22 s",
    },
    GateTrigger {
        gate: "kill_switch_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &[],
            suffixes: &[".rs", ".toml", ".md", ".sh", ".service"],
            tokens: &[],
        },
        why: "ROWS name ~40 symbols in ~40 .rs/.toml/.service files and docs/ops/kill-switches.md cites arbitrary repo paths (crates/ docs/ deploy/ scripts/ fixtures/), all must resolve; suffixes cover the dynamic cite set; 0.12 s",
    },
    GateTrigger {
        gate: "mcp_instructions_gate",
        links: &[],
        trigger: Trigger::On { paths: &[], suffixes: &[".rs", "Cargo.toml"], tokens: &[] },
        why: "reads crates/vike-mcp/src/instructions.rs + vike-agent-evaluation/src/evaluation/cases.rs, root Cargo.toml members, every member Cargo.toml ([[bin]]/name) and stats src/main.rs + lists src/bin/*.rs; .rs covers the infix src/bin; 0.06 s",
    },
    // ---- ci ----
    GateTrigger {
        gate: "ci_slowest_tests_gate",
        links: &["vike-paths"],
        trigger: Trigger::On {
            paths: &[
                "scripts/ci_slowest_tests.sh",
                ".config/nextest.toml",
                ".github/workflows/ci.yml",
                ".github/actions/rust-ci-setup/action.yml",
                "Cargo.lock",
                "crates/vike-paths/src/scratch.rs",
                "crates/vike-paths/src/scratch_tests.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "runs scripts/ci_slowest_tests.sh on planted JUnit and reads nextest.toml [profile.ci.junit], ci.yml's `test` job steps and rust-ci-setup/action.yml for wiring; 0.61 s",
    },
    GateTrigger {
        gate: "lane_script_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &["scripts/prod2_lane.sh", "scripts/prod2_lane_selftest.sh"],
            suffixes: &[],
            tokens: &["scripts/prod2_lane.sh"],
        },
        why: "RUNS `scripts/prod2_lane.sh --selftest --cases` as four shard tests (no workflow runs the script); the token is the justfile's the CI box/the latency box ssh lines that pipe it, which case_19 and case_32 read; 14-31 s a shard on a quiet lane, 71-218 s on one starved cpu, budget 480 s each in nextest.toml",
    },
    GateTrigger {
        gate: "latency_contention_gate",
        links: &["vike-model"],
        trigger: Trigger::On {
            paths: &[
                "scripts/latency_contention.sh",
                ".github/workflows/ci.yml",
                "crates/vike-model/src/test_support/",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "extracts and EXECUTES the `Latency gate` step's shell from ci.yml against planted observations, plus latency_contention.sh --selftest and structural pins on both files; 3.59 s",
    },
    GateTrigger {
        gate: "pr_queue_gate",
        links: &[],
        trigger: Trigger::On {
            paths: &[
                ".github/workflows/queue.yml",
                "scripts/pr_freshness.sh",
                "scripts/pr_freshness_selftest.sh",
                "scripts/pr_merge.sh",
                "scripts/pr_merge_selftest.sh",
                "scripts/pr_queue.sh",
                "scripts/pr_queue_selftest.sh",
            ],
            suffixes: &[],
            tokens: &[],
        },
        why: "queue.yml held by its code lines (triggers, token, checkout, secret line, no store names) and `--selftest` of scripts/pr_queue.sh, pr_merge.sh, pr_freshness.sh (+ their *_selftest.sh); NOT in times.txt, measure it",
    },
    // ---- container_deploy ------------------------------------------------------------------------------------------------
    GateTrigger {
        gate: "container_image_gate",
        links: &[],
        why: "reads deploy/docker/*, the image staging script + its selftest (RUNS both selftests), the release workflows, crates/vike-backend/src/main.rs TOOLS, REMOVED_ENV table, tradehub config.rs, the ops page, and runs `cargo metadata --no-deps` for the one bin name crates/vike-backend builds; 53.1 s",
        trigger: Trigger::On {
            paths: &[
                "deploy/docker/",
                "deploy/sbin/vike-image-build",
                "scripts/release_container_image.sh",
                "scripts/release_container_image_selftest.sh",
                "crates/bridges/fxcm/scripts/",
                "crates/bridges/fxcm/FCSDK.linux.sha256",
                "crates/vike-backend/",
                "crates/vike-config/src/removed",
                "crates/vike-tradehub/src/config.rs",
                "docs/ops/tradehub-container.md",
                ".github/workflows/release.yml",
                ".github/workflows/release-image.yml",
                // cargo metadata --no-deps: the workspace table, the two crates the toolchain smoke copy requires, cargo config, and the
                // toolchain (the test text-scans cargo's JSON field order, so a cargo bump can redden it)
                "Cargo.toml",
                "crates/vike-strategy-builder/Cargo.toml",
                "crates/vike-rust-strategy/Cargo.toml",
                ".cargo/",
                "rust-toolchain.toml",
            ],
            suffixes: &[],
            tokens: &["[[bin]]", "autobins"],
        },
    },
    GateTrigger {
        gate: "multicall_gate",
        links: &[],
        why: "reads every .rs directly under crates/vike-backend/src, crates/vike-backend/Cargo.toml (`full` feature), release.yml, and tests/*/layer_gate.rs (TIERS row 68); 0.17 s",
        trigger: Trigger::On {
            paths: &[
                "crates/vike-backend/",
                ".github/workflows/release.yml",
                "crates/vike-ops/tests/",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "graceful_stop_pin",
        links: &[],
        why: "reads exactly 18 files: the three daemons' Cargo.toml + entry source, vike-boot Cargo.toml + src/stop.rs, the three shipped units and the backtesthub's, telegram's and the door's (every hub parks on OPERATOR_NEEDED_EXIT), the gateway's server/limits.rs (STOP_DRAIN, GATEWAY_MAX_TRADE_LEASES), vike-utility's cli.rs (the exit-code table: PLANNED_RESTART_EXIT, OPERATOR_NEEDED_EXIT), the tradehub's config.rs (the compiled default shutdown deadline), docs/ops/graceful-stop.md; 0.11 s",
        trigger: Trigger::On {
            paths: &[
                "crates/vike-datahub/Cargo.toml",
                "crates/vike-datahub/src/recorder.rs",
                "crates/vike-tradehub/Cargo.toml",
                "crates/vike-tradehub/src/tradehub_cli.rs",
                "crates/vike-gatewayhub/Cargo.toml",
                "crates/vike-gatewayhub/src/gatewayhub_cli.rs",
                "crates/vike-gatewayhub/src/server/limits.rs",
                "crates/vike-utility/src/cli.rs",
                "crates/vike-tradehub/src/config.rs",
                "crates/vike-boot/Cargo.toml",
                "crates/vike-boot/src/stop.rs",
                "deploy/vike-datahub.service",
                "deploy/vike-gatewayhub.service",
                "deploy/vike-tradehub.service",
                "deploy/vike-backtesthub.service",
                "deploy/vike-telegram.service",
                "deploy/vike-accesshub.service",
                "docs/ops/graceful-stop.md",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "deploy_layout_gate",
        links: &["vike-model", "vike-paths"],
        why: "reads every deploy/*.service + deploy/sbin/* (listing, bash -n), the ops runbook, recorder.example.toml, rust-toolchain.toml, 4 named .rs consts, vike-secrets' probe copy, the CONSUMPTION table for 2 row-gate rows, and walks crates/**/*.rs for 7 ready-banner strings (token rows); RUNS deploy/docker/vikectl (its shape, pinned per unit) against a fake docker and scripts/deploy_inbox.sh (which runs scripts/release_container_image.sh stage); 9.4 s before that",
        trigger: Trigger::On {
            paths: &[
                "deploy/",
                "scripts/deploy_inbox.sh",
                "scripts/release_container_image.sh",
                "docs/ops/recorder-deploy.md",
                "crates/vike-recorder/recorder.example.toml",
                "rust-toolchain.toml",
                "crates/vike-paths/src/state_path",
                "crates/vike-datahub/src/datahub_cli/args.rs",
                "crates/vike-datahub/src/server.rs",
                "crates/vike-config/src/config.rs",
                "crates/vike-config/src/consumed/table.rs",
                "crates/vike-secrets/src/db/probe_copy.rs",
            ],
            suffixes: &[],
            // The `.rs` reads: vikectl's `shape` row-gate rows (a `CONSUMPTION` `Consumer::At` row) and the `ready` banners must each be
            // carried by a code line, and the plant needle must be carried by none. A change makes the gate red only by
            // adding/removing such a line.
            tokens: &[
                "flags.datahub_live",
                "flags.tradehub_live",
                "vike-strategy-builder:",
                "vike-datahub:",
                "vike-gatewayhub:",
                "vike-telegram:",
                "vike-accesshub:",
                "--addr:",
                "\"ready\"",
                "deploy_layout_gate",
            ],
        },
    },
    GateTrigger {
        gate: "deploy_tool_root_gate",
        links: &["vike-paths"],
        why: "reads every deploy/**/*.sh + ibkr scripts/login.js/xkbcomp-shim.c, RUNS deploy/vike-tool-root.sh under bash and compares with vike_paths::state_path::project_bin_dir_from; 0.8 s",
        trigger: Trigger::On {
            paths: &["deploy/", "crates/vike-paths/src/state_path"],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "deploy_tool_table_gate",
        links: &[],
        why: "compares scripts/fetch_release_tools.sh TOOL_TABLE with deploy/docker/vikectl RUNTIME_TOOLS, release.yml ASSETS and release-image-assets.yml IMAGE_ASSETS, deploy.yml's inbox submission, vikectl's SDK add and install functions; holds vikectl's IBKR_SCRIPTS to git ls-files of deploy/ibkr-*, the IBKR units and the staging in deploy.yml and scripts/deploy_commit.sh; 0.05 s",
        trigger: Trigger::On {
            paths: &[
                "deploy/",
                "scripts/deploy_commit.sh",
                "scripts/fetch_release_tools.sh",
                ".github/workflows/release.yml",
                ".github/workflows/release-image-assets.yml",
                ".github/workflows/deploy.yml",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "deploy_shadowed_store_gate",
        links: &["vike-log", "vike-model"],
        why: "RUNS deploy/ibkr-gateway/{write-ibc-config,start-gateway,stop-gateway}.sh (which source deploy/vike-tool-root.sh and instance.sh; the live instance too) over a fake vike-trader, ibcstart.sh and java, RUNS deploy/ibkr-cpapi/run-login.sh's refusals, and reads/sh -n deploy/docker/entrypoint-thin.sh; ~1.5 s",
        trigger: Trigger::On { paths: &["deploy/"], suffixes: &[], tokens: &[] },
    },
    // ---- release ---------------------------------------------------------------------------------------------------------
    GateTrigger {
        gate: "api_docs_gate",
        links: &[],
        why: "reads scripts/build_api_docs.sh (+ RUNS its --selftest, which reads forbidden_tokens.ere), ci.yml, release.yml, api-docs.yml, justfile, scripts/verify_branch.sh, xtask main.rs + ci/plan.rs; 0.19 s",
        trigger: Trigger::On {
            paths: &[
                "scripts/build_api_docs.sh",
                "scripts/forbidden_tokens.ere",
                "scripts/verify_branch.sh",
                ".github/workflows/ci.yml",
                ".github/workflows/release.yml",
                ".github/workflows/api-docs.yml",
                "justfile",
                "xtask/src/main.rs",
                "xtask/src/ci/plan.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "packaging_gate",
        links: &[],
        why: "reads crates/vike-trader/Cargo.toml (binstall template) + root Cargo.toml version, release.yml, rust-ci-setup action, and the mirror/starter/fxcm/box-guard scripts; RUNS refuse_box_paths.sh over planted files and release_verify_selftest.sh; holds the justfile's release-prep/release recipes; 0.47 s",
        trigger: Trigger::On {
            paths: &[
                "crates/vike-trader/Cargo.toml",
                "crates/vike-mcp/Cargo.toml",
                "Cargo.toml",
                ".github/workflows/release.yml",
                ".github/workflows/release-image-assets.yml",
                ".github/actions/rust-ci-setup/action.yml",
                "scripts/forbidden_tokens.ere",
                "scripts/nonfree_release_assets",
                "scripts/refuse_box_paths.sh",
                "scripts/publish_mirror.sh",
                "scripts/publish_starter_data.sh",
                "scripts/release_fxcm_artifact.sh",
                "justfile",
                "scripts/release_verify.sh",
                "scripts/release_verify_selftest.sh",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "publish_book_gate",
        links: &["vike-paths"],
        why: "RUNS scripts/publish_book.sh --dry-run over the real book (the tree file by file vs the derived layout) and over a planted book (untracked and denied files stay out, a planted leak is refused); not yet measured",
        trigger: Trigger::On {
            paths: &[
                "scripts/publish_book.sh",
                "scripts/forbidden_tokens.ere",
                "content/book/",
                // ScratchDir, the test's own scratch guard
                "crates/vike-paths/src/scratch.rs",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "publish_mirror_gate",
        links: &["vike-model", "vike-paths"],
        why: "RUNS scripts/publish_mirror.sh --dry-run over the real tracked tree (ALLOW minus DENY, redacted, then forbidden-token scan), plants REDACT entries in a copy, and RUNS its --desktop and --image modes against a stand-in gh; 25.4 s",
        trigger: Trigger::On {
            paths: &[
                "scripts/publish_mirror.sh",
                "scripts/forbidden_tokens.ere",
                // the box-path guard the --desktop run copies into its checkout and runs over the staged assets
                "scripts/refuse_box_paths.sh",
                "scripts/mirror_readme.md",
                // the two executables whose redaction is the `rewritten >= 1` floor (a mode change of either alone reddens it)
                "crates/bridges/fxcm/scripts/package-fcsdk-runtime.sh",
                "crates/bridges/fxcm/scripts/provision-fcsdk.sh",
                // ScratchDir (the test's own scratch guard) and the files the tree must contain
                "crates/vike-paths/src/scratch.rs",
                "crates/vike-paths/src/scratch_tests.rs",
                "crates/vike-model/src/lib.rs",
                "server.json",
                "LICENSE.md",
            ],
            suffixes: &[],
            // Content class: a shipped file survives the mirror's redaction with a forbidden token only for these three
            // shapes (the box-name and private-network tokens have byte-identical redaction rows, so a sed pass always removes
            // them before the scan; a bare data-mount root, a service-directory prefix and the private-range prefix are the
            // survivors). They are spelled with `concat!` so this shipped file does not itself contain the spelling.
            tokens: &[concat!("/mnt", "/data"), concat!("/srv", "/vike-"), concat!("192", ".168")],
        },
    },
    GateTrigger {
        gate: "release_checkout_ref_gate",
        links: &[],
        why: "reads exactly release.yml, release-image-assets.yml, mirror-publish.yml, release-image.yml, deploy.yml (its trigger block: dispatch only), coverage.yml and .gitignore (the profile litter); RUNS release.yml's preflight steps (tag, phase, version, gate) under bash over a planted git repo and canned API answers, and EVALUATES publish's and fail-fast's if: over a truth table (decision 0176); RUNS build's git clean step and dirty-tree refusal in a throwaway repo; holds release.yml's three desktop jobs and its server-only SHA256SUMS by text, and release-image-assets.yml's copy path, with each rule's planted absence (decisions 0177, 0178); ~2 s (estimate, the pre-0176 gate measured 0.37 s)",
        trigger: Trigger::On {
            paths: &[
                ".gitignore",
                ".github/workflows/coverage.yml",
                ".github/workflows/release.yml",
                ".github/workflows/release-image-assets.yml",
                ".github/workflows/mirror-publish.yml",
                ".github/workflows/release-image.yml",
                ".github/workflows/deploy.yml",
                ".github/workflows/deploy-commit.yml",
                "scripts/deploy_commit.sh",
                "scripts/deploy_commit_selftest.sh",
                "scripts/package_strategy_source.sh",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "release_identity_gate",
        links: &[],
        why: "reads scripts/assert_release_identity.sh (+ RUNS its --selftest, git-heavy), release.yml, ci.yml `plan` job, justfile, local .github/actions chain, vike-buildinfo lib.rs + build.rs; 7.6 s",
        trigger: Trigger::On {
            paths: &[
                "scripts/assert_release_identity.sh",
                ".github/workflows/release.yml",
                ".github/workflows/ci.yml",
                ".github/actions/",
                "justfile",
                "crates/vike-buildinfo/",
            ],
            suffixes: &[],
            tokens: &[],
        },
    },
    GateTrigger {
        gate: "release_fxcm_artifact_gate",
        links: &["vike-model"],
        why: "reads+RUNS the whole release pipeline: every .github/workflows/*.yml and deploy/sbin + sudoers.d listing, deploy/docker/vikectl's shim row and SDK record, release scripts, fxcm build.rs/loader.rs/packager, and walks EVERY crates/**/Cargo.toml for [[bin]] required-features; 9.9 s",
        trigger: Trigger::On {
            paths: &[
                ".github/workflows/",
                "deploy/sbin/",
                "deploy/sudoers.d/",
                "deploy/docker/vikectl",
                "scripts/release_fxcm_artifact.sh",
                "scripts/fetch_release_tools.sh",
                "scripts/release_container_image.sh",
                "scripts/refuse_box_paths.sh",
                "scripts/forbidden_tokens.ere",
                "crates/bridges/fxcm/build.rs",
                "crates/bridges/fxcm/src/transport/loader.rs",
                "crates/bridges/fxcm/scripts/",
                "crates/bridges/fxcm/FCSDK.linux.sha256",
            ],
            suffixes: &["Cargo.toml"],
            tokens: &[],
        },
    },
];
