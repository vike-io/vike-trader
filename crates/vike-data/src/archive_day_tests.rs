//! The format ids' wire numbers.

use super::*;

/// Every format id's wire number, pinned row by row: distinct, each reading back to its id, the lookup exact.
#[test]
fn import_format_codes_are_pinned() {
    assert_eq!(
        IMPORT_FORMAT_CODES,
        [
            (1, "dukascopy-bi5"),
            (2, "binance-trades"),
            (3, "binance-klines"),
            (4, "binance-eohsummary"),
            (5, "binance-bvolindex"),
            (6, "csv-bars"),
            (7, "sec-filings"),
            (8, "sec-companyfacts"),
            (9, "sec-form13f"),
        ]
    );
    for (code, id) in IMPORT_FORMAT_CODES {
        assert_eq!(import_format_code(id), Some(code), "{id}");
        assert_eq!(import_format_of_code(code), Some(id), "{code}");
    }
    assert_eq!(import_format_code("Dukascopy-bi5"), None, "the lookup is exact");
    assert_eq!(import_format_code("binance-aggtrades"), None, "a retired id has no number");
    assert_eq!(import_format_of_code(0), None);
}
