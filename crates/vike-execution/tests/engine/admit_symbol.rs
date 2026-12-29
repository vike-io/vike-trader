//! `Engine::admit_symbol` (decision 0173): an account's engine takes a second symbol ON
//! DEMAND, with that symbol's own facts, and everything downstream of the admission reads the
//! ORDER's symbol rather than the mounted one.
//!
//! Before it, the only ways a symbol joined an engine were `extra_symbols` written at assembly and
//! `lower_combo`'s submit-time push, and neither brought a grid: an order on the second symbol was
//! snapped on the MOUNTED symbol's tick and lot (proved on the CI box, 2026-10-17: an ETH price rounded to
//! BTC's 0.1 tick). These tests pin the admitted behaviour, and, just as hard, that an UNadmitted
//! symbol and the mounted one behave exactly as they did.

use vike_execution::testing::RecordingClient;
use vike_execution::{
    AdmitOutcome, Engine, EventBusFold, EventBusOutbox, EventHandler, MAX_EXTRA_SYMBOLS,
    SymbolAdmission, state_hash,
};
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, PositionSide};
use vike_model::{ContractValue, OrderRequest, RiskLimits, SymbolGrid};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_execution::testing::EngineBuilder;
use vike_marketdata::Symbol;

const VENUE: Venue = Venue::Binance;
const MOUNTED: &str = "BTCUSDT";
const SECOND: &str = "ETHUSDT";

/// A BTC engine on the coarse grid its instrument has: tick 0.1, lot 0.001.
pub(crate) fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits { tick_size: Some(0.1), lot_size: Some(0.001), ..RiskLimits::new() };
    EngineBuilder { venue: VENUE, symbol: MOUNTED.into(), limits, ..Default::default() }.build()
}

/// ETH's own, finer, grid (`unadmit_symbol` admits it too).
pub(crate) fn eth() -> SymbolAdmission {
    SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
        symbol: SECOND.into(),
        grid: SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.0001), ..SymbolGrid::default() },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }
}

fn buy(order_client_id: &str, symbol: &str, px: f64, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(px),
        timestamp: 1,
        ..Default::default()
    }
}

fn fill(order_client_id: &str, trade_id: &'static str, symbol: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        trade_id: trade_id.into(),
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 2,
        mark_price: None,
        position_side: PositionSide::Both,
    })
}

fn size(e: &Engine<RecordingClient<OrderSessions>>, symbol: &str) -> Option<f64> {
    e.account
        .positions
        .get(&(vike_model::InstrumentKey::new(VENUE, symbol), PositionSide::Both))
        .map(|p| p.size)
}

/// A price for `symbol` on the engine's board, so the admitted symbol has a mark like a fed one.
fn priced(e: &mut Engine<RecordingClient<OrderSessions>>, symbol: &str, px: f64) {
    e.price_board.set_mark(vike_model::InstrumentKey::new(VENUE, symbol), px, 1);
}

fn submitted(e: &mut Engine<RecordingClient<OrderSessions>>, req: &OrderRequest) -> OrderRequest {
    e.submit_order(req, 1, &mut EventBusOutbox::default());
    e.client.submissions.pop().expect("the order reached the client")
}

/// PINNED, not endorsed: with no admission, a foreign symbol keeps being judged on the mounted
/// grid. Every path that submits on a symbol it did not admit (declared strategy legs, combos,
/// deribit option tickets, backtests) depends on this staying byte-identical until the engine is
/// made to fail closed per venue (decision 0173 item 7).
#[test]
fn an_unadmitted_foreign_symbol_is_still_judged_on_the_mounted_grid() {
    let mut e = engine();
    let sent = submitted(&mut e, &buy("c1", SECOND, 3000.456, 0.12346));
    assert!((sent.price.unwrap() - 3000.4).abs() < 1e-9, "price {:?}", sent.price);
    assert!((sent.qty - 0.123).abs() < 1e-9, "qty {}", sent.qty);
}

#[test]
fn an_admitted_symbol_is_snapped_on_its_own_grid() {
    let mut e = engine();
    assert_eq!(e.admit_symbol(&eth()), AdmitOutcome::Admitted);
    priced(&mut e, SECOND, 3000.0);
    let sent = submitted(&mut e, &buy("c1", SECOND, 3000.456, 0.12346));
    assert!((sent.price.unwrap() - 3000.45).abs() < 1e-9, "price {:?}", sent.price);
    assert!((sent.qty - 0.1235).abs() < 1e-9, "qty {}", sent.qty);
    // The mounted symbol is untouched by it.
    let btc = submitted(&mut e, &buy("c2", MOUNTED, 60_000.06, 0.12346));
    assert!((btc.price.unwrap() - 60_000.0).abs() < 1e-9, "price {:?}", btc.price);
    assert!((btc.qty - 0.123).abs() < 1e-9, "qty {}", btc.qty);
}

#[test]
fn admission_opens_the_symbol_to_the_fold() {
    let mut e = engine();
    // An external fill (no order client id of ours) on a symbol the engine does not trade is the account-wide
    // stream's noise and is dropped.
    let early = e.on_event(&fill("", "t1", SECOND, 1.0, 3000.0), &mut EventBusOutbox::default());
    assert!(matches!(early, EventBusFold::Dropped), "{early:?}");
    assert_eq!(size(&e, SECOND), None);

    assert_eq!(e.admit_symbol(&eth()), AdmitOutcome::Admitted);
    assert!(e.accepts_symbol_key(SECOND.into()));
    e.on_event(&fill("", "t2", SECOND, 1.0, 3000.0), &mut EventBusOutbox::default());
    assert_eq!(size(&e, SECOND), Some(1.0), "an external fill on an admitted symbol folds");
}

