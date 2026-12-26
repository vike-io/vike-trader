use super::*;
use crate::test_support::test_row;
use vike_model::AssetClass;

fn list(venue: &str, symbols: &[&str]) -> VenueInstrumentList {
    VenueInstrumentList {
        venue: venue.into(),
        refreshed_ms: Some(1),
        truncated: false,
        last_error: None,
        last_try_ms: Some(1),
        instruments: symbols
            .iter()
            .map(|s| test_row(venue, s, "BTC", "USDT", AssetClass::CryptoPerp))
            .collect(),
        added_by_operator: Vec::new(),
    }
}

/// **One reader, one file per venue, and this process's read of them**: a written list reads back whole, an
/// absent file is no list, an unparsable or unreadable one is no list, and [`kept_list`] answers the installed folder's rows
/// (a venue with no file: `None`).
#[test]
fn a_kept_list_reads_back_and_the_process_read_answers_from_the_installed_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_kept_list(dir.path(), "bybit"), None, "no file is no list");
    let bybit = list("bybit", &["BTCUSDT.P", "BTCUSD.P"]);
    std::fs::write(kept_file(dir.path(), "bybit"), serde_json::to_vec(&bybit).unwrap()).unwrap();
    std::fs::write(kept_file(dir.path(), "okx"), b"not json").unwrap();
    assert_eq!(read_kept_list(dir.path(), "bybit"), Some(bybit.clone()));
    assert_eq!(read_kept_list(dir.path(), "okx"), None, "an unparsable file is no list");
    // A file that exists and cannot be read (a directory stands in: a lane may run as root) is no list either, and a
    // reader leaves it where it is.
    std::fs::create_dir(kept_file(dir.path(), "deribit")).unwrap();
    assert_eq!(read_kept_list(dir.path(), "deribit"), None, "an unreadable file is no list");
    assert!(kept_file(dir.path(), "deribit").is_dir(), "not moved by a reader");
    assert_eq!(read_kept_lists(dir.path()), vec![bybit.clone()]);

    // The process's read is process-wide and the folder installed for good, so it gets a folder of its own holding
    // venue words no other test asks: a real venue's file there would answer every other test of this process (a
    // bybit `BTCUSD.P` row quoted in USDT would turn the inverse tests' answer), and binance's list is held by
    // `symbol_tests`' `a_kept_row_puts_a_name_on_the_futures_lane`.
    let (probe, absent) = ("kept-folder-probe", "kept-folder-absent");
    let installed = tempfile::tempdir().unwrap();
    let file = kept_file(installed.path(), probe);
    let kept = VenueInstrumentList { venue: probe.into(), ..bybit.clone() };
    std::fs::write(&file, serde_json::to_vec(&kept).unwrap()).unwrap();
    use_kept_lists(installed.path().to_path_buf());
    let rows = kept_list(probe).expect("the installed folder's list");
    assert_eq!(rows.as_slice(), bybit.instruments.as_slice());
    assert!(kept_list(absent).is_none(), "a venue with no file");

    // A refresh inside the reread window: the process's read still answers the old rows, a read NOW the new ones
    // (what an account's start asked again after the refresh reads), and the process's read then holds them too.
    let three = list("bybit", &["BTCUSDT.P", "BTCUSD.P", "ETHUSDT.P"]);
    let refreshed = VenueInstrumentList { venue: probe.into(), ..three };
    std::fs::write(&file, serde_json::to_vec(&refreshed).unwrap()).unwrap();
    assert_eq!(kept_list(probe).unwrap().len(), 2, "inside the window: the last read");
    assert_eq!(kept_list_now(probe).unwrap().as_slice(), refreshed.instruments.as_slice());
    assert_eq!(kept_list(probe).unwrap().len(), 3, "the read now replaced the last read");
}

