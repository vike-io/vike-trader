//! The one check: a row, a role, a revoke and a signature, each refused by name.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::auth::{DATAHUB_DOMAIN, VerbScope};

const NONCE: [u8; 32] = [7u8; 32];

/// A list over a map the test edits between calls, as a store is edited between reads.
fn list_of(rows: Arc<Mutex<HashMap<String, AccessEntry>>>) -> AccessList {
    AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned())
}

fn row(key: &DeviceKey, role: &str) -> AccessEntry {
    AccessEntry {
        person: "alice".into(),
        device: "macbook".into(),
        role: role.into(),
        public_key: key.public_key().to_vec(),
        revoked: false,
    }
}

#[test]
fn a_role_admits_every_scope_up_to_its_own_and_never_trade() {
    assert!(Role::Reader.admits_scope(Scope::Read));
    assert!(!Role::Reader.admits_scope(Scope::Write));
    assert!(Role::Trader.admits_scope(Scope::Write));
    assert!(!Role::Trader.admits_scope(Scope::Account));
    assert!(Role::Admin.admits_scope(Scope::Account));
    assert!(
        Role::Backtester.admits_scope(Scope::Read) && Role::Backtester.admits_scope(Scope::Write)
    );
    assert!(!Role::Backtester.admits_scope(Scope::Account));
    for role in ROLES {
        assert!(!role.admits_scope(Scope::Trade), "{role} must not admit Trade");
    }
    assert_eq!(ROLES.map(Role::word), ["reader", "backtester", "trader", "admin"]);
}

/// **A role's place in `ROLES` is its wire code** (the gatewayhub's `InviteOutcome::Registered.role`): the four places
/// are pinned, so a reorder fails here and a new role is appended.
#[test]
fn a_roles_place_in_roles_is_pinned() {
    let places: Vec<(usize, &str)> = ROLES.into_iter().map(Role::stored).enumerate().collect();
    assert_eq!(places, [(0, "observe"), (1, "backtester"), (2, "control"), (3, "admin")]);
}

/// The role words, and the column's: a stored `observe`/`control` reads as `reader`/`trader`, each role is written
/// in the word every list's `CHECK` takes, and no other word (a scope's `trade`, a capital) names a role.
#[test]
fn a_role_reads_its_stored_word_and_its_own_and_nothing_else() {
    for role in ROLES {
        assert_eq!(Role::from_word(role.word()), Some(role));
        assert_eq!(Role::from_stored(role.stored()), Some(role));
        assert_eq!(Role::from_stored(role.word()), Some(role), "the moved list's word");
    }
    assert_eq!(ROLES.map(Role::stored), ["observe", "backtester", "control", "admin"]);
    assert_eq!(Role::from_stored("observe"), Some(Role::Reader));
    assert_eq!(Role::from_stored("control"), Some(Role::Trader));
    for word in ["observe", "control", "trade", "Admin", ""] {
        assert_eq!(Role::from_word(word), None, "{word:?} is no role word");
    }
    for word in ["trade", "Admin", "user", ""] {
        assert_eq!(Role::from_stored(word), None, "{word:?} names no role");
    }
}

