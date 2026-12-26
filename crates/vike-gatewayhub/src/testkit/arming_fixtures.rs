//! **The credential FIELDS that arm each roster venue's arm** - the arming parity golden's fixtures
//! (`crates/vike-gatewayhub/tests/trade_roster/arming_parity.rs`, and the tradehub's
//! `crates/vike-tradehub/tests/hop/venue_backend_parity.rs`), compiled once here, in the testkit, for both
//! crates (a crate below the gatewayhub would have to spell the venue roster in its own `src/`, which
//! `vike-tradehub-core`'s decision-0096 gate refuses). The tradehub's `vike-backend venues` golden
//! (`crates/vike-tradehub/src/venues_cli_parity_tests.rs`) plants the SAME sets from here (it kept a twin
//! until 2026-10-31). One row per venue with a live arm; the sets are the ones
//! `crates/vike-gatewayhub/tests/trade_roster/mount_roster/preconnect.rs`'s `live_arming_cases` plants
//! (the tier column is dropped: the parity matrix drives EVERY tier). Both parity binaries hand these to
//! `vike_tradehub_core::test_support::arming_parity`, which renders the matrix and may spell no venue.

use vike_model::AccountTier;
use vike_secrets::VenueSettingRow;
use vike_secrets::venue_setting::VenueSettings;
use vike_venues::venue_urls::VenueUrls;

/// The complete credential set that arms `venue`'s arm; empty for an id with no live arm.
pub fn armed_fields(venue: &str) -> &'static [(&'static str, &'static str)] {
    match venue {
        "binance" | "bybit" | "deribit" => &[("API_KEY", "k"), ("API_SECRET", "s")],
        "okx" => &[("API_KEY", "k"), ("API_SECRET", "s"), ("API_PASSPHRASE", "p")],
        "aster" => &[("USER", "0xUser"), ("PRIVATE_KEY", "0xkey")],
        "hyperliquid" => &[("PRIVATE_KEY", "0xkey")],
        "ctrader" => &[
            ("CLIENT_ID", "id"),
            ("CLIENT_SECRET", "sec"),
            ("ACCESS_TOKEN", "at"),
            ("REFRESH_TOKEN", "rt"),
        ],
        "alpaca" => &[("CLIENT_ID", "id"), ("CLIENT_SECRET", "sec"), ("ACCOUNT_ID", "acct")],
        "ig" => &[("API_KEY", "k"), ("IDENTIFIER", "u"), ("PASSWORD", "p")],
        "oanda" => &[("API_KEY", "k"), ("ACCOUNT_ID", "a")],
        "dukascopy" => &[("LOGIN", "u"), ("PASSWORD", "p")],
        "ibkr" => &[("ACCOUNT", "DU123456")],
        "fxcm" => &[("USER", "u"), ("PASSWORD", "p")],
        "polymarket" => &[("PRIVATE_KEY", "0xkey")],
        // vike:new-venue:row // TODO(new-venue: {venue}): the credential fields that arm its bridge's `resolve`, so every arming golden drives it (then re-record the arming golden in `crates/vike-gatewayhub/tests/trade_roster/arming_parity` and the `venues` golden in `crates/vike-tradehub/tests/arming_parity`)
        // vike:new-venue:row "{venue}" => &[],
        _ => &[],
    }
}

/// **The instrument every start of `venue` mounts, by its decision 0290 USER name**: the one the matrix's old
/// `BTCUSDT` meant there, a perpetual where that name was the venue's perpetual (`BTCUSDT` now names bybit's, okx's
/// and hyperliquid's SPOT pair, and on deribit no instrument) and a share on ibkr, the stock lane its old name was
/// priced at; every other venue keeps `BTCUSDT`. The in-process golden holds the kept row of each
/// ([`hold_start_symbol_kept_rows`]; `crates/vike-gatewayhub/tests/trade_roster/arming_parity.rs`).
pub fn start_symbol(venue: &str) -> &'static str {
    match venue {
        "bybit" | "okx" => "BTCUSDT.P",
        "hyperliquid" => "BTCUSDC.P",
        "deribit" => "BTCUSD.P",
        "ibkr" => "AAPL",
        _ => "BTCUSDT",
    }
}

