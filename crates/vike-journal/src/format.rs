//! The segment format: header layout, the stamped version and the range this build reads.

use std::io;

#[cfg(doc)]
use crate::JournalRecord;

pub(crate) const MAGIC: u32 = 0x314C_4A56; // "VJL1" LE
/// The step that SPELLED OUT the stored words (phase 4, P4.5): `JournalRecord::Command` and `Snapshot`,
/// `PortfolioSnapshot`, `OrderEmulation{Armed,Fire,Disarmed}`, the `order_client_id_*` keys and the
/// batch-C words (`sequence`, `message`, `request`, `average_price`, `mount_attribution`, ...). A RENAME
/// is not additive: an older segment's keys are unknown here and its defaulted ones would read back
/// EMPTY, so this one number is the write version, the base AND the floor ([`VERSION`],
/// [`BASE_VERSION`], [`MIN_READABLE_VERSION`]): a journal written before it is a loud cold-start
/// refusal, and the deploy moves it aside on the owner's `allow_journal_move` (`deploy/docker/vikectl`'s
/// `move_journal_aside`: in the stop window, a checked copy in `var/deploy/journal.pre.<stamp>`, then the
/// directory renamed to `<journal>.moved.<stamp>`; without the word that deploy is refused). A record added
/// with the same deploy (the 2b strategy-file mount) joins THIS version rather than stepping again.
pub(crate) const STORED_WORDS_VERSION: u32 = 30;
/// The step that MOVED THE SYMBOL NAMES (decision 0290, SYM-NAMES, 2026-11-16): every symbol a record carries is the
/// instrument's USER name from this step on (bybit's perpetual `BTCUSDT.P` where a v30 frame wrote `BTCUSDT`, okx's
/// `BTCUSDT.P` for `BTC-USDT-SWAP`, deribit's `BTCUSD.P` for `BTC-PERPETUAL`, ig's `EURUSD` for its epic, ibkr's `AAPL`
/// for `AAPL.SMART.USD`). The keys did not change, but the MEANING of a name did: a v30 bybit `BTCUSDT` is the
/// perpetual and the same name is now the SPOT pair, so a v30 journal read by this build would restore a position and
/// its resting orders onto another book with no refusal. That is a silent mis-read, so it is a floor step like 30:
/// this one number is the write version, the base and the floor, a v30 journal is a loud cold-start refusal, and the
/// deploy moves it aside on the owner's `allow_journal_move` (every account flat first; the reconcile then reports
/// what each venue holds under the new names).
/// It stayed the base and the floor when the next, ADDITIVE step ([`FORECAST_VERSION`], 32) raised the write version.
/// It is the floor of what this build READS now ([`MIN_READ_ONLY_VERSION`]): a 31..=33 journal is JSON, read and
/// streamed, never resumed.
pub(crate) const SYMBOL_NAMES_VERSION: u32 = 31;
/// The step that made every frame's payload BINARY (the owner's "do all" of 2026-11-19, the research note's 1d):
/// msgpack, each struct a map of its field names, in serde's human-readable mode (`crate::frame`'s `encode_into`),
/// where every format before it wrote JSON. No key and no value changed, but no older build can parse such a frame,
/// so it is a floor step like 30 and 31: this one number is the write version, the base and the floor, this build
/// RESUMES and RESTORES nothing older, and the deploy moves the old journal aside on the owner's
/// `allow_journal_move` (`deploy/docker/vikectl`'s `move_journal_aside`, after a checked copy). A JSON journal stays
/// READABLE ([`MIN_READ_ONLY_VERSION`]): the offline readers, the execution stream's read of a journal moved aside
/// and the tools decode it as JSON (`crate::frame`'s `decode` tells the two apart by the payload's first byte).
/// The same step changed what a `Snapshot`'s engine carries of its two trade-id sets (the owner's yes of
/// 2026-11-19, `vike_execution::account::fill_window`'s module doc): the FSM's set as its DIFFERENCE from the
/// account's (`EngineSnapshot::fsm_only_trade_ids`, `account_only_trade_ids`, where 33 wrote it whole as
/// `seen_fsm_trade_ids`), and a window sized to the node's reconcile read-back (`EngineSnapshot::fill_window_days`),
/// so `state_hash` moved with it. A 31..=33 `Snapshot` READ by this build has no difference lists: its FSM set reads
/// as the account's, and a replay of such a journal fences against a hash taken over other bytes.
pub(crate) const BINARY_VERSION: u32 = 34;
/// The NEWEST format version this build writes and reads. A segment carries it only once a record
/// that needs it has been appended ([`BASE_VERSION`] is what a segment is stamped until then). See
/// [`MIN_READABLE_VERSION`] for which older versions it still accepts.
///
/// Not every added field steps it: `ParamsUpdate::mount_id` (`Command::UpdateParams` rides inside
/// `Ingest::Command`) is `serde(default)` and skipped when `None`, so a journal written before it
/// reads unchanged and an unaddressed update keeps its old bytes; an older build reading a journal
/// that DOES carry one would ignore the key. Replay does nothing with an update either way: the
/// replay core mounts only an inert strategy (`crates/vike-core/src/replay/refold.rs`'s
/// `replay_from`, on an EMPTY interval no real update names, with the default no-op
/// `on_strategy_params`), and the refusal note it writes sits in a recent-events ring that no
/// snapshot or state hash covers. The precedent is `ConditionalIntent::trigger_by`. The same holds
/// for `route_key` on [`JournalRecord::StrategySubmit`] and [`JournalRecord::OrderEmulationFire`]
/// (the engine a re-applied write-ahead record lowers onto): written only by a core whose engines an
/// order's venue cannot tell apart, `serde(default)` and omitted when `None`, and a build from before
/// it ignores the key and restores such a core from the latest `Snapshot` alone, which is all it ever did
/// with one.
pub(crate) const VERSION: u32 = BRACKET_STEM_TYPED_VERSION; // 51: a bracket's group stem typed, its row and U, lazy (50: a trade's charge named «commission» in every key and hash, the base (49: an engine snapshot's modify-chain members, lazy (48: OrderTakeClose, what a flatten's close took, lazy (47: a cancel's venue-stated final filled quantity, lazy (46: a chaser's stop typed in its law row, lazy (45: an error's typed param kinds, lazy (44: a law's saved state as positional rows, lazy (43: a list param kind, lazy (42: no words on a refusal record (41: a law end canceled with its cause and error, never words (40: an engine snapshot's account typed and its stand-in flag (39: the TYPED payload on every new segment (decision 0316) (38: a rebalance's ids, its own and its children's (37: OrderIntent::Rebalance, a strategy's rebalance to target weights (36: MomentTimeout, a live moment released without a bar it waited for (35: DeniedRepeat, repeated denials of one strategy order coalesced (34: every payload msgpack, a Snapshot's FSM trade ids as a difference (33: ExecutionReport and ExecutionReportsUnverified, what the OMS states after its fold (32: Forecast, a live mount's published forecast (31: the symbol names moved, decision 0290 (30: the stored words spelled out; 29: added EngineSnapshot.fill_floor_ms, a Snapshot's fill ledger kept as a window of days (28: SharedCloseTimeout, a shared close's timeout; 27: Command::Emulated and Snapshot.emulated, an emulated order; 26: OrderListLeg::trail, an order list's trailing leg; 25: OrderBracket::order_client_id, a bracket's group stem; 24: OrderReleasePrice::venue, a release read on another venue; 23: OrderIntent::Exercise and the combo leg limit; 22: OrderIntent::OrderList and the OUO link; 21: Command::SetAccountTradingState and Command::HoldAccount; 20: the quote-currency and margin-rate fields of Command::AdmitSymbol and EngineSnapshotAccount.fx; 19: Command::AdmitSymbol; 18: Ingest::GatewayEvent + Snapshot.gateway_cursors; 17: EngineSnapshot.route_key + JournalSnapshotOrderEmulationArm.route_key; 16: MintedSubmit.route_key + MarginCallLiquidate.route_key; 15: AccountState.route_key; 14: MarginCallLiquidate.mount_id; 13: Snapshot.mount_attribution; 12: ScheduleFire; 11: Snapshot.contingencies; 10: GtdExpire; 9: MarginCallLiquidate; 8: Snapshot.conditionals; 7: OrderEmulationDisarmed + Snapshot.arm_sequence; 6: OrderEmulationArmed/Fire; 5: PortfolioSnapshot; 4: MintedSubmit; 3: StrategySubmit; 2 before))))))))))))))))))))
/// The OLDEST on-disk format version this build can read and resume (see the module doc's
/// "Version compatibility" contract). Raise this — never silently — only when a version step stops
/// being purely additive (a renamed/removed variant, or a changed `Ingest`/`EngineSnapshot` field
/// shape); that is what turns a stale journal back into a loud cold-start error.
///
/// 4 -> 5 added ONE variant ([`JournalRecord::PortfolioSnapshot`]), 5 -> 6 added TWO
/// ([`JournalRecord::OrderEmulationArmed`], [`JournalRecord::OrderEmulationFire`]), 6 -> 7 added
/// ONE variant ([`JournalRecord::OrderEmulationDisarmed`]) plus ONE `#[serde(default)]` `Option`
/// field on `Snapshot` (`arm_sequence`, `None` ⇔ absent), 7 -> 8 added ONE `#[serde(default)]` `Vec`
/// field on `Snapshot` (`conditionals`, empty ⇔ absent — a pre-v8 journal restores with EMPTY books,
/// today's behavior, never an error), 8 -> 9 added ONE variant
/// ([`JournalRecord::MarginCallLiquidate`]) to an externally-tagged serde_json enum and nothing
/// else, so every v4..v8 frame is byte-for-byte a valid v9 frame; 10 added `GtdExpire`; 10 -> 11
/// added ONE `#[serde(default)]` `Vec` field on `Snapshot` (`contingencies`, empty ⇔ absent — a pre-v11
/// journal restores with EMPTY held/linked contingency state, today's behavior, never an error); and
/// 11 -> 12 added ONE variant ([`JournalRecord::ScheduleFire`]) to the externally-tagged enum and
/// nothing else, so every v4..v11 frame is byte-for-byte a valid v12 frame; 12 -> 13 added ONE
/// `#[serde(default)]` `Vec` field on `Snapshot` (`mount_attribution`, empty ⇔ absent — a pre-v13 journal
/// restores with EMPTY per-mount attribution ledgers, exactly its pre-feature behavior, never an
/// error), so every v4..v12 frame is still a valid v13 frame; and 13 -> 14 added ONE
/// `#[serde(default)]` `Option` field on [`JournalRecord::MarginCallLiquidate`] (`mount_id`, `None`
/// ⇔ absent — a pre-v14 frame reads back as the ACCOUNT-wide margin-call case, which is what every
/// such frame written before the per-mount budget latch existed actually was, and a pre-v14 latch
/// flatten restores unattributed exactly as it did before, never an error).
///
/// 14 -> 15 added ONE `#[serde(default)]` `Option` field to `vike_model::events::AccountState`
/// (`route_key`, `None` ⇔ absent — WHICH account of an exchange an account-wide balance snapshot
/// belongs to), reached through the nested [`vike_execution::Ingest`] enum. Additive in both directions
/// that matter: every v4..v14 frame is a valid v15 frame and reads back `None`, which is exactly
/// what every such frame meant — one account per venue.
///
/// ⚠ It is also the first step whose bump is load-bearing in the OTHER direction, which is worth
/// saying because the field is `skip_serializing_if`-omitted and a v14 build would therefore parse
/// a v15 frame without complaint. It would parse it WRONG: serde ignores the unknown key, so a
/// labelled account's balance snapshot would read back unrouted and overwrite the DEFAULT
/// account's balance. `check_version`'s "any version ABOVE `VERSION`" rejection is the only thing
/// that can catch that, and it can only catch it if this number moved.
///
/// 15 -> 16 added TWO `#[serde(default)]` `Option<String>` fields, both
/// `skip_serializing_if`-omitted and both meaning WHICH ACCOUNT of a venue a write-ahead record's
/// order was lowered onto: [`JournalRecord::MintedSubmit`]`::route_key` and
/// [`JournalRecord::MarginCallLiquidate`]`::route_key` (the account-routing spec's §9 item 12).
/// Additive in the direction that matters: every v4..v15 frame is a valid v16 frame and reads back
/// `None`, which is exactly what every such frame meant — that venue's sole account.
///
/// ⚠ The bump is load-bearing in the OTHER direction for the same reason v15's was, and the two
/// cases are NOT equally bad. A v15 build parsing a v16 `MintedSubmit` would ignore the key and
/// mis-ATTRIBUTE a materialized order row — bad, and recoverable. A v15 build parsing a v16
/// `MarginCallLiquidate` would ignore the key and re-apply the liquidation through a venue-string
/// route, i.e. against a book it was not read from. `check_version`'s "any version ABOVE `VERSION`"
/// rejection is the only thing that catches either, and it catches them only because this moved.
///
/// 16 -> 17 added TWO `#[serde(default)]` `Option<String>` fields, both
/// `skip_serializing_if`-omitted and both meaning WHICH ACCOUNT of a venue a `Snapshot` entry belongs
/// to: `vike_execution::EngineSnapshot::route_key` (written only when the engine's route key is not its
/// venue, i.e. for a labelled account) and [`crate::JournalSnapshotOrderEmulationArm`]`::route_key` (written only on
/// a core holding two engines of one exchange). They are what lets a boot restore
/// (`vike_core::replay::restore_for_boot`, decision 0127) put each engine's account state and each
/// armed stop back on the book it came from. Additive: every v4..v16 frame is a valid v17 frame and
/// reads back `None`, and a single-account box writes byte-identical `Snapshot` RECORDS — only the
/// header version moves. The bump is load-bearing in the other direction for the reason v15's was:
/// a v16 build parsing a v17 `Snapshot` would drop the keys and restore a labelled account's positions
/// onto the venue's default account.
///
/// 17 -> 18 added ONE variant to the nested [`vike_execution::Ingest`] enum, `GatewayEvent` (a venue event
/// that arrived over a gateway daemon's trade link, with the position it held in that daemon's
/// per-account event ring), and ONE `#[serde(default)]` `Vec` field on `Snapshot`, `gateway_cursors`
/// (one `(route key, cursor)` pair per account, empty ⇔ absent). Additive: every v4..v17 frame is
/// a valid v18 frame and reads back with no cursors, and a run that never receives a gateway event
/// writes byte-identical RECORDS (the Snapshot field is `skip_serializing_if`-omitted when empty), so
/// only the header version moves.
///
/// ⚠ The bump is load-bearing in the OTHER direction and the failure it prevents is not a
/// mis-routing but a LOSS: a v17 build handed a v18 journal would fail to parse the first
/// `GatewayEvent` frame (an unknown variant), and a reader that halted there on a torn-tail
/// reading would drop every venue event after it. `check_version`'s "any version ABOVE `VERSION`"
/// rejection turns that into a refused start, which is the only thing that can, and it can only
/// because this number moved. A ROLLBACK past this step therefore needs the journal directory
/// moved aside first (the trade daemon's ops runbook, its rollback section).
///
/// 18 -> 19 added ONE variant to the nested `vike_execution::Command` enum, `AdmitSymbol` (a symbol an
/// account's engine takes on demand, carrying that symbol's own grid and contract value, decision
/// 0173). Additive: every v4..v18 frame is a valid v19 frame, and a box that never admits a symbol
/// writes the records it always did, so only the header version moves. The bump is load-bearing in
/// the other direction for v18's reason: a v18 build handed a v19 journal would fail to parse the
/// first `AdmitSymbol` frame, and `check_version`'s rejection of a forward version turns that into
/// a refused start instead of a half-read journal.
///
/// ⚠ v19 is the first step stamped LAZILY (see [`BASE_VERSION`]): opening a v18 journal with this
/// build leaves its header at 18, and the header becomes 19 only when the first `AdmitSymbol` is
/// appended (`Journal::append_command`). So the one-way door closes on first USE of any-symbol
/// trading, not on the first start, and a deploy this build loses before then rolls back onto a
/// v18 build without moving the journal aside.
///
/// 19 -> 20 gave an OLD record a NEW MEANING: `Command::AdmitSymbol` gained four `serde(default)`,
/// `skip_serializing_if`-omitted fields (`quote_currency`, `quote_rate`, `rate_as_of_ms`: the currency a
/// symbol is quoted in and the rate that turns its money into the account's; `initial_margin_requirement`: the
/// symbol's own initial-margin rate), and
/// `vike_execution::EngineSnapshotAccount` gained a sparse `fx` field (the foreign-quoted symbols and a rate per
/// currency, absent while there are none). Additive for the parser, and that is exactly the danger: a
/// v19 build would read a rate-carrying admission, silently ignore the unknown keys, and fold a JPY
/// symbol at par: every PnL, margin and notional of it 150x wrong, with no error anywhere. Only
/// the header refuses it, so the stamp rises to 20 LAZILY, before the first `AdmitSymbol` that names
/// a quote currency or states a margin rate (`version_needed`) or the first `Snapshot` holding an `fx` table
/// (`snap_version_needed`), and a journal that never trades a foreign-quoted symbol stays at 19 (or
/// 18) and keeps its rollback. Every other `AdmitSymbol` still needs only 19. A roll carries the
/// stamp, as it did for 19.
///
/// 20 -> 21 added TWO variants to the nested `vike_execution::Command` enum, `SetAccountTradingState` (the
/// trading state of ONE account's engine, addressed by route key) and `HoldAccount` (the node's own
/// closing-only hold of a lane twin it keeps up to be closed). Additive for the parser in the
/// way v19's was: a v20 build handed a v21 journal would fail to parse the first such frame, and
/// `check_version`'s rejection of a forward version turns that into a refused start instead of a
/// half-read journal. It is stamped LAZILY (`version_needed`): a journal that never carries either
/// record stays at its old stamp (18, 19 or 20) and keeps its rollback; once it has, a build older
/// than the one that wrote the stamp refuses the directory, so a rollback then moves the journal
/// aside first (the closed rollback door the v18 and v19 steps already are). This is a stamp, not a
/// migration: nothing is rewritten and every v4..v20 frame reads unchanged.
///
/// ⚠ **The door can close with NO operator action**, and there are THREE ways in: (1) the operator's
/// `trade account`; (2) the account watcher (`vike-tradehub`'s `sync_twin_holds`) holding a lane
/// twin kept up with something open (`HoldAccount`, raised by the NODE); (3) the startup path that
/// re-halts a restored engine under a `reducing`/`halted` profile (`send_initial_trading_state`'s
/// `SetAccountTradingState`, raised at boot when the restore was not uniform). A box that does any of the
/// three is stamped 21 and a build that reads `4..=20` refuses its journal: a rollback then means
/// restoring the journal as it was before the deploy. Neither record is journaled when it would change
/// nothing (a release with no hold, an unknown or stopped account, a state the engine already holds, a
/// word dropped for a link-held engine), so a no-op never stamps.
///
/// 21 -> 22 (wave 4 of the order kinds) added ONE variant to the nested `vike_model::OrderIntent` enum,
/// `OrderList` (a linked group of orders: an OCO, OTO or OUO group, a ladder), and gave the OLD
/// `contingency_type` slot of an `OrderRequest` and of `JournalSnapshotContingency` a NEW word, `OUO` (a leg
/// whose fill RESIZES its siblings). A v21 build fails to parse the first `OrderList` frame, which
/// restores nothing from the directory, and it reads an `OUO` leg back as the `String` it knows and
/// folds it by its shape, as OCO: a ladder's first target fill would CANCEL the protective stop it
/// should shrink. So it is stamped LAZILY, by three things only: the first `OrderList` frame, accepted
/// or refused ([`version_needed`] and [`intent_version_needed`]: the write-ahead frame is journaled
/// before the core judges it, and a v21 build that cannot parse it would move the directory aside
/// instead of refusing the header in words), the first lone `OUO` leg the core ACCEPTS
/// (`Journal::stamp_order_list_version`: its `Submit` frame parses everywhere), and, as the belt,
/// a `Snapshot` whose book holds an `OUO` leg ([`snap_version_needed`]). A journal that never saw either
/// keeps its stamp and its bytes. The rollback line: mass-cancel every order list before a rollback,
/// and move the journal aside once it is stamped 22.
///
/// 22 -> 23 (wave 6 of the order kinds) added ONE variant to `vike_model::OrderIntent`, `Exercise` (an
/// option exercise, refused on every venue), and gave the OLD `OrderCombo` three NEW keys: `limit` on
/// its legs (a combo priced by its legs), `account` and `order_client_id`. A v22 build fails to parse
/// the first `Exercise` frame, which restores nothing from the directory; it reads a leg-limit combo's
/// legs WITHOUT their limits, so its `build_combo` lowers the spec as a combo MARKET order (no net
/// limit, no leg limit); it routes a combo naming an account by its venue alone; and it mints its own
/// id for a combo its sender named, so the order the venue holds is not the one it restores. Its refold
/// would then mint, send or route what this build refused, held at a limit or put on another account.
/// So it is stamped LAZILY, by the first `Exercise` frame or combo frame carrying any of the keys, accepted or
/// refused ([`intent_version_needed`]: written before the core judges it). No `Snapshot` belt: a
/// leg-limit combo rests only on a paper book (no venue row takes one), a restart empties a paper
/// book, and a `Snapshot` keys each engine's orders by its own route key. A journal that never saw one
/// keeps its stamp and its bytes; the rollback line: move the journal aside once it is stamped 23.
///
/// 23 -> 24 (the attributes wave, decision 0267's 2.13) gave `vike_model::OrderReleasePrice` an
/// additive `venue` (a release's price condition read on ANOTHER venue, absent when `None`). The type
/// is `deny_unknown_fields`, so a v23 build cannot PARSE a record carrying the key (the boot restore
/// would restore nothing and move the directory aside): stamped LAZILY, by a `Submit` whose release
/// names a venue in a write-ahead frame ([`intent_version_needed`], so `append_command` and
/// `append_strategy_submit` stamp it), by a `MintedSubmit` carrying one (the belt in
/// `append_minted_submit`), and by a `Snapshot` whose held-for-release table holds one
/// ([`snap_version_needed`]). Independent of 23's step: a journal with a combo frame and no such
/// release stays 23, one with such a release is 24. A journal that never sees one keeps its stamp and
/// its bytes. The rollback line: cancel every HELD order whose release names a venue, then move the
/// journal aside once it is stamped 24.
///
/// 24 -> 25 (the order client id v2, decision 0270) gave the OLD `vike_model::OrderBracket` a NEW key,
/// `order_client_id`: the sender's group STEM, from which the core derives the three leg ids, so a
/// bracket resent after an unclear reply names the same legs. `OrderBracket` takes no
/// `deny_unknown_fields`, so a v24 build PARSES such a frame and drops the key, and its refold mints
/// three ids of its own: the legs the venue holds are not the ones it restores. So it is stamped
/// LAZILY, by the first bracket frame that names its stem, accepted or refused ([`intent_version_needed`]:
/// written before the core judges it, so `append_command` and `append_strategy_submit` stamp it). No
/// `Snapshot` belt: a `Snapshot` holds a bracket's legs under the ids already minted, never its stem.
/// Independent of the steps before it. A journal that never sees a stem keeps its stamp and its bytes;
/// the rollback line: move the journal aside once it is stamped 25.
///
/// 25 -> 26 (decision 0269's W3c) gave the OLD `vike_model::OrderListLeg` a NEW key, `trail`: a
/// trailing leg's distance, so an order list can hold a trailing exit live. `OrderListLeg` takes no
/// `deny_unknown_fields`, so a v25 build PARSES such a frame and drops the key, and its refold lowers a
/// trailing leg with no trail (refused by its terms rule, so the list is refused whole): the legs the
/// venue holds are not the ones it restores. So it is stamped LAZILY, by the first order-list frame
/// with a trailing leg, accepted or refused ([`intent_version_needed`]: written before the core judges
/// it, so `append_command` and `append_strategy_submit` stamp it). No `Snapshot` belt: a `Snapshot` holds a held
/// leg as its `OrderRequest`, whose `trail` a v25 reader knows. Independent of the steps
/// before it. A journal that never sees one keeps its stamp and its bytes; the rollback line: move the
/// journal aside once it is stamped 26.
///
/// 28 -> 29 bounded the `Snapshot` by what is live (`vike_execution::Engine::journal_snapshot`): its
/// registry leaves ENDED orders out (counted, `ended_orders_left_out`; their ids ride `recent_order_client_ids`), it
/// keeps only the newest closed-PnL rows (`vike_execution::JOURNAL_CLOSED_PNLS`), and its two trade-id sets keep a
/// window of days (`seen_trade_days`, `seen_fsm_trade_days`) and, once that window left an id out, a FLOOR
/// (`fill_floor_ms`). All of it is additive for the parser (no `deny_unknown_fields`). Only the floor changes
/// what a record MEANS to an older build, which would read the windowed list as the whole ledger and book a
/// re-delivery of a dropped fill again: so it is stamped LAZILY, by the first `Snapshot` that states a floor
/// ([`snap_version_needed`]). The rest needs no step: a v28 build never reads an ended order out of a `Snapshot`
/// for anything but the late-retry memory, which `recent_order_client_ids` now carries, and reads no closed-PnL row after
/// a restart. A journal whose ledgers never span the window keeps its stamp and its rollback; the rollback
/// line: move the journal aside once it is stamped 29.
///
/// 29 -> 30 ([`STORED_WORDS_VERSION`]) is the first step that is NOT additive, so the floor moves with it: the
/// owner's phase-4 rulings spelled the journal's stored words out in full, with no serde rename keeping the old
/// ones: the order client id keys (2026-11-11: `Snapshot.order_client_id_sequence`, `order_client_id_session`,
/// `recent_order_client_ids`, a mount row's `order_client_id_code`, `previous_order_client_id`, the
/// `order_client_id` of `GtdExpire`, of a contingency leg and of an emulated child) and the record and key words
/// (`Command`, `Snapshot`, `PortfolioSnapshot`, `OrderEmulation{Armed,Fire,Disarmed}`, `order_emulation_arms`,
/// `mount_attribution`, `arm_sequence`, `timestamp`, `sequence` and the rest); the old spellings are in
/// `CHANGELOG.md`. A v29 frame parsed under the new names would lose those keys (the order client id sequence,
/// the session, the late-retry memory), which is a silent mis-read, so this build REFUSES every segment below 30
/// and stamps every segment 30 from its first byte ([`BASE_VERSION`]): no record gates the step, because every
/// `Snapshot` carries renamed keys. The lazy steps 19..=29 above are history; their `*_VERSION` gates still name
/// what a record needs, and all of them are at or below the base now. The deploy moves the old journal aside
/// (`allow_journal_move`, after a copy), and an older build refuses a v30 journal.
///
/// The same step carries ONE new variant, [`JournalRecord::StrategyFileMounted`] (the strategy file a mount
/// opened and the sha256 of the bytes read, written once when the mount opens), and an additive
/// `strategy_file` on a `Snapshot`'s mount row (`JournalSnapshotMountAttribution::strategy_file`, absent while
/// `None`), the owner's 2026-11-13 ruling that 2b's record rides this step rather than one of its own.
///
/// 30 -> 31 ([`SYMBOL_NAMES_VERSION`], decision 0290) is the second step that is not additive, for the same reason
/// as 30 but on the VALUES: no key changed, every symbol a record names is now its instrument's user name, and a v30
/// symbol may name ANOTHER instrument under the new grammar (bybit's `BTCUSDT`, the perpetual then, the spot pair now).
/// So the floor, the base and the write version move together to 31 and this build refuses every segment below it;
/// no record gates the step (every `Snapshot` names symbols). The deploy moves the old journal aside.
///
/// 31 -> 32 ([`FORECAST_VERSION`], book W35) is additive again: ONE new variant, [`JournalRecord::Forecast`] (a
/// forecast a live mount's strategy published), stamped lazily by the first one, so the floor and the base stay.
///
/// 32 -> 33 ([`EXECUTION_REPORT_VERSION`], package 2's execution stream) is additive again: TWO new variants,
/// [`JournalRecord::ExecutionReport`] (what the OMS states right after a fold) and
/// [`JournalRecord::ExecutionReportsUnverified`] (the reports a boot could not regenerate), stamped lazily by the
/// first of either, so the floor and the base stay. A live core writes a report from its first order event, so a
/// node crosses it at its first order after the deploy, and a rollback then moves the journal aside. The same step
/// carries a THIRD variant, [`JournalRecord::PositionSnapshot`] (every account's positions at a boot), added before the
/// step shipped: a journaled core writes one at every boot, so a node crosses the step at its first boot on it.
///
/// 33 -> 34 ([`BINARY_VERSION`]) is the third step that is not additive: the payload of every frame is msgpack, which
/// no older build parses. So the floor, the base and the write version move together to 34: this build resumes and
/// restores no segment below it (the boot restore refuses it in [`check_version`]'s words, the deploy's pre-flight
/// reads those words and moves the journal aside on the owner's word), and an older build refuses a v34 journal. What
/// stays is the READ of a 31..=33 journal ([`MIN_READ_ONLY_VERSION`], [`check_read_only_version`]): its frames decode as
/// the JSON they are, so a journal moved aside is still read, streamed and inspected by this build.
///
/// 34 -> 35 ([`DENIED_REPEAT_VERSION`], the owner's yes of 2026-11-24) is additive again: ONE new variant,
/// [`JournalRecord::DeniedRepeat`] (repeated gate denials of one strategy order, counted instead of three records
/// each), stamped lazily by the first one, so the floor and the base stay at 34 and a node whose strategies never
/// repeat a denied order keeps its stamp and its rollback. A node that does crosses it at its second identical
/// denial after the deploy; a rollback then moves the journal aside (`allow_journal_move`).
///
/// 35 -> 36 ([`MOMENT_VERSION`], the owner's yes of 2026-11-27, decision 0307) is additive: ONE new variant,
/// [`JournalRecord::MomentTimeout`] (a live moment released without a bar it waited for), stamped lazily by the first
/// one, so the floor and the base stay at 34 and a node whose moments never time out keeps its stamp and its rollback.
/// `SharedCloseTimeout` is read as before and written no more.
///
/// 37 -> 38 ([`REBALANCE_ID_VERSION`], decision 0313) is additive: a rebalance's ids, stamped lazily by the first
/// record carrying one, so the floor and the base stay at 34 and a node none of whose strategies rebalances keeps its
/// stamp and its rollback.
///
/// 38 -> 39 ([`TYPED_VERSION`], decision 0316) is a new CODEC on new segments only: the floor stays at 34, so every
/// named segment reads and restores as it did, and the base is 39 (every new segment is typed from its first byte).
///
/// 39 -> 40 ([`STAND_IN_VERSION`]) is additive and the first LAZY step above 39: an engine snapshot's STAND-IN flag,
/// stamped by the first `Snapshot` holding a stand-in, so the floor stays at 34, the base at 39, and a node that never
/// holds a stand-in keeps its stamp and its rollback.
///
/// 40 -> 41 ([`LAW_END_VERSION`], SPEC_NO_TEXT §3.4) is the second LAZY step above 39: a law end (an emulated parent's,
/// a rebalance's) canceled with its CAUSE and error, never words, stamped by the first such end, so the floor stays at
/// 34 and the base at 39. A law end written in words before it reads with the cause a record from before the field
/// states and no error: its words were display only and are dropped (the owner's Q1 of 2026-12-12), so no floor rises.
/// The same step types the words of a `DeniedRepeat` (venue, symbol), a `PositionSnapshot` account (venue, label) and
/// its positions (venue, symbol), a `Snapshot`'s gateway cursor keys (an account), its mount attribution rows' account
/// and its open lots' symbol, an `ExecutionReport`'s account (a label), and the engine snapshot's symbols (its own, its
/// extra ones, its account's position, mark, multiplier, inverse, margin-mode, fx and coin keys; a position or mark
/// key's venue too): every word a producer writes is a roster venue, a symbol or an account, whose typed bytes are the
/// word's, so they need no stamp, and `state_hash` reads the same text. And it types an iceberg's STOP in its saved law
/// document (`Snapshot.emulated`'s `law`): a `Snapshot` holding one is stamped 41 ([`snap_version_needed`]), and a stop
/// saved in words before reads as stopped with its words dropped (the same Q1).
///
/// 41 -> 42 ([`NO_TEXT_VERSION`], SPEC_NO_TEXT §5) is the fourth step that is not additive: a refusal record keeps no
/// words, and one written before it may hold nothing but words. So the floor, the base and the write version move
/// together to 42, as at 34: the boot restore refuses a 34..=41 segment in [`check_version`]'s words (`got 41, this
/// build reads 42..=42`), the deploy's pre-flight reads them and moves the journal aside on `allow_journal_move`, and
/// an older build refuses a v42 journal. The READ of a 31..=41 journal stays ([`MIN_READ_ONLY_VERSION`]): its rows
/// decode with the word positions skipped.
///
/// 42 -> 43 ([`LIST_VERSION`], the owner's «да, Б» of 2026-12-13) is additive and LAZY: an error's list param (code 6
/// of `crate::codec::enums`' param codec), stamped by the first frame that writes one, at any depth of any record, so
/// the floor and the base stay at 42, a deploy moves no journal aside, and a node that never journals a list keeps its
/// stamp and its rollback.
///
/// 43 -> 44 ([`LAW_ROW_VERSION`], the strings audit's J20..J22, the owner's «yes all» of 2026-12-13) is additive and
/// LAZY: a law's saved state is its typed row (`crate::codec::laws`), stamped by the first record holding one (a
/// `Snapshot` with an emulated parent's or a rebalance's law, a rebalance step's state), so the floor and the base stay
/// at 42, a deploy moves no journal aside, and a node that works no emulated order and no rebalance keeps its stamp and
/// its rollback. The same step writes two observation records' reasons as cause codes (`crate::causes`), which need no
/// stamp: a build before it reads an unverified window's reason as empty (no fold reads it) and an unknown account as
/// unknown (its words position holds `crate::codec::rows`' `UNKNOWN_FOR_AN_OLDER_BUILD`), never as flat.
///
/// 44 -> 45 ([`TYPED_PARAM_VERSION`], the owner's «yes do all» of 2026-12-16) is additive and LAZY: an error's typed
/// param kinds (codes 7..=11 of `crate::codec::enums`' param codec: a symbol, an account, a mount, an order, an enum
/// value), stamped by the first frame that writes one, at any depth of any record, and by a `Snapshot` whose law saved
/// one, so the floor and the base stay at 42 and a deploy moves no journal aside. A venue param keeps code 3, whose
/// bytes were a roster venue's code already.
///
/// 45 -> 46 ([`CHASE_STOP_VERSION`], the owner's «do» of 2026-12-20) is additive and LAZY: a chaser's stop is typed in
/// its law's row (`crate::codec::laws`), stamped by a `Snapshot` holding a chaser that stopped, so the floor and the
/// base stay at 42 and a deploy moves no journal aside.
///
/// 46 -> 47 ([`CANCEL_FILLED_VERSION`]) is additive and LAZY: a cancel states the venue's final filled quantity at its
/// row's new position 7, stamped by the first record carrying a cancel that states one, so the floor and the base stay
/// at 42 and a deploy moves no journal aside.
///
/// 47 -> 48 ([`CLOSES_TAKEN_VERSION`], D6) is additive and LAZY: one new variant, `JournalRecord::OrderTakeClose`, and the
/// `Snapshot`'s `takes` at its last position, 18, each stamped by the first record holding one, so the floor and
/// the base stay at 42 and a node whose flattens take nothing keeps its stamp.
///
/// 48 -> 49 ([`CHAIN_MEMBERS_VERSION`]) is additive and LAZY: an engine snapshot's modify-chain members (its row's
/// new position 31), stamped by a `Snapshot` holding one, so the floor and the base stay at 42 and a deploy moves no
/// journal aside.
///
/// 49 -> 50 ([`COMMISSION_NAMES_VERSION`]) moves the BASE and not the floor: no byte of a row moved, but the hash every
/// `Snapshot` records did, so every segment this build begins is stamped 50 ([`BASE_VERSION`]), a v49 build refuses
/// it at boot, and a 42..=49 journal still resumes here, its deploy moving nothing aside.
///
/// 50 -> 51 ([`BRACKET_STEM_TYPED_VERSION`], the compile fence's P7) is additive and LAZY: a bracket's group stem is
/// TYPED, its row written as its parts (tag 1) where 50 wrote its text (tag 2), stamped by the first bracket frame that
/// names a stem the door typed, so the floor stays at 42, the base at 50, and a deploy moves no journal aside.
pub(crate) const MIN_READABLE_VERSION: u32 = NO_TEXT_VERSION;
/// The OLDEST format this build still READS, never resumes and never restores from: the journals 31..=41 (each moved
/// aside by a floor step, [`BINARY_VERSION`] or [`NO_TEXT_VERSION`]). The offline readers (`Journal::read_all`, `read_since`,
/// `read_durable_since`, `read_closed_since`, the tearsheet's `fills_from_journal`) accept it; the boot restore's
/// `Journal::read_all_located` and `Journal::open` take [`MIN_READABLE_VERSION`].
pub(crate) const MIN_READ_ONLY_VERSION: u32 = SYMBOL_NAMES_VERSION;
/// The format version a segment is stamped with until a record only a newer one can read is
/// appended: a fresh segment, and a resumed older one (restamped UP to this, never past it).
/// [`VERSION`] is the newest this build can write; a segment is raised to it by
/// `Journal::append_command` when the record needs it and never lowered. Raise this, in the same
/// commit as the step it opens, only when that step is NOT gated on a record (a changed field of a
/// record every box writes), and say in the step's paragraph above why no record can gate it. It is
/// [`COMMISSION_NAMES_VERSION`], above the floor ([`NO_TEXT_VERSION`]): every `Snapshot` records a hash in that step's
/// words, every segment this build begins is typed from its first byte ([`TYPED_VERSION`], decision 0316), and no lazy
/// step below it raises anything on one.
pub(crate) const BASE_VERSION: u32 = COMMISSION_NAMES_VERSION;
pub(crate) const HEADER: usize = 16; // magic u32 | version u32 | first_sequence u64

