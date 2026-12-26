use super::*;

fn fetch(venue: Venue, symbols: DatahubRenewSymbols, interval: &str) -> DatahubRenewEntry {
    let interval = Some(BarInterval::from_word(interval).expect("a test interval"));
    DatahubRenewEntry::Fetch { venue, symbols, interval }
}

#[test]
fn the_owners_list_reads_as_written() {
    let entries = parse_datahub_renew(
        "fetch:hyperliquid:*:1h, fetch:hyperliquid:*:4h,fetch:oanda:EURUSD:5s, import:dukascopy-bi5:*, \
         fetch:binance:*:*",
    )
    .unwrap();
    assert_eq!(
        entries,
        vec![
            fetch(Venue::Hyperliquid, DatahubRenewSymbols::Every, "1h"),
            fetch(Venue::Hyperliquid, DatahubRenewSymbols::Every, "4h"),
            fetch(Venue::Oanda, DatahubRenewSymbols::One("EURUSD".into()), "5s"),
            DatahubRenewEntry::Import { symbols: DatahubRenewSymbols::Every },
            DatahubRenewEntry::Fetch {
                venue: Venue::Binance,
                symbols: DatahubRenewSymbols::Every,
                interval: None
            },
        ]
    );
}

#[test]
fn a_blank_row_renews_nothing() {
    assert_eq!(parse_datahub_renew(""), Ok(Vec::new()));
    assert_eq!(parse_datahub_renew("  "), Ok(Vec::new()));
}

#[test]
fn a_builder_dex_symbol_keeps_its_colon_and_a_named_funding_series_is_taken() {
    assert_eq!(
        parse_datahub_renew("fetch:hyperliquid:XYZ:TSLAUSDC.P:1h,fetch:binance:BTCUSDT.P:funding")
            .unwrap(),
        vec![
            fetch(Venue::Hyperliquid, DatahubRenewSymbols::One("XYZ:TSLAUSDC.P".into()), "1h"),
            fetch(Venue::Binance, DatahubRenewSymbols::One("BTCUSDT.P".into()), "funding"),
        ]
    );
}

#[test]
fn a_wildcard_never_renews_funding() {
    let err = parse_datahub_renew("fetch:binance:*:funding").unwrap_err().to_string();
    assert!(err.contains("never renews funding"), "{err}");
    // ...and the data.vike.io entry beside it does not lift that: it is a word of its own, no wildcard.
    let err = parse_datahub_renew("vikedata:hyperliquid, fetch:hyperliquid:*:funding")
        .unwrap_err()
        .to_string();
    assert!(err.contains("never renews funding"), "{err}");
}

/// **data.vike.io's entry is one exact word**: the provider's run over the `config.vikedata_hl_*` rows, beside the
/// others in any order, and no other spelling (no other exchange, no wildcard, no symbol of its own).
#[test]
fn the_data_vike_io_entry_is_one_exact_word() {
    assert_eq!(parse_datahub_renew(DATAHUB_RENEW_VIKEDATA), Ok(vec![DatahubRenewEntry::Vikedata]));
    assert_eq!(
        parse_datahub_renew(
            "fetch:binance:*:*, fetch:oanda:*:5s, import:dukascopy-bi5:*, vikedata:hyperliquid"
        )
        .unwrap()
        .last(),
        Some(&DatahubRenewEntry::Vikedata)
    );
    for row in [
        "vikedata:binance",
        "vikedata:*",
        "vikedata:",
        "vikedata:hyperliquid:BTC",
        "vikedata:Hyperliquid",
    ] {
        let err = parse_datahub_renew(row).expect_err(row).to_string();
        assert!(err.contains(VIKEDATA_SHAPE), "{row}: {err}");
    }
    let err = parse_datahub_renew("vikedata").unwrap_err().to_string();
    assert!(err.contains(NO_KIND), "{err}");
    let err =
        parse_datahub_renew("vikedata:hyperliquid,vikedata:hyperliquid").unwrap_err().to_string();
    assert!(err.contains("twice"), "{err}");
}

