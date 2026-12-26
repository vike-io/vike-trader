//! [`TradeSize`]'s reading, its words and its law.

use super::*;
use crate::params::Params;

/// The value a run's TOML states, read by the few forms these tests write: a bare number, a quoted text, or an
/// inline table of numbers (`nan` among them). vike-model names no `toml` (its `params` module doc).
fn param(text: &str) -> ParamValue {
    let number = |t: &str| match t.trim() {
        "nan" => ParamValue::Float(f64::NAN),
        t if t.contains('.') => ParamValue::Float(t.parse().expect("a float")),
        t => ParamValue::Int(t.parse().expect("an integer")),
    };
    let text = text.trim();
    if let Some(quoted) = text.strip_prefix('"') {
        return ParamValue::Str(quoted.trim_end_matches('"').into());
    }
    let Some(inner) = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')) else {
        return number(text);
    };
    let mut table = Params::new();
    for pair in inner.split(',').filter(|p| !p.trim().is_empty()) {
        let (key, value) = pair.split_once('=').expect("key = value");
        table.insert(key.trim(), number(value));
    }
    ParamValue::Table(table)
}

fn read(toml_value: &str) -> Result<TradeSize, RefusalTradeSize> {
    TradeSize::from_param(&param(toml_value), TRADE_SIZE_RUN_AT)
}

/// Each kind reads as its function builds it, prints back as the TOML it was read from, and its serde tag is its word.
#[test]
fn each_kind_reads_prints_and_carries_its_word() {
    let cases = [
        ("{ percent_of_equity = 10 }", percent_of_equity(10.0)),
        ("{ order_value = 500.5 }", order_value(500.5)),
        ("{ order_units = 1.0 }", order_units(1.0)),
        ("{ percent_risk = 1 }", percent_risk(1.0)),
        ("{ percent_risk_atr = 1, atr = 20 }", percent_risk_atr(1.0, 20)),
    ];
    for (text, size) in cases {
        assert_eq!(read(text), Ok(size), "{text}");
        assert_eq!(read(&size.to_string()), Ok(size), "{size} reads back");
        let json = serde_json::to_value(size).unwrap();
        assert_eq!(json["kind"], size.word(), "the serde tag is the word");
        assert_eq!(serde_json::from_value::<TradeSize>(json).unwrap(), size);
    }
    assert_eq!(read("{ percent_risk_atr = 1 }"), Ok(percent_risk_atr(1.0, TRADE_SIZE_ATR_DEFAULT)));
    assert_eq!(TradeSize::KIND_WORDS.len(), 5);
    assert_eq!(TradeSize::from(2.0), order_units(2.0), "a bare number is units");
    for from in TradeSizeFrom::ALL {
        assert_eq!(serde_json::to_value(from).unwrap(), from.word());
    }
}

/// Every refusal names its fix, and renders back from its code.
#[test]
fn a_size_that_is_no_size_is_refused_in_words_naming_the_fix() {
    let at = TRADE_SIZE_RUN_AT.to_string();
    let cases = [
        ("10", RefusalTradeSize::BareNumber { at: at.clone(), value: "10".into() }),
        ("\"ten\"", RefusalTradeSize::NotATable { at: at.clone(), got: "string".into() }),
        (
            "{ percent = 10 }",
            RefusalTradeSize::UnknownKey { at: at.clone(), key: "percent".into() },
        ),
        (
            "{ percent_of_equity = 10, order_units = 1 }",
            RefusalTradeSize::OneKind {
                at: at.clone(),
                keys: "order_units, percent_of_equity".into(),
            },
        ),
        ("{}", RefusalTradeSize::OneKind { at: at.clone(), keys: "no kind".into() }),
        (
            "{ order_value = 0 }",
            RefusalTradeSize::NotPositive {
                at: at.clone(),
                kind: "order_value".into(),
                value: "0".into(),
            },
        ),
        (
            "{ order_units = -1.5 }",
            RefusalTradeSize::NotPositive {
                at: at.clone(),
                kind: "order_units".into(),
                value: "-1.5".into(),
            },
        ),
        (
            "{ percent_of_equity = nan }",
            RefusalTradeSize::NotPositive {
                at: at.clone(),
                kind: "percent_of_equity".into(),
                value: "NaN".into(),
            },
        ),
        (
            "{ percent_risk = 1, atr = 14 }",
            RefusalTradeSize::AtrBeside { at: at.clone(), kind: "percent_risk".into() },
        ),
        (
            "{ percent_risk_atr = 1, atr = 0 }",
            RefusalTradeSize::AtrNotLength { at: at.clone(), got: "0".into() },
        ),
        (
            "{ percent_risk_atr = 1, atr = 2.5 }",
            RefusalTradeSize::AtrNotLength { at: at.clone(), got: "2.5".into() },
        ),
    ];
    for (text, refusal) in cases {
        assert_eq!(read(text), Err(refusal.clone()), "{text}");
        assert!(refusal.checked_error().is_some(), "{text}: renders back from its code");
    }
    let bare = read("10").unwrap_err().to_string();
    assert!(bare.contains("`size = { order_units = 10 }`"), "{bare}");
    assert!(read("{ percent_of_equity = 250 }").is_ok(), "above 100 is not refused");
    for refusal in
        [RefusalTradeSize::NotNamedSize { key: "qty".into() }, RefusalTradeSize::Undeclared]
    {
        assert!(refusal.checked_error().is_some(), "{refusal}");
    }
}