/// The version `Command::AdmitSymbol` first needed: a [`BASE_VERSION`] reader cannot parse the variant.
pub(crate) const ADMIT_SYMBOL_VERSION: u32 = 19;

/// The version an `AdmitSymbol` naming a quote currency or stating a margin rate first needed (and a
/// `Snapshot` holding the rate table): a v19 reader would fold the symbol at par.
pub(crate) const QUOTE_CURRENCY_VERSION: u32 = 20;

/// The version `Command::SetAccountTradingState` and `Command::HoldAccount` first needed: a v20 reader
/// cannot parse either variant.
pub(crate) const ACCOUNT_STATE_VERSION: u32 = 21;

/// The version an `OrderIntent::OrderList` and an `OUO` link first needed: a v21 reader cannot parse
/// the variant and folds an OUO leg as OCO.
pub(crate) const ORDER_LIST_VERSION: u32 = 22;

/// The version an `OrderIntent::Exercise`, a combo priced by its legs, a combo naming its account and
/// a combo naming its order client id first needed: a v22 reader cannot parse the variant, lowers a
/// leg-limit combo as a combo market order, routes a combo by its venue alone and mints its own id.
pub(crate) const LEG_LIMIT_EXERCISE_VERSION: u32 = 23;

/// The version a request whose release reads a price on another venue (`OrderReleasePrice::venue`) first
/// needed: a v23 reader cannot parse the key (`deny_unknown_fields`).
pub(crate) const RELEASE_VENUE_VERSION: u32 = 24;

