//! `RiskLimits`' pure lookups and builders, judged without a gate: the per-symbol grid
//! (`grid_for`, the two `from_properties` builders), the initial-margin override (`initial_margin_for`) and the
//! account-ceiling fold. The gate's lanes that read them are tested in vike-execution, beside the gate.

use super::*;

/// `SymbolGrid::from_properties` and `RiskLimits::from_properties` must read ONE
/// `SymbolProperties` the same way — otherwise a mount's own symbol and its declared leg would
/// be judged on two different readings of the same venue payload, which is a worse failure than
/// the missing-grid one the map exists to fix.
///
/// NON-VACUOUS: the four fields carry four DISTINCT values, so a swapped pair (the realistic
/// drift — `step_size` feeds `lot_size`, not `tick_size`) fails; a wholesale `Default` in either
/// builder fails; and adding a fifth mapped field to one builder alone fails as soon as it is
/// asserted here. An all-zero fixture would pass against almost any wrong mapping, so the
/// values are deliberately unequal.
#[test]
fn a_symbol_grid_matches_the_scalar_builder_field_for_field() {
    use crate::SymbolProperties;
    let f = SymbolProperties {
        tick_size: 0.5,
        step_size: 0.1,
        min_qty: 0.01,
        min_notional: 5.0,
        ..Default::default()
    };
    let scalars = RiskLimits::from_properties(&f);
    let g = SymbolGrid::from_properties(&f);
    assert_eq!(g.tick_size, scalars.tick_size);
    assert_eq!(g.lot_size, scalars.lot_size);
    assert_eq!(g.min_qty, scalars.min_qty);
    assert_eq!(g.min_notional, scalars.min_notional);
    // …and the mapping itself, spelled out, so this cannot pass by both builders being wrong
    // in the same direction.
    assert_eq!(
        (g.tick_size, g.lot_size, g.min_qty, g.min_notional),
        (Some(0.5), Some(0.1), Some(0.01), Some(5.0))
    );
}

/// A venue FLOOR of `0.0` is no floor, and a venue LOT of `0.0` is the declared residual (see
/// [`SymbolGrid::from_properties`]'s ⚠): `nz_step` folds both to `None`; a floor of `None` in a
/// declared row is unconstrained, never the mounted symbol's number, while a lot of `None` still
/// INHERITS the mount's — closing that needs a spelling for "explicitly unconstrained", which
/// changes the serialized `RiskLimits` shape that feeds the journal determinism fence.
///
/// NON-VACUOUS: the mount carries both floors and a lot, so a fold that still inherited a floor
/// answers `Some` and fails, and the INHERITED `0.001` is asserted, not merely `is_none()` on the
/// override.
#[test]
fn a_zero_floor_from_the_venue_is_no_floor_and_a_zero_lot_inherits() {
    use crate::SymbolProperties;
    let mut limit = RiskLimits {
        lot_size: Some(0.001),
        min_qty: Some(0.5),
        min_notional: Some(100.0),
        ..RiskLimits::new()
    };
    // the venue publishes NO lot and NO floor for this leg
    let leg = SymbolProperties { tick_size: 0.01, step_size: 0.0, ..Default::default() };
    limit.symbol_rows.set_grid(Symbol::new("ETHUSDT"), SymbolGrid::from_properties(&leg));
    let g = limit.grid_for(Symbol::new("ETHUSDT"));
    assert_eq!(g.tick_size, Some(0.01), "the leg's own tick is applied");
    assert_eq!(
        g.lot_size,
        Some(0.001),
        "an unconstrained leg lot INHERITS the mount scalar — the declared residual"
    );
    assert_eq!((g.min_qty, g.min_notional), (None, None), "no floor of the mount's");
    let mounted = limit.grid_for(Symbol::new("BTCUSDT"));
    assert_eq!(
        (mounted.min_qty, mounted.min_notional),
        (Some(0.5), Some(100.0)),
        "the mount keeps its own"
    );
}