#[test]
fn a_device_signature_verifies_only_for_its_own_row_scope_nonce_and_domain() {
    let (key, document) = DeviceKey::generate().expect("generate");
    assert_eq!(DeviceKey::from_pkcs8(&document).expect("reload").key_id(), key.key_id());
    let rows = Arc::new(Mutex::new(HashMap::from([(key.key_id(), row(&key, "control"))])));
    let list = list_of(Arc::clone(&rows));
    let sig = key.sign(DATAHUB_DOMAIN, &NONCE, 7, Scope::Write);

    let person = verify_person(
        &list,
        DATAHUB_DOMAIN,
        &NONCE,
        7,
        &key.key_id(),
        Scope::Write,
        &sig,
        Hub::Datahub,
    )
    .unwrap();
    assert_eq!((person.person.as_str(), person.device.as_str()), ("alice", "macbook"));

    let refused = |nonce: &[u8; 32], version, scope, domain| {
        verify_person(&list, domain, nonce, version, &key.key_id(), scope, &sig, Hub::Datahub)
            .unwrap_err()
    };
    assert_eq!(refused(&[8u8; 32], 7, Scope::Write, DATAHUB_DOMAIN), AccessRefusal::Signature);
    assert_eq!(refused(&NONCE, 8, Scope::Write, DATAHUB_DOMAIN), AccessRefusal::Signature);
    assert_eq!(refused(&NONCE, 7, Scope::Read, DATAHUB_DOMAIN), AccessRefusal::Signature);
    assert_eq!(refused(&NONCE, 7, Scope::Write, INVITE_DOMAIN), AccessRefusal::Signature);
    assert_eq!(refused(&NONCE, 7, Scope::Account, DATAHUB_DOMAIN), AccessRefusal::Role);

    // Another device's signature under this row's id.
    let (other, _) = DeviceKey::generate().unwrap();
    let forged = other.sign(DATAHUB_DOMAIN, &NONCE, 7, Scope::Write);
    assert_eq!(
        verify_person(
            &list,
            DATAHUB_DOMAIN,
            &NONCE,
            7,
            &key.key_id(),
            Scope::Write,
            &forged,
            Hub::Datahub
        ),
        Err(AccessRefusal::Signature)
    );
    // A row whose public key is not the one its id names.
    rows.lock().unwrap().insert(other.key_id(), row(&key, "control"));
    assert_eq!(
        verify_person(
            &list,
            DATAHUB_DOMAIN,
            &NONCE,
            7,
            &other.key_id(),
            Scope::Write,
            &sig,
            Hub::Datahub
        ),
        Err(AccessRefusal::Signature)
    );
    assert_eq!(
        verify_person(
            &list,
            DATAHUB_DOMAIN,
            &NONCE,
            7,
            "nk-0000000000000000",
            Scope::Read,
            &sig,
            Hub::Datahub
        ),
        Err(AccessRefusal::Unknown)
    );
}

#[test]
fn a_revoke_or_a_lowered_role_refuses_the_next_check_at_once() {
    let (key, _) = DeviceKey::generate().unwrap();
    let rows = Arc::new(Mutex::new(HashMap::from([(key.key_id(), row(&key, "control"))])));
    let list = list_of(Arc::clone(&rows));
    assert!(admit(&list, &key.key_id(), Scope::Write).is_ok());

    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "observe".into();
    assert_eq!(admit(&list, &key.key_id(), Scope::Write), Err(AccessRefusal::Role));
    assert!(admit(&list, &key.key_id(), Scope::Read).is_ok());

    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().revoked = true;
    assert_eq!(admit(&list, &key.key_id(), Scope::Read), Err(AccessRefusal::Revoked));
}

/// **The store policy, pinned once for every hub**: a row is read afresh at each call, a store that fails a lookup
/// reaches the daemon's hook with its error and admits nobody, a failed `held` counts as held, and a list without a
/// store holds nothing.
#[test]
fn a_store_list_reads_afresh_an_unreadable_store_admits_nobody_and_a_failed_held_counts_as_held() {
    let (key, _) = DeviceKey::generate().unwrap();
    let rows = Arc::new(Mutex::new(HashMap::from([(key.key_id(), row(&key, "control"))])));
    let broken = Arc::new(Mutex::new(false));
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    let list = {
        let (rows, find_broken, held_broken) =
            (Arc::clone(&rows), Arc::clone(&broken), Arc::clone(&broken));
        let heard = Arc::clone(&heard);
        AccessList::from_store(
            move |key_id| {
                if *find_broken.lock().unwrap() {
                    return Err("database is locked");
                }
                Ok(rows.lock().unwrap().get(key_id).cloned())
            },
            move || {
                if *held_broken.lock().unwrap() { Err("database is locked") } else { Ok(false) }
            },
            move |e| heard.lock().unwrap().push(e.to_string()),
        )
    };
    assert!(admit(&list, &key.key_id(), Scope::Write).is_ok());
    assert!(!list.held(), "a readable `held` answers for itself");
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().revoked = true;
    assert_eq!(
        admit(&list, &key.key_id(), Scope::Write),
        Err(AccessRefusal::Revoked),
        "read afresh"
    );
    assert!(heard.lock().unwrap().is_empty(), "nothing failed yet");

    *broken.lock().unwrap() = true;
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().revoked = false;
    assert_eq!(
        admit(&list, &key.key_id(), Scope::Read),
        Err(AccessRefusal::Unknown),
        "admits nobody"
    );
    assert!(list.held(), "a failed `held` counts as held, so the refusal is the lookup's");
    assert_eq!(
        *heard.lock().unwrap(),
        ["database is locked"],
        "the hook hears the find error, once"
    );

    let none = AccessList::without_store();
    assert_eq!(admit(&none, &key.key_id(), Scope::Read), Err(AccessRefusal::Unknown));
    assert!(!none.held(), "no store holds no row: NO_DEVICE_REGISTERED");
}

