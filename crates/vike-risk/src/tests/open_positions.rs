//! The open-position lane (RISK-10): `RiskLimits::open_positions_max`, `open_long_max` and `open_short_max` judged on
//! the OTHER symbols that hold a slot (`RiskContext::open_positions_excl_symbol`), the order's own symbol outside the
//! counts, a covered reduce never judged.

use super::*;

/// A context whose account holds `all` other symbols, `long` of them long and `short` short, the order's own
/// symbol holding `position`.
fn holding(all: u16, long: u16, short: u16, position: f64) -> RiskContext {
    RiskContext {
        mark_price: 100.0,
        position_size: position,
        open_positions_excl_symbol: RiskOpenPositions { all, long, short },
        ..RiskContext::default()
    }
}

fn gate(open: Option<u16>, long: Option<u16>, short: Option<u16>) -> RiskGate {
    RiskGate::new(RiskLimits {
        open_positions_max: open,
        open_long_max: long,
        open_short_max: short,
        ..RiskLimits::new()
    })
}

fn denial(v: &RiskVerdict) -> Option<RefusalOrderDenial> {
    v.refusal.as_ref().map(RefusalExecutionRisk::denial)
}

/// Verb row 1: an order on a NEW symbol while the account's other symbols fill the limit is refused
/// `over-open-positions`, one under it passes, and the verdict is marked as one a replay takes from the record.
#[test]
fn an_entry_on_a_new_symbol_at_the_open_positions_limit_is_refused() {
    let mut g = gate(Some(2), None, None);
    let v = g.check(&market_order(1, 1.0), &holding(2, 2, 0, 0.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenPositions), "{v:?}");
    assert!(g.last_verdict_read_market_data(), "the lane's verdict is recorded, never derived");
    let v = g.check(&market_order(-1, 1.0), &holding(2, 1, 1, 0.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenPositions), "either side: {v:?}");
    assert!(g.check(&market_order(1, 1.0), &holding(1, 1, 0, 0.0)).ok, "one slot left");
}

/// Verb row 1: an add to a symbol already open takes no new slot, so it passes with the limit full; once the
/// account is OVER the limit even the add is refused.
#[test]
fn an_add_to_an_open_symbol_at_the_limit_passes() {
    let mut g = gate(Some(2), None, None);
    // two symbols open: this one (long 1) and one other
    assert!(g.check(&market_order(1, 1.0), &holding(1, 1, 0, 1.0)).ok, "at the limit, an add");
    let v = g.check(&market_order(1, 1.0), &holding(2, 2, 0, 1.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenPositions), "over the limit: {v:?}");
}

/// Verb row 1, the long limit: a buy on a new long symbol with the long slots full is refused `over-open-long`, a
/// sell on a new symbol passes.
#[test]
fn a_buy_at_the_long_limit_is_refused_and_a_sell_passes() {
    let mut g = gate(None, Some(1), None);
    let v = g.check(&market_order(1, 1.0), &holding(1, 1, 0, 0.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenLong), "{v:?}");
    assert!(
        g.check(&market_order(-1, 1.0), &holding(1, 1, 0, 0.0)).ok,
        "a sell takes no long slot"
    );
}

/// Verb row 1, the short limit: the long limit's mirror, `over-open-short`.
#[test]
fn a_sell_at_the_short_limit_is_refused_and_a_buy_passes() {
    let mut g = gate(None, None, Some(1));
    let v = g.check(&market_order(-1, 1.0), &holding(1, 0, 1, 0.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenShort), "{v:?}");
    assert!(g.check(&market_order(1, 1.0), &holding(1, 0, 1, 0.0)).ok, "a buy takes no short slot");
}

/// The account's limit is judged first: an order past both it and its side's limit is refused
/// `over-open-positions`.
#[test]
fn the_accounts_limit_names_the_refusal_before_the_sides() {
    let mut g = gate(Some(1), Some(1), Some(1));
    let v = g.check(&market_order(1, 1.0), &holding(1, 1, 0, 0.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenPositions), "{v:?}");
}

/// Verb rows 15, 16 and 17: a covered reduce (a close, a flatten, a margin-call close, a covered reduce-only
/// order) passes however far over every limit the account is, and reads nothing of the lane.
#[test]
fn a_covered_reduce_passes_over_every_open_position_limit() {
    let mut g = gate(Some(1), Some(1), Some(1));
    let over = holding(9, 5, 4, 2.0);
    let v = g.check(&market_order(-1, 2.0), &over);
    assert!(v.ok, "a full close: {v:?}");
    assert!(!g.last_verdict_read_market_data(), "a covered reduce runs no lane that reads a mark");
    let mut flagged = market_order(-1, 1.0);
    flagged.reduce_only = true;
    assert!(g.check(&flagged, &over).ok, "a covered reduce-only order");
    assert!(g.check(&market_order(1, 3.0), &holding(9, 5, 4, -3.0)).ok, "a short's covered close");
}

/// Verb row 18: a reversal (a sell bigger than the long it meets) is no covered reduce: its own symbol keeps its
/// slot (so the account's limit at its size passes), and it needs a short slot.
#[test]
fn a_reversal_keeps_its_slot_and_needs_one_on_its_new_side() {
    let mut g = gate(Some(2), None, Some(1));
    // this symbol long 1 plus one other short symbol: the account at its limit, the short slots full
    let v = g.check(&market_order(-1, 3.0), &holding(1, 0, 1, 1.0));
    assert_eq!(denial(&v), Some(RefusalOrderDenial::OverOpenShort), "{v:?}");
    let mut g = gate(Some(2), None, Some(2));
    assert!(g.check(&market_order(-1, 3.0), &holding(1, 0, 1, 1.0)).ok, "a short slot left");
}

/// The fast path: a gate stating no open-position limit reads no count, however full the context says the account
/// is, whether it arms nothing or another lane.
#[test]
fn an_unarmed_gate_never_reads_the_counts() {
    let full = holding(u16::MAX, u16::MAX, u16::MAX, 0.0);
    let mut nothing = RiskGate::new(RiskLimits::new());
    assert!(nothing.arms_nothing());
    assert!(nothing.check(&market_order(1, 1.0), &full).ok);
    assert!(!nothing.last_verdict_read_market_data());
    let mut other =
        RiskGate::new(RiskLimits { max_notional_per_order: Some(1e9), ..RiskLimits::new() });
    assert!(other.check(&limit(1, 1.0, 100.0), &full).ok);
    assert!(!other.last_verdict_read_market_data(), "no lane read a mark for a priced order");
}

/// The counts saturate: a partner's counts added to an engine's own never wrap to a small number.
#[test]
fn the_counts_saturate() {
    let near = RiskOpenPositions { all: u16::MAX - 1, long: 3, short: 0 };
    let sum = near.saturating_add(RiskOpenPositions { all: 5, long: 1, short: 2 });
    assert_eq!(sum, RiskOpenPositions { all: u16::MAX, long: 4, short: 2 });
}
