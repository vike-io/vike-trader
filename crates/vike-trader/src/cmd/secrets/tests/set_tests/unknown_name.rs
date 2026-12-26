//! The refusal of a NAME plain `set` does not write: hub keys, registry readers, the nearest names.

use super::*;

/// **The hub keys get their own message, and it names the route rather than an editor.** Sending an
/// operator to an editor would be correct about the refusal and wrong about the route:
/// `vike-trader gatewayhub setup` MINTS the gatewayhub's pair, and a hand-pasted 256-bit key that is
/// truncated fails as an opaque auth denial. The five names decision 0288 RETIRED are told the truth
/// instead: read by nothing, and a person signs with its own device key.
///
/// ⚠ The names are COMPOSED, for the literal-harvest reason the tests above give.
#[test]
fn the_hub_keys_refusal_names_the_command_that_mints_them() {
    // ⚠ A retired name is read by nothing, so the "IS read" sentence would lie, and its route is the
    // device key, never a removed verb.
    for (key, service) in [
        (format!("VIKE_{}", "TRADEHUB_OBSERVE_KEY"), "vike-tradehub"),
        (format!("VIKE_{}", "TRADEHUB_CONTROL_KEY"), "vike-tradehub"),
        (format!("VIKE_{}", "TRADEHUB_ADMIN_KEY"), "vike-tradehub"),
        (format!("VIKE_{}", "DATAHUB_OBSERVE_KEY"), "vike-datahub"),
        (format!("VIKE_{}", "DATAHUB_CONTROL_KEY"), "vike-datahub"),
    ] {
        let filed = vike_venues::credential_keys::platform_key_service(&key);
        assert_eq!(filed, Some(service), "{key}");
        let msg = unknown_key_message(&key);
        assert!(msg.contains(&key) && msg.contains("RETIRED (decision 0288)"), "{key}: {msg}");
        assert!(msg.contains("nothing reads this name"), "{key}: {msg}");
        assert!(msg.contains("backend connect"), "{key}: {msg}");
        assert!(msg.contains("vike-trader access"), "{key}: {msg}");
        assert!(msg.contains("backend mint-missing"), "{key}: {msg}");
        // The whole sentence: read by nothing (never "IS read"), and no removed verb to send anyone
        // to (`datahub connect`, `backend setup`, `datahub setup`, `admin-key`, `control-key`,
        // `copy-hub-keys`).
        assert_eq!(
            msg,
            format!(
                "'{key}' is RETIRED (decision 0288): no hub reads a shared tradehub or datahub key \
                 or an admin key any more, so nothing reads this name and nothing mints it — a row \
                 of it a store still holds is dead. Every person and device signs with its OWN \
                 device key: on the server, `vike-trader backend mint-missing` makes this box's and \
                 `vike-trader access` lists, grants and revokes who may do what; another computer \
                 joins with `vike-trader backend connect <host> --server-project <dir>`. Nothing was \
                 changed."
            ),
            "{key}"
        );
    }
    for key in
        [format!("VIKE_{}", "GATEWAYHUB_OBSERVE_KEY"), format!("VIKE_{}", "GATEWAYHUB_CONTROL_KEY")]
    {
        assert!(vike_venues::credential_keys::is_platform_key(&key), "{key}");
        assert_eq!(
            vike_venues::credential_keys::platform_key_service(&key),
            Some("vike-gatewayhub"),
            "{key}: the table is what picks the verb"
        );
        let msg = unknown_key_message(&key);
        assert!(msg.contains("— so this is NOT a line nothing would load"), "{key}: {msg}");
        assert!(msg.contains(&key), "{key}: {msg}");
        assert!(msg.contains("IS read by this workspace"), "{key}: {msg}");
        assert!(msg.contains("gatewayhub setup"), "{key}: it must name the route: {msg}");
        assert!(msg.contains("vike-gatewayhub"), "{key}: which box, by service: {msg}");
    }
    // The gatewayhub's pair, which no crate spells as a variable and so has no registry row,
    // is told what the hub-key table says instead: the sentence may not claim a row that does not
    // exist. Its client half is the copy route, and it never names another service's commands.
    let gateway = format!("VIKE_{}", "GATEWAYHUB_OBSERVE_KEY");
    assert!(registry_readers(&gateway).is_none(), "a registry row appeared: update this arm");
    let gw = unknown_key_message(&gateway);
    assert!(!gw.contains("`vike_config::settings` records"), "{gw}");
    assert!(gw.contains("the gatewayhub daemon reads it out of the hub-key store"), "{gw}");
    assert!(gw.contains("--only gatewayhub"), "the datahub's half is the copy route: {gw}");
    for other in ["backend setup", "backend connect", "datahub setup", "datahub connect"] {
        assert!(!gw.contains(other), "the gatewayhub's refusal names `{other}`: {gw}");
    }
    // …and the arm is NARROW: a name one letter off is not a platform key.
    let near = format!("VIKE_{}", "TRADEHUB_OBSERVE_KEYS");
    assert!(!vike_venues::credential_keys::is_platform_key(&near));
    assert!(!unknown_key_message(&near).contains("256-bit HMAC key"), "{near}");
}