/// The run's size, else the header's, else 10% of equity.
#[test]
fn the_run_then_the_header_then_the_default() {
    let (run, header) = (param("{ order_value = 1000 }"), param("{ percent_of_equity = 5 }"));
    let chosen = |r, h| TradeSize::resolve(r, h).unwrap();
    assert_eq!(chosen(Some(&run), Some(&header)).from, TradeSizeFrom::Run);
    assert_eq!(
        chosen(None, Some(&header)),
        TradeSizeChosen { size: percent_of_equity(5.0), from: TradeSizeFrom::Header }
    );
    assert_eq!(
        chosen(None, None),
        TradeSizeChosen { size: TRADE_SIZE_DEFAULT, from: TradeSizeFrom::Default }
    );
    assert_eq!(TRADE_SIZE_DEFAULT, percent_of_equity(10.0));
    let bad = param("2");
    assert!(matches!(
        TradeSize::resolve(None, Some(&bad)),
        Err(RefusalTradeSize::BareNumber { .. })
    ));
}

/// A run's `percent_risk_atr` stating no `atr` (a Studio point's `size.percent_risk_atr` axis) takes the header's
/// `atr` when the header's size is `percent_risk_atr` too; a stated `atr` is the run's, and a header of another kind
/// lends none (14).
#[test]
fn a_run_percent_risk_atr_without_atr_takes_the_headers() {
    let header = param("{ percent_risk_atr = 1, atr = 20 }");
    let size = |run: &str, header: &ParamValue| {
        TradeSize::resolve(Some(&param(run)), Some(header)).unwrap().size
    };
    assert_eq!(size("{ percent_risk_atr = 2 }", &header), percent_risk_atr(2.0, 20));
    assert_eq!(size("{ percent_risk_atr = 2, atr = 10 }", &header), percent_risk_atr(2.0, 10));
    let other = param("{ percent_of_equity = 10 }");
    assert_eq!(size("{ percent_risk_atr = 2 }", &other), percent_risk_atr(2.0, 14));
    assert_eq!(size("{ order_value = 500 }", &header), order_value(500.0));
}

fn at(price: f64, side: i32) -> TradeSizeAt {
    TradeSizeAt {
        price,
        side,
        equity: 10_000.0,
        value: ContractValue::default(),
        commission: Commission::None,
        step: Some(0.001),
        stop: None,
        atr: f64::NAN,
    }
}

/// The law: the order layer's formulas, floored to the step; `order_units` as stated; below a lot is no size.
#[test]
fn the_units_are_the_order_layers_law() {
    let here = at(40_000.0, 1);
    let floored = |q: f64| floor_to_step(q, 0.001);
    assert_eq!(
        percent_of_equity(10.0).units(&here),
        Ok(floored(share_quantity(0.1, 10_000.0, 40_000.0, 0.0, 0.0, 0.0)))
    );
    assert_eq!(order_value(1000.0).units(&here), Ok(floored(1000.0 / 40_000.0)));
    assert_eq!(order_units(0.0004).units(&here), Ok(0.0004), "units are never floored");
    assert_eq!(order_value(10.0).units(&here), Err(TradeSizeShort::BelowLot));
    assert_eq!(percent_risk(1.0).units(&here), Err(TradeSizeShort::NeedsStop));
    let stopped = |stop, side| TradeSizeAt { stop: Some(stop), side, ..here };
    assert_eq!(percent_risk(1.0).units(&stopped(39_000.0, 1)), Ok(floored(100.0 / 1000.0)));
    assert_eq!(percent_risk(1.0).units(&stopped(41_000.0, 1)), Err(TradeSizeShort::StopWrongSide));
    assert_eq!(percent_risk(1.0).units(&stopped(40_000.0, -1)), Err(TradeSizeShort::StopWrongSide));
    assert_eq!(percent_risk(1.0).units(&stopped(41_000.0, -1)), Ok(floored(100.0 / 1000.0)));
    assert_eq!(percent_risk_atr(1.0, 14).units(&here), Err(TradeSizeShort::NeedsAtr));
    let atr = TradeSizeAt { atr: 500.0, ..here };
    assert_eq!(percent_risk_atr(1.0, 14).units(&atr), Ok(floored(100.0 / 500.0)));
    assert_eq!(
        percent_risk_atr(1.0, 14).units(&TradeSizeAt { atr: 0.0, ..here }),
        Err(TradeSizeShort::NeedsAtr)
    );
}

/// A search axis changes only its own key; another kind replaces the kind whole, `atr` kept for `percent_risk_atr`
/// alone; with no run `size`, the header's default is where it starts.
#[test]
fn a_search_axis_writes_its_own_key_into_the_size() {
    let size_of =
        |params: &Params| TradeSize::from_param(params.get("size").unwrap(), TRADE_SIZE_RUN_AT);
    let header = param("{ percent_risk_atr = 1, atr = 14 }");
    let mut params = Params::new();
    TradeSize::write_axis(&mut params, "atr", ParamValue::Int(20), Some(&header));
    assert_eq!(size_of(&params), Ok(percent_risk_atr(1.0, 20)), "atr over the header's kind");
    TradeSize::write_axis(&mut params, "percent_risk_atr", ParamValue::Float(2.0), Some(&header));
    assert_eq!(size_of(&params), Ok(percent_risk_atr(2.0, 20)), "the same kind keeps atr");
    TradeSize::write_axis(&mut params, "order_value", ParamValue::Int(500), None);
    assert_eq!(size_of(&params), Ok(order_value(500.0)), "another kind replaces it whole");
    let mut fresh = Params::new();
    TradeSize::write_axis(&mut fresh, "percent_of_equity", ParamValue::Int(5), Some(&header));
    assert_eq!(size_of(&fresh), Ok(percent_of_equity(5.0)), "atr goes with percent_risk_atr");
    let mut beside = Params::new();
    TradeSize::write_axis(&mut beside, "atr", ParamValue::Int(20), None);
    assert!(size_of(&beside).is_err(), "atr alone states no kind, which the run refuses");
}
