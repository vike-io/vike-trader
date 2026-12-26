//! **The account's instrument list, as the JForex sidecar states it at its login**: the `instruments` line
//! (`crates/bridges/dukascopy/jforex-bridge/src/main/java/vike/jforex/InstrumentList.java`), one [`JforexInstrument`] per
//! instrument `IClient.getAvailableInstruments()` returns, with the figures the SDK holds for it from the login's own
//! properties (the server's pip, which overrides the SDK's predefined one; the venue's group; its amount per contract).
//! The sidecar writes it just before its `ready`. Nothing here is compiled in (owner 2026-11-13, "remove all hardcoded
//! symbols"): the exec reader keeps the latest
//! statement on the process's bus (`crate::feed::QuoteBus::instrument_list`), every reader of a grid, a class or a
//! conversion pair takes it from there, and the gatewayhub's catalog hands the same rows to the datahub, which keeps them
//! as `<project>/instruments/dukascopy.json` (`crate::catalog`).
//!
//! **What a row is, and is not.**
//! - `pip_value`, `pip_scale` and `tick_scale` are the login's (the SDK's tick scale is its pip scale plus one, for every
//!   instrument): [`JforexInstrument::tick_size`] is the price grid.
//! - The SDK's minimum, increment and maximum at login are its CLASS constants, not the venue's, so the line carries none:
//!   a metal's or a CFD's sizes are its `terms` line, read once it is subscribed (`crate::instrument::terms`), and a
//!   currency pair's are the sidecar's own floor (`crate::instrument::any_symbol::SIDECAR_MIN_UNITS`).
//! - [`JforexInstrument::point_value`] is the point value of the instrument's `.bi5` history: `10^tick_scale`, measured
//!   on one decoded hour per class (the measurement is `crates/bridges/dukascopy/tests/bi5_agrees_with_the_bridge.rs`'s
//!   live probe; no source states it).
//! - The list is the ACCOUNT's (the demo account's login of 2026-11-13 listed 905), not the public catalogue: a name it
//!   lacks is refused at the door in words, like an unknown symbol.

use serde::{Deserialize, Serialize};
use vike_math::powers::power_of_ten;

/// The SDK's `IFinancialInstrument.Type`, as the line spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum InstrumentType {
    Forex,
    Metal,
    Cfd,
}

/// The venue's group of the coins (`IInstrumentGroup.CRYPTO_CURR`): a coin is refused at the door whatever the SDK
/// types it (`crate::instrument::any_symbol`).
pub const GROUP_COIN: &str = "CRYPTO_CURR";

/// One instrument of the account's list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JforexInstrument {
    /// The wire spelling (`OrderMap.canonicalSymbol`): six letters for a currency or metal pair (`EURUSD`), the SDK's
    /// slashed name for every other instrument (`COPPER.CMD/USD`).
    pub symbol: String,
    /// The SDK's slashed name, `Instrument.toString()`: `EUR/USD`, `USA500.IDX/USD`.
    pub pair: String,
    /// The SDK's type.
    #[serde(rename = "type")]
    pub kind: InstrumentType,
    /// The venue's group (`IInstrumentGroup.getName()`: `FX_MAJOR`, `FX_CROSS`, `FX_METAL`, `CRYPTO_CURR`, `STK_CASH`,
    /// `ETF`, `IDX_CASH`, `COM_SPOT`, `BONDS`); empty when the SDK states none.
    #[serde(default)]
    pub group: String,
    /// One pip in price units, the login's (`getPipValue`).
    pub pip_value: f64,
    /// `getPipScale`.
    pub pip_scale: u32,
    /// `getTickScale`: the price step is `10^-tick_scale`.
    pub tick_scale: u32,
    /// How much of the underlying one contract is, the login's `commoditiesPerContract` (`getAmountPerContract`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_contract: Option<f64>,
    /// The leverage the venue allows on it (`getLeverageUse`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leverage: Option<f64>,
    /// The instrument's country (`getCountry`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// The venue's description (`getDescription`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl JforexInstrument {
    /// The price step, `10^-tick_scale` (`0.00001` for EUR/USD): the `f64` nearest the decimal, the literal's bits
    /// (`vike_math::powers::power_of_ten`). `NaN` past a tick scale of 22, where no `f64` is the step.
    pub fn tick_size(&self) -> f64 {
        i32::try_from(self.tick_scale).ok().and_then(|k| power_of_ten(-k)).unwrap_or(f64::NAN)
    }

    /// The point value of the instrument's `.bi5` prices: a record's integer price divided by it is the price,
    /// `10^tick_scale` (100,000 for EUR/USD, 1,000 for USD/JPY and XAU/USD), `NaN` past 22. See the module doc for how
    /// it was measured.
    pub fn point_value(&self) -> f64 {
        i32::try_from(self.tick_scale).ok().and_then(power_of_ten).unwrap_or(f64::NAN)
    }

    /// The name the keyless `.bi5` datafeed files the instrument under: the SDK's name with no slash and no dot
    /// (`EURUSD`, `USA500IDXUSD`), which is also the SDK's enum-style name of a CFD. The rule is the catalog's
    /// (`vike_catalog::bi5_dataset_name`), the one the datahub's `.bi5` import finds a dataset's row by.
    pub fn history_name(&self) -> String {
        vike_catalog::bi5_dataset_name(&self.pair)
    }

    /// The currency the price is quoted in, read off the SDK's name (`USD` for `EUR/USD`, `GBX` for `LSE.GB/GBX`).
    pub fn quote(&self) -> &str {
        self.pair.rsplit('/').next().unwrap_or_default()
    }

    /// Whether the venue lists it as a coin ([`GROUP_COIN`]).
    pub fn is_coin(&self) -> bool {
        self.group == GROUP_COIN
    }
}

