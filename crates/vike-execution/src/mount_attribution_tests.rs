use super::*;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{ContractValue, Venue};

/// The fold as `vike_core`'s `dispatch_applied_fills` spelled it inline before it moved here.
fn fold_as_it_was(
    attr: &mut MountAttribution,
    side: i32,
    qty: f64,
    price: f64,
    value: ContractValue,
    commission: f64,
) {
    let out =
        vike_model::compute_fill_value(attr.size, attr.average_price, side, qty, price, value);
    attr.size = out.new_size;
    attr.average_price = out.new_average_price;
    if out.closing_qty > 0.0 {
        attr.realized_pnl += out.realized_pnl;
    }
    attr.commissions_paid += commission;
}

fn bits(a: &MountAttribution) -> [u64; 4] {
    [a.size, a.average_price, a.realized_pnl, a.commissions_paid].map(f64::to_bits)
}

/// `(side, qty, price, fee)` folded in order, each step compared to the inline fold bit for bit.
fn fold_both(value: ContractValue, fills: &[(i32, f64, f64, f64)]) -> MountAttribution {
    let (mut moved, mut inline) = (MountAttribution::default(), MountAttribution::default());
    for (step, &(side, qty, price, commission)) in fills.iter().enumerate() {
        moved.fold_fill(side, qty, price, value, commission);
        fold_as_it_was(&mut inline, side, qty, price, value, commission);
        assert_eq!(bits(&moved), bits(&inline), "step {step}: {moved:?} vs {inline:?}");
    }
    moved
}

#[test]
fn fold_fill_is_the_inline_fold_bit_for_bit_on_a_linear_contract() {
    // open, add, flip through flat, close; the commission of the third is a maker rebate
    let row = fold_both(
        ContractValue::linear(1.0),
        &[
            (1, 1.0, 60_000.0, 6.0),
            (1, 2.0, 61_000.0, 12.2),
            (-1, 5.0, 62_000.0, -3.1),
            (1, 2.0, 59_000.0, 1.18),
        ],
    );
    assert_eq!(row.size, 0.0, "the close leaves it flat");
    assert!(row.realized_pnl > 0.0 && row.legs.is_empty(), "{row:?}");
}

#[test]
fn fold_fill_is_the_inline_fold_bit_for_bit_on_an_inverse_contract() {
    // open short, add, reduce
    let row = fold_both(
        ContractValue::inverse(100.0),
        &[(-1, 10.0, 2_400.0, 0.5), (-1, 5.0, 2_500.0, 0.25), (1, 7.0, 2_300.0, 0.35)],
    );
    assert_eq!(row.size, -8.0, "the reduce leaves the rest open");
}

/// The row holds its position on the lot it is handed, as the account does (the owner's ruling of 2026-12-22):
/// 0.1 + 0.2 is 0.3, less 0.1 is 0.2, less 0.2 is exactly nothing; a size off the lot, or with no lot, is the raw sum.
#[test]
fn put_on_lot_holds_the_position_on_its_lot() {
    let value = ContractValue::linear(1.0);
    let on_lot = |row: &mut MountAttribution, side: i32, qty: f64| {
        row.fold_fill(side, qty, 100.0, value, 0.0);
        row.put_on_lot(0.1);
    };
    let mut row = MountAttribution::default();
    let mut sizes = Vec::new();
    for (side, qty) in [(1, 0.1), (1, 0.2), (-1, 0.1), (-1, 0.2)] {
        on_lot(&mut row, side, qty);
        sizes.push(row.size.to_bits());
    }
    assert_eq!(sizes, [0.1f64, 0.3, 0.2, 0.0].map(f64::to_bits));
    assert_eq!(row.average_price, 0.0, "flat");
    let (mut off, mut raw) = (MountAttribution::default(), MountAttribution::default());
    on_lot(&mut off, 1, 0.3);
    on_lot(&mut off, -1, 0.05);
    assert_eq!(off.size.to_bits(), (0.3f64 - 0.05).to_bits(), "0.25 is off a 0.1 lot");
    raw.fold_fill(1, 0.3, 100.0, value, 0.0);
    raw.fold_fill(-1, 0.1, 100.0, value, 0.0);
    assert_eq!(raw.size.to_bits(), (0.3f64 - 0.1).to_bits(), "no lot");
}

