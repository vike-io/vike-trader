//! The shared store double the Studio's two disclosure tests refuse a catalog scan with.
//!
//! MOVED here, not copied. It grew inside `crates/vike-studio/tests/headless/picker_disclosure.rs`, which
//! drives `StudioSlicePicker::ui` alone; `crates/vike-studio/tests/headless/studio_shell_render/mod.rs` then needed
//! the same refusal in order to drive the SHELL's central-panel placeholder rather than the
//! picker's toolbar, and this repo's standing rule is that a law spelled twice is the defect. The
//! suites that share it are modules of ONE binary (`tests/headless/main.rs`, which declares this
//! module once), so it compiles once; until 2026-10-31 each was its own binary with its own copy.
//! The precedent is `crates/vike-chart/tests/headless/common/mod.rs`, which moved
//! that crate's `Case` harness out of `draw_characterization.rs` the day a second file needed it.
//!
//! ⚠ **The two tests split the SURFACE, not the fixture.** `picker_disclosure.rs` asserts what the
//! TOOLBAR shows (`StudioSlicePicker::ui`'s combo text and its `⚠ scan failed` chip);
//! `studio_shell_render/mod.rs` asserts what the CENTRAL PANEL shows, which is a second rendering of
//! the same fact and a second place it was once rendered as a lie —
//! `crates/vike-studio/src/studio/center.rs`'s `empty_state` says so in its own doc, and until
//! that file existed nothing reached it.
//!
//! ⚠ **This double overrides `list_series` and NOTHING else**, which is the whole failure it
//! models: the picker's walk is ONE call of that catalog verb — `vike_studio_core::series_lists`,
//! which folds `bar_series`/`tick_series`/`depth_only_series`'s three filters over a single
//! `list_series` answer (it used to be three calls that happened to agree) — so the picker treats
//! a refusal as one indivisible outcome rather than listing whichever part answered, by
//! construction rather than by three impls staying in step.
//!
//! ⚠ ...and what that leaves the SHELL test, which reads more of the store than the picker does.
//! `crates/vike-data/src/store/hist.rs`'s `inventory` is a DEFAULTED trait verb and is not overridden
//! here, and that default REFUSES — deliberately, its own doc says, so no caller is handed a
//! fabricated empty inventory beside a refused series list. So over this double the Studio's
//! Data pane reads as a FAILED store too, but with the DEFAULT's words ("this store cannot
//! enumerate its inventory"), not [`REASON`]: an assertion that [`REASON`] reached the screen can
//! only have been satisfied by the picker's half, which is what the shell test claims and all it
//! claims. It says nothing about the Data pane on purpose — an honest half, not an unstated gap.
//! (This paragraph used to say the default answered an empty `Ok`; it has not since the catalog
//! pair moved to refusing defaults, and `crates/vike-studio/src/backend/catalog.rs`'s module doc names
//! the stores where the two verbs genuinely CAN disagree.)
//!
//! ⚠ **The posed-state fixture family lives here too, and it MOVED — never copied.**
//! [`empty_store`] / [`seeded_store`] / [`qa_name`] / [`state`] grew inside
//! `crates/vike-studio/tests/headless/studio_shell_render/mod.rs`, and
//! `crates/vike-studio/tests/headless/tessellation_goldens.rs` then became their second consumer: the
//! goldens record the SAME posed shell the a11y suite drives, so both files need the same
//! workspace-scrubbed `StudioState` over the same store shapes, and a fixture spelled twice
//! drifts exactly the way a law spelled twice does. [`state`]'s field scrub is the READ half of
//! the workspace hazard the render suite's module doc walks through — it is what makes a frame
//! (and therefore a frame RECORD) machine-independent instead of a copy of whichever
//! `studio_workspace.json` the box last wrote — and its qa-name round-trip assert guards the
//! WRITE half: `crates/vike-studio/src/studio/mod.rs`'s `new_with_qa` silently IGNORES a name it
//! does not recognise, and a session that fell through that way restores the developer's real
//! workspace AND leaves `qa_workspace_readonly` false, so the first rendered frame could persist
//! the pose over the developer's own file.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{HistoryStore, HistoryStoreError, SeriesId};
use vike_marketdata::Bar;
use vike_store::HistoryStoreDataFusion;
use vike_studio::{
    StudioAutorun, StudioChatApiKeys, StudioEditorPane, StudioPage, StudioShell, StudioState,
    StudioStrategySource, StudioTab,
};

/// The planted reason, so an assertion can prove the STORE's own words reach the operator rather
/// than a generic message the picker made up.
pub const REASON: &str = "datahub <host>:7878: connection refused";

/// A `HistoryStore` whose CATALOG verb refuses — the shape of a `HistoryStoreDatahub` talking to a server
/// that went away. Every other verb is off the picker's walk and says so if reached; the walk
/// touches `list_series` only, so a working stub here would be dead code posing as coverage.
pub struct RefusingCatalogStore;

