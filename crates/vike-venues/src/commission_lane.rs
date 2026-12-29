//! The commission table's row of a KEPT instrument row ([`commission_schedule_for_row`]: the owner's law of
//! 2026-12-25, a symbol's commission is its kept row's and NO NAME is read for it), and the symbol STRING readers
//! that sit beside the table: the `.P` perp split ([`PERP_SUFFIX`], [`split_perp`]), a dated user name's delivery
//! day ([`is_delivery_day`]), the deribit expiry ([`deribit_expiry`]) and the spot spelling a venue states as a row
//! ([`spot_pair_row`]: bybit's, hyperliquid's, okx's and deribit's unmarked pair, decision 0290), which the spot
//! readers take as a parameter instead of spelling one venue's rule. None of the string readers prices anything.
//!
//! The string readers came DOWN from `vike-catalog` (layer 20). `vike-catalog` keeps what reads its own addressing
//! table (`uses_perp_suffix`, `split_perp_at`, `names_spot_pair`) and calls these. Every caller names
//! `vike_venues::…`; there is no second spelling.
//!
//! Nothing here allocates (the latency gate measures this crate), and nothing here fetches: the row a caller hands
//! [`commission_schedule_for_row`] is the datahub's kept one, read above this crate (`vike_catalog::kept_row_of`).

/// The market suffix marking a core symbol as a PERPETUAL contract.
///
/// Siblings exist in the same convention (`.F` futures, `.O` options) but no venue adapter maps
/// them today, so only this one is named here.
pub const PERP_SUFFIX: &str = ".P";

/// Split a CORE symbol into its EXCHANGE symbol and whether it names a perpetual.
///
/// `"BTCUSDT.P"` → `("BTCUSDT", true)`; `"BTCUSDT"` → `("BTCUSDT", false)`.
///
/// The returned symbol borrows from `symbol` — the WIRE form, for URLs, stream names and REST
/// params. The caller's original (suffixed) string stays the SERIES/sink label, so a perp's series
/// key never collides with its spot twin's. A bridge that knows its venue asks
/// `vike_catalog::split_perp_at`, which is this at a suffix venue and the identity elsewhere.
pub fn split_perp(symbol: &str) -> (&str, bool) {
    match symbol.strip_suffix(PERP_SUFFIX) {
        Some(base) => (base, true),
        None => (symbol, false),
    }
}

/// The lane key of a Deribit PERPETUAL or dated FUTURE (`BTCUSD.P`, `BTCUSDC.P`, `BTCUSD_261227`: the venue's
/// `BTC-PERPETUAL`, `BTC_USDC-PERPETUAL`, `BTC-27DEC26`): the venue's bare `deribit` row is its OPTIONS schedule
/// (`min(0.03 % of the underlying, 12.5 % of the premium)`), and a future is charged a flat taker rate
/// on its notional instead (measured 5.0 bps on ETH-PERPETUAL and on dated futures, testnet).
const DERIBIT_FUTURES_LANE: &str = "deribit-futures";

/// The lane key of a Deribit SPOT pair (`BTCUSDC`, the venue's `BTC_USDC`): published apart from the futures schedule, and
/// measured at the same 5 bps taker on `BTC_USDC` (testnet).
const DERIBIT_SPOT_LANE: &str = "deribit-spot";

/// The lane key of a cTrader CFD (an index, energy, share or crypto CFD: `US500`, `XTIUSD`, `BTCUSD`):
/// the venue's bare row is the measured broker's FX and metals commission, and its CFDs are charged
/// nothing beyond the spread.
const CTRADER_CFD_LANE: &str = "ctrader-cfd";

/// The lane key of an IBKR forex pair (`EUR.USD.IDEALPRO`, `EUR.IDEALPRO.USD`, `EUR.IDEALPRO.USD.CASH`):
/// the venue's bare row is its US-stock schedule, and spot currencies are charged a fraction of a basis
/// point with a per-order minimum.
const IBKR_FX_LANE: &str = "ibkr-fx";