/// **Every `Contract` variant crosses the msgpack file as its NUMBER and back** (the owner's numbers on disk,
/// 2026-12-19): one row per asset class, each class's representative contract (`test_support::contract_for`, which
/// covers every variant), written by `kept_list_bytes`, holds the venue and each contract as numbers and none of the
/// words its JSON spells, and reads back as the list from either file. Then the READ ORDER: no msgpack, the words
/// answer; a msgpack beside them answers first; one that does not read hands the read to the words beside it.
#[test]
fn every_contract_crosses_the_msgpack_as_its_number_and_the_msgpack_is_read_first() {
    let mut every = list("okx", &[]);
    every.instruments = AssetClass::ALL
        .iter()
        .map(|class| test_row("okx", class.sql_word(), "BTC", "USDT", *class))
        .collect();
    let (msgpack, json) = kept_list_bytes(&every).expect("written and read back");
    let tree: serde_json::Value = rmp_serde::from_slice(&msgpack).unwrap();
    assert!(tree["venue"].is_u64(), "the list's venue is its code: {}", tree["venue"]);
    let rows = tree["instruments"].as_array().unwrap();
    for (row, class) in rows.iter().zip(AssetClass::ALL) {
        let contract = &row["contract"];
        let place = contract.as_u64().or_else(|| contract[0].as_u64());
        assert!(place.is_some(), "{class:?}: the contract is its place, not {contract}");
        assert!(row["venue"].is_u64(), "{class:?}: the row's venue is its code");
    }
    let json_text = String::from_utf8(json.clone()).unwrap();
    for word in
        ["okx", "crypto_spot", "perp", "future", "option", "linear", "call", "cfd", "unknown"]
    {
        assert!(json_text.contains(&format!("\"{word}\"")), "the JSON spells `{word}`");
        let fixstr = [&[0xa0 | word.len() as u8][..], word.as_bytes()].concat();
        assert!(!msgpack.windows(fixstr.len()).any(|w| w == fixstr), "the msgpack holds `{word}`");
    }
    assert_eq!(rmp_serde::from_slice::<VenueInstrumentList>(&msgpack).unwrap(), every);
    assert_eq!(serde_json::from_slice::<VenueInstrumentList>(&json).unwrap(), every);

    let dir = tempfile::tempdir().unwrap();
    let older = list("okx", &["BTC-USDT-SWAP"]);
    std::fs::write(kept_file(dir.path(), "okx"), serde_json::to_vec(&older).unwrap()).unwrap();
    assert_eq!(read_kept_list(dir.path(), "okx"), Some(older.clone()), "no msgpack: the words");
    std::fs::write(kept_msgpack_file(dir.path(), "okx"), &msgpack).unwrap();
    assert_eq!(read_kept_list(dir.path(), "okx"), Some(every), "the numbers first");
    assert_eq!(read_kept_json(dir.path(), "okx"), Some(older.clone()), "the words alone");
    std::fs::write(kept_msgpack_file(dir.path(), "okx"), b"\xc1 no msgpack").unwrap();
    assert_eq!(read_kept_list(dir.path(), "okx"), Some(older), "unreadable numbers: the words");
}

/// **A row that no longer reads costs that row, not the venue's list**: a kept polymarket list whose second row's token
/// id is no canonical decimal word (written before the id was typed) fails the whole-file parse and is read again row
/// by row, keeping the good row; a fully good file takes the whole-file parse. A broken header is still no list.
#[test]
fn a_row_that_does_not_read_is_left_out_and_the_rest_is_kept() {
    const TOKEN: &str =
        "71321045679252212594626385532706912750332728571942532289631379312455583992563";
    let outcomes = |tokens: &[&str]| VenueInstrumentList {
        instruments: tokens
            .iter()
            .map(|t| test_row("polymarket", t, "Yes", "USDC", AssetClass::PredictionMarket))
            .collect(),
        ..list("polymarket", &[])
    };
    let dir = tempfile::tempdir().unwrap();
    let good = outcomes(&[TOKEN]);
    let good_bytes = serde_json::to_vec(&good).unwrap();
    assert!(serde_json::from_slice::<VenueInstrumentList>(&good_bytes).is_ok(), "the fast path");
    std::fs::write(kept_file(dir.path(), "polymarket"), &good_bytes).unwrap();
    assert_eq!(read_kept_list(dir.path(), "polymarket"), Some(good.clone()));

    let mut planted = serde_json::to_value(outcomes(&[TOKEN, "0123"])).unwrap();
    planted["instruments"][1]["contract"]["prediction_outcome"]["token_id"] = "0123".into();
    let bytes = serde_json::to_vec(&planted).unwrap();
    assert!(serde_json::from_slice::<VenueInstrumentList>(&bytes).is_err(), "the whole file fails");
    std::fs::write(kept_file(dir.path(), "polymarket"), &bytes).unwrap();
    assert_eq!(read_kept_list(dir.path(), "polymarket"), Some(good), "the good row is kept");

    planted["refreshed_ms"] = "not a number".into();
    std::fs::write(kept_file(dir.path(), "polymarket"), serde_json::to_vec(&planted).unwrap())
        .unwrap();
    assert_eq!(read_kept_list(dir.path(), "polymarket"), None, "a broken header is no list");
}

