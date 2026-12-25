//! `vike-ops` — the headless-usable **off-fold operations layer**.
//!
//! Everything here was extracted verbatim from `vike-app-core` (plus one file from
//! `vike-account-manager`) for ONE dependency reason: `vike-tradehub`, the headless daemon that runs on
//! the production trading box, used exactly three of these modules and paid for the ENTIRE egui
//! widget stack to get them — `egui`, `egui_plot`, `epaint`, `epaint_default_fonts`, `vike-chart`,
//! `vike-order-entry`, `vike-ui-theme`, `vike-account-manager`, `vike-data-manager` — through
//! that single edge. The cost is not CI minutes; it is daemon build time, binary size, and the
//! `cargo deny` supply-chain audit surface on the box that signs real orders.
//!
//! So the rule for this crate is a hard one: **no egui, ever.** Its whole normal dependency set is
//! empty in a default build (`proc-macro2` and `vike-model` are optional, for the test-only helpers
//! declared below; the per-platform stop-signal pair — `signal-hook` under `cfg(unix)`, `ctrlc` under
//! `cfg(windows)` — left with `stop` for `vike-boot`) — which is what lets it sit at tier `leaf`
//! (15) under every daemon and the light CLI alike.
//! (It named `vike-core`/`vike-execution`/`vike-data`/`vike-alerting`/`vike-bridge-core` and more until
//! 2026-09-26; each left with the module that used it, the last being the docs-data exporter, now
//! `crates/vike-docs`.) A module that needs to draw belongs in
//! `vike-app-core`, not here. The second rule follows the first: everything here is **off-fold** —
//! nothing here ever sits in the `vike-core` hot fold that the `p99 < 10µs` gate protects, and the
//! core names no part of this crate. ⚠ It said everything here "consumes the published
//! `CoreSnapshot`/event/journal streams" until 2026-09-28; no module here has consumed any of them
//! since `journal_mat` left on 2026-09-25. The snapshot's readers are `vike-tradehub`'s (its
//! summary, alert mount and observe publisher) and the journal's is the tradehub's execution-stream
//! publisher.
//!
//! Every module below has ONE path: `vike_ops::…`. ⚠ `vike-app-core` re-exported them under their
//! historical `vike_app_core::…` paths until 2026-09-28 (the 2026-09-18 ruling deleted that second
//! name); `::journal_mat::…` and `::alerting::…` had already left it on 2026-09-25 — the first was
//! deleted with the journal materializer (decision 0295), the second is the `vike-alerting` crate.
//!
//! - ⚠ `alerting` — **GONE from this crate since 2026-09-25.** It was a verbatim re-export of the
//!   **`vike-alerting`** crate, kept so historical `vike_ops::alerting::…` paths resolved; its last
//!   consumer names that crate directly now. Read it at `crates/vike-alerting/src/lib.rs`: a
//!   persisted rule model (price-cross/level,
//!   indicator threshold, and event/status-driven triggers — fills, order-rejected, drawdown latch,
//!   feed Degraded, recon alert, fill-rate breaker, Polymarket resolution), a PURE evaluator, and a
//!   delivery seam (in-process toast buffer + optional Telegram/webhook POST over the existing
//!   `ureq`+rustls stack, secrets redacted). A strict OFF-FOLD consumer of the published
//!   `CoreSnapshot`/event stream; inert + byte-identical when no
//!   rules are configured. It moved OUT into its own crate because its rule/delivery/persist half
//!   needs no vike crate at all, and a standalone watchdog binary (page when an external recorder
//!   stops writing) should not link `vike-core` -> `vike-execution` -> `vike-model` to send a message.
//!   No window edits rules: no GUI crate links `vike-alerting`, and the daemon reads its rules from
//!   the `alerts.json` file `crates/vike-tradehub/src/tradehub_cli/paths.rs`'s `alerts_path` names.
//!   ⚠ This said "The egui window that edits rules lives in `vike-app` (an explicit follow-up)"
//!   until 2026-09-28; that follow-up was never built.
//! - ⚠ `feed_status` — **GONE from this crate since 2026-09-23.** It was a verbatim re-export of
//!   **`vike_model::feed_status`**: the pure live-connection model (`DataClientConnectionState`,
//!   and `DataClientStatus`, the state set beside the words) each bridge's market feed produces, which
//!   `crates/vike-tradehub/src/reconcile_config.rs`'s `health_from_feed_status` folds into
//!   `ReconcileHealth`. The module landed here first (down from the egui `vike-account-manager` crate, so
//!   the headless daemon could reach it without egui), but this crate was only ever the lesser of
//!   two wrong homes: the file had ZERO deps, and the egui side was linking
//!   `vike-core`/`vike-data`/`vike-alerting` through this crate to get at it. It moved down to the
//!   bottom layer on 2026-08-02, and the re-export that kept `vike_ops::feed_status::…` resolving
//!   was deleted on 2026-09-23 with `reconcile_config`, its last user — consumers name
//!   `vike_model::feed_status` directly. ⚠ This bullet described that re-export as present, as an
//!   intra-doc link, until 2026-09-28.
//! - ⚠ `docs_data` — **GONE from this crate since 2026-09-26**, and a crate of its own:
//!   `crates/vike-docs` (the renderer is its `src/lib.rs`, the `docs_data` bin and
//!   `tests/docs_data_gate.rs` moved with it). It renders the CI-gated per-venue capability tables
//!   into the docs-data release assets, and it was the only module here naming anything above the
//!   vocabulary floor — `vike-bridge-core`'s TIF table, the strategy registry, the reconcile
//!   policies, the hist store's layouts — so its departure is what took this crate from rank 50 to
//!   tier `leaf`.
//! - ⚠ `journal_mat` — **GONE from this crate since 2026-09-25**: the off-path journal materializer,
//!   vike-journal's until 2026-10-11 and the datahub's until 2026-11-18, when the tradehub's
//!   execution stream replaced it (decision 0295). The `kind=exec_fill`/`kind=exec_order` series the
//!   tearsheet reads are written by that stream's sink in the datahub.
//! - ⚠ `live_lock`, `shutdown`, `stop` — **GONE from this crate since the wave-5 move**, and
//!   `vike_boot::live_lock`, `vike_boot::shutdown` and `vike_boot::stop` now
//!   (`crates/vike-boot/src/live_lock.rs`, `crates/vike-boot/src/shutdown.rs`,
//!   `crates/vike-boot/src/stop.rs`; their tests moved with them): the one-live-process-per-account
//!   lock, the bounded teardown and the one stop flag, beside the startup sequence in the crate
//!   that is the process lifecycle. The per-platform signal pair (`signal-hook`, `ctrlc`) went
//!   with `stop`.
//! - ⚠ `reconcile_config` — **GONE from this crate since 2026-09-23.** The bullet is kept as a
//!   departure note rather than deleted: the module is cited from some fifty files across this
//!   tree, and a reader arriving from one of them is better served by being told where it went
//!   than by finding nothing. It is `crates/vike-tradehub/src/reconcile_config.rs` now — the
//!   reconcile seam (`build_reconcile_config` + `health_from_feed_status`, over the settings rows since
//!   decision 0111). It sat HERE on the stated ground that its gate
//!   is "called once by each live root so the GUI and the daemon cannot answer differently".
//!   There is ONE live root since the desktop lost its local core (#1610), and MEASURED on the day
//!   it moved it had exactly ONE code caller — that daemon's own CLI — so the module that was
//!   shared was shared with nobody.
//! - ⚠ `scan` — **GONE from this crate since 2026-10-08**, and `vike_model::scan` now (behind that
//!   crate's `test-support` feature, decision 0074's `libm_walk` precedent): the pure source scanner
//!   behind the settings-registry gate and the other source-reading gates. It had no production
//!   caller — every consumer was a gate test — so a gate in any crate can take it as a
//!   dev-dependency without taking this crate. The filesystem walk stays in this crate's
//!   `tests/settings_secrets/settings_registry.rs`.
//! - ⚠ `settings` — **GONE from this crate since 2026-10-12**, and `vike_config::settings` now
//!   (`crates/vike-config/src/settings.rs`; decision 0085's Verdict 3, the half 0108 left): the
//!   verbatim, machine-gated registry of every environment variable this workspace reads. It had
//!   one production caller family (`vike-trader`'s `config show` and `secrets set`) and no runtime
//!   consumer; its gate stays here, in `tests/settings_secrets/settings_registry.rs`.

