//! The `TradeId` contract: an empty fill identifier is IMPOSSIBLE TO CONSTRUCT.
//!
//! `trade_id` is the dedup key for the whole money lane — `Engine::on_event` guards
//! `Account::apply_fill` with it, and `vike_execution::recon::diff` decides whether a venue-reported fill
//! is already booked by looking it up in `seen_trade_ids`. Both guards used to be written
//! `if !fill.trade_id.is_empty()`, so an EMPTY id did not dedup badly — it skipped dedup ENTIRELY
//! and the fill was applied unconditionally. On a live daemon that re-booked commission and realized
//! PnL. Five venue mappers reached the field through `unwrap_or_default()`, which on a string is `""`.
//!
//! These tests pin the type-level half of the cure. The behavioural half (each venue's chosen
//! drop/synthesize policy) is pinned in that venue's own crate.
//!
//! ⚠ The most important property here is NOT tested by any assertion and cannot be: that `TradeId`
//! implements no [`Default`], which is what makes `unwrap_or_default()` a COMPILE error at every
//! producing site. `default_is_not_implemented_and_that_is_the_whole_point` documents it and
//! `trybuild`-free proof is left to the compiler: adding `#[derive(Default)]` to `TradeId` would make
//! the five reverted mapper sites compile again, which is precisely the regression to prevent.

use vike_model::events::{FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_order_sessions::test_support::key;

#[test]
fn new_refuses_the_empty_string() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            assert!(TradeId::new("").is_err(), "an empty trade_id must not be constructible");
            assert!(TradeId::new(String::new()).is_err());
            assert!(TradeId::new(String::from("")).is_err());
        },
    )
}

#[test]
fn new_accepts_any_non_empty_id() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            assert_eq!(TradeId::new("t1").unwrap().text(), "t1");
            // A single space is not empty. Refusing it would be a DIFFERENT rule (a trimming rule), and
            // inventing one would silently discard a venue id that is legitimately whitespace-ish.
            assert_eq!(TradeId::new(" ").unwrap().text(), " ");
            assert_eq!(TradeId::new("0").unwrap().text(), "0");
            // 77-char polymarket-style token ids and long composite ids are ordinary values.
            let long = "a".repeat(200);
            assert_eq!(TradeId::new(&long).unwrap().text().as_str(), long);
        },
    )
}

#[test]
fn prefixed_is_non_empty_even_when_the_rest_renders_empty() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // The whole point of `prefixed`: a static non-empty prefix makes the result non-empty BY
            // CONSTRUCTION, so a minting site needs no `Result` and no `unwrap`.
            assert_eq!(TradeId::prefixed("EXT-ORD-", "").text(), "EXT-ORD-");
            assert_eq!(TradeId::prefixed("paper-", 7).text(), "paper-7");
            assert_eq!(
                TradeId::prefixed("EXT-ORD-", format_args!("{}-{}", "binance", "v9")).text(),
                "EXT-ORD-binance-v9"
            );
        },
    )
}

/// **`prefixed` mints the text `format!("{prefix}{rest}")` always minted, byte for byte**: a trade id is journaled,
/// snapshotted and deduped, so a minted id may not change by one byte when its build does. Over every prefix a
/// minting site names, rests of every `Display` kind a site passes, and lengths either side of the 24-byte inline
/// boundary; equal as text, as a `TradeId` and on the wire.
#[test]
fn prefixed_text_is_the_format_macros_byte_for_byte() {
    vike_order_sessions::test_support::in_table(|| {
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::test_support::table(),
            || {
                fn same(prefix: &'static str, rest: impl std::fmt::Display + Copy) {
                    let old = format!("{prefix}{rest}");
                    let new = TradeId::prefixed(prefix, rest);
                    assert_eq!(new.text().as_bytes(), old.as_bytes(), "{prefix:?} + {old:?}");
                    assert_eq!(new, TradeId::new(&old).unwrap(), "{old:?}");
                    assert_eq!(
                        serde_json::to_string(&new).unwrap(),
                        serde_json::to_string(&old).unwrap()
                    );
                }
                let prefixes = [
                    "paper-",
                    "EXT-ORD-",
                    "EXT-POS-",
                    "t",
                    "t-",
                    "NET:",
                    "hlsettle:",
                    "resolution:",
                    "IG-CONFIRM-",
                    "synthetic-open-",
                    "MISSING-",
                    "fill-",
                    "simt",
                    "a-prefix-of-thirty-bytes-long-",
                ];
                let text: String = "ab-Z9_é€😀".chars().cycle().take(70).collect();
                for prefix in prefixes {
                    for n in (0..2_000u64).chain([u64::MAX, u64::MAX - 1, 10u64.pow(19)]) {
                        same(prefix, n);
                    }
                    for n in [i64::MIN, -1, 0, 1, i64::MAX] {
                        same(prefix, n);
                    }
                    for x in [
                        0.0,
                        -0.0,
                        0.1,
                        1.0 / 3.0,
                        1e21,
                        1e-7,
                        f64::MAX,
                        f64::MIN_POSITIVE,
                        f64::NAN,
                        f64::INFINITY,
                    ] {
                        same(prefix, x);
                    }
                    for c in ['x', 'é', '😀'] {
                        same(prefix, c);
                    }
                    same(prefix, true);
                    for end in text.char_indices().map(|(i, _)| i).chain([text.len()]) {
                        let rest = &text[..end];
                        same(prefix, rest);
                        // The paper book's shape: `paper-<order client id>-<n>`.
                        for n in [1u64, 42, 1_000_000] {
                            let old = format!("{prefix}{rest}-{n}");
                            let new = TradeId::prefixed(prefix, format_args!("{rest}-{n}"));
                            assert_eq!(new.text().as_bytes(), old.as_bytes(), "{old:?}");
                        }
                    }
                }
            },
        )
    })
}