/// **The process's read answers the STORED names, off the maps it builds once per read** (the owner's ruling «Б»,
/// 2026-11-16): a held row whose stored user name is not the grammar's answers the stored one both ways, and the
/// grammar's name names nothing.
#[test]
fn the_process_read_answers_the_stored_names_off_its_maps() {
    let mut row = test_row("aster", "ETHUSDT.P", "ETH", "USDT", AssetClass::CryptoPerp);
    row.naming = Some(vike_model::InstrumentNaming::User("STOREDETH.P".into()));
    hold_kept_list("aster", vec![row]);
    assert_eq!(
        kept_row_of("aster", " storedeth.p ").map(|r| r.raw_symbol),
        Some("ETHUSDT.P".into())
    );
    assert!(kept_row_of("aster", "ETHUSDT.P").is_none(), "the grammar's name names nothing");
    assert_eq!(kept_raw_of_user_name("aster", "STOREDETH.P").as_deref(), Ok("ETHUSDT.P"));
    assert_eq!(kept_user_name_of_raw("aster", "ETHUSDT.P").as_deref(), Some("STOREDETH.P"));
}

/// The respell answer as `respelled_symbol` worked it out before it kept answers or skipped a venue with no row: the
/// door's reading over the WHOLE list, every time (the reference both tests below compare with).
fn respelled_by_the_door(venue: &str, raw: &str, rows: &[Instrument]) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    let canonical = crate::door_user_symbol(venue, raw, rows).ok()?;
    (canonical != raw).then(|| {
        crate::refusals::RefusalCatalogSymbol::Respelled {
            raw: raw.to_string(),
            canonical,
            venue: venue.to_string(),
        }
        .to_string()
    })
}

/// **With no row of a venue, the respell answer is the door's without the door's no-list refusal being spelled**: every
/// rule venue (polymarket's tokens name themselves with no list, padded or not) and one with no rule, over no rows and
/// over another venue's rows only.
#[test]
fn a_venue_with_no_row_answers_as_the_door_does() {
    const TOKEN: &str =
        "67102598924726349989742049657609063097299442010642912942032681022413402597017";
    // A row of a venue no loop below asks: `user` has no symbol rule and is not `sim`.
    let other = [test_row("user", "BTCUSDT", "BTC", "USDT", AssetClass::CryptoSpot)];
    let names = ["", " ", "BTCUSDT", "btcusdt", " EURUSD ", "@107", "BTC-261225-85000-C", TOKEN];
    let padded = format!(" {TOKEN} ");
    for venue in crate::SYMBOL_RULES.iter().map(|(v, _)| *v).chain(["sim"]) {
        for rows in [&[][..], &other[..]] {
            for name in names.iter().copied().chain([padded.as_str()]) {
                assert_eq!(
                    crate::venue_symbol::respelled_in(venue, name, rows),
                    respelled_by_the_door(venue, name, rows),
                    "{venue} `{name}` over {} rows",
                    rows.len()
                );
            }
        }
    }
    assert!(
        respelled_by_the_door("polymarket", &padded, &[]).is_some(),
        "a padded token is respelled"
    );
}