/// **The three hub keys that are NOT half of a pair route to their OWN command, or to none** — the
/// gatewayhub's `Trade` key to `gatewayhub setup` (minted beside its pair), the datahub's strategy-lane
/// key to `backend mint-missing` (minted when absent), the gatewayhub's `Admin` key to nothing
/// because nothing mints it. The service-keyed sentence ("MINTS that service's hub keys") would send
/// an operator to the wrong place for each, and `rm` has the same three routes.
///
/// ⚠ The names are COMPOSED for the literal-harvest reason the tests above give.
#[test]
fn the_keys_that_are_not_half_of_a_pair_get_their_own_route() {
    let trade = format!("VIKE_{}", "GATEWAYHUB_TRADE_KEY");
    let admin = format!("VIKE_{}", "GATEWAYHUB_ADMIN_KEY");
    let lane = format!("VIKE_{}", "DATAHUB_TRADE_KEY");
    for key in [&trade, &admin, &lane] {
        assert!(vike_venues::credential_keys::is_platform_key(key), "{key}");
        assert_eq!(name_owner(key), None, "{key}: a hub key is minted, never typed");
    }

    let msg = unknown_key_message(&trade);
    assert!(msg.contains(&trade) && msg.contains("IS read by this workspace"), "{msg}");
    assert!(msg.contains("vike-trader gatewayhub setup"), "{msg}");
    assert!(msg.contains("--only gatewayhub") && msg.contains("TRADEHUB"), "{msg}");
    // The whole sentence: this key's own minter (never `datahub setup` or `backend setup`), and
    // read by something (never "nothing would ever load").
    assert_eq!(
        msg,
        format!(
            "'{trade}' IS read by this workspace - the vike-gatewayhub reads it out of the hub-key \
             store - so this is NOT a line nothing would load. `set` refuses it because it is not \
             a credential you should ever TYPE: it is a 256-bit HMAC key, and a hand-pasted one \
             that is truncated fails as an opaque auth denial rather than as anything readable.\n\
             → On the vike-gatewayhub box - the one RUNNING it - `vike-trader gatewayhub setup` \
             MINTS the gatewayhub's pair and this order-scope key together and prints each key's \
             id. It never accepts a key and never prints one.\n→ The TRADEHUB that places orders \
             through the gatewayhub holds the SAME key as a client: a tradehub on another project \
             takes it with `vike-trader secrets copy-hub-keys --from-settings-dir <DIR> --only \
             gatewayhub` (database to database, never a value in hand)."
        )
    );

    let msg = unknown_key_message(&lane);
    assert!(msg.contains("vike-trader backend mint-missing"), "{msg}");
    assert!(msg.contains("--only datahub"), "{msg}");
    // The whole sentence: no `gatewayhub setup`, `datahub setup` or `datahub connect` in it.
    assert_eq!(
        msg,
        format!(
            "'{lane}' IS read by this workspace - the vike-datahub reads it out of the hub-key \
             store - so this is NOT a line nothing would load. `set` refuses it because it is not \
             a credential you should ever TYPE: it is a 256-bit HMAC key, and a hand-pasted one \
             that is truncated fails as an opaque auth denial rather than as anything readable.\n\
             → On the vike-datahub box - the one RUNNING it - `vike-trader backend mint-missing` \
             MINTS this strategy-lane key when the store lacks it (the server install runs it at \
             every start) and prints its id. It never accepts a key and never prints one.\n→ The \
             TRADEHUB that opens the strategy lane holds the SAME key as a client: a tradehub on \
             another project takes it with `vike-trader secrets copy-hub-keys --from-settings-dir \
             <DIR> --only datahub` (database to database, never a value in hand)."
        )
    );

    // The admin key has NO minter, and the refusal must not invent one.
    let msg = unknown_key_message(&admin);
    assert!(msg.contains(&admin) && msg.contains("MINTED BY NOTHING"), "{msg}");
    assert_eq!(
        msg,
        format!(
            "'{admin}' is the gatewayhub's ADMIN key: it is NAMED in the hub-key table and MINTED \
             BY NOTHING today, because the gatewayhub's `Account` scope stays refused. There is no \
             command to run, and `set` refuses it because it is not a credential you should ever \
             TYPE."
        ),
        "no command mints the gatewayhub admin key"
    );

    // `rm` names the same routes (and `setup --rotate`, since a delete is a replace).
    use super::delete::hub_key_message;
    let svc = vike_venues::credential_keys::GATEWAYHUB_SERVICE;
    let msg = hub_key_message(&trade, svc);
    assert_eq!(
        msg,
        format!(
            "'{trade}' is the order-scope hub key of vike-gatewayhub, and a hub key is not deleted \
             by name: every tradehub that places orders through it signs with this key, so \
             removing it locks them all out. On the vike-gatewayhub box, `vike-trader gatewayhub \
             setup --rotate` MINTS new gatewayhub keys (the pair and this key together), which is \
             how it is replaced. Nothing was changed."
        ),
        "`setup --rotate`, never `backend setup`"
    );
    let msg = hub_key_message(&lane, vike_venues::credential_keys::DATAHUB_SERVICE);
    assert_eq!(
        msg,
        format!(
            "'{lane}' is the strategy-lane hub key of vike-datahub, and a hub key is not deleted \
             by name: every tradehub that opens the lane signs with it, so removing it locks them \
             all out. On the vike-datahub box, `vike-trader backend mint-missing` mints it when the \
             store lacks it, and no command replaces a held one. Nothing was changed."
        ),
        "`backend mint-missing`, and no `setup`"
    );
    let msg = hub_key_message(&admin, svc);
    assert_eq!(
        msg,
        format!(
            "'{admin}' is the ADMIN hub key of vike-gatewayhub: it is named in the hub-key table \
             and minted by nothing, and a hub key is not deleted by name. There is no command that \
             replaces it. Nothing was changed."
        ),
        "minted by nothing, and no `setup`"
    );
    // …and the pairs decision 0288 retired are said in `set`'s words: read by nothing, no minter.
    // `the_hub_keys_refusal_names_the_command_that_mints_them` pins that sentence word for word
    // for this very name, so it names no `setup` verb.
    let pair = format!("VIKE_{}", "DATAHUB_OBSERVE_KEY");
    let msg = hub_key_message(&pair, vike_venues::credential_keys::DATAHUB_SERVICE);
    assert_eq!(msg, super::set::retired_hub_key_message(&pair));
    assert!(msg.contains("nothing mints it"), "{msg}");
}

