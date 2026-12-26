//! **The labels a core-made order client id carries, and the mint that renders them** (decision 0270).
//!
//! The role is three files: this page (its contract and the mint rows' types, which the core's state holds),
//! `crates/vike-core/src/runtime/hot/order_client_id_labels.rs` (one plain order's mint, per order of a usual run)
//! and `crates/vike-core/src/runtime/cold/order_client_id_labels.rs` (the intent read, a combo's or a long list's
//! plain id, a group's stem and legs, a session row's first read).
//!
//! - **Source and strategy come from the OWNER**: `S` and the mount's `Mount::order_client_id_code` on
//!   `EngineRoute::Mount` (a strategy's submits, groups and budget-latch flatten) and for a strategy's
//!   conditional fire, which lowers on its arm's engine (`CoreHot::order_client_id_owner`); `E` and `0000` for
//!   everything else (an operator's order that reached the core with no id, an operator's fired core-held
//!   stop, a margin call, a flatten leg).
//! - **The intent comes from the routed engine's FOLDED state** (`OrderClientIdIntent::of`): the symbol's
//!   `default_margin_mode_of` (`Cash` is spot) and its net `Both` position before the order. A replay core
//!   that folded the same state labels the same order alike.
//! - **The render is the engine's plan** (`CoreHot::order_client_id_plans`, chosen once per engine): one index and
//!   a straight append, no venue read and no table (the HFT rule). A v1 session renders no label at all,
//!   so it mints today's exact bytes.
//!
//! Per ORDER, never per message: every caller is a command arm in `apply/`.
//!
//! **Every core mint is AFTER routing, through the routed engine's plan, with labels from `crates/vike-core/src/runtime/order_client_id_labels.rs`**
//! (decision 0270; the list above says where the source, strategy and intent labels come from; `CoreHot::order_client_id_owner` is set
//! around a strategy's conditional fire by `release_fired`): `mint_order_client_id` / `mint_stem` mint through `CoreHot::order_client_id_plans` (a v2 mint is the order's
//! KEY alone, its id empty; every reader renders the text from the key, `CoreOrders::name`)
//! (one stem per bracket and list, plain ids for a list past 35 legs of one role and a combo, `mint_plain`; a sender's stem checked by `stem_in_use` under every intent). A cancel-then-new replacement takes `…R<n>` through the same mint
//! (`CoreCold::order_client_id_successor`). An explicit id is asked `crates/vike-core/src/runtime/refusals/unroutable.rs`'s `refuse_explicit_order_client_id` (held
//! answered, the late-retry memory `recent_order_client_ids`, every core-held store: `core_holds_key`) by the single submit and each batch leg,
//! and `order_key_in_use` asks the registry in any status, the memory and the same stores for lists, combos, bracket stems and the successor. A v1 session renders no label: today's bytes. Per order,
//! never per message. ⚠ The replay core holds no live mount, so on a v2 journal the refold lowers a `StrategySubmit`, `OrderEmulationFire` or `MarginCallLiquidate` as its MOUNT's
//! (`crates/vike-core/src/replay/refold.rs`'s `replay_tail`: an `OrderOn` under the mount's id) and its strategy ids carry the owner as live (the order client id v2 boot row). Suite: `runtime/tests/order_client_id_labels.rs`.

use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdShape, OrderClientIdSource, OrderClientIdStrategyCode,
};

/// **The keyed mint's session rows** ([`CoreThread::mint_row`]): one per (engine, source, strategy) the core minted for.
#[derive(Default)]
pub(crate) struct MintRows(pub(super) Vec<MintRow>);

/// One entry of [`MintRows`]: valid while the engine's plan and the generator's session it was read under are still the
/// ones minting (a test that rewrites a plan or swaps the session reads it again; a debug mint checks its key).
#[derive(Clone, Copy)]
pub(super) struct MintRow {
    pub(super) engine: usize,
    pub(super) src: OrderClientIdSource,
    pub(super) strat: OrderClientIdStrategyCode,
    /// The address of the generator's session text: a new session is a new text.
    pub(super) session: usize,
    pub(super) plan: (OrderClientIdShape, OrderClientIdAccountCode),
    pub(super) row: Option<u32>,
}
