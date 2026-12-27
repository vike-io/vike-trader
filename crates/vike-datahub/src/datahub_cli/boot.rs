//! The boot phases: the boot itself, the store root, the bind guard.

use std::process::ExitCode;

/// **The deployment names this daemon's readers read**, each family the reader's own constant: the archive
/// download's AWS pair, the tool feeds' two keys, the data vendors' keys, data.vike.io's collector key and the
/// pager's rows. Its boot reads them from `keys.db` ONCE and holds them (`vike_boot::Credentials::DeferredNoVenueKeys`),
/// so a key set or removed after the start is used from the next start. A family whose reader this build does not
/// link is not read.
#[cfg(feature = "datafusion-serve")]
const DEPLOYMENT_KEYS: &[&[&str]] = &[
    #[cfg(feature = "backfill-serve")]
    &[crate::import::download::ACCESS_KEY_ID_NAME, crate::import::download::SECRET_ACCESS_KEY_NAME],
    &[crate::tool_feeds::FINNHUB_API_KEY, crate::tool_feeds::FMP_API_KEY],
    &[
        crate::backfill::TARDIS_API_KEY,
        crate::backfill::DATABENTO_API_KEY,
        crate::backfill::VIKE_ARCHIVE_API_KEY,
    ],
    #[cfg(feature = "backfill-serve")]
    &[vike_backfill::vikedata_backfill_cli::API_KEY_ENV],
    #[cfg(feature = "record")]
    &vike_alerting::WEBHOOK_KEYS,
];

