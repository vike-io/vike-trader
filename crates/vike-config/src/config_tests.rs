//! `config`'s unit tests: the two helpers every family shares live here, one child per family.

use super::*;

fn file() -> &'static Path {
    Path::new("config.toml")
}

/// One `config.*` row through the file-layer apply, as `crate::mirror` drives it from the store.
fn apply_p3(patch: ConfigPatch) -> Result<Config, String> {
    let mut c = Config::default();
    c.apply(patch, file()).map(|()| c).map_err(|e| e.to_string())
}

#[path = "config_tests/addresses.rs"]
#[cfg(test)]
mod addresses;
#[path = "config_tests/data_plane.rs"]
#[cfg(test)]
mod data_plane;
#[path = "config_tests/data_rule_row.rs"]
#[cfg(test)]
mod data_rule_row;
#[path = "config_tests/focus_and_storage.rs"]
#[cfg(test)]
mod focus_and_storage;
#[path = "config_tests/runtime_rows.rs"]
#[cfg(test)]
mod runtime_rows;
