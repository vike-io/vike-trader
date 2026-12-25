//! Shared header-name-driven CSV helpers for the Databento, Tardis and NSE backfill parsers.
//! Databento and Tardis emit only numeric/string fields with no embedded commas, and NSE's files quote no
//! field today, yet a name with a comma in it would shift every column after it: [`split_line`] keeps a comma
//! inside a double-quoted field, and is a plain `split(',')` for a line holding no quote. No `csv` crate is
//! pulled. Parsers map column NAME → index via `Header` so they are robust to column-order drift between
//! schemas/versions.

use std::collections::HashMap;

/// Split one CSV line into fields. A field that opens with `"` and closes with `"` before a comma (or the end
/// of the line) is the text inside the quotes, commas kept; every other field runs to the next comma, so a line
/// with no quote splits exactly as `split(',')` does.
///
/// shortcut: a doubled `""` inside a quoted field is not unescaped (the field is then read as an unquoted one,
/// up to the next comma); upgrade if a feed ever writes one.
pub(crate) fn split_line(line: &str) -> Vec<&str> {
    let line = line.trim_end_matches(['\r', '\n']);
    if !line.contains('"') {
        return line.split(',').collect();
    }
    let mut fields = Vec::new();
    let mut rest = Some(line);
    while let Some(text) = rest {
        let (field, tail) = next_field(text);
        fields.push(field);
        rest = tail;
    }
    fields
}

/// The first field of `text` and what follows its comma (`None` after the last field).
fn next_field(text: &str) -> (&str, Option<&str>) {
    if let Some(inside) = text.strip_prefix('"')
        && let Some(close) = inside.find('"')
    {
        let after = &inside[close + 1..];
        if after.is_empty() {
            return (&inside[..close], None);
        }
        if let Some(tail) = after.strip_prefix(',') {
            return (&inside[..close], Some(tail));
        }
    }
    match text.split_once(',') {
        Some((field, tail)) => (field, Some(tail)),
        None => (text, None),
    }
}

/// Column-name → index map parsed from the header line.
pub(crate) struct Header {
    index: HashMap<String, usize>,
    width: usize,
}

impl Header {
    /// Build from the header line (first CSV row). A name is trimmed, so a padded header still names its columns.
    pub(crate) fn parse(header_line: &str) -> Self {
        let names = split_line(header_line);
        let width = names.len();
        let index =
            names.into_iter().enumerate().map(|(i, name)| (name.trim().to_string(), i)).collect();
        Self { index, width }
    }

    /// How many fields the header line has: the count a well-formed row must have too.
    pub(crate) fn width(&self) -> usize {
        self.width
    }

    /// Field value for `name` in a split `row`, or `None` if the column is absent/short.
    pub(crate) fn get<'a>(&self, row: &[&'a str], name: &str) -> Option<&'a str> {
        self.index.get(name).and_then(|&i| row.get(i)).copied()
    }
}

/// Split a CSV body into `(header, data-row lines)`. `None` when there is no header line. The
/// row-accessor set below (this + `f64_of`/`i64_of`/`ts_ms`) was byte-identical in the
/// databento and tardis parsers before it landed here — its natural shared home (finding F22).
pub(crate) fn header_and_rows(csv: &str) -> Option<(Header, std::str::Lines<'_>)> {
    let mut lines = csv.lines();
    let header = Header::parse(lines.next()?);
    Some((header, lines))
}

/// Parse the named column of a split `row` as `f64`. `None` if absent/short or unparsable.
pub(crate) fn f64_of(row: &[&str], h: &Header, name: &str) -> Option<f64> {
    h.get(row, name)?.parse::<f64>().ok()
}

/// Parse the named column of a split `row` as `i64`. `None` if absent/short or unparsable. Only the
/// integer-stamped vendors read one, so a default build (NSE alone) has no use of it.
#[cfg(any(feature = "databento", feature = "tardis"))]
pub(crate) fn i64_of(row: &[&str], h: &Header, name: &str) -> Option<i64> {
    h.get(row, name)?.parse::<i64>().ok()
}