fn hash_of(id: &TradeId) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(id)
}

/// **`paper` is the text `format!("paper-{name}-{n}")` minted, byte for byte**: the paper book's id (`paper-<order
/// client id>-<n>`) is journaled and deduped, and it is held as the name and the count. Over names of every length
/// either side of the 32-byte inline bound (ASCII and multibyte), minted order client ids, an adopted venue id, and
/// counters at every decimal width and both ends; equal as text, as `Display`, as `prefixed`'s id, as the id the text
/// reads back to (journal, wire), with the same hash, and on the wire.
#[test]
fn paper_is_the_format_macros_byte_for_byte() {
    vike_order_sessions::test_support::in_table(|| {
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::test_support::table(),
            || {
                fn same(name: &str, n: u64) {
                    let old = format!("paper-{name}-{n}");
                    let new = TradeId::paper(key(name), n);
                    assert_eq!(new.text().as_bytes(), old.as_bytes(), "{old:?}");
                    assert_eq!(new.to_string(), old, "{old:?}");
                    let from_text = TradeId::new(&old).unwrap();
                    assert_eq!(
                        new,
                        TradeId::prefixed("paper-", format_args!("{name}-{n}")),
                        "{old:?}"
                    );
                    assert_eq!(new, from_text, "{old:?}");
                    assert_eq!(hash_of(&new), hash_of(&from_text), "{old:?}");
                    assert_eq!(new, old.as_str(), "{old:?}");
                    let wire = serde_json::to_string(&new).unwrap();
                    assert_eq!(wire, serde_json::to_string(&old).unwrap());
                    assert_eq!(serde_json::from_str::<TradeId>(&wire).unwrap(), new, "{old:?}");
                    assert_eq!(format!("{new:?}"), format!("TradeId({old:?})"));
                }
                let text: String = "ab-Z9_é€😀".chars().cycle().take(70).collect();
                let mut names: Vec<&str> =
                    text.char_indices().map(|(i, _)| &text[..i]).chain([text.as_str()]).collect();
                // order client ids as the core mints them (v1 and v2 shapes), one of exactly 32 bytes, and an adopted venue id
                names.extend([
                    "s1-0000a-7",
                    "vk2x7m1q4ab3s9dz0000c1k",
                    "vk2x7m1q4ab3s9dz0000c1kabcdefghi",
                    "EXT-3f9a2c71-55aa-4e1b-9d21-0c8e6b7a1f40",
                ]);
                let mut counters: Vec<u64> = (0..300).collect();
                for width in 1..20 {
                    let p = 10u64.pow(width);
                    counters.extend([p - 1, p, p + 1]);
                }
                counters.extend([u64::MAX - 1, u64::MAX]);
                for &name in &names {
                    for &n in &counters {
                        same(name, n);
                    }
                }
            },
        )
    })
}

