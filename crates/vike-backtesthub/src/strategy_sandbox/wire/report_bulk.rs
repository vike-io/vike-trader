//! **A single backtest's bulk on the child pipe, in typed columns** (the 12-18 result-columns spec's design A1, the
//! owner's yes of 2026-12-18): what a report carries row by row is taken off it in the child and crosses BESIDE it in
//! the same frame ([`ReportBulk`], in `super::ChildFrame::Report` and `super::ChildFrame::StudioRun`), and the parent
//! puts it back, so everything after the relay holds the very report an in-process run makes. Its closed rows
//! (`TradingResults::closed_trades`' list, fourteen named fields a row as msgpack) cross as ONE `bin` of
//! [`closed_columns`]; a whole run's trade ledger (`BacktestReportWire::trade_ledger`) as a run's trades already do
//! (`super::trade_columns`), its schema and count beside. A summarized run's saved run sends NO ledger: the parent
//! makes it from the trades the run's held parts carried (`crate::strategy_sandbox`'s `hold_from_child`).
//!
//! The columns are this pipe's alone: the hub answers its client the report it always answered, so no client
//! protocol moves. ⚠ Their bytes are the UNTRUSTED child's: every count is checked against the bytes before anything
//! is allocated for it, every string is UTF-8, every index names its dictionary's entry, and nothing is left over,
//! else the frame is refused (the relay stops the child), never read short.

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer, ser};
use vike_backtesthub_client::job::RunPhasesWire;
use vike_backtesthub_client::report::{ReportKindWire, ReportWire};
use vike_model::Trade;
use vike_runs::RunTrades;
use vike_trade_ledger::TradeClosedEntry;

/// **The bulk of one single backtest's report** (the module doc): its closed rows and its trade ledger, each `bin`s
/// inside the NAMED frame that carries the report beside it.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct ReportBulk {
    /// The report's closed rows (`TradingResults::closed_trades`' `trades`), in their order.
    #[serde(with = "closed_columns")]
    pub(crate) closed: Vec<TradeClosedEntry>,
    /// A whole run's trade ledger; `None` for a report that carried none and for a summarized run's saved run.
    #[serde(with = "ledger_columns")]
    pub(crate) ledger: Option<RunTrades>,
    /// No part of the report, but up beside it the same way: how long the child's run's phases took, which the parent
    /// records into its job, never into the report (`crate::backtesthub_server::jobs::record_phases`).
    #[serde(default)]
    pub(crate) phases: Option<RunPhasesWire>,
}

impl ReportBulk {
    /// `report`'s closed rows and trade ledger, taken off it (a block's list left empty, the ledger `None`). Any report
    /// but a single backtest's carries neither: nothing.
    pub(crate) fn take_from(report: &mut ReportWire) -> Self {
        let ReportKindWire::Backtest(single) = &mut report.kind else { return Self::default() };
        let closed = single.results.closed_trades.as_mut().map(|c| std::mem::take(&mut c.trades));
        Self {
            closed: closed.unwrap_or_default(),
            ledger: single.trade_ledger.take(),
            phases: None,
        }
    }

    /// Put this bulk back on `report`, [`Self::take_from`]'s inverse. Refused, `report` left as it came, when it has no
    /// place for it: closed rows for a report with no closed-trade block, or any bulk for a report of another kind. Its
    /// phases are no part of the report: the relay took them first.
    pub(crate) fn put_back(self, report: &mut ReportWire) -> Result<(), String> {
        let Self { closed, ledger, phases: _ } = self;
        let ReportKindWire::Backtest(single) = &mut report.kind else {
            if closed.is_empty() && ledger.is_none() {
                return Ok(());
            }
            // not-a-refusal: a frame from the child (one build's other half) that does not add up, the relay's stop
            return Err("a report's bulk beside a report that is no single backtest's".to_string());
        };
        match single.results.closed_trades.as_mut() {
            Some(block) => block.trades = closed,
            None if closed.is_empty() => {}
            None => {
                // not-a-refusal: as above
                return Err("closed rows beside a report with no closed-trade block".to_string());
            }
        }
        single.trade_ledger = ledger;
        Ok(())
    }
}