/// The server box's own devices: valid names, distinct rows, a role each, and the `admin` row first.
#[test]
fn the_server_devices_are_valid_distinct_rows_with_the_admin_row_first() {
    assert_eq!(SERVER_DEVICES[0], OWNER_SERVER_DEVICE);
    let words: Vec<_> =
        SERVER_DEVICES.iter().map(|d| (d.person, d.device, d.role.word())).collect();
    assert_eq!(
        words,
        [
            ("owner", "server", "admin"),
            ("server", "backtesthub", "reader"),
            ("owner", "telegram", "trader"),
            ("server", "tradehub", "reader"),
            ("server", "accesshub", "backtester"),
        ]
    );
    let doors: Vec<_> = SERVER_DEVICES.iter().filter(|d| d.acts_for_users).collect();
    assert_eq!(doors, [&ACCESSHUB_DEVICE], "the door is the one row that acts for users");
    for (i, d) in SERVER_DEVICES.iter().enumerate() {
        assert!(valid_name(d.person) && valid_name(d.device), "{d:?}");
        assert!(
            SERVER_DEVICES[..i].iter().all(|o| (o.person, o.device) != (d.person, d.device)),
            "{d:?}"
        );
    }
}

/// **A server device enters only the hubs its row names** (decision 0288's amendment of 2026-12-10): the
/// backtesthub's key the datahub and the strategy builder, the tradehub's the builder alone, Telegram's the tradehub
/// alone, the owner's server device every hub a person reaches; a person's own device every hub but the builder. A
/// valid signature of a server device at another hub is refused by name.
#[test]
fn a_server_device_enters_only_the_hubs_its_row_names() {
    use Hub::{Backtesthub, Datahub, Gatewayhub, StrategyBuilder, Tradehub};
    let hubs = [Tradehub, Datahub, Backtesthub, Gatewayhub, StrategyBuilder];
    let entered = |d: &ServerDevice| {
        hubs.into_iter().filter(|h| enters(d.person, d.device, *h)).collect::<Vec<_>>()
    };
    assert_eq!(entered(&BACKTESTHUB_DEVICE), [Datahub, StrategyBuilder]);
    assert_eq!(entered(&TRADEHUB_DEVICE), [StrategyBuilder]);
    assert_eq!(entered(&TELEGRAM_DEVICE), [Tradehub]);
    assert_eq!(entered(&OWNER_SERVER_DEVICE), [Tradehub, Datahub, Backtesthub]);
    assert_eq!(
        entered(&ACCESSHUB_DEVICE),
        [Datahub, Backtesthub],
        "the door: the data plane alone"
    );
    let person = hubs.into_iter().filter(|h| enters("alice", "macbook", *h)).collect::<Vec<_>>();
    assert_eq!(person, [Tradehub, Datahub, Backtesthub, Gatewayhub], "a person's device");

    let (key, _) = DeviceKey::generate().unwrap();
    let backtesthub = AccessEntry {
        person: BACKTESTHUB_DEVICE.person.into(),
        device: BACKTESTHUB_DEVICE.device.into(),
        role: BACKTESTHUB_DEVICE.role.stored().into(),
        public_key: key.public_key().to_vec(),
        revoked: false,
    };
    let list = list_of(Arc::new(Mutex::new(HashMap::from([(key.key_id(), backtesthub)]))));
    let sig = key.sign(DATAHUB_DOMAIN, &NONCE, 7, Scope::Read);
    let at = |hub| {
        verify_person(&list, DATAHUB_DOMAIN, &NONCE, 7, &key.key_id(), Scope::Read, &sig, hub)
    };
    assert!(at(Datahub).is_ok(), "the hub it dials");
    assert_eq!(at(Tradehub), Err(AccessRefusal::Hub), "the trading hub refuses it");
    assert_eq!(at(Backtesthub), Err(AccessRefusal::Hub));
}