/// **Phase: the boot** — `vike_boot::boot` with this root's `BootSpec`, every arm of which names how
/// this daemon departs from the shared startup sequence and why. `run` calls it first, after argv
/// is parsed and before the log subscriber exists, which is why the loader's findings come back as
/// DATA for `run` to log.
#[cfg(feature = "datafusion-serve")]
pub(super) fn boot_root(
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&std::path::Path>,
    fence: vike_boot::Fence,
) -> Result<vike_boot::Booted, String> {
    // The workspace's ONE startup sequence. This root uses the narrowest slice of it there is — the
    // identity line and the log home — and every way it departs is a named arm below, which is the
    // point: those departures used to be prose in this comment block and nothing could see them.
    vike_boot::boot(&vike_boot::BootSpec {
        fence,
        env: vars,
        cwd,
        identity: vike_boot::Identity { name: env!("CARGO_PKG_NAME") },
        // ⚠ REFUSE since decision 0095. The `Ignore` this replaced argued that the removed variables
        // were ceilings this server never read; REMOVED_ENV also carries the Polymarket egress
        // variables, and a leftover `POLY_PROXY_ENABLED=false` ignored in silence would put a process on
        // the default proxy — the change the spec's D3 refuses. This server no longer declares
        // Polymarket's egress itself (the gatewayhub does, decision 0164), but the refusal is a
        // property of the BOOT and stays: a stale ceiling variable stops this server too, and the
        // release's deploy pre-flight names every such line before anything is installed.
        removed_env: vike_boot::RemovedEnv::Refuse,
        // ⚠ **This was `SettingsLoad::Skip` until `docs/decisions/0066`, and the JOIN is that
        // record's decision 3 rather than a tidy-up.** The old reason ("this crate loads no
        // `vike_config::Settings` at all … It joins when it reads them") predicted its own end,
        // and `flags.venue_catalog_off` is what ended it: the venue-catalog lane is ON by default
        // now, so its REFUSAL is the only switch, and a refusal living in a file this process never
        // opened would be a default-on behaviour with NO off switch — precisely the state
        // `vike_config::Flags`' `*_off` pair exists to make impossible. The record rules the
        // ordering explicitly: the root joins the settings load, and the default flips with it or
        // after it, never before.
        //
        // What the join costs, stated rather than discovered: this daemon now reads
        // `<project>/settings/*.toml` and the mirrored settings-database rows, so a settings tree
        // that is present and BROKEN is a startup failure here as it already is at every other
        // root. That is the same disposition `vike-tradehub` and `vike-trader` have, and the loader's
        // own split (a store that will not OPEN degrades; a row that is ILLEGAL refuses) is
        // unchanged.
        //
        // Its store root and listen address are rows too (`config.store_root`,
        // `config.datahub_bind_addr`, decision 0111): no variable names either.
        // ⚠ REFUSE, the same arm as `vike-tradehub` and for the same reason one rung down: this
        // daemon's own `config.*` and `flags.*` decide what it records and where it writes, and a
        // recorder running on a resolution nothing can vouch for writes a tape nobody can trust.
        // Its deployed unit carries an `ExecStartPre=vike-trader config check`, so on that box the
        // refusal is met before the process starts rather than as a restart loop.
        settings: vike_boot::SettingsLoad::Load,
        // ⚠ The REASON here changed when `docs/decisions/0025-datahub-remote-posture.md` was
        // adopted; the ARM did not, and that is deliberate. It used to read "this server
        // authenticates nothing and mounts no venue", which is now false in its first clause — this
        // server CAN authenticate, and its hub keys live in the credential store.
        //
        // It stays DEFERRED because the departure is about TIMING, not need: the keys are read a
        // few lines below, through `booted.store` — the handle opened over the answer THIS BOOT's
        // one project walk produced — rather than from a walk of this binary's own. That is the
        // whole point of the consolidation `vike_config::settings`'s `VIKE_SETTINGS_DIR` block
        // describes (four composition-root reads became one under `vike-boot`). `Credentials::Read`
        // would read the WHOLE venue credential map, and this root needs only its hub keys (its
        // strategy-lane key and the gatewayhub client pair), the tool feeds' two keys and the
        // recorder's webhook names, each a scoped read of that one handle.
        //
        // ⚠ And it is the `NoVenueKeys` arm since decision 0146's second reopener (decision 0164):
        // this server reads NO venue credential — the one it used to (the OANDA practice token) is
        // the gatewayhub's — so its handle is opened under `CredentialScope::NoVenueKeys`, which
        // selects no account's or venue's credential VALUE in SQL, whatever the environment says.
        // Hub keys, the data-provider keys and the pager's rows are deployment rows and stay
        // readable. The arm is a property of this binary: no environment word selects or lifts it,
        // and `crates/vike-ops/tests/settings_secrets/hub_key_store_gate.rs` holds this line.
        credentials: vike_boot::Credentials::DeferredNoVenueKeys(
            "this server mounts no venue and can place no order. It DOES read the credential store \
             — its deployment keys at this boot, and its own hub keys a few lines later, through this boot's own \
             `Booted::store`, so the project walk stays the one this crate performed \
             rather than a second one of the binary's. It reads no venue credential value, so the \
             handle is opened under the no-venue-keys scope.",
            DEPLOYMENT_KEYS,
        ),
        log_home: vike_boot::LogHome::UnderSettings,
        // ⚠ The REASON here changed with the settings join above and the ARM did not, which is the
        // shape this file uses everywhere: it used to read "there are no settings to disclose",
        // and after `docs/decisions/0066` there is exactly one. `vike_config::boot_lines` performs
        // a SECOND read of the settings files to recover each row's ORIGIN and renders the RISK
        // CEILINGS — none of which this server reads, mounts a venue for, or can act on. What it
        // does consume discloses ITSELF, loudly, at the gate line below
        // (`vike_catalog::venue_catalog_gate_line`, which fires whichever way the verdict went), so
        // the one setting is in the log either way and a whole-tree disclosure would only add
        // ceilings this process cannot honour.
        disclosure: vike_boot::Disclosure::Skip(
            "the one setting this server consumes (`flags.venue_catalog_off`) discloses itself at \
             the venue-catalog gate line, whichever way the verdict went. A whole-tree disclosure \
             would describe the risk ceilings, which this server neither reads nor could act on.",
        ),
    })
}