/// The version a bracket naming its group stem (`OrderBracket::order_client_id`) first needed: a v24
/// reader drops the key and mints its own leg ids on replay.
pub(crate) const BRACKET_STEM_VERSION: u32 = 25;

/// The version an order list holding a trailing leg (`OrderListLeg::trail`) first needed: a v25 reader
/// drops the key and refolds the leg with no trail.
pub(crate) const TRAILING_LEG_VERSION: u32 = 26;

/// The version an EMULATED order first needed (decision 0275): a `Command::Emulated` step, and a `Snapshot`
/// holding an emulated parent (`Snapshot.emulated`). A v26 reader cannot parse the step, and would read the
/// `Snapshot` back without its parents, whose children it would then adopt as plain orders nobody works. A
/// node that never emulates never writes either, and keeps its rollback.
pub(crate) const EMULATED_VERSION: u32 = 27;

/// The version a shared close's timeout (`JournalRecord::SharedCloseTimeout`) first needed (decision 0271): a
/// build from before it cannot parse the variant, and a frame it cannot parse ends the segment as unreadable,
/// so the first marker raises the header to a step that build refuses instead. A node whose shared closes
/// never time out keeps its stamp. (A mount's closed-trade ledger in `Snapshot.closed_trades` needs no step: a
/// build from before the key ignores it.) Written by a test build only since format 36 (the moment's timeout
/// replaced it).
#[cfg(any(test, feature = "test-support"))]
pub(crate) const SHARED_CLOSE_VERSION: u32 = 28;