/// A run's trade ledger as its schema, its trades in `super::trade_columns` and the count the run closed, or `nil`.
mod ledger_columns {
    use super::{Deserialize, Deserializer, RunTrades, Serialize, Serializer, Trade};

    /// Borrowed trades written as their columns.
    struct Columns<'a>(&'a [Trade]);

    impl Serialize for Columns<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            super::super::trade_columns::serialize(self.0, s)
        }
    }

    /// Trades read from their columns.
    struct Read(Vec<Trade>);

    impl<'de> Deserialize<'de> for Read {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            super::super::trade_columns::deserialize(d).map(Read)
        }
    }

    pub(super) fn serialize<S: Serializer>(
        ledger: &Option<RunTrades>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        ledger.as_ref().map(|l| (l.schema, Columns(&l.trades), l.source_len)).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<RunTrades>, D::Error> {
        let ledger = Option::<(u32, Read, usize)>::deserialize(d)?;
        Ok(ledger.map(|(schema, Read(trades), source_len)| RunTrades {
            schema,
            trades,
            source_len,
        }))
    }
}

/// **A report's closed rows as ONE `bin` of typed columns**, little-endian: the count (`u64`); `side` (`i32` each);
/// then eight bytes a row in one column each, in this order: `entry_timestamp`, `exit_timestamp` (`i64`),
/// `entry_price`, `exit_price`, `qty`, `net`, `net_percent`, `runup`, `drawdown`, `cum_net` (every bit of the `f64`,
/// a NaN's too), `bars` (`u64`); then the `symbol` column and the `tag` column, each a DICTIONARY: how many distinct
/// values (`u32`), each one's byte length (`u32`), all their UTF-8 bytes in first-seen order, then each row's index
/// into them, as WIDE as the dictionary needs: none at all for one value (a run of one symbol, every tag empty), one
/// byte up to 256, two up to 65,536, else four.
pub(crate) mod closed_columns {
    use super::{Deserializer, Serializer, TradeClosedEntry, Visitor, de, ser};

    /// The fixed bytes of one row: its side and eleven eight-byte values.
    const FIXED: usize = 4 + 11 * 8;

