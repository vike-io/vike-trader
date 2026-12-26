//! **The platform-invariance probe for this crate — the SOURCE half only.**
//!
//! `docs/decisions/0032-transcendentals-come-from-the-libm-crate-not-the-platform.md`: IEEE 754
//! requires `+ - * /` and `sqrt` to be correctly rounded and NOTHING of `ln`, `exp`, `pow` or their
//! relatives, so `f64::powf` resolves to the PLATFORM's libm and the Windows and Linux boxes disagree
//! in the last bit. The cure is the `libm` CRATE, compiled into the binary.
//!
//! ⚠ **Why this file exists: the coverage MOVED with the code.** The kernel was `vike-simulator`'s
//! `vector_engine` module until 2026-12-23, under `crates/vike-simulator/tests/libm_platform_probe.rs`'s
//! walk of that crate's `src/`. Without this walk a `.powf(` written here would reach the frozen r3
//! numbers and every study's costed run unseen. No runtime table: the outputs are pinned bit for bit by
//! `crates/vike-simulator/tests/parity/r3_parity.rs` and `engine_kernel_parity.rs`.
//!
//! Structure the walk rests on (2026-12-23): `src/` is ONE file, `lib.rs`, with no `#[cfg(test)]` item.
//!
//! ```text
//! <cargo> test -p vike-backtest-vectorized --test libm_platform_probe
//! ```

use vike_utility::libm_walk::{banned_needles, cfg_test_ranges};

/// Production code in this crate must reach a transcendental through the `libm` CRATE. Scope: every
/// `.rs` under `src/` MINUS its `#[cfg(test)]` items. The shared needle set's blind spots (`f64>::exp(`,
/// a generic bound, a call wrapped over two lines) occur nowhere here today — an enumeration, never a
/// proof.
#[test]
fn production_code_calls_libm_not_the_platform() {
    let banned = banned_needles();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut found, mut scanned) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(&src).expect("crate has a src/ directory") {
        let path = entry.expect("readable dir entry").path();
        assert!(!path.is_dir(), "src/ grew a folder, which this walk does not read: {path:?}");
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let text = std::fs::read_to_string(&path).expect("readable source file");
        let lines: Vec<&str> = text.lines().collect();
        let test_items = cfg_test_ranges(&lines);
        assert!(
            test_items.iter().all(|t| t.2),
            "a `#[cfg(test)]` item's end was not found in {name}"
        );
        for (i, line) in lines.iter().enumerate() {
            let in_test = test_items.iter().any(|&(start, end, _)| i >= start && i < end);
            if in_test || line.trim_start().starts_with("//") {
                continue;
            }
            if banned.iter().any(|pat| line.contains(pat.as_str())) {
                found.push(format!("  {name}:{} {}", i + 1, line.trim_start()));
            }
        }
        scanned.push(name);
    }
    // Non-vacuity: the walk opened the kernel itself.
    assert!(scanned.iter().any(|s| s == "lib.rs"), "never opened lib.rs; scanned {scanned:?}");
    assert!(
        found.is_empty(),
        "production code must call the `libm` CRATE rather than `f64`'s platform-libm methods \
         (`x.exp()` and `f64::exp(x)` alike; `powi` too, which a Windows `dev` build makes a `pow()` \
         libcall):\n{}",
        found.join("\n")
    );
}