/// **An unknown NAME is refused BY NAME, and the message points at real ones** — the nearest
/// names plain `set` writes, and the `--id` route.
///
/// The lower-case case is separate because it is the likeliest near-miss and Levenshtein scores
/// it as far away as a different venue — every letter differs.
#[test]
fn an_unknown_name_is_refused_by_name_with_the_nearest_real_ones() {
    let real = format!("VIKE_{}", "ALERT_TELEGRAM_TOKEN");
    let truncated = &real[..real.len() - 1];
    let extended = format!("{real}X");

    let msg = unknown_key_message(truncated);
    assert!(msg.contains(truncated), "the refusal must name the key: {msg}");
    assert!(msg.contains(&real), "…and suggest the real one: {msg}");
    assert!(msg.contains("--id <ID> <FIELD>"), "…and the account route: {msg}");

    assert_eq!(nearest_keys(&real.to_lowercase()), vec![real.clone()]);
    assert!(nearest_keys(&extended).contains(&real));

    // Nonsense suggests NOTHING, and says where every key name is instead. Three unrelated
    // names presented as guesses is worse than the bare refusal.
    assert!(nearest_keys("totally-unrelated-nonsense").is_empty());
    let far = unknown_key_message("totally-unrelated-nonsense");
    assert!(far.contains("nothing would ever load"), "{far}");
    assert!(far.contains("vike-trader config show"), "{far}");
    assert!(!far.contains("did you mean"), "{far}");
    assert!(!far.contains("with an editor"), "the editor route is the dead one: {far}");
}