/// The lane key of an IBKR future (`ES.CME.USD.FUT.20261218`): charged per contract.
const IBKR_FUTURES_LANE: &str = "ibkr-futures";

/// The lane key of a Hyperliquid SPOT pair: the venue's bare row is its PERP schedule, and a spot pair
/// is charged more (4 bps maker, 7 bps taker at the base tier, against 1.5 and 4.5).
const HYPERLIQUID_SPOT_LANE: &str = "hyperliquid-spot";

/// The lane key of a Bybit SPOT pair: the venue's bare row is the linear-perpetual schedule (2 / 5.5 bps), and a spot
/// pair is charged 10 / 10 bps at VIP0.
const BYBIT_SPOT_LANE: &str = "bybit-spot";

/// The lane key of an OKX SPOT pair: the venue's bare row is the SWAP schedule (2 / 5 bps), and a regular user's spot
/// pair is charged 8 / 10 bps.
const OKX_SPOT_LANE: &str = "okx-spot";

/// **A deribit `DDMMMYY` expiry as `(year, month, day)`** (`27MAR26` is 2026-03-27, `3NOV26` 2026-11-03): one or
/// two day digits, an upper-case month, two year digits (2000 to 2099), and a day the calendar has
/// (`vike_utility::calendar::is_real_day`: `31FEB26`, `00JAN26` and `29FEB25` are `None`). The ONE reading of the
/// venue's own grammar, which lives in the deribit bridge (decision 0290): `crates/bridges/deribit/src/names.rs` and
/// `crates/bridges/deribit/src/feed/options/chain.rs`'s `parse_instrument_name` ask it, and so does the door's
/// option name (`vike_catalog::door_symbol`), so no reader names a day the venue would refuse (`ETH-31FEB26`). A USER
/// name's `_YYMMDD` is [`is_delivery_day`]'s.
#[must_use]
pub fn deribit_expiry(expiry: &str) -> Option<(i64, u32, u32)> {
    const MONTHS: [&str; 12] =
        ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    if !expiry.is_ascii() || !(6..=7).contains(&expiry.len()) {
        return None;
    }
    let (day, rest) = expiry.split_at(expiry.len() - 5);
    let (month, year) = rest.split_at(3);
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(day) || !digits(year) {
        return None;
    }
    let month = (1_u32..).zip(MONTHS).find(|(_, word)| *word == month)?.0;
    let (year, day) = (2000 + year.parse::<i64>().ok()?, day.parse::<u32>().ok()?);
    vike_utility::calendar::is_real_day(year, month, day).then_some((year, month, day))
}

/// Whether `symbol` is the USER name of a dated contract (decision 0290): a pair, an underscore, its delivery day
/// ([`is_delivery_day`]) and nothing more (`BTCUSDT_261225`, deribit's `BTCUSD_261103` for `BTC-3NOV26`). A deribit
/// option keeps the venue's own name (`BTC_USDC-27MAR26-2500-C`), whose tail after the underscore is no day. The ONE
/// reading of that shape: `vike_catalog::on_futures_lane` and `vike_secrets`' lane twin ask it.
#[must_use]
pub fn is_dated(symbol: &str) -> bool {
    symbol.split_once('_').is_some_and(|(pair, day)| !pair.is_empty() && is_delivery_day(day))
}

/// **Whether `yymmdd` is the delivery day a dated USER name ends in** (decision 0290's `_YYMMDD`): six digits on a
/// day the calendar has (2000 to 2099; `260231` and `260229` are none, as the venue lists no such contract, flag
/// DER-4). The ONE reading of that tail: [`is_dated`], `vike_catalog::is_inverse_contract` and
/// `vike_catalog::on_futures_lane` ask it.
#[must_use]
pub fn is_delivery_day(yymmdd: &str) -> bool {
    let number = |range: std::ops::Range<usize>| yymmdd.get(range)?.parse::<u32>().ok();
    yymmdd.len() == 6
        && yymmdd.bytes().all(|b| b.is_ascii_digit())
        && matches!((number(0..2), number(2..4), number(4..6)), (Some(year), Some(month), Some(day))
            if vike_utility::calendar::is_real_day(2000 + i64::from(year), month, day))
}