#[test]
fn a_fill_of_an_order_on_the_admitted_symbol_folds_into_that_symbol_only() {
    let mut e = engine();
    e.admit_symbol(&eth());
    priced(&mut e, SECOND, 3000.0);
    submitted(&mut e, &buy("c1", SECOND, 3000.0, 0.5));
    e.on_event(&fill("c1", "t1", SECOND, 0.5, 3000.0), &mut EventBusOutbox::default());
    assert_eq!(size(&e, SECOND), Some(0.5));
    assert_eq!(size(&e, MOUNTED), None, "the mounted symbol's position never moved");
}

#[test]
fn a_fill_of_an_unknown_symbol_is_still_refused() {
    let mut e = engine();
    e.admit_symbol(&eth());
    let r = e.on_event(&fill("", "t1", "SOLUSDT", 1.0, 150.0), &mut EventBusOutbox::default());
    assert!(matches!(r, EventBusFold::Dropped), "{r:?}");
    assert_eq!(size(&e, "SOLUSDT"), None);
    assert!(!e.accepts_symbol_key("SOLUSDT".into()));
}

/// PINNED, not endorsed: this is WHY the control door refuses a symbol of the other contract kind than the
/// engine's (`crates/vike-tradehub/src/server/symbol_admission/money_model.rs`'s `contract_kind_refusal`; the bybit demo
/// proof lost the fills of a dated future and a spot pair this way). The engine itself admits an inverse symbol
/// into a linear engine without a word, and from then on `Account::kind_is_unknown_for` DROPS the fill of every
/// symbol with no row in the (sparse) contract-value grid: the mounted linear one included. The fill is the
/// venue's; the node books nothing. The test that flips when the mixed money model is built is this one.
#[test]
fn an_engine_that_admitted_an_inverse_symbol_drops_the_fills_of_its_linear_ones() {
    let mut e = engine();
    e.on_event(&fill("", "t0", MOUNTED, 1.0, 60_000.0), &mut EventBusOutbox::default());
    assert_eq!(size(&e, MOUNTED), Some(1.0), "a linear engine books its mounted symbol");

    let inverse = SymbolAdmission {
        symbol: "BTCUSD".into(),
        contract_value: Some(ContractValue::inverse(1.0)),
        ..eth()
    };
    assert_eq!(
        e.admit_symbol(&inverse),
        AdmitOutcome::Admitted,
        "the engine itself does not refuse"
    );
    assert!(e.account.kind_is_unknown_for(MOUNTED), "no grid row: the kind is unknown");

    let dropped =
        e.on_event(&fill("", "t1", MOUNTED, 1.0, 60_000.0), &mut EventBusOutbox::default());
    assert!(matches!(dropped, EventBusFold::Dropped), "{dropped:?}");
    assert_eq!(size(&e, MOUNTED), Some(1.0), "the second fill was dropped, not booked");
    e.admit_symbol(&eth());
    let dropped = e.on_event(&fill("", "t2", SECOND, 1.0, 3_000.0), &mut EventBusOutbox::default());
    assert!(
        matches!(dropped, EventBusFold::Dropped),
        "a dated future or a spot pair is lost the same way"
    );
    assert_eq!(size(&e, SECOND), None);
}

/// Each refusal names its reason and changes NOTHING: not the symbol set, not the limits.
#[test]
fn a_half_resolved_or_unwelcome_admission_is_refused_and_changes_nothing() {
    let mut e = engine();
    let before_extra = e.extra_symbols().to_vec();
    let before_limits = e.gate.limits.clone();

    let no_tick = SymbolAdmission {
        grid: SymbolGrid { tick_size: None, lot_size: Some(0.1), ..SymbolGrid::default() },
        ..eth()
    };
    assert_eq!(e.admit_symbol(&no_tick), AdmitOutcome::Refused("grid-incomplete"));
    let no_lot = SymbolAdmission {
        grid: SymbolGrid { tick_size: Some(0.1), lot_size: None, ..SymbolGrid::default() },
        ..eth()
    };
    assert_eq!(e.admit_symbol(&no_lot), AdmitOutcome::Refused("grid-incomplete"));
    let blank = SymbolAdmission { symbol: "  ".into(), ..eth() };
    assert_eq!(e.admit_symbol(&blank), AdmitOutcome::Refused("empty-symbol"));

    assert_eq!(e.extra_symbols(), before_extra);
    assert_eq!(*e.gate.limits, before_limits);
}

#[test]
fn the_mounted_symbol_is_a_no_op() {
    let mut e = engine();
    let before = e.gate.limits.clone();
    // A grid BESIDE another fact (here a mark, the shape the door's first price states) is no statement of the grid.
    let mounted = SymbolAdmission { symbol: MOUNTED.into(), initial_mark: Some(60_000.0), ..eth() };
    assert!(!mounted.states_the_grid_alone());
    assert_eq!(e.admit_symbol(&mounted), AdmitOutcome::Mounted);
    assert!(e.extra_symbols().is_empty());
    assert_eq!(
        *e.gate.limits, before,
        "its scalars ARE its grid; a row would be a copy that drifts"
    );
}

