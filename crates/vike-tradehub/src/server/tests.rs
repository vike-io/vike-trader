//! The node server's unit tests: one child per suite, each reaching `server` items through `use super::*`.
use super::*;

/// The REQ-2 datahub advertisement in `Welcome.features` — served ONLY when configured, and
/// readable by the client-side parser it is spelled for (the round-trip's server half; the
/// client half is pinned in `vike_tradehub_client::proto`'s own tests).
#[cfg(test)]
mod served_features;

/// The REACHABILITY half of this module's contract — the three properties that hold up "auth is
/// defense in depth, the tunnel is the barrier" (see the module doc). Each is stated as a test
/// because each is one edit away from silently evaporating.
#[cfg(test)]
mod exposure;

#[cfg(test)]
mod control_limits;

#[cfg(test)]
mod venue_refusal;

#[cfg(test)]
mod account_refusal;

/// The un-latch of a mount's budget at the control door (decision 0239): [`plan_unlatch`](super::unlatch::plan_unlatch)
/// against the published mount rows, and the verb through `accept_command` into a real core.
#[cfg(test)]
mod unlatch_door;

/// `order_client_id_reuse_refusal` — a `Submit` whose order client id an order of this node already carries is
/// refused in words before the Ack, for every status.
#[cfg(test)]
mod order_client_id_reuse_refusal;

/// `order_on_several_accounts_refusal` — a cancel or modify by an id two accounts' orders carry is refused in the
/// core's words before the Ack (decision 0207's amendment of 2026-11-28).
#[cfg(test)]
mod order_on_several_accounts;

/// A busy core's answer: the refusal frame `tradehub.busy` to a client that reads one, the older `Error` bytes to
/// one that does not.
#[cfg(test)]
mod busy_reply;

/// The closed-market NOTE of the door's answer (decision 0236): an order into a closed market is still sent,
/// and the answer says so in one sentence; the New York daylight-saving boundaries are pinned on both sides.
#[cfg(test)]
mod session_note_door;

/// An opening order the venue's grid refuses, on a symbol the engine already trades, is refused by name at the door
/// and at the Previews from the grid the node holds; a close never is, and with no grid held nothing is.
#[cfg(test)]
mod held_grid_door;

/// A post-only limit order whose price would cross the best bid or ask the node's price tap holds is refused by
/// name at the door (decision 0242, item 8), on every venue that has a post-only order; no book held, a plain
/// limit order, a `paper` book and a venue with no post-only order are not this check's.
#[cfg(test)]
mod post_only_crossing;

#[cfg(test)]
mod lower_command;

/// The ORDER LIST at the door (wave 4): the word beside the lowering, its values and engine verdict, its account.
#[cfg(test)]
mod order_list_door;

/// The COMBO at the door (wave 6): the word beside the lowering, its values, its legs sized, its account.
#[cfg(test)]
mod combo_door;

#[cfg(test)]
mod admits_any_symbol;

/// A reconcile CONFIRM whose row books a symbol the engine does not trade admits it first (a look, nothing
/// committed to the gatewayhub), through a real core.
#[cfg(test)]
mod reconcile_admit_door;

/// The two per-symbol money facts an admission carries (the symbol's own leverage, and, for a symbol
/// quoted in another currency than the account's, the rate that converts it), through a real core.
#[cfg(test)]
mod symbol_money_door;

/// IG's twin of the above: a foreign-quoted epic at IG's contract size (10,000 units), through a real core.
#[cfg(test)]
mod ig_money_door;

/// The same for an IBKR STOCK quoted in another currency than the account's (a live forex quote is the rate), and
/// for a forex pair and a dated future, with an option refused by name.
#[cfg(test)]
mod ibkr_money_door;

/// An IBKR stock whose stream is only DELAYED, through a real core: admitted, priced and recorded as delayed
/// (decision 0140), where the tap used to refuse it by name.
#[cfg(test)]
mod ibkr_delayed_price_door;

/// The same for dukascopy's pair quoted in another money than the account's: the fence of decision 0170
/// relaxed only for an account that converts, and only with the currency and the rate the facts state.
#[cfg(test)]
mod dukascopy_money_door;

/// A `paper` account of dukascopy, fxcm or ibkr, priced through the venue's DEMO login (the owner's ruling of
/// 2026-11-16): its own symbol's lane held and its first price awaited as a demo account's, or every order refused
/// `no price: no demo login for <venue>` when none runs.
#[cfg(test)]
mod paper_demo_login_door;

/// A `paper` account of a venue on a market clock (the FX week) while that market is closed: every order refused in the
/// FX week's words, at the send and at a Preview, and sent as ever once the market is open (the owner, 2026-11-21).
#[cfg(test)]
mod paper_market_clock_door;

/// The same planner under random input: the laws (`plan_submit_symbol` is a pure function of the command,
/// the published block and the facts' answers) that `admits_any_symbol`'s rows only sample.
#[cfg(test)]
mod symbol_admission_property_tests;

#[cfg(test)]
mod bybit_door;
mod hyperliquid_door;

/// Binance's classes beyond a plain perpetual by their user names (decision 0290): a TradFi perpetual, a dated future
/// (`BTCUSDT_261225`), a COIN-M perpetual (`BTCUSD.P`), and an options symbol refused by name.
#[cfg(test)]
mod binance_class_door;

/// A symbol refused for want of its venue's kept list names the fix and is admitted once the list is written, with no
/// restart (decision 0290).
#[cfg(test)]
mod kept_list_door;