// The gates' shared helpers, compiled ONCE here and linked by every gate binary (`use vike_ops::repo;`)
// instead of `#[path]`-included into each one, which compiled them once per binary (the owner's
// 2026-10-31 order: no duplicated test code). `test-support` only, and the files stay in `tests/common/`:
// the public mirror withholds `crates/vike-ops/tests` (`scripts/publish_mirror.sh`'s DENY), so its default
// build names them in no compiled item. They stay at their paths for the crates that still `#[path]`-include
// one (xtask, vike-datahub, vike-tradehub, ...). Each file's `//!` is its contract.
#[cfg(feature = "test-support")]
#[path = "../tests/common/book_numbering.rs"]
pub mod book_numbering;
#[cfg(feature = "test-support")]
#[path = "../tests/common/mod.rs"]
pub mod common;
#[cfg(feature = "test-support")]
#[path = "../tests/common/config_tokens.rs"]
pub mod config_tokens;
#[cfg(feature = "test-support")]
#[path = "../tests/gui/gui_crates/mod.rs"]
pub mod gui_crates;
#[cfg(feature = "test-support")]
#[path = "../tests/common/manifest.rs"]
pub mod manifest;
#[cfg(feature = "test-support")]
#[path = "../tests/common/repo.rs"]
pub mod repo;
#[cfg(feature = "test-support")]
#[path = "../tests/common/report.rs"]
pub mod report;
#[cfg(feature = "test-support")]
#[path = "../tests/common/rust_text.rs"]
pub mod rust_text;
#[cfg(feature = "test-support")]
#[path = "../tests/common/source_sites.rs"]
pub mod source_sites;
#[cfg(feature = "test-support")]
#[path = "../tests/common/strip.rs"]
pub mod strip;
#[cfg(feature = "test-support")]
#[path = "../tests/common/test_module_names.rs"]
pub mod test_module_names;
#[cfg(feature = "test-support")]
#[path = "../tests/common/unit_text.rs"]
pub mod unit_text;