/// **A statement of the MOUNTED symbol's grid ALONE restates its four scalars** (decision 0337: the venue's grid moved),
/// and the next order is rounded on the new tick and lot. It writes nothing else: no row (the scalars ARE the mount's
/// grid), no extra symbol, no margin row. A grid that misses its tick or its lot is no such statement and changes
/// nothing; so is one that states anything beside its grid (every shape a producer wrote before: a mark, a unit, a
/// rate, a margin rate), which an older journal holds and must fold as it did.
#[test]
fn a_statement_of_the_mounts_grid_alone_restates_its_scalars_and_the_next_order_rounds_on_them() {
    let mut e = engine();
    let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
    let coarser = SymbolGrid {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_notional: Some(5.0),
        min_qty: Some(0.02),
        on_demand: false,
        tick_bands: None,
    };
    let incomplete = SymbolAdmission::mount_grid(
        route_key,
        MOUNTED,
        SymbolGrid { tick_size: None, ..coarser.clone() },
    );
    let before = e.gate.limits.clone();
    assert_eq!(e.admit_symbol(&incomplete), AdmitOutcome::Mounted);
    assert_eq!(*e.gate.limits, before, "no tick: no statement of the grid, nothing moves");
    let with_rate = SymbolAdmission {
        initial_margin_requirement: Some(0.5),
        ..SymbolAdmission::mount_grid(route_key, MOUNTED, coarser.clone())
    };
    assert!(!with_rate.states_the_grid_alone(), "a margin rate beside it: the older shape");

    let statement = SymbolAdmission::mount_grid(route_key, MOUNTED, coarser);
    assert!(statement.states_the_grid_alone());
    assert_eq!(e.admit_symbol(&statement), AdmitOutcome::Mounted);
    let grid = e.gate.limits.grid_for(MOUNTED.into());
    assert_eq!(
        (grid.tick_size, grid.lot_size, grid.min_notional, grid.min_qty),
        (Some(0.5), Some(0.01), Some(5.0), Some(0.02)),
        "the four scalars are the statement's"
    );
    assert!(
        e.gate.limits.grid_row(MOUNTED.into()).is_none(),
        "no row: the scalars ARE the mount's grid"
    );
    assert!(e.extra_symbols().is_empty());
    assert_eq!(e.gate.limits.initial_margin_for(MOUNTED.into()), before.initial_margin_requirement);

    let sent = submitted(&mut e, &buy("c1", MOUNTED, 60_000.2, 0.12346));
    assert!((sent.price.unwrap() - 60_000.0).abs() < 1e-9, "the new 0.5 tick: {:?}", sent.price);
    assert!((sent.qty - 0.12).abs() < 1e-9, "the new 0.01 lot: {}", sent.qty);
}

/// **A PAPER engine's mount takes the contract value an admission states, and tells its book** (the owner's
/// ruling of 2026-11-16: an IG epic's unit is its facts' `contractSize`, which no name states). A demo engine's
/// mount keeps the unit its start read, and so does an engine nobody told its tier.
#[test]
fn a_paper_engines_mount_takes_the_stated_contract_value_and_tells_its_book() {
    let epic = SymbolAdmission {
        symbol: MOUNTED.into(),
        grid: SymbolGrid::default(),
        contract_value: Some(ContractValue::linear(10_000.0)),
        ..eth()
    };
    for (tier, takes) in [
        (Some(vike_model::AccountTier::Paper), true),
        (Some(vike_model::AccountTier::Demo), false),
        (None, false),
    ] {
        let mut e = engine();
        if let Some(tier) = tier {
            e.set_tier(tier);
        }
        assert_eq!(e.admit_symbol(&epic), AdmitOutcome::Mounted, "{tier:?}");
        let want = if takes { ContractValue::linear(10_000.0) } else { ContractValue::default() };
        assert_eq!(e.account.contract_value_of_key(MOUNTED.into()), want, "{tier:?}");
        let told = if takes { vec![(MOUNTED.to_string(), want)] } else { Vec::new() };
        assert_eq!(e.client.contract_values, told, "{tier:?}");
        assert!(e.extra_symbols().is_empty(), "{tier:?}");
    }
}

/// Repeating the command (the node re-sends it after a restart) refreshes the row and grows
/// nothing.
#[test]
fn a_repeated_admission_refreshes_the_grid_and_adds_nothing() {
    let mut e = engine();
    assert_eq!(e.admit_symbol(&eth()), AdmitOutcome::Admitted);
    priced(&mut e, SECOND, 3000.0);
    let coarser = SymbolAdmission {
        grid: SymbolGrid { tick_size: Some(0.05), lot_size: Some(0.0001), ..SymbolGrid::default() },
        ..eth()
    };
    assert_eq!(e.admit_symbol(&coarser), AdmitOutcome::Refreshed);
    assert_eq!(e.extra_symbols(), vec![SECOND.to_string()]);
    let sent = submitted(&mut e, &buy("c1", SECOND, 3000.026, 0.1));
    // a buy goes down: 3000.02 on the old 0.01 tick, 3000.00 on the fresh 0.05
    assert!((sent.price.unwrap() - 3000.0).abs() < 1e-9, "the fresh tick rules: {:?}", sent.price);
}

#[test]
fn the_extra_symbol_cap_refuses_the_next_symbol_but_not_a_refresh() {
    let mut e = engine();
    for i in 0..MAX_EXTRA_SYMBOLS {
        let a = SymbolAdmission { symbol: format!("COIN{i}USDT"), ..eth() };
        assert_eq!(e.admit_symbol(&a), AdmitOutcome::Admitted, "symbol {i}");
    }
    let one_more = SymbolAdmission { symbol: "ONEMOREUSDT".into(), ..eth() };
    assert_eq!(e.admit_symbol(&one_more), AdmitOutcome::Refused("symbol-cap"));
    assert!(!e.accepts_symbol_key("ONEMOREUSDT".into()));
    let refresh = SymbolAdmission { symbol: "COIN0USDT".into(), ..eth() };
    assert_eq!(
        e.admit_symbol(&refresh),
        AdmitOutcome::Refreshed,
        "a known symbol is not 'one more'"
    );
}

