//! The grid follower (decision 0337): a kept row the datahub moved reaches the core as ONE journaled `AdmitSymbol`, the
//! mounted symbol's and a declared leg's stating its grid alone and an admitted symbol's the full refresh; an equal row
//! asks nothing, a venue not named is not looked at, and a facts read that fails sends nothing until it heals.

use std::sync::Arc;

use super::*;
use vike_model::{Contract, Instrument, SymbolProperties};

/// The symbols no other suite of this binary holds, on binance: one per test, since the tests run at once.
const MOUNTED: &str = "GRIDMOUNTUSDT";
const ADMITTED: &str = "GRIDADMITUSDT";
const LEG: &str = "GRIDLEGUSDT";

fn props(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: 0.001, ..Default::default() }
}

/// binance's kept list as it is held, with the row `raw` at `tick` in it. One hold at a time, so two tests' rows
/// both stay.
fn hold_row(raw: &str, tick: f64) -> String {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    crate::testutil::hold_door_lists();
    let base = raw.trim_end_matches("USDT");
    let ours = Instrument::new(Venue::Binance, raw, base, "USDT", Contract::CryptoSpot)
        .with_properties(props(tick));
    let mut rows: Vec<Instrument> = vike_catalog::kept_list("binance")
        .map(|rows| rows.iter().filter(|r| r.raw_symbol != raw).cloned().collect())
        .unwrap_or_default();
    let ours = vike_catalog::spelled(vec![ours]).remove(0);
    let user = vike_catalog::user_name_of_row(&ours).expect("a spelled row");
    rows.push(ours);
    vike_catalog::hold_kept_list("binance", rows);
    user
}

/// A registry whose facts look-up (the gatewayhub's answer, here the keyless one) states `facts`' grid, or fails.
fn registry(facts: Arc<Mutex<Result<SymbolProperties, String>>>) -> TradeLeaseRegistry {
    let registry = TradeLeaseRegistry::default();
    registry.bind_keyless_facts(move |_, _| {
        Some(
            facts
                .lock()
                .unwrap()
                .clone()
                .map_err(|why| (vike_utility::errors::FailureOutcome::NotSent, why)),
        )
    });
    registry
}

fn mounted_grid(command: &Command) -> (&str, &SymbolAdmission) {
    match command {
        Command::AdmitSymbol(admission) => (admission.symbol.as_str(), admission),
        other => panic!("expected an AdmitSymbol, got {other:?}"),
    }
}

/// **The mounted symbol's grid follows the datahub's row**: the start's grid and the row agree, so nothing is sent;
/// the row moves and the facts state it, so ONE grid-alone `AdmitSymbol` is sent and the held grid moves; the same
/// row again sends nothing, and a pass over another venue looks at none of it.
#[test]
fn a_moved_row_of_the_mounted_symbol_is_one_grid_alone_admission() {
    let symbol = hold_row(MOUNTED, 0.1);
    let facts = Arc::new(Mutex::new(Ok(props(0.1))));
    let registry = registry(Arc::clone(&facts));
    let key = vike_execution::testing::account_key("binance");
    registry.note_own_grid(key, &symbol, Some(&props(0.1)));
    assert!(registry.follow_grids(None).is_empty(), "the start's grid is the row's");

    hold_row(MOUNTED, 0.5);
    *facts.lock().unwrap() = Ok(props(0.5));
    assert!(registry.follow_grids(Some(&[Venue::Okx])).is_empty(), "another venue's pass");
    let sent = registry.follow_grids(Some(&[Venue::Binance]));
    assert_eq!(sent.len(), 1, "{sent:?}");
    let (named, admission) = mounted_grid(&sent[0]);
    assert_eq!(named, symbol);
    assert!(admission.states_the_grid_alone(), "the mount's grid alone: {admission:?}");
    assert_eq!(admission.grid.tick_size, Some(0.5));
    assert_eq!(registry.held_grid(key, &symbol).expect("held").tick_size, Some(0.5));
    assert!(registry.follow_grids(None).is_empty(), "the same row again");
}

/// **A declared leg's grid follows the datahub's row as the mount's does** (decision 0337 items 3 and 6): the moved row
/// is ONE grid-alone `AdmitSymbol` of the leg, and once its engine stopped a further move sends nothing.
#[test]
fn a_moved_row_of_a_declared_leg_is_one_grid_alone_admission() {
    let leg = hold_row(LEG, 0.1);
    let facts = Arc::new(Mutex::new(Ok(props(0.1))));
    let registry = registry(Arc::clone(&facts));
    let key = vike_execution::testing::account_key("binance#LEG");
    registry.note_leg_grids(key, &[(leg.clone(), props(0.1))]);
    assert!(registry.follow_grids(None).is_empty(), "the start's grid is the row's");

    hold_row(LEG, 0.5);
    *facts.lock().unwrap() = Ok(props(0.5));
    let sent = registry.follow_grids(Some(&[Venue::Binance]));
    assert_eq!(sent.len(), 1, "{sent:?}");
    let (named, admission) = mounted_grid(&sent[0]);
    assert_eq!((named, admission.route_key), (leg.as_str(), key));
    assert!(admission.states_the_grid_alone(), "the leg's grid alone: {admission:?}");
    assert_eq!(admission.grid.tick_size, Some(0.5));
    assert!(registry.follow_grids(None).is_empty(), "the same row again");

    registry.engine_stopped(key);
    hold_row(LEG, 0.25);
    *facts.lock().unwrap() = Ok(props(0.25));
    assert!(registry.follow_grids(None).is_empty(), "a stopped engine holds no leg");
}

/// **An admitted symbol gets the full refresh at once**; a facts read that fails, or that still states the held grid,
/// sends nothing and is asked again at the next pass.
#[test]
fn a_moved_row_of_an_admitted_symbol_is_its_refresh_and_a_failed_read_waits() {
    let symbol = hold_row(ADMITTED, 0.1);
    let facts = Arc::new(Mutex::new(Ok(props(0.1))));
    let registry = registry(Arc::clone(&facts));
    let key = vike_execution::testing::account_key("binance#GRID");
    registry.admitted.lock().unwrap().insert((key, symbol.clone()));
    let admission = registry.reread(key, &symbol).expect("the first answer");
    assert_eq!(admission.grid.tick_size, Some(0.1));
    assert!(registry.follow_grids(None).is_empty(), "the answer's grid is the row's");

    hold_row(ADMITTED, 0.25);
    *facts.lock().unwrap() = Err("the gatewayhub did not answer".into());
    assert!(registry.follow_grids(None).is_empty(), "a failed read sends nothing");
    *facts.lock().unwrap() = Ok(props(0.1));
    assert!(
        registry.follow_grids(None).is_empty(),
        "facts behind the datahub's row: nothing yet, asked again"
    );
    *facts.lock().unwrap() = Ok(props(0.25));
    let sent = registry.follow_grids(None);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let (named, refresh) = mounted_grid(&sent[0]);
    assert_eq!((named, refresh.route_key), (symbol.as_str(), key));
    assert_eq!(refresh.grid.tick_size, Some(0.25));
}

/// **The push wakes the follower** with the venue it named.
#[test]
fn a_push_names_its_venue_to_the_follower() {
    grid_moved(Venue::Bybit);
    let moved = wait_moved(Duration::from_secs(1)).expect("woken");
    assert!(moved.contains(&Venue::Bybit), "{moved:?}");
}
