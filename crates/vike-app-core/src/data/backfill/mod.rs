//! The WIRE arm of the Data-Manager / chart-gap backfill (split-plane REQ-9, the GUI half): run
//! planned [`DataManagerBackfillJob`]s through the datahub backfill-on-demand verb
//! (`crates/vike-datahub-client/src/client/backfill.rs`'s `backfill`) instead of the GUI's own venue REST
//! calls — "History is fetched by the backend, once, into the store — clients request, never
//! fetch" (split-plane Principle 3). The rows land in the SERVER's store (write-through before
//! the `BackfillDone` frame is written), so the caller re-reads them from the remote store
//! afterwards; nothing streams back through this module.
//!
//! Shape: [`run_datahub_backfill`] does the blocking TCP work (dial, capability check, one verb call
//! per planned range) and returns a [`BackfillRunReport`] — a plain value, so the outcome
//! folding is testable against a scripted loopback server (the
//! `crates/vike-datahub-client/tests/backfill_negotiation.rs` pattern) without a GUI.
//! [`render_backfill_run_status`] turns the report into the one status line the Data Manager's
//! existing backfill slot renders. Every refusal shape gets a sentence naming the fix — an
//! off-roster venue surfaces the SERVER's own refusal text, an old server and a keyed one are told
//! apart from an unreachable one — never a silent no-op.

use vike_datahub_client::{DatahubClient, FEATURE_BACKFILL};
use vike_hub_protocol::call::HubCallError;

use plan::DataManagerBackfillJob;

pub mod plan;

/// How a wire backfill run ended. One value per bulk run, rendered by
/// [`render_backfill_run_status`] into the Data Manager's status slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackfillRunReport {
    /// The TCP dial (or the version handshake riding it) failed — nothing was sent.
    ConnectFailed { address: String, error: String },
    /// The datahub is KEYED and refused this unsigned dial at its door (`HubCallError::AccessDenied`,
    /// [`run_datahub_backfill`]'s ⚠) — nothing was sent. No key on this desktop cures it: history is
    /// fetched on the server.
    AccessDenied { address: String },
    /// The server's `Welcome.features` does not advertise [`FEATURE_BACKFILL`] — it predates the
    /// verb, or was built without `backfill-serve`. Refused CLIENT-side, before any request frame
    /// (the verb shipped without a `PROTO_VERSION` bump, so this capability check is the whole of
    /// its compatibility story — see `DatahubClient::backfill`'s doc). `features` is what the
    /// server DID advertise, for the operator's diagnosis.
    ServerUnsupported { address: String, features: Vec<String> },
    /// The run happened. `ok`/`failed` count JOBS (a job fails when ANY of its ranges did —
    /// the local arm's tally semantics); `skipped` passes through the planner's unsupported-kind
    /// count; `rows_written` sums the server's per-range answers. `first_error` carries the first
    /// failure's text VERBATIM — for an off-roster venue that is the server's own refusal naming
    /// its supported set — so a failed run always says why, not just how many.
    Ran { ok: usize, failed: usize, skipped: usize, rows_written: u64, first_error: Option<String> },
}