#[test]
fn a_contract_value_is_installed_only_when_it_is_not_the_default() {
    let mut e = engine();
    let ten = ContractValue::linear(10.0);
    e.admit_symbol(&SymbolAdmission { contract_value: Some(ten), ..eth() });
    assert_eq!(e.account.contract_value_of_key(SECOND.into()), ten);
    assert_eq!(
        e.account.contract_value_of_key(MOUNTED.into()),
        ContractValue::linear(1.0),
        "BTC unchanged"
    );
    // Re-admitted with the default value, the row leaves the sparse grid again.
    e.admit_symbol(&SymbolAdmission { contract_value: Some(ContractValue::linear(1.0)), ..eth() });
    assert!(e.account.contract_value_grid().is_empty());
    // A degenerate factor folds to 1.0 like every other value entering the money path.
    e.admit_symbol(&SymbolAdmission { contract_value: Some(ContractValue::linear(-3.0)), ..eth() });
    assert!(e.account.contract_value_grid().is_empty());
}

/// A restart restores the positions AND the admitted symbols (their set, their `on_demand` grid
/// rows and their contract values): a position the engine does not know it trades would be judged
/// on the mounted grid until the node's re-admission landed. The node still re-sends the command
/// with fresh facts, which refreshes the row.
#[test]
fn a_restart_keeps_the_position_and_the_admission() {
    let mut live = engine();
    live.admit_symbol(&SymbolAdmission {
        contract_value: Some(ContractValue::linear(10.0)),
        ..eth()
    });
    priced(&mut live, SECOND, 3000.0);
    submitted(&mut live, &buy("c1", SECOND, 3000.0, 0.5));
    live.on_event(&fill("c1", "t1", SECOND, 0.5, 3000.0), &mut EventBusOutbox::default());
    let snap = live.snapshot_state();

    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    assert_eq!(size(&booted, SECOND), Some(0.5), "the position came back");
    assert!(booted.accepts_symbol_key(SECOND.into()), "so did the symbol");
    assert_eq!(booted.gate.limits.symbol_rows.grids(), live.gate.limits.symbol_rows.grids());
    assert_eq!(booted.account.contract_value_of_key(SECOND.into()), ContractValue::linear(10.0));
    // The node's re-admission refreshes it; it does not grow the set.
    assert_eq!(booted.admit_symbol(&eth()), AdmitOutcome::Refreshed);
    assert_eq!(booted.extra_symbols(), vec![SECOND.to_string()]);
}

/// Only an ON-DEMAND admission is restored: a declared leg is configuration the mount re-states,
/// and the cap and a declared row are never overwritten by it.
#[test]
fn a_restart_restores_only_on_demand_admissions() {
    let mut live = engine();
    live.push_extra_symbol("LEGUSDT".into());
    live.gate.limits.symbol_rows.set_grid(
        Symbol::new("LEGUSDT"),
        SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.5), ..SymbolGrid::default() },
    );
    live.admit_symbol(&eth());
    let snap = live.snapshot_state();

    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    assert!(booted.accepts_symbol_key(SECOND.into()));
    assert!(!booted.accepts_symbol_key("LEGUSDT".into()), "a declared leg is the mount's to state");
    assert!(booted.gate.limits.symbol_rows.grid(Symbol::new("LEGUSDT")).is_none());
}

/// Replay determinism at the engine: an engine rebuilt from its own snapshot (the replay base) is
/// the same state, `state_hash` included, with an admitted symbol, its grid row and its contract
/// value in it; and two engines fed the same admission and orders hash alike.
#[test]
fn an_admitted_engine_survives_a_snapshot_round_trip_with_the_same_hash() {
    vike_order_sessions::test_support::in_table(|| {
        let build = || {
            let mut e = engine();
            e.admit_symbol(&SymbolAdmission {
                contract_value: Some(ContractValue::linear(10.0)),
                initial_mark: Some(3000.0),
                initial_mark_ms: None,
                ..eth()
            });
            submitted(&mut e, &buy("c1", SECOND, 3000.0, 0.5));
            e.on_event(&fill("c1", "t1", SECOND, 0.5, 3000.0), &mut EventBusOutbox::default());
            e
        };
        let (a, b) = (build(), build());
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| state_hash(&[a.snapshot_state()])),
            vike_order_sessions::test_support::in_table(|| state_hash(&[b.snapshot_state()]))
        );

        let snap = a.snapshot_state();
        let back = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| state_hash(&[back.snapshot_state()])),
            vike_order_sessions::test_support::in_table(|| state_hash(&[snap]))
        );
        assert!(back.accepts_symbol_key(SECOND.into()));
        assert_eq!(*back.gate.limits, *a.gate.limits);
    })
}

fn mode_of(e: &Engine<RecordingClient<OrderSessions>>, symbol: &str) -> vike_model::MarginMode {
    e.account
        .positions
        .get(&(vike_model::InstrumentKey::new(VENUE, symbol), PositionSide::Both))
        .map(|p| p.margin_mode)
        .expect("the symbol has a position")
}

/// **An admission states the margin mode the NEXT position on its symbol opens in** (decision 0218): an
/// isolated-only perpetual books `Isolated`, a spot pair `Cash`, every other admitted symbol `Cross` as it
/// always did. The mode is the admission's COMPLETE statement: a repeat with none (or with `Cross`) removes
/// it, and a position already open keeps the mode it was born in.
#[test]
fn an_admission_that_states_a_margin_mode_books_the_next_position_in_it() {
    use vike_model::MarginMode::{Cash, Cross, Isolated};
    let mut e = engine();
    assert_eq!(e.account.default_margin_mode_of(SECOND), Cross, "nothing stated, nothing booked");
    e.admit_symbol(&SymbolAdmission { margin_mode: Some(Isolated), ..eth() });
    assert_eq!(e.account.default_margin_mode_of(SECOND), Isolated);
    assert_eq!(
        e.account.default_margin_mode_of(MOUNTED),
        Cross,
        "the mounted symbol is not touched"
    );

    e.on_event(&fill("", "t1", SECOND, 1.0, 3000.0), &mut EventBusOutbox::default());
    assert_eq!(mode_of(&e, SECOND), Isolated, "born isolated, not cross");

    // A repeat admission is the whole statement: a spot pair is cash, then nothing is cross again, and the
    // position that is already open keeps the mode it was born in.
    e.admit_symbol(&SymbolAdmission { margin_mode: Some(Cash), ..eth() });
    assert_eq!(e.account.default_margin_mode_of(SECOND), Cash);
    e.admit_symbol(&SymbolAdmission { margin_mode: None, ..eth() });
    assert_eq!(e.account.default_margin_mode_of(SECOND), Cross);
    e.admit_symbol(&SymbolAdmission { margin_mode: Some(Isolated), ..eth() });
    e.admit_symbol(&SymbolAdmission { margin_mode: Some(Cross), ..eth() });
    assert_eq!(e.account.default_margin_mode_of(SECOND), Cross, "Cross is the sparse default");
    assert_eq!(mode_of(&e, SECOND), Isolated, "an open position keeps its own mode");
}

