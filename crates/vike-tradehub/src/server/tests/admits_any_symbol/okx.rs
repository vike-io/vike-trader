//! okx: the door reads an okx user name and refuses by name what is none.

use super::*;

/// **okx takes a user name and nothing else** (decisions 0232 and 0290). Three classes are okx's: a spot pair
/// `BTCUSDT`, a perpetual `BTCUSDT.P` and a dated future `BTCUSDT_261225`, in any case; what else a trader may type is
/// refused BY NAME at the door, before any lookup: an option by its shape, and okx's own instrument ids (its bridge's
/// wire, `ETH-USDT-SWAP`) or a name of no symbol's shape by the door's reading of a user name.
#[test]
fn okx_refuses_by_name_what_is_not_an_okx_user_name() {
    let facts = Table::eth();
    let on = |symbol: &str| {
        refused(plan_submit_symbol(
            &submit("okx", symbol, None),
            &[engine("okx", "BTCUSDT.P")],
            Some(&facts),
            true,
        ))
    };
    for (typed, word) in [
        ("BTC-USD-250926-60000-C", "is an option"),
        ("btc-usd-250926-60000-p", "is an option"),
        ("ETH-USDT-SWAP", "carries no row"),
        ("ETH-USDT", "carries no row"),
        ("ETH-USDT-261225", "carries no row"),
        ("ETH-USDT-SWAP-X", "carries no row"),
        ("-USDT-SWAP", "carries no row"),
        ("ETH_USDT-SWAP", "carries no row"),
        ("ETH-SWAP", "carries no row"),
        ("ETH-USDT-26122", "carries no row"),
        // six digits that are no date: the bridge signed these as a SWAP (owner ruling F-8)
        ("ETH-USDT-261399", "carries no row"),
        ("ETH-USDT-261200", "carries no row"),
        ("", "is not a symbol"),
    ] {
        let why = on(typed);
        assert!(why.contains(word), "{typed:?}: names {word:?}: {why}");
        assert!(why.contains("REFUSED"), "{typed:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a name the door refuses is never looked up");
    // The user name of each class, in any case, is admitted.
    for (typed, canonical) in [
        ("ETHUSDT.P", "ETHUSDT.P"),
        ("ethusdt.p", "ETHUSDT.P"),
        (" EthUsdt.P ", "ETHUSDT.P"),
        ("ETHUSDT", "ETHUSDT"),
        ("ethusdt", "ETHUSDT"),
        ("ETHUSDT_261225", "ETHUSDT_261225"),
        (" ethusdt_261225", "ETHUSDT_261225"),
    ] {
        let (symbol, admit) = placed(plan_submit_symbol(
            &submit("okx", typed, None),
            &[engine("okx", "BTCUSDT.P")],
            Some(&facts),
            true,
        ));
        assert_eq!(symbol, canonical, "{typed:?}");
        assert_eq!(admit.expect("admitted first").symbol, canonical);
    }
}

/// **okx's own instrument ids are its bridge's wire, no user name** (decision 0290): `ETH-USDT-SWAP`, a USD-margined
/// `HYPE-USD_UM-SWAP` and an option's id name no row at the door; an option is refused by its shape.
#[test]
fn okx_reads_no_instrument_id_at_the_door() {
    let rows = crate::testutil::door_rows();
    for old in ["ETH-USDT-SWAP", "HYPE-USD_UM-SWAP", "sol-usd_um-261127"] {
        let why = door_user_symbol("okx", old, &rows).expect_err(old);
        assert!(why.contains("carries no row"), "{old}: {why}");
    }
    let why = door_user_symbol("okx", "BTC-USD-261106-76000-C", &rows).expect_err("an option");
    assert!(why.contains("is an option"), "{why}");
}
