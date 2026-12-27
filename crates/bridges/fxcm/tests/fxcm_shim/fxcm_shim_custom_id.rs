//! **Our order id never crosses into the vendor SDK** (plan D, N5″-4 phase 1: the venue edge of this bridge is the FFI).
//! Every request the shim builds names venue ids only (account, offer, order, trade), and the one field of ours the SDK
//! would carry, `CustomID`, is a constant per order kind, never an order client id (the owner refused carrying ours there,
//! 2026-11-10: the module doc of `crates/bridges/fxcm/src/reconcile/mod.rs`). On the Rust side, `src/transport/` (the FFI layer) names no order id
//! of ours in any form. So the translation of order ids to keys has no bytes to keep at this edge: if either half of this
//! moves, the request goldens this bridge does not have are owed first.

use crate::shim_source::shim_code_without_comments;
use std::path::PathBuf;

#[test]
fn every_custom_id_the_shim_sets_is_a_constant_of_its_order_kind() {
    let code = shim_code_without_comments();
    let set: Vec<&str> = code.lines().filter(|l| l.contains("CustomID")).map(str::trim).collect();
    assert_eq!(
        set,
        [
            r#"vm->setString(CustomID, market ? "RustShimMarket" : "RustShimEntry");"#,
            r#"vm->setString(CustomID, "RustShimClose");"#,
            r#"vm->setString(CustomID, limit ? "RustShimTarget" : "RustShimStop");"#,
            r#"vm->setString(CustomID, "RustShimCloseLimit");"#,
        ]
    );
}

#[test]
fn the_ffi_layer_names_no_order_id_of_ours() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/transport");
    let mut read = 0;
    for entry in std::fs::read_dir(&dir).expect("src/transport") {
        let path = entry.expect("an entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a source file");
        for word in ["OrderClientId", "order_client_id", "OrderIdKey", "OrderSessions"] {
            assert!(!text.contains(word), "{} names `{word}`", path.display());
        }
        read += 1;
    }
    assert!(read >= 3, "only {read} files read in {}", dir.display());
}