/// The mounted symbol's mode is the MOUNT's (`Account::with_default_margin_modes`): an admission of the
/// mounted symbol writes nothing, whatever mode it states.
#[test]
fn a_mode_on_the_mounted_symbols_admission_is_not_read() {
    let mut e = engine();
    let mounted = SymbolAdmission {
        symbol: MOUNTED.into(),
        margin_mode: Some(vike_model::MarginMode::Isolated),
        ..eth()
    };
    assert_eq!(e.admit_symbol(&mounted), AdmitOutcome::Mounted);
    assert_eq!(e.account.default_margin_mode_of(MOUNTED), vike_model::MarginMode::Cross);
}

/// The admitted mode is runtime state: it is in the snapshot (and only then, so an engine that was never
/// admitted a mode keeps the bytes and the hash it always had), it survives the replay rebuild and the boot
/// restore, and a restart that lost the node's re-admission still opens the next position in it.
#[test]
fn an_admitted_margin_mode_is_snapshotted_restored_and_absent_when_unstated() {
    use vike_model::MarginMode::Isolated;
    let mut plain = engine();
    plain.admit_symbol(&eth());
    let json = serde_json::to_string(&plain.snapshot_state()).unwrap();
    assert!(!json.contains("admitted_margin_modes"), "an unstated mode writes no key: {json}");

    let mut live = engine();
    live.admit_symbol(&SymbolAdmission { margin_mode: Some(Isolated), ..eth() });
    let snap = live.snapshot_state();
    assert_eq!(snap.account.admitted_margin_modes, vec![(Symbol::new(SECOND), Isolated)]);
    assert_ne!(
        vike_order_sessions::test_support::in_table(|| state_hash(std::slice::from_ref(&snap))),
        vike_order_sessions::test_support::in_table(|| state_hash(&[plain.snapshot_state()]))
    );

    let replayed = Engine::from_snapshot(
        &snap,
        RecordingClient::<OrderSessions>::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("the snapshot restores");
    assert_eq!(replayed.account.default_margin_mode_of(SECOND), Isolated, "the replay base");
    assert_eq!(
        vike_order_sessions::test_support::in_table(|| state_hash(&[replayed.snapshot_state()])),
        vike_order_sessions::test_support::in_table(|| state_hash(std::slice::from_ref(&snap)))
    );

    let mut booted = engine();
    booted.restore_runtime_state(&snap);
    assert_eq!(booted.account.default_margin_mode_of(SECOND), Isolated, "the boot restore");
    booted.on_event(&fill("", "t1", SECOND, 1.0, 3000.0), &mut EventBusOutbox::default());
    assert_eq!(mode_of(&booted, SECOND), Isolated, "before the node's re-admission lands");
}

fn failing_closed() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine();
    e.gate.limits.deny_unadmitted_symbols = true;
    e
}

fn sent_count(e: &Engine<RecordingClient<OrderSessions>>) -> usize {
    e.client.submissions.len()
}

fn denied_reasons(outbox: &mut EventBusOutbox) -> Vec<String> {
    std::mem::take(&mut outbox.0)
        .into_iter()
        .filter_map(|event| match event {
            Event::OrderDenied(d) => Some(vike_execution::testing::said(
                d.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )),
            _ => None,
        })
        .collect()
}

/// **The engine fails closed** where the mount asks it to: an order on a symbol it was never told
/// about is DENIED, never rounded onto the mounted grid and signed. A refused or lost admission
/// therefore stops the order. The mounted symbol, a declared leg and an admitted symbol pass.
#[test]
fn a_fail_closed_engine_denies_a_symbol_it_was_never_told_about() {
    let mut e = failing_closed();
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&buy("c1", SECOND, 3000.0, 0.5), 1, &mut outbox);
    assert_eq!(sent_count(&e), 0, "nothing reached the venue client");
    assert_eq!(denied_reasons(&mut outbox), vec!["symbol-not-admitted".to_string()]);

    // A refused admission (a half-resolved grid) leaves it unadmitted, so the order is still denied.
    let no_lot = SymbolAdmission {
        grid: SymbolGrid { tick_size: Some(0.1), lot_size: None, ..SymbolGrid::default() },
        ..eth()
    };
    assert!(matches!(e.admit_symbol(&no_lot), AdmitOutcome::Refused(_)));
    e.submit_order(&buy("c2", SECOND, 3000.0, 0.5), 1, &mut outbox);
    assert_eq!(sent_count(&e), 0);
    assert_eq!(denied_reasons(&mut outbox), vec!["symbol-not-admitted".to_string()]);

    // The mounted symbol is unchanged; a declared leg passes; an admitted symbol passes.
    e.submit_order(&buy("c3", MOUNTED, 60_000.0, 0.5), 1, &mut outbox);
    e.push_extra_symbol("LEGUSDT".into());
    e.submit_order(&buy("c4", "LEGUSDT", 10.0, 0.5), 1, &mut outbox);
    e.admit_symbol(&eth());
    priced(&mut e, SECOND, 3000.0);
    e.submit_order(&buy("c5", SECOND, 3000.0, 0.5), 1, &mut outbox);
    assert_eq!(sent_count(&e), 3);
    assert!(denied_reasons(&mut outbox).is_empty());
}

