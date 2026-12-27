//! **Hot-reload classification + the tick-side apply seam** (split-plane REQ-7 v2).
//!
//! The write half (`vike_config::set_setting`, lowered by
//! `crates/vike-tradehub/src/server/settings.rs`'s `apply_set_setting`) landed restart-to-apply for every
//! key. This module is the v2 follow-up: it classifies every `config` / `preferences` / `flags`
//! key into HOT-SAFE (the running daemon can apply it) vs RESTART-REQUIRED, and carries the
//! machinery that performs a hot apply — off the wire thread, off the core fold, on the daemon's
//! existing periodic summary tick.
//!
//! # The classification table ([`CLASSIFICATION`])
//!
//! One row per key, the per-venue-capability-map discipline: a key's row is always NAMED, even
//! when its value equals the conservative default, because the named row proves it was CLASSIFIED
//! rather than forgotten. Exhaustiveness is machine-checked against
//! `vike_config::provenance::setting_keys` (the same authority `config show` renders from), so a
//! NEW settings key reddens this module's tests until it is classified. The idiom: the class that
//! GRANTS power carries the written justification — every [`HotReloadClass::Hot`] row states, at the row, why applying it live is safe.
//!
//! **`policy` is NEVER hot, by construction rather than by rows**: [`classify`] answers
//! [`HotReloadClass::Restart`] for the `policy` section before the table is consulted, so no future row
//! can make a risk ceiling hot-appliable. That is the sealed-policy doctrine —
//! `docs/decisions/0005-settings-split-by-authority.md`: policy deliberately has FEWER apply
//! paths than everything else, and a ceiling a remote peer could hot-lower today is a ceiling the
//! same peer could hot-RAISE tomorrow. A policy edit commits its row (bounded by the loader; the
//! typed confirm that used to sit at the server arm is deleted for every key,
//! `docs/decisions/0086` point 7) and takes effect on the next boot, full stop.
//!
//! # The apply seam, and why the tick
//!
//! A hot write does NOT apply on the server's connection thread. The accepted write enqueues an
//! apply job ([`HotReloadApplyHandle::request_apply`]) and BLOCKS (bounded, [`HOT_APPLY_DEADLINE`])
//! while the daemon's existing periodic summary tick — the same off-fold thread that prints the
//! stdout summary and drives alerting — drains the queue ([`HotReloadApplyTicker::drain`]) and executes
//! the apply ([`HotReloadLogLevelApplier`]). One thread owns every runtime mutation, so two concurrent
//! `SetSetting`s cannot race an apply, and nothing new ever touches the core fold.
//!
//! The wire contract stays honest by construction: `Response::SettingsWritten.restart_required`
//! is `false` ONLY when the tick confirmed the apply executed within the deadline. A timeout, a
//! failed apply, a daemon without the seam wired (`SettingsShowSource.hot: None`) and a
//! restart-class key all answer `true` — which is always SAFE (the write is on disk and the next
//! boot loads it; the operator restarts and loses nothing). The one residual: an apply that lands
//! AFTER the deadline was already reported as restart-required — conservative, never false the
//! other way.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::Duration;

use vike_config::SettingsSection;

/// How long an accepted hot write waits for the summary tick to confirm the apply. The tick
/// drains on every WAKE of its loop (≤100 ms granularity — `main.rs`'s summary thread sleeps in
/// small steps so `stop` is prompt), so two seconds is an order of magnitude of headroom, while
/// still bounding how long a `SetSetting` peer can be held on a stalled tick.
pub const HOT_APPLY_DEADLINE: Duration = Duration::from_secs(2);

/// One key's verdict: may the RUNNING daemon apply it, or does it wait for the next boot?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotReloadClass {
    /// The daemon applies the new value live, on the summary tick. `reason` is the WRITTEN
    /// argument for why that is safe — required at the row.
    Hot {
        /// Why applying this key live is safe: what performs the apply, and why no thread,
        /// socket, mount or risk decision depends on the boot-time value.
        reason: &'static str,
    },
    /// The write lands on disk; the running daemon keeps its boot-time value. The conservative
    /// default for every key whose boot-time value is BUILT INTO something — a spawned thread, an
    /// opened socket, a mounted venue, a resolved path.
    Restart,
}