/// **`respelled_symbol` answers what the scan answers, for every name, across a refresh and past the memo's bound**
/// ([`KeptRows::respelled`] keeps each name's answer once per read of the list): every row's user and wire name as
/// written, upper, lower, mixed case and padded, and names no row answers, each asked twice (the first works it out,
/// the second reads it back), over a held list and then a refreshed one that delists a row, lists another and adds a
/// second row one name cannot tell apart. hyperliquid, because no other test of this crate holds its list (a held list
/// is process-wide).
#[test]
fn the_kept_respelled_answer_is_the_scans_for_every_name_and_across_a_refresh() {
    use AssetClass::{CryptoPerp, CryptoSpot};
    let venue = "hyperliquid";
    let row = |raw: &str, base: &str, class: AssetClass, coin: &str| {
        test_row(venue, raw, base, "USDC", class).with_wire(vike_model::InstrumentVenueIds {
            coin: Some(coin.into()),
            ..vike_model::InstrumentVenueIds::default()
        })
    };
    let before = crate::spelled(vec![
        row("BTC", "BTC", CryptoPerp, "BTC"),
        row("kPEPE", "kPEPE", CryptoPerp, "kPEPE"),
        row("HYPE/USDC", "HYPE", CryptoSpot, "@107"),
    ]);
    let after = crate::spelled(vec![
        row("BTC", "BTC", CryptoPerp, "BTC"),
        row("kPEPE", "kPEPE", CryptoPerp, "kPEPE"),
        row("KPEPE", "KPEPE", CryptoPerp, "KPEPE"),
        row("ETH", "ETH", CryptoPerp, "ETH"),
    ]);
    let mut names = Vec::from(["", "  ", "NOPE", "nope.p", "@107", "БТЦ"].map(String::from));
    names.push("X".repeat(65));
    for row in before.iter().chain(&after) {
        let both = crate::names_of_row(row).unwrap_or_else(|e| panic!("{}: {e}", row.raw_symbol));
        for name in [both.user, both.wire] {
            let mixed: String = name
                .chars()
                .enumerate()
                .map(|(i, c)| [c.to_ascii_lowercase(), c.to_ascii_uppercase()][i % 2])
                .collect();
            names.extend([
                name.to_ascii_lowercase(),
                name.to_ascii_uppercase(),
                mixed,
                format!(" {name} "),
                name,
            ]);
        }
    }
    let scan = |name: &str, rows: &[Instrument]| respelled_by_the_door(venue, name, rows);
    assert!(
        names.iter().any(|n| scan(n, &before) != scan(n, &after)),
        "the refresh changes an answer, so a kept answer that outlived it would show"
    );
    for rows in [&before, &after] {
        hold_kept_list(venue, rows.clone());
        for round in 0..2 {
            for name in &names {
                assert_eq!(
                    crate::respelled_symbol(venue, name),
                    scan(name, rows),
                    "{round}: `{name}`"
                );
            }
        }
    }
    for i in 0..=RESPELLED_MEMO_MAX {
        let _ = crate::respelled_symbol(venue, &format!("N{i}"));
    }
    for name in &names {
        assert_eq!(
            crate::respelled_symbol(venue, name),
            scan(name, &after),
            "past the bound: `{name}`"
        );
    }
}

/// bybit's kept list of `(raw, base, quote)` perpetuals, each row storing its names as the datahub writes them.
fn named_bybit(rows: &[(&str, &str, &str)]) -> VenueInstrumentList {
    let mut list = list("bybit", &[]);
    list.instruments = crate::spelled(
        rows.iter()
            .map(|(raw, base, quote)| test_row("bybit", raw, base, quote, AssetClass::CryptoPerp))
            .collect(),
    );
    list
}

/// Write `list` as bybit's file under `dir`, its modification time `at` seconds past the epoch.
fn write_bybit(dir: &Path, list: &VenueInstrumentList, at: u64) {
    let path = kept_file(dir, "bybit");
    std::fs::write(&path, serde_json::to_vec(list).unwrap()).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
        .unwrap();
}

