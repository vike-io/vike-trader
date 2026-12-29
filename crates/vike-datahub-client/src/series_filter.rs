//! **The row filter a READER applies to a store listing it already holds**: `vike-trader data history`'s
//! read verbs (`ls`, `gaps`, `health`, `universe`, `coverage`) and MCP's `list_series`, the two doors that
//! may not link each other (decision 0252), so the one law sits in the lowest crate both link.
//!
//! Case-insensitive SUBSTRING on each dimension, ANDed, and an absent dimension matches everything. A
//! browse aid, never a validated roster lookup: a `kind` of `bra` is a filter that matched nothing, not a
//! usage error, because these listings exist to DISCOVER what a store holds. Nothing here reaches the
//! wire: the inventory arrives whole and the filter narrows the answer, so it never makes a server do
//! less work. [`empty_note`] is the one sentence both doors give for a listing that came back empty.

/// The three dimensions a listing is narrowed by; a defaulted one matches every row.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FilterSeries {
    /// Matched against `SeriesId::kind`'s word.
    pub kind: Option<String>,
    /// Matched against the venue slug.
    pub venue: Option<String>,
    /// Matched against the series LABEL: the symbol of a per-symbol series, the group of a grouped one.
    /// Never against the raw `symbol`, which is EMPTY for every grouped series.
    pub name: Option<String>,
}

impl FilterSeries {
    /// `true` when every named dimension matches. A `kind` of `None` is a row with no kind dimension (the
    /// CLI's `coverage`, whose rows are the join ACROSS kinds): it passes the kind test, and that caller
    /// refuses a kind filter outright, so no needle is dropped there.
    #[must_use]
    pub fn matches(&self, kind: Option<&str>, venue: &str, name: &str) -> bool {
        // A kind filter over a kindless row would be dropped in silence: its caller must refuse it first.
        debug_assert!(kind.is_some() || self.kind.is_none(), "a kind filter over a kindless row");
        fn contains(needle: &Option<String>, haystack: &str) -> bool {
            match needle {
                None => true,
                Some(n) => haystack.to_ascii_lowercase().contains(&n.to_ascii_lowercase()),
            }
        }
        let kind_ok = match kind {
            None => true,
            Some(k) => contains(&self.kind, k),
        };
        kind_ok && contains(&self.venue, venue) && contains(&self.name, name)
    }

    /// `true` when nothing is filtered: an EMPTY result then reads "this store holds nothing", not "your
    /// filter matched nothing", which are different problems.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kind.is_none() && self.venue.is_none() && self.name.is_none()
    }
}

/// The EMPTY answer, whose two causes a reader must be able to tell apart: a server that reported nothing,
/// and a filter that selected nothing out of what it did report. Collapsing them into a bare "nothing
/// found" sends somebody to check the wrong end of the pipe.
#[must_use]
pub fn empty_note(noun: &str, reported: usize, narrowed: bool) -> String {
    match (reported, narrowed) {
        (0, _) => format!("the datahub reported no {noun} at all"),
        (n, true) => format!("no {noun} match the filter ({n} reported)"),
        // UNREACHABLE by construction: with nothing narrowed, every reported row is kept, so an empty
        // result implies a zero count, which the arm above already answered. Spelled as a true sentence
        // rather than a panic, because a renderer has no business aborting a run that already succeeded.
        (n, false) => format!("no {noun} to show ({n} reported)"),
    }
}