/// **The classification table** — one row per `config.` / `preferences.` / `flags.` key.
/// `policy.` keys are deliberately NOT rows: [`classify`] refuses the whole section first (the
/// sealed-policy doctrine, module doc). Exhaustiveness against
/// `vike_config::provenance::setting_keys` is gated by this module's tests.
pub const CLASSIFICATION: &[(SettingsSection, &str, HotReloadClass)] = &[
    // -- config: EVERY key here is resolved at boot into something the process then HOLDS —
    //    a store root the recorder opened, a log directory the appender is writing into, an
    //    address a listener is bound to, an identity a minted id already carries. Re-pointing any
    //    of them mid-flight would change where a held resource claims to live without moving the
    //    resource, so the whole section is restart-required — `datahub_advertise_addr` included:
    //    `serve` Arc<str>s it ONCE for the listener's lifetime and hands the same value into every
    //    Welcome, so a mid-flight edit would be advertised by no connection this process accepts.
    (SettingsSection::Config, "store_root", HotReloadClass::Restart),
    (SettingsSection::Config, "log_dir", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_dir", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_addr", HotReloadClass::Restart),
    // ⚠ The backtesthub's address (ruling 7), and one of the TWO config keys THIS DAEMON NEVER
    // READS — `node_addr` below is the other. `Restart` for the same reason every address here is,
    // and with the extra one that pair shares: `Hot` is a claim that THIS PROCESS APPLIES the value
    // live, and there is no applier for a key it does not consume. Its readers are the
    // `vike-backend backtesthub --addr` process that BINDS the address and the
    // `vike-trader backtest`/`sweep`/`walkforward`/`study` that DIAL it
    // (`crates/vike-config/src/config.rs`'s `Config::backtest_addr`), each taking it at its own
    // next start. It is classified rather than exempted because the table is EXHAUSTIVE over
    // the `config` keys: a key this process ignores would otherwise be reported as HOT to an
    // operator who then expects some other process to have picked it up. The write lands on disk
    // either way; what `Restart` refuses to do is tell the peer an edit took effect in a process
    // that cannot have applied it.
    //
    // ⚠ This row was written TWICE — once by ruling 7's daemon half and once by ruling 16's client
    // half, at different offsets in this array, so git merged both without a conflict. Both said
    // `Restart`, so nothing about the ANSWER changed; what a duplicate breaks is
    // `every_settings_key_is_classified_and_no_row_is_stale`'s closing `rows.len() ==
    // authority.len()`. ⚠ And it would not necessarily have broken it: `setting_keys()` carried a
    // duplicate of the SAME key from the SAME two branches, so both sides of that equality were
    // one too long and the count gate could have read green over two live defects at once. One row
    // per key, and the comment carries both halves' arguments.
    (SettingsSection::Config, "backtest_addr", HotReloadClass::Restart),
    (SettingsSection::Config, "tradehub_addr", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_advertise_addr", HotReloadClass::Restart),
    // ⚠ The daemon's SELF-REPORT override, and `Restart` for a reason worth writing down: the
    // value is folded ONCE at startup into the process-static `HubIdentityWire` that every
    // published frame carries, so a mid-flight edit would be reported by no frame this process
    // sends. The discovered half is process-static too — the route lookup answers a question about
    // the box's networking, which does not change without the daemon's own address having moved
    // under a live mount, at which point a restart is the honest response anyway.
    (SettingsSection::Config, "tradehub_advertise_addr", HotReloadClass::Restart),
    // ⚠ **The account-admin barrier DECLARATION** (`docs/decisions/0065`), and `Restart` is the
    // whole of what makes that record's named self-escalation path survivable. The value is read
    // ONCE, in `crate::hub_server`'s `account_admin_source`, before the listener exists — the
    // capability it decides is an `Option` handed to `serve`, and the bind it is CHECKED against
    // is already bound by the time any settings write could land. So a `Hot` row here could not
    // be honoured even if somebody wanted it: there is nothing mid-flight to re-decide.
    //
    // ⚠ And that is the property 0065 §3c leans on. A `SetSetting` frame carries any `config`
    // key with no server-side typed confirm (since decision 0288's 1A only an admin device may send
    // one); three things stand in the way of a remote arming and this row is the second of them — the
    // daemon cannot write its own settings directory on a shipped unit (`ProtectSystem=strict`), the
    // value is not consulted again until a restart, and using the armed surface still needs a device
    // whose ROLE is admin, which no settings write grants.
    (SettingsSection::Config, "tradehub_account_admin", HotReloadClass::Restart),
    // ⚠ `node_addr` is the OTHER of the two config keys THIS DAEMON NEVER READS (`backtest_addr`
    // above is the first) — it is a CLIENT's dial address,
    // the default for `vike-trader`'s `--node`, written on a laptop by `vike-trader backend connect` and
    // resolved by that dispatcher's boot. The tempting classification is therefore `Hot`, on the
    // ground that nothing here holds a resource derived from it, and that is exactly the wrong
    // move: `Hot` is a claim that THE DAEMON APPLIES the new value live, and there is no applier
    // for a key it does not consume. A `restart_required: false` on the wire would tell the peer
    // its edit had taken effect in this process, which is not a thing that can be true here.
    // `Restart` is both conservative AND accurate — the write lands on disk, and the reader that
    // cares is a different binary on a different box, which picks it up on its next invocation.
    (SettingsSection::Config, "node_addr", HotReloadClass::Restart),
    // `node_ack_wait_ms` is `node_addr`'s pair and the same kind of key: a CLIENT's value (how long
    // `vike-trader`'s `trade` and `mcp` wait for the node's verdict on a command), read by a different
    // binary on a different box at ITS next start, and never by this daemon. `Restart` for
    // `node_addr`'s reason above: `Hot` would claim this process applies the value live.
    (SettingsSection::Config, "node_ack_wait_ms", HotReloadClass::Restart),
    // `hub_proxy` is `node_addr`'s kind too: the CLIENT's one SOCKS5 port its hub dials go through (decision 0342),
    // read by a different binary on a different box and never by this daemon. `Restart` for `node_addr`'s reason.
    (SettingsSection::Config, "hub_proxy", HotReloadClass::Restart),
    // ⚠ `instance_origin` is restart-required TWICE OVER, and the second reason is the one that
    // makes a future "make it hot" request answerable: the tag is folded into the order client id SESSION
    // that `vike_core::CoreConfig::instance_origin` stamps once at core assembly, and a running
    // core cannot change it without breaking the very continuity the session exists for — a
    // restart RESUMES the journalled session verbatim, so even a boot does not pick a new tag up
    // until a fresh one. Hot-applying it would put two different origins on one session's ids and
    // make reconcile call this instance's own outstanding orders foreign.
    (SettingsSection::Config, "instance_origin", HotReloadClass::Restart),
    // The decision-0111 P3 rows. `Restart`, each for the section's own reason: the reconcile
    // family is built into the recon driver's `ReconcileConfig` at mount, the control rate into every
    // surface's token bucket, the pinning into threads already pinned, the snapshot cadence into the
    // journal the core opened — and the two datahub keys are another daemon's, which `Restart`
    // reports honestly (`backtest_addr`'s argument above).
    (SettingsSection::Config, "reconcile_policy", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_interval_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_audit_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_lookback_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_startup_delay_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_balance_tol_abs", HotReloadClass::Restart),
    (SettingsSection::Config, "reconcile_balance_tol_rel", HotReloadClass::Restart),
    (SettingsSection::Config, "tradehub_control_rate", HotReloadClass::Restart),
    // The observer stream's cap and compression: read once when the node server starts, into its publisher.
    (SettingsSection::Config, "observer_frames_per_second", HotReloadClass::Restart),
    (SettingsSection::Config, "observer_frame_compression", HotReloadClass::Restart),
    (SettingsSection::Config, "pin_cores", HotReloadClass::Restart),
    // Every daemon's boot reads it before its fence step (row 1.3).
    (SettingsSection::Config, "daemon_fence", HotReloadClass::Restart),
    // The research cloud's door (decision 0320): read once at THAT daemon's start, never this one's.
    (SettingsSection::Config, "accesshub_addr", HotReloadClass::Restart),
    (SettingsSection::Config, "accesshub_tls_cert", HotReloadClass::Restart),
    (SettingsSection::Config, "accesshub_tls_client_ca", HotReloadClass::Restart),
    (SettingsSection::Config, "accesshub_allowed_origins", HotReloadClass::Restart),
    // Each hub reads it once at its start into what it judges a `backtester` connection by (rows 9.1 and 9.2).
    (SettingsSection::Config, "backtester_closed_data", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_bind_addr", HotReloadClass::Restart),
    // The gatewayhub's address: another daemon's bind (and the data daemon's dial), read once at
    // THAT daemon's start — `Restart`, honestly, for `backtest_addr`'s argument above. It needs a
    // row all the same: this table's gate runs over EVERY non-policy key in the tree.
    (SettingsSection::Config, "gatewayhub_addr", HotReloadClass::Restart),
    // How long this daemon waits for the gatewayhub at START (decision 0164, D7): read once, before
    // the backend is built, so a running process has nothing to re-apply it to.
    (SettingsSection::Config, "gatewayhub_connect_wait_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_live_resident", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_md_attach_venues", HotReloadClass::Restart),
    // The data plane's per-box tuning rows (`vike-datahub`): another daemon's, read once at ITS
    // start, which `Restart` reports honestly for the reason `backtest_addr`'s argument gives. They
    // need a row here all the same: this table's gate runs over EVERY non-policy key in the tree.
    (SettingsSection::Config, "datahub_catalog_ttl_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "recorder_silent_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "recorder_tick_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "recorder_flush_max_rows", HotReloadClass::Restart),
    (SettingsSection::Config, "recorder_flush_max_age_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "recorder_bar_flush_max_age_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_chain_cadence_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_options_poll_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_options_focus_underlyings", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_options_focus_strikes", HotReloadClass::Restart),
    // The data.vike.io polled sets: a batch bin reads them at each run; this daemon reads none of them.
    (SettingsSection::Config, "vikedata_hl_cohorts", HotReloadClass::Restart),
    (SettingsSection::Config, "vikedata_hl_bars", HotReloadClass::Restart),
    (SettingsSection::Config, "vikedata_hl_funding", HotReloadClass::Restart),
    (SettingsSection::Config, "vikedata_hl_open_interest", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_snapshot_every", HotReloadClass::Restart),
    // The journal archive's rows (decision 0304): read once at the start into the archive thread's policy.
    (SettingsSection::Config, "journal_keep_hours", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_archive_max_gib", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_archive_max_days", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_archive_full", HotReloadClass::Restart),
    // The trading-mount batch. `Restart`, each for the batch's one reason: every value is read ONCE,
    // at mount, and built into something the process then holds — the disk floors into the preflight
    // that already ran, the two core cadences into the `CoreConfig` the single-writer core was spawned with.
    (SettingsSection::Config, "preflight_disk_warn_mib", HotReloadClass::Restart),
    (SettingsSection::Config, "preflight_disk_fail_mib", HotReloadClass::Restart),
    // The journal watch's two thresholds are built into it once, at start (`crate::journal_watch`).
    (SettingsSection::Config, "journal_size_alert_mib", HotReloadClass::Restart),
    (SettingsSection::Config, "journal_growth_alert_mib_per_hour", HotReloadClass::Restart),
    (SettingsSection::Config, "inflight_confirm_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "strategy_state_save_ms", HotReloadClass::Restart),
    // The live moment's timeout is built into the `CoreConfig` the core was spawned with, like the cadences above.
    (SettingsSection::Config, "bar_moment_timeout_ms", HotReloadClass::Restart),
    // The two connection-timing rows are the DATA and COMPUTE daemons' (`vike-datahub` reads both,
    // `vike-backtesthub` the idle one), never this daemon's: `Restart`, honestly, for `backtest_addr`'s
    // argument above — each is handed once to a listener's accept loop at that other daemon's start,
    // and a `Hot` here would claim a process that never reads the key had applied it.
    (SettingsSection::Config, "node_idle_read_timeout_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "md_heartbeat_ms", HotReloadClass::Restart),
    // The door's share of the datahub's connections: the data daemon's and the door's, read at each one's start.
    (SettingsSection::Config, "accesshub_datahub_slots", HotReloadClass::Restart),
    // The data daemon's rows (retention per kind, the tool-feed cadences): this process never reads
    // them, and the data daemon takes each at its own next start, like `datahub_bind_addr` above.
    (SettingsSection::Config, "recorder_retention_days_by_kind", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_news_poll_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_calendar_poll_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_equity_poll_secs", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_sec_user_agent", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_renew", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_renew_at_utc", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_renew_days", HotReloadClass::Restart),
    (SettingsSection::Config, "datahub_renew_pause_ms", HotReloadClass::Restart),
    (SettingsSection::Config, "catalog_update_at_utc", HotReloadClass::Restart),
    (SettingsSection::Config, "catalog_update_off", HotReloadClass::Restart),
    // The saved-run retention is the COMPUTE daemon's (`vike-backtesthub` reads it at its start), never this
    // daemon's: `Restart`, for `backtest_addr`'s argument above.
    (SettingsSection::Config, "saved_runs_per_strategy", HotReloadClass::Restart),
    // The optional writers' free-space floor: every daemon (this one for its forward runs) reads it once at its
    // start.
    (SettingsSection::Config, "optional_writes_min_free_mib", HotReloadClass::Restart),
    // The bar cache is the COMPUTE daemon's (`vike-backtesthub` sizes it at its start), never this daemon's.
    (SettingsSection::Config, "backtest_bar_cache_mib", HotReloadClass::Restart),
    (SettingsSection::Config, "backtest_tick_cache_mib", HotReloadClass::Restart),
    // The user's home's byte budget is the COMPUTE daemon's too (read at its start), never this daemon's.
    (SettingsSection::Config, "user_home_budget_mib", HotReloadClass::Restart),
    // The door's rows (row 10.3), never this daemon's: the door rebuilds its pass judge when the store commits.
    (SettingsSection::Config, "accesshub_public_url", HotReloadClass::Restart),
    (SettingsSection::Config, "accesshub_pass_issuers", HotReloadClass::Restart),
    (SettingsSection::Config, "accesshub_auth_server", HotReloadClass::Restart),
    // The door's device page (row 11.3), read at the door's start, never this daemon's.
    (SettingsSection::Config, "accesshub_device_page", HotReloadClass::Restart),
    (SettingsSection::Config, "tariff_limits", HotReloadClass::Restart),
    // The supervisor's roster is read by the entrypoint at its start, never by this daemon.
    (SettingsSection::Config, "supervised_daemons", HotReloadClass::Restart),
    // -- preferences: the two log LEVELS are the v2 hot set.
    (
        SettingsSection::Preferences,
        "log_level",
        HotReloadClass::Hot {
            reason: "applied by recomposing the CONSOLE `EnvFilter` through \
                     `vike_log::LogReloadHandles::reload_console_level` on the summary tick — \
                     the same `RUST_LOG` > preference precedence and the same \
                     credential-target pins a boot composes, so a reload can never produce a \
                     filter a restart would not. A level filters what is EMITTED; no thread, \
                     socket, mount or risk decision holds the boot-time value.",
        },
    ),
    (
        SettingsSection::Preferences,
        "log_file_level",
        HotReloadClass::Hot {
            reason: "applied by recomposing the FILE `EnvFilter` through \
                     `vike_log::LogReloadHandles::reload_file_level` on the summary tick — the \
                     same directive and pins a boot composes from the row. This is \
                     the knob whose restart-to-apply gap has a measured cost (the 341 GB trace \
                     firehose `vike_log::file_level_directive` documents): being able to turn \
                     the file level DOWN on a running daemon is the point of the hot set. When \
                     no file layer was installed at boot the apply reports failure and the write \
                     stays restart-required — honest, since the level cannot land in this \
                     process either way.",
        },
    ),
    // preferences the daemon never reads: hot-applying a key this process does not consume would
    // confirm an apply that changed nothing here (chart_style is the GUI's, sweep_threads the
    // backtester's). Restart-required is the honest wire answer: the value is on disk for the
    // process that DOES read it, at ITS next boot.
    (SettingsSection::Preferences, "chart_style", HotReloadClass::Restart),
    (SettingsSection::Preferences, "sweep_threads", HotReloadClass::Restart),
    // The desktop's tuning rows and the Studio chat's (observe poll, chart history depth, backfill
    // window, the two model ids and the chat timeout): the GUI's, read once at ITS start or per
    // action. This daemon never reads them, so — like `chart_style` above — `Restart` is the honest
    // wire answer for a key this process does not consume.
    (SettingsSection::Preferences, "observe_poll_ms", HotReloadClass::Restart),
    (SettingsSection::Preferences, "chart_history_bars", HotReloadClass::Restart),
    (SettingsSection::Preferences, "backfill_lookback_days", HotReloadClass::Restart),
    (SettingsSection::Preferences, "ai_anthropic_model", HotReloadClass::Restart),
    (SettingsSection::Preferences, "ai_cerebras_model", HotReloadClass::Restart),
    (SettingsSection::Preferences, "ai_timeout_secs", HotReloadClass::Restart),
    // The five APPEARANCE preferences are the desktop GUI's (design system spec §5): read at ITS
    // start and changed live by ITS Settings window. This daemon never reads them, so — like
    // `chart_style` above — `Restart` is the honest wire answer for a key this process does not
    // consume.
    (SettingsSection::Preferences, "theme", HotReloadClass::Restart),
    (SettingsSection::Preferences, "market_colors", HotReloadClass::Restart),
    (SettingsSection::Preferences, "header_gradient", HotReloadClass::Restart),
    (SettingsSection::Preferences, "density", HotReloadClass::Restart),
    (SettingsSection::Preferences, "text_size", HotReloadClass::Restart),
    // `vike-trader`'s advisory preview cap: a CLIENT's preference this daemon never reads.
    (SettingsSection::Preferences, "max_order_qty", HotReloadClass::Restart),
    // The desktop's chart-export directory: the GUI's preference, which this daemon never reads.
    (SettingsSection::Preferences, "export_dir", HotReloadClass::Restart),
    // The CLIENT's patience on a bad node link: read by the desktop and `vike-trader` on THEIR boxes,
    // never by this daemon — the daemon's own heartbeat and reply bounds are protocol facts.
    (SettingsSection::Preferences, "observe_stall_timeout_ms", HotReloadClass::Restart),
    (SettingsSection::Preferences, "control_reply_timeout_ms", HotReloadClass::Restart),
    // The desktop's present mode: the GUI's preference, read once when ITS window opens, which this
    // daemon never reads.
    (SettingsSection::Preferences, "vsync", HotReloadClass::Restart),
    // The desktop's two live display rows (the GPU candle layer, the time zone): applied live by
    // ITS Settings window, never read by this daemon.
    (SettingsSection::Preferences, "gpu_candles", HotReloadClass::Restart),
    (SettingsSection::Preferences, "display_timezone", HotReloadClass::Restart),
    // -- flags: every flag is a BOOT gate here — it decides what gets BUILT (a recon driver,
    //    a control server, a venue mount, a preflight), not how a built thing
    //    behaves per tick. Flipping one live would require constructing or tearing down whole
    //    subsystems off a settings write, which is B5-mount-verb territory, not a hot apply.
    //    Conservative v2: all restart-required.
    (SettingsSection::Flags, "reconcile", HotReloadClass::Restart),
    // ⚠ RESTART-required like every other flag here, and worth one line of why it is not an
    // exception: it refuses a DEFAULT-ON behaviour, so the temptation is to make it hot ("turn the
    // venue reads off without a restart"). It cannot be — the driver, its `th-core-recon` thread
    // and every venue `ReconcileClient` are BUILT at mount, so honouring a live write would mean
    // tearing that subsystem down mid-session. An operator who needs the reads to stop now stops
    // the daemon; that is what the kill-switch page says, and it is honest.
    (SettingsSection::Flags, "reconcile_off", HotReloadClass::Restart),
    // RESTART-required for the same reason: the order-restore refusal is `CoreConfig::restore_orders_off`,
    // read by the core at assembly (and a runtime mount's takeover), so a live write has nothing to
    // apply to.
    (SettingsSection::Flags, "reconcile_restore_off", HotReloadClass::Restart),
    // ⚠ RESTART-required, and it is NOT this daemon's flag at all — it refuses the venue-catalog
    // lane on a `vike-datahub` (`docs/decisions/0066`). It has a row because this table's gate is
    // over `vike_config::provenance::setting_keys`, i.e. EVERY non-policy key in the tree rather
    // than the ones this binary reads, which is the property that makes the table complete instead
    // of a list somebody maintains. Restart is the right class twice over: the lane is built once,
    // at that other daemon's startup, and nothing here would apply a write to it live.
    (SettingsSection::Flags, "venue_catalog_off", HotReloadClass::Restart),
    (SettingsSection::Flags, "reconcile_generate_missing", HotReloadClass::Restart),
    (SettingsSection::Flags, "reconcile_balance", HotReloadClass::Restart),
    (SettingsSection::Flags, "oco_cancel_sibling_on_dead_exit", HotReloadClass::Restart),
    (SettingsSection::Flags, "tradehub_live", HotReloadClass::Restart),
    (SettingsSection::Flags, "tradehub_control", HotReloadClass::Restart),
    (SettingsSection::Flags, "tradehub_allow_public_bind", HotReloadClass::Restart),
    // NOT this daemon's flag: the `vike-telegram` process reads it at its start, so a write takes
    // effect when THAT unit restarts.
    (SettingsSection::Flags, "telegram_control", HotReloadClass::Restart),
    (SettingsSection::Flags, "cancel_orders_on_shutdown", HotReloadClass::Restart),
    (SettingsSection::Flags, "poly_exec", HotReloadClass::Restart),
    (SettingsSection::Flags, "poly_reconcile", HotReloadClass::Restart),
    (SettingsSection::Flags, "poly_heartbeat", HotReloadClass::Restart),
    (SettingsSection::Flags, "poly_auto_redeem", HotReloadClass::Restart),
    (SettingsSection::Flags, "poly_redeem_halt", HotReloadClass::Restart),
    (SettingsSection::Flags, "pm_resolve", HotReloadClass::Restart),
    (SettingsSection::Flags, "hl_outcome", HotReloadClass::Restart),
    (SettingsSection::Flags, "hyperliquid_hip3", HotReloadClass::Restart),
    (SettingsSection::Flags, "record_properties", HotReloadClass::Restart),
    (SettingsSection::Flags, "record_chains", HotReloadClass::Restart),
    // ⚠ `record_dvol` stood HERE and went with the key (`vike_config::DEAD_FLAG_KEYS`). The row
    // had to go in the same PR: `every_settings_key_is_classified`'s other direction fails a row
    // that names no live key.
    (SettingsSection::Flags, "allow_withdraw_keys", HotReloadClass::Restart),
    (SettingsSection::Flags, "preflight_skip", HotReloadClass::Restart),
    // The data daemon's three (decision 0111, P3) — `venue_catalog_off`'s argument: another
    // daemon's flags, built at ITS start.
    (SettingsSection::Flags, "datahub_live", HotReloadClass::Restart),
    (SettingsSection::Flags, "datahub_chart_seed", HotReloadClass::Restart),
    (SettingsSection::Flags, "datahub_allow_public_bind", HotReloadClass::Restart),
    // The data daemon's recorder follows the strategy lane's quote keys unless this refuses it — read at
    // THAT daemon's start, `datahub_allow_public_bind`'s argument.
    (SettingsSection::Flags, "record_strat_quotes_off", HotReloadClass::Restart),
    // The data daemon's strategy lane serves the start history from the store, or only compares, by this
    // flag - read when THAT daemon arms the lane, `record_strat_quotes_off`'s argument.
    (SettingsSection::Flags, "start_history_from_store", HotReloadClass::Restart),
    // The data daemon's CSV upload is armed when THAT daemon mounts its import lane (decision 0272).
    (SettingsSection::Flags, "datahub_csv_upload", HotReloadClass::Restart),
    // The data daemon's text recorder is armed when THAT daemon mounts its tool-feeds lane.
    (SettingsSection::Flags, "record_texts", HotReloadClass::Restart),
    // The data daemon's market-rules writer is armed when THAT daemon starts its recording.
    (SettingsSection::Flags, "record_market_rules", HotReloadClass::Restart),
    // The data daemon's live-bar recorder is attached when THAT daemon arms its strategy lane.
    (SettingsSection::Flags, "record_bars", HotReloadClass::Restart),
    // The forward-run recorder starts with the daemon, on the booted row.
    (SettingsSection::Flags, "record_forward_runs", HotReloadClass::Restart),
    // Every daemon's boot reads it as it closes its fence (row 1.3), before anything runs.
    (SettingsSection::Flags, "fence_required", HotReloadClass::Restart),
];

/// Classify one accepted write. **The `policy` section answers [`HotReloadClass::Restart`] before the
/// table is consulted** — the sealed-policy doctrine (module doc;
/// `docs/decisions/0005-settings-split-by-authority.md`) made structural, so no future table row
/// can make a ceiling hot. A key the table does not name
/// (unreachable after the loader validated the write, but this function does not assume its
/// caller) is conservatively restart-required.
pub fn classify(section: SettingsSection, key: &str) -> HotReloadClass {
    if section == SettingsSection::Policy {
        return HotReloadClass::Restart;
    }
    // The dotted key's first segment must name the section it was written to — the same rule
    // `CommandWire::SetSetting` states and the write arm enforces. A key that does not carry its
    // section is not a key this table can answer for, so it falls to the conservative default
    // rather than being matched on its tail.
    let Some(field) = key.strip_prefix(section.section()).and_then(|r| r.strip_prefix('.')) else {
        return HotReloadClass::Restart;
    };
    CLASSIFICATION
        .iter()
        .find(|(s, k, _)| *s == section && *k == field)
        .map(|(_, _, class)| *class)
        .unwrap_or(HotReloadClass::Restart)
}

/// The dotted key one [`CLASSIFICATION`] row describes (`"preferences.log_level"`) — composed
/// from the row's own section rather than stored, which is why no row spells one.
///
/// ⚠ That is not stylistic. `crates/vike-config/tests/settings_are_consumed.rs` scans every
/// non-comment `src/` line for a SECTION-QUALIFIED key and fails a `Consumer::Not` row whose key
/// it finds, on the rule that a wired consumer necessarily spells one. A table that NAMED its
/// keys therefore read, to that gate, as the code that consumes 30-odd settings it merely
/// classifies — measured on the CI box, eleven rows at once. Composing the key here keeps the gate's
/// rule intact (this file genuinely consumes only the two log levels, in [`HotReloadLogLevelApplier`])
/// instead of carving an exemption out of it.
pub fn row_key(section: SettingsSection, field: &str) -> String {
    format!("{}.{field}", section.section())
}

/// One queued hot-apply job: the dotted key, plus the one-shot lane the tick answers on.
struct HotApplyJob {
    key: String,
    done: SyncSender<bool>,
}

/// The SERVER side of the apply seam: held (as `SettingsShowSource.hot`) by the node server,
/// which enqueues an accepted hot write and waits — bounded — for the tick's verdict.
#[derive(Debug, Clone)]
pub struct HotReloadApplyHandle {
    tx: Sender<HotApplyJob>,
}

impl HotReloadApplyHandle {
    /// Enqueue `key` for the tick and wait up to `deadline` for the apply verdict. `true` ONLY
    /// when the tick reported the apply executed successfully; a timeout, an apply failure, or a
    /// ticker that is gone (shutdown) all answer `false` — the caller then reports
    /// restart-required, which is always the safe direction (see the module doc's one residual).
    pub fn request_apply(&self, key: &str, deadline: Duration) -> bool {
        let (done_tx, done_rx) = sync_channel(1);
        if self.tx.send(HotApplyJob { key: key.to_string(), done: done_tx }).is_err() {
            return false;
        }
        // Both error arms mean the same thing and both are `false`: a TIMEOUT (the tick is
        // stalled or not yet running) and a DISCONNECT (the ticker is gone — shutdown) each
        // leave the value un-applied, and an un-applied value is restart-required. Spelled as
        // `unwrap_or_default` because clippy is right that the match added no information the
        // sentence above does not carry.
        done_rx.recv_timeout(deadline).unwrap_or_default()
    }
}

/// The TICK side of the apply seam: moved onto the daemon's summary thread, drained on every wake
/// of its loop.
#[derive(Debug)]
pub struct HotReloadApplyTicker {
    rx: Receiver<HotApplyJob>,
}

impl HotReloadApplyTicker {
    /// Drain every queued job, executing each through `apply` (which answers whether the apply
    /// executed successfully) and reporting the verdict back to the waiting server thread. A
    /// waiter that gave up (deadline) makes the report a no-op; an empty queue makes the whole
    /// call one `try_recv`.
    pub fn drain(&self, mut apply: impl FnMut(&str) -> bool) {
        while let Ok(job) = self.rx.try_recv() {
            let applied = apply(&job.key);
            // Receiver gone = the waiter hit its deadline and left (see above); nobody to tell.
            let _ = job.done.send(applied);
        }
    }
}

/// Build the two ends of the apply seam.
pub fn hot_apply_channel() -> (HotReloadApplyHandle, HotReloadApplyTicker) {
    // control, rare: one job per accepted hot settings write (admin rate), each waited on by
    // `request_apply`; a timed-out job can linger until the next tick, never a stream.
    let (tx, rx) = channel();
    (HotReloadApplyHandle { tx }, HotReloadApplyTicker { rx })
}

/// **The v2 applier** — executes the two hot keys' applies on the tick thread. Holds what a
/// re-apply needs: the reload handles [`vike_log::init_with_reload`] returned (which carry the
/// boot's `RUST_LOG` and file pins themselves — a daemon's environment is fixed at spawn) and the
/// settings directory the daemon booted from.
///
/// An apply RE-LOADS the settings from the store (`vike_config::load_with_source`, the same
/// db>default layering the boot ran) rather than trusting the written string, then recomposes the
/// affected filter through the same `vike-log` precedence a boot composes. So the post-apply filter
/// is byte-identical to what a restart would have built — including the case where `RUST_LOG`
/// outranks a freshly written `preferences.log_level` on the CONSOLE: the apply executes, the
/// effective console level stays `RUST_LOG`'s, and a restart would answer the same. The FILE level
/// has no such outranking variable: the row is the level.
pub struct HotReloadLogLevelApplier {
    /// The reload handles over the installed subscriber's two filters.
    pub handles: vike_log::LogReloadHandles,
    /// `<project>/settings` as the daemon's boot walk resolved it.
    pub settings_dir: Option<PathBuf>,
}

impl HotReloadLogLevelApplier {
    /// Execute the apply for one hot key. `true` only when it actually executed. An unknown key
    /// answers `false` — this applier owns exactly the two log levels, and claiming success for
    /// anything else would let a future hot row silently "apply" as a no-op.
    pub fn apply(&self, key: &str) -> bool {
        // ⚠ THROUGH THE SETTINGS SOURCE. A store-blind `vike_config::load` reads no rows, so a hot
        // apply would quietly set the level to the compiled-in default instead of to the value the
        // operator just wrote. The exemption `crates/vike-boot/tests/one_owner.rs` grants this call
        // argues that the DIRECTORY is a parameter, which stays true and says nothing about the
        // LAYER SET.
        let read = self.settings_dir.as_deref().map(vike_secrets::read_settings_in);
        let mut refusal = String::new();
        let source = vike_config::StoreLayer::of(read.as_ref(), &mut refusal);
        let Ok(settings) = vike_config::load_with_source(
            self.settings_dir.as_deref(),
            source,
            &vike_config::CliOverrides::default(),
        ) else {
            // The settings no longer load (a removed `<project>/vike.toml` appeared, or could not
            // be statted, since the validated write) — nothing trustworthy to apply.
            // Restart-required is then also what the next boot will say, loudly.
            return false;
        };
        match key {
            "preferences.log_level" => {
                self.handles.reload_console_level(&settings.preferences.log_level).is_ok()
            }
            "preferences.log_file_level" => {
                self.handles.reload_file_level(&settings.preferences.log_file_level).is_ok()
            }
            _ => false,
        }
    }
}

#[path = "hot_reload_tests.rs"]
#[cfg(test)]
mod hot_reload_tests;