/// **Lock 4 of the door's seven** (the cloud design's row 10.3, item 8): the door's own key, valid and at its stored
/// `backtester`, is refused by name at the tradehub, the gatewayhub and the strategy builder, and enters the two
/// research hubs alone.
#[test]
fn the_doors_key_is_refused_at_every_hub_but_the_two_research_hubs() {
    use Hub::{Backtesthub, Datahub, Gatewayhub, StrategyBuilder, Tradehub};
    let (key, _) = DeviceKey::generate().unwrap();
    let door = AccessEntry {
        person: ACCESSHUB_DEVICE.person.into(),
        device: ACCESSHUB_DEVICE.device.into(),
        role: ACCESSHUB_DEVICE.role.stored().into(),
        public_key: key.public_key().to_vec(),
        revoked: false,
    };
    assert_eq!(ACCESSHUB_DEVICE.role, Role::Backtester);
    let list = list_of(Arc::new(Mutex::new(HashMap::from([(key.key_id(), door)]))));
    let sig = key.sign(DATAHUB_DOMAIN, &NONCE, 7, Scope::Read);
    let at = |hub| {
        verify_person(&list, DATAHUB_DOMAIN, &NONCE, 7, &key.key_id(), Scope::Read, &sig, hub)
    };
    for hub in [Tradehub, Gatewayhub, StrategyBuilder] {
        assert_eq!(at(hub), Err(AccessRefusal::Hub), "{hub:?}");
    }
    for hub in [Datahub, Backtesthub] {
        assert!(at(hub).is_ok(), "{hub:?}");
    }
}

/// **Only the door names a user, and it names one always, at `backtester` and never above** (the cloud plan's row
/// 10.4): a person's device works for `local` and names no other user and no tariff; the door's row must name a valid
/// user, may name a tariff, and is refused when its row was edited to any other role.
#[test]
fn only_the_door_names_a_user_and_a_tariff_and_only_at_backtester() {
    let as_row = |person: &str, device: &str, role: Role| Person {
        key_id: "nk-x".into(),
        person: person.into(),
        device: device.into(),
        role,
        user: LOCAL_USER_ID.into(),
        tariff: None,
    };
    let alice = as_row("alice", "macbook", Role::Trader);
    let local = Ok((LOCAL_USER_ID.to_string(), None));
    assert_eq!(acting_for(&alice, None, None), local);
    assert_eq!(acting_for(&alice, Some(LOCAL_USER_ID), None), local);
    assert_eq!(
        acting_for(&alice, Some("u42"), None),
        Err(AccessRefusal::User),
        "a person names no user"
    );
    assert_eq!(acting_for(&alice, None, Some("pro")), Err(AccessRefusal::User), "nor a tariff");
    let backtesthub =
        as_row(BACKTESTHUB_DEVICE.person, BACKTESTHUB_DEVICE.device, Role::Backtester);
    assert_eq!(
        acting_for(&backtesthub, Some("u42"), None),
        Err(AccessRefusal::User),
        "nor a daemon"
    );

    let door = as_row(ACCESSHUB_DEVICE.person, ACCESSHUB_DEVICE.device, Role::Backtester);
    assert_eq!(acting_for(&door, Some("u42"), Some("pro")), Ok(("u42".into(), Some("pro".into()))));
    assert_eq!(acting_for(&door, Some("u42"), None), Ok(("u42".into(), None)));
    assert_eq!(
        acting_for(&door, None, None),
        Err(AccessRefusal::User),
        "the door always names its user"
    );
    let long = "u".repeat(65);
    for bad in ["", "../u42", "u 42", long.as_str()] {
        assert_eq!(
            acting_for(&door, Some(bad), None),
            Err(AccessRefusal::User),
            "{bad:?}: a folder"
        );
    }
    assert_eq!(acting_for(&door, Some("u42"), Some("pro tier")), Err(AccessRefusal::User));
    for role in [Role::Reader, Role::Trader, Role::Admin] {
        let raised = as_row(ACCESSHUB_DEVICE.person, ACCESSHUB_DEVICE.device, role);
        assert_eq!(acting_for(&raised, Some("u42"), None), Err(AccessRefusal::Role), "{role}");
    }
}

