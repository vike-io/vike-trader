//! Start-time CONTRACT pre-fetch: a dedicated, best-effort `contractDetails` round-trip that reads the engine symbol's
//! contract facts (its multiplier, the point value the engine books a fill by) into `vike_model::SymbolProperties`, for
//! `VenueAdapterIbkr`'s start (`crates/bridges/vike-ibkr/src/adapter.rs`).
//!
//! **It feeds no grid** (decision 0337, the owner's ONE grid source): the mounted symbol's price and lot grid are the
//! datahub's row, which the gatewayhub's start hands the engine and lends the exec; the start states none of its own
//! (`grid_source` `NoGrid`), and this read writes no bands (the row's, which the facts source alone writes:
//! `crate::instrument::any_symbol`, "The grid"). The details' own grid fields ride the answer unread.
//!
//! IBKR has NO keyless public contract endpoint: a contract's details live behind a live `contractDetails` request. The
//! exec connection's transport is consumed by the `ExecutionClientActor` thread (no synchronous handle), so this opens its
//! OWN throwaway ibapi socket connection, mirroring [`crate::HistoricalFetcher::connect`], on the dedicated
//! `data_client_id`, issues one `contract_details`, and drops the connection. Best-effort: `None` on ANY failure
//! (unparseable symbol, cpapi backend, unreachable Gateway, empty reply), so the start books the default point value.
//! Behind `ibkr-socket` (where ibapi exists). Ports nothing.

use std::time::Duration;

use ibapi::client::blocking::Client;

use crate::config::IbkrConfig;
use crate::feed::price::session::session_for;
use crate::feed::socket::pump_contract;
use crate::instrument::any_symbol::socket::text_of;
use crate::instrument::contract::{
    IbkrContract, contract_details_to_properties, contract_of_user_name, resolve_multiplier,
};
use crate::transport::gateway_gate::gate_for;
use crate::transport::socket::OPEN_DEADLINE;
use vike_model::SymbolProperties;
use vike_venues::IbkrBackend;

/// Best-effort `contractDetails` → the contract facts for the start: only its multiplier is read (the start's contract
/// value). Returns `None` (⇒ the default point value) when:
/// - the user name `symbol` has no kept row, or its row's wire does not name one contract
///   (`crate::instrument::contract::contract_of_user_name`);
/// - the backend is `cpapi` — that path has no socket listener on `config.port`, so a socket connect
///   would only fast-fail;
/// - the Gateway/TWS is unreachable, or IB returns no details for the contract.
///
/// NEVER panics. The `data_client_id` connection is a transient one-shot: it connects → fetches →
/// drops synchronously at start time. A data connection that is ALREADY up under that id (the gatewayhub's
/// price stream of an admitted stock, shared with the any-symbol lookup: `crate::feed::price::session`) is used
/// as it is instead, because a second client under the id is refused (error 326).
pub fn fetch_ibkr_properties(config: &IbkrConfig, symbol: &str) -> Option<SymbolProperties> {
    fetch_within(config, symbol, OPEN_DEADLINE)
}

/// [`fetch_ibkr_properties`] with the network half under a `within` bound (`GatewayGate::dial`: one dial at a time per
/// gateway, spaced after the previous one): a gateway that takes the connection and never answers leaves the default
/// point value standing, it does not hold the start.
pub(crate) fn fetch_within(
    config: &IbkrConfig,
    symbol: &str,
    within: Duration,
) -> Option<SymbolProperties> {
    // cpapi speaks REST, not the socket protocol — skip the doomed connect.
    if config.backend == IbkrBackend::Cpapi {
        return None;
    }
    let contract = match contract_of_user_name(symbol) {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!(%symbol, reason = %why, "ibkr properties: unusable symbol");
            return None;
        }
    };
    let config = config.clone();
    let gateway = format!("{}:{}", config.host, config.port);
    match gate_for(&gateway)
        .dial("contract pre-fetch", within, move || Ok(fetch_blocking(&config, &contract)))
        .0
    {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(%symbol, error = %e, "ibkr properties: pre-fetch abandoned");
            None
        }
    }
}

/// The blocking `ibapi` round trip of [`fetch_within`].
fn fetch_blocking(config: &IbkrConfig, contract: &IbkrContract) -> Option<SymbolProperties> {
    // A data connection that is up under this id (the price stream's, shared with the any-symbol lookup:
    // `crate::feed::price::session`) is used as it is: a second client under the id is error 326. With none up, the
    // throwaway connection of old.
    let live = session_for(config).live();
    let own;
    let client: &Client = match &live {
        Some(lease) => lease.client(),
        None => {
            let addr = format!("{}:{}", config.host, config.port);
            own = Client::connect(&addr, config.data_client_id).ok()?;
            &own
        }
    };
    let ibkr = pump_contract(contract);
    let rows = client.contract_details(&ibkr).fetch().ok()?;
    // The multiplier is read across EVERY row before the first is taken: the reply is a ladder
    // (`resolve_multiplier`'s doc), and only a unanimous one — or the operator's claim — names
    // the started contract's size.
    // An unsent multiplier is `""`, which `resolve_multiplier` reads as a row that states no size.
    let words: Vec<String> = rows.iter().map(|d| text_of(d.contract.multiplier.as_ref())).collect();
    let multiplier =
        resolve_multiplier(contract.multiplier.as_deref(), words.iter().map(String::as_str));
    let first = rows.into_iter().next()?;
    // The class comes from the contract WE asked about, not from the reply (`contract_of_user_name` resolved the
    // operator's kept row to a `SecType`, IBKR's own word).
    Some(contract_details_to_properties(
        &contract.sec_type,
        first.min_tick,
        // ibapi 4 reports an unsent lot grid / minimum as `None`; 3.x said `0.0`, the inert case.
        first.size_increment.unwrap_or(0.0),
        first.min_size.unwrap_or(0.0),
        multiplier,
    ))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::transport::socket::socket_tests::{QUICK, TEST_BOUND, silent_gateway};

    /// A gateway that takes the connection and never answers leaves the default point value standing,
    /// within the bound, instead of holding the start.
    #[test]
    fn the_contract_prefetch_gives_up_on_a_silent_gateway() {
        crate::testing::hold_operator_rows();
        let (_gateway, config) = silent_gateway();
        let began = Instant::now();
        assert!(fetch_within(&config, "AAPL", TEST_BOUND).is_none());
        assert!(began.elapsed() < QUICK, "waited {:?}", began.elapsed());
    }

    /// **The pre-fetch feeds no grid**: its source asks no market rule and no price, and writes no bands (decision 0337,
    /// the owner's one grid source: the datahub's row).
    #[test]
    fn the_contract_prefetch_reads_no_rule_and_writes_no_band() {
        let src = include_str!("properties.rs");
        let code = &src[src.find("use std::time").expect("the imports")
            ..src.find("#[cfg(test)]").expect("the tests")];
        for read in ["rule_bands", "band_price", "grid_tick_of", "with_tick_scheme"] {
            assert!(!code.contains(read), "the pre-fetch asks `{read}`");
        }
    }
}