/// Without the flag nothing changed: the pinned behaviour of every path that never opted in.
#[test]
fn the_flag_off_engine_still_judges_a_foreign_symbol_on_the_mounted_grid() {
    let mut e = engine();
    assert!(!e.gate.limits.deny_unadmitted_symbols);
    let sent = submitted(&mut e, &buy("c1", SECOND, 3000.456, 0.12346));
    assert!((sent.price.unwrap() - 3000.4).abs() < 1e-9);
}

/// An admitted symbol's row is its WHOLE grid: a floor the venue publishes none of is unconstrained,
/// never the mounted symbol's number (which would deny a valid small order here).
#[test]
fn an_admitted_grid_without_a_floor_does_not_inherit_the_mounted_symbols() {
    let limits = RiskLimits {
        tick_size: Some(0.1),
        lot_size: Some(0.001),
        min_qty: Some(1.0),
        min_notional: Some(100_000.0),
        ..RiskLimits::new()
    };
    let mut e =
        EngineBuilder { venue: VENUE, symbol: MOUNTED.into(), limits, ..Default::default() }
            .build();
    e.admit_symbol(&eth());
    priced(&mut e, SECOND, 3000.0);
    let sent = submitted(&mut e, &buy("c1", SECOND, 3000.0, 0.01));
    assert!((sent.qty - 0.01).abs() < 1e-9, "no inherited min_qty 1.0: {}", sent.qty);
    assert_eq!(e.client.submissions.len(), 0);
    let mut btc = buy("c2", MOUNTED, 60_000.0, 0.01);
    btc.timestamp = 1;
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&btc, 1, &mut outbox);
    assert_eq!(
        denied_reasons(&mut outbox),
        vec!["below-min-qty".to_string()],
        "BTC keeps its floor"
    );
}

/// Re-admitting a symbol the mount DECLARED (a strategy leg) keeps its declared row and does not
/// mark it on-demand, so its market orders (it has a feed) are not denied; a refresh without a
/// contract value leaves the one an earlier admission installed.
#[test]
fn a_declared_leg_keeps_its_row_and_a_refresh_keeps_the_contract_value() {
    let mut e = engine();
    e.push_extra_symbol(SECOND.into());
    let declared =
        SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.5), ..SymbolGrid::default() };
    e.gate.limits.symbol_rows.set_grid(Symbol::new(SECOND), declared.clone());
    // An admission that states more than the grid (here a mark): not a statement of the grid alone.
    let admission =
        SymbolAdmission { initial_mark: Some(3_000.0), initial_mark_ms: Some(1), ..eth() };
    assert_eq!(e.admit_symbol(&admission), AdmitOutcome::Refreshed);
    assert_eq!(
        e.gate.limits.symbol_rows.grid(Symbol::new(SECOND)),
        Some(&declared),
        "the declared row stands"
    );

    let mut f = engine();
    f.admit_symbol(&SymbolAdmission {
        contract_value: Some(ContractValue::inverse(10.0)),
        ..eth()
    });
    f.admit_symbol(&eth());
    assert_eq!(f.account.contract_value_of_key(SECOND.into()), ContractValue::inverse(10.0));
}

/// **A declared leg's grid moves by a statement of its grid ALONE** (decision 0337 items 3 and 6: the node's grid
/// follower, `SymbolAdmission::mount_grid` of the leg): the row moves and stays declared, and the next order is
/// rounded on the new grid, so no price or size rounded on the old one reaches the client.
#[test]
fn a_statement_of_a_declared_legs_grid_alone_moves_its_row_and_its_orders() {
    let mut e = engine();
    e.push_extra_symbol(SECOND.into());
    let declared =
        SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.0001), ..SymbolGrid::default() };
    e.gate.limits.symbol_rows.set_grid(Symbol::new(SECOND), declared);
    let before = submitted(&mut e, &buy("c1", SECOND, 3000.12, 0.12346));
    assert!(
        (before.price.unwrap() - 3000.12).abs() < 1e-9,
        "the declared tick: {:?}",
        before.price
    );
    assert!((before.qty - 0.1235).abs() < 1e-9, "the declared lot: {}", before.qty);

    let moved = SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.01), ..SymbolGrid::default() };
    let statement = SymbolAdmission::mount_grid(eth().route_key, SECOND, moved.clone());
    assert!(statement.states_the_grid_alone(), "{statement:?}");
    assert_eq!(e.admit_symbol(&statement), AdmitOutcome::Refreshed);
    assert_eq!(
        e.gate.limits.symbol_rows.grid(Symbol::new(SECOND)),
        Some(&moved),
        "the row moved and stays a declared one (not on demand)"
    );
    let after = submitted(&mut e, &buy("c2", SECOND, 3000.12, 0.12346));
    assert!((after.price.unwrap() - 3000.0).abs() < 1e-9, "the new tick 0.5: {:?}", after.price);
    assert!((after.qty - 0.12).abs() < 1e-9, "the new lot 0.01: {}", after.qty);
    assert!(e.client.submissions.is_empty(), "each order reached the client once");
}

// ---- the published list of extra symbols (`published_extra_symbols`) ----