/// **Phase: the hist-store root** — resolved through the shared precedence, and LOGGED with the rung
/// that answered before anything opens it. It owns the one `CARGO_MANIFEST_DIR` read in this file
/// (a debug-build rung only), so `crates/vike-ops/tests/hygiene/compile_time_path_gate.rs` keys its row on
/// this function. `run` calls this once, after the hub keys and before the recording profile.
#[cfg(feature = "datafusion-serve")]
pub(super) fn resolve_hist_store(
    explicit: Option<std::path::PathBuf>,
    config: &vike_config::Config,
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&std::path::Path>,
) -> vike_paths::store_path::StoreRoot {
    // `"market_data/hist"` used to be the last resort here — a CWD-RELATIVE literal, so launching the
    // server from anywhere but the repo root silently created an empty store beside the shell and
    // answered every query with zero rows. Resolved through the shared precedence instead: this
    // run's `--store DIR`, then the `config.store_root` row (decision 0111: `VIKE_DATAHUB_STORE`
    // and `VIKE_HIST_STORE` refuse startup naming it), then the repo checkout if this machine has
    // one, then this PROJECT's own
    // `<project>/market_data/hist`, then the per-user `…/vike-data`.
    // The project rung matters most for exactly this binary: it runs from its project root under
    // systemd, where there is no checkout, and before that rung existed the store resolved under
    // the service user's `$HOME` — outside the directory the operator installed and backs up.
    // ⚠ ...and the repo checkout is a DEBUG-BUILD rung only. `env!("CARGO_MANIFEST_DIR")` is a
    // string literal in the binary, and `release.yml` builds the multicall that links it
    // (`vike-backend`; a standalone `vike-datahub` asset too, when this was measured) `--release`
    // on a runner whose checkout path names the runner
    // account — a path `--remap-path-prefix` cannot touch, because that flag rewrites what the
    // COMPILER emits and not what a crate embeds itself. The release's box-path guard
    // (`scripts/refuse_box_paths.sh`) refused both assets by name. A release build passes no rung
    // and resolves from the project walk down, which is the rung this binary takes under systemd
    // anyway; `vike_paths::store_path`'s module doc (rung 4) carries the argument, and the
    // attribute rather than `cfg!()` is what keeps the literal out of the bytes.
    #[cfg(debug_assertions)]
    let repo_default = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(|r| r.join("market_data").join("hist"));
    #[cfg(not(debug_assertions))]
    let repo_default: Option<std::path::PathBuf> = None;
    //
    // ⚠ `resolve_store_root_from`, never the bare `resolve_store_root` ladder: that one's project
    // and per-user defaults are two adjacent `Option<PathBuf>`s, so transposing them here would
    // COMPILE SILENTLY and put the tape somewhere else. This form has no two arguments of the same
    // type, and it resolves the project WALK (and `$VIKE_SETTINGS_DIR`, and the
    // `XDG_DATA_HOME`/`HOME`/`LOCALAPPDATA` trio) inside `vike_model` out of the environment map
    // this binary collects — the same shape as the `project_log_dir` call above.
    //
    // The row is the `configured` rung — stated for this box, so it outranks every default.
    let resolved = vike_paths::store_path::resolve_store_root_from(
        explicit,
        config.store_root.as_ref().map(|p| p.display().to_string()),
        repo_default.as_deref(),
        cwd,
        vars,
    );
    // Say WHICH root, and by which rung, BEFORE anything opens it. A store does not merge: if this
    // answer ever moves, the old store is simply no longer read and every query returns zero rows —
    // which looks exactly like an empty date range. This line is what makes that visible, and it
    // comes before the open so a failure to open is preceded by the path that failed.
    tracing::info!(
        store = %resolved.root.display(),
        rung = resolved.rung.as_str(),
        "hist store root resolved: {}",
        resolved.rung.why()
    );
    resolved
}

