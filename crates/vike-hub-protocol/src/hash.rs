//! Hash bytes to lowercase hex: the ONE home for "SHA-256 of these bytes, as a hex string".
//!
//! The digests it produces are PERSISTED and COMPARED — the tradehub's script-mount audit line
//! (which source traded) and the starter dataset's `SHA256SUMS` check — so the spelling is part
//! of the contract: lowercase, two digits per byte, no prefix, no separator. `hash_tests.rs` pins
//! it against published vectors.
//!
//! It lives in this crate because the crate already links a SHA-256 (the handshake's HMAC) and names
//! no domain crate, so every daemon that hashes sits above it at no new edge; the helper floor
//! (`vike_model::util` then, `vike-utility` now) was refused for it because it does not link `sha2`
//! (`docs/decisions/0141-vike-model-admits-one-util-module-for-helpers-two-crates-copy.md`). The hex
//! half is that floor's: `vike_utility::hex::hex_lower`, the workspace's one lowercase hex, which
//! `crate::auth`'s `key_fingerprint` encodes its truncated tag through too.
//!
//! The digest is `ring`'s (linked here already, `crate::access`'s Ed25519), not `sha2`'s: `ring` hashes in assembly
//! at every opt-level, and a debug build's `sha2` is compiled unoptimized. MEASURED 2026-12-05 on a the CI box lane at load
//! 150-170: the 1.05 GB `vike-backend` test build took 18-26 s with `sha2`, and a 33 MB strategy artifact about a second,
//! once per backtest request (`crates/vike-backend/tests/strategy_file_from_saved.rs`, which hit the 240 s test kill).

use ring::digest::{Context, SHA256, digest};

/// Lowercase hex SHA-256 of `bytes`: 64 characters, `[0-9a-f]` only.
pub fn sha256_hex(bytes: &[u8]) -> String {
    vike_utility::hex::hex_lower(digest(&SHA256, bytes).as_ref())
}

/// [`sha256_hex`] of the file at `path`, read in parts: a program is hundreds of megabytes, never one allocation. What a
/// daemon names the program it runs by (the backtesthub's answer from a saved run, the datahub's `Welcome` build).
///
/// # Errors
/// The file's open or read failure.
pub fn sha256_hex_of_file(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let (mut hasher, mut part) = (Context::new(&SHA256), vec![0u8; 1 << 20]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(vike_utility::hex::hex_lower(hasher.finish().as_ref())),
            n => hasher.update(&part[..n]),
        }
    }
}

/// [`sha256_hex_of_file`] of the program THIS process runs: `/proc/self/exe` where it exists (the RUNNING image, so a
/// binary replaced on disk under a running daemon is never named for it), else `std::env::current_exe`. What a daemon
/// states as its build: the datahub's `Welcome` (`build=`), and the gatewayhub and the tradehub's proof that they run
/// the same program (the trade lease's compact frames, `vike_gatewayhub_client::proto::FEATURE_TRADE_COMPACT_PREFIX`).
///
/// # Errors
/// The program's open or read failure.
pub fn sha256_hex_of_running_program() -> std::io::Result<String> {
    sha256_hex_of_file(std::path::Path::new("/proc/self/exe"))
        .or_else(|_| sha256_hex_of_file(&std::env::current_exe()?))
}

#[cfg(test)]
#[path = "hash_tests.rs"]
mod tests;
