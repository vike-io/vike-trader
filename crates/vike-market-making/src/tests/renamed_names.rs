//! The old crate name's rows of `vike_model::host_build::moved_name::RENAMED_NAMES` (G14 renamed
//! the crate `vike_market_making`): each points at a name this crate's root really exports, under
//! the new crate name, and there is one row per public root name. A misspelled row fails here.
//!
//! ⚠ The old crate name is built from parts (`concat!`), as the hint module requires: the scripted
//! crate rename rewrites every whole spelling, string literals included.

use vike_model::host_build::moved_name::RENAMED_NAMES;

/// Each listed name resolves at this crate's root (the `use` is the check).
macro_rules! names_at_the_root {
    ($($name:ident),+ $(,)?) => {{
        #[expect(unused_imports, reason = "the import IS the check: the name must resolve there")]
        use crate::{$($name),+};
        [$(stringify!($name)),+]
    }};
}

#[test]
fn every_old_crate_row_names_a_public_root_name_of_this_crate() {
    let resolved = names_at_the_root!(
        reward,
        OwnBookFiltration,
        SpreadMakerPreset,
        commission_floor_rearm,
        MakerParamError,
    );
    let old_crate = concat!("vike", "_mm");
    let rows: Vec<(&str, &str)> = RENAMED_NAMES
        .iter()
        .filter(|(root, _, _)| *root == old_crate)
        .map(|(_, old, new)| (*old, *new))
        .collect();
    assert_eq!(rows.len(), resolved.len(), "one `RENAMED_NAMES` row per public root name");
    for (old, new) in rows {
        // a row moves the crate; the floor re-arm's also moved its name to «commission» (owner 2026-12-25)
        let name = new.strip_prefix("vike_market_making::").expect("a row names the new crate");
        assert!(name == old || name == "commission_floor_rearm", "`{old}` -> `{new}`");
        assert!(
            resolved.contains(&name),
            "`{name}` is not a public root name of `vike_market_making`"
        );
    }
}

/// The crate's own row: the floor re-arm's new name resolves at this root (the `use` is the check).
#[test]
fn the_new_crate_row_names_a_public_root_name_of_this_crate() {
    let resolved = names_at_the_root!(commission_floor_rearm);
    let rows: Vec<&str> = RENAMED_NAMES
        .iter()
        .filter(|(root, _, _)| *root == "vike_market_making")
        .map(|(_, _, new)| *new)
        .collect();
    assert_eq!(rows, resolved);
}