/// **The schedule the venue's commission table charges the instrument of a KEPT row** (the owner's law of
/// 2026-12-25: a symbol's commission is its row's, and no name is read): the row's venue and class pick the table row
/// (`row_commission_lane`), and a venue with one row for every class answers its bare row.
/// How often: once a symbol, at a run's or a book's build. Never per fill.
#[must_use]
pub fn commission_schedule_for_row(row: &vike_model::Instrument) -> vike_model::CommissionSchedule {
    let venue = row.venue.word();
    crate::commission_schedule_for(row_commission_lane(venue, row).unwrap_or(venue))
}

/// **The currency the MONEY AMOUNT of a kept row's table schedule is in, where the row NAMES one** (the owner's word
/// of 2026-12-27, «usd»; decision 0243's amendment of that date): the currency the venue documents the amount in,
/// beside [`commission_schedule_for_row`]'s schedule and never inside it (the schedule is a wire format). `ibkr-fx`'s
/// per-order minimum of 2.00 is DOLLARS, on a pair quoted in yen as on one quoted in dollars. `None` for every other
/// row: one with no money amount (a percent of value is the quote's money always), and ibkr's stock and futures rows,
/// whose amounts name no currency yet and are read in the quote's money as before.
///
/// A caller compares the answer with its account's and the symbol's quote currency once, as [`vike_model::Asset`]
/// numbers (`Asset::is_dollar` for the dollar coins), and where the amount is the account's money on a symbol quoted
/// in another it writes the schedule in quote money at each new rate (`vike_model::CommissionSchedule::in_quote`).
/// How often: once a symbol, at a run's or a book's build. Never per fill.
#[must_use]
pub fn commission_currency_for_row(row: &vike_model::Instrument) -> Option<vike_model::Asset> {
    (row_commission_lane(row.venue.word(), row) == Some(IBKR_FX_LANE))
        .then_some(vike_model::Asset::USD)
}

/// Whether `venue`'s commission table charges anything on its bare row: what decides whether a symbol with no kept
/// row is worth a warning (a venue whose table is free loses nothing with it).
/// How often: once a symbol, at a book's build, and only where its kept row is missing.
#[must_use]
pub fn commission_table_charges(venue: &str) -> bool {
    !matches!(crate::commission_schedule_for(venue), vike_model::CommissionSchedule::Free)
}

