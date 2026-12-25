//! `MountId`: one handle a name, its number the process's, its bytes the name's.

use super::{MountId, mount_id_of, mount_id_with};

#[test]
fn one_name_is_one_handle_and_two_names_two_numbers() {
    let a = MountId::new("mount_id_tests_a");
    let b = MountId::new("mount_id_tests_b");
    assert_eq!(a, MountId::new("mount_id_tests_a"));
    assert_eq!(a.number(), MountId::new("mount_id_tests_a").number());
    assert_ne!(a, b);
    assert_ne!(a.number(), b.number());
    assert_eq!((a.name(), b.name()), ("mount_id_tests_a", "mount_id_tests_b"));
    assert_eq!(a.name(), "mount_id_tests_a");
    assert_eq!(String::from(a), "mount_id_tests_a");
    assert_eq!(MountId::find("mount_id_tests_a"), Some(a));
    assert_eq!(MountId::find("mount_id_tests_never_met"), None, "a lookup interns nothing");
    assert_eq!(MountId::find("mount_id_tests_never_met"), None);
}

#[test]
fn the_protective_stop_is_number_0_and_its_name_interns_to_it() {
    assert_eq!(MountId::PROTECTIVE_STOP.number(), 0);
    assert_eq!(MountId::new("@protective-stop"), MountId::PROTECTIVE_STOP);
    assert_ne!(MountId::new("protective_stop").number(), 0);
}

/// Serde, `Display` and `Debug` are a `String`'s, byte for byte: JSON and msgpack, a name with no sanitizing.
#[test]
fn a_mount_id_writes_and_reads_the_bytes_its_name_does() {
    for name in ["maker_a", "trend.rs#2", "", "binance__BTCUSDT.P__1m", "@protective-stop"] {
        let id = MountId::new(name);
        let text = name.to_owned();
        assert_eq!(serde_json::to_vec(&id).unwrap(), serde_json::to_vec(&text).unwrap());
        assert_eq!(rmp_serde::to_vec(&id).unwrap(), rmp_serde::to_vec(&text).unwrap());
        assert_eq!(
            serde_json::from_slice::<MountId>(&serde_json::to_vec(&text).unwrap()).unwrap(),
            id
        );
        assert_eq!(
            rmp_serde::from_slice::<MountId>(&rmp_serde::to_vec(&text).unwrap()).unwrap(),
            id
        );
        assert_eq!(format!("{id}"), name);
        assert_eq!(format!("{id:?}"), format!("{text:?}"));
    }
}

#[test]
fn mount_id_is_deterministic_and_sanitized() {
    assert_eq!(mount_id_of("binance", "BTC/USDT", "1m"), "binance__BTC_USDT__1m");
    assert_eq!(mount_id_of("binance", "BTC/USDT", "1m"), mount_id_of("binance", "BTC/USDT", "1m"));
}

/// The controller-id law: an explicit id REPLACES the derivation (sanitized the same way), and
/// every absent-ish spelling (`None`, empty, whitespace) falls back to the legacy id — the
/// byte-identical guarantee every existing mount rides.
#[test]
fn controller_id_replaces_the_derivation_and_absent_falls_back() {
    assert_eq!(mount_id_with(Some("maker-a"), "sim", "BTC/USDT", "1m"), "maker_a");
    assert_eq!(mount_id_with(None, "sim", "BTC/USDT", "1m"), mount_id_of("sim", "BTC/USDT", "1m"));
    assert_eq!(
        mount_id_with(Some(""), "sim", "BTC/USDT", "1m"),
        mount_id_of("sim", "BTC/USDT", "1m")
    );
    assert_eq!(
        mount_id_with(Some("   "), "sim", "BTC/USDT", "1m"),
        mount_id_of("sim", "BTC/USDT", "1m")
    );
}