/// **A text one digit off the paper shape stays text, and compares as text**: no sign, no leading zero, no empty or
/// overflowing count, no name past 32 bytes, no other prefix. Each reads back to its own bytes, equals only itself, and
/// never equals the paper id it resembles; ids sort as their texts do.
#[test]
fn a_text_off_the_paper_shape_is_text_and_compares_as_text() {
    vike_order_sessions::test_support::in_table(|| {
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::test_support::table(),
            || {
                let paper = TradeId::paper(key("o1"), 1);
                let long = format!("paper-{}-1", "x".repeat(33));
                for near in [
                    "paper-o1-01",
                    "paper-o1-+1",
                    "paper-o1-",
                    "paper-o1",
                    "paper-o1-1 ",
                    "paper-o1-18446744073709551616",
                    "Paper-o1-1",
                    "paper_o1-1",
                    long.as_str(),
                ] {
                    let id = TradeId::new(near).unwrap();
                    assert_eq!(id.text().as_str(), near);
                    assert_eq!(
                        serde_json::to_string(&id).unwrap(),
                        serde_json::to_string(near).unwrap()
                    );
                    assert_ne!(id, paper, "{near:?}");
                    assert_eq!(id, TradeId::new(near).unwrap());
                    assert_eq!(hash_of(&id), hash_of(&TradeId::new(near).unwrap()));
                }
                // the shape's edges that ARE paper ids: an empty name, a name with dashes, a zero count
                for text in
                    ["paper--1", "paper-a-b-c-7", "paper-o1-0", "paper-o1-18446744073709551615"]
                {
                    let id = TradeId::new(text).unwrap();
                    assert_eq!(id.text().as_str(), text);
                    let (name, n) = text["paper-".len()..].rsplit_once('-').unwrap();
                    assert_eq!(id, TradeId::paper(key(name), n.parse().unwrap()), "{text:?}");
                }
                let mut ids: Vec<TradeId> = [
                    "paper-o1-10",
                    "paper-o1-9",
                    "paper-o0-99",
                    "p",
                    "paper-o1-01",
                    "zz",
                    "paper-",
                ]
                .into_iter()
                .map(|t| TradeId::new(t).unwrap())
                .collect();
                let mut texts: Vec<String> = ids.iter().map(TradeId::to_string).collect();
                ids.sort();
                texts.sort();
                assert_eq!(ids.iter().map(TradeId::to_string).collect::<Vec<_>>(), texts);
            },
        )
    })
}

#[test]
#[should_panic(expected = "non-empty static prefix")]
fn prefixed_rejects_an_empty_prefix() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // Guards the one way `prefixed` could produce an empty id. `prefix` is `&'static str`, so this
            // is a source-level bug any test touching the call site would hit — never a venue-data path.
            let _ = TradeId::prefixed("", "");
        },
    )
}

#[test]
#[should_panic(expected = "empty trade_id literal")]
fn the_literal_conversion_rejects_an_empty_literal() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // `impl From<&'static str>` exists so the tree's ~150 literal construction sites keep compiling.
            // It is the one constructor that can panic, and it is reachable ONLY from a source literal: a
            // borrowed venue JSON string is never `&'static`, so wire data cannot arrive here. This pins that
            // even the literal door is shut on `""` — cTrader's zero-quantity close fill (`fsm_terminal_fill`,
            // gone since a partly done close ends `OrderCanceled` through
            // `crates/bridges/ctrader/src/transport/connection/inbound.rs`'s `close_terminal_event`) used to be exactly this,
            // a hardcoded `trade_id: "".into()`.
            let _: TradeId = "".into();
        },
    )
}

#[test]
fn default_is_not_implemented_and_that_is_the_whole_point() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // Documentation-as-test. There is no assertion that a trait is ABSENT, so what this pins is the
            // consequence: every constructor below reaches a value, and none of them is a zero value.
            //
            // If `TradeId` ever gained `Default`, `unwrap_or_default()` would compile again at every venue
            // mapper — which is how all five original defects were written:
            //     trade_id: s("id").unwrap_or_default()          // oanda exec + stream
            //     trade_id: deal_id.unwrap_or_default()          // ig
            //     trade_id: s("trade_id").unwrap_or_default()    // fxcm
            //     trade_id: f.get("id")…unwrap_or("")            // alpaca
            // and each yields the empty string, which skipped dedup and double-booked on replay.
            let from_wire = TradeId::new("venue-exec-1").unwrap();
            let minted = TradeId::prefixed("EXT-", 1);
            let literal: TradeId = "t1".into();
            let paper = TradeId::paper(vike_model::orders::client_id::OrderIdKey::EMPTY, 0);
            for id in [from_wire, minted, literal, paper] {
                assert!(!id.text().is_empty(), "no constructor may yield an empty id");
            }
        },
    )
}

// --- serde: the wire form is unchanged, and the empty case is refused on the way IN --------------

