//! Fixtures more than one theme of `StudioState`'s tests needs: the hermetic constructor, the
//! seeded store, the loopback backtesthub, and the planted Build answer.

use super::super::*;
use std::sync::Arc;
use vike_data::HistoryStore;
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
use vike_hub_protocol::auth::HubKeys;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;
use vike_store::HistoryStoreDataFusion;

/// `StudioState::new_with_qa` with the pairing vike-desktop passes for a LOCAL store: `state_dir` = the
/// store's own root (here the test's temp dir), keeping the old `store.root()` colocations
/// byte-identical. The `Arc<HistoryStoreDataFusion>` → `Arc<dyn HistoryStore + Send + Sync>` coercion happens at the call.
///
/// ⚠ Over a DEFAULT workspace rather than through `new`'s read, and that is hermeticity, not
/// style. `new` reads `workspace_read_path`, which is `<project>/settings/state` found by
/// walking up from the working directory — under `cargo test`, the CHECKOUT's own settings
/// root. Since the strategy source is persisted there, a box whose developer last left the
/// Studio in Strategy file mode would start every test here in Strategy file mode. Everything else this
/// constructor does (the store walk, the saved list under `state_dir`) is unchanged.
///
/// ⚠ Its backend is port 1 (nothing binds it, so a run's dial is refused at once), never
/// `StudioRunBackend::default()`'s `DEFAULT_BACKTEST_ADDRESS`: the CI box runs the PRODUCTION backtesthub there,
/// beside the lanes these tests run on, and a test that dispatches without serving its own
/// ([`spawn_backtesthub_server`]) dialled it.
pub(super) fn state_new(
    dir: &tempfile::TempDir,
    store: Arc<HistoryStoreDataFusion>,
) -> StudioState {
    let mut state = StudioState::with_workspace(
        store,
        dir.path().to_path_buf(),
        StudioChatApiKeys::default(),
        None,
        StudioAutorun::Off,
        StudioWorkspace::default(),
    );
    state.backend = StudioRunBackend::Source { address: "127.0.0.1:1".to_string() };
    // These suites are the classic shell's (its frames, its tabs, no Home ask on `poll`): a session opens on
    // the pages one, so they switch here; a pages test opens its page.
    state.shell = StudioShell::Classic;
    state
}

/// Bind an ephemeral loopback listener and serve the COMPUTE verbs over `store` on a
/// detached thread; return the address a `StudioRunBackend::Source` should dial.
///
/// ⚠ **This exists because `StudioRunBackend::Local` was deleted**
/// (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`). A Studio run
/// leaves the process now, so a test that wants a RESULT needs something to answer - and the
/// DEFAULT address is a real deployed daemon's. Without this the test dialled
/// `127.0.0.1:7880` and, on the CI box where that daemon runs, got its AUTH REFUSAL back: a
/// unit test reaching a live service and reporting the rejection as its own failure.
///
/// The server is `vike_backtesthub::backtesthub_server::serve_authed`, hermetic and bound to port 0. This is
/// STRICTLY more coverage than the in-process path it replaces: the run is now marshalled over the real wire.
///
/// ⚠ **KEYED, listing [`test_device_keys`]' device at `admin`**, so a Studio dialling it signs with that key
/// (`st.hub_keys = Some(test_device_keys())`). A Run of a Rhai buffer saves the buffer's DRAFT first (the
/// research-cloud plan's row 5.4, `crate::backend::backtesthub`'s `run_file_of`), and a key-less server refuses
/// every strategy-file save.
pub(super) fn spawn_backtesthub_server(store: Arc<HistoryStoreDataFusion>) -> String {
    let device = test_device();
    let (key_id, public_key) = (device.key_id(), device.public_key().to_vec());
    let list = AccessList::new(move |asked| {
        (asked == key_id).then(|| AccessEntry {
            person: "owner".into(),
            device: "pc".into(),
            role: "admin".into(),
            public_key: public_key.clone(),
            revoked: false,
        })
    });
    spawn_backtesthub_server_keyed(
        store,
        Some(HubKeys::new(Vec::new(), Vec::new()).with_access(list)),
    )
}

/// The one device key these tests' Studios sign with against [`spawn_backtesthub_server`], made once per process.
fn test_device() -> &'static DeviceKey {
    static DEVICE: std::sync::OnceLock<DeviceKey> = std::sync::OnceLock::new();
    DEVICE.get_or_init(|| DeviceKey::generate().expect("a device key").0)
}

/// [`test_device`] as the `HubKeys` a Studio holds ([`StudioState::hub_keys`]).
pub(super) fn test_device_keys() -> HubKeys {
    HubKeys::of_device(test_device().clone())
}