/// **An ibkr EUR.USD mount's floor is no floor of its AAPL leg** (the review's case): the pair's minimum is a
/// number of euros, the leg's row states no minimum, so a 10-share AAPL order is judged on the leg's own grid
/// (a cent, one share) with no floor at all.
#[test]
fn a_stock_leg_on_a_currency_pair_mount_takes_no_floor_of_the_pairs() {
    use crate::SymbolProperties;
    let pair = SymbolProperties {
        tick_size: 0.000_05,
        step_size: 1.0,
        min_qty: 20_000.0,
        ..Default::default()
    };
    let mut limit = RiskLimits::from_properties(&pair);
    let aapl = SymbolProperties { tick_size: 0.01, step_size: 1.0, ..Default::default() };
    limit.symbol_rows.set_grid(Symbol::new("AAPL"), SymbolGrid::from_properties(&aapl));
    let g = limit.grid_for(Symbol::new("AAPL"));
    assert_eq!((g.tick_size, g.lot_size), (Some(0.01), Some(1.0)), "the leg's own grid");
    assert_eq!(g.min_qty, None, "10 shares are never held to the pair's 20 000");
    assert_eq!(limit.grid_for(Symbol::new("EUR.USD")).min_qty, Some(20_000.0));
}

/// An EMPTY map is the identity: every verdict is exactly what it was before the grid existed.
#[test]
fn an_empty_grid_map_is_byte_identical() {
    let limit = RiskLimits { lot_size: Some(0.01), min_qty: Some(0.05), ..RiskLimits::new() };
    assert!(limit.symbol_rows.is_empty());
    let g = limit.grid_for(Symbol::new("ANYTHING"));
    assert_eq!(g.lot_size, limit.lot_size);
    assert_eq!(g.tick_size, limit.tick_size);
    assert_eq!(g.min_qty, limit.min_qty);
    assert_eq!(g.min_notional, limit.min_notional);
}

#[test]
fn from_filters_maps_with_zero_as_none() {
    use crate::SymbolProperties;
    let f = SymbolProperties {
        tick_size: 0.5,
        step_size: 0.1,
        min_qty: 0.01,
        min_notional: 5.0,
        ..Default::default()
    };
    let l = RiskLimits::from_properties(&f);
    assert_eq!(l.tick_size, Some(0.5));
    assert_eq!(l.lot_size, Some(0.1)); // step_size -> lot_size
    assert_eq!(l.min_qty, Some(0.01));
    assert_eq!(l.min_notional, Some(5.0));
    // all-0.0 -> all None
    let z = RiskLimits::from_properties(&SymbolProperties::default());
    assert_eq!((z.tick_size, z.lot_size, z.min_qty, z.min_notional), (None, None, None, None));
    assert_eq!(z.window_ms, 1000); // inherits RiskLimits::new() defaults
}

#[test]
fn initial_margin_for_prefers_per_symbol_then_default() {
    let mut limit = RiskLimits::new();
    limit.initial_margin_requirement = Some(0.5); // venue default 2x
    limit.symbol_rows.set_initial_margin(Symbol::new("BTCUSDT"), 0.1); // BTC override 10x
    let (btc, eth) = (Symbol::new("BTCUSDT"), Symbol::new("ETHUSDT"));
    assert_eq!(limit.initial_margin_for(btc), Some(0.1));
    assert_eq!(limit.initial_margin_for(eth), Some(0.5)); // falls back to default
    assert_eq!(RiskLimits::new().initial_margin_for(btc), None); // gate off
}

/// **THE ARMING FOLD NARROWS AND NEVER WIDENS**: `RiskLimits::narrow_account_exposure`, the one
/// operation `vike_tradehub_core::make_engine_for_account` and its paper twin arm this ceiling through, so
/// "it can only ever REFUSE" is a property of the operation, not of nobody else writing the field.
/// `min` when both sides carry a number, in BOTH argument orders (a fold taking any incoming value
/// passes a one-directional test), and never `None` over an existing `Some` (the box-wide figure
/// and the account row's own `max_exposure` are two folds into one field).
#[test]
fn the_account_ceiling_fold_narrows_and_never_widens() {
    let narrow = |held: Option<f64>, incoming: Option<f64>| {
        let mut limit = RiskLimits { max_account_exposure: held, ..RiskLimits::new() };
        limit.narrow_account_exposure(incoming);
        limit.max_account_exposure
    };
    assert_eq!(narrow(None, None), None, "no ceiling anywhere ⇒ the axis stays off");
    assert_eq!(
        narrow(None, Some(100.0)),
        Some(100.0),
        "the operator's file arms an unarmed engine"
    );
    assert_eq!(
        narrow(Some(100.0), None),
        Some(100.0),
        "a policy that says nothing may not DISARM a ceiling something else already set"
    );
    assert_eq!(narrow(Some(100.0), Some(250.0)), Some(100.0), "the looser incoming value loses");
    assert_eq!(narrow(Some(250.0), Some(100.0)), Some(100.0), "…and the tighter one wins");
}

