//! The refusal itself: a set variable refused by name with its replacement line, a blank value
//! starting normally, the echo rule, a secret never echoed, and every row's home and key.

use super::*;

#[test]
fn an_environment_with_none_of_them_starts_normally() {
    assert_eq!(refuse_removed_env(&HashMap::new()), Ok(()));
    assert_eq!(refuse_removed_env(&env(&[("RUST_LOG", "info")])), Ok(()));
    // The graphics library's own developer switches (decision 0111's 2026-10-13 amendment).
    assert_eq!(
        refuse_removed_env(&env(&[("WGPU_BACKEND", "dx12"), ("WGPU_POWER_PREF", "high")])),
        Ok(())
    );
}

#[test]
fn a_set_variable_is_refused_naming_the_key_and_the_replacement_line() {
    let err = refuse_removed_env(&env(&[("VIKE_MAX_ORDER_NOTIONAL", "250")])).unwrap_err();
    assert!(err.contains("VIKE_MAX_ORDER_NOTIONAL"), "{err}");
    // The operator's own value, rendered as the command they can paste.
    assert!(err.contains("vike-trader config set policy.order_value_max 250"), "{err}");
    assert!(err.contains("NO LONGER READ"), "{err}");
    assert_eq!(
        err,
        "VIKE_MAX_ORDER_NOTIONAL=250 is set, but VIKE_MAX_ORDER_NOTIONAL is NO LONGER READ — \
         removed in Phase 5 (settings unification), because an order-size ceiling any exported \
         variable can raise is not a ceiling.\nSet it instead:\n\n    vike-trader config set \
         policy.order_value_max 250\n\nthen unset VIKE_MAX_ORDER_NOTIONAL.\n",
        "no settings file may be named as a write target"
    );
}

#[test]
fn the_daemon_variable_is_refused_the_same_way() {
    let err =
        refuse_removed_env(&env(&[("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL", "1000")])).unwrap_err();
    assert!(err.contains("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL"), "{err}");
    assert!(err.contains("policy.order_value_max 1000"), "{err}");
}

/// One pass, every offender — not one restart per variable.
#[test]
fn both_variables_are_reported_together() {
    let err = refuse_removed_env(&env(&[
        ("VIKE_MAX_ORDER_NOTIONAL", "250"),
        ("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL", "1000"),
    ]))
    .unwrap_err();
    assert!(err.contains("VIKE_MAX_ORDER_NOTIONAL="), "{err}");
    assert!(err.contains("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL="), "{err}");
}

/// The UNREAD-key shape: no replacement key, so no paste-able line — but the refusal still
/// names the variable, the SECTION it used to live in (never a path), and the reason, and it must
/// NOT send the operator to the state root.
#[test]
fn the_unread_state_dir_is_refused_and_offers_no_replacement_line() {
    let err = refuse_removed_env(&env(&[("VIKE_STATE_DIR", "/srv/vike/state")])).unwrap_err();
    assert!(err.contains("VIKE_STATE_DIR"), "{err}");
    assert!(err.contains("NO LONGER READ"), "{err}");
    assert!(err.contains("`config`"), "{err}");
    assert!(err.contains("nothing reads it"), "{err}");
    // `key: None` ⇒ no line at all, and no settings file is named: the SECTION sentence instead.
    assert_eq!(
        err,
        "VIKE_STATE_DIR is set, but VIKE_STATE_DIR is NO LONGER READ — removed in the \
         unread-settings sweep (settings unification), because nothing reads it — its one \
         reader, the desktop's strategy-state sidecar resolver, went with the desktop's local \
         core. ⚠ the state ROOT (`<settings>/state`) is a DIFFERENT directory and is not a \
         replacement for it.\nnothing in the settings database's `config` section reads it any \
         more — the setting was deleted, not moved.\n\nthen unset VIKE_STATE_DIR.\n"
    );
}

/// A blank value configured nothing before, so nobody believes a ceiling is active from one.
#[test]
fn an_empty_or_whitespace_value_is_not_a_belief_worth_refusing() {
    assert_eq!(refuse_removed_env(&env(&[("VIKE_MAX_ORDER_NOTIONAL", "")])), Ok(()));
    assert_eq!(refuse_removed_env(&env(&[("VIKE_MAX_ORDER_NOTIONAL", "   ")])), Ok(()));
}

/// An unparseable or non-positive value still REFUSES (it is set, and someone believes it) —
/// but the suggested line must be one that actually loads, not an echo of the garbage.
#[test]
fn a_garbage_value_still_refuses_but_suggests_a_usable_line() {
    for bad in ["nope", "0", "-5", "NaN"] {
        let err = refuse_removed_env(&env(&[("VIKE_MAX_ORDER_NOTIONAL", bad)])).unwrap_err();
        assert!(err.contains("VIKE_MAX_ORDER_NOTIONAL"), "{bad}: {err}");
        assert!(
            err.contains("policy.order_value_max <a positive number"),
            "{bad} must not be echoed into the suggested line: {err}"
        );
    }
}

