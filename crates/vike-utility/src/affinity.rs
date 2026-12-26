//! Opt-in HFT thread-to-core pinning. No Python twin — this is Rust-runtime infrastructure.
//!
//! The live core is a dedicated-blocking-thread design (market-data-reader pump · single-writer core ·
//! `ExecutionClientActor`). By default the OS scheduler is free to migrate those threads across cores, which
//! adds cache-miss + wakeup jitter to the arc-swap hot hop the `p99<10µs` gate measures. Pinning
//! each latency-sensitive thread to a fixed core removes that jitter — the last HFT latency lever.
//!
//! **OFF by default.** Pinning only helps on a dedicated colocated trading host; on the desktop-GUI
//! box most users run it can *hurt* (fighting the scheduler, starving the egui/wgpu render thread).
//! So it is driven by the spec a composition root installed from its `config.pin_cores` settings
//! row ([`install_pin_spec`]; only `vike-tradehub` installs one) and by nothing else: the library
//! reads no environment (decision 0111 retired `VIKE_PIN_CORES`, which refuses startup naming the
//! row). No row ⇒ every `pin_current_thread` call is a no-op and the app behaves exactly as before;
//! an EMPTY row pins nothing either.
//!
//! ## `config.pin_cores` grammar
//!
//! A comma-separated list of `role:core` pairs, e.g. `md:28,core:29,exec:30`.
//! - `role` is one of the [`Role`] labels (`md`, `core`, `exec`); unknown roles are ignored.
//! - `core` is a 0-based logical core id. An id outside the process's allowed set is skipped with
//!   a warn; an unparseable one leaves the role unpinned, silently.
//! - A role absent from the spec is never pinned (its threads float, as today).
//!
//! Each thread calls [`pin_current_thread`] with its role as the FIRST thing in its body (before the
//! hot loop). It logs its outcome ONCE at spawn (`info` on success, `warn` on a bad/unavailable
//! core) — never on the hot path.
//!
//! Note (coarse v1): all threads sharing a role pin to the SAME core. For a focused single-symbol
//! HFT deployment that is the intent; a many-symbol deployment that wants per-feed cores is a future
//! refinement of the grammar, not a change to this seam.
//!
//! **Why it lives here, behind the off-by-default `affinity` feature.** It names no execution type: it
//! sat in `vike-execution` only because the core and the order plane link that crate, so a feed that
//! pins a thread had to link the execution crate too. Here it costs a pinning caller nothing it does not
//! already link, and a crate that names `vike-utility` for `hex` compiles no `core_affinity`. Every
//! caller turns the feature on through its OWN edge; one process links one copy of this crate, so the
//! spec the root installs is the one every pinned thread reads.

use std::sync::OnceLock;

use tracing::{info, warn};

/// The `config.pin_cores` settings row, as the composition root installed it ([`install_pin_spec`]).
/// Unset (nothing installed) and `Some(None)` (no row) both mean "no spec from the row".
static INSTALLED_SPEC: OnceLock<Option<String>> = OnceLock::new();

/// **Install the settings row's pinning spec — once, before any pinned thread is spawned.** The
/// library takes the value as a parameter; the binary that loaded the settings hands it over (the
/// `vike_backtest` `install_paramscan_threads` shape). A second call is ignored: the first answer is the
/// one every thread already pinned by.
pub fn install_pin_spec(spec: Option<String>) {
    // `Err` = already installed; the first answer stands (documented above).
    let _ = INSTALLED_SPEC.set(spec);
}

/// A pinnable thread role. The string form is what appears in `config.pin_cores`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A market-data reader pump (venue quote/trade/book feed).
    MarketData,
    /// The single-writer core thread (`th-core`) — the arc-swap hot hop.
    Core,
    /// A venue `ExecutionClientActor` command thread.
    Execution,
}

impl Role {
    /// The token matched against `config.pin_cores` keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::MarketData => "md",
            Role::Core => "core",
            Role::Execution => "exec",
        }
    }
}

/// Parse `config.pin_cores` text into the core id assigned to `role`, if any.
///
/// Pure (takes the spec string, does no env read or pinning) so it is unit-testable. Returns `None`
/// when the spec is empty, `role` is absent, or its value is not a valid `usize`.
pub fn core_for_role(spec: &str, role: Role) -> Option<usize> {
    let key = role.as_str();
    spec.split(',')
        .filter_map(|pair| pair.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
}

/// Pin the CURRENT thread to the core assigned to `role` by the installed `config.pin_cores` spec,
/// if any.
///
/// No-op (and silent) when no spec names `role` — the default. When one does name a core, pins and
/// logs the outcome ONCE. Safe to call from any thread; call it before the thread's work loop.
/// `label` is a short thread identifier for the log line (e.g. `"binance"`).
pub fn pin_current_thread(role: Role, label: &str) {
    let spec = match INSTALLED_SPEC.get().and_then(Option::as_deref) {
        Some(s) if !s.trim().is_empty() => s,
        _ => return, // no spec, or an empty one ⇒ pinning disabled: the default desktop path
    };
    let Some(core_id) = core_for_role(spec, role) else {
        return; // spec present but this role isn't listed ⇒ leave the thread floating
    };

    // core_affinity enumerates the cores the process is actually allowed to run on; index into that
    // rather than assuming a dense 0..N so a cgroup/taskset-restricted process can't pin off-set.
    let available = core_affinity::get_core_ids().unwrap_or_default();
    match available.iter().find(|c| c.id == core_id) {
        Some(target) if core_affinity::set_for_current(*target) => {
            info!(role = role.as_str(), label, core = core_id, "pinned thread to core");
        }
        Some(_) => {
            warn!(
                role = role.as_str(),
                label,
                core = core_id,
                "core pin call failed; thread floats"
            );
        }
        None => {
            warn!(
                role = role.as_str(),
                label,
                core = core_id,
                available = available.len(),
                "requested core not in the process's allowed set; thread floats"
            );
        }
    }
}

#[cfg(test)]
#[path = "affinity_tests.rs"]
mod tests;