/// **No door-named user is a reserved one, in any spelling** (the strings audit's D7; the owner's ruling of 2026-12-13):
/// `local` is the install's own devices' user and its home is the owner's. A device's own connection still works for
/// `local`; the door naming `local`, or any other spelling of it (which a case-insensitive filesystem files in the
/// owner's home), is refused by its own reason, at any tariff.
#[test]
fn a_door_never_names_a_reserved_user_in_any_spelling() {
    let as_row = |person: &str, device: &str, role: Role| Person {
        key_id: "nk-x".into(),
        person: person.into(),
        device: device.into(),
        role,
        user: LOCAL_USER_ID.into(),
        tariff: None,
    };
    let local = Ok((LOCAL_USER_ID.to_string(), None));
    let owner = as_row(OWNER_SERVER_DEVICE.person, OWNER_SERVER_DEVICE.device, Role::Admin);
    assert_eq!(acting_for(&owner, None, None), local, "the owner's own path");
    assert_eq!(acting_for(&owner, Some(LOCAL_USER_ID), None), local);
    let door = as_row(ACCESSHUB_DEVICE.person, ACCESSHUB_DEVICE.device, Role::Backtester);

    for spelled in [LOCAL_USER_ID, "Local", "LOCAL", "lOCAL", "locaL"] {
        assert!(reserved_user_id(spelled), "{spelled}");
        if spelled != LOCAL_USER_ID {
            assert_eq!(
                acting_for(&owner, Some(spelled), None),
                Err(AccessRefusal::User),
                "{spelled}"
            );
        }
        for tariff in [None, Some("pro")] {
            assert_eq!(
                acting_for(&door, Some(spelled), tariff),
                Err(AccessRefusal::ReservedUser),
                "{spelled} {tariff:?}"
            );
        }
    }
    for user in ["u42", "locale", "local1", "loca", "u_local", ""] {
        assert!(!reserved_user_id(user), "{user:?}");
    }
    // The library's home is no plain name, so no handshake can name it.
    assert_eq!(acting_for(&door, Some(".library"), None), Err(AccessRefusal::User));
    // The reason is the log's, naming the id (the wire's answer is every refusal's: `handshake_tests.rs`).
    assert!(AccessRefusal::ReservedUser.as_str().contains(LOCAL_USER_ID));
}

/// The per-write re-check: a person's row decides afresh, against the write's own row of the command table, a
/// shared-key connection has none to read, and a person on a hub holding no list is refused.
#[test]
fn the_write_recheck_reads_the_row_again_and_passes_a_shared_key() {
    let (key, _) = DeviceKey::generate().unwrap();
    let rows = Arc::new(Mutex::new(HashMap::from([(key.key_id(), row(&key, "control"))])));
    let list = list_of(Arc::clone(&rows));
    let alice = admit(&list, &key.key_id(), Scope::Write).unwrap();
    let backfill = CommandRoles::of_scope(VerbScope::Write, false);
    let save = CommandRoles::of_scope(VerbScope::Write, true);

    assert_eq!(recheck(Some(&list), Some(&alice), backfill), Ok(()));
    assert_eq!(recheck(None, None, backfill), Ok(()), "a shared key has no row");
    assert_eq!(recheck(None, Some(&alice), backfill), Err(AccessRefusal::Unknown));

    // Lowered to `backtester` since connect: its next write is judged by the table, not by the scope it holds.
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "backtester".into();
    assert_eq!(recheck(Some(&list), Some(&alice), backfill), Err(AccessRefusal::Role));
    assert_eq!(recheck(Some(&list), Some(&alice), save), Ok(()));
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "observe".into();
    assert_eq!(recheck(Some(&list), Some(&alice), save), Err(AccessRefusal::Role));
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().revoked = true;
    assert_eq!(recheck(Some(&list), Some(&alice), backfill), Err(AccessRefusal::Revoked));
}

/// **The one judge, its whole matrix**: the ladder by its lowest rung, `backtester` by the allow-list alone, nobody a
/// daemon's channel, and a row the table did not open (every new command's) closed to `backtester` whatever its rung.
#[test]
fn role_may_is_the_ladder_plus_the_backtester_allow_list() {
    let read = |backtester| CommandRoles::of_scope(VerbScope::Read, backtester);
    let write = |backtester| CommandRoles::of_scope(VerbScope::Write, backtester);
    let admin = CommandRoles { least: Some(Role::Admin), backtester: false, writes: true };
    let lane = CommandRoles::of_scope(VerbScope::Trade, true);
    // Rows: reader, backtester, trader, admin (ROLES' order).
    let table = [
        (read(false), [true, false, true, true]),
        (read(true), [true, true, true, true]),
        (write(false), [false, false, true, true]),
        (write(true), [false, true, true, true]),
        (admin, [false, false, false, true]),
        (lane, [false, false, false, false]),
    ];
    for (command, want) in table {
        for (role, want) in ROLES.into_iter().zip(want) {
            assert_eq!(role_may(role, command), want, "{role} {command:?}");
        }
    }
    for needs in [VerbScope::Read, VerbScope::Write, VerbScope::Trade] {
        let new_command = CommandRoles::of_scope(needs, false);
        assert!(
            !role_may(Role::Backtester, new_command),
            "a new {needs:?} command is closed to backtester"
        );
    }
}