    pub(crate) fn serialize<S: Serializer>(
        rows: &[TradeClosedEntry],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&encode(rows).map_err(ser::Error::custom)?)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<TradeClosedEntry>, D::Error> {
        struct Columns;
        impl Visitor<'_> for Columns {
            type Value = Vec<TradeClosedEntry>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a bin of closed-row columns")
            }
            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                decode(bytes).map_err(E::custom)
            }
        }
        d.deserialize_bytes(Columns)
    }

    /// The width of a dictionary's indices: none for at most one value, else the fewest bytes that name every one.
    fn width(values: usize) -> usize {
        match values {
            0 | 1 => 0,
            2..=0x100 => 1,
            0x101..=0x1_0000 => 2,
            _ => 4,
        }
    }

    /// One column of strings as its dictionary: each distinct value once, in first-seen order, and each row's index.
    struct Dictionary<'a> {
        values: Vec<&'a str>,
        at: Vec<u32>,
    }

    impl<'a> Dictionary<'a> {
        /// The dictionary of `column`'s `rows` values. A row that repeats the row before it (a run of one symbol, a
        /// tag left empty) is named without a lookup.
        fn of(column: impl Iterator<Item = &'a str>, rows: usize) -> Result<Self, String> {
            let mut values: Vec<&'a str> = Vec::new();
            let mut index: std::collections::HashMap<&'a str, u32> =
                std::collections::HashMap::new();
            let mut at = Vec::with_capacity(rows);
            let mut last: Option<(&'a str, u32)> = None;
            for value in column {
                let k = match last {
                    Some((seen, k)) if seen == value => k,
                    _ => {
                        let k = match index.get(value) {
                            Some(k) => *k,
                            None => {
                                let k = u32::try_from(values.len())
                                    // not-a-refusal: 2^32 distinct strings is no run's (one build's two halves)
                                    .map_err(|_| "closed rows of over 2^32 distinct strings")?;
                                values.push(value);
                                index.insert(value, k);
                                k
                            }
                        };
                        last = Some((value, k));
                        k
                    }
                };
                at.push(k);
            }
            Ok(Self { values, at })
        }

        /// The bytes it adds to a body.
        fn len(&self) -> usize {
            4 + self.values.iter().map(|v| 4 + v.len()).sum::<usize>()
                + self.at.len() * width(self.values.len())
        }

        /// Written onto `out` (the module doc's layout).
        fn write(&self, out: &mut Vec<u8>) -> Result<(), String> {
            out.extend_from_slice(&(self.values.len() as u32).to_le_bytes());
            for value in &self.values {
                let len = u32::try_from(value.len())
                    // not-a-refusal: a string of 4 GiB is no run's (one build's two halves)
                    .map_err(|_| "a closed row's string of 4 GiB")?;
                out.extend_from_slice(&len.to_le_bytes());
            }
            self.values.iter().for_each(|v| out.extend_from_slice(v.as_bytes()));
            match width(self.values.len()) {
                0 => {}
                1 => out.extend(self.at.iter().map(|k| *k as u8)),
                2 => self.at.iter().for_each(|k| out.extend_from_slice(&(*k as u16).to_le_bytes())),
                _ => self.at.iter().for_each(|k| out.extend_from_slice(&k.to_le_bytes())),
            }
            Ok(())
        }
    }

    /// `rows` as their columns (this module's doc).
    pub(crate) fn encode(rows: &[TradeClosedEntry]) -> Result<Vec<u8>, String> {
        let symbols = Dictionary::of(rows.iter().map(|r| r.symbol.as_str()), rows.len())?;
        let tags = Dictionary::of(rows.iter().map(|r| r.tag.as_str()), rows.len())?;
        let mut out = Vec::with_capacity(8 + rows.len() * FIXED + symbols.len() + tags.len());
        out.extend_from_slice(&(rows.len() as u64).to_le_bytes());
        rows.iter().for_each(|r| out.extend_from_slice(&r.side.to_le_bytes()));
        let words: [fn(&TradeClosedEntry) -> [u8; 8]; 11] = [
            |r| r.entry_timestamp.to_le_bytes(),
            |r| r.exit_timestamp.to_le_bytes(),
            |r| r.entry_price.to_le_bytes(),
            |r| r.exit_price.to_le_bytes(),
            |r| r.qty.to_le_bytes(),
            |r| r.net.to_le_bytes(),
            |r| r.net_percent.to_le_bytes(),
            |r| r.runup.to_le_bytes(),
            |r| r.drawdown.to_le_bytes(),
            |r| r.cum_net.to_le_bytes(),
            |r| (r.bars as u64).to_le_bytes(),
        ];
        for word in words {
            rows.iter().for_each(|r| out.extend_from_slice(&word(r)));
        }
        symbols.write(&mut out)?;
        tags.write(&mut out)?;
        Ok(out)
    }

    /// The first `len` bytes of `rest`, which then starts after them; `None` when it holds fewer.
    fn take<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
        let (head, tail) = rest.split_at_checked(len)?;
        *rest = tail;
        Some(head)
    }

    /// A dictionary read back: its values and each of `rows` rows' index into them, every index checked.
    fn read_dictionary(rest: &mut &[u8], rows: usize) -> Result<(Vec<String>, Vec<u32>), String> {
        // not-a-refusal: garbled columns from the child (one build's other half), the relay's stop
        let short = || "closed-row columns whose dictionary runs past their end".to_string();
        let count = take(rest, 4).ok_or_else(short)?;
        let values = u32::from_le_bytes(count.try_into().map_err(|_| short())?) as usize;
        // The lengths fit before one is read, then the text they add up to.
        let lens = values.checked_mul(4).and_then(|len| take(rest, len)).ok_or_else(short)?;
        let lens = lens.as_chunks::<4>().0.iter().map(|len| u32::from_le_bytes(*len) as usize);
        let text: usize = lens.clone().try_fold(0_usize, usize::checked_add).ok_or_else(short)?;
        let mut text = take(rest, text).ok_or_else(short)?;
        let values: Vec<String> = lens
            .map(|len| {
                let bytes = take(&mut text, len).ok_or_else(short)?;
                std::str::from_utf8(bytes)
                    .map(str::to_string)
                    // not-a-refusal: as above
                    .map_err(|e| format!("a closed row's string is not UTF-8: {e}"))
            })
            .collect::<Result<_, String>>()?;
        let wide = width(values.len());
        let indices = rows.checked_mul(wide).and_then(|len| take(rest, len)).ok_or_else(short)?;
        let at: Vec<u32> = match wide {
            0 => vec![0; rows],
            1 => indices.iter().map(|k| u32::from(*k)).collect(),
            2 => indices
                .as_chunks::<2>()
                .0
                .iter()
                .map(|k| u32::from(u16::from_le_bytes(*k)))
                .collect(),
            _ => indices.as_chunks::<4>().0.iter().map(|k| u32::from_le_bytes(*k)).collect(),
        };
        if rows > 0 && at.iter().any(|k| *k as usize >= values.len()) {
            // not-a-refusal: as above
            return Err(format!("a closed row's index names none of {} strings", values.len()));
        }
        Ok((values, at))
    }

    /// The rows [`encode`] wrote into `bytes`, or why `bytes` are not exactly that.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<TradeClosedEntry>, String> {
        // not-a-refusal: garbled columns from the child (one build's other half), the relay's stop
        let short = || format!("closed-row columns cut short ({} bytes)", bytes.len());
        let mut rest = bytes;
        let count = take(&mut rest, 8).ok_or_else(short)?;
        let n = usize::try_from(u64::from_le_bytes(count.try_into().map_err(|_| short())?))
            .map_err(|_| short())?;
        // Every fixed column fits before one is read, so `n` allocates nothing the bytes do not hold.
        if n.checked_mul(FIXED).is_none_or(|fixed| fixed > rest.len()) {
            return Err(short());
        }
        let sides = take(&mut rest, n * 4).ok_or_else(short)?.as_chunks::<4>().0;
        let mut words: [&[[u8; 8]]; 11] = [&[]; 11];
        for column in &mut words {
            *column = take(&mut rest, n * 8).ok_or_else(short)?.as_chunks::<8>().0;
        }
        let (symbols, symbol_at) = read_dictionary(&mut rest, n)?;
        let (tags, tag_at) = read_dictionary(&mut rest, n)?;
        if !rest.is_empty() {
            // not-a-refusal: as above
            return Err(format!("closed-row columns with {} bytes past their end", rest.len()));
        }
        let [entry_ts, exit_ts, entry, exit, qty, net, net_percent, runup, drawdown, cum_net, bars] =
            words;
        let (int, float) = (i64::from_le_bytes, f64::from_le_bytes);
        (0..n)
            .map(|k| {
                let bars = usize::try_from(u64::from_le_bytes(bars[k]))
                    // not-a-refusal: as above
                    .map_err(|_| "a closed row's bars past this platform's usize".to_string())?;
                Ok(TradeClosedEntry {
                    symbol: symbols[symbol_at[k] as usize].clone(),
                    tag: tags[tag_at[k] as usize].clone(),
                    side: i32::from_le_bytes(sides[k]),
                    entry_timestamp: int(entry_ts[k]),
                    exit_timestamp: int(exit_ts[k]),
                    entry_price: float(entry[k]),
                    exit_price: float(exit[k]),
                    qty: float(qty[k]),
                    net: float(net[k]),
                    net_percent: float(net_percent[k]),
                    runup: float(runup[k]),
                    drawdown: float(drawdown[k]),
                    cum_net: float(cum_net[k]),
                    bars,
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "report_bulk_tests.rs"]
mod report_bulk_tests;