/// The list a publish reads is shared while the engine's symbols stand and is EQUAL to the field
/// whatever happened to it: an admission, a refresh, and the direct assignments combo lowering and
/// builders make (a swap, a shorter and a longer list, a same-length list of other names, the empty
/// one). The cache behind it is compared on every read, never trusted, so each step below is a case
/// where trusting it would publish a stale list.
#[test]
fn the_published_symbols_are_shared_until_they_change_and_always_equal_the_field() {
    let mut e = engine();
    let empty = e.published_extra_symbols();
    assert!(empty.is_empty());
    assert!(
        !empty.is_shared_with(&e.published_extra_symbols()),
        "an empty list holds no allocation"
    );

    assert_eq!(e.admit_symbol(&eth()), AdmitOutcome::Admitted);
    let one = e.published_extra_symbols();
    assert_eq!(one.as_slice(), e.extra_symbols());
    assert!(one.is_shared_with(&e.published_extra_symbols()), "unchanged symbols are shared");
    assert_eq!(e.admit_symbol(&eth()), AdmitOutcome::Refreshed);
    assert!(one.is_shared_with(&e.published_extra_symbols()), "a refresh changes no symbol");

    let steps: [&[&str]; 8] = [
        &["A", "B"],
        &["B", "A"], // the same names in another order is another list
        &["B", "A", "C"],
        &["B"],
        &["D"], // the same length, another name
        &[],
        &["D"],
        &["D", "D"], // the field is a Vec: duplicates are the caller's, published as they are
    ];
    for step in steps {
        e.set_extra_symbols(step.iter().map(|s| (*s).into()).collect());
        let published = e.published_extra_symbols();
        assert_eq!(published.as_slice(), e.extra_symbols(), "{step:?}");
        let again = e.published_extra_symbols();
        assert_eq!(
            published.is_shared_with(&again),
            !step.is_empty(),
            "{step:?}: shared when held"
        );
    }
}

/// At the cap: the list a 16-symbol engine publishes is the 16 symbols, in admission order, and the
/// next admission past the cap is refused without touching it.
#[test]
fn the_published_symbols_at_the_cap_are_all_of_them_in_admission_order() {
    let mut e = engine();
    for i in 0..MAX_EXTRA_SYMBOLS {
        let admission = SymbolAdmission { symbol: format!("SYM{i}USDT"), ..eth() };
        assert_eq!(e.admit_symbol(&admission), AdmitOutcome::Admitted);
    }
    let full = e.published_extra_symbols();
    let want: Vec<String> = (0..MAX_EXTRA_SYMBOLS).map(|i| format!("SYM{i}USDT")).collect();
    assert_eq!(full, want);
    let over = SymbolAdmission { symbol: "OVERUSDT".into(), ..eth() };
    assert_eq!(e.admit_symbol(&over), AdmitOutcome::Refused("symbol-cap"));
    assert!(full.is_shared_with(&e.published_extra_symbols()), "a refusal changes nothing");
}

fn collared() -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits {
        tick_size: Some(0.1),
        lot_size: Some(0.001),
        price_collar: Some(vike_model::PriceCollar { percent: 0.10, abs_floor: 0.0 }),
        ..RiskLimits::new()
    };
    EngineBuilder { venue: VENUE, symbol: MOUNTED.into(), limits, ..Default::default() }.build()
}

/// **The first order on a freshly admitted symbol is collared too.** The engine sees quotes only for
/// symbols it accepts, so right after `AdmitSymbol` it holds no mark; the gate used to take the
/// ORDER's own price as the mark, compare it with itself, and wave a limit at 100x the market
/// through. With the door's observed price seeded by the admission (`initial_mark`, journaled with
/// the command) the collar has something to judge against.
#[test]
fn a_seeded_mark_collars_the_first_order_on_a_new_symbol() {
    let mut e = collared();
    e.admit_symbol(&SymbolAdmission { initial_mark: Some(3000.0), ..eth() });
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&buy("far", SECOND, 300_000.0, 0.5), 1, &mut outbox);
    assert_eq!(denied_reasons(&mut outbox), vec!["price-collar".to_string()]);
    assert!(e.client.submissions.is_empty(), "nothing reached the venue");
    e.submit_order(&buy("near", SECOND, 3010.0, 0.5), 1, &mut outbox);
    assert_eq!(e.client.submissions.len(), 1, "a price inside the band goes");
    assert!(denied_reasons(&mut outbox).is_empty());
}

/// **The seeded first mark keeps the time it was MADE** (`initial_mark_ms`): on the board and in the
/// account slot it is stamped with the door's time, a time after the fold reads as the fold's, and an
/// admission that states none is stamped at the fold, as before. The seed still collars the order.
#[test]
fn a_seeded_mark_keeps_the_time_it_was_made() {
    let board_timestamp = |e: &Engine<RecordingClient<OrderSessions>>| {
        e.price_board
            .cell(vike_model::InstrumentKey::new(VENUE, SECOND))
            .and_then(|c| c.bar_close)
            .map(|(_, ts)| ts)
    };
    for (made, want) in [(Some(40_000), 40_000), (Some(90_000), 60_000), (None, 60_000)] {
        let mut e = collared();
        e.now_ms = 60_000;
        e.admit_symbol(&SymbolAdmission {
            initial_mark: Some(3000.0),
            initial_mark_ms: made,
            ..eth()
        });
        assert_eq!(board_timestamp(&e), Some(want), "made at {made:?}");
        let mut outbox = EventBusOutbox::default();
        e.submit_order(&buy("far", SECOND, 300_000.0, 0.5), 60_000, &mut outbox);
        assert_eq!(denied_reasons(&mut outbox), vec!["price-collar".to_string()], "{made:?}");
    }
}