/// The version a `Snapshot` whose fill ledger LEFT AN ID OUT first needed (`vike_execution::EngineSnapshot::fill_floor_ms`,
/// the journal `Snapshot` keeping a window of days of trade ids: `vike_execution::account::fill_window`). A v28 reader parses
/// it and reads the windowed list as the whole ledger, with no floor, so a venue re-delivering a fill the window
/// dropped would be booked a second time. Stamped LAZILY by [`snap_version_needed`]: a journal whose ledgers span
/// less than the window (every box younger than it, every quiet account) never writes a floor and keeps its
/// rollback.
pub(crate) const FILL_WINDOW_VERSION: u32 = 29;

/// The version a live mount's published FORECAST (`JournalRecord::Forecast`, book W35) first needed: a v31 build cannot
/// parse the variant, and a frame it cannot parse ends the segment as unreadable, so the first forecast raises the
/// header to a step that build refuses instead (the `SHARED_CLOSE_VERSION` precedent). ADDITIVE and lazy: no field of
/// an existing record changed, so [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay at
/// [`SYMBOL_NAMES_VERSION`], and a node none of whose strategies publishes a forecast keeps its stamp (and its
/// rollback).
pub(crate) const FORECAST_VERSION: u32 = 32;

/// The version an EXECUTION REPORT (`JournalRecord::ExecutionReport`, and its `ExecutionReportsUnverified`) first
/// needed: a v32 build cannot parse either variant, so the first one raises the header to a step that build refuses
/// (the [`FORECAST_VERSION`] precedent). ADDITIVE and lazy: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay.
pub(crate) const EXECUTION_REPORT_VERSION: u32 = 33;

