//! The `depth` lane counts stream-health MARKERS as rows: a text pin on
//! `crates/vike-store/src/live_rec.rs`, the code the marker-inflation paragraph of
//! `vike_data::store::series_cadence`'s module doc cites. Text-only, so it reads the source by repo
//! path, the way the cadence gate beside the table does.

use std::path::{Path, PathBuf};
use vike_data::test_support::text::contains_token;

/// The workspace root — `crates/vike-store/../..`. Every path below is repo-relative, so a file
/// MOVE between crates turns this pin red rather than silently unchecking a claim.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn read_rel(rel: &str) -> String {
    read(&repo_root().join(rel))
}

/// **PINNED:** the `depth` lane counts stream-health MARKERS as rows, so a reconnect loop inflates
/// the very number a rate check reads.
///
/// `stream_status` routes `GapStart`/`Stale`/`LiveResume` into `Msg::Depth`, which reaches `ingest`
/// and bumps `Liveness::rows`. Its own doc measures ~20,000 reconnect cycles a day on the broken
/// lane. Any consumer of this table must leave margin for that; a floor derived as a fraction of a
/// declared ceiling does, and an absolute floor sized to the observed broken rate does not.
#[test]
fn a_status_marker_still_counts_as_a_depth_row() {
    let src = read_rel("crates/vike-store/src/live_rec.rs");
    assert!(
        contains_token(&src, "stream_status"),
        "`crates/vike-store/src/live_rec.rs`'s `stream_status` is gone — the marker-inflation \
         paragraph in `vike_data::store::series_cadence`'s module doc cites it."
    );
    // The arm is keyed by the shared `vike_model::StreamWord` (it was the literal `"depth"` before the
    // label vocabulary became one type), so the pin reads the VARIANT arm, not a word: the text from
    // it to the next label's arm sends a `Msg::Depth`.
    let arm = src
        .split_once("StreamWord::Lane(StreamLabel::Depth) =>")
        .map(|(_, rest)| rest.split("StreamWord::Lane(StreamLabel::").next().unwrap_or(rest));
    assert!(
        arm.is_some_and(|arm| arm.contains("self.send(Msg::Depth")),
        "`crates/vike-store/src/live_rec.rs`'s `stream_status` no longer routes depth markers into \
         the depth lane. If markers stopped counting toward `Liveness::rows`, the margin argument \
         in `vike_data::store::series_cadence`'s module doc is stale — update it."
    );
}