/// Why there is no list to read (no sidecar has stated one in this process: no dukascopy account has logged in since this
/// gatewayhub started, or its jar predates the list), as the one line that says what to do (`vike_bi5::NO_INSTRUMENT_LIST`).
#[must_use]
pub fn not_listed() -> String {
    format!("dukascopy: {}", vike_bi5::NO_INSTRUMENT_LIST)
}

/// **The point value of `symbol`'s `.bi5` history** (the datafeed's name, `EURUSD` or `USA500IDXUSD`, any case), from
/// its row of the account's list, or the sentence for why there is none. Nothing is assumed for a name the list lacks:
/// the vendor warns that a scale applied to the wrong instrument gives wrong prices with no error raised.
///
/// ONE rule with the datahub's archive import (`crates/vike-datahub/src/import/formats.rs`'s `DukascopyBi5::row_of`),
/// over the same facts: the list in the form the datahub keeps it (`crate::catalog::kept_rows`), the row
/// `vike_catalog::bi5_dataset_row` finds for the dataset's name, and its `properties.tick_size` through
/// `vike_bi5::Bi5PriceScale::from_tick_size`. A kept row whose step is no power of ten scales neither lane.
///
/// # Errors
/// The name is not on the list, or its row states no usable price step.
pub fn history_point_value(
    rows: &[JforexInstrument],
    symbol: &str,
) -> Result<f64, crate::refusals::RefusalDukascopyHistory> {
    let name = symbol.trim().to_ascii_uppercase();
    let kept = crate::catalog::kept_rows(rows);
    let scale = vike_catalog::bi5_dataset_row(&kept, &name)
        .and_then(|row| vike_bi5::Bi5PriceScale::from_tick_size(&name, row.properties.tick_size));
    match scale {
        Some(scale) => Ok(f64::from(scale.point_value())),
        None => {
            Err(crate::refusals::RefusalDukascopyHistory::NotOnList { name, count: rows.len() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::listed;

    #[test]
    fn the_line_shape_parses_and_round_trips() {
        let line = r#"{"symbol":"COPPER.CMD/USD","pair":"COPPER.CMD/USD","type":"CFD","group":"COM_SPOT","pip_value":0.001,"pip_scale":3,"tick_scale":4,"per_contract":1.0,"leverage":10.0,"country":"US","description":"Copper","future":1}"#;
        let row: JforexInstrument = serde_json::from_str(line).expect("a row");
        assert_eq!(
            (row.kind, row.group.as_str(), row.tick_size(), row.point_value()),
            (InstrumentType::Cfd, "COM_SPOT", 0.0001, 10_000.0)
        );
        assert_eq!((row.history_name().as_str(), row.quote()), ("COPPERCMDUSD", "USD"));
        let back: JforexInstrument =
            serde_json::from_str(&serde_json::to_string(&row).expect("encodes")).expect("parses");
        assert_eq!(back, row);
        // only the figures every instrument has are required: a row with no group, contract or text still reads
        let bare = r#"{"symbol":"EURUSD","pair":"EUR/USD","type":"FOREX","pip_value":0.0001,"pip_scale":4,"tick_scale":5}"#;
        let bare: JforexInstrument = serde_json::from_str(bare).expect("a bare row");
        assert_eq!((bare.group.as_str(), bare.per_contract, bare.is_coin()), ("", None, false));
    }

    /// Every key this reader takes is one the Java writes (`InstrumentList.java`, read at run time: the public mirror ships
    /// no `jforex-bridge/` sources a test may `include_str!`), and a checkout without it says so.
    #[test]
    fn every_key_the_reader_takes_is_one_the_java_writes() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("jforex-bridge/src/main/java/vike/jforex/InstrumentList.java");
        let Ok(java) = std::fs::read_to_string(&path) else {
            eprintln!("SKIPPED: {} is not in this checkout", path.display());
            return;
        };
        for key in [
            "instruments",
            "symbol",
            "pair",
            "type",
            "group",
            "pip_value",
            "pip_scale",
            "tick_scale",
            "per_contract",
            "leverage",
            "country",
            "description",
        ] {
            assert!(
                java.contains(&format!("\"{key}\"")),
                "{} never writes `{key}`",
                path.display()
            );
        }
    }

    #[test]
    fn a_row_states_a_consistent_grid() {
        for r in listed().iter() {
            assert_eq!(
                r.tick_scale,
                r.pip_scale + 1,
                "{}: the SDK derives the tick scale from the pip",
                r.pair
            );
            let pip = power_of_ten(-(r.pip_scale as i32)).unwrap_or(f64::NAN);
            assert_eq!(r.pip_value, pip, "{}: pip_value is 10^-pip_scale", r.pair);
            assert!((r.point_value() * r.tick_size() - 1.0).abs() < 1e-12, "{}", r.pair);
        }
    }

    #[test]
    fn spot_values_of_the_recorded_list() {
        let rows = listed();
        let t = |s: &str| {
            rows.iter()
                .find(|i| i.symbol == s)
                .map(|i| (i.tick_size(), i.pip_value, i.point_value()))
        };
        assert_eq!(t("EURUSD"), Some((0.00001, 0.0001, 100_000.0)));
        assert_eq!(t("USDJPY"), Some((0.001, 0.01, 1_000.0)));
        assert_eq!(t("XAUUSD"), Some((0.001, 0.01, 1_000.0)));
        assert_eq!(t("EURHUF"), Some((0.001, 0.01, 1_000.0)));
        assert_eq!(t("EURCZK"), Some((0.0001, 0.001, 10_000.0)));
        // CORRECTED: the committed SDK table had EUR/THB at pip 0.001 (tick 0.0001); the server states 0.01, and the SDK
        // overrode it at the login of 2026-11-13 ("Received pip value is different than predefined").
        assert_eq!(t("EURTHB"), Some((0.001, 0.01, 1_000.0)));
        assert_eq!(t("GBPNOK"), None, "not on the recorded list");
    }

    #[test]
    fn the_history_point_value_is_the_rows_and_a_name_off_the_list_is_refused() {
        let rows = listed();
        assert_eq!(history_point_value(&rows, "EURUSD"), Ok(100_000.0));
        assert_eq!(history_point_value(&rows, "usdjpy"), Ok(1_000.0));
        assert_eq!(history_point_value(&rows, "USA500IDXUSD"), Ok(1_000.0));
        assert_eq!(history_point_value(&rows, "COPPERCMDUSD"), Ok(10_000.0));
        assert_eq!(
            history_point_value(&rows, "GBPNOK"),
            Err(crate::refusals::RefusalDukascopyHistory::NotOnList {
                name: "GBPNOK".to_string(),
                count: rows.len()
            })
        );
        assert!(history_point_value(&[], "EURUSD").is_err(), "no list, no scale");
    }

    /// **The point value is the KEPT row's step, by the archive import's rule** (DUK-6): for every listed row it is
    /// `Bi5PriceScale::from_tick_size` of the row the datahub keeps (`kept_rows`' `properties.tick_size`), and a row whose
    /// step that rule cannot scale (a tick scale past nine) scales neither lane, where the HTTP lane used to take
    /// `10^tick_scale` on its own.
    #[test]
    fn the_point_value_is_the_kept_rows_step_by_the_imports_rule() {
        let rows = listed();
        for (row, kept) in rows.iter().zip(crate::catalog::kept_rows(&rows)) {
            let scale =
                vike_bi5::Bi5PriceScale::from_tick_size(&row.pair, kept.properties.tick_size)
                    .unwrap_or_else(|| panic!("{}: a listed step is a power of ten", row.pair));
            assert_eq!(
                history_point_value(&rows, &row.history_name()),
                Ok(f64::from(scale.point_value())),
                "{}",
                row.pair
            );
        }
        let mut odd = rows.iter().find(|r| r.symbol == "EURUSD").expect("EURUSD").clone();
        odd.tick_scale = 10;
        assert!(
            history_point_value(std::slice::from_ref(&odd), "EURUSD").is_err(),
            "a step the import refuses is refused here too"
        );
    }

    /// **Every price signed on a dukascopy symbol's DATAHUB grid passes the sidecar's pip snap UNCHANGED** (decision
    /// 0337): the kept row's tick is `10^-tick_scale`, the scale the sidecar's old `onGrid` (`setScale(tick_scale,
    /// HALF_EVEN)`) put a price on, and a price put on the lent grid is written in at most `tick_scale` decimals (the
    /// shortest form serde writes and Java's `Double.toString` reads back), so that snap had nothing left to round and
    /// is gone. Every listed row; a limit's price, a stop's trigger and a stop-limit's both, either side, and a modify's
    /// new price and trigger; each asked a fraction of a tick off the grid, within the 15 significant digits an `f64`
    /// holds exactly. (A plain limit has no trigger: the gate leaves one as stated, and the sidecar reads none.)
    #[test]
    fn every_price_signed_on_the_kept_grid_is_already_on_the_sidecars_scale() {
        use vike_bridge_core::grid_cell::{GridBookLent, lender_of};
        use vike_model::{OrderRequest, OrderType};

        let decimals = |p: f64| p.to_string().split_once('.').map_or(0, |(_, f)| f.len());
        let rows = listed();
        for (row, kept) in rows.iter().zip(crate::catalog::kept_rows(&rows)) {
            let scale = row.tick_scale as usize;
            let tick = kept.properties.tick_size;
            assert_eq!(tick, row.tick_size(), "{}: the kept tick is the pip's tenth", row.pair);
            let mut grids = GridBookLent::new(Some(lender_of(kept.properties)));
            for base in [0.123_456_789_f64, 1.083_337_7, 151.237_77, 2_345.678_9, 41_234.567_8] {
                let whole = base.log10().floor().max(0.0) as usize + 1;
                if whole + scale > 15 {
                    continue;
                }
                for off in [-0.73, -0.5, -0.27, 0.0, 0.27, 0.5, 0.73] {
                    let asked = base + off * tick;
                    for order_type in [OrderType::Limit, OrderType::Stop, OrderType::StopLimit] {
                        for side in [1, -1] {
                            // A limit's price, a stop's trigger, and a stop-limit's both (its trigger and its limit).
                            let triggered = order_type != OrderType::Limit;
                            let priced = order_type != OrderType::Stop;
                            let mut order = OrderRequest {
                                symbol: row.symbol.as_str().into(),
                                side,
                                qty: 1.0,
                                order_type: order_type.clone(),
                                price: priced.then_some(asked),
                                trigger_price: triggered.then_some(asked),
                                ..Default::default()
                            };
                            let asked_order = order.clone();
                            grids.put_on_grid(&mut order).expect("a lent grid");
                            // A modify's new price (a stop's IS its trigger) and, of a triggered kind, its trigger.
                            let (_, price, trigger) = grids
                                .modified_on_grid(
                                    &asked_order,
                                    None,
                                    Some(asked),
                                    triggered.then_some(asked),
                                )
                                .expect("a lent grid");
                            for signed in [order.price, order.trigger_price, price, trigger]
                                .into_iter()
                                .flatten()
                            {
                                assert!(
                                    decimals(signed) <= scale,
                                    "{} {order_type:?} {side}: {asked} signed as {signed}, past {scale} decimals",
                                    row.pair
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