/// **Coinbase's entry is one exact word**: the USDT→USD rate's one pair at `1d`, beside the others in any order, and no
/// other spelling (no other pair or interval, no wildcard, no funding); its backfill is the entry's three parts.
#[test]
fn the_coinbase_entry_is_one_exact_word() {
    assert_eq!(parse_datahub_renew(DATAHUB_RENEW_COINBASE), Ok(vec![DatahubRenewEntry::Coinbase]));
    let (vendor, symbol, interval) = DATAHUB_RENEW_COINBASE_SERIES;
    assert_eq!(DATAHUB_RENEW_COINBASE, format!("{vendor}:{symbol}:{interval}"));
    let both = parse_datahub_renew("vikedata:hyperliquid, coinbase:USDT-USD:1d, fetch:binance:*:*")
        .unwrap();
    assert_eq!(both[1], DatahubRenewEntry::Coinbase);
    for row in [
        "coinbase:BTC-USD:1d",
        "coinbase:USDT-USD:1h",
        "coinbase:USDT-USD:funding",
        "coinbase:*:1d",
        "coinbase:USDT-USD:*",
        "coinbase:usdt-usd:1d",
        "coinbase:",
    ] {
        let err = parse_datahub_renew(row).expect_err(row).to_string();
        assert!(err.contains(COINBASE_SHAPE), "{row}: {err}");
    }
    let err = parse_datahub_renew("fetch:coinbase:USDT-USD:1d").unwrap_err().to_string();
    assert!(err.contains("names no venue"), "Coinbase is a provider, never a venue: {err}");
    let err =
        parse_datahub_renew("coinbase:USDT-USD:1d,coinbase:USDT-USD:1d").unwrap_err().to_string();
    assert!(err.contains("twice"), "{err}");
}

/// Two refusal sentences state a bound as a literal; they are held to the constants here.
#[test]
fn the_refusal_words_state_the_bounds_in_force() {
    assert!(NO_SYMBOL.contains(&format!("1 to {DATAHUB_RENEW_SYMBOL_MAX_BYTES} bytes")));
    assert!(IMPORT_SHAPE.contains(&format!("import:{DATAHUB_RENEW_IMPORT_FORMAT}:NAME")));
    assert!(NO_KIND.contains(&format!("import:{DATAHUB_RENEW_IMPORT_FORMAT}:NAME")));
    assert!(NO_KIND.contains(DATAHUB_RENEW_VIKEDATA));
    assert!(VIKEDATA_SHAPE.contains(DATAHUB_RENEW_VIKEDATA));
    assert!(NO_KIND.contains(DATAHUB_RENEW_COINBASE));
    assert!(COINBASE_SHAPE.contains(DATAHUB_RENEW_COINBASE));
}

#[test]
fn every_malformed_entry_is_refused_naming_it() {
    for (row, needle) in [
        ("fetch:binance:BTCUSDT", "fetch:VENUE:SYMBOL:INTERVAL"),
        ("fetch:nowhere:BTCUSDT:1h", "names no venue"),
        ("fetch:tardis:BTCUSDT:1h", "names no venue"),
        ("fetch:binance:BTCUSDT:1w", "no interval"),
        ("fetch:binance:BTCUSDT:01m", "no interval"),
        ("fetch:binance:BTCUSDT:60t", "no interval"),
        ("fetch:binance:BTCUSDT:**", "no interval"),
        ("fetch:binance::1h", "names no symbol"),
        ("fetch:binance:BTC USDT:1h", "names no symbol"),
        ("import:binance-klines:*", "dukascopy-bi5"),
        ("import:dukascopy-bi5:", "names no symbol"),
        ("import:dukascopy-bi5", "import:dukascopy-bi5:NAME"),
        ("renew:binance", "none of"),
        ("fetch:binance:*:1h,,fetch:binance:*:4h", "empty entry"),
        ("fetch:binance:*:1h,fetch:binance:*:1h", "twice"),
    ] {
        let err = parse_datahub_renew(row).expect_err(row).to_string();
        assert!(err.contains(needle), "{row}: {err}");
    }
}

#[test]
fn the_list_is_bounded() {
    let row = (0..=DATAHUB_RENEW_MAX_ENTRIES)
        .map(|i| format!("fetch:binance:S{i}:1h"))
        .collect::<Vec<_>>()
        .join(",");
    let err = parse_datahub_renew(&row).unwrap_err().to_string();
    assert!(err.contains(&DATAHUB_RENEW_MAX_ENTRIES.to_string()), "{err}");
}

#[test]
fn the_time_is_hh_mm_of_the_utc_day() {
    assert_eq!(parse_datahub_renew_at_utc("02:40"), Some(160));
    assert_eq!(parse_datahub_renew_at_utc("00:00"), Some(0));
    assert_eq!(parse_datahub_renew_at_utc("23:59"), Some(1_439));
    for bad in
        ["24:00", "2:40", "02:4", "02:60", "02-40", "0240", "", " 02:40", "+1:00", "02:40:00"]
    {
        assert_eq!(parse_datahub_renew_at_utc(bad), None, "{bad:?}");
    }
}

#[test]
fn the_defaults_lie_inside_their_ranges() {
    assert!(DATAHUB_RENEW_DAYS.contains(&DEFAULT_DATAHUB_RENEW_DAYS));
    assert!(DATAHUB_RENEW_PAUSE_MS.contains(&DEFAULT_DATAHUB_RENEW_PAUSE_MS));
}