/// `valued_at` is `ledger_row_valuation`'s priced arm to the bit, and a flat row reads no price.
#[test]
fn valued_at_is_the_row_valuation_it_came_from() {
    let as_it_was = |row: &MountAttribution, px: f64, value: ContractValue| {
        (
            row.realized_pnl - row.commissions_paid,
            value.unrealized_pnl(row.average_price, px, row.size),
            value.gross_notional(row.size, px),
        )
    };
    let tuple_bits = |(r, u, n): (f64, f64, f64)| [r, u, n].map(f64::to_bits);
    for value in
        [ContractValue::linear(1.0), ContractValue::linear(0.01), ContractValue::inverse(100.0)]
    {
        let mut row = MountAttribution::default();
        row.fold_fill(1, 3.0, 2_000.0, value, 0.7);
        row.fold_fill(-1, 1.0, 2_100.0, value, 0.3);
        for px in [1_900.0, 2_000.0, 2_345.67] {
            assert_eq!(
                tuple_bits(row.valued_at(px, value)),
                tuple_bits(as_it_was(&row, px, value))
            );
        }
    }
    let mut flat =
        MountAttribution { realized_pnl: 12.5, commissions_paid: 2.0, ..Default::default() };
    flat.leg_mut(key(Venue::Bybit, "ETHUSDT"), None).fold_fill(
        1,
        1.0,
        3_000.0,
        ContractValue::default(),
        0.0,
    );
    let (r, u, n) = flat.valued_at(f64::NAN, ContractValue::inverse(100.0));
    assert_eq!([r, u, n].map(f64::to_bits), [10.5, 0.0, 0.0].map(f64::to_bits), "own row only");
}

#[test]
fn leg_mut_keeps_two_accounts_of_one_venue_apart_and_finds_a_row_again() {
    let alt = AccountLabel::parse("ALT").unwrap();
    let mut a = MountAttribution::default();
    a.leg_mut(key(Venue::Bybit, "BTCUSDT"), None).size = 1.0;
    a.leg_mut(key(Venue::Bybit, "BTCUSDT"), Some(&alt)).size = -2.0;
    a.leg_mut(key(Venue::Bybit, "BTCUSDT"), None).size += 0.5;
    assert_eq!(a.legs.len(), 2, "{a:?}");
    assert_eq!((a.legs[0].account.as_ref(), a.legs[0].attr.size), (None, 1.5));
    assert_eq!((a.legs[1].account.as_ref(), a.legs[1].attr.size), (Some(&alt), -2.0));
    assert_eq!(a.size, 0.0, "the own row is untouched");
}

#[test]
fn put_row_puts_a_keyless_row_as_the_own_one_and_a_keyed_row_under_its_key() {
    let row = |size: f64| MountAttribution { size, ..Default::default() };
    let mut a = MountAttribution::default();
    a.put_row(Some("bybit".into()), Some("ALT".into()), Some("ETHUSDT".into()), row(2.0));
    a.put_row(None, None, None, row(1.0));
    a.put_row(Some("bybit".into()), Some("DEFAULT".into()), Some("ETHUSDT".into()), row(3.0));
    assert_eq!(a.size, 1.0, "the keyless row is the own one and keeps the legs read before it");
    assert_eq!(a.legs.len(), 2, "{a:?}");
    let alt = AccountLabel::parse("ALT").unwrap();
    assert_eq!(a.legs[0].key, key(Venue::Bybit, "ETHUSDT"), "the key a fill of it carries");
    assert_eq!(a.leg_mut(key(Venue::Bybit, "ETHUSDT"), Some(&alt)).size, 2.0);
    assert_eq!(a.leg_mut(key(Venue::Bybit, "ETHUSDT"), Some(&AccountLabel::Default)).size, 3.0);
    a.put_row(Some("bybit".into()), Some("ALT".into()), Some("ETHUSDT".into()), row(-4.0));
    assert_eq!((a.legs.len(), a.legs[0].attr.size), (2, -4.0), "a keyed row replaces its own");
    a.put_row(Some("no-such-venue".into()), None, Some("ETHUSDT".into()), row(5.0));
    assert_eq!(a.size, 1.0, "a row of an unknown venue word is never taken for the own row");
    assert_eq!(
        (a.legs[2].key, a.legs[2].attr.size),
        (key(Venue::User, "ETHUSDT"), 5.0),
        "it is kept under `user`"
    );
}

/// The key of `venue`'s `symbol`, as a fill of it carries it.
fn key(venue: Venue, symbol: &str) -> vike_model::InstrumentKey {
    vike_model::InstrumentKey::new(venue, symbol)
}

#[test]
fn realized_net_adds_every_row() {
    let mut a =
        MountAttribution { realized_pnl: 10.0, commissions_paid: 1.0, ..Default::default() };
    assert_eq!(a.realized_net(), 9.0, "no leg: the one expression");
    *a.leg_mut(key(Venue::Okx, "ETHUSDT"), None) =
        MountAttribution { realized_pnl: -4.0, commissions_paid: 0.5, ..Default::default() };
    assert_eq!(a.realized_net(), 9.0 - 4.5);
}
