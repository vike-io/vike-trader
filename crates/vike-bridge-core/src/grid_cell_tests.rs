//! The cell's own contract: a store moves the generation only on a change, every clone is the same cell, and a hold
//! answers the grid once per move.

use super::*;

fn grid(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: 0.001, ..Default::default() }
}

#[test]
fn a_store_moves_the_generation_only_when_the_grid_changed_and_every_clone_sees_it() {
    let cell = GridCell::new(grid(0.1));
    let lent = cell.clone();
    assert_eq!(cell.generation(), 0);
    assert!(!cell.store(grid(0.1)), "the same grid is no change");
    assert_eq!(lent.generation(), 0);
    assert!(cell.store(grid(0.01)), "a finer grid is");
    assert_eq!(lent.generation(), 1);
    assert_eq!(lent.grid().tick_size, 0.01);
    assert_eq!(lent.tick_at(123.0), 0.01);
}

#[test]
fn a_hold_answers_the_grid_on_first_use_and_then_only_after_a_move() {
    let cell = GridCell::new(grid(0.1));
    let mut hold = GridHold::new(cell.clone());
    assert_eq!(hold.moved().map(|g| g.tick_size), Some(0.1), "first use sets the client");
    assert_eq!(hold.moved(), None, "nothing moved");
    cell.store(grid(0.05));
    assert_eq!(hold.moved().map(|g| g.tick_size), Some(0.05));
    assert_eq!(hold.moved(), None);
}

/// **A book signs only on what it is lent**: no lender is `GridNoLender`, a symbol the lender refuses is its words
/// (asked again on the next order), a lent cell's grid is answered, and a store reaches the next order.
#[test]
fn a_book_answers_only_the_lent_grid_and_follows_its_moves() {
    let (eurusd, gbpusd) = (Symbol::new("EURUSD"), Symbol::new("GBPUSD"));
    assert_eq!(
        GridBookLent::new(None).grid_of(eurusd),
        Err(RefusalBridgeCoreOrder::GridNoLender { symbol: eurusd })
    );
    let cell = GridCell::new(grid(0.1));
    let lent = cell.clone();
    let lender = GridLender::new(move |symbol: &str| {
        if symbol == "EURUSD" { Ok(lent.clone()) } else { Err(format!("no cell of {symbol}")) }
    });
    let mut book = GridBookLent::new(Some(lender));
    let refused =
        RefusalBridgeCoreOrder::GridNotLent { symbol: gbpusd, why: "no cell of GBPUSD".into() };
    assert_eq!(book.grid_of(gbpusd), Err(refused));
    assert_eq!(book.grid_of(eurusd).map(|g| g.tick_size), Ok(0.1));
    cell.store(grid(0.01));
    assert_eq!(
        book.grid_of(eurusd).map(|g| g.tick_size),
        Ok(0.01),
        "the move reaches the next order"
    );
}

/// **An order goes on its lent grid by the gate's own law**: a limit's price to the tick in the trader's favour (a buy
/// down) and its size to the lot, a stop's one price (its trigger) away from the market (a buy up); a modify's new size
/// and price likewise; with no grid the order is left as it was and the refusal answered.
#[test]
fn a_book_puts_an_order_and_a_modify_on_the_lent_grid_by_the_gates_law() {
    use vike_model::OrderType;
    let lent = SymbolProperties { tick_size: 0.05, step_size: 0.5, ..Default::default() };
    let mut book = GridBookLent::new(Some(lender_of(lent)));
    let order = |order_type| OrderRequest {
        symbol: Symbol::new("AAPL"),
        side: 1,
        qty: 1.3,
        order_type,
        price: Some(101.03),
        ..Default::default()
    };
    let mut limit = order(OrderType::Limit);
    assert_eq!(book.put_on_grid(&mut limit), Ok(lent), "the grid it was put on, to write it in");
    assert_eq!((limit.price, limit.qty), (Some(101.0), 1.5), "a buy limit never pays more");
    let mut stop = order(OrderType::Stop);
    stop.price = Some(101.01);
    assert_eq!(book.put_on_grid(&mut stop), Ok(lent));
    assert_eq!(stop.price, Some(101.05), "a buy stop goes up, never before its level");
    let limit = book.modified_on_grid(&order(OrderType::Limit), Some(1.3), Some(99.99), None);
    assert_eq!(
        limit,
        Ok((Some(1.5), Some(99.95), None)),
        "a modify's size and price as a submit's: 1.3 is 1.5, a buy's 99.99 is 99.95"
    );
    let stop = book.modified_on_grid(&order(OrderType::Stop), None, None, Some(101.01));
    assert_eq!(stop, Ok((None, None, Some(101.05))), "a buy stop's trigger goes up");
    let unlent =
        GridBookLent::new(None).modified_on_grid(&order(OrderType::Limit), None, None, None);
    assert_eq!(unlent, Ok((None, None, None)), "a modify that changes nothing asks for no grid");

    let mut unlent = order(OrderType::Limit);
    let refused = RefusalBridgeCoreOrder::GridNoLender { symbol: Symbol::new("AAPL") };
    assert_eq!(GridBookLent::new(None).put_on_grid(&mut unlent), Err(refused));
    assert_eq!((unlent.price, unlent.qty), (Some(101.03), 1.3), "left as it was");
}