#[test]
fn an_invitation_proof_binds_its_secret_and_nonce_and_is_no_auth_tag() {
    let stored = invite_auth_secret("s3cret");
    let proof = invite_proof("s3cret", &NONCE, 9);
    assert!(invite_proof_verifies(&stored, &NONCE, 9, &proof));
    assert!(!invite_proof_verifies(&stored, &[1u8; 32], 9, &proof));
    assert!(!invite_proof_verifies(&invite_auth_secret("other"), &NONCE, 9, &proof));
    assert!(!invite_proof_verifies(
        &[],
        &NONCE,
        9,
        &sign(INVITE_DOMAIN, &[], &NONCE, 9, Scope::Read)
    ));
    // The same key under the hubs' auth domain is a different tag.
    assert!(!verify(DATAHUB_DOMAIN, &stored, &NONCE, 9, Scope::Read, &proof));
}

#[test]
fn names_and_ssh_keys_are_refused_unless_exactly_their_shape() {
    for good in ["alice", "a", "0pc", "macbook-pro_2", "x".repeat(32).as_str()] {
        assert!(valid_name(good), "{good}");
    }
    for bad in ["", "Alice", "-a", "_a", "a b", "a\"b", "a\n", "x".repeat(33).as_str(), "ä"] {
        assert!(!valid_name(bad), "{bad:?}");
    }
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBeY8sZr3o6R0x8T1v9Kc2QmN4yXh7pJwLfGd5uVbE0a";
    assert!(valid_ssh_key(key));
    for bad in [
        format!("{key} alice@pc"),
        format!("{key}\n"),
        key.replace("ssh-ed25519", "ssh-rsa"),
        format!("command=\"sh\" {key}"),
        key.replacen('B', "\"", 1),
        key[..key.len() - 1].to_string(),
    ] {
        assert!(!valid_ssh_key(&bad), "{bad:?}");
    }
}

/// Each owned signer lends the matching [`Signer`]; `Debug` names the kind and the key id, never a byte.
#[test]
fn a_hub_signer_lends_its_kind_and_its_debug_shows_no_byte() {
    let (key, _) = DeviceKey::generate().expect("a key");
    let device = HubSigner::Device(key.clone());
    assert!(matches!(Signer::from(&device), Signer::Device(k) if k.key_id() == key.key_id()));
    assert_eq!(format!("{device:?}"), format!("HubSigner::Device({})", key.key_id()));
    let shared = HubSigner::Shared(b"shared-secret".to_vec());
    assert!(matches!(Signer::from(&shared), Signer::Shared(b"shared-secret")));
    assert_eq!(format!("{shared:?}"), "HubSigner::Shared");
}

/// A row's `writes` column (what every hub records in the activity journal, row 11.1) starts as its scope: `Write`
/// writes, a read and the daemons' channel do not, whatever the `backtester` column says. Each hub corrects the rows
/// its scope gets wrong in its own table (its client crate's `command_roles` tests pin them verb by verb).
#[test]
fn a_rows_writes_column_starts_as_its_scope() {
    for backtester in [false, true] {
        assert!(CommandRoles::of_scope(VerbScope::Write, backtester).writes);
        assert!(!CommandRoles::of_scope(VerbScope::Read, backtester).writes);
        assert!(!CommandRoles::of_scope(VerbScope::Trade, backtester).writes);
    }
}

/// **A registration proof verifies for the key, the device and the time it was made for, and for nothing else** (the
/// cloud plan's row 11.3): another key's public half, another device name, another second or a hub login's signature
/// over the same bytes are each refused.
#[test]
fn a_registration_proof_names_its_key_device_and_time() {
    let (key, _) = DeviceKey::generate().unwrap();
    let (other, _) = DeviceKey::generate().unwrap();
    let proof = registration_proof(&key, "laptop", 1_765_400_000);
    let public = key.public_key();
    assert!(registration_proof_verifies(&public, "laptop", 1_765_400_000, &proof));
    assert!(!registration_proof_verifies(&other.public_key(), "laptop", 1_765_400_000, &proof));
    assert!(!registration_proof_verifies(&public, "desktop", 1_765_400_000, &proof));
    assert!(!registration_proof_verifies(&public, "laptop", 1_765_400_001, &proof));
    let login = key.sign(DATAHUB_DOMAIN, &[0; 32], 0, Scope::Read);
    assert!(!registration_proof_verifies(&public, "laptop", 1_765_400_000, &login));
}