/// **A look at an unchanged file keeps the rows and what was worked out over them; a changed one swaps them in whole**
/// (`KeptLists::refresh`, the refresher's tick and `kept_list_now`): the same file, then the same bytes under a new
/// time, keep the very `KeptRows` and its respell answers (no parse, no rebuild); new bytes bring new rows answering by
/// the new list, while a reader still holding the old rows answers by them; an ask reads no file. And readers asking
/// while the file flips between two lists and is looked at each time hold one list or the other WHOLE, and answer by
/// the rows they hold.
#[test]
fn a_look_keeps_unchanged_rows_and_swaps_changed_ones_in_whole() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let kept = KeptLists::new(dir.path().to_path_buf());
    let v1 = named_bybit(&[("BTCUSDT.P", "BTC", "USDT"), ("BTCUSD.P", "BTC", "USD")]);
    let v2 = named_bybit(&[
        ("BTCUSDT.P", "BTC", "USDT"),
        ("ETHUSDT.P", "ETH", "USDT"),
        ("SOLUSDT.P", "SOL", "USDT"),
    ]);
    let names =
        ["btcusdt.p", "BTCUSDT.P", "btcusd.p", "BTCUSD.P", "ethusdt.p", "solusdt.p", "NOPE"];
    let answers = |rows: &KeptRows| names.map(|n| rows.respelled("bybit", n));
    let by_door = |list: &VenueInstrumentList| {
        names.map(|n| respelled_by_the_door("bybit", n, &list.instruments))
    };
    assert_ne!(by_door(&v1), by_door(&v2), "the two lists answer apart");

    write_bybit(dir.path(), &v1, 1_000);
    let first = kept.rows("bybit").expect("the first ask reads the file");
    assert_eq!(answers(&first), by_door(&v1));
    let worked = lock(&first.respelled).len();
    assert_eq!(worked, names.len());
    let unchanged = kept.refresh("bybit").unwrap();
    assert!(Arc::ptr_eq(&first, &unchanged), "an unchanged file keeps its rows");
    write_bybit(dir.path(), &v1, 2_000);
    let touched = kept.refresh("bybit").unwrap();
    assert!(Arc::ptr_eq(&first, &touched), "the same bytes under a new time keep the rows");
    assert_eq!(lock(&touched.respelled).len(), worked, "and the answers worked out over them");

    write_bybit(dir.path(), &v2, 3_000);
    let changed = kept.refresh("bybit").unwrap();
    assert!(!Arc::ptr_eq(&first, &changed), "new bytes, new rows");
    assert_eq!(changed.rows.as_slice(), v2.instruments.as_slice());
    assert_eq!(answers(&changed), by_door(&v2));
    assert_eq!(answers(&first), by_door(&v1), "a reader holding the old rows answers by them");
    std::fs::remove_file(kept_file(dir.path(), "bybit")).unwrap();
    let asked =
        kept.rows("bybit").expect("an ask reads no file: the file's loss is the next look's");
    assert!(Arc::ptr_eq(&changed, &asked));

    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let held = kept.rows("bybit").expect("a list is always held");
                    let list = if held.rows.as_slice() == v1.instruments.as_slice() {
                        &v1
                    } else {
                        assert_eq!(
                            held.rows.as_slice(),
                            v2.instruments.as_slice(),
                            "a mix of lists"
                        );
                        &v2
                    };
                    assert_eq!(answers(&held), by_door(list), "answered by other rows than held");
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
            });
        }
        for flip in 0..200_u64 {
            write_bybit(dir.path(), if flip.is_multiple_of(2) { &v1 } else { &v2 }, 4_000 + flip);
            let _ = kept.refresh("bybit");
        }
        stop.store(true, Ordering::Relaxed);
    });
}

/// **Holding a list moves [`kept_lists_generation`]**, so a reader that kept an answer over the old rows works it out
/// again. (A venue word no other test holds: a held list is process-wide.)
#[test]
fn holding_a_list_moves_the_generation() {
    let before = kept_lists_generation();
    hold_kept_list("generation-probe", Vec::new());
    assert!(kept_lists_generation() > before);
}

/// A row of `list`'s venue with its tick moved: what a venue's changed grid reads as.
fn with_tick(row: &Instrument, tick: f64) -> Instrument {
    let mut row = row.clone();
    row.properties.tick_size = tick;
    row
}