/// The version a count of REPEATED DENIALS (`JournalRecord::DeniedRepeat`) first needed: a v34 build cannot parse the
/// variant, so the first one raises the header to a step that build refuses (the [`FORECAST_VERSION`] precedent).
/// ADDITIVE and lazy: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay.
pub(crate) const DENIED_REPEAT_VERSION: u32 = 35;

/// The version a live MOMENT's timeout (`JournalRecord::MomentTimeout`, decision 0307) first needed: a v35 build cannot
/// parse the variant, so the first one raises the header to a step that build refuses (the [`FORECAST_VERSION`]
/// precedent). ADDITIVE and lazy: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay.
pub(crate) const MOMENT_VERSION: u32 = 36;

/// The version a strategy's REBALANCE (`vike_model::OrderIntent::Rebalance`) first needed: a v36 build cannot parse the
/// variant, so the first frame carrying one (a `StrategySubmit`, or a `Command` naming it, which the core refuses but
/// journals) raises the header to a step that build refuses (the [`FORECAST_VERSION`] precedent). The same ONE step
/// carries the core's work on it: a `vike_execution::Command::Rebalance` step (the law's saved state, or its end),
/// which a v36 build cannot parse either ([`version_needed`]), and a `Snapshot` holding a rebalance's book
/// (`Snapshot.rebalances`, [`snap_version_needed`]), which a v36 build would read back without it and so restore
/// the children as plain orders no law works. ADDITIVE and lazy: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay,
/// and a node none of whose strategies rebalances keeps its stamp.
pub(crate) const REBALANCE_VERSION: u32 = 37;

/// The version a rebalance's IDS first needed (decision 0313: an order is addressed by its `vike_model::OrderStrategyId`,
/// its tag is a label): `vike_model::RebalanceRequest::id`, a `vike_execution::RebalanceStep`'s `id` and a
/// `vike_execution::RebalanceChildRef`'s `id`, each a `serde(default)` key omitted while `None`. A v37 build parses
/// such a record and DROPS the ids: it keys the rebalance by its label, text that no longer names one rebalance (two of
/// a mount may share it, or have none), and finds no child by its id, so a restore could end the wrong rebalance or wait
/// for none of its children. So it is stamped LAZILY, by the first frame carrying one: a strategy's rebalance submit
/// ([`intent_version_needed`]), a rebalance's step ([`version_needed`]) and a `Snapshot` whose book holds one
/// ([`snap_version_needed`]). ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, a rebalance record without
/// ids writes the bytes it always did, and a v37 record reads back with every id `None`. The same step carries an
/// emulated parent's live child id (`crate::JournalSnapshotOrderEmulation::child_id`, the law's slot names its child
/// by it): a v37 build would restore the child with no id its law knows, so a `Snapshot` naming one is stamped here too.
pub(crate) const REBALANCE_ID_VERSION: u32 = 38;

/// The TYPED payload (decision 0316, `crate::codec`): a segment stamped this or later holds positional rows and its own
/// dictionary frames, never named msgpack, and no segment mixes the two. Every reader walks it through `crate::frame`'s
/// `walk_frames_until`, the segment's dictionary collected from its header, and the writer writes it on every segment
/// it begins ([`BASE_VERSION`]): `Journal::open` resumes a typed segment with its dictionary and never appends a typed
/// frame to a named one (34..=38: it closes it and goes on in a new typed segment). No lazy step 19..=38 raises a typed
/// segment; the first above it is [`STAND_IN_VERSION`]. The reader's build (the step before this writer) is the
/// rollback floor: it reads whatever this build wrote; a build before it refuses the journal in [`check_version`]'s
/// words.
pub(crate) const TYPED_VERSION: u32 = 39;

/// The version an engine snapshot's STAND-IN first needed (`vike_execution::EngineSnapshot::stand_in`: a stopped
/// primary a newer engine of its account replaced, decision 0169, and the no-account placeholder, decision 0283). Until
/// it a `Snapshot` wrote the stand-in's account as its WORD plus `vike_execution::RETIRED_ROUTE_KEY_SUFFIX` (`0` and a
/// Name word at position 18 of the engine's row); from it the account is typed there (venue code and label, as every
/// other engine's) and the flag is the row's NEW position 30. A v39 build reads such a row (it skips position 30) and
/// takes the stand-in for its ACCOUNT'S BOOK: the boot restore would apply a stopped engine's state onto the account's
/// live engine. So it is stamped LAZILY, by the first `Snapshot` holding a stand-in ([`snap_version_needed`]): no other
/// record carries one. ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, a `Snapshot` without a stand-in
/// writes the row it did but for the field count (`n` 30 -> 31, which a v39 reader skips), and `state_hash` did not
/// move (a stand-in's key is hashed as its old word, `vike_execution::EngineSnapshot::route_word`). A rollback build
/// refuses a stamped journal at boot in [`check_version`]'s words.
pub(crate) const STAND_IN_VERSION: u32 = 40;

