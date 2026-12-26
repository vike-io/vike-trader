//! A scratch settings database for a daemon test (row 7.1): empty, or with the TRADEHUB's own device key granted
//! on its access list as `vike-trader backend mint-missing` grants it — the one kind of key the builder admits, and
//! the one a test's client signs with.

use vike_hub_protocol::access::{DeviceKey, TRADEHUB_DEVICE};

/// A scratch SETTINGS DIRECTORY holding a real, empty settings database: a builder pointed at it admits nobody.
pub fn empty_settings() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a scratch settings directory");
    vike_secrets::plant_settings_rows(dir.path(), &vike_secrets::StoredSettings::default())
        .expect("create the store");
    dir
}

/// [`empty_settings`] with the tradehub's device granted a fresh key, stored and listed in one transaction; the
/// key comes back for the test's client to sign with.
pub fn settings_granting_the_tradehub() -> (tempfile::TempDir, DeviceKey) {
    let dir = empty_settings();
    let (key, pkcs8) = DeviceKey::generate().expect("a device key");
    let row = vike_secrets::access::AccessKeyRow {
        key_id: key.key_id(),
        person: TRADEHUB_DEVICE.person.into(),
        device: TRADEHUB_DEVICE.device.into(),
        role: TRADEHUB_DEVICE.role.stored().into(),
        public_key: key.public_key().to_vec(),
        granted_ms: 1,
        revoked_ms: None,
    };
    vike_secrets::access::device_key_grant(dir.path(), &pkcs8, &row)
        .expect("grant the tradehub's device");
    (dir, key)
}