/// …and the same claim as a PROPERTY over the whole registry, so the arm cannot be right for the
/// names above and wrong for the next one added.
///
/// Both directions, because either alone is satisfiable by a message that says nothing: every
/// declared name `set` does not write by name must be told it is read and by whom, and pointed at
/// `--id`; and a name the registry does NOT carry must still get the original sentence.
#[test]
fn the_unread_sentence_is_printed_only_where_no_registry_row_names_the_key() {
    let mut checked = 0usize;
    let mut settable = 0usize;
    for s in all_settings() {
        // The names `set` writes by name never reach this message at all.
        if name_owner(s.name).is_some() {
            settable += 1;
            continue;
        }
        let msg = unknown_key_message(s.name);
        // A RETIRED hub key keeps registry rows (the tests' seam, the startup refusal) yet is read by
        // nothing in production, so it is told THAT rather than who reads it.
        if vike_venues::credential_keys::is_retired_hub_key(s.name) {
            assert!(msg.contains("RETIRED (decision 0288)"), "{}: {msg}", s.name);
            checked += 1;
            continue;
        }
        assert!(
            msg.contains("IS read by this workspace"),
            "{} has a registry row and must not be called unread: {msg}",
            s.name
        );
        assert!(msg.contains(s.krate), "{}: the refusal must name {}: {msg}", s.name, s.krate);
        if vike_venues::credential_keys::platform_key_service(s.name).is_none() {
            assert!(msg.contains("--id <ID> <FIELD>"), "{}: the account route: {msg}", s.name);
        }
        checked += 1;
    }
    assert!(checked > 0, "the registry carries no refused rows — this test proved nothing");
    assert!(settable > 0, "no registry name is settable — the writer reaches nothing");

    let unread = "totally-unrelated-nonsense";
    assert!(registry_readers(unread).is_none());
    assert!(unknown_key_message(unread).contains("nothing would ever load"));
}

#[test]
fn edit_distance_is_the_ordinary_one() {
    assert_eq!(edit_distance("", ""), 0);
    assert_eq!(edit_distance("abc", "abc"), 0);
    assert_eq!(edit_distance("abc", ""), 3);
    assert_eq!(edit_distance("", "abc"), 3);
    assert_eq!(edit_distance("kitten", "sitting"), 3);
}