/// A raw integer timestamp column divided by `divisor` → epoch-ms. Databento passes `NS_PER_MS`
/// (ns → ms), Tardis `US_PER_MS` (µs → ms). `None` on parse failure. Routed through [`i64_of`] so
/// a `tardis`-only build (which does not call `i64_of` directly) still exercises it.
#[cfg(any(feature = "databento", feature = "tardis"))]
pub(crate) fn ts_ms(row: &[&str], h: &Header, name: &str, divisor: i64) -> Option<i64> {
    Some(i64_of(row, h, name)? / divisor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_maps_names_to_values_by_position() {
        let h = Header::parse("ts_event,price,size,symbol");
        let row = split_line("1000,42,7,ESZ4");
        assert_eq!(h.get(&row, "ts_event"), Some("1000"));
        assert_eq!(h.get(&row, "price"), Some("42"));
        assert_eq!(h.get(&row, "symbol"), Some("ESZ4"));
        assert_eq!(h.get(&row, "missing"), None);
    }

    #[test]
    fn split_line_strips_trailing_newline() {
        assert_eq!(split_line("a,b,c\r\n"), vec!["a", "b", "c"]);
    }

    /// A line with no quote splits as `split(',')` always did: empty fields and a trailing comma included.
    #[test]
    fn an_unquoted_line_splits_as_before() {
        for line in ["a,b,c", "a,,c,", ",", "", "x", "5\" pipe,b", "a,b\"c,d"] {
            let plain: Vec<&str> = line.split(',').collect();
            assert_eq!(split_line(line), plain, "{line:?}");
        }
    }

    /// A comma inside a double-quoted field stays in the field, and the quotes do not.
    #[test]
    fn split_line_keeps_a_comma_inside_quotes() {
        assert_eq!(split_line("a,\"FOO, BAR LTD\",9.5"), vec!["a", "FOO, BAR LTD", "9.5"]);
        assert_eq!(split_line("\"x,y\""), vec!["x,y"]);
        assert_eq!(split_line("1,\"\",2"), vec!["1", "", "2"]);
        assert_eq!(split_line("\"a,b\",\"c,d\",e,"), vec!["a,b", "c,d", "e", ""]);
        // A quote that does not close cleanly is no quoting: the field runs to the next comma, as before.
        assert_eq!(split_line("\"abc,def"), vec!["\"abc", "def"]);
        assert_eq!(split_line("\"a\"\"b\",c"), vec!["\"a\"\"b\"", "c"]);
    }

    #[test]
    fn row_accessors_and_timestamp_divisor() {
        let (h, mut rows) = header_and_rows("ts,px,qty\n1700000000123000000,42.5,7\n").unwrap();
        let line = rows.next().unwrap();
        let row = split_line(line);
        assert_eq!(f64_of(&row, &h, "px"), Some(42.5));
        assert_eq!(f64_of(&row, &h, "missing"), None);
    }

    /// The integer-stamped vendors' accessors: the raw integer, and ns → ms and µs → ms by the divisor.
    #[cfg(any(feature = "databento", feature = "tardis"))]
    #[test]
    fn integer_accessors_and_timestamp_divisor() {
        let (h, mut rows) = header_and_rows("ts,px,qty\n1700000000123000000,42.5,7\n").unwrap();
        let line = rows.next().unwrap();
        let row = split_line(line);
        assert_eq!(i64_of(&row, &h, "ts"), Some(1_700_000_000_123_000_000));
        assert_eq!(i64_of(&row, &h, "qty"), Some(7));
        assert_eq!(ts_ms(&row, &h, "ts", 1_000_000), Some(1_700_000_000_123));
        assert_eq!(ts_ms(&row, &h, "ts", 1_000), Some(1_700_000_000_123_000));
    }

    /// A header name is trimmed, so a padded header still names its columns.
    #[test]
    fn a_padded_header_names_its_columns() {
        let h = Header::parse(" SYMBOL , CLOSE ,");
        let row = split_line("RELIANCE,395.5,");
        assert_eq!(h.get(&row, "SYMBOL"), Some("RELIANCE"));
        assert_eq!(h.get(&row, "CLOSE"), Some("395.5"));
    }
}
