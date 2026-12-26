use super::*;

/// A mount's paper account is its venue and its label, the default account when it names none.
#[test]
fn a_mounts_paper_account_is_its_venue_and_label() {
    let spec = crate::MountPlacement::new(vike_model::Venue::Bybit, "BTCUSDT", 1_000.0, 0.1);
    let account = paper_account_of(&spec);
    assert_eq!((account.venue, account.label), (vike_model::Venue::Bybit, Default::default()));
}

/// **A run part the daemon's one loader accepts reaches the paper book through the one door** (decision 0327,
/// `vike_paper::exchange_terms`): a document stating EVERY key of `vike_model::PAPER_EXCHANGE_KEYS` loads, and
/// the book it is handed to is armed by each of them. What each key does to a book is
/// `crates/vike-paper/tests/exchange_terms.rs`'s to prove, below the loader; this is the one seam that sees both.
#[test]
fn a_loaded_run_part_reaches_the_book_through_the_one_door() {
    let run = vike_config::ProfileRun::from_toml_str(
        "[exchange]\nvolume_limit = 0.1\norder_latency_ms = 50\nfill_latency_ms = 20\n\
         fill_model = \"l2book\"\nqueue_model = \"risk_averse\"\nqueue_seed_depth = 3.0\n\
         [exchange.in_bar]\npath_walk = true\n[exchange.quotes]\nmaker = true\n",
    )
    .expect("a run part of every accepted key loads");
    let mut stated = run.exchange.stated_keys();
    stated.sort_unstable();
    let mut table = vike_model::PAPER_EXCHANGE_KEYS.to_vec();
    table.sort_unstable();
    assert_eq!(stated, table, "the document states every key of the table, and no other");
    let plain = ExecutionClientPaper::new(vike_model::Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    assert_eq!(
        vike_paper::exchange_terms(plain, &run.exchange, false).armed_terms(),
        ["volume_limit", "path_walk", "book_walk", "queue_model", "latency", "maker_law"]
    );
}