/// The table key ([`crate::commission_schedule_for`]'s lane) a KEPT `row`'s class prices at on `venue`, or `None`
/// where the venue has one row for every class (its bare row answers). Read off the row's [`vike_model::Contract`]
/// and nothing else of it but aster's two class facts, its quote ([`USD1_SETTLED_SUFFIX`]) and its
/// `underlyingSubType` ([`ASTER_STOCK_SUB_TYPES`]); the row's NAME is never read.
///
/// Which venues split, and by what:
/// - **binance, aster** (two exec lanes, [`spot_pair_lanes_for`]): a perpetual or a dated future is the futures
///   lane's row (`binance-perp`; aster's by contract class: `aster-perp`, `aster-perp-usd1`, `aster-perp-stock`), and
///   every other class the bare row, which is the SPOT schedule.
/// - **bybit, okx, hyperliquid**: a spot row is the spot key, every derivative the bare row (the perpetual schedule).
/// - **deribit**: a perpetual, a dated future and a future spread are `deribit-futures`, a spot pair `deribit-spot`,
///   and an option the bare row (the OPTIONS schedule).
/// - **ctrader**: an FX pair and a metal CFD are the bare row (the per-million commission), any other CFD
///   `ctrader-cfd` (free). **ibkr**: a forex pair `ibkr-fx`, a future `ibkr-futures`, a stock the bare row.
///
/// The HIP-3 builder-dex perpetuals (`XYZ:TSLAUSDC.P`) are NOT a row of their own: their schedule depends on the
/// deployer's growth mode, which only the venue's metadata states.
fn row_commission_lane<'a>(venue: &'a str, row: &vike_model::Instrument) -> Option<&'a str> {
    use vike_model::{Contract, ContractCfdUnderlying, ContractComboKind};
    let spot = matches!(row.contract, Contract::CryptoSpot);
    let future = matches!(row.contract, Contract::Perp(_) | Contract::Future(_));
    Some(match venue {
        "ctrader" => match &row.contract {
            Contract::Fx(_)
            | Contract::Cfd(vike_model::ContractCfd {
                underlying_kind: ContractCfdUnderlying::Metal,
                ..
            }) => venue,
            _ => CTRADER_CFD_LANE,
        },
        "ibkr" => match row.contract {
            Contract::Fx(_) => IBKR_FX_LANE,
            Contract::Future(_) => IBKR_FUTURES_LANE,
            _ => venue,
        },
        "bybit" if spot => BYBIT_SPOT_LANE,
        "okx" if spot => OKX_SPOT_LANE,
        "hyperliquid" if spot => HYPERLIQUID_SPOT_LANE,
        "bybit" | "okx" | "hyperliquid" => venue,
        "deribit" => match &row.contract {
            Contract::Combo(c) if c.kind == ContractComboKind::FutureSpread => DERIBIT_FUTURES_LANE,
            _ if future => DERIBIT_FUTURES_LANE,
            _ if spot => DERIBIT_SPOT_LANE,
            _ => venue,
        },
        // A dual-lane venue's bare row is its SPOT lane's schedule, so every class off the futures lane prices there.
        _ if !future && spot_pair_lanes_for(venue).lanes == SpotPairLanes::TwoExecLanes => venue,
        "binance" => "binance-perp",
        "aster" if row.quote.eq_ignore_ascii_case(USD1_SETTLED_SUFFIX) => "aster-perp-usd1",
        "aster" if row.underlying_sub_type.iter().any(|word| is_aster_stock_word(word)) => {
            ASTER_STOCK_LANE
        }
        "aster" => "aster-perp",
        _ => return None,
    })
}

/// The lane key of an aster STOCK perpetual (a share, an ETF or a commodity: `AAPLUSDT.P`, `SPYUSDT.P`,
/// `XAUUSDT.P`): 0.9 bps taker against the crypto perpetual's 4 (`crate::fees`' `commission_schedule_for`). Only its KEPT
/// row says so ([`ASTER_STOCK_SUB_TYPES`]); a name never does.
const ASTER_STOCK_LANE: &str = "aster-perp-stock";

/// The `underlyingSubType` words of aster's `exchangeInfo` that its commission page prices as a Stock Perpetual: the venue's
/// own tags, measured 2026-08-05 (`STOCK`, `ETF`, `Commodities`, and blends such as `STOCK+ETF`). A word is read
/// whole or as one part of a `+` blend, in any case.
const ASTER_STOCK_SUB_TYPES: [&str; 3] = ["STOCK", "ETF", "COMMODITIES"];

/// Whether one `underlyingSubType` word of an aster row names a Stock-Perpetual class ([`ASTER_STOCK_SUB_TYPES`]).
fn is_aster_stock_word(word: &str) -> bool {
    word.split('+')
        .any(|part| ASTER_STOCK_SUB_TYPES.iter().any(|w| w.eq_ignore_ascii_case(part.trim())))
}

/// How a venue spells a SPOT pair it lists beside its derivatives under ONE venue id: the venue fact the spot
/// readers take as a parameter (`crate::venue_caps`' `balance_is_wallet_cash`,
/// `vike_catalog::names_spot_pair`), so none of them spells one venue's rule and all of them read one rule. The
/// spelling is the venue BRIDGE's, and a test in that bridge holds its row to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotPairSpelling {
    /// A spot pair is the bare name, letters and digits (`BTCUSDT`), and every derivative is MARKED, decision 0290's
    /// user grammar: a perpetual by [`PERP_SUFFIX`] (`BTCUSDT.P`), a dated contract by the `_` before its delivery day
    /// (`ETHUSDT_261106`). The empty name (the bare-venue lookup) and another venue's spelling (`BTC-USDT`) are
    /// neither.
    Unmarked,
}