/// Run `jobs` against the datahub `dial` names (its `target` paired with this PC's `config.hub_proxy`),
/// one verb call per planned range, blocking — call it from the same worker-thread shape the local arm
/// uses, never the UI thread. `skipped` is the planner's unsupported-series count, threaded through to
/// the final tally untouched.
///
/// The capability check happens ONCE, up front: an unadvertised server returns
/// [`BackfillRunReport::ServerUnsupported`] with zero request frames sent, rather than
/// collecting the same per-call refusal `jobs.len()` times from `DatahubClient::backfill`'s own
/// guard. After that, a per-range failure (server refusal, transport death mid-run) marks its job
/// failed and the run continues — the local arm's keep-going shape, so one bad venue never
/// strands the rest of the selection.
pub fn run_datahub_backfill(
    dial: &vike_hub_protocol::frame::HubDial,
    jobs: &[DataManagerBackfillJob],
    skipped: usize,
) -> BackfillRunReport {
    // ⚠ **UNAUTHENTICATED ON PURPOSE — do NOT "fix" this the way the store plane was fixed.**
    // `Backfill` is a CONTROL-scope verb (`vike_datahub::server`'s `required_scope`), and no dial of
    // this binary to the DATA daemon may hold a datahub control key: control scope also carries the
    // verbs that COMPILE CLIENT-SUPPLIED RHAI, so a desktop that only wants a DOM ladder must never
    // hold that key. ⚠ From 2026-09-26 to decision 0288's cutover the desktop held that key for Studio's
    // COMPUTE dial alone (`docs/decisions/0083-the-runtime-plugin-join-lands.md`, question 1); since
    // the cutover every dial signs with this PC's device key and the server's list decides the role,
    // and Studio's Write dial signs only toward a COMPUTE-plane `Welcome`. `Backfill` is a DATA-plane
    // verb, so nothing below changes.
    //
    // The consequence is real and is declared rather than hidden: against a datahub that requires
    // authentication — which, by `vike_datahub_client::bind::bind_decision`, is EVERY datahub bound
    // off-box — this dial is refused at the door and the run returns [`BackfillRunReport::AccessDenied`],
    // whose line names the server-side fetch, not the network. That is the closed-gate direction and the
    // operator gets a sentence, not a silent no-op. Giving this call an observe key would not help
    // either: the handshake would succeed and the server would then refuse the verb on scope.
    //
    // The fix, when someone wants GUI-initiated backfill against a keyed server, is a SERVER-side
    // or CLI-side path that already holds control scope — not a data-plane control key in this
    // process.
    let address = dial.target.as_str();
    let mut client = match DatahubClient::connect(dial) {
        Ok(client) => client,
        Err(HubCallError::AccessDenied(_)) => {
            return BackfillRunReport::AccessDenied { address: address.to_string() };
        }
        Err(e) => {
            return BackfillRunReport::ConnectFailed {
                address: address.to_string(),
                error: e.to_string(),
            };
        }
    };
    if !client.features().iter().any(|f| f == FEATURE_BACKFILL) {
        return BackfillRunReport::ServerUnsupported {
            address: address.to_string(),
            features: client.features().to_vec(),
        };
    }
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut rows_written = 0u64;
    let mut first_error: Option<String> = None;
    for job in jobs {
        let mut job_ok = true;
        for &(start_ms, end_ms) in &job.ranges {
            match client.backfill(&job.venue, &job.symbol, &job.interval, start_ms, end_ms) {
                Ok(done) => rows_written += done.rows_written,
                Err(e) => {
                    tracing::warn!(
                        "wire backfill {}/{}/{} [{start_ms},{end_ms}] via {address} failed: {e}",
                        job.venue,
                        job.symbol,
                        job.interval
                    );
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                    job_ok = false;
                }
            }
        }
        if job_ok {
            ok += 1;
        } else {
            failed += 1;
        }
    }
    BackfillRunReport::Ran { ok, failed, skipped, rows_written, first_error }
}

/// The in-flight status line the wire arm shows while its worker runs — the wire twin of the
/// local arm's "Backfilling N series (M skipped)…", naming the datahub so an operator watching a
/// slow run knows which plane is fetching.
pub fn backfill_running_status(job_count: usize, skipped: usize, address: &str) -> String {
    format!("Backfilling {job_count} series via datahub {address} ({skipped} skipped)…")
}