/// Polymarket's row: an outcome token id, or a market name the facts source resolves to one, on an engine mounted
/// on no symbol.
#[cfg(test)]
mod outcome_token_door;

// The LINK-LIVENESS suite: a real paper node on a real socket, driven through the crate-private
// `LinkPolicy` seam so the ten-, fifteen- and thirty-second properties are proven at ~30-150x scale
// rather than in seconds each. A child module rather than an integration test because that seam is
// deliberately not public — see the file's own doc, and `crates/vike-trader/src/cmd/
// mcp_node_drop_tests.rs` for the same trade made for the same reason. The `#[cfg(test)]` on the
// declaration is what the src-walking gates read: they resolve the file the way rustc does,
// `#[path]` included (`vike_utility::libm_walk::cfg_test_module_rel_files`), and classify it as TEST
// code, so the module name need not equal the file stem.
#[cfg(test)]
mod server_link_liveness;

// ---------------------------------------------------------------------------------------------
// THE ACCOUNT PLANE'S CEREMONY AND ADVERTISEMENT (`docs/decisions/0065-accounts-are-managed-and-
// the-barrier-is-declared.md`).
//
// ⚠ Every test below hands the source a settings directory that DOES NOT EXIST, and that is the
// assertion rather than a shortcut: the ceremony is decided BEFORE the store is opened —
// `apply_set_setting`'s ordering, so a refused ceremony costs no lock and cannot be distinguished
// from an accepted one by timing what the store did. A refusal that reached the store first would
// fail here by returning the store's message instead of the ceremony's.
// ---------------------------------------------------------------------------------------------
#[cfg(test)]
mod account_plane;

/// The per-write re-check of a device connection's access row and the journal's person (decision 0288): a lowered
/// role or a revoke refuses the next write while reads go on, and an accepted command names alice's device.
#[cfg(test)]
mod access_recheck;

/// [`account_admission`] — the AUTHORIZATION half of `docs/decisions/0065`'s barrier, driven over
/// every scope the wire has.
///
/// ⚠ **This module exists because a mutation proved the decision was unratcheted.** On 2026-09-17
/// the accepting arm was widened to `(Some(src), _)` and the scope refusal deleted — any
/// authenticated peer, Observe included, reaching `SetCredential` — and `cargo nextest run` over
/// `vike-tradehub`, `vike-tradehub-client`, `vike-ops`, `vike-trader`, `vike-account-manager` and
/// `vike-secrets` reported **2911 passed**. Nothing looked. The decision could not be driven from a
/// test at all while it lived inside the `Request::Account` arm, because `Request::Account` has one
/// construction site in the tree and it is that arm; every account test called
/// `AccountAdminSource::apply` directly, BELOW the check.
///
/// So the assertions below are deliberately exhaustive over `Scope` rather than a happy-path pair:
/// a fourth variant must redden this file rather than silently inherit whichever branch it falls in.
#[cfg(test)]
mod account_admission;

/// **The handshake's closed-gate check** — [`handshake::scope_admission`], the FIRST of the account
/// boundary's two layers (`docs/decisions/0070`).
///
/// ⚠ These tests did not exist before the function did, and could not: the check lived inside
/// `run_handshake`, which takes a `&mut TcpStream`. Measured on `main` at the time — nothing under
/// `crates/vike-tradehub/tests/` named `run_handshake` or `Scope::Account` at all, so the one check
/// between a peer CLAIMING admin and the account plane was covered by nothing.
#[cfg(test)]
mod scope_admission;

/// **The invitation's registration door** (decision 0288 item 7.3) — `register::register` over a real store, its
/// transaction forwarded to a real gatewayhub (row 1.3).
#[cfg(test)]
mod register_door;

/// **A gatewayhub over `dir`'s store that takes the key writes this node forwards** (row 1.3: it is the one daemon
/// that opens `keys.db`), and the Trade link to it: the real server over scripted lanes
/// (`vike_gatewayhub::testkit`). Hold the gateway for as long as the link is used.
#[cfg(test)]
fn key_gateway(
    dir: &std::path::Path,
) -> (vike_gatewayhub::testkit::gateway::LoopbackGateway, vike_gatewayhub_client::client::GatewayLink)
{
    use vike_gatewayhub::testkit::gateway::{LoopbackGateway, TradeKit, trade_keys};
    let gw = LoopbackGateway::start_trade_with(
        vike_gatewayhub::testkit::data::DataLaneScript::new(&[]),
        vike_gatewayhub::testkit::rest::RestLaneScript::new(),
        vike_gatewayhub::testkit::trade::TradeLaneScript::new(&["binance"]),
        vike_gatewayhub::server::limits::ServerConfig::PRODUCTION,
        TradeKit { settings_dir: Some(dir.to_path_buf()), ..TradeKit::default() },
    );
    // The production reply bounds: each key write commits a synced store transaction, which a loaded one-process test
    // run (every test's stores syncing at once) took past the test kit's 5 s.
    let link =
        gw.link_with(trade_keys(), vike_gatewayhub_client::client::GatewayTimings::default());
    (gw, link)
}

/// **A gatewayhub that does not answer**: the Trade link to a loopback port nothing listens on.
#[cfg(test)]
fn down_gateway() -> vike_gatewayhub_client::client::GatewayLink {
    use vike_gatewayhub::testkit::gateway::{fast_timings, trade_keys};
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("an ephemeral loopback port, released at once");
    vike_gatewayhub_client::client::GatewayLink::new(addr.to_string(), trade_keys())
        .with_timings(fast_timings())
}