impl SpotPairSpelling {
    /// Whether `symbol` is spelled as a spot pair.
    pub fn names_spot(self, symbol: &str) -> bool {
        match self {
            SpotPairSpelling::Unmarked => {
                !symbol.is_empty() && symbol.bytes().all(|b| b.is_ascii_alphanumeric())
            }
        }
    }

    /// Whether `symbol` is spelled as one of the venue's DERIVATIVES. Not always "not spot": the empty name and another
    /// venue's spelling are neither.
    pub fn names_derivative(self, symbol: &str) -> bool {
        match self {
            SpotPairSpelling::Unmarked => symbol.ends_with(PERP_SUFFIX) || symbol.contains('_'),
        }
    }
}

/// A venue's SPOT book beside its derivatives under one venue id: how its bridge spells a spot pair. What a spot
/// pair is CHARGED is its kept row's ([`commission_schedule_for_row`]), never this spelling's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotPairRow {
    pub spelling: SpotPairSpelling,
}

/// The [`SpotPairRow`] of `venue`: one NAMED row per venue whose spot pair is told apart by a spelling of its own,
/// else `None`. binance's and aster's spot pair is the bare name beside a [`PERP_SUFFIX`] perpetual, so neither is a
/// row here.
pub fn spot_pair_row(venue: &str) -> Option<SpotPairRow> {
    match venue {
        // bybit: the pair `DOGEUSDT` beside `DOGEUSDT.P` and `ETHUSDT_261106` (decision 0290's user grammar; the bridge
        // reads a name's book off its kept row, `crates/bridges/bybit/src/instrument/class.rs`'s `venue_symbol`).
        // okx: the pair `BTCUSDT` (the venue's `BTC-USDT`) beside `BTCUSDT.P` and `BTCUSDT_261225` (the bridge signs
        // the kept row's instId).
        // hyperliquid: the pair `HYPEUSDC` beside the perpetual `BTCUSDC.P` and the builder-dex `XYZ:TSLAUSDC.P` (the
        // bridge reads a name's row off its universe, `crates/bridges/hyperliquid/src/instrument/symbology.rs`'s
        // `Symbology`).
        // deribit: the pair `BTCUSDC` (the venue's `BTC_USDC`) beside `BTCUSDC.P` and an option under the venue's own
        // name.
        "bybit" | "okx" | "hyperliquid" | "deribit" => {
            Some(SpotPairRow { spelling: SpotPairSpelling::Unmarked })
        }
        _ => None,
    }
}

/// How many EXEC lanes trade a venue's spot pairs and its derivatives under one venue id: the column beside
/// [`spot_pair_row`] for the two venues it has no row for, binance and aster, whose spot pair is the bare name beside a
/// [`PERP_SUFFIX`] perpetual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotPairLanes {
    /// Two exec lanes under one id: spot and the futures lane, an engine on ONE of them picked from the symbol it is
    /// mounted on (decision 0290's user grammar: a `.P` perpetual or a `_YYMMDD` dated contract is the futures lane,
    /// the bare pair spot), so the spot lane's book is not the futures lane's and the venue's one capability row is
    /// the UNION of both lanes.
    TwoExecLanes,
    /// One exec lane signs every class the venue lists under its id.
    OneExecLane,
}

/// One venue's [`SpotPairLanes`] and where it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotPairLanesRow {
    pub lanes: SpotPairLanes,
    /// Why, citing the adapter code (a `path`'s `symbol`, never a line number).
    pub why: &'static str,
}

/// The `why` of a venue whose spot pair beside its derivatives is a [`spot_pair_row`] row.
const ONE_LANE_WITH_A_SPOT_ROW: &str = "one exec lane signs the spot pair beside the derivatives, told apart by the \
     name's spelling (its `spot_pair_row`), so either holds a stop (`crates/vike-catalog/src/symbol.rs`'s \
     `spot_lane_holds_no_stop`)";