/// The version a law end CANCELED with its cause first needed (SPEC_NO_TEXT §3.4: `vike_execution::EmulatedEnd::Canceled`
/// and `vike_execution::rebalance::RebalanceEnd::Canceled` hold `cause` and `error`, no words). An emulated end writes
/// its new code 2, which a v40 build cannot parse (`UnknownCode`: the frame does not read, and the segment ends there);
/// a rebalance end writes its cause and error at the End row's NEW positions 1 and 2, which a v40 build skips, reading
/// the end as FILLED. So it is stamped LAZILY, by the first such end ([`version_needed`]): a `Filled` end writes the
/// bytes it did, and a node none of whose emulated or rebalancing orders is canceled keeps its stamp and its rollback.
/// A `Snapshot` holding an iceberg's typed STOP stamped it too (since format 44 any law state stamps
/// [`LAW_ROW_VERSION`]). ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, an end written in words before it reads as canceled
/// with the cause a record from before the field states, and `state_hash` does not move (no end is engine state). A
/// rollback build refuses a stamped journal at boot in [`check_version`]'s words.
pub(crate) const LAW_END_VERSION: u32 = 41;

/// The step that took the WORDS off the refusal records (SPEC_NO_TEXT §5, the owner's Q1 of 2026-12-12): the five
/// refusal events, an `ExecutionReport` and a `DeniedRepeat` carry their typed `error` (a cancel its `cause` too), and
/// no `reason`, `refusal_id` or `post_only_would_cross`; their row positions stay, written absent. A record written
/// in words before it may carry nothing else (an untyped producer's refusal), and the owner chose no field to keep
/// them in. So it is a FLOOR step like [`BINARY_VERSION`]: this one number is the write version, the base and the
/// floor, this build resumes and restores nothing older (the boot refuses it in [`check_version`]'s words), and the
/// deploy moves the old journal aside on the owner's `allow_journal_move`. A 31..=41 journal stays READABLE
/// ([`MIN_READ_ONLY_VERSION`]) with its words skipped. No engine state carried the words, so `state_hash` does not move.
pub(crate) const NO_TEXT_VERSION: u32 = 42;

/// The version an error's LIST param first needed (`vike_errors::ParamValue::List`, the typed list kind:
/// `crate::codec::enums`' param code 6, the row `[0 items, 1 more]`). A v42 build reads a code it does not know as
/// `UnknownCode`: the frame does not read, and the segment ENDS there, silently, at boot. So it is stamped LAZILY, by
/// the first frame that writes one, at any depth of any record (`crate::writer::append`'s `frame_typed` reads the
/// encoder's mark) and by a `Snapshot` whose emulated law saved one (since format 44 any law state stamps
/// [`LAW_ROW_VERSION`]), and a v42 build then
/// refuses the journal at boot in [`check_version`]'s words (`got 43, this build reads 42..=42`) instead. ADDITIVE:
/// [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, a record without a list writes the bytes it did, and a node
/// none of whose journaled errors holds a list (every node at this step: a list is said in the ring and in an operator
/// verb's refusal, which no record holds) keeps its stamp and its rollback. `state_hash` does not move: no error is
/// engine state.
pub(crate) const LIST_VERSION: u32 = 43;

/// The version a law's saved state as a POSITIONAL ROW first needed (the strings audit's J22, `crate::codec::laws`): an
/// emulated parent's and a rebalance's law in a `Snapshot` (the row at a new last position, the named msgpack position
/// written absent) and a rebalance step's `State` (its new code 3). A v43 build skips the new position and reads the law
/// as `null`, which restores a FRESH law (the whole size worked again beside the live child), and reads code 3 as
/// `UnknownCode` (the segment ends there, silently). So it is stamped LAZILY, by the first record holding a law's state
/// ([`version_needed`] for the step, [`snap_version_needed`] for the `Snapshot`; any state that is not `null`, a
/// document no row states included, so the stamp is a cheap test on the core thread and never short of the encoder),
/// and a v43 build refuses the journal at boot in [`check_version`]'s words (`got 44, this build reads 42..=43`).
/// ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, a document no row states is written as it was, and a
/// node that works no emulated order and no rebalance keeps its stamp and its rollback. `state_hash` does not move: no
/// law's state is hashed. The same step carries the cause codes of `crate::causes`, which stamp nothing
/// ([`MIN_READABLE_VERSION`]'s paragraph says why).
pub(crate) const LAW_ROW_VERSION: u32 = 44;

/// The version an error's TYPED param kinds first needed (the owner's typed param kinds of 2026-12-16,
/// `vike_errors::ParamValue`'s `Symbol`, `Account`, `Mount`, `Order` and `Enum`: `crate::codec::enums`' param codes
/// 7..=11, each written as the journal writes that identity elsewhere, a symbol id, an account, a mount id, an order's
/// numbers, an enum value's vocabulary number and code). A v44 build reads a code it does not know as `UnknownCode`:
/// the frame does not read, and the segment ENDS there, silently, at boot. So it is stamped LAZILY, as
/// [`LIST_VERSION`] is: by the first frame that writes one, at any depth of any record (`crate::writer::append`'s
/// `frame_typed` reads the encoder's mark), and by a `Snapshot` whose law's saved document holds one
/// ([`snap_version_needed`], `law_holds_a_typed_param`), and a v44 build then refuses the journal at boot in
/// [`check_version`]'s words (`got 45, this build reads 42..=44`) instead. ADDITIVE: [`MIN_READABLE_VERSION`] and
/// [`BASE_VERSION`] stay, a record whose errors hold none of these kinds writes the bytes it did (a venue param keeps
/// code 3, which wrote a roster venue's code already), and a node that journals no such error keeps its stamp and its
/// rollback. `state_hash` does not move: no error is engine state.
pub(crate) const TYPED_PARAM_VERSION: u32 = 45;

/// The version a chaser's TYPED stop first needed (`vike_execution::emulated::chase::OrderEmulationChaseStop`, the
/// owner's «do» of 2026-12-20, decision 0296's amendment of that day): its law row writes the stop at a new last
/// position and its words position absent for ever (`crate::codec::laws`). A v45 build reads that row as a chaser that
/// works (its words absent, the new position skipped), and a restart would chase again what the law had stopped. So
/// it is stamped LAZILY by a `Snapshot` holding a stopped chaser ([`snap_version_needed`], `chase_stopped`: a pegged
/// parent whose saved document's `ended` is not `null`), and a v45 build refuses the journal at boot in
/// [`check_version`]'s words (`got 46, this build reads 42..=45`) instead. A row written before reads its words as the
/// stop's `SavedInWords` (the owner's Q1 of 2026-12-12). ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay,
/// a working chaser and an iceberg write the bytes they did, and a node that holds no stopped chaser in a `Snapshot`
/// keeps its stamp and its rollback. `state_hash` does not move: no law's state is hashed.
pub(crate) const CHASE_STOP_VERSION: u32 = 46;

/// The version a cancel stating the venue's FINAL filled quantity first needed (`vike_model::events::OrderCanceled`'s
/// `filled_qty`: binance's and aster's cancel answer, `executedQty` on REST and `z` on the stream; the row's new
/// position 7, `crate::codec::rows`). A v46 build skips the position and reads the cancel as stating none, so its
/// refold sizes a cancel-first modify's replacement from the fills it folded alone, where the live core counted the
/// venue's figure too (`vike_core`'s `left_to_place`: a fill the venue reports after the cancel is in it and in no
/// folded order), and places a size the live run did not. So it is stamped LAZILY by the first record carrying such a
/// cancel ([`version_needed`]: a venue event, bare or off a gateway's trade link), and a v46 build refuses the journal
/// at boot in [`check_version`]'s words (`got 47, this build reads 42..=46`) instead. A `Snapshot` holding one (an
/// order's kept `deferred_events`) is not stamped: no modify survives a restart (its table is core-local), so nothing
/// a restore folds sizes from it. ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, a cancel stating none
/// writes the bytes it did, and a node whose venues state none keeps its stamp and its rollback. `state_hash` does not
/// move: no engine state holds the figure (the engine keeps it in a side table, `Engine::filled_at_cancel`).
pub(crate) const CANCEL_FILLED_VERSION: u32 = 47;

/// The version a flatten's TAKE first needed (`JournalRecord::OrderTakeClose`, D6: `vike_core`'s `cold/closes.rs`),
/// and a `Snapshot` holding one (`takes`, its position 18). A v47 build cannot parse the record, and reads such a
/// `Snapshot` back without the take, whose put-back it would then never make. So both are stamped LAZILY: the record by
/// its append ([`crate::Journal::append_takes`]), the `Snapshot` by [`snap_version_needed`]. ADDITIVE:
/// [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, and a node whose flattens take nothing keeps its stamp and its
/// rollback. `state_hash` does not move: a take moves fenced state only through its disarms and cancels.
pub(crate) const CLOSES_TAKEN_VERSION: u32 = 48;