/// **The differences beside a list are folded over it, and only over the list they were written over** (decision
/// 0337): a changed row replaces its row where it stands, a new one is appended, a delisted name takes its row out;
/// differences written over another whole list (another `refreshed_ms`) are read as none, a file of differences that
/// does not read is read as none, and the stamp moves when the differences move.
#[test]
fn the_differences_fold_over_their_own_list_and_a_stale_or_broken_file_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let whole = list("bybit", &["BTCUSDT.P", "ETHUSDT.P", "SOLUSDT.P"]);
    let (msgpack, _) = kept_list_bytes(&whole).unwrap();
    std::fs::write(kept_msgpack_file(dir.path(), "bybit"), &msgpack).unwrap();
    let listed_alone = kept_file_stamp(dir.path(), "bybit").unwrap();
    assert_eq!(read_kept_changes(dir.path(), "bybit"), None, "no file of differences");

    let new = test_row("bybit", "XRPUSDT.P", "XRP", "USDT", AssetClass::CryptoPerp);
    let changes = KeptListChanges {
        base_refreshed_ms: whole.refreshed_ms,
        rows: vec![with_tick(&whole.instruments[1], 0.5), new.clone()],
        delisted: vec!["SOLUSDT.P".into()],
    };
    let file = kept_changes_file(dir.path(), "bybit");
    std::fs::write(&file, kept_changes_bytes(&changes).unwrap()).unwrap();
    let read = read_kept_list(dir.path(), "bybit").unwrap();
    let names: Vec<&str> = read.instruments.iter().map(|r| r.raw_symbol.as_str()).collect();
    assert_eq!(
        names,
        ["BTCUSDT.P", "ETHUSDT.P", "XRPUSDT.P"],
        "changed in place, new appended, delisted out"
    );
    assert_eq!(
        read.instruments[1].properties.tick_size, 0.5,
        "the changed row is the difference's"
    );
    assert_eq!(
        read_kept_list_whole(dir.path(), "bybit"),
        Some(whole.clone()),
        "the whole list alone"
    );
    assert_ne!(
        kept_file_stamp(dir.path(), "bybit"),
        Some(listed_alone),
        "the differences move the stamp"
    );

    let stale = KeptListChanges { base_refreshed_ms: Some(99), ..changes };
    std::fs::write(&file, kept_changes_bytes(&stale).unwrap()).unwrap();
    assert_eq!(
        read_kept_list(dir.path(), "bybit"),
        Some(whole.clone()),
        "written over another list: none"
    );

    std::fs::write(&file, b"\xc1 no msgpack").unwrap();
    assert_eq!(read_kept_list(dir.path(), "bybit"), Some(whole), "a file that does not read: none");
}

/// **The diff names every row that is new or differs in any field, and every name the venue no longer lists**; a later
/// difference of a key replaces the earlier one, and a delisting and a listing of one name undo each other.
#[test]
fn the_diff_names_the_changed_the_new_and_the_delisted_and_a_merge_keeps_the_latest() {
    let kept = list("bybit", &["BTCUSDT.P", "ETHUSDT.P", "SOLUSDT.P"]).instruments;
    let new = test_row("bybit", "XRPUSDT.P", "XRP", "USDT", AssetClass::CryptoPerp);
    let fetched = vec![kept[0].clone(), with_tick(&kept[1], 0.5), new.clone()];
    let diff = kept_list_diff("bybit", &kept, &fetched);
    assert_eq!(diff.rows, vec![with_tick(&kept[1], 0.5), new.clone()]);
    assert_eq!(diff.delisted, vec!["SOLUSDT.P".to_string()]);
    assert!(kept_list_diff("bybit", &kept, &kept).is_empty(), "an equal list differs by nothing");

    let mut merged = diff.clone();
    merged.merge(KeptListChanges {
        base_refreshed_ms: Some(1),
        rows: vec![with_tick(&kept[1], 0.25), kept[2].clone()],
        delisted: vec!["XRPUSDT.P".into()],
    });
    assert_eq!(merged.base_refreshed_ms, Some(1));
    assert_eq!(
        merged.rows,
        vec![with_tick(&kept[1], 0.25), kept[2].clone()],
        "the latest of a key, and SOL listed again"
    );
    assert_eq!(merged.delisted, vec!["XRPUSDT.P".to_string()], "the new row delisted again");
    assert_eq!(merged.len(), 3);
}