/// **Phase: the bind guard** — classifies the listen address BEFORE the store opens or the listener
/// binds, and `Err` carries the exit status (`vike_utility::cli::OPERATOR_NEEDED_EXIT`: a refused
/// configuration, which a restart meets again, so the supervisor parks it) for every combination it
/// refuses. `run` calls this after the dry run, which binds nothing and so is answered above it.
///
/// The non-loopback opt-in is the `flags.datahub_allow_public_bind` row; the variable that carried
/// it, `VIKE_DATAHUB_ALLOW_PUBLIC_BIND`, refuses startup naming that row (decision 0111).
#[cfg(feature = "datafusion-serve")]
pub(super) fn check_bind(
    flags: &vike_config::Flags,
    addr: &str,
    keys: &Option<vike_hub_protocol::auth::HubKeys>,
    store_unreadable: bool,
) -> Result<(), ExitCode> {
    use std::net::ToSocketAddrs;

    // Classify the bind target BEFORE the store opens or the listener binds, and REFUSE a
    // non-loopback bind without the named opt-in — the tradehub treatment
    // (`crates/vike-tradehub/src/server.rs`'s `bind_decision`), mirrored into this crate's own
    // `server.rs`. The served datahub is always KEYED (decision 0288 item 8: `read_hub_keys` hands back
    // the access list, an empty one included), and the guard applies to it because the handshake is
    // plaintext: the tunnel is what supplies confidentiality and integrity. The address alone cannot
    // hold that posture either: before this guard one stray address exposed the server with no warning.
    // A store this process could not READ leaves it authenticating nobody, and the guard counts that as
    // KEY-LESS (below): such a server would have loopback plus the SSH tunnel as the ONLY barrier in
    // front of history reads, store WRITES and the irreversible DeleteSeries, so it is refused a
    // non-loopback bind even WITH the opt-in (see the ⚠ below).
    //
    // The opt-in is the `flags.datahub_allow_public_bind` row, and it is a SEPARATE knob rather than an inference from the
    // address because the mistake this catches is typing an address — no address can be its own
    // consent. ⚠ A refusal EXITS, where the tradehub daemon keeps trading headless: serving is
    // this process's only job, so "do not bind" and "do not run" are the same decision. Exit
    // `OPERATOR_NEEDED_EXIT` (78), which the unit's `RestartPreventExitStatus=` and the server
    // install's supervisor park on, where any other non-zero status is restarted every 5 s into the
    // same refusal: nothing was tried and failed, the configuration was refused before anything
    // opened. A bad flag keeps `USAGE_EXIT` (2).
    //
    // ⚠ The KEYS are the guard's THIRD input, not a decoration on its message. `ServerAuth::of`
    // classifies the very value handed to `serve_authed` below, so the guard and the server cannot
    // disagree about whether this process authenticates — and a non-loopback bind on a KEY-LESS
    // server is now REFUSED rather than warned about, opt-in or no opt-in. That combination used
    // to be a `ProceedExposed(_) if keys.is_none()` arm right here that logged a `warn!` and FELL
    // THROUGH to bind and serve, which is the state
    // `docs/decisions/0025-datahub-remote-posture.md` names in its own reopening conditions: "an
    // opt-in warning in front of an unauthenticated write verb is the exact state this record
    // exists to prevent". The decision lives in `server.rs` rather than as an `if keys.is_none()`
    // guard here for two reasons: it is CHEAPER to test there, beside the rest of the policy — ⚠ not
    // because a match arm in this `main` is unreachable from a test, which the first draft of this
    // comment claimed and `crates/vike-datahub/tests/default_build/help_cli.rs` refutes by spawning this very
    // binary and asserting its status and streams (and which now covers this refusal end to end) —
    // and a NEW ENUM VARIANT makes every match on
    // `BindDecision` — this one and any future caller's — fail to compile until its author
    // confronts the case, where a dropped match guard would silently restore the old behaviour.
    //
    // The `flags.datahub_allow_public_bind` row is the opt-in's only source (decision 0111). The
    // backtesthub reads the same row the same way
    // (`crates/vike-backtesthub/src/backtest_cli/serve.rs`'s `run_serve`).
    let allow_public = flags.datahub_allow_public_bind;
    let resolved_addresses: Vec<std::net::SocketAddr> =
        addr.to_socket_addrs().map(|it| it.collect()).unwrap_or_default();
    // A served datahub is always keyed now (decision 0288 item 8), but a list that cannot be READ authenticates
    // nobody: the guard counts it as no keys, so a public bind still refuses, the arm below naming the cause.
    let server_auth = if store_unreadable {
        vike_datahub_client::bind::ServerAuth::Keyless
    } else {
        vike_datahub_client::bind::ServerAuth::of(keys.as_ref())
    };
    match vike_datahub_client::bind::bind_decision(&resolved_addresses, allow_public, server_auth) {
        vike_datahub_client::bind::BindDecision::Proceed => {}
        // Reachable only on a KEYED server now — `bind_decision` answers the key-less half with
        // `RefuseUnauthenticated` instead — so this text may say "hub keys ARE configured"
        // without a match guard to check it.
        vike_datahub_client::bind::BindDecision::ProceedExposed(exposed) => {
            tracing::warn!(
                %addr, %exposed,
                "vike-datahub binding a NON-LOOPBACK address (flags.datahub_allow_public_bind). \
                 Hub keys ARE configured, so every connection must authenticate — but the \
                 handshake is PLAINTEXT and authenticates the CONNECTION, not each frame, so keep \
                 an SSH tunnel or a VPN in front of it for confidentiality and integrity"
            );
        }
        // ⚠ The combination this guard gained: reachable off-box, consented to, and authenticating
        // NOTHING. The message names both variables and both fixes — and names no VALUE: `keys` is
        // a redacting-`Debug` `HubKeys` and nothing here reads a credential, so no secret can
        // reach a log line from this arm.
        vike_datahub_client::bind::BindDecision::RefuseUnauthenticated(exposed)
            if store_unreadable =>
        {
            // ⚠ THE SAME REFUSAL, THE OTHER CAUSE. Reaching the arm below instead would tell an
            // operator who HAS keys that they have none, and the parked daemon's one line would be
            // the wrong one until somebody read the earlier `error!` line and connected the two. The disposition
            // is unchanged — still fail closed, still parked — only the diagnosis is true.
            tracing::error!(
                %addr, %exposed,
                "config.datahub_bind_addr is NOT loopback and this server could not READ its credential \
                 store, so it has no hub keys to authenticate with — refusing to start. This is \
                 NOT a missing configuration: the store is present and its keys may well be \
                 correct. Fix the file's permissions (`vike-trader secrets path` prints it; the \
                 earlier `credential store PRESENT but UNREADABLE` line names the OS error), then \
                 start this daemon again: it is parked, not restarted, until then"
            );
            return Err(ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT));
        }
        vike_datahub_client::bind::BindDecision::RefuseUnauthenticated(exposed) => {
            tracing::error!(
                %addr, %exposed,
                "config.datahub_bind_addr is NOT loopback and this server has NO hub keys — refusing \
                 to start. flags.datahub_allow_public_bind consents to being REACHABLE; it is not \
                 consent to serve history, and (in a backfill-serve build) WRITES into the store \
                 plus the IRREVERSIBLE DeleteSeries, to anyone who can open a socket. \
                 Either turn authentication on by registering a device on this box's access list \
                 (`vike-trader backend mint-missing` registers this box's own; `vike-trader access add` \
                 another) — or put the address back on 127.0.0.1 \
                 and reach it with `ssh -L 7878:localhost:7878 <host>`. Keep the tunnel or a VPN \
                 either way: the handshake is plaintext even when the keys ARE set"
            );
            return Err(ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT));
        }
        vike_datahub_client::bind::BindDecision::Refuse(exposed) => {
            tracing::error!(
                %addr, %exposed,
                keyed = keys.is_some(),
                "config.datahub_bind_addr is NOT loopback — refusing to start. This server is meant to be \
                 reached over an SSH tunnel (its handshake is plaintext even when hub keys ARE \
                 set): keep the address on 127.0.0.1 and run `ssh -L 7878:localhost:7878 <host>`. \
                 If this box genuinely must listen on a trusted network, `vike-trader config set \
                 flags.datahub_allow_public_bind true` — and register a device on this box's access \
                 list first (`vike-trader backend mint-missing`), so what is exposed is authenticated"
            );
            return Err(ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT));
        }
    }
    Ok(())
}

/// Open the ONE hist store this process serves — and, under `--record`, writes.
///
/// Extracted because the dry run opens it too, from a different point in the sequence (before the
/// bind guard, since it binds nothing), and two `HistoryStoreDataFusion::open` call sites with two error
/// messages is how a store failure starts reading differently depending on which flag you passed.
#[cfg(feature = "datafusion-serve")]
pub(super) fn open_hist_store(
    store_dir: &str,
) -> Result<vike_store::HistoryStoreDataFusion, ExitCode> {
    vike_store::HistoryStoreDataFusion::open(store_dir).map_err(|e| {
        tracing::error!(store = %store_dir, error = %e, "vike-datahub: failed to open hist store");
        ExitCode::FAILURE
    })
}
