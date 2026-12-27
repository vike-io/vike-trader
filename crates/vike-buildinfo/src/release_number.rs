// The RELEASE NUMBER: the `version` line of the ROOT manifest's `[workspace.package]`, the one place
// it is spelled (`docs/decisions/0341-the-release-number-lives-in-one-crate-not-in-every-crates-version.md`).
//
// ⚠ **`//` and not the house `//!`, and compiled twice, for the reasons `src/timefmt.rs` and
// `src/freeze.rs` give:** `build.rs` `include!`s this file to stamp `VERSION`, and
// `crates/vike-buildinfo/src/lib.rs` compiles it as a `#[cfg(test)]` module so the scan is tested.
//
// A line scan, not a TOML parser: this crate has no dependency at all (`src/lib.rs`'s module doc),
// and the root manifest writes the line in one shape, the one `just release-prep`'s `sed` rewrites.

/// The `version` of `[workspace.package]` in `manifest` (the root `Cargo.toml`'s text), or `None` when
/// the section, or a `version = "…"` line inside it, is absent.
pub(crate) fn release_number(manifest: &str) -> Option<&str> {
    let mut lines = manifest.lines().map(str::trim);
    lines.find(|l| *l == "[workspace.package]")?;
    lines
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))
}
