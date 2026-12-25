//! `config.backtester_closed_data` (the research cloud's rows 9.1 and 9.2): its words typed at the write and the load,
//! a word that is neither a kind nor a provider refused naming them all, and no row closing nothing.

use super::*;

/// A row of kind and provider words reads into its rule, and `config show` renders it back in the rule's one order.
#[test]
fn the_closed_data_row_reads_its_words_and_shows_them_back() {
    let row = "alpaca, exec_fill,databento";
    let c =
        apply_p3(ConfigPatch { backtester_closed_data: Some(row.into()), ..Default::default() })
            .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.backtester_closed_data, vike_model::DataRule::parse(row));
    let shown = toml::Table::try_from(&c).expect("a Config renders as TOML");
    let shown = shown.get("backtester_closed_data").and_then(toml::Value::as_str);
    assert_eq!(shown, Some("exec_fill,alpaca,databento"));
}

/// A word that is neither, a blank row and a blank word are REFUSED (never a rule that closes less than the row
/// says), and the refusal names the words a row may hold without echoing the value.
#[test]
fn the_closed_data_row_refuses_a_word_that_is_neither() {
    for bad in ["exec_fills", "Alpaca", "", "  ", "exec_fill,,alpaca", "news"] {
        let msg = apply_p3(ConfigPatch {
            backtester_closed_data: Some(bad.into()),
            ..Default::default()
        })
        .unwrap_err();
        assert!(msg.starts_with("config.toml: backtester_closed_data"), "{bad:?}: {msg}");
        if !bad.trim().is_empty() {
            assert!(msg.contains("exec_fill") && msg.contains("databento"), "{bad:?}: {msg}");
        }
    }
}

/// No row closes nothing: the default is `None`, which both hubs read as the open rule.
#[test]
fn no_closed_data_row_closes_nothing() {
    assert_eq!(Config::default().backtester_closed_data, None);
}
