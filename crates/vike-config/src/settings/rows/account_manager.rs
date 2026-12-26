//! The `SETTINGS` rows read by `vike-account-manager`, `vike-secrets` and `vike-boot`.

use super::venue_credential;
use crate::settings::{Layer, Medium, Naming, Scope, Setting};

pub(crate) const ROWS: &[Setting] = &[
    // The Gateway screen editor's WRITE side for the same knob `bridges/aster` reads
    // (`crates/vike-config/src/settings/rows/bridges.rs`'s `ASTER_BUILDER_FEE_RATE`):
    // `vike_account_manager::form`'s `attribution_fields` spells this name as a literal so the LIVE
    // form can offer the field beside the builder CODE it pairs with. It writes and never reads.
    //
    // ⚠ The editor's tiered credential-NAME rows (`ASTER_{LIVE,SIM,TESTNET}_*`, `BINANCE_LIVE_API_*`,
    // `DUKASCOPY_DEMO1_*`/`DUKASCOPY_DEMO2_*`, `FXCM_DEMO_*`, `HYPERLIQUID_{SIM,DEMO,LIVE}_PRIVATE_KEY`,
    // `IG_DEMO_*`, `OANDA_DEMO_*`) left with decision 0156 item 6: the editor writes an account's
    // credential by FIELD (`vike_secrets::save_owned_credentials`), so it spells no such name.
    venue_credential("ASTER_BUILDER_FEE_RATE", "vike-account-manager", "0"),
    // The Gateway screen editor's WRITE side — the twin of the `ASTER_BUILDER_FEE_RATE`
    // `vike-account-manager` row, and the reason the two knobs are spelled out rather than derived:
    // they are two different names with two different units, not one grammar.
    venue_credential("HYPERLIQUID_BUILDER_FEE_TENTHS_BP", "vike-account-manager", "0"),
    Setting {
        name: "VIKE_SETTINGS_DIR",
        krate: "vike-secrets",
        scope: Scope::Vike,
        layer: Layer::Injected,
        naming: Naming::MapLookup,
        medium: Medium::ProcessEnv,
        default: "<none> → the project walk: a checkout's workspace root, else a deployment's own settings/",
    },
    // ⚠ FOUR composition-root rows stood here — `vike-desktop`, `vike-tradehub`, `vike-trader`,
    // `vike-recorder` — and they are now ONE, under `vike-boot`. None of those binaries reads the
    // variable any more: each hands its `std::env::vars()` sweep to `vike_boot::boot`, which owns
    // the startup sequence and performs the project walk ONCE per process. The consolidation is the
    // point rather than a side effect — the walk happening in five places is what made the CI box's "no
    // policy, no credentials, every venue silently paper" expensive to fix, and what let
    // the desktop shell's rolling log file land under a different project from the block describing
    // it.
    Setting {
        name: "VIKE_SETTINGS_DIR",
        krate: "vike-boot",
        scope: Scope::Vike,
        layer: Layer::Injected,
        naming: Naming::MapLookup,
        medium: Medium::ProcessEnv,
        default: "<none> → the project walk; the ONE walk per process, feeding the settings load, the log home, the credential store and the startup disclosure",
    },
    // Row 1.3: the boot's FENCE grants the log directory `vike_log::init` will open, and `$VIKE_LOG_DIR` outranks
    // every other rung there (`vike-log`'s own row), so the boot looks it up too, off the same sweep, for the fence
    // alone (`crates/vike-boot/src/lib.rs`'s `log_dir_override`). It decides no log directory itself.
    Setting {
        name: "VIKE_LOG_DIR",
        krate: "vike-boot",
        scope: Scope::Vike,
        layer: Layer::Injected,
        naming: Naming::MapLookup,
        medium: Medium::ProcessEnv,
        default: "<none> → the fence grants `<project>/settings/state/logs` (and `config.log_dir`) alone",
    },
];