// ⚠ No feature gates any PRODUCTION code here any more (`test-support` above gates test helpers only).
// A `full` feature (DEFAULT) gated the OPERATIONAL half
// — everything that named a vike type — so `vike-trader` could take this crate with
// `default-features = false` and read `SETTINGS` for `vike-trader config show` without linking
// vike-core/vike-execution/vike-data. Its last module left on 2026-09-25 and the feature was deleted on
// 2026-09-26 together with `docs-data`, whose module is `crates/vike-docs` now. What is left —
// `settings` — is the whole crate in every build, and it
// is what `vike-trader` always linked; the lightness is structural now rather than a feature being off.

// ⚠ `pub use vike_alerting as alerting;` stood here until 2026-09-25 and is DELETED, not re-pointed.
// It was a continuity re-export for consumers that kept naming `vike_ops::alerting::…`, and by the
// end it had exactly ONE: `vike-tradehub`, which held no direct edge of its own. MEASURED the day
// it went: this crate used the dependency in ZERO lines of code — the `pub use` was the only line
// naming it, and the three `krate: "vike-alerting"` rows in `settings.rs` are registry DATA that
// stay valid whatever this manifest says, because the scanner walks the whole `crates/` tree.
// The daemon names `vike-alerting` directly now, and this crate dropped the dependency, which sat
// under its `full` feature (itself deleted on 2026-09-26) — which also took `ureq` out of its
// graph, the ONE chain `cargo tree -i` reported.

// ⚠ `pub use vike_model::feed_status;` stood here and is DELETED, not re-pointed. Its own note
// named its last user: "including this crate's own `crate::feed_status::…` in
// `reconcile_config`" — and that module left on 2026-09-23. MEASURED the same day: zero callers
// outside this crate, so the continuity it provided was continuity for nobody. `vike-tradehub`
// names `vike_model::feed_status` directly, which is the canonical path and the only one now.

// ⚠ `#[cfg(feature = "docs-data")] pub mod docs_data;` stood here until 2026-09-26. It is
// `crates/vike-docs/src/lib.rs` now — see the module list above for why it left.
// ⚠ `pub mod journal_mat;` stood here until 2026-09-25. It sat
// here because this crate could name BOTH the WAL and `vike-data`; the WAL became its own crate on
// 2026-09-23, so the module whose whole job is reading it went to live with it — on 2026-10-11
// on to the store's one writer process, vike-datahub (decision 0084) — and it was deleted on
// 2026-11-18 for the tradehub's execution stream (decision 0295).
// ⚠ `pub mod reconcile_config;` stood here until 2026-09-23. It is
// `crates/vike-tradehub/src/reconcile_config.rs` now, because the reason it was SHARED stopped
// being true: the gate was "called once by each live root so the GUI and the daemon cannot answer
// differently", and there is ONE live root since the desktop lost its local core (#1610). It had
// exactly one code caller, in that daemon's own CLI.
// ⚠ An earlier draft of this note ended "Its departure is also what takes `vike-core` and
// `vike-execution` out of this crate's graph." That is FALSE as written, and it was never measured.
// MEASURED 2026-09-23, after the move: `journal_mat` names `vike_core` at 12 CODE sites and
// `vike_execution` at four of its own, and `docs_data` names `vike_execution` too — so both edges stay
// exactly where they were. What this move changes is ONE module's home, not this crate's
// dependency closure.
// ⚠ It is worth saying what WOULD change it, because the answer is close and a later reader
// will ask: all twelve of those `vike_core` sites are `vike_core::journal::…`, and a sibling branch
// moves that module into its own `vike-journal` crate. With both landed, `journal_mat` reads
// `vike_journal::` and the ONLY other `vike_core` CODE use in this crate was `reconcile_config`'s
// `use vike_core::{ReconcileConfig, ReconcileHealth}` — which is exactly what left here. So the vike-core
// edge does become droppable, by the two changes TOGETHER and by neither alone. Do not drop it on
// the strength of this note: measure the tree you are standing in.
// ⚠ It HAS been dropped, and by measurement: `journal_mat` left for `vike-journal` on 2026-09-25
// (#2167), which re-counted zero `vike_core` code sites here and took the edge out of
// `[dependencies]`; since 2026-09-26 this crate names `vike-model` alone. The two paragraphs above
// are kept for their method — they describe an edge that no longer exists.
