//! **NSE (India)'s daily cash-market archive, the "bhavcopy": a data PROVIDER, never a venue** (the word `nse`,
//! `vike_model::DataProvider::Nse`, wire code `0x106`). No `Venue::Nse`, no bridge, no order path. This module is
//! the provider's decoder half and its refusals; the fetch, the ingest into the store, the datahub row and the CLI
//! follow in later pull requests, and until a deploy carries the word to every reader NO `nse` series may be
//! written (an older binary fails a whole reply that holds an origin code it does not know).
//!
//! # What the archive is (measured from the CI box on 2026-12-21; NSE answers 403 to the dev box)
//!
//! One zip per calendar day on `nsearchives.nseindia.com`, holding one `.csv` of every security that traded on the
//! cash market that day, in two shapes ([`bhavcopy::BhavcopyFormat`]):
//!
//! - **`Cm`**, the old `cmDDMONYYYYbhav.csv`: `SYMBOL,SERIES,OPEN,HIGH,LOW,CLOSE,LAST,PREVCLOSE,TOTTRDQTY,TOTTRDVAL,
//!   TIMESTAMP,` (a trailing comma, so an EMPTY last column, in every row too) from the first session, 1994-11-03,
//!   with `TOTALTRADES,ISIN,` added from 2011-06-22. `TIMESTAMP` is `D-MON-YYYY` (`7-NOV-1994`, then zero-padded
//!   from some day on: `05-JUL-2024`). The last old file is 2024-07-05. The zip's member is not always named by
//!   the zero-padded day (`cm8NOV1994bhav.csv` inside `cm08NOV1994bhav.csv.zip`), so a member is found by its
//!   `.csv` suffix, never by name.
//! - **`Udiff`**, the unified `BhavCopy_NSE_CM_0_0_0_YYYYMMDD_F_0000.csv`: 34 columns from `TradDt` (`YYYY-MM-DD`)
//!   to `Rsvd4`, from 2024-07-08 (and also published for 2024-07-05, where it reads cell for cell as the old file:
//!   the same symbols, series, prices, volumes and previous closes).
//!
//! # The contract
//!
//! - **The calendar is asked, never kept.** Every calendar day is a candidate: a `404` means "no session" (a
//!   weekday holiday such as 2024-01-26, the weekend after a session NSE did not hold, 1994-11-04), and a `200` on a
//!   Saturday or Sunday is a session (2024-01-20, the Sunday Muhurat of 2023-11-12). No holiday table exists to go
//!   stale, and nothing skips a weekend.
//! - **Raw prices.** A bar is what NSE printed: never adjusted for a bonus or a split (RELIANCE's 1:1 bonus of
//!   2024-10-28 is a 2655.70 → 1334.35 step in the store). ⚠ NSE's own previous-close column does not adjust either:
//!   on that ex-day `PrvsClsgPric` is still 2655.70, so it carries no corporate-action factor.
//! - **The bar** is stamped 00:00 UTC of the trade date (the yahoo convention) and its close is NSE's official
//!   `CLOSE`/`ClsPric`, never `LAST`/`LastPric` (the two differ on most rows). Volume is `TOTTRDQTY`/`TtlTradgVol`.
//! - **Kept series** are the main board's trading series `EQ`, `BE` and `BZ` ([`bhavcopy::KeptSeries`], in that
//!   priority: a symbol listed in two keeps its `EQ` row). SME (`SM`, `ST`), bonds, G-secs, gold bonds, InvITs,
//!   REITs and every other series never leave the parser.
//! - **Untraded is skipped, broken is named, never repaired.** A kept row whose traded volume is 0, or whose four
//!   prices are all 0, printed no trade and is skipped. A row with a volume above 0 and a zero open, high, low or
//!   close DID trade (AMTEKAUTO `BE` on 2003-01-06 and 2003-01-07: open, high and low 0, close 193.7, 2,650 shares):
//!   it is not stored, since the store holds NSE's raw prices and a repair (open = high = low = close) would invent
//!   them, and it is not dropped silently either: [`bhavcopy::BhavcopyDay::broken`] names its symbol and series so
//!   the ingest report can print the hole (after checking the day's `rows`: the same symbol can have a whole row in
//!   another series). A negative price or volume, and a `(symbol, series)` pair of a kept series listed twice
//!   anywhere in a file, are a corrupt file and refuse the day.
//! - **Names are NSE's, as published.** A symbol is kept spelled as the file spells it (`M&M`, `BAJAJ-AUTO`, a
//!   `SRERAYHY+H` of 1995); one a store path cannot hold (`vike_paths::store_path::refuse_a_path_hostile_symbol`)
//!   refuses the day. A rename (ZOMATO to ETERNAL, last ZOMATO day 2025-04-08, first ETERNAL day 2025-04-09, the
//!   one ISIN INE758T01015 on both) is two series, never stitched; the ISIN column (from 2011-06-22) is what ties
//!   them.
//! - **A day's continuity** is NSE's own: the next file's previous close equals this file's close for the symbols
//!   they share (measured 100% on nine day pairs from 1994-11 to 2026-11, the ex-bonus pair included), which is how
//!   a missing session in the archive can be told from a holiday.
//!
//! # Why a pure parser first
//!
//! [`bhavcopy::parse_zip`] and [`bhavcopy::parse_csv`] take bytes and a day and return typed rows or a typed
//! refusal; they open no socket and no file. The fixtures under `crates/vike-backfill/tests/fixtures/nse/` are the
//! files as NSE served them (the whole 1994-11-07 zip, the others trimmed to a header and verbatim chosen rows;
//! `crate::testing`'s `NSE_*`), and the `bhavcopy_tests.rs` beside the parser pins their values.