/// With NO mark (no seed, no quote yet) an opening LIMIT order on an admitted symbol is denied too,
/// not judged against itself; a covered reduce is never stranded.
#[test]
fn an_admitted_symbol_with_no_mark_refuses_an_opening_limit_order() {
    let mut e = collared();
    e.admit_symbol(&eth());
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&buy("blind", SECOND, 300_000.0, 0.5), 1, &mut outbox);
    assert_eq!(denied_reasons(&mut outbox), vec!["no-reference-price".to_string()]);
    assert!(e.client.submissions.is_empty());
    // The mounted symbol is judged exactly as before (its order price stands in for a missing mark).
    e.submit_order(&buy("btc", MOUNTED, 60_000.0, 0.5), 1, &mut outbox);
    assert_eq!(e.client.submissions.len(), 1);
}

/// A seed never overwrites a mark the engine already holds, and a junk one is ignored.
#[test]
fn a_seed_does_not_replace_a_mark_and_junk_is_ignored() {
    let mut e = collared();
    priced(&mut e, SECOND, 3000.0);
    e.admit_symbol(&SymbolAdmission { initial_mark: Some(9.0), ..eth() });
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&buy("a", SECOND, 3010.0, 0.5), 1, &mut outbox);
    assert_eq!(e.client.submissions.len(), 1, "the held mark (3000), not the seed (9)");
    let mut f = collared();
    f.admit_symbol(&SymbolAdmission { initial_mark: Some(f64::NAN), ..eth() });
    f.submit_order(&buy("b", SECOND, 3010.0, 0.5), 1, &mut outbox);
    assert!(f.client.submissions.is_empty(), "NaN seeded nothing");
}

/// The seed rides the journaled command: serialised and read back it is the same admission.
#[test]
fn the_seed_survives_the_wire() {
    let admission = SymbolAdmission { initial_mark: Some(3000.5), ..eth() };
    let json = serde_json::to_string(&admission).unwrap();
    assert!(json.contains("\"initial_mark\":3000.5"), "{json}");
    assert_eq!(serde_json::from_str::<SymbolAdmission>(&json).unwrap(), admission);
    assert!(!serde_json::to_string(&eth()).unwrap().contains("initial_mark"), "absent when None");
}

/// **The price an admission seeds is the WEAKEST the engine holds: the first live quote replaces it** (the CI box,
/// fxcm, 2026-10-28: a held admitted pair's unrealized PnL stayed at the spread of the entry for as long as the
/// node watched, while the market moved 17 pips and the quotes were reaching the engine). The node's `PriceBoardConfig`
/// has no freshness window, so a seed in the venue-mark rung never aged and outranked every quote of a venue that
/// states no mark of its own. Until a quote arrives the seed is still the price (the first order's collar and
/// the `no-reference-price` denial are judged on it), and a venue's own mark still outranks a quote.
#[test]
fn a_live_quote_outranks_the_price_the_admission_seeded() {
    use vike_execution::PriceBoardConfig;
    let config = PriceBoardConfig::default();
    let mut e = collared();
    e.admit_symbol(&SymbolAdmission { initial_mark: Some(3000.0), ..eth() });
    assert_eq!(
        e.resolved_position_price(vike_model::InstrumentKey::new(VENUE, SECOND), 1.0, &config),
        Some(3000.0),
        "the seed prices it"
    );

    // The market moves: a two-sided quote, side-aware (a long at the bid, a short at the ask).
    e.price_board.set_quote(vike_model::InstrumentKey::new(VENUE, SECOND), 3100.0, 3102.0, 5);
    assert_eq!(
        e.resolved_position_price(vike_model::InstrumentKey::new(VENUE, SECOND), 1.0, &config),
        Some(3100.0),
        "long: the bid"
    );
    assert_eq!(
        e.resolved_position_price(vike_model::InstrumentKey::new(VENUE, SECOND), -1.0, &config),
        Some(3102.0),
        "short: the ask"
    );

    // The gate judges the next order against the live price, not the seed (the collar is 10 percent): 2750 is
    // inside the band of the 3000 seed and outside the band of the 3100 quote; 3390 is the other way round.
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&buy("low", SECOND, 2750.0, 0.5), 1, &mut outbox);
    assert_eq!(denied_reasons(&mut outbox), vec!["price-collar".to_string()], "judged at 3100");
    e.submit_order(&buy("high", SECOND, 3390.0, 0.5), 1, &mut outbox);
    assert!(denied_reasons(&mut outbox).is_empty(), "inside the band of the live quote");

    // A venue that states a mark keeps it above the quote (the rung order of the board is unchanged).
    e.price_board.set_mark(vike_model::InstrumentKey::new(VENUE, SECOND), 3050.0, 6);
    assert_eq!(
        e.resolved_position_price(vike_model::InstrumentKey::new(VENUE, SECOND), 1.0, &config),
        Some(3050.0)
    );
}

/// The same, as the operator reads it: the published unrealized PnL of a position held in an admitted symbol follows
/// the quotes after the admission seeded its first price.
#[test]
fn a_held_admitted_symbol_is_valued_at_the_live_quote_not_the_seed() {
    use vike_execution::PriceBoardConfig;
    let config = PriceBoardConfig::default();
    let mut e = engine();
    e.admit_symbol(&SymbolAdmission { initial_mark: Some(3000.0), ..eth() });
    e.on_event(&fill("c1", "t1", SECOND, 1.0, 3001.0), &mut EventBusOutbox::default());
    let at_seed = e.resolve_equity(0.0, &config).unrealized_total;
    assert!(
        (at_seed - (3000.0 - 3001.0)).abs() < 1e-9,
        "valued at the seed before any quote: {at_seed}"
    );

    e.price_board.set_quote(vike_model::InstrumentKey::new(VENUE, SECOND), 3050.0, 3051.0, 5);
    let moved = e.resolve_equity(0.0, &config).unrealized_total;
    assert!((moved - (3050.0 - 3001.0)).abs() < 1e-9, "valued at the bid once it quotes: {moved}");
}