/// [`spawn_backtesthub_server`] KEYED by `keys` (a server's: an access list it admits devices by,
/// decision 0288) — the shape of every deployed backtesthub since the cutover.
pub(super) fn spawn_backtesthub_server_keyed(
    store: Arc<HistoryStoreDataFusion>,
    keys: Option<vike_hub_protocol::auth::HubKeys>,
) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let address = listener.local_addr().expect("resolve assigned port").to_string();
    let handle: Arc<dyn HistoryStore + Send + Sync> = store;
    // The folder a Rhai buffer's draft is saved in and read back from: its own, never the checkout's.
    let strategies = tempfile::tempdir().expect("a strategies folder");
    std::thread::spawn(move || {
        // Its `.rs` strategy files are built by their compiled stand-ins (a shipped daemon hands
        // them to a sandboxed child): this suite tests the shell and the wire, not the sandbox.
        let study = vike_backtesthub::backtesthub_server::StudyDirs {
            strategies: vike_backtesthub::studio_run::StrategyFiles {
                roots: vike_strategy::file::scan::StrategyRoots::mine_only(
                    strategies.path().to_path_buf(),
                ),
                ..vike_backtesthub::studio_run::StrategyFiles::stand_in(vike_strategy_lab::stand_in)
            },
            ..vike_backtesthub::backtesthub_server::StudyDirs::working_directory()
        };
        let _ = vike_backtesthub::backtesthub_server::serve_authed(
            listener,
            handle,
            study,
            keys,
            vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT,
        );
    });
    address
}

/// A temp-dir-backed store seeded with ~400 oscillating 1m bars for `binance/BTCUSDT`, so the
/// default SMA-crossover editor script has something to cross on. Returns the `TempDir` so the
/// caller binds it and keeps the backing directory alive for the test's lifetime (the fragile
/// `std::mem::forget` + shared-temp-path approach from the original plan is deliberately not
/// used here — see Task 2's `run.rs::tests::seeded_store` for the pattern this mirrors).
pub(super) fn seeded_store() -> (tempfile::TempDir, Arc<HistoryStoreDataFusion>) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let bars: Vec<Bar> = (0..400)
        .map(|i| {
            let c = 100.0 + (i % 7) as f64;
            Bar {
                timestamp: 60_000 * (i as i64 + 1),
                open: c,
                high: c,
                low: c,
                close: c,
                volume: 0.0,
                symbol: Some("BTCUSDT".into()),
            }
        })
        .collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .unwrap();
    (dir, Arc::new(store))
}

/// Point `st` at a loopback backtesthub serving `store` ([`spawn_backtesthub_server`]) and ask it whether it
/// answers ([`StudioState::check_server`]), as the desktop does once the device key is seeded: polled until the
/// check and the strategy catalogue it reads have landed, so the server counts as connected.
pub(super) fn connect_to_a_served_backtesthub(
    st: &mut StudioState,
    store: Arc<HistoryStoreDataFusion>,
) {
    st.backend = StudioRunBackend::Source { address: spawn_backtesthub_server(store) };
    st.hub_keys = Some(test_device_keys());
    st.check_server();
    poll_while(st, |st| st.server_check.is_none());
    assert_eq!(st.server_connection(), Ok(()), "the served backtesthub answers");
}

/// [`StudioState::poll`] while `pending` holds, at most a minute: a worker's answer over the loopback wire. A
/// loopback run lands in well under a second on an idle box and took 7 to 14 s on a loaded CI runner
/// (2026-12-02), past the four seconds the run waits had, which then read a stale result.
pub(super) fn poll_while(st: &mut StudioState, pending: impl Fn(&StudioState) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        st.poll();
        if !pending(st) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the worker did not answer within a minute");
}

/// [`poll_while`] the editor's verdict is [`StudioRhaiVerdict::Checking`]: the server's answer about the text
/// on screen, or why there is none.
pub(super) fn settle_rhai(st: &mut StudioState) {
    poll_while(st, |st| st.rhai_verdict() == Some(StudioRhaiVerdict::Checking));
}

/// A channel already carrying `v` — a delivered worker answer, with no thread and no timing.
pub(super) fn ready<T>(v: T) -> Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(v).expect("plant the answer");
    rx
}

/// A build that has already ANSWERED, planted as the dispatch would leave it: `sent` is the
/// source `dispatch_rust_build` captured, `answer` the builder's reply. The tests that only
/// need a delivered answer plant it this way; the one that is ABOUT what gets captured
/// (`an_edit_made_while_the_build_runs_is_not_recorded_as_built`) drives the real dispatch.
pub(super) fn answered_build(
    sent: &str,
    answer: Result<String, String>,
) -> Option<StudioWorkerRustBuildRequest> {
    Some((sent.to_string(), ready(answer.map(|sha| (sha, None)).map_err(Into::into))))
}
