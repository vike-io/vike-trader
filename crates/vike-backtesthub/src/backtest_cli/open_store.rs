//! `backtest`'s ONE store opening: settings, the `--store` refusal, the route.

use std::process::ExitCode;
use std::sync::Arc;

// The hist ROUTE. ⚠ It was DECLARED here until 2026-09-23 and moved DOWN, because `vike-report`
// became the fourth reader and cannot name this crate: both declare layer 45, and
// `crates/vike-ops/tests/architecture/layer_gate.rs` refuses a same-rank edge. The home was arithmetic rather
// than taste — `vike_datahub_client::route`'s own module doc argues it, and the comment above
// states the same fact from the other side: this is the one crate both `vike-trader` and this one
// take as a normal dependency, which is what makes it a place two readers can agree in.
use vike_datahub_client::route::history_route;
use vike_model::run_request::flag_vocab::store_flag_removed;
// The TRAIT, so the ONE `Arc<dyn HistoryStore + Send + Sync>` binding above the sweep branch can be
// annotated. The unsize coercion used to happen implicitly at four `Arc::new(store)` call sites,
// one per ladder arm; it happens once now, and the annotation is what performs it.
use vike_data::HistoryStore;
use vike_hub_protocol::frame::HubDial;

use super::args::RunArgs;

pub(super) struct OpenedStore {
    pub(super) provenance: String,
    pub(super) store: Arc<dyn HistoryStore + Send + Sync>,
}

/// `booted` is this process's one boot (`super::serve::boot_root`): its settings name the datahub,
/// and its credential store holds the device key the dial signs with.
pub(super) fn open_store(
    booted: &vike_boot::Booted,
    run: &RunArgs,
) -> Result<OpenedStore, ExitCode> {
    let settings = &booted.settings;
    // The one-shot run's sweep pool takes the `preferences.sweep_threads` row too: the `--addr`
    // arm installs it in `serve.rs`, and the two arms never share a process.
    vike_backtest::search::paramscan::install_paramscan_threads(settings.preferences.sweep_threads);
    // ⚠ **`--store DIR` is REFUSED on the run path since 2026-09-25**, and refused BY NAME rather
    // than ignored: the owner closed the local READ door, so every run reads history through a
    // datahub. Somebody passing it believes a directory will be read, and the message names the
    // one command that gives them that run now. `--store` is a declared (hidden) flag of `RunArgs` so that `clap` consumes its value instead
    // of mistaking it for the profile path, which is what lets this refusal be the message they see.
    if run.store.is_some() {
        eprintln!("{}", store_flag_removed("backtesthub"));
        return Err(ExitCode::FAILURE);
    }

    // ⚠ **The WIRE is the only route** (`docs/decisions/0084-only-the-datahub-touches-the-store.md`):
    // the hist store has ONE reader, the datahub, and everything else asks it over the wire. Until
    // 2026-09-25 `--store` ON THE LINE opted out; the owner closed that door, so no setting and no
    // flag selects a local read here any more. `--archive`, the other local read, was deleted on
    // the owner's ruling of 2026-11-06.
    //
    // ⚠ The ADDRESS comes from the settings — which means the DATABASE on a migrated box, through
    // the same boot the daemon arm reads (owner ruling, 2026-09-23: "all settings have to live in
    // sqlite"). A box has ONE answer to "where is my datahub", and an env-only ladder here would
    // have given this arm a different one from the `--addr` arm.
    let route = history_route(settings.config.datahub_addr.as_deref());
    // ⚠ **ONE provenance for the whole run, and it is what every record below says.** Until
    // 2026-09-25 three records disagreed on a WIRE run: `DataFingerprint.store` named the datahub
    // (0084 fixed that one), while the run manifest's `"store"` and the search identity's
    // `store` still recorded the LOCAL root this process resolved — a directory nothing opened.
    // With the local arm closed those records would have been false on EVERY run, so they all take
    // this value: the datahub's address.
    // ⚠ A search STARTED before this change recorded its local root, so resuming it now compares
    // unequal and is refused. That is the honest outcome: the identity it recorded was wrong.
    let provenance = route.label();
    // An UNREADABLE store warns and continues (`vike_datahub_client::route::routed_hub_keys` argues that disposition).
    let keys = vike_datahub_client::route::routed_hub_keys(
        crate::binutil::backtest_device_key(&booted.store),
        route.hub(),
    );
    // ⚠ Through the box's `config.hub_proxy` when it has one (decision 0342): this one-shot arm is the engine
    // `vike-trader backtest run --local` spawns on the PC, a client of the datahub its rows name (a cloud's
    // `localhost:7878` is reached only through the tunnel's port). The served arm (`serve.rs`) never reads the row.
    // `vike_client::resolved::hub_dial`'s pairing, spelled here because this crate does not link `vike-client`.
    let dial = HubDial { proxy: settings.config.hub_proxy, target: route.hub().to_string() };
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(vike_datahub_client::HistoryStoreDatahub::dialled(dial, keys));
    Ok(OpenedStore { provenance, store })
}
