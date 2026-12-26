//! `hist_store_stubs!` — the REQUIRED `HistoryStore` verbs a test double is not about, in one line.
//!
//! The macro carries the manual (it is the exported item; this module is private). Its unit tests
//! are `stubs_tests.rs`, beside this file.

/// The REQUIRED `HistoryStore` verbs a test double is not about, in one line.
///
/// Every hand-written double has to spell the trait's 18 required methods, and almost every one
/// carries one to nine verbs of real behaviour (seeded rows, a scripted answer, a counter, a panic)
/// plus a stub for each of the rest. The stubs come in exactly two flavours, so the macro has two:
///
/// - `inert` — a read answers `Ok` with an empty `Vec`, a write or a resample answers `Ok(0)`;
/// - `refuse(f)` — every stub answers `Err(f("<verb>"))`, where `f` is the double's own
///   `Fn(&'static str) -> HistoryStoreError`, so a verb reached off the test's walk says WHICH verb it was.
///
/// Invoke it INSIDE `impl HistoryStore for X { … }`, after the verbs the double exists for. Each item
/// is a required verb by name, or a group: `reads` (the eight required reads: `load_bars` and the
/// seven `scan_*`), `writes` (the eight required `append_*` and the two `resample_*_to_bars`), or
/// `all` (both):
///
/// ```ignore
/// impl HistoryStore for CountingStore {
///     fn scan_quotes(/* … */) -> Result<Vec<TickQuote>, HistoryStoreError> { /* the verb under test */ }
///     vike_data::hist_store_stubs!(inert: writes, load_bars, scan_trades, scan_book_updates,
///         scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders);
/// }
/// impl HistoryStore for RefusingCatalogStore {
///     fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> { /* … */ }
///     vike_data::hist_store_stubs!(refuse(off_walk): all);
/// }
/// ```
///
/// What it does NOT do, on purpose:
///
/// - **It never stubs a DEFAULTED verb.** Those keep the trait's own body, the answer
///   `crates/vike-data/src/store/hist.rs` argues for each one (some refuse, some answer empty); a
///   double that needs another answer writes that verb by hand. Naming a defaulted verb here is a
///   compile error that says so.
/// - **It cannot subtract.** A verb the double writes by hand must not also be listed, or the impl
///   holds two definitions and rustc refuses it — which is the error you want.
///
/// The model types are spelled `::vike_model::…`, so the invoking crate names `vike-model` as a
/// dependency of its own (every `HistoryStore` implementor does: the trait's signatures are its types).
#[macro_export]
macro_rules! hist_store_stubs {
    (inert: $($item:ident),+ $(,)?) => {
        $( $crate::hist_store_stubs!(@item [inert] $item); )+
    };
    (refuse($err:expr): $($item:ident),+ $(,)?) => {
        $( $crate::hist_store_stubs!(@item [refuse $err] $item); )+
    };

    // ---- the groups -------------------------------------------------------------------------
    (@item $mode:tt all) => {
        $crate::hist_store_stubs!(@item $mode reads);
        $crate::hist_store_stubs!(@item $mode writes);
    };
    (@item $mode:tt reads) => {
        $crate::hist_store_stubs!(@body $mode load_bars);
        $crate::hist_store_stubs!(@body $mode scan_quotes);
        $crate::hist_store_stubs!(@body $mode scan_trades);
        $crate::hist_store_stubs!(@body $mode scan_book_updates);
        $crate::hist_store_stubs!(@body $mode scan_symbol_properties);
        $crate::hist_store_stubs!(@body $mode scan_equity);
        $crate::hist_store_stubs!(@body $mode scan_exec_fills);
        $crate::hist_store_stubs!(@body $mode scan_exec_orders);
    };
    (@item $mode:tt writes) => {
        $crate::hist_store_stubs!(@body $mode append_bars);
        $crate::hist_store_stubs!(@body $mode append_quotes);
        $crate::hist_store_stubs!(@body $mode append_trades);
        $crate::hist_store_stubs!(@body $mode append_book_updates);
        $crate::hist_store_stubs!(@body $mode append_symbol_properties);
        $crate::hist_store_stubs!(@body $mode append_equity);
        $crate::hist_store_stubs!(@body $mode append_exec_fills);
        $crate::hist_store_stubs!(@body $mode append_exec_orders);
        $crate::hist_store_stubs!(@body $mode resample_quotes_to_bars);
        $crate::hist_store_stubs!(@body $mode resample_trades_to_bars);
    };
    (@item $mode:tt $verb:ident) => {
        $crate::hist_store_stubs!(@body $mode $verb);
    };

    // ---- the two flavours: `Default` is `Vec::new()` for a read and `0` for a write ----------
    (@body [inert] $verb:ident) => {
        $crate::hist_store_stubs!(@sig $verb {
            ::core::result::Result::Ok(::core::default::Default::default())
        });
    };
    (@body [refuse $err:expr] $verb:ident) => {
        $crate::hist_store_stubs!(@sig $verb {
            ::core::result::Result::Err(($err)(::core::stringify!($verb)))
        });
    };

    // ---- one signature per required verb, copied from the trait -----------------------------
    (@sig load_bars $body:block) => {
        fn load_bars(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: ::vike_marketdata::interval::BarInterval,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<::std::vec::Vec<::vike_marketdata::Bar>, $crate::HistoryStoreError> $body
    };
    (@sig scan_quotes $body:block) => {
        fn scan_quotes(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<::std::vec::Vec<::vike_marketdata::TickQuote>, $crate::HistoryStoreError>
        $body
    };
    (@sig scan_trades $body:block) => {
        fn scan_trades(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<::std::vec::Vec<::vike_marketdata::TickTrade>, $crate::HistoryStoreError>
        $body
    };
    (@sig scan_book_updates $body:block) => {
        fn scan_book_updates(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<::std::vec::Vec<::vike_marketdata::L2BookUpdate>, $crate::HistoryStoreError>
        $body
    };
    (@sig scan_symbol_properties $body:block) => {
        fn scan_symbol_properties(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<
            ::std::vec::Vec<(i64, ::vike_model::SymbolProperties)>,
            $crate::HistoryStoreError,
        > $body
    };
    (@sig scan_equity $body:block) => {
        fn scan_equity(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: $crate::TimestampRange,
        ) -> ::core::result::Result<::std::vec::Vec<::vike_model::EquitySample>, $crate::HistoryStoreError>
        $body
    };
    (@sig scan_exec_fills $body:block) => {
        fn scan_exec_fills(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
        ) -> ::core::result::Result<::std::vec::Vec<$crate::ExecFillRow>, $crate::HistoryStoreError> $body
    };
    (@sig scan_exec_orders $body:block) => {
        fn scan_exec_orders(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
        ) -> ::core::result::Result<::std::vec::Vec<$crate::ExecOrderRow>, $crate::HistoryStoreError> $body
    };
    (@sig append_bars $body:block) => {
        fn append_bars(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: ::vike_marketdata::interval::BarInterval,
            _: &[::vike_marketdata::Bar],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_quotes $body:block) => {
        fn append_quotes(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[::vike_marketdata::TickQuote],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_trades $body:block) => {
        fn append_trades(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[::vike_marketdata::TickTrade],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_book_updates $body:block) => {
        fn append_book_updates(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[::vike_marketdata::L2BookUpdate],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_symbol_properties $body:block) => {
        fn append_symbol_properties(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[(i64, ::vike_model::SymbolProperties)],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_equity $body:block) => {
        fn append_equity(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[::vike_model::EquitySample],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_exec_fills $body:block) => {
        fn append_exec_fills(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[$crate::ExecFillRow],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig append_exec_orders $body:block) => {
        fn append_exec_orders(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: &[$crate::ExecOrderRow],
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig resample_quotes_to_bars $body:block) => {
        fn resample_quotes_to_bars(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: ::vike_marketdata::interval::BarInterval,
            _: $crate::TimestampRange,
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig resample_trades_to_bars $body:block) => {
        fn resample_trades_to_bars(
            &self,
            _: ::vike_model::SeriesOrigin,
            _: &str,
            _: ::vike_marketdata::interval::BarInterval,
            _: $crate::TimestampRange,
            _: ::core::option::Option<&str>,
        ) -> ::core::result::Result<usize, $crate::HistoryStoreError> $body
    };
    (@sig $other:ident $body:block) => {
        ::core::compile_error!(::core::concat!(
            "hist_store_stubs!: `",
            ::core::stringify!($other),
            "` is not a REQUIRED HistoryStore verb (nor `reads`, `writes` or `all`); a defaulted verb \
             keeps the trait's own body, or is written by hand"
        ));
    };
}

#[path = "stubs_tests.rs"]
#[cfg(test)]
mod stubs_tests;