fn fill_with(trade_id: TradeId) -> FillEvent {
    FillEvent {
        trade_id,
        order_client_id: key("c1"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Unknown,
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

#[test]
fn serializes_transparently_so_journals_and_fixtures_are_byte_identical() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // The newtype must be INVISIBLE on the wire: `#[serde(transparent)]` means a `TradeId` field
            // serializes as the bare string it always did. This is what keeps every committed parity fixture,
            // every exec_db journal row and every Parquet column identical across this change.
            let json = serde_json::to_string(&TradeId::new("t1").unwrap()).unwrap();
            assert_eq!(
                json, r#""t1""#,
                "a TradeId must serialize as a bare JSON string, not as an object"
            );

            let fill = serde_json::to_value(fill_with(TradeId::new("258544119").unwrap())).unwrap();
            assert_eq!(fill["trade_id"], serde_json::json!("258544119"));
        },
    )
}

#[test]
fn round_trips_through_serde() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            let fill = fill_with(TradeId::new("t-round").unwrap());
            let back: FillEvent =
                serde_json::from_str(&serde_json::to_string(&fill).unwrap()).unwrap();
            assert_eq!(back, fill);
        },
    )
}

#[test]
fn deserialize_refuses_an_empty_id_rather_than_admitting_it() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // The door serde would otherwise leave open: without a custom `Deserialize`, a hostile venue
            // payload or a legacy journal row spelling `"trade_id": ""` would rebuild exactly the value the
            // type exists to forbid, and the guard would be skipped again.
            //
            // ⚠ CONSEQUENCE, deliberate and documented on the impl: a pre-existing journal/Parquet row whose
            // `trade_id` is `""` now fails to deserialize. That is the intended direction — such a row is the
            // un-dedupable garbage being eliminated — but it means every persisted READ path must degrade PER
            // ROW (skip + warn) instead of failing a whole batch.
            let err = serde_json::from_str::<TradeId>(r#""""#).unwrap_err().to_string();
            assert!(err.contains("empty"), "the refusal should say why, got: {err}");

            let mut v = serde_json::to_value(fill_with(TradeId::new("t1").unwrap())).unwrap();
            v["trade_id"] = serde_json::json!("");
            assert!(
                serde_json::from_value::<FillEvent>(v).is_err(),
                "a FillEvent carrying an empty trade_id must not deserialize"
            );
        },
    )
}

#[test]
fn a_missing_trade_id_field_does_not_default_into_existence() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // `FillEvent.trade_id` carries no `#[serde(default)]`, and could not usefully carry one now that
            // the type has no `Default`. An absent field is a hard decode error rather than a silent `""`.
            let mut v = serde_json::to_value(fill_with(TradeId::new("t1").unwrap())).unwrap();
            v.as_object_mut().unwrap().remove("trade_id");
            assert!(serde_json::from_value::<FillEvent>(v).is_err());
        },
    )
}

// --- the properties the dedup sets rely on ------------------------------------------------------

#[test]
fn is_usable_as_a_hash_set_key_by_str() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // `Engine::seen_trade_ids` is a `HashSet<String>` looked up by `&str`, and
            // `recon::diff` does `local.seen_trade_ids.contains(f.trade_id.text().as_str())`. Pin that the id's
            // text is the string those sets hold, for a venue's id and a paper book's alike, so those lookups cannot
            // silently stop matching.
            use std::collections::HashSet;
            let mut seen: HashSet<String> = HashSet::new();
            let id = TradeId::new("execid-42").unwrap();
            seen.insert(id.to_string());
            assert!(seen.contains(id.text().as_str()));
            assert_eq!(id, "execid-42");
            assert_eq!(id.text(), "execid-42");
            let paper = TradeId::paper(key("vk2x7m1q4ab3s9dz0000c1k"), 12);
            seen.insert("paper-vk2x7m1q4ab3s9dz0000c1k-12".to_string());
            assert!(seen.contains(paper.text().as_str()));
        },
    )
}

#[test]
fn is_not_interned_the_interning_contract_is_preserved() {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            // `events.rs`'s interning contract says `trade_id` must NOT be a `Symbol`: it is minted per fill,
            // unbounded, and the `Symbol` table never frees — another engine shipped and reverted this exact
            // leak. `TradeId` holds a venue's id as a `CompactString` and a paper book's as an inline order
            // client id and a count, so the property is structural. Pinned here as a SIZE check: a `Symbol` is a single 8-byte pointer into the global
            // table, so a `TradeId` being strictly larger proves it is not one.
            assert!(
                std::mem::size_of::<TradeId>() > std::mem::size_of::<vike_marketdata::Symbol>(),
                "TradeId must be an inline/heap string, never an interned Symbol — see the interning \
         contract in vike-model's events.rs module doc"
            );
            // ...and that two equal ids are independent values rather than one shared handle.
            let a = TradeId::new("same").unwrap();
            let b = TradeId::new("same").unwrap();
            assert_eq!(a, b);
            assert_ne!(
                a.text().as_ptr(),
                b.text().as_ptr(),
                "must not be a shared interned pointer"
            );
        },
    )
}