/// **Hold the KEPT row of every venue's [`start_symbol`] in this test process** (`vike_catalog::hold_kept_list`),
/// for each venue whose commission table charges: an engine's commission is its symbol's kept row's and no name is
/// read (the owner's law of 2026-12-25), so a start with no row is charged none and says so. bybit's and
/// hyperliquid's are the testkit's own lists (`crate::testkit::fixtures`), ibkr's is its bridge's
/// (`vike_ibkr::testing::hold_operator_rows`, the caller's to hold: the bridge is an optional edge here); the rest
/// are held here, each under its USER name:
///
/// - binance and aster: the pair `BTCUSDT` and the linear perpetual `BTCUSDT.P` (the two rows of the table a mount's
///   class tells apart);
/// - okx: the linear perpetual `BTCUSDT.P`; deribit: the inverse perpetual `BTCUSD.P`;
/// - dukascopy and ctrader: `BTCUSDT` as a crypto CFD quoted in `USDT`, which states no fiat quote (a paper book
///   still says it cannot tell the symbol's currency) and is ctrader's free CFD row.
///
/// Every test of the binary that needs one of these lists holds THIS one (a list is process-wide and a hold replaces
/// it), so a second call changes nothing.
pub fn hold_start_symbol_kept_rows() {
    use vike_model::{
        Asset, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct, ContractCfdUnderlying,
        ContractPerp, Instrument, InstrumentNaming, Margining, Venue,
    };
    crate::testkit::fixtures::hold_bybit_kept_rows();
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let perp = |margining: Margining, settle: Asset| {
        Contract::Perp(ContractPerp {
            margining,
            settle,
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        })
    };
    let linear = || perp(Margining::Linear, Asset::USDT);
    let crypto_cfd = || {
        Contract::Cfd(ContractCfd {
            underlying_kind: ContractCfdUnderlying::Crypto,
            underlying: None,
            product: ContractCfdProduct::Cfd,
            expiry: ContractCfdExpiry::Unknown,
            margin_rate: None,
            swap_long: None,
            swap_short: None,
        })
    };
    // (venue, the listing's own name, the USER name, quote, class)
    let row = |venue: Venue, raw: &str, user: &str, quote: &str, contract: Contract| {
        let mut row = Instrument::new(venue, raw, "BTC", quote, contract);
        row.naming = Some(InstrumentNaming::User(user.to_string()));
        row
    };
    let pair_and_perpetual = |venue: Venue| {
        vec![
            row(venue, "BTCUSDT", "BTCUSDT", "USDT", Contract::CryptoSpot),
            row(venue, "BTCUSDT.P", "BTCUSDT.P", "USDT", linear()),
        ]
    };
    let inverse = perp(Margining::Inverse, Asset::from_word("BTC").expect("an asset code"));
    for (venue, rows) in [
        (Venue::Binance, pair_and_perpetual(Venue::Binance)),
        (Venue::Aster, pair_and_perpetual(Venue::Aster)),
        (Venue::Okx, vec![row(Venue::Okx, "BTC-USDT-SWAP", "BTCUSDT.P", "USDT", linear())]),
        (Venue::Deribit, vec![row(Venue::Deribit, "BTC-PERPETUAL", "BTCUSD.P", "USD", inverse)]),
        (Venue::Dukascopy, vec![row(Venue::Dukascopy, "BTCUSDT", "BTCUSDT", "USDT", crypto_cfd())]),
        (Venue::Ctrader, vec![row(Venue::Ctrader, "BTCUSDT", "BTCUSDT", "USDT", crypto_cfd())]),
    ] {
        vike_catalog::hold_kept_list(venue.word(), rows);
    }
}

/// **The static schedule an engine on `symbol` of `venue` is tagged with**: its venue's commission table by the
/// symbol's KEPT row as this process holds it (`vike_venues::commission_schedule_for_row`), else none.
pub fn kept_row_commission(venue: &str, symbol: &str) -> vike_model::CommissionSchedule {
    vike_catalog::kept_row_of(venue, symbol).map_or(vike_model::CommissionSchedule::Free, |row| {
        vike_venues::commission_schedule_for_row(&row)
    })
}

/// The venue settings a venue's live arm reads its backend from, one row per venue whose live arm
/// holds every ORDER (ibkr's cpapi backend: `ArmingHeldBelowLive::OrdersHeld`, decision 0140 stage A); `None`
/// for every other venue.
pub fn live_backend_settings(venue: &str) -> Option<VenueSettings> {
    let (field, value) = match venue {
        "ibkr" => ("BACKEND", "cpapi"),
        _ => return None,
    };
    let row = [VenueSettingRow {
        venue: venue.to_string(),
        tier: Some(AccountTier::Live),
        field: field.to_string(),
        value: value.to_string(),
    }];
    // Beside the release's addresses, which the live arm dials (decision 0265).
    Some(VenueSettings::from_rows(venue, &row).with_urls(VenueUrls::seed(venue)))
}