/// The `why` of a venue that lists no spot pair beside derivatives under one id.
const ONE_LANE: &str = "one exec lane signs every class the venue lists under its id: no spot pair stands beside a \
     derivative of the same name";

/// The dual-lane set: one NAMED row per roster venue, read wherever the set is asked for: `vike_catalog`'s
/// `spot_lane_holds_no_stop` (which spot engine holds no stop), the kept row's commission ([`commission_schedule_for_row`]: a dual-lane
/// venue prices every class off its futures lane at its bare row) and the tradehub's symbol admission. An unknown venue
/// string has one lane.
///
/// ⚠ NOT `crate::venue_caps`' `balance_is_wallet_cash`, whose `"binance" | "aster"` arm happens to name the same two
/// venues: it is a MEASURED membership (each venue's perpetual balance read from its reconcile parser), and a venue
/// joins it by its own measured arm, never by having two lanes. Reading this column there would adopt an unmeasured
/// balance as wallet cash beside an open position.
#[must_use]
pub fn spot_pair_lanes_for(venue: &str) -> SpotPairLanesRow {
    const fn row(lanes: SpotPairLanes, why: &'static str) -> SpotPairLanesRow {
        SpotPairLanesRow { lanes, why }
    }
    match venue {
        "binance" => row(
            SpotPairLanes::TwoExecLanes,
            "`crates/bridges/binance/src/adapter.rs`'s `VenueAdapterBinance` routes on the engine symbol (its `.P` \
             routing: a `.P` name the USDⓈ-M or COIN-M perp lane, anything else spot)",
        ),
        "aster" => row(
            SpotPairLanes::TwoExecLanes,
            "the binance family's `.P` routing: a `.P` symbol is the perp client \
             (`crates/bridges/aster/src/execution/mod.rs`'s `VenueRestAsterPerp`), anything else spot",
        ),
        "bybit" | "okx" | "hyperliquid" | "deribit" => {
            row(SpotPairLanes::OneExecLane, ONE_LANE_WITH_A_SPOT_ROW)
        }
        "oanda" | "ig" | "fxcm" | "dukascopy" | "polymarket" | "ibkr" | "ctrader" | "alpaca" => {
            row(SpotPairLanes::OneExecLane, ONE_LANE)
        }
        // vike:new-venue:row "{venue}" => row(SpotPairLanes::OneExecLane, ONE_LANE), // TODO(new-venue: {venue}): two exec lanes under one id?
        _ => row(SpotPairLanes::OneExecLane, "not a roster venue"),
    }
}

/// The settlement asset that puts an aster perp on its own commission row: the QUOTE of its kept row.
///
/// Aster charges three different taker rates on ONE perp order API, split by contract class — a
/// live sweep of the venue's own `GET /fapi/v3/commissionRate` across 17 symbols on 2026-08-05
/// found crypto at 4 bps, equity/ETF/commodity at 0.9 bps and USD1-settled at 0.5 bps (see
/// `crate::fees`' `commission_schedule_for` for the full table and its sourcing).
///
/// Both cheaper classes are the KEPT row's to say, never a name's: the USD1 class is the row's quote (`BTCUSD1`
/// settles in USD1, `BTCUSDT` in USDT), and the equity class is the venue's `exchangeInfo` `underlyingSubType`
/// the row carries (`vike_model::Instrument::underlying_sub_type`, [`ASTER_STOCK_SUB_TYPES`]), never a dated
/// membership list.
///
/// ⚠ Compared with the row's QUOTE, whole, and only on a perpetual's or a dated future's row: `USD1USDT` is
/// USDT-settled with USD1 as the BASE asset and keeps the crypto row, and a SPOT pair quoted in USD1 keeps the spot
/// row. `an_aster_usd1_row_is_its_quote_never_its_base` and `a_kept_rows_venue_and_class_pick_its_table_row` (in
/// `commission_lane_tests`) are the pins. (The name says SUFFIX from when a symbol's name was read for it.)
const USD1_SETTLED_SUFFIX: &str = "USD1";

#[path = "commission_lane_tests.rs"]
#[cfg(test)]
mod commission_lane_tests;
