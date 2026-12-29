use super::*;

#[test]
fn the_remedy_names_config_set_and_never_a_file_to_write_into() {
    let r = SettingsSection::Policy.write_remedy("deadman_timeout_ms");
    assert_eq!(
        r.write_line("60000"),
        "vike-trader config set policy.deadman_timeout_ms 60000",
        "the ONE write that lands in the one store"
    );
    assert_eq!(r.write_clause(), "run this");
    let inline = SettingsSection::Flags.write_remedy("reconcile_off").inline_write("true");
    assert_eq!(inline, "`vike-trader config set flags.reconcile_off true`");
    assert!(
        !inline.contains(".toml"),
        "the remedy may not name a FILE as somewhere to write: {inline}"
    );
    assert_eq!(r.holder(), "the settings database");
    assert_eq!(
        r.unset_clause(),
        "Run `vike-trader config unset policy.deadman_timeout_ms`",
        "the way back to the default is the verb that removes the row, not a write of the default"
    );
    let absent = r.absent_clause();
    assert!(absent.contains("the settings database does not carry"), "{absent}");
}

/// Every section is the first segment `vike-trader config set` demands, so the rendered command is
/// one this box can actually run.
#[test]
fn every_settings_section_renders_a_dotted_key_config_set_would_accept() {
    for section in SettingsSection::ALL {
        let r = section.write_remedy("k");
        assert_eq!(r.dotted(), format!("{}.k", section.section()));
        assert_eq!(SettingsSection::parse(section.section()), Some(section));
        assert!(r.write_line("v").starts_with("vike-trader config set "));
    }
}

/// **No rendered command ever carries `--confirm`, for any key** — the deleted ceremony
/// (0086 point 7).
#[test]
fn no_rendered_command_ever_carries_a_confirm_flag() {
    for (section, leaf) in [
        (SettingsSection::Policy, "deadman_timeout_ms"),
        (SettingsSection::Flags, "venue_catalog_off"),
    ] {
        let r = section.write_remedy(leaf);
        for rendered in [r.write_line("60000"), r.inline_write("60000"), r.unset_clause()] {
            assert!(!rendered.contains("--confirm"), "{rendered}");
        }
    }
}