fn off_walk(verb: &str) -> HistoryStoreError {
    HistoryStoreError::Query(format!(
        "RefusingCatalogStore: {verb} is not part of the picker's walk"
    ))
}

impl HistoryStore for RefusingCatalogStore {
    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        Err(HistoryStoreError::Query(REASON.to_string()))
    }

    // ---- everything below is unreachable for the picker's walk ----
    vike_data::hist_store_stubs!(refuse(off_walk): all);
}

// ============================ the posed-state fixture family ============================

/// A store that ANSWERED and holds nothing — the control every disclosure assertion over the
/// shell needs in order to mean anything, and the empty-store pose of the goldens suite. A real
/// `HistoryStoreDataFusion` rather than a memory double: its `list_series` returns a real empty answer
/// somebody computed, where a double would reach the same value through the trait DEFAULT — the
/// weaker fixture, and one that cannot hold bars anyway.
///
/// The `TempDir` comes back because the store keeps reading that directory on every frame;
/// dropping it would delete the store out from under the harness.
pub fn empty_store() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).expect("open hist store"));
    (dir, store)
}

/// [`empty_store`] plus 400 one-minute `binance/BTCUSDT` bars on a deterministic wave.
///
/// A wave rather than the sawtooth `crates/vike-studio/src/studio/mod.rs`'s own `seeded_store` uses,
/// and the same series `crates/vike-studio/examples/studio_shot.rs` captures with, because this
/// fixture has a second job: it must give the RESULTS pane a moving equity curve and real trades
/// to plot, not merely give `▶ Run` something to enable on.
pub fn seeded_store() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = HistoryStoreDataFusion::open(dir.path()).expect("open hist store");
    let base: i64 = 1_767_225_600_000;
    let bars: Vec<Bar> = (0..400)
        .map(|i| {
            let t = i as f64;
            let close = 60_000.0 + 2.0 * t + 400.0 * (t / 14.3).sin();
            let open = 60_000.0 + 2.0 * (t - 1.0) + 400.0 * ((t - 1.0) / 14.3).sin();
            Bar {
                timestamp: base + 60_000 * i,
                open,
                high: open.max(close) + 25.0,
                low: open.min(close) - 25.0,
                close,
                volume: 10.0 + (t / 5.0).cos().abs() * 90.0,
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
        .expect("append bars");
    (dir, Arc::new(store))
}

/// The raw tab name `vike-desktop`'s `main.rs` reads out of `VIKE_STUDIO_TAB` and hands to
/// `crates/vike-studio/src/studio/mod.rs`'s `new_with_qa`, parsed back there by `from_qa_str`.
///
/// Exhaustive on purpose: an EIGHTH `StudioTab` is a compile error here rather than a tab the
/// consuming suites silently never pose. (It said "a seventh" until Research became the seventh.)
pub fn qa_name(t: StudioTab) -> &'static str {
    match t {
        StudioTab::Sweep => "sweep",
        StudioTab::Strategy => "strategy",
        StudioTab::Data => "data",
        StudioTab::Indicators => "indicators",
        StudioTab::Saved => "saved",
        StudioTab::Research => "research",
        StudioTab::Chat => "chat",
    }
}

/// A `StudioState` posed on `tab` and scrubbed of everything a restored workspace could have
/// carried in. See this module's doc for the WRITE hazard the qa constructor closes and the READ
/// hazard these field resets close — and for the maintenance obligation both consumers
/// inherit: a new field on `crates/vike-studio/src/studio/workspace.rs`'s `StudioWorkspace` must join
/// this reset, or every frame rendered over it becomes machine-dependent again.
pub fn state(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
    tab: StudioTab,
    keys: StudioChatApiKeys,
) -> StudioState {
    let name = qa_name(tab);
    assert_eq!(
        StudioTab::from_qa_str(name),
        Some(tab),
        "{name:?} must parse back to the tab it names: an unrecognised name is IGNORED, and the \
         session then restores the workspace AND leaves qa_workspace_readonly false"
    );
    let st = posed(store, dir, name, keys);
    assert_eq!(st.right_tab, tab, "the QA tab override must actually take");
    assert_eq!(st.shell, StudioShell::Classic, "a tab's name poses the classic shell");
    st
}

/// A `StudioState` posed on the PAGE `page` of the pages shell, by the page's own pose name
/// (`StudioPage::qa_name`), scrubbed as [`state`] is.
pub fn page_state(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
    page: StudioPage,
    keys: StudioChatApiKeys,
) -> StudioState {
    let st = posed(store, dir, page.qa_name(), keys);
    assert_eq!(
        (st.shell, st.page),
        (StudioShell::Pages, page),
        "{:?} must open the pages shell on its page: an unrecognised name is IGNORED, and the \
         session then restores the workspace AND leaves qa_workspace_readonly false",
        page.qa_name()
    );
    st
}

/// A `StudioState` posed on the STRATEGY PAGE of the pages shell (`vike_studio::QA_STRATEGY_PAGE`), over the
/// default Rhai buffer, scrubbed as [`state`] is.
pub fn strategy_page_state(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
    keys: StudioChatApiKeys,
) -> StudioState {
    let st = posed(store, dir, vike_studio::QA_STRATEGY_PAGE, keys);
    assert!(
        st.shell == StudioShell::Pages
            && st.page == StudioPage::Strategies
            && st.strategy_page.open,
        "the strategy page's pose name must open it: an unrecognised name is IGNORED"
    );
    st
}

/// The pose `name` through the QA constructor, scrubbed of what a restored workspace carried in.
fn posed(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    dir: &tempfile::TempDir,
    name: &str,
    keys: StudioChatApiKeys,
) -> StudioState {
    let mut st = StudioState::new_with_qa(
        store.clone(),
        dir.path().to_path_buf(),
        keys,
        Some(name),
        StudioAutorun::Off,
    );
    st.editor = StudioEditorPane::default();
    st.saved_source = st.editor.source().to_string();
    st.editor_collapsed = false;
    st.tools_collapsed = false;
    st.editor_width = vike_ui_theme::value::studio::EDITOR_DEFAULT_WIDTH;
    st.template_index = 0;
    // The strategy source and its per-source selection are restored too since the workspace
    // persists them: a box last left in Strategy file (or Native) mode would otherwise pose every frame in
    // that mode. `poll()` at the top of the first frame then re-checks the default buffer as Rhai.
    st.strategy_source = StudioStrategySource::Rhai;
    st.picked_file.clear();
    st.file_params.clear();
    st.rust_file.clear();
    // A box whose real workspace would not parse poses a refusal line in the Strategy pane.
    st.workspace_refused = None;
    st
}

/// Bind an ephemeral loopback listener, serve the COMPUTE verbs over `store` on a detached
/// thread, and return the address a [`vike_studio::StudioRunBackend::Source`] should dial.
///
/// ⚠ **This exists because `StudioRunBackend::Local` was deleted**
/// (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`). A Studio run
/// leaves the process now, so a test that needs a RESULT needs something to answer it — and the
/// DEFAULT address is a real deployed daemon's. Without this, `start_run` dialled
/// `127.0.0.1:7880` and, on the CI box where that daemon runs, came back with its AUTH REFUSAL:
/// a test reaching a live service and reporting the rejection as its own failure.
///
/// The server is `vike_backtesthub::backtesthub_server::serve_authed`, hermetic and bound to port 0. This is
/// STRICTLY more coverage than the in-process path it replaces: the run is marshalled over the real wire now.
///
/// ⚠ **KEYED, listing [`test_device_keys`]' device at `admin`**, so a Studio dialling it signs with that key
/// (`st.hub_keys = Some(test_device_keys())`), and over its OWN strategies folder: a Run of a Rhai buffer saves
/// the buffer's draft first (the research-cloud plan's row 5.4), which a key-less server refuses, and the draft
/// lands in that folder, never in the checkout.
///
/// ⚠ Nothing joins the thread. The listener dies with the process, which is what every other
/// ephemeral-server harness in this workspace does; a test that wants determinism about SHUTDOWN
/// needs a different tool than this one.
#[must_use]
pub fn spawn_backtesthub_server(store: Arc<dyn HistoryStore + Send + Sync>) -> String {
    use vike_hub_protocol::access::{AccessEntry, AccessList};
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
    let keys = vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new()).with_access(list);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let address = listener.local_addr().expect("resolve assigned port").to_string();
    let strategies = tempfile::tempdir().expect("a strategies folder");
    std::thread::spawn(move || {
        let study = vike_backtesthub::backtesthub_server::StudyDirs {
            // The checkout's strategy library behind the folder: the catalogue's starters are its marked files (U33).
            strategies: vike_backtesthub::studio_run::StrategyFiles::hub(
                vike_strategy::file::scan::StrategyRoots {
                    mine: strategies.path().to_path_buf(),
                    library: Some(
                        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies"),
                    ),
                },
            ),
            ..vike_backtesthub::backtesthub_server::StudyDirs::working_directory()
        };
        let _ = vike_backtesthub::backtesthub_server::serve_authed(
            listener,
            store,
            study,
            Some(keys),
            vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT,
        );
    });
    address
}

/// The one device key a Studio of these suites signs with against [`spawn_backtesthub_server`], made once per
/// process.
fn test_device() -> &'static vike_hub_protocol::access::DeviceKey {
    static DEVICE: std::sync::OnceLock<vike_hub_protocol::access::DeviceKey> =
        std::sync::OnceLock::new();
    DEVICE.get_or_init(|| vike_hub_protocol::access::DeviceKey::generate().expect("a device key").0)
}

/// [`test_device`] as the `HubKeys` a Studio holds (`StudioState::hub_keys`).
#[must_use]
pub fn test_device_keys() -> vike_hub_protocol::auth::HubKeys {
    vike_hub_protocol::auth::HubKeys::of_device(test_device().clone())
}