/// **In a trade lease a paper id crosses as its order's key and its count, never its text** (decision 0317's N5″
/// amendment): the key as every key there, its sender's numbers noted and translated by the lease's hook, in JSON and
/// in named msgpack alike. It reads back as the same id in the reader's own table, where the order has another row; a
/// venue's id stays its text.
#[test]
fn a_paper_id_crosses_a_lease_as_its_keys_numbers_and_its_count() {
    use std::sync::{Arc, Mutex};
    use vike_model::orders::client_id::{OrderIdKey, OrderKeyLease, with_order_lease};
    use vike_order_sessions::OrderSessions;

    /// A peer's numbers read as the text they name in the sender's table, parsed into the reader's.
    struct Peer {
        theirs: Arc<OrderSessions>,
        ours: Arc<OrderSessions>,
        noted: Vec<OrderIdKey>,
    }
    impl OrderKeyLease for Peer {
        fn write(
            &mut self,
            key: OrderIdKey,
            _sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
        ) -> Result<(), String> {
            self.noted.push(key);
            Ok(())
        }
        fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String> {
            Ok(self.ours.parse(self.theirs.render(key).as_str()))
        }
    }

    let (theirs, ours) = (Arc::new(OrderSessions::new()), Arc::new(OrderSessions::new()));
    // the reader's first row is another prefix: a copied number would name another order
    ours.parse("deadbeef17");
    let order = theirs.parse("E000000k3x9q2m7d1p4OL");
    let paper = TradeId::paper(order, 7);
    let venue = TradeId::new("5233849823").unwrap();
    let peer = Arc::new(Mutex::new(Peer {
        theirs: Arc::clone(&theirs),
        ours: Arc::clone(&ours),
        noted: Vec::new(),
    }));
    let hook: Arc<Mutex<dyn OrderKeyLease>> = peer.clone();
    let fill = FillEvent { order_client_id: order, ..fill_with(paper.clone()) };

    let (json, packed, fill_json) = with_order_lease(&theirs, Arc::clone(&hook), || {
        (
            serde_json::to_string(&(&paper, &venue)).unwrap(),
            rmp_serde::to_vec_named(&(&paper, &venue)).unwrap(),
            serde_json::to_value(&fill).unwrap(),
        )
    });
    let s = order.suffix();
    let numbers = format!(
        "[{},{},{},{},{}]",
        order.session(),
        order.number(),
        s.intent,
        s.role,
        s.generation
    );
    assert_eq!(json, format!(r#"[[{numbers},7],"5233849823"]"#));
    assert!(!fill_json.to_string().contains("paper-"), "no paper text crosses: {fill_json}");
    assert!(peer.lock().unwrap().noted.contains(&order), "the key is noted for its declaration");

    let expected = TradeId::paper(ours.parse("E000000k3x9q2m7d1p4OL"), 7);
    assert_ne!(expected.paper_parts(), paper.paper_parts(), "the reader's row is not the sender's");
    let read = with_order_lease(&ours, Arc::clone(&hook), || {
        let from_json: (TradeId, TradeId) = serde_json::from_str(&json).unwrap();
        let from_msgpack: (TradeId, TradeId) = rmp_serde::from_slice(&packed).unwrap();
        let fill: FillEvent = serde_json::from_value(fill_json.clone()).unwrap();
        (from_json, from_msgpack, fill.trade_id)
    });
    assert_eq!(read.0, (expected.clone(), venue.clone()));
    assert_eq!(read.1, (expected.clone(), venue));
    assert_eq!(read.2, expected);
    assert_eq!(&*expected.text_in(&ours), &*paper.text_in(&theirs), "the same text on both sides");

    // a key and a count only: anything else is refused, not left unread
    with_order_lease(&ours, hook, || {
        for bad in [format!("[{numbers}]"), format!("[{numbers},7,1]"), "[]".to_string()] {
            assert!(serde_json::from_str::<TradeId>(&bad).is_err(), "{bad}");
        }
    });
}