/// The version an engine snapshot's MODIFY-CHAIN MEMBERS first needed (`vike_execution::EngineSnapshot::chain_members`:
/// a fresh-mint member of an open cancel-then-new chain and its root, the lineage a trimmed registry or a boot restore
/// loses, `vike_execution::OrderChainMembers`): its row writes them at a new last position 31 (`crate::codec::rows`). A
/// v48 build skips the position and restores the engine without them, and a cancel naming such a member after the
/// restart would send nothing. So it is stamped LAZILY by a `Snapshot` holding one ([`snap_version_needed`]), and a v48
/// build refuses the journal at boot in [`check_version`]'s words (`got 49, this build reads 42..=48`) instead.
/// ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay, an engine whose chains are all within their shape's cap
/// writes the row it did but for the field count (`n` 31 -> 32, which a v48 reader skips), and a node that holds no such
/// member in a `Snapshot` keeps its stamp and its rollback. `state_hash` does not move: the rows are not hashed, as the
/// lineage they are read off is not.
pub(crate) const CHAIN_MEMBERS_VERSION: u32 = 49;

/// The version that NAMED A TRADE'S CHARGE «commission» (the owner's rule of 2026-12-23: «fee» is left to the other
/// charges, a delivery's, a builder's, a liquidation's): an engine snapshot's account writes `commissions_paid`,
/// `commissions_by_asset` and `commission_corrected` (a coin ledger and a mount attribution `commissions_paid`), where a
/// build before it wrote `fees_paid`, `fees_by_asset` and `fee_adjusted` (`vike_execution::COMMISSION_KEYS_BEFORE_FORMAT_50`).
/// A typed row is positional, so no byte of a record moved; the `state_hash` every `Snapshot` records did, since every
/// engine writes those keys. So no record gates the step: it is the base ([`BASE_VERSION`]) and a v49 build refuses a
/// journal this build began in [`check_version`]'s words (`got 50, this build reads 42..=49`), rather than resume
/// hashes it cannot take again. The floor stays at 42: a 42..=49 journal resumes here, and its replay fences each
/// `Snapshot` it wrote on the hash in that build's words (`vike_execution::state_hash_before_commission_names`, read by
/// `vike_core::replay::replay_offline`). A named payload of 31..=38 spells the renamed keys as its build did, and
/// `crate::frame`'s `decode` reads them in this build's words.
pub(crate) const COMMISSION_NAMES_VERSION: u32 = 50;

/// The version a bracket's TYPED group stem first needed (`vike_model::OrderBracket::order_client_id`, the compile
/// fence's P7: `vike_model::orders::client_id::OrderSessionsRead::key_of_stem`): one of ours with no suffix, written as
/// its parts (`crate::codec::order_client_id`'s tag 1) where a build before it wrote the stem's text (tag 2). A v50 build
/// reads such a row as a key of ours, which its core takes for no stem, so a replay would refuse the bracket the live
/// run placed. So it is stamped LAZILY, by the first frame carrying a bracket that names a stem
/// ([`intent_version_needed`]), and a v50 build refuses the journal at boot in [`check_version`]'s words (`got 51, this
/// build reads 42..=50`) instead. ADDITIVE: [`MIN_READABLE_VERSION`] and [`BASE_VERSION`] stay; a stem written as its
/// text before it reads back typed (`crate::codec::order_client_id::get_stem_key`, and a named frame's serde), and a
/// node whose brackets name no stem keeps its stamp and its rollback. `state_hash` does not move: no stem is engine
/// state.
pub(crate) const BRACKET_STEM_TYPED_VERSION: u32 = 51;

/// Whether `e` is a chaser (a pegged parent: `vike_core`'s emulator restores it by that rule) whose saved document holds
/// its stop ([`CHASE_STOP_VERSION`]).
fn chase_stopped(e: &crate::JournalSnapshotOrderEmulation) -> bool {
    e.request.order_type == vike_model::OrderType::Pegged
        && e.law.get("ended").is_some_and(|ended| !ended.is_null())
}

/// Whether a law's saved document holds an error param of [`TYPED_PARAM_VERSION`]'s kinds, at any depth: in its
/// words, an object of ONE key named `symbol`, `account`, `mount`, `order` or `enum` (`vike_errors::ParamValue`'s
/// readable shape); in its numbers (a `vike_model::StrategyState` since decision 0296's amendment of 2026-12-20), an
/// error's `params` list holding a `[code, value]` pair whose code is 7..=11 (its binary shape). A field of a law's
/// own state that happened to read so stamps the segment one step early, never late.
fn law_holds_a_typed_param(law: &serde_json::Value) -> bool {
    let coded = |param: &serde_json::Value| {
        param.as_array().is_some_and(|pair| {
            pair.len() == 2 && pair[0].as_u64().is_some_and(|code| (7..=11).contains(&code))
        })
    };
    match law {
        serde_json::Value::Object(map) => {
            let typed =
                |key: &str| matches!(key, "symbol" | "account" | "mount" | "order" | "enum");
            (map.len() == 1 && map.keys().any(|key| typed(key)))
                || map.get("params").and_then(|p| p.as_array()).is_some_and(|p| p.iter().any(coded))
                || map.values().any(law_holds_a_typed_param)
        }
        serde_json::Value::Array(items) => items.iter().any(law_holds_a_typed_param),
        _ => false,
    }
}

/// The version a record carrying `req` needs for its release: [`RELEASE_VENUE_VERSION`] when its price
/// condition names a venue, [`BASE_VERSION`] otherwise. Three `Option` tests.
pub(crate) fn release_version_needed(req: &vike_model::OrderRequest) -> u32 {
    if req.release.and_then(|r| r.price).is_some_and(|c| c.venue.is_some()) {
        RELEASE_VENUE_VERSION
    } else {
        BASE_VERSION
    }
}

/// The version a segment must carry BEFORE `msg` is appended to it: [`ACCOUNT_STATE_VERSION`] for a
/// `SetAccountTradingState` or `HoldAccount`, [`QUOTE_CURRENCY_VERSION`] for an
/// `AdmitSymbol` that names a quote currency (a v19 reader would fold its symbol at par) or states
/// the symbol's own margin rate (a v19 reader would margin it at the engine-wide rate, which for a
/// 1x spot symbol on a leveraged engine UNDER-states the margin it needs),
/// [`ADMIT_SYMBOL_VERSION`] for any other `AdmitSymbol`, [`ORDER_LIST_VERSION`] for an order list and
/// [`LEG_LIMIT_EXERCISE_VERSION`] for an exercise or a combo with an account, an order client id or leg
/// limits, [`BRACKET_STEM_VERSION`] for a bracket naming its stem, [`TRAILING_LEG_VERSION`] for an
/// order list with a trailing leg ([`intent_version_needed`]), [`REBALANCE_VERSION`] for a rebalance's step
/// (`Command::Rebalance`) as for its intent ([`REBALANCE_ID_VERSION`] for one naming its id or a child's),
/// [`EMULATED_VERSION`] for an emulated step, [`LAW_END_VERSION`] for either's end canceled with its cause,
/// [`LAW_ROW_VERSION`] for a rebalance step's state that is not `null`, [`CANCEL_FILLED_VERSION`] for a venue's cancel
/// that states its final filled quantity, [`BASE_VERSION`] for the rest.
pub(crate) fn version_needed(msg: &vike_execution::Ingest) -> u32 {
    use vike_model::events::Event;
    let states_filled = |e: &Event| matches!(e, Event::OrderCanceled(c) if c.filled_qty.is_some());
    match msg {
        vike_execution::Ingest::Event(e) if states_filled(e) => CANCEL_FILLED_VERSION,
        vike_execution::Ingest::GatewayEvent(g) if states_filled(&g.event) => CANCEL_FILLED_VERSION,
        vike_execution::Ingest::Command(vike_execution::Command::AdmitSymbol(a)) => {
            if a.quote_currency.is_some() || a.initial_margin_requirement.is_some() {
                QUOTE_CURRENCY_VERSION
            } else {
                ADMIT_SYMBOL_VERSION
            }
        }
        vike_execution::Ingest::Command(
            vike_execution::Command::SetAccountTradingState { .. }
            | vike_execution::Command::HoldAccount { .. },
        ) => ACCOUNT_STATE_VERSION,
        vike_execution::Ingest::Command(vike_execution::Command::Order(intent)) => {
            intent_version_needed(intent)
        }
        vike_execution::Ingest::Command(vike_execution::Command::OrderOn(routed)) => {
            intent_version_needed(&routed.intent)
        }
        vike_execution::Ingest::Command(vike_execution::Command::Emulated(step)) => {
            if matches!(
                step.verb,
                vike_execution::EmulatedVerb::End(vike_execution::EmulatedEnd::Canceled { .. })
            ) {
                LAW_END_VERSION
            } else {
                EMULATED_VERSION
            }
        }
        // a rebalance's step: the intent's own stamp, one format step for the verb, its steps and its book
        vike_execution::Ingest::Command(vike_execution::Command::Rebalance(step)) => {
            if matches!(&step.verb, vike_execution::RebalanceVerb::State(law) if !law.is_null()) {
                return LAW_ROW_VERSION;
            }
            if matches!(
                step.verb,
                vike_execution::RebalanceVerb::End(
                    vike_execution::rebalance::RebalanceEnd::Canceled { .. }
                )
            ) {
                return LAW_END_VERSION;
            }
            let names_child = |c: &vike_execution::RebalanceChildRef| c.id.is_some();
            let ids = step.id.is_some()
                || matches!(&step.verb, vike_execution::RebalanceVerb::Children(c) if c.iter().any(names_child));
            if ids { REBALANCE_ID_VERSION } else { REBALANCE_VERSION }
        }
        _ => BASE_VERSION,
    }
}