pub mod bhavcopy;

vike_errors::error_enum! {
    /// A refusal of the NSE provider: what NSE's archive or a file of it did that this provider will not write
    /// around. Nothing is repaired: a day it names was not written.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillNse with ids RefusalBackfillNseId {
        /// NSE's archive answered a status the fetch neither reads as a session nor retries (a `403` is a ban).
        ArchiveRefused { status: u16, url: String }
            => "backfill.nse.archive.refused":
               "NSE's archive answered {status} to {url}, which this fetch does not retry or work around. Nothing \
                of that day was written, and the days before it stay stored",
        /// A day's file that cannot be read: a damaged or cut zip, a zip without exactly one `.csv`, a row of
        /// another width than the header, a missing column, a price or a volume that is no number or is negative,
        /// a symbol no store path can hold or a `(symbol, series)` pair of a kept series listed twice.
        FileUnreadable { day: String, why: String }
            => "backfill.nse.file.unreadable":
               "NSE's file of {day} cannot be read: {why}. Nothing of that day was written",
        /// A file that states a trade date other than the day it was asked for.
        FileOfAnotherDay { day: String, stated: String }
            => "backfill.nse.file.another_day":
               "NSE's file asked for {day} states {stated}, so it is another day's file. Nothing of that day was \
                written",
        /// Two sessions in a row that do not follow each other on NSE's own previous-close column: a session is
        /// missing from the archive, which is not a holiday.
        SessionMissing { after: String, before: String }
            => "backfill.nse.session.missing":
               "NSE's files of {after} and {before} do not follow one another (fewer than half of their common \
                symbols open at the other day's close), so a session between them is missing from the archive and \
                was not read as a holiday. The months before the broken one stay stored; nothing from it on was \
                written",
        /// The symbol asked for stopped being listed, and its ISIN is listed under another symbol on the next
        /// session.
        SymbolRenamed { symbol: String, isin: String, renamed: String, day: String }
            => "backfill.nse.symbol.renamed":
               "{symbol} ({isin}) is listed as {renamed} from {day}: the store keeps NSE's names as published, so \
                its bars up to the day before stay under {symbol}; fetch {renamed} for the days from {day}",
        /// The symbol asked for is in no file of the window.
        SymbolNeverListed { symbol: String, from: String, to: String, sessions: usize }
            => "backfill.nse.symbol.never_listed":
               "NSE lists no {symbol} in any of its {sessions} sessions from {from} to {to}: check the spelling \
                (NSE's own, as in M&M or BAJAJ-AUTO). Nothing was written",
        /// An `all` request for a window past the most one request may name.
        AllWindowTooLong { days: i64, max: i64 }
            => "backfill.nse.all.window_too_long":
               "an `all` fetch of {days} days is past the {max} days one request may name: ask for a shorter \
                window and repeat. Nothing was fetched",
    }
}
