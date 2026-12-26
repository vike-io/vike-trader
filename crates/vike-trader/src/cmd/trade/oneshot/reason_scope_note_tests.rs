//! The note `--reason` earns when it names a symbol or a venue the verb does not narrow to (`reason_scope_note`).
use super::*;

/// A book that names no symbol is told about a symbol-shaped word of its reason, and a bookless
/// `mass-cancel` too; `close-all` takes no symbol, and a mass-cancel that names one is narrowed already.
#[test]
fn it_names_a_symbol_word_of_the_reason_on_a_mass_cancel_with_no_symbol() {
    let mass = |venue: Option<&str>, symbol: Option<&str>| CommandWire::MassCancel {
        venue: venue.map(str::to_string),
        symbol: symbol.map(str::to_string),
        account: None,
    };
    let booked = mass(Some("binance"), None);
    for word in ["BTCUSDT", "BTCUSDT.P", "BTC-USDT-SWAP", "EUR/USD", "EUR_USD", "(ETHUSDT),", "BTC"]
    {
        let note = reason_scope_note(&booked, Some(&format!("why {word}"))).expect(word);
        assert!(note.contains("EVERY symbol") && note.contains("the symbol BEFORE"), "{note}");
    }
    let token = "71321045679252212594928421445";
    assert!(reason_scope_note(&booked, Some(token)).is_some());
    // More digits than a uint256 holds is no token id.
    assert_eq!(reason_scope_note(&booked, Some(&"9".repeat(79))), None);
    for reason in ["why", "the book is thin", "ok", "US", "1234", "kPEPE"] {
        assert_eq!(reason_scope_note(&booked, Some(reason)), None, "{reason}");
    }
    assert_eq!(reason_scope_note(&mass(Some("binance"), Some("X")), Some("BTCUSDT")), None);
    assert_eq!(reason_scope_note(&booked, None), None);
    let everywhere = reason_scope_note(&mass(None, None), Some("why BTCUSDT")).expect("bookless");
    assert!(everywhere.contains("`BTCUSDT`") && everywhere.contains("EVERY venue"), "{everywhere}");
    let exit = CommandWire::MarketExit { venue: None, account: None };
    assert_eq!(reason_scope_note(&exit, Some("why BTCUSDT")), None);
}

/// The note fires only on the two verbs in their widest spelling, on a word of the venue roster in
/// any case and with a book's tail or punctuation on it; anything else says nothing.
#[test]
fn it_names_a_venue_word_of_the_reason_on_a_bookless_panic_verb_only() {
    let exit = CommandWire::MarketExit { venue: None, account: None };
    let mass = CommandWire::MassCancel { venue: None, symbol: None, account: None };
    for (cmd, reason, word) in [
        (&exit, "why binance", "binance"),
        (&mass, "why binance BTCUSDT", "binance"),
        (&exit, "Bybit, outage", "Bybit,"),
        (&exit, "okx/ALT is down", "okx/ALT"),
        (&exit, "binance#PERP", "binance#PERP"),
    ] {
        let note = reason_scope_note(cmd, Some(reason)).expect(reason);
        assert!(note.contains(&format!("`{word}`")) && note.contains("EVERY venue"), "{note}");
    }
    assert_eq!(reason_scope_note(&exit, Some("feed gap on the desk")), None);
    assert_eq!(reason_scope_note(&exit, None), None);
    for named in [
        CommandWire::MarketExit { venue: Some("okx".into()), account: Some("DEFAULT".into()) },
        CommandWire::MassCancel {
            venue: Some("okx".into()),
            symbol: None,
            account: Some("DEFAULT".into()),
        },
        CommandWire::Cancel("c".into()),
    ] {
        assert_eq!(reason_scope_note(&named, Some("why binance")), None, "{named:?}");
    }
}