/// `SymbolGrid::on_demand` marks the rows `AdmitSymbol` installs (decision 0173). It is omitted
/// while false, so every grid that exists today — and every `state_hash` over one — keeps its
/// bytes; a builder from venue properties never sets it.
#[test]
fn the_on_demand_marker_is_omitted_while_false_and_never_built_from_properties() {
    let plain = SymbolGrid { tick_size: Some(0.01), ..SymbolGrid::default() };
    assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"tick_size":0.01}"#);
    let marked = SymbolGrid { on_demand: true, ..plain.clone() };
    assert_eq!(serde_json::to_string(&marked).unwrap(), r#"{"tick_size":0.01,"on_demand":true}"#);
    assert_eq!(serde_json::from_str::<SymbolGrid>(r#"{"tick_size":0.01}"#).unwrap(), plain);
    assert!(!SymbolGrid::from_properties(&crate::SymbolProperties::default()).on_demand);
}

fn admitted_row(tick: f64, lot: f64) -> SymbolGrid {
    SymbolGrid {
        tick_size: Some(tick),
        lot_size: Some(lot),
        on_demand: true,
        ..SymbolGrid::default()
    }
}

/// **The dense store writes the three text-keyed maps it replaced, byte for byte**: each map in its OWN insertion
/// order (a fact written again keeps its place, a removed one leaves, one written after a removal goes to the end:
/// an `IndexMap`'s `insert` and `shift_remove`), checked against `IndexMap<String, _>`s driven through the same
/// steps, and the bytes read back to equal limits. `crates/vike-execution/src/engine_snapshot/tests.rs`'s
/// `risk_limits_canonical_bytes_are_pinned_off_and_fully_armed` pins the whole struct's bytes.
#[test]
fn the_store_writes_each_map_in_its_own_insertion_order() {
    let collar = PriceCollar { percent: 0.05, abs_floor: 1.0 };
    let (sol, btc, eth) = (Symbol::new("SOLUSDT"), Symbol::new("BTCUSDT"), Symbol::new("ETHUSDT"));
    let mut limit = RiskLimits::new();
    let mut margins: IndexMap<String, f64> = IndexMap::new();
    let mut grids: IndexMap<String, SymbolGrid> = IndexMap::new();
    let mut collars: IndexMap<String, PriceCollar> = IndexMap::new();
    // the rows are appended ETH, SOL, BTC; each map's facts are written in an order of its own, never the
    // alphabetical one
    limit.symbol_rows.set_grid(eth, admitted_row(0.01, 0.001));
    grids.insert("ETHUSDT".into(), admitted_row(0.01, 0.001));
    limit.symbol_rows.set_grid(sol, admitted_row(0.1, 1.0));
    grids.insert("SOLUSDT".into(), admitted_row(0.1, 1.0));
    limit.symbol_rows.set_grid(btc, admitted_row(1.0, 1.0));
    grids.insert("BTCUSDT".into(), admitted_row(1.0, 1.0));
    for (symbol, rate) in [(sol, 0.25), (btc, 0.1), (eth, 0.2)] {
        limit.symbol_rows.set_initial_margin(symbol, rate);
        margins.insert(symbol.to_string(), rate);
    }
    limit.symbol_rows.set_collar(btc, collar);
    collars.insert("BTCUSDT".into(), collar);
    // written again: in place; removed and written again: at the end
    limit.symbol_rows.set_initial_margin(eth, 0.05);
    margins.insert("ETHUSDT".into(), 0.05);
    assert_eq!(limit.symbol_rows.remove_initial_margin(btc), Some(0.1));
    margins.shift_remove("BTCUSDT");
    limit.symbol_rows.set_initial_margin(btc, 0.5);
    margins.insert("BTCUSDT".into(), 0.5);
    assert_eq!(limit.symbol_rows.remove_grid(sol), Some(admitted_row(0.1, 1.0)));
    grids.shift_remove("SOLUSDT");

    let bytes = serde_json::to_string(&limit).unwrap();
    for (key, map) in [
        ("initial_margin_by_symbol", serde_json::to_string(&margins).unwrap()),
        ("grid_by_symbol", serde_json::to_string(&grids).unwrap()),
        ("collar_by_symbol", serde_json::to_string(&collars).unwrap()),
    ] {
        assert!(bytes.contains(&format!("\"{key}\":{map}")), "{key}: {map} in {bytes}");
    }
    assert!(
        bytes.contains(
            r#""initial_margin_by_symbol":{"SOLUSDT":0.25,"ETHUSDT":0.05,"BTCUSDT":0.5}"#
        ),
        "{bytes}"
    );
    let back = serde_json::from_str::<RiskLimits>(&bytes).unwrap();
    assert_eq!(back, limit, "the bytes read back");
    assert_eq!(serde_json::to_string(&back).unwrap(), bytes, "and write the same bytes again");
}

/// **A row's NUMBER is stable for the store's life**: an appended symbol takes the next number, and removing every
/// fact of a row (a release) and writing it again (a re-admission) leaves every number where it was, so a number a
/// caller kept still names its symbol's row.
#[test]
fn append_remove_and_readmit_keep_every_number() {
    let mut rows = SymbolRows::default();
    let (a, b, c) = (Symbol::new("AAAUSDT"), Symbol::new("BBBUSDT"), Symbol::new("CCCUSDT"));
    rows.set_grid(a, admitted_row(0.01, 0.1));
    rows.set_initial_margin(b, 0.25);
    rows.set_collar(c, PriceCollar { percent: 0.1, abs_floor: 0.0 });
    let numbers = |rows: &SymbolRows| [a, b, c].map(|s| rows.number_of(s));
    assert_eq!(numbers(&rows), [Some(0), Some(1), Some(2)], "appended in the order first written");

    // the release of `b`: its fact is gone, its row and every number stay
    assert_eq!(rows.remove_initial_margin(b), Some(0.25));
    assert_eq!(rows.initial_margin(b), None);
    assert_eq!(numbers(&rows), [Some(0), Some(1), Some(2)]);
    assert!(rows.is_row_of(1, b) && rows.is_row_of(2, c));
    // the re-admission of `b`, with a grid this time
    rows.set_grid(b, admitted_row(0.5, 0.5));
    rows.set_initial_margin(b, 0.5);
    assert_eq!(numbers(&rows), [Some(0), Some(1), Some(2)], "re-admitted in place");
    assert_eq!(rows.grid(b), Some(&admitted_row(0.5, 0.5)));
    // a new symbol after all that goes to the end
    let d = Symbol::new("DDDUSDT");
    rows.set_initial_margin(d, 0.1);
    assert_eq!(rows.number_of(d), Some(3));
    assert_eq!(numbers(&rows), [Some(0), Some(1), Some(2)]);
    // emptied of every fact, the store is empty (what three empty maps were), its numbers still stand
    rows.remove_grid(a);
    rows.remove_grid(b);
    rows.remove_initial_margin(b);
    rows.remove_initial_margin(d);
    rows.clear_grids();
    assert!(!rows.is_empty(), "c still holds its collar");
    assert!(!rows.holds_grids() && !rows.holds_initial_margins() && rows.holds_collars());
    assert_eq!(numbers(&rows), [Some(0), Some(1), Some(2)]);
}

/// **The order's read by number** (`RiskLimits::row_number` + `RiskLimits::symbol_limits_at`): a kept number that
/// names the symbol's row is read as it is; a STALE one (another symbol's row, or past the end: the limits were
/// replaced, restored, or the hint was kept by another engine) falls back to the find by handle and gives the same
/// answer; no number finds the row too; and every field is its text door's answer.
#[test]
fn a_kept_number_is_read_as_it_is_and_a_stale_one_falls_back() {
    let collar = PriceCollar { percent: 0.05, abs_floor: 1.0 };
    let wide = PriceCollar { percent: 0.5, abs_floor: 0.0 };
    let mut limit = RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(1.0),
        min_qty: Some(2.0),
        initial_margin_requirement: Some(0.5),
        price_collar: Some(wide),
        ..RiskLimits::new()
    };
    let (sol, eth) = (Symbol::new("SOLUSDT"), Symbol::new("ETHUSDT"));
    limit.symbol_rows.set_initial_margin(sol, 0.25);
    limit.symbol_rows.set_grid(eth, admitted_row(0.01, 0.001));
    limit.symbol_rows.set_collar(eth, collar);
    limit.symbol_rows.set_initial_margin(eth, 0.2);

    let own =
        Grid { tick_size: Some(0.01), lot_size: Some(0.001), min_notional: None, min_qty: None };
    let whole = SymbolLimits {
        grid: own,
        on_demand: true,
        collar: Some(collar),
        initial_margin: Some(0.2),
    };
    assert_eq!(limit.row_number(Some(1), eth), Some(1), "the kept number, confirmed");
    assert_eq!(
        limit.symbol_limits_at(Some(1)),
        whole,
        "an admitted row is its whole grid (decision 0173)"
    );
    for stale in [Some(0), Some(7), None] {
        assert_eq!(limit.row_number(stale, eth), Some(1), "{stale:?} falls back");
    }
    assert_eq!(limit.symbol_limits(eth), whole);
    let doors = |s: Symbol| SymbolLimits {
        grid: limit.grid_for(s),
        on_demand: limit.grid_row(s).is_some_and(|g| g.on_demand),
        collar: limit.collar_for(s),
        initial_margin: limit.initial_margin_for(s),
    };
    assert_eq!(whole, doors(eth), "each field is its own door's answer");

    // a symbol with no row: the engine's scalars and defaults, by any number
    let btc = Symbol::new("BTCUSDT");
    let scalars =
        Grid { tick_size: Some(0.5), lot_size: Some(1.0), min_notional: None, min_qty: Some(2.0) };
    let none = SymbolLimits {
        grid: scalars,
        on_demand: false,
        collar: Some(wide),
        initial_margin: Some(0.5),
    };
    assert_eq!(limit.row_number(Some(1), btc), None, "ETH's number is not BTC's");
    assert_eq!(limit.symbol_limits_at(None), none);
    assert_eq!(none, doors(btc));
    // a margin rate on a symbol with no grid row (`Command::SetMargin` on a symbol no series trades)
    let sol_limits = limit.symbol_limits(sol);
    assert_eq!((sol_limits.grid, sol_limits.initial_margin), (scalars, Some(0.25)));
    assert_eq!(limit.initial_margin_for(sol), Some(0.25));
}

/// **Equality is the three maps'**, order-insensitive as an `IndexMap`'s: two stores holding the same facts are
/// equal whatever order they were written in or rows they emptied, and one fact apart they are not.
#[test]
fn stores_with_the_same_facts_are_equal_whatever_their_layout() {
    let (a, b) = (Symbol::new("AAAUSDT"), Symbol::new("BBBUSDT"));
    let mut one = SymbolRows::default();
    one.set_initial_margin(a, 0.1);
    one.set_initial_margin(b, 0.2);
    let mut other = SymbolRows::default();
    other.set_grid(a, admitted_row(0.1, 0.1));
    other.set_initial_margin(b, 0.2);
    other.set_initial_margin(a, 0.1);
    assert_ne!(one, other, "a grid row apart");
    other.remove_grid(a);
    assert_eq!(one, other);
    other.set_initial_margin(a, 0.3);
    assert_ne!(one, other, "a rate apart");
}

/// **An order's bands fall back as its tick does** (`RiskLimits::tick_bands_for`): on a banded mount, a row that states
/// its own tick and no bands reads NONE (its grid is its own, so the mount's bands are not its), a row that states no
/// tick and a symbol with no row read the mount's, and a row's own bands are its.
#[test]
fn a_row_with_its_own_tick_and_no_bands_reads_none_on_a_banded_mount() {
    let tier = |above_price, tick_size| crate::GridTickTier { above_price, tick_size };
    let mount = crate::GridTickBands::new(&[tier(0.0, 0.01), tier(100.0, 0.1)]).expect("a table");
    let own = crate::GridTickBands::new(&[tier(0.0, 0.5), tier(10.0, 1.0)]).expect("a table");
    let mut limit = RiskLimits { tick_bands: Some(mount), ..RiskLimits::new() };
    let row = |tick_size, tick_bands| SymbolGrid { tick_size, tick_bands, ..SymbolGrid::default() };
    let (ticked, banded, lot_only) =
        (Symbol::new("OWNTICK"), Symbol::new("OWNBANDS"), Symbol::new("LOTONLY"));
    limit.symbol_rows.set_grid(ticked, row(Some(0.5), None));
    limit.symbol_rows.set_grid(banded, row(Some(0.5), Some(own)));
    limit
        .symbol_rows
        .set_grid(lot_only, SymbolGrid { lot_size: Some(1.0), ..SymbolGrid::default() });
    assert_eq!(limit.tick_bands_for(ticked), None, "its own tick and no bands: none");
    assert_eq!(limit.tick_bands_for(banded), Some(own), "its own bands");
    assert_eq!(limit.tick_bands_for(lot_only), Some(mount), "no tick of its own: the mount's");
    assert_eq!(limit.tick_bands_for(Symbol::new("NOROW")), Some(mount), "no row: the mount's");
}

/// **An open-position limit alone arms the gate** (RISK-10): limits that state only one of the three
/// (`RiskLimits::open_positions_max`, `open_long_max`, `open_short_max`) are not judged by the unarmed lanes, so the
/// gate's count lane is reached; limits that state none still arm nothing.
#[test]
fn an_open_position_limit_alone_arms_the_gate() {
    assert!(RiskLimits::new().arms_nothing());
    let one = [
        RiskLimits { open_positions_max: Some(2), ..RiskLimits::new() },
        RiskLimits { open_long_max: Some(1), ..RiskLimits::new() },
        RiskLimits { open_short_max: Some(1), ..RiskLimits::new() },
    ];
    for limits in one {
        assert!(!limits.arms_nothing(), "{limits:?}");
        assert!(limits.arms_open_positions(), "{limits:?}");
    }
    assert!(!RiskLimits::new().arms_open_positions());
    let other = RiskLimits { max_total_exposure: Some(1.0), ..RiskLimits::new() };
    assert!(!other.arms_open_positions(), "another limit arms no open-position lane");
}

/// **A tick and a lot alone arm the grid alone** (`RiskLimits::arms_grid_alone`): the engine's tick and lot, and grid
/// rows that state a tick or a lot, round and arm nothing else; a floor, an admission, a banded grid, a margin rate, a
/// collar or any other knob arms more. Limits that arm nothing arm the grid alone too, and those with a grid do not
/// arm nothing.
#[test]
fn a_tick_and_a_lot_alone_arm_the_grid_alone() {
    let unarmed = RiskLimits::new();
    assert!(unarmed.arms_nothing() && unarmed.arms_grid_alone());
    let mut gridded = RiskLimits { tick_size: Some(0.5), lot_size: Some(0.1), ..RiskLimits::new() };
    let leg = Symbol::new("GRIDLEG");
    gridded.symbol_rows.set_grid(
        leg,
        SymbolGrid { tick_size: Some(0.01), lot_size: Some(1.0), ..SymbolGrid::default() },
    );
    assert!(gridded.arms_grid_alone() && !gridded.arms_nothing(), "{gridded:?}");
    let tier = |above_price, tick_size| crate::GridTickTier { above_price, tick_size };
    let bands = crate::GridTickBands::new(&[tier(0.0, 0.01), tier(100.0, 0.1)]).expect("a table");
    let rows = [
        SymbolGrid { min_notional: Some(5.0), ..SymbolGrid::default() },
        SymbolGrid { min_qty: Some(1.0), ..SymbolGrid::default() },
        SymbolGrid { on_demand: true, ..SymbolGrid::default() },
        SymbolGrid { tick_bands: Some(bands), ..SymbolGrid::default() },
    ];
    for row in rows {
        let mut limits = gridded.clone();
        limits.symbol_rows.set_grid(leg, row);
        assert!(!limits.arms_grid_alone(), "{limits:?}");
    }
    let mut margined = gridded.clone();
    margined.symbol_rows.set_initial_margin(leg, 0.1);
    let mut collared = gridded.clone();
    collared.symbol_rows.set_collar(leg, PriceCollar { percent: 0.05, abs_floor: 1.0 });
    let armed = [
        margined,
        collared,
        RiskLimits { min_qty: Some(1.0), ..gridded.clone() },
        RiskLimits { tick_bands: Some(bands), ..gridded.clone() },
        RiskLimits { max_notional_per_order: Some(1.0), ..gridded.clone() },
        RiskLimits { block_reduce_only_overshoot: true, ..gridded.clone() },
    ];
    for limits in armed {
        assert!(!limits.arms_grid_alone(), "{limits:?}");
    }
}

/// **Absent open-position limits write no byte** (RISK-10): the canonical JSON of limits stating none holds no key
/// of the three, and limits stating them write each as its number at the END, read back as themselves.
#[test]
fn the_open_position_limits_are_skipped_on_the_wire_when_absent() {
    let off = serde_json::to_string(&RiskLimits::new()).unwrap();
    assert!(!off.contains("open_"), "{off}");
    let set = RiskLimits {
        open_positions_max: Some(3),
        open_long_max: Some(2),
        open_short_max: Some(1),
        ..RiskLimits::new()
    };
    let json = serde_json::to_string(&set).unwrap();
    assert!(
        json.ends_with(r#","open_positions_max":3,"open_long_max":2,"open_short_max":1}"#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<RiskLimits>(&json).unwrap(), set);
}