/// One [`BackfillRunReport`] → the one status line the Data Manager's backfill slot renders.
/// Each refusal shape names its fix; the `Ran` line carries `first_error` verbatim so a
/// server-side refusal (e.g. an off-roster venue: "venue `X` has no collector … Supported: […]")
/// reaches the operator instead of dissolving into a bare failure count.
pub fn render_backfill_run_status(report: &BackfillRunReport) -> String {
    match report {
        BackfillRunReport::ConnectFailed { address, error } => {
            format!("Backfill failed: datahub {address} unreachable ({error}) — nothing was sent")
        }
        BackfillRunReport::AccessDenied { address } => format!(
            "Backfill refused: the datahub at {address} serves signed callers only and the \
             desktop's backfill dials unsigned — nothing was sent. Fetch the history on the \
             server: `vike-trader data history fetch`"
        ),
        BackfillRunReport::ServerUnsupported { address, features } => format!(
            "Backfill unavailable: the datahub at {address} predates backfill-on-demand (no \
             \"{FEATURE_BACKFILL}\" in its advertised features [{}]) — nothing was sent. Upgrade \
             it to a `backfill-serve` build.",
            features.join(", ")
        ),
        BackfillRunReport::Ran { ok, failed, skipped, rows_written, first_error } => {
            let mut line = format!(
                "Backfill done via datahub: {ok} backfilled ({rows_written} rows), {failed} \
                 failed, {skipped} skipped"
            );
            if let Some(e) = first_error {
                line.push_str(&format!(" — first error: {e}"));
            }
            line
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connect_failed_line_names_the_address_and_says_nothing_was_sent() {
        let line = render_backfill_run_status(&BackfillRunReport::ConnectFailed {
            address: "<host>:7878".to_string(),
            error: "connection refused".to_string(),
        });
        assert!(line.contains("<host>:7878"), "{line}");
        assert!(line.contains("connection refused"), "{line}");
        assert!(line.contains("nothing was sent"), "{line}");
    }

    #[test]
    fn the_unsupported_server_line_says_it_predates_backfill_and_names_the_server_fix() {
        let line = render_backfill_run_status(&BackfillRunReport::ServerUnsupported {
            address: "<host>:7878".to_string(),
            features: vec!["backtest".to_string(), "load_bars".to_string()],
        });
        assert!(line.contains("predates backfill-on-demand"), "{line}");
        assert!(line.contains("backtest, load_bars"), "the advertised set is shown: {line}");
        assert!(line.contains("backfill-serve"), "the server-side fix is named: {line}");
        // A thin client keeps no local store, so unsetting the address is no fix.
        assert!(!line.contains("config.datahub_addr"), "no local-store fix is offered: {line}");
    }

    #[test]
    fn the_ran_line_counts_like_the_local_arm_and_carries_the_first_error_verbatim() {
        let refusal = "backfill: venue `polymarket` has no collector in this build. \
                       Supported: [binance, bybit, okx, aster, deribit, hyperliquid]";
        let line = render_backfill_run_status(&BackfillRunReport::Ran {
            ok: 2,
            failed: 1,
            skipped: 3,
            rows_written: 940,
            first_error: Some(refusal.to_string()),
        });
        assert!(line.contains("2 backfilled"), "{line}");
        assert!(line.contains("940 rows"), "{line}");
        assert!(line.contains("1 failed"), "{line}");
        assert!(line.contains("3 skipped"), "{line}");
        assert!(line.contains(refusal), "the server's own refusal text surfaces: {line}");
    }

    #[test]
    fn a_clean_ran_line_has_no_error_suffix() {
        let line = render_backfill_run_status(&BackfillRunReport::Ran {
            ok: 1,
            failed: 0,
            skipped: 0,
            rows_written: 12,
            first_error: None,
        });
        assert!(!line.contains("first error"), "{line}");
    }

    #[test]
    fn the_running_status_names_the_datahub() {
        let line = backfill_running_status(4, 2, "127.0.0.1:17878");
        assert!(line.contains("4 series"), "{line}");
        assert!(line.contains("127.0.0.1:17878"), "{line}");
        assert!(line.contains("2 skipped"), "{line}");
    }
}