/// The version a record carrying `intent` needs: [`ORDER_LIST_VERSION`] for an order list (written
/// before the core judges it, so a list it refuses stamps too: a v21 build cannot parse the frame),
/// [`LEG_LIMIT_EXERCISE_VERSION`] for an exercise and for a combo that names an account or a client
/// order id or whose legs carry a limit (the same way), [`RELEASE_VENUE_VERSION`] for a submit whose
/// release names a price venue (the same reason, a v23 build), [`BRACKET_STEM_TYPED_VERSION`] for a bracket naming a
/// typed stem (a v50 build) and [`BRACKET_STEM_VERSION`] for one naming a text that is no stem (a v24 build),
/// [`TRAILING_LEG_VERSION`] for an order list with a trailing leg (a
/// v25 build), [`REBALANCE_VERSION`] for a rebalance (a v36 build; [`REBALANCE_ID_VERSION`] once its broker stamped its
/// id, a v37 build), [`BASE_VERSION`] for every other intent. One
/// discriminant test, three `Option` tests on
/// a submit, two on a bracket, one per leg of an order list.
pub(crate) fn intent_version_needed(intent: &vike_model::OrderIntent) -> u32 {
    match intent {
        // a stem the door typed writes its parts; one it could not type (no v2 stem) writes its text, as 25 did
        vike_model::OrderIntent::Bracket(spec)
            if spec.order_client_id.is_some_and(|stem| stem.is_ours()) =>
        {
            BRACKET_STEM_TYPED_VERSION
        }
        vike_model::OrderIntent::Bracket(spec) if spec.order_client_id.is_some() => {
            BRACKET_STEM_VERSION
        }
        vike_model::OrderIntent::OrderList(spec) if spec.legs.iter().any(|l| l.trail.is_some()) => {
            TRAILING_LEG_VERSION
        }
        vike_model::OrderIntent::OrderList(_) => ORDER_LIST_VERSION,
        vike_model::OrderIntent::Exercise(_) => LEG_LIMIT_EXERCISE_VERSION,
        vike_model::OrderIntent::Combo(spec)
            if spec.account.is_some()
                || spec.order_client_id.is_some()
                || spec.legs.iter().any(|l| l.limit.is_some()) =>
        {
            LEG_LIMIT_EXERCISE_VERSION
        }
        vike_model::OrderIntent::Submit(req) => release_version_needed(req),
        vike_model::OrderIntent::Rebalance(r) if r.id.is_some() => REBALANCE_ID_VERSION,
        vike_model::OrderIntent::Rebalance(_) => REBALANCE_VERSION,
        // NO WILDCARD (decision 0311): a new verb a build from before it cannot parse must raise the stamp, so it is
        // decided here, never stamped the base by default.
        vike_model::OrderIntent::Bracket(_)
        | vike_model::OrderIntent::Combo(_)
        | vike_model::OrderIntent::SubmitBatch(_)
        | vike_model::OrderIntent::Cancel(_)
        | vike_model::OrderIntent::CancelBatch(_)
        | vike_model::OrderIntent::Modify { .. }
        | vike_model::OrderIntent::Confirm(_)
        | vike_model::OrderIntent::MassCancel { .. }
        | vike_model::OrderIntent::Flatten { .. }
        | vike_model::OrderIntent::MarketExit { .. }
        | vike_model::OrderIntent::ArmConditional(_)
        | vike_model::OrderIntent::DisarmConditional { .. } => BASE_VERSION,
    }
}

/// The version a segment must carry BEFORE a `Snapshot` of `engines`, the contingency book
/// `contingencies` and the held-for-release table `held` is appended: [`RELEASE_VENUE_VERSION`] when
/// a held release names a price venue (a v23 build cannot parse it), [`ORDER_LIST_VERSION`] when the
/// book holds an `OUO` leg (a v21 build restores it as OCO), [`QUOTE_CURRENCY_VERSION`] when any engine
/// holds a foreign-quoted symbol (the table that makes its symbols' units the account's — without it a
/// v19 build restores their base units at par), [`BASE_VERSION`] otherwise.
///
/// The record that created either normally raised the stamp already and a roll carries it; this is
/// the belt for a `Snapshot` that outlives it in a segment that does not. [`CHAIN_MEMBERS_VERSION`] comes first, which
/// no record but the `Snapshot` gates: an engine holding a modify chain's fresh-mint member, a live one or one of
/// `awaiting` (the books of accounts waiting for their venue, `Snapshot.awaiting_engines`, which a late join restores
/// with their rows). Then [`CLOSES_TAKEN_VERSION`], for a `Snapshot` holding a flatten's take (`takes`).
/// Then [`CHASE_STOP_VERSION`],
/// for a `Snapshot` holding a chaser that stopped (`chase_stopped`). Then [`TYPED_PARAM_VERSION`], for a
/// `Snapshot` whose law's saved document holds an error param of its kinds (encoded on the write thread, so the
/// encoder's mark is not read for it). Then [`LAW_ROW_VERSION`], for a
/// `Snapshot` holding an emulated parent's or a rebalance's law state that is not `null` (written as its row). It
/// covers what [`LIST_VERSION`] and [`LAW_END_VERSION`] stamped a `Snapshot` for before it: an iceberg's typed stop and
/// an error with a list inside one are parts of a law state, which stamps 44 whatever it holds. Then
/// [`STAND_IN_VERSION`], which no record but the `Snapshot` gates: an engine that is a stand-in. Then
/// [`REBALANCE_ID_VERSION`], for a
/// `Snapshot` whose rebalance book names a rebalance's id or a child's, then [`REBALANCE_VERSION`], for one holding a
/// rebalance's book (`Snapshot.rebalances`); then [`FILL_WINDOW_VERSION`], which no record but the `Snapshot` gates: an
/// engine whose fill ledger states a floor (it left an id out).
pub(crate) fn snap_version_needed(
    (engines, awaiting): (&[vike_execution::EngineSnapshot], &[vike_execution::EngineSnapshot]),
    contingencies: &[crate::JournalSnapshotContingency],
    (held, modifies): (&[crate::OrderHeldRelease], &[crate::JournalSnapshotOrderModify]),
    (emulated, rebalances, takes): (
        &[crate::JournalSnapshotOrderEmulation],
        &[crate::JournalSnapshotRebalance],
        &[crate::JournalOrderTakeClose],
    ),
) -> u32 {
    // every request a `Snapshot` carries: a held order's and a modify's replacement
    let mut requests = held.iter().map(|h| &h.request).chain(modifies.iter().map(|m| &m.request));
    let ids = |r: &crate::JournalSnapshotRebalance| {
        r.id.is_some() || r.children.iter().any(|c| c.id.is_some())
    };
    if engines.iter().chain(awaiting).any(|e| !e.chain_members.is_empty()) {
        CHAIN_MEMBERS_VERSION
    } else if !takes.is_empty() {
        CLOSES_TAKEN_VERSION
    } else if emulated.iter().any(chase_stopped) {
        CHASE_STOP_VERSION
    } else if emulated.iter().any(|e| law_holds_a_typed_param(&e.law))
        || rebalances.iter().any(|r| law_holds_a_typed_param(&r.law))
    {
        TYPED_PARAM_VERSION
    } else if emulated.iter().any(|e| !e.law.is_null())
        || rebalances.iter().any(|r| !r.law.is_null())
    {
        LAW_ROW_VERSION
    } else if engines.iter().any(|e| e.stand_in) {
        STAND_IN_VERSION
    } else if rebalances.iter().any(ids) || emulated.iter().any(|e| e.child_id.is_some()) {
        REBALANCE_ID_VERSION
    } else if !rebalances.is_empty() {
        REBALANCE_VERSION
    } else if engines.iter().any(|e| e.fill_floor_ms.is_some()) {
        FILL_WINDOW_VERSION
    } else if !emulated.is_empty() {
        EMULATED_VERSION
    } else if requests.any(|r| release_version_needed(r) == RELEASE_VENUE_VERSION) {
        RELEASE_VENUE_VERSION
    } else if contingencies
        .iter()
        .any(|c| c.contingency_type == Some(vike_model::ContingencyType::Ouo))
    {
        ORDER_LIST_VERSION
    } else if engines.iter().any(|e| e.account.fx.is_some()) {
        QUOTE_CURRENCY_VERSION
    } else {
        BASE_VERSION
    }
}

/// Gate an on-disk segment's stamped version against what this build understands.
///
/// ACCEPTS `MIN_READABLE_VERSION..=VERSION`. REJECTS anything older (a shape this build can no
/// longer parse) and anything NEWER (a forward version written by a later build, whose frames may
/// carry variants that do not exist here — a hard `InvalidData`, never a best-effort parse).
///
/// ⚠ Its words are a contract: `deploy/docker/vikectl`'s pre-flight greps `journal format version mismatch: got N,
/// this build reads F..=V` and moves a journal aside only when `F` is above the journal's stamp.
pub(crate) fn check_version(version: u32) -> io::Result<()> {
    check_range(version, MIN_READABLE_VERSION)
}

/// [`check_version`] for a reader that only READS: [`MIN_READ_ONLY_VERSION`]`..=`[`VERSION`], the JSON journals a
/// format step moved aside included.
pub(crate) fn check_read_only_version(version: u32) -> io::Result<()> {
    check_range(version, MIN_READ_ONLY_VERSION)
}

pub(crate) fn check_range(version: u32, floor: u32) -> io::Result<()> {
    check_between(version, floor, VERSION)
}

/// [`check_range`] of a build whose newest format is `newest`: what a build before a step answers a segment stamped
/// with it (`format_tests`' v42 reader of a v43 segment).
fn check_between(version: u32, floor: u32, newest: u32) -> io::Result<()> {
    if (floor..=newest).contains(&version) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "journal format version mismatch: got {version}, this build reads {floor}..={newest}"
        ),
    ))
}

#[path = "format_tests.rs"]
#[cfg(test)]
mod format_tests;