/// Every row that names a KEY names one `vike-trader config set` takes — a refusal that sends an
/// operator to a key the writer rejects sends them in a circle.
#[test]
fn every_row_that_names_a_key_names_one_the_writer_accepts() {
    for r in REMOVED_ENV {
        // A per-venue split prints every key it became, and each must be one the writer accepts.
        let also: &[&str] = match r.value {
            ValueMap::KillSwitchEach { also, .. } => also,
            _ => &[],
        };
        for key in r.key.into_iter().chain(also.iter().copied()) {
            if let Some(field) = key.strip_prefix("policy.") {
                let patch: crate::PolicyPatch = toml::from_str(&format!("{field} = 123.0"))
                    .unwrap_or_else(|e| {
                        panic!("{} names `{key}`, which the writer rejects: {e}", r.var)
                    });
                crate::Policy::default()
                    .apply(patch, std::path::Path::new("policy.toml"))
                    .expect("123.0 must be an accepted value for the named key");
            } else if let Some(flag) = key.strip_prefix("flags.") {
                assert!(crate::FLAG_REGISTRY.iter().any(|m| m.field == flag), "{}: {key}", r.var);
            } else if key.starts_with("config.") || key.starts_with("preferences.") {
                assert!(
                    crate::provenance::setting_keys().iter().any(|k| k.key == key),
                    "{}: {key} is not a settings key the loader resolves",
                    r.var
                );
            } else if let Some(rest) = key.strip_prefix("venue.") {
                let (venue, field) = rest.split_once('.').expect("venue.<venue>.<field>");
                assert!(
                    vike_venues::venue_fields::venue_field(
                        venue,
                        &vike_venues::venue_fields::VenueFieldName::normalised(field)
                    )
                    .is_some(),
                    "{}: {key} is not a declared venue field",
                    r.var
                );
            } else {
                panic!("{}: `{key}` is not a shape `vike-trader config set` takes", r.var);
            }
        }
    }
}

/// **A removed variable whose value is itself a secret is refused WITHOUT printing it.**
///
/// The refusal goes to stderr, which is captured by every service manager and every CI log, so
/// echoing the value would turn a startup diagnostic into a credential leak — a worse outcome
/// than the misconfiguration being reported.
#[test]
fn a_secret_valued_variable_is_refused_without_echoing_it() {
    let err = refuse_removed_env(&env(&[("VIKE_SECRETS_PASSPHRASE", "hunter2-correct-horse")]))
        .unwrap_err();
    assert!(err.contains("VIKE_SECRETS_PASSPHRASE"), "{err}");
    assert!(err.contains("NO LONGER READ"), "{err}");
    assert!(
        // secret-absent: the planted passphrase never reaches the refusal
        !err.contains("hunter2-correct-horse"),
        "the refusal must never print the value: {err}"
    );
    // It names where credentials come from, and offers no line to paste (nothing moved).
    assert!(err.contains("settings/db/keys.db"), "{err}");
    assert_eq!(
        err,
        "VIKE_SECRETS_PASSPHRASE is set, but VIKE_SECRETS_PASSPHRASE is NO LONGER READ — removed \
         in the one-store change (settings unification), because nothing consumes it — \
         credentials are read from the settings database, in plaintext.\nCredentials are read \
         from the settings database (<project>/settings/db/keys.db beside rows/settings.db; \
         db/vike.db before the split); nothing reads this variable.\n\nthen unset \
         VIKE_SECRETS_PASSPHRASE.\n",
        "there is no key to set"
    );
}

/// Every row that forbids echoing must be one where echoing would actually matter, and every
/// row that permits it must be one where the operator needs the number back. Stated as a test
/// because `echo_value` is a one-word field that a copy-pasted row gets wrong silently.
#[test]
fn only_rows_with_a_key_to_paste_echo_their_value() {
    for r in REMOVED_ENV {
        assert_eq!(
            r.echo_value,
            r.key.is_some() && r.value != ValueMap::Stdin,
            "{}: a row with no key has no line to paste, so it has no reason to echo, and a \
             Stdin row reads its replacement from stdin — the value never touches this line \
             either",
            r.var
        );
    }
}

/// **Every row names its home as a SECTION word, the credential store, the settings database or
/// nothing.** `refuse_removed_env` picks a key-less row's sentence by matching `file` against
/// `crate::SettingsSection::parse`; any other spelling falls through to the credential-store arm,
/// which prints a path under `<project>/settings/`.
#[test]
fn every_row_names_its_home_as_a_section_word() {
    for r in REMOVED_ENV {
        assert!(
            r.file.is_empty()
                || crate::SettingsSection::parse(r.file).is_some()
                || matches!(r.file, "secrets.env" | "the settings database"),
            "{}: `{}` is neither a settings section nor a known home",
            r.var,
            r.file
        );
    }
}
