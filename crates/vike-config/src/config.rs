//! [`Config`] — DEPLOYMENT settings: where things live on this box. Rows, plus a CLI layer.
//!
//! The distinguishing question is "would a second machine running the same strategy need a
//! different value?". Store roots, log directories and listen addresses all answer yes: each box
//! writes its own `config.*` rows into its own settings database, and an operator may override a
//! path or a port with a flag for one run. None of them is a risk decision.
//!
//! Contrast [`crate::Preferences`], whose values would be the SAME on the second machine (they
//! express taste), and [`crate::Policy`], which stops at the database layer on purpose.
//!
//! No key here is read from the process environment
//! (`docs/decisions/0111-no-setting-lives-in-the-environment-or-a-toml-file.md`): each field's doc
//! names the variable it replaced, and [`crate::REMOVED_ENV`] refuses that variable at startup. The
//! one exception is a BOOTSTRAP read outside this crate: the logger reads `VIKE_LOG_DIR` itself,
//! ahead of [`Config::log_dir`], because a log directory has to work when the database is absent.
//!
//! `VIKE_HIST_STORE` had FIVE rows in `vike_config::settings::SETTINGS` — vike-app, vike-backtest,
//! vike-backfill, vike-datahub and vike-studio each read it with a *different* fallback chain. One
//! field with one default is the fix; the divergent fallbacks became the callers' business.

use serde::Serialize;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;
use crate::layers::{CliOverride, CliOverrides};
use crate::refusals::RefusalConfig;

mod apply;
mod patch;

pub use patch::ConfigPatch;

/// The `vike-datahub` default listen address.
pub const DEFAULT_DATAHUB_ADDRESS: &str = "127.0.0.1:7878";

/// [`DEFAULT_DATAHUB_ADDRESS`]'s port, for a side that takes a port rather than an address (a tunnel's
/// forward). `config_tests.rs`'s `each_hub_port_is_its_default_addresss_port` holds the two equal.
pub const DEFAULT_DATAHUB_PORT: u16 = 7878;

/// The `vike-tradehub` default listen address: where the trading node binds when nothing names another, and
/// where a client on its box dials it then. It is the port of the order-signing daemon, so no other default
/// may equal it (`config_tests.rs`'s `each_hub_port_is_its_default_addresss_port`).
pub const DEFAULT_TRADEHUB_ADDRESS: &str = "127.0.0.1:7879";

/// [`DEFAULT_TRADEHUB_ADDRESS`]'s port, for a side that takes a port rather than an address (a tunnel's
/// forward, an invitation's registration); held equal to the address's by the same test.
pub const DEFAULT_TRADEHUB_PORT: u16 = 7879;

/// `node/tunnel.json` under the settings STATE directory: the ssh forward `vike-trader backend connect`
/// raised beside the [`Config::node_addr`] row it writes (the host and the port, never a key), which
/// `backend disconnect` closes and the desktop raises again at its start when nothing answers at the
/// forward's mouth (decision 0288). One name for the CLI that writes it and the desktop that reads it.
pub const TUNNEL_RECORD: &str = "node/tunnel.json";

/// `node/cloud_tunnel.json` under the settings STATE directory: the cloud tunnel a cloud connect started
/// (`vike-trader connect https://…` or the desktop's Server line; the research-cloud plan's row 11.3), the door it
/// carries to and when. The tunnel exits once the file is gone or names another door, so `vike-trader backend disconnect` stops it by removing the file. Not the ssh tunnel's
/// record ([`TUNNEL_RECORD`]), which the desktop reads to raise ssh again.
pub const CLOUD_TUNNEL_RECORD: &str = "node/cloud_tunnel.json";

// ⚠ `MAX_PAPER_SLIPPAGE` and `paper_slippage_table` (the reading of the `config.paper_slippage_table` row) stood
// here and are GONE with the `config.paper_slippage*` rows (decision 0327): a paper book's slippage is what its
// strategy states, read by the backtest's grammar (`vike_fills::costs`).

/// [`Config::preflight_disk_warn_mib`]'s default, in MiB (5 GiB): the ONE spelling of the floor. The
/// reader's byte constant (`vike_tradehub_core::preflight::DEFAULT_DISK_WARN_BYTES`) is derived from
/// it. [`Config::apply`] needs it: a row that moves one floor is judged against the OTHER at its
/// default.
pub const DEFAULT_PREFLIGHT_DISK_WARN_MIB: u32 = 5_120;

/// [`Config::preflight_disk_fail_mib`]'s default, in MiB (1 GiB); the reader's byte constant
/// (`vike_tradehub_core::preflight::DEFAULT_DISK_FAIL_BYTES`) is derived from it, as the WARN one is.
pub const DEFAULT_PREFLIGHT_DISK_FAIL_MIB: u32 = 1_024;

/// The ceiling of both preflight disk floors, in MiB (10 TiB): a larger figure is a unit slip
/// (bytes written where MiB are read), not a disk.
pub const MAX_PREFLIGHT_DISK_MIB: u32 = 10_485_760;

/// [`Config::journal_size_alert_mib`]'s default, in MiB (2 GiB): the size the the CI box journal reached when a deploy's
/// boot probe hung on it (2.1 GB, 2026-11-24), so the alert comes before that.
pub const DEFAULT_JOURNAL_SIZE_ALERT_MIB: u32 = 2_048;

/// [`Config::journal_growth_alert_mib_per_hour`]'s default, in MiB an hour: four 64 MiB segments an hour, under the
/// ~400 MiB an hour of the the CI box flood (832k denied submits, 2026-11-24) and far over a quiet node's.
pub const DEFAULT_JOURNAL_GROWTH_ALERT_MIB_PER_HOUR: u32 = 256;

/// The range of both journal alert rows, in MiB (an hour, for the growth row): at least 1, and at most the disk
/// floors' ceiling (a larger figure is a unit slip, bytes written where MiB are read).
pub const JOURNAL_ALERT_MIB: RangeInclusive<u32> = 1..=MAX_PREFLIGHT_DISK_MIB;

/// [`Config::inflight_confirm_ms`]'s floor when it is on: the core re-queries each stuck order at
/// this cadence, one venue round trip per stuck order (two on bybit), so a sub-second cadence is a
/// request storm aimed at a venue that is already slow to answer.
pub const MIN_INFLIGHT_CONFIRM_MS: u32 = 1_000;

/// [`Config::inflight_confirm_ms`]'s ceiling, one minute: the fast rung acts only on orders younger
/// than the effective `submit_ack_timeout` (30 s at the daemon's default, the run profile's to
/// change), so a cadence past a minute is slower than any timeout worth running. A value at or above
/// the effective timeout is still ACCEPTED — the timeout is not this crate's to see — and the daemon
/// warns about it at startup.
pub const MAX_INFLIGHT_CONFIRM_MS: u32 = 60_000;

/// [`Config::bar_moment_timeout_ms`]'s floor: bars of one instant come over one lane milliseconds apart, and a
/// timeout shorter than this would call bars late that are only a heartbeat behind.
pub const MIN_BAR_MOMENT_TIMEOUT_MS: u32 = 100;

/// [`Config::bar_moment_timeout_ms`]'s ceiling, one minute: a decision later than that is a whole bar late on the
/// shortest bar a mount trades in practice.
pub const MAX_BAR_MOMENT_TIMEOUT_MS: u32 = 60_000;

/// [`Config::strategy_state_save_ms`]'s floor when it is on: every save is an atomic, fsynced file
/// write per stateful mount, run by the core thread at a drain-loop boundary, so a faster cadence
/// spends the single writer's time on disk waits.
pub const MIN_STRATEGY_STATE_SAVE_MS: u32 = 1_000;

/// [`Config::strategy_state_save_ms`]'s ceiling, one hour: past it a crash loses more than a
/// session usually runs between restarts, and the save at a clean shutdown already covers that.
pub const MAX_STRATEGY_STATE_SAVE_MS: u32 = 3_600_000;

// -- The data plane's per-box tuning rows (`vike-datahub`). The recorder ranges below are RESTATED
//    here, because this crate cannot name the higher-layer constant each protects, and each is held
//    to that constant by a pin test in the crate that owns it (the `MAX_NODE_ACK_WAIT_MS` shape): a
//    number that moves on one side reddens the other. The two `DATAHUB_*` floors that are a
//    `vike-datahub` number are stated ONCE, here, and that crate builds its constant from them. A
//    row outside its range is REFUSED, at the write and at the load, and never clamped.

/// [`Config::datahub_catalog_ttl_secs`]'s range, in seconds. The floor is the venue-catalog lane's
/// shortest memo (`crates/vike-datahub/src/catalog.rs`'s `CATALOG_TTL_FLOOR` is built from it, and a
/// `const` assertion there holds it at or above four minutes per fetch the per-venue burst admits);
/// the ceiling is one week.
pub const DATAHUB_CATALOG_TTL_SECS: RangeInclusive<u32> = 480..=604_800;

/// [`Config::recorder_silent_secs`]'s range when it is not `0`, in seconds. The ceiling restates
/// the rate judgement's window (`crates/vike-recorder/src/liveness/slow.rs`'s `CADENCE_WINDOW_MS`,
/// 900 s), which is sized as three times the default threshold so the recency watchdog catches
/// anything it catches first.
pub const RECORDER_SILENT_SECS: RangeInclusive<u32> = 60..=900;

/// [`Config::recorder_tick_secs`]'s range, in seconds. The floor keeps the resolver off the venue
/// directory APIs (the flag already refuses `0`); what a long tick costs is on the field.
pub const RECORDER_TICK_SECS: RangeInclusive<u32> = 5..=300;

/// [`Config::recorder_flush_max_rows`]'s range, in rows.
pub const RECORDER_FLUSH_MAX_ROWS: RangeInclusive<u32> = 500..=50_000;

/// [`Config::recorder_flush_max_age_secs`]'s range, in seconds.
pub const RECORDER_FLUSH_MAX_AGE_SECS: RangeInclusive<u32> = 5..=300;

/// [`Config::recorder_bar_flush_max_age_secs`]'s range, in seconds: the tick rows' floor, and at most a
/// day (a buffer never straddles a UTC day anyway: the day change flushes it).
pub const RECORDER_BAR_FLUSH_MAX_AGE_SECS: RangeInclusive<u32> = 5..=86_400;

/// [`Config::recorder_bar_flush_max_age_secs`]'s default, in seconds: an hour, so a 1m series flushes about
/// sixty closes at once. The one place it is stated; the data daemon resolves an unset row to it.
pub const DEFAULT_RECORDER_BAR_FLUSH_MAX_AGE_SECS: u32 = 3_600;

/// [`Config::datahub_chain_cadence_secs`]'s range, in seconds. The floor is the options lane's
/// default REST poll, stated once here (`crates/vike-datahub/src/options/gateway.rs`'s
/// `POLL_INTERVAL` is built from it): a bucket narrower than a poll records every poll.
pub const DATAHUB_CHAIN_CADENCE_SECS: RangeInclusive<u32> = 12..=3600;

/// [`Config::datahub_options_poll_secs`]'s range, in seconds.
pub const DATAHUB_OPTIONS_POLL_SECS: RangeInclusive<u32> = 5..=300;

/// [`Config::datahub_options_focus_strikes`]'s default: strikes each side of spot the ticker feed
/// streams, per focus underlying. The one place it is stated: the lane's mount (`vike-datahub`'s
/// `datahub_cli/lanes.rs`) resolves an unset row to it. Its twin,
/// [`Config::datahub_options_focus_underlyings`], has NO default (owner, 2026-11-13: no hardcoded
/// symbols): unset names no underlying.
pub const DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES: u32 = 10;

/// The instruments one focus strike costs per underlying: `n` strikes below spot and `n` at or above,
/// a call and a put each (`vike_options::front_expiry_focus_instruments`), so `4 × n`.
pub const DATAHUB_OPTIONS_FOCUS_INSTRUMENTS_PER_STRIKE: u32 = 4;

/// The most instruments the ticker feed's focus set may name: the gatewayhub's per-feed cap
/// (`vike_gatewayhub_client::proto::GATEWAY_OPTIONS_MAX_INSTRUMENTS`), restated because this crate cannot
/// name it; `crates/vike-datahub/tests/chain_recording.rs`'s
/// `the_focus_rows_cap_is_the_gatewayhubs_and_the_defaults_fit_it` holds the two equal.
pub const DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS: u32 = 256;

/// The longest underlying name [`parse_options_focus_underlyings`] takes, in bytes: a venue's currency
/// code is a few letters, and the bound keeps a paragraph out of a focus set.
pub const DATAHUB_OPTIONS_FOCUS_NAME_MAX_BYTES: usize = 16;

/// **The `config.datahub_options_focus_underlyings` grammar**: a comma list of underlyings as the venue
/// spells them (`BTC,ETH`), each 1 to [`DATAHUB_OPTIONS_FOCUS_NAME_MAX_BYTES`] ASCII uppercase letters
/// or digits, spaces around a comma ignored, at least one and none twice. The loader refuses a row
/// this rejects, and the options lane's mount reads the row through this same function, so the two
/// can never read one row two ways. An underlying the venue does not list is not refused here (the
/// listing changes; the lane skips it).
pub fn parse_options_focus_underlyings(text: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    for raw in text.split(',') {
        let name = raw.trim();
        if name.is_empty() {
            return Err(format!(
                "{text:?} holds an empty name: the value is a comma list of underlyings such as \
                 `BTC,ETH`"
            ));
        }
        if name.len() > DATAHUB_OPTIONS_FOCUS_NAME_MAX_BYTES
            || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(format!(
                "{name:?} is not an underlying name: 1 to {DATAHUB_OPTIONS_FOCUS_NAME_MAX_BYTES} \
                 ASCII uppercase letters or digits, as the venue spells it (`BTC`)"
            ));
        }
        if names.iter().any(|n| n == name) {
            return Err(format!("{name} is named twice"));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// The longest coin or spec word one item of a `config.vikedata_hl_*` row takes, in bytes.
pub const VIKEDATA_ITEM_MAX_BYTES: usize = 24;

/// **The `config.vikedata_hl_*` grammar**: a comma list of items, each a Hyperliquid coin as the venue spells it
/// (`kBONK`, case kept: the vendor's bar route reads it case-sensitively), followed by `:SPEC` when `with_spec`
/// (`kBONK:1h`, `BTC:size/realized`) and by nothing otherwise (`MEME`). A coin is 1 to [`VIKEDATA_ITEM_MAX_BYTES`]
/// ASCII letters or digits, a spec as long of ASCII letters, digits, `/` and `-`; spaces around a comma are
/// ignored, and an item twice is refused. Only the SHAPE is judged here: whether a spec is a bar step or a ladder,
/// and whether a coin is listed, is the reader's (`vikedata_backfill`), which reads the row through this same
/// function, so the two can never read one row two ways. Answers `(coin, spec)`, the spec empty without one.
///
/// # Errors
/// The [`RefusalConfig`] naming the item and the rule it breaks.
pub fn parse_vikedata_items(
    text: &str,
    with_spec: bool,
) -> Result<Vec<(String, String)>, RefusalConfig> {
    let word = |w: &str, extra: &[u8]| {
        !w.is_empty()
            && w.len() <= VIKEDATA_ITEM_MAX_BYTES
            && w.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
    };
    let mut items: Vec<(String, String)> = Vec::new();
    for raw in text.split(',') {
        let item = raw.trim();
        let (coin, spec) = match (item.split_once(':'), with_spec) {
            (Some((coin, spec)), true) if word(spec, b"/-") => (coin, spec),
            (None, false) => (item, ""),
            _ if with_spec => {
                return Err(RefusalConfig::VikedataItemNotAPair { item: item.to_string() });
            }
            _ => return Err(RefusalConfig::VikedataItemNotACoin { item: item.to_string() }),
        };
        if !word(coin, b"") {
            let coin = coin.to_string();
            return Err(RefusalConfig::VikedataCoinRefused { coin, max: VIKEDATA_ITEM_MAX_BYTES });
        }
        if items.iter().any(|(c, s)| c == coin && s == spec) {
            return Err(RefusalConfig::VikedataItemTwice { item: item.to_string() });
        }
        items.push((coin.to_string(), spec.to_string()));
    }
    Ok(items)
}

/// [`Config::observer_frames_per_second`]'s ceiling: the trading daemon's publisher looks for a new snapshot about
/// every 15 ms, so a cap above this many frames a second caps nothing.
pub const MAX_OBSERVER_FRAMES_PER_SECOND: u32 = 60;

/// The shortest [`Config::node_idle_read_timeout_ms`] a row may name, in milliseconds.
///
/// ⚠ A RESTATEMENT, not a source. The bound is `vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT_MIN`
/// (the argument for the number is on that constant), which this crate cannot name — it depends on
/// `vike-model` and `vike-secrets` only — so the number is data here and each daemon that reads the
/// row holds the two equal:
/// `crates/vike-datahub/tests/default_build/auth_roundtrip/connection_timings.rs`'s
/// `the_idle_read_timeout_range_is_the_one_vike_config_restates` and
/// `crates/vike-backtesthub/tests/idle_read_timeout.rs`'s twin of it. The [`MAX_NODE_ACK_WAIT_MS`]
/// precedent.
pub const NODE_IDLE_READ_TIMEOUT_MIN_MS: u32 = 120_000;

/// The longest [`Config::node_idle_read_timeout_ms`] a row may name, in milliseconds. A restatement
/// of `vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT_MAX`, held equal the way
/// [`NODE_IDLE_READ_TIMEOUT_MIN_MS`] is.
pub const NODE_IDLE_READ_TIMEOUT_MAX_MS: u32 = 3_600_000;

/// The shortest [`Config::market_data_heartbeat_ms`] a row may name, in milliseconds. A restatement of the
/// floor the compile-time assert on `vike_datahub_client::market::MARKET_DATA_HEARTBEAT` states (a positive
/// period: zero would write continuously), held equal by
/// `crates/vike-datahub/tests/default_build/auth_roundtrip/connection_timings.rs`'s
/// `the_heartbeat_range_is_the_one_vike_config_restates`.
pub const MARKET_DATA_HEARTBEAT_MIN_MS: u32 = 1_000;

/// The longest [`Config::market_data_heartbeat_ms`] a row may name, in milliseconds: the same assert's ceiling,
/// above which a heartbeat is too rare to be a liveness signal. See [`MARKET_DATA_HEARTBEAT_MIN_MS`].
pub const MARKET_DATA_HEARTBEAT_MAX_MS: u32 = 60_000;

/// [`Config::accesshub_datahub_slots`] where the box wrote no row: the research cloud's door holds at most eight
/// connections to the datahub at once (the cloud plan's row 10.5), whatever its crowd.
pub const DEFAULT_ACCESSHUB_DATAHUB_SLOTS: u32 = 8;

/// The fewest [`Config::accesshub_datahub_slots`] a row may name: one. Zero would shut the door out of the datahub,
/// which not running the door does honestly.
pub const MIN_ACCESSHUB_DATAHUB_SLOTS: u32 = 1;

/// The most [`Config::accesshub_datahub_slots`] a row may name: 32, half the datahub's shared connection cap
/// (`vike_datahub::server::MAX_CONNECTIONS`, 64), so the cloud's crowd never takes the places the owner's desktop and
/// CLI hold. Restated (this crate cannot name the datahub) and held by a compile-time assert there.
pub const MAX_ACCESSHUB_DATAHUB_SLOTS: u32 = 32;

/// The backtesthub's default address — where `vike-backend backtesthub --addr` binds, and where a
/// client of the backtest verbs (`vike-trader research study` today) dials when nothing else answers.
///
/// ⚠ **7880, and the two digits are the whole point: 7879 is TAKEN, by the live order-signing
/// daemon.** [`Config::node_addr`]'s own doc names it ("the daemon binds `127.0.0.1:7879` on its
/// own box") — the process that signs orders. A compute
/// client defaulting there would open a connection to the TRADING socket and speak a protocol it
/// does not serve. The data server has 7878, the trading daemon 7879, so the backtesthub takes
/// 7880. §0 of `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` (ruling 7,
/// as corrected by the owner) is the authority.
///
/// ⚠ `crates/vike-config/src/settings/rows/config.rs`'s `VIKE_BACKTEST_ADDR` row and
/// `deploy/vike-backtesthub.service`'s `Environment=` line both RESTATE the number as text rather
/// than reading this constant, and a restated default that contradicts the constant is the
/// settings-registry failure the workspace already gates for elsewhere. The unit's line is the
/// sharper of the two — it is what a deployed box actually binds, and pointing the backtesthub
/// at 7879 on a box that also runs the trading node is the collision this constant exists to
/// avoid.
///
/// It is the LAST rung of the ladder, never the only one: `--addr <v>` →
/// [`Config::backtest_addr`] → this. On a deployed box the unit's `Environment=` line (the
/// daemon's own half of ruling 7) sets the address once and nobody types it again.
pub const DEFAULT_BACKTEST_ADDRESS: &str = "127.0.0.1:7880";

/// [`DEFAULT_BACKTEST_ADDRESS`]'s port, for a side that takes a port rather than an address (a tunnel's forward); held
/// equal to the address's by `config_tests.rs`'s `each_hub_port_is_its_default_addresss_port`.
pub const DEFAULT_BACKTEST_PORT: u16 = 7880;

/// The gatewayhub's default address — where `vike-gatewayhub` binds on this box, and where the
/// datahub (and, in a later wave, the tradehub) dials it when no row says otherwise.
///
/// ⚠ **7883, and it is the next free port, not a pattern.** 7878 is the data server, 7879 the
/// trading daemon, 7880 the backtesthub, 7881 the strategy-builder (`--port 7881` in its unit) and
/// 7882 is the address the docs use as a backtest-address EXAMPLE. A default equal to any of them
/// would aim a client at a process that does not serve this protocol (the 7879 mistake
/// [`DEFAULT_BACKTEST_ADDRESS`] records, one plane over). `config_tests.rs`'s
/// `the_gatewayhub_default_is_none_of_its_neighbours` pins the separation.
///
/// ⚠ **The daemon refuses a NON-LOOPBACK value outright**, with no opt-in flag and no key that
/// lifts it (`crates/vike-gatewayhub/src/gatewayhub_cli/boot.rs`'s `check_bind`): it holds every
/// venue connection and, in a later wave, the order path, and its handshake is plaintext. This
/// constant is the LAST rung of the ladder `config.gatewayhub_addr` → this, never the only one.
pub const DEFAULT_GATEWAYHUB_ADDRESS: &str = "127.0.0.1:7883";

/// The words [`Config::daemon_fence`] takes, one per row of `vike_boot`'s fence table (`FenceDaemon::word`, which a
/// test holds equal to this list).
pub const FENCEABLE_DAEMONS: [&str; 7] =
    ["tradehub", "gatewayhub", "datahub", "backtesthub", "telegram", "mcp", "accesshub"];

/// [`Config::gatewayhub_connect_wait_ms`]'s default, in milliseconds: how long a tradehub that starts
/// while the gatewayhub is down keeps asking before it stops its `demo`/`live` accounts with
/// `ArmingBlock::GatewayUnavailable` (decision 0164, owner ruling D7). A minute covers a gatewayhub
/// that is restarting beside it (`Restart=on-failure` with `RestartSec=5`) without holding a start
/// open for a daemon that is not coming; it is asked only when an account is active at a non-paper
/// tier, so a paper-only box never waits.
pub const DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS: u32 = 60_000;

/// [`Config::gatewayhub_connect_wait_ms`]'s floor, in milliseconds. One second is "ask once and
/// give up almost at once": below it the wait is not a wait, and zero would make the row mean two
/// things (no wait, and an unset default).
pub const GATEWAYHUB_CONNECT_WAIT_MIN_MS: u32 = 1_000;

/// [`Config::gatewayhub_connect_wait_ms`]'s ceiling: ten minutes. A start held open longer than that
/// is a hung start to every supervisor that watches one, and the late-arm restart (which brings a
/// tradehub back armed once the gatewayhub answers, whatever this row says) is the cure for a
/// gatewayhub that is further away than that.
pub const GATEWAYHUB_CONNECT_WAIT_MAX_MS: u32 = 600_000;

/// How long the tradehub's control door holds an OPENING order for the first price of a symbol whose quote
/// lane it just subscribed, in milliseconds. `vike-tradehub`'s `PRICE_WAIT` is built from this number, and
/// it lives here, below the door and below the client, because the client's default wait
/// ([`DEFAULT_NODE_ACK_WAIT_MS`]) is derived from it: a client that hangs up inside the hold never reads the
/// refusal the hold ends in (the v0.1.81 IG drill: a 2 s wait against this 4 s hold left no row, no audit
/// line and no answer). Not a setting: no row changes it.
pub const DOOR_PRICE_WAIT_MS: u32 = 4_000;

/// What [`DEFAULT_NODE_ACK_WAIT_MS`] carries over [`DOOR_PRICE_WAIT_MS`]: the tunnelled round trip, and the
/// facts look-up the door runs before it starts holding.
pub const ACK_WAIT_MARGIN_MS: u32 = 2_000;

/// [`Config::node_ack_wait_ms`]'s default, in milliseconds: how long `vike-trader`'s `trade` and `vike-mcp`
/// wait for the node's verdict on the command they just sent. It is [`DOOR_PRICE_WAIT_MS`] plus
/// [`ACK_WAIT_MARGIN_MS`] (6 s), so a refusal the door gives after holding an order for a price is read
/// instead of hung up on; it used to be 2 s, which ended inside that hold. A box with a row keeps its row.
pub const DEFAULT_NODE_ACK_WAIT_MS: u32 = DOOR_PRICE_WAIT_MS + ACK_WAIT_MARGIN_MS;

/// The loader's warning for a `config.node_ack_wait_ms` row SHORTER than the control door's price hold
/// ([`DOOR_PRICE_WAIT_MS`]); `ms` is the row's value. The row is legal down to [`MIN_NODE_ACK_WAIT_MS`] and stays
/// honoured, so this is a warning and never a refusal (a box that filed such a row before the door held orders
/// for a price must still boot), but a client that hangs up inside the hold prints "sent, but the node has not
/// answered" for an opening order on a new symbol that the door then refuses or places, and never reads the
/// refusal (the v0.1.81 IG drill). Pushed by `load.rs`'s `load_with_source` while the row is below the hold.
#[must_use]
pub fn node_ack_wait_below_hold_warning(ms: u32) -> String {
    format!(
        "config.node_ack_wait_ms = {ms} ms is shorter than the control door's {DOOR_PRICE_WAIT_MS} ms price \
         hold: `vike-trader trade` and `mcp` hang up inside it, print \"sent, but the node has not answered\" for \
         an opening order on a new symbol that the door then refuses or places, and never read its refusal. \
         The default is {DEFAULT_NODE_ACK_WAIT_MS} ms; `vike-trader config unset config.node_ack_wait_ms` \
         restores it"
    )
}

/// [`Config::node_ack_wait_ms`]'s floor. Below half a second a healthy tunnelled node answers
/// "outcome NOT known" for a command it accepted, and an operator who retries on that wording
/// sends the order twice.
pub const MIN_NODE_ACK_WAIT_MS: u32 = 500;

/// [`Config::node_ack_wait_ms`]'s ceiling, in milliseconds: the reply timeout the control client
/// enforces on its own (`vike_tradehub_client::liveness::CONTROL_REPLY_TIMEOUT`, which is 30 s).
/// A longer wait could never be answered, because the client declares the link dead first, and
/// `vike-mcp` serves one request at a time, so this is also the longest a write tool can hold
/// it.
///
/// ⚠ This crate cannot import that constant (it sits at a higher layer), so the number is restated
/// here and `crates/vike-trader/src/cmd/trade/tests/ack_wait.rs`'s
/// `the_ack_wait_ceiling_is_the_control_reply_timeout` holds the two equal.
pub const MAX_NODE_ACK_WAIT_MS: u32 = 30_000;

/// Deployment settings — paths and addresses for THIS machine.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Config {
    /// Root of the DataFusion/Parquet history + tick store. `None` = the caller's own fallback
    /// (today: five different ones — see the module doc).
    ///
    /// Was `VIKE_HIST_STORE`.
    pub store_root: Option<PathBuf>,

    /// Directory for the JSON daily-rolling log file. `None` = `<exe_dir>/logs`, `vike-log`'s
    /// own fallback.
    ///
    /// Was `VIKE_LOG_DIR`.
    pub log_dir: Option<PathBuf>,

    /// Directory for the live core's mmap write-ahead command journal — its ONLY source and its
    /// switch: set = journaling on, in this directory; absent = off. A run profile cannot name
    /// another (decision 0111, amended 2026-10-11). Only `vike-tradehub` reads it: it writes the
    /// journal and its execution stream reads it back; the datahub reads no journal (decision 0295).
    ///
    /// Was `VIKE_JOURNAL_DIR`.
    pub journal_dir: Option<PathBuf>,

    // ⚠ `state_dir` (the desktop's strategy-state SIDECAR directory) is DELETED, and
    // `VIKE_STATE_DIR` is a `crate::REMOVED_ENV` tombstone that refuses startup. ⚠ It is NOT the
    // state ROOT (`<settings>/state`) that vike-tradehub, vike-app-core and vike-studio resolve —
    // see `vike_paths::state_path`, which records the collision.
    /// CLIENT-side DIAL address of a `vike-datahub` data server (`host:port`). **Set → vike-desktop's
    /// Studio takes its history from that server over RPC** (a DataFusion-free
    /// `HistoryStoreDatahub`; the Studio's run Backend also defaults to Remote at the same address);
    /// **unset — the default — → the Studio opens the LOCAL store** at `config.store_root`'s
    /// resolution. Presence IS the branch, which is why this field has no always-set default.
    ///
    /// ⚠ Deliberately DISTINCT from [`Config::tradehub_addr`]: that one is the DAEMON'S BIND
    /// address (where `vike-tradehub` LISTENS on this machine); this one is where a CLIENT
    /// DIALS a datahub server, usually on another machine. The `vike-datahub` server's own listen
    /// address is [`Config::datahub_bind_addr`], defaulting to [`DEFAULT_DATAHUB_ADDRESS`].
    ///
    /// Was `VIKE_DATAHUB_ADDR` on a client.
    pub datahub_addr: Option<String>,

    /// The backtesthub's address (`host:port`) — where `vike-backend backtesthub --addr` BINDS on
    /// this box, and where a client DIALS it. `None` = [`DEFAULT_BACKTEST_ADDRESS`].
    ///
    /// ⚠ **No list of CLIENTS here**: a list of callers in a setting's doc is a second roster, and
    /// rots. The answer a reader needs is a COMMAND rather than a list, and
    /// `crates/vike-trader/src/cmd/backtest.rs` carries the one this repository actually RUNS —
    /// `crates/vike-ops/tests/docs/unrun_command_gate.rs` has a row for it. Read it there.
    ///
    /// ⚠ **ONE key for both sides, unlike the datahub/tradehub pair above, and that is the ruling's
    /// own choice**: *"The same key is what the CLIENT resolves, exactly as `config.tradehub_addr`
    /// is read by both the daemon that binds and the `vike-trader trade` that connects — so moving the
    /// backtest verbs off `VIKE_DATAHUB_ADDR` is one key added, not a second convention."* The cost
    /// it accepts is the one [`Config::node_addr`] argues about its own sibling: behind a tunnel the
    /// daemon's bind and the client's dial are different facts that happen to agree (the client
    /// sends the address through its [`Config::hub_proxy`] port, to be dialled on the server), and a
    /// deployment where they do not needs the client's box to set this key to the address the
    /// server names its backtesthub by. Nothing tunnels between a backtesthub and the store beside
    /// it, which is why that cost is affordable here and is not on the tradehub plane.
    ///
    /// The client ladder is `--addr <v>` → this key → [`DEFAULT_BACKTEST_ADDRESS`], and
    /// `crates/vike-client/src/resolved.rs`'s `backtesthub_dial_address` is the one place it is folded.
    /// ⚠ `crates/vike-trader/src/cmd/research/study.rs` and the `mcp` server's compute tools are CALLERS of
    /// it: every verb that dials this daemon does so on this key, so a second copy of the fold
    /// could disagree about a blank rung and aim one of them at `7878` or `7879`.
    ///
    /// ⚠ Rulings 7 and 16 are the two halves of one wire — the daemon that binds and the client
    /// that dials — and each half once added this field on its own branch with no textual
    /// conflict. Two of the duplicates are silent — `setting_keys` would print this key twice in
    /// `vike-trader config show`, and `consumer_of` is a `find`, so a second `CONSUMPTION` row is
    /// unreachable. Only the merge can see them.
    ///
    /// Ruling 7 of `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`; the
    /// client half is ruling 16.
    ///
    /// Was `VIKE_BACKTEST_ADDR`.
    pub backtest_addr: Option<String>,

    /// Address the headless `vike-tradehub` control surface listens on — the DAEMON'S BIND
    /// address, deliberately distinct from [`Config::datahub_addr`], which is a CLIENT'S dial
    /// address. `None` = no control server, which is also the safe default — that surface is
    /// opt-in.
    ///
    /// Was `VIKE_TRADEHUB_ADDR`.
    pub tradehub_addr: Option<String>,

    /// The datahub dial address the `vike-tradehub` daemon ADVERTISES to its clients
    /// (split-plane REQ-2): set → every `Welcome.features` the daemon's node server sends
    /// carries `datahub=<this value>`, and a connected client that has no explicit
    /// `datahub_addr` of its own adopts it — one configured address (the daemon's) reaches both
    /// planes. `None` — the default — advertises nothing, byte-identical to the pre-REQ-2
    /// Welcome. Advertisement, NEVER proxying: history/backtest traffic still dials the datahub
    /// directly; nothing routes through the process holding live orders.
    ///
    /// ⚠ THREE addresses, three jobs — this is the third:
    /// - [`Config::tradehub_addr`]: where the DAEMON LISTENS (its bind address, on the daemon's
    ///   box).
    /// - [`Config::datahub_addr`]: where THIS machine's CLIENT DIALS a datahub — an explicit
    ///   client-side setting that always WINS over any advertisement.
    /// - `datahub_advertise_addr` (this key, read on the DAEMON's box): where the daemon TELLS
    ///   clients to dial the datahub it fronts. It must be an address valid FROM THE CLIENT'S
    ///   side of the wire — for the tunnel-only posture both servers ship with, that is the
    ///   datahub as the SERVER names it (`localhost:7878`), which a client sends through its
    ///   [`Config::hub_proxy`] port to be dialled on the server (decision 0342), not the daemon's
    ///   private interface.
    ///
    /// Never read by the datahub server itself (its listen address is
    /// [`Config::datahub_bind_addr`]); consumed by `vike-tradehub`'s `start_observe_server`.
    ///
    /// Was `VIKE_DATAHUB_ADVERTISE_ADDR`.
    pub datahub_advertise_addr: Option<String>,

    /// **The BARRIER an operator DECLARES before the node will administer accounts** — the
    /// credential-carrying wire verbs of
    /// `docs/decisions/0065-accounts-are-managed-and-the-barrier-is-declared.md`.
    ///
    /// THREE values, not a boolean, and the split is the whole design:
    ///
    /// | value | what the operator asserts | what the daemon does |
    /// |---|---|---|
    /// | unset / `off` | nothing | the account capability is NOT built and no `account-verbs` feature is advertised. Byte-identical to a binary without the verb |
    /// | `loopback` | *this listener is on loopback and reached through a tunnel* | **CHECKS it** against `vike_hub_protocol::bind::bind_exposure`; a wide bind REFUSES the capability at boot, naming this key and the address |
    /// | `contained` | *the barrier is outside this process* — a `127.0.0.1`-published container port, a private interface | arms regardless of the bind, does NOT verify it, and logs exactly what has been asserted |
    ///
    /// ⚠ **Why it is a DECLARATION rather than something the process works out.** That wire is
    /// PLAINTEXT and authenticates the CONNECTION rather than each frame, so confidentiality comes
    /// entirely from REACHABILITY — and 0065 §3b measures three independent reasons the process
    /// cannot decide that for itself: the server is handed an ALREADY-BOUND listener and never
    /// calls `local_addr`; a bridge-network container must bind wide (Docker publishes to its
    /// `eth0`; its operator passes `--allow-public-bind`), so a bind-keyed rule would
    /// refuse every such install; and the per-frame PEER answers backwards inside a
    /// container correctly published to `127.0.0.1`. `docs/decisions/0026` forbids the inference
    /// cure outright. So the sound predicate is an operator DECLARATION — the same shape
    /// `flags.tradehub_allow_public_bind` already is, under its own rule that *an address cannot
    /// be its own consent, because typing the address is the mistake*. That rule cuts both ways:
    /// an address cannot be its own refusal either.
    ///
    /// ⚠ **A CONFIG key rather than a flag, and 0065 §3c says `flags.toml`.** `Flags` is a
    /// BOOLEAN plane by construction — `FLAG_META` and `FlagsPatch` both are — and a
    /// boolean here would collapse the two assertions into one word and make the CHECKABLE case
    /// uncheckable, which is precisely what that record refuses. The disposition is unchanged in
    /// every other respect: it is read at BOOT, so a change is restart-required, and the armed
    /// capability still admits only a device whose role is `admin` on the access list (decision
    /// 0288), a grant no settings write can make.
    ///
    /// ⚠ **An UNRECOGNISED value is OFF**, not an error: a typo'd `loopbak` must never arm a
    /// credential surface. The daemon logs the value it did not recognise, so an operator who
    /// typed one is told rather than left believing the barrier is up.
    pub tradehub_account_admin: Option<String>,

    /// **WHICH BOX the `vike-tradehub` daemon tells its clients it is running on** — the OVERRIDE
    /// half of the daemon's self-report, and the half an operator only needs when the kernel's
    /// answer is wrong.
    ///
    /// `None` — the default — is NOT "advertise nothing": the daemon discovers its own source
    /// address from the routing table and reports that
    /// (`crates/vike-tradehub/src/self_address.rs`). **An operator configures nothing to see a real
    /// address**; this key exists for the cases the route lookup cannot answer, and it WINS
    /// outright when set:
    ///
    /// - **behind NAT** — the lookup returns the box's PRIVATE address, because the kernel does not
    ///   know the public one in front of it and asking a third party is refused. Set this to the
    ///   public face.
    /// - **a box whose useful name is not the routed interface** — a management VLAN, a second
    ///   provider, the address a tunnel is keyed on.
    /// - **a loopback-only container**, where the lookup has no route to name a source from and the
    ///   daemon would otherwise report nothing.
    ///
    /// ⚠ **This is an ADVERTISEMENT OF IDENTITY, not a dial address, and it is the one thing that
    /// separates it from [`Config::datahub_advertise_addr`] above.** A daemon that binds loopback is
    /// reachable only through a tunnel, so the address it reports for itself names the BOX and is
    /// not something a client can connect to — every surface renders it as the daemon's claim about
    /// where it is running. It changes no routing, opens no socket and is read by no client as a
    /// destination.
    ///
    /// Validated as `host:port` like its four siblings, so the value reads the same way as every
    /// other address in this file (`203.0.113.7:7879`, `[2001:db8::1]:7879`).
    ///
    /// Read on the DAEMON's box, by `vike-tradehub`'s startup, into the identity block every
    /// published frame carries.
    pub tradehub_advertise_addr: Option<String>,

    /// CLIENT-side DIAL address of a running `vike-tradehub` node — where THIS box's
    /// `vike-trader backend status` looks for its node, and the rung under `--node` that `trade`,
    /// `report` and `vike-mcp` dial when no flag names one
    /// (`crates/vike-client/src/resolved.rs`'s `node_dial_address`).
    ///
    /// ⚠ **FIVE addresses, five jobs, and this is the fourth of them.** Three are argued on
    /// [`Config::datahub_advertise_addr`]; the whole set, in the one order that makes them
    /// distinguishable — WHO holds the value, and whether they LISTEN on it or DIAL it:
    /// - [`Config::tradehub_addr`] — the DAEMON's box, LISTEN. Where `vike-tradehub` binds.
    /// - [`Config::datahub_addr`] — a CLIENT's box, DIAL. Where this machine reaches a datahub.
    /// - [`Config::datahub_advertise_addr`] — the DAEMON's box, DIAL-FOR-SOMEBODY-ELSE. What the
    ///   node tells its clients to use for the datahub it fronts.
    /// - `node_addr` (this key) — a CLIENT's box, DIAL. Where this machine reaches a tradehub.
    /// - [`Config::backtest_addr`] — BOTH boxes, and the only one of the five that is read from
    ///   each end: the backtesthub binds it and a compute client dials it.
    ///
    /// So it is [`Config::datahub_addr`]'s exact twin one plane over, and it is deliberately NOT
    /// named `tradehub_addr` — that spelling is taken by the daemon's BIND, and the two are set on
    /// different machines to different values whenever a tunnel is in front (the daemon binds
    /// `127.0.0.1:7879` on its own box; through the tunnel the client dials `localhost:7879`, the
    /// node as the SERVER names it, sent through its [`Config::hub_proxy`] port and dialled on the
    /// server, so the same port number names a socket on the other machine). It is named for the
    /// FLAG naming the same address, `--node`, because that is the one thing a reader can check
    /// without knowing which box they are on.
    ///
    /// Written by `vike-trader backend connect`: through a tunnel it files the node as the server
    /// names it, beside the tunnel's one local port in [`Config::hub_proxy`]
    /// (`crates/vike-client/src/attach.rs`'s `Attached::dial_rows`); a direct dial files the host's
    /// own address.
    pub node_addr: Option<String>,

    /// How long `vike-trader`'s `trade` (the REPL and every one-shot write verb) and `vike-mcp`'s write tools
    /// wait for the node's verdict on the command they just sent, in milliseconds, from
    /// [`MIN_NODE_ACK_WAIT_MS`] to [`MAX_NODE_ACK_WAIT_MS`]. Defaults to
    /// [`DEFAULT_NODE_ACK_WAIT_MS`], which outlasts the control door's price hold ([`DOOR_PRICE_WAIT_MS`]).
    /// A row below that hold hangs up inside it and reads "not known" for an order the door then refuses.
    ///
    /// A CLIENT's value, read on the box that runs `vike-trader` and never by the daemon (like
    /// [`Config::node_addr`], whose pair it is). ⚠ **It only changes WHEN the client gives up
    /// waiting.** A command sent is sent: when the wait runs out the client says the outcome is NOT
    /// known and points at `node_snapshot` / `trade order ls`, and the command may still execute.
    /// Nothing about this row cancels, retries or re-sends an order, so a shorter wait can only
    /// make the wording "not known" appear sooner. A longer one holds a REPL prompt, a one-shot
    /// verb or (for `mcp`, which serves one request at a time) the whole server for that long when
    /// a node goes quiet, which is why the ceiling is the control client's own reply timeout.
    ///
    /// A value outside the range is REFUSED at the write and at the load; nothing clamps it.
    pub node_ack_wait_ms: u32,

    /// The local SOCKS5 port of this box's tunnel (`127.0.0.1:<port>`), the ONE port a PC reaches a server's hubs
    /// through (`docs/decisions/0342-a-pc-reaches-a-servers-hubs-through-one-local-port-socks5-through-the-tunnel.md`).
    /// Set, every hub this box dials ([`Config::node_addr`], [`Config::datahub_addr`], [`Config::backtest_addr`],
    /// and a `--node` / `--addr` flag alike) is reached THROUGH it, each address then the hub as the FAR end names
    /// it (`localhost:7879`). `None` — the default — dials each address directly, exactly as before the row.
    ///
    /// A CLIENT's value like [`Config::node_addr`], read on the box that dials and never by a daemon; the pairing
    /// of a hub's address with it is `crates/vike-client/src/resolved.rs`'s `hub_dial`. An IP and a port, never a
    /// name: the proxy is dialled by number, and a value that is not one is REFUSED at the write and at the load.
    pub hub_proxy: Option<std::net::SocketAddr>,

    /// This deployment's ORIGIN TAG — 1..=4 alphanumerics, stamped into the order client id of
    /// every order this instance places so a SECOND instance trading the same venue account is
    /// recognisable on reconcile instead of anonymous.
    ///
    /// It is a `config` key rather than a `policy` one because it answers this section's own
    /// question — "would a second machine running the same strategy need a different value?" —
    /// with the loudest possible yes: two machines sharing this value is precisely the
    /// misconfiguration the tag exists to reveal. Each box — and each container, which mounts its
    /// own project — writes its own row into its own settings database; two instances that share
    /// ONE database would share the tag, and that is the one deployment a row cannot tell apart
    /// (decision 0111's first reopen condition).
    ///
    /// Was `VIKE_INSTANCE_ORIGIN`.
    ///
    /// `None` — the default — mints exactly the ids this workspace has always minted and leaves
    /// every reconcile fold decision byte-identical. `vike_model::orders::client_id::origin`'s module doc
    /// argues the wire format and why a DECLARED tag beat every derived candidate;
    /// `docs/ops/double-live-instances.md` is the operator page.
    pub instance_origin: Option<vike_model::OrderClientIdOrigin>,

    // -- The rows `docs/decisions/0111-no-setting-lives-in-the-environment-or-a-toml-file.md` added
    //    for settings that had none. Each is read by the daemon named in its doc, after its boot,
    //    and each field names the variable it replaced (a `crate::REMOVED_ENV` refusal).
    /// The reconcile POLICY an operator named: one of [`vike_model::ReconcilePolicyName::ALL`], stored
    /// and shown as its word (`external-quarantine`). `None` — the default — is `quarantine`: the
    /// live daemon folds the quarantine-first default in for an unset policy
    /// (`docs/decisions/0043-reconcile-is-on-by-default-under-quarantine.md`). A word outside the four
    /// is REFUSED at the write and at the load ([`Config::apply`], an EXACT match), so no reader ever
    /// sees one.
    ///
    /// Was `VIKE_RECONCILE_POLICY`. ⚠ Read the root `CLAUDE.md`'s rollout rule before writing
    /// `hybrid` or `synthesize`: both auto-apply `PositionDrift`.
    pub reconcile_policy: Option<vike_model::ReconcilePolicyName>,

    /// The continuous re-reconcile cadence, in milliseconds. `0` turns the repeat off, leaving the
    /// startup pass. `None` — the default — is 60 000. Was `VIKE_RECONCILE_INTERVAL_MS`.
    pub reconcile_interval_ms: Option<u32>,

    /// The stuck-order audit cadence, in milliseconds. `0` turns audits off. `None` — the default —
    /// follows whatever the interval resolved to. Was `VIKE_RECONCILE_AUDIT_MS`.
    pub reconcile_audit_ms: Option<u32>,

    /// How far back each pass asks a venue for order and fill reports, in milliseconds, at least
    /// 1. `None` — the default — is one hour. Was `VIKE_RECONCILE_LOOKBACK_MS`.
    ///
    /// It also sizes the trade-id window the journal `Snapshot` keeps
    /// (`vike_execution::account::fill_window::window_days`: the read-back in whole days plus three).
    pub reconcile_lookback_ms: Option<u32>,

    /// The delay before the first reconcile pass after a start, in milliseconds, at most
    /// [`vike_venues::venue_restore::MAX_RECONCILE_STARTUP_DELAY_MS`]. `None` — the
    /// default — is 2 000. Was `VIKE_RECONCILE_STARTUP_DELAY_MS`.
    ///
    /// ⚠ The ceiling is not about the reader, which would honour any `u32`: it is half the window
    /// in which a restored core-held stop is held for the first pass
    /// ([`vike_venues::venue_restore::RESTORED_STOP_HOLD_MS`]). That hold ends by itself at the
    /// first pass, so a pass that starts after it finds the stop released and fired against a
    /// position the venue may have closed. A larger row is REFUSED, at the write and at the load
    /// (`Config::apply`, which both share); nothing clamps it.
    pub reconcile_startup_delay_ms: Option<u32>,

    /// The absolute floor (quote units) of the cash-reconcile money tolerance, finite and not
    /// negative. Consulted only while `flags.reconcile_balance` is on. `None` — the default — is
    /// 1.0. Was `VIKE_RECONCILE_BALANCE_TOL_ABS`.
    pub reconcile_balance_tol_abs: Option<f64>,

    /// The relative band (a fraction of the wallet) of the same tolerance, finite and not
    /// negative. `None` — the default — is 1e-4. Was `VIKE_RECONCILE_BALANCE_TOL_REL`.
    pub reconcile_balance_tol_rel: Option<f64>,

    /// The node's control-command RATE cap, commands per second, finite and above zero — a
    /// throughput knob, never a risk ceiling (raising it cannot place a larger order), which is why
    /// it is `config` rather than `policy`. `None` — the default — is 20. Was
    /// `VIKE_TRADEHUB_CONTROL_RATE`.
    pub tradehub_control_rate: Option<f64>,

    /// **The cap on the trading daemon's OBSERVER frames**, frames per second to each subscriber of its observe stream
    /// (the desktop, the `vike-trader trade` REPL, `vike-mcp`), from 0 to [`MAX_OBSERVER_FRAMES_PER_SECOND`]. `0` and
    /// `None` — the default — are OFF: every frame goes out as it is framed, byte for byte what a daemon without the row
    /// sends. Set, a subscriber is sent the LATEST state at most this often, never a queue of older frames, and the
    /// recent-event lines of the frames it was not sent ride the next one, so no order, fill, refusal or halt line is
    /// lost. The trading core, its strategy lanes and the control path are not touched. For a thin link (the owner's
    /// ruling of 2026-11-18: "add this to settings but by default turned off"). Read once at the daemon's start; an
    /// older binary refuses a store that carries this row (unknown key): unset it before downgrading.
    pub observer_frames_per_second: Option<u32>,

    /// **Whether the trading daemon COMPRESSES its observer frames** for a subscriber that asks for it by the feature
    /// word `observe-compressed`: deflate, of the msgpack body to a msgpack subscriber and of the JSON to a JSON one; an
    /// older desktop or CLI never asks and keeps receiving plain frames. `None`
    /// and `false` — the default — send every frame as it is. Read once at the daemon's start; an older binary refuses
    /// a store that carries this row (unknown key): unset it before downgrading.
    pub observer_frame_compression: Option<bool>,

    /// The trading daemon's thread-to-core pinning, in `vike_utility::affinity`'s own `role:core,…`
    /// grammar (`md:28,core:29,exec:30`), non-blank. `None` — the default — pins nothing. Only
    /// `vike-tradehub` installs it: the database is shared by every process on the box, and a
    /// second daemon pinning to the same cores would fight the first for them. Was
    /// `VIKE_PIN_CORES`.
    pub pin_cores: Option<String>,

    /// **Which daemons close their FENCE at boot** (row 1.3, `vike_boot`'s `fence` table): a comma-separated list
    /// of [`FENCEABLE_DAEMONS`] words (`backtesthub,telegram`). `None` — the default — fences no daemon: each one's
    /// boot logs the rules it WOULD apply, at `info`, and runs as before the fence existed. A daemon named here
    /// reads its own keys once and closes its fence; `flags.fence_required` then decides what it does when the
    /// fence cannot close. A word outside the list is refused. Read once at each daemon's start: a restart applies
    /// a change. The rollout switch: a row the operator widens daemon by daemon, after the would-apply line of each
    /// shows nothing that daemon reaches outside it.
    pub daemon_fence: Option<String>,

    /// **Where the research cloud's door listens** (`host:port`): `vike-backend accesshub`, the one daemon that serves
    /// a stranger over HTTPS (decision 0320). `None` — the default, every own install's — is no door: the daemon says
    /// so and exits 0. An own install that wants one writes a loopback address (`127.0.0.1:7884`, the port after the
    /// hubs') and reaches it over its ssh tunnel; a non-loopback address starts only with the TLS rows loaded, the
    /// door's fence closed and its pass keys set, or the daemon refuses to start naming what is missing. Read once at
    /// the door's start.
    pub accesshub_addr: Option<String>,
    /// The ONE PEM file of the door's TLS certificate chain followed by its private key (the app user's, mode 0600):
    /// with it the door speaks TLS; without it plain HTTP, which only a loopback address takes. One file, not a cert
    /// row and a key row, because a row named like a key is a credential to `crate::redact` (its `_KEY` rule) and
    /// `config set` refuses it. `None` — the default — is no certificate.
    pub accesshub_tls_cert: Option<PathBuf>,
    /// A PEM file of the CA certificates a client of the door must present a certificate of (a proxy's origin-pull
    /// CA): a connection without one fails its handshake. `None` — the default — asks for no client certificate.
    pub accesshub_tls_client_ca: Option<PathBuf>,
    /// The browser origins the door takes (`https://example.org`, comma-separated): a request whose `Origin` header
    /// names another is refused 403 (DNS rebinding); one without the header is no browser's and is not judged by it.
    /// `None` — the default — takes no browser.
    pub accesshub_allowed_origins: Option<String>,
    /// **What a `backtester` connection may not read** (the research cloud's rows 9.1 and 9.2): a comma-separated list
    /// of stored-kind words (`exec_fill`, `equity`) and data-provider words (`databento`, `alpaca`), read once by
    /// `vike_model::DataRule::parse` (a word that is neither, or a blank one, is refused at the write and at the load).
    /// `None` — the default — closes nothing: every connection reads what it reads today. Both hubs judge their OWN
    /// connections by it, only those whose device is a `backtester`: the backtesthub in front of its store
    /// (`crates/vike-backtesthub/src/backtesthub_server/ruled_store.rs`), the datahub in its connection loop
    /// (`vike_datahub_client::data_rule::judge`). A refused read is the refusal `data.rule.kind_closed` or
    /// `data.rule.provider_closed`, never an empty answer. Read once at each hub's start: a restart applies a change.
    pub backtester_closed_data: Option<vike_model::DataRule>,

    /// Where the `vike-datahub` SERVER binds (`host:port`) — its LISTEN address, deliberately a
    /// different key from [`Config::datahub_addr`], which is where a CLIENT dials one. `None` — the
    /// default — is [`DEFAULT_DATAHUB_ADDRESS`]. A non-loopback address is still refused unless
    /// `flags.datahub_allow_public_bind` consents and hub keys are set. Was
    /// `VIKE_DATAHUB_ADDR` on the data server.
    pub datahub_bind_addr: Option<String>,

    /// The gatewayhub's address (`host:port`) — where `vike-backend gatewayhub` BINDS on this box,
    /// and where the data daemon DIALS it. `None` — the default — is [`DEFAULT_GATEWAYHUB_ADDRESS`].
    ///
    /// ⚠ **ONE key for both sides, [`Config::backtest_addr`]'s shape and for its reason**: the
    /// daemon that binds and the client that dials sit on the same box (the gatewayhub is a
    /// loopback service of the box that runs it, never reached through a tunnel), so two keys would
    /// be two facts that must agree and nothing holds them equal. The cost that record accepts
    /// applies here too, and is smaller: there is no tunnel in front of this one.
    ///
    /// ⚠ **The daemon refuses a non-loopback value at startup** (`vike-gatewayhub`'s bind guard),
    /// with no `allow_public_bind` flag to lift it. This crate does not repeat the rule at the
    /// write: the classification is `vike_hub_protocol::bind::bind_exposure`'s, a crate above this
    /// one, and a second spelling of "is this loopback" here would be the copy that drifts. The
    /// write checks only what it checks for every address row: non-blank and carrying the `host:port`
    /// separator (`check_address`), so a value the daemon cannot resolve is refused by the bind guard
    /// at startup, naming this key.
    ///
    /// A new `Config` row is an unknown key to an older binary, which refuses the store: unset the
    /// key (`vike-trader config unset config.gatewayhub_addr`) before a downgrade.
    pub gatewayhub_addr: Option<String>,

    /// How long a tradehub that starts while the gatewayhub does not answer keeps asking before it
    /// gives up on its `demo`/`live` accounts, in milliseconds, within
    /// [`GATEWAYHUB_CONNECT_WAIT_MIN_MS`]..=[`GATEWAYHUB_CONNECT_WAIT_MAX_MS`]. `None` — the default —
    /// is [`DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS`] (a minute). Read at start by the tradehub only, and
    /// only when at least one account is active at a non-paper tier: a paper-only box never waits
    /// (decision 0164, owner ruling D7).
    ///
    /// What the wait ends in is NOT a refusal to start: the accounts that need the gatewayhub are
    /// NOT RUNNING with `ArmingBlock::GatewayUnavailable` (never a paper stand-in, decision 0156),
    /// the accounts that need no venue run as usual, and the tradehub arms the others by itself
    /// once the gatewayhub answers (one graceful restart per process start). A row outside the
    /// range is REFUSED at the write and the load, never clamped.
    ///
    /// A new `Config` row is an unknown key to an older binary, which refuses the store: unset the
    /// key (`vike-trader config unset config.gatewayhub_connect_wait_ms`) before a downgrade.
    pub gatewayhub_connect_wait_ms: Option<u32>,

    /// The live market-data plane's RESIDENT set, `venue:symbol:lane,…`, non-blank — the keys the
    /// datahub holds subscribed whether or not a client asks. Read only while the plane is armed
    /// (`flags.datahub_live`); a row inside it that does not parse is a startup WARNING naming the
    /// row, never a refusal (`docs/decisions/0013-degrade-vs-refuse.md`). `None` — the default —
    /// pins nothing. Was `VIKE_DATAHUB_LIVE_RESIDENT`.
    pub datahub_live_resident: Option<String>,

    /// The credentialed venues the live market-data plane serves, comma-separated and non-blank: a
    /// desktop may then JOIN a key of one that a strategy, the recorder or a resident row holds, and
    /// can open no client and cause no login (decision 0193, verdict 8). A word naming no such venue is
    /// a startup WARNING, never a refusal. `None` — the default — opens none. Read only while the
    /// plane is armed (`flags.datahub_live`). The stored key keeps its text
    /// (`config.datahub_md_attach_venues`, ruling G2: a renamed key stops every box that holds the row).
    #[serde(rename = "datahub_md_attach_venues")]
    pub datahub_market_data_attach_venues: Option<String>,

    // -- The data plane's per-box tuning rows, all read by `vike-datahub` once at its start (each is
    //    restart-required). For every one, `None` — the default — is exactly the behaviour of a box
    //    that never heard of the key; a value outside its range (the `pub const`s above) is REFUSED
    //    at the write and at the load, never clamped; and an OLDER binary refuses a store that
    //    carries the row, which no verb can remove (there is no `config unset`), so writing one is a
    //    one-way door for a rollback. They are `config.*` rows and not columns of the `recorder`
    //    profile table: that table cannot grow a column on an existing database, and these are
    //    facts about one box rather than about one profile.
    /// How long the venue-catalog lane answers a venue's instrument list from memory before it
    /// asks the venue again, in seconds, within [`DATAHUB_CATALOG_TTL_SECS`]. `None` — the
    /// default — is six hours (`crates/vike-datahub/src/catalog.rs`'s `CATALOG_TTL`). A shorter TTL
    /// shows a new listing sooner on the venues that list within hours (Polymarket, Hyperliquid's
    /// HIP-3 dexes).
    ///
    /// ⚠ This is the STEADY-STATE knob. How fast a venue can be asked at all stays the per-venue
    /// bucket's (`CATALOG_VENUE_BURST` and `CATALOG_VENUE_REFILL`), so a short TTL cannot make the
    /// lane spend more than one fetch a minute per venue once the burst is gone.
    pub datahub_catalog_ttl_secs: Option<u32>,

    /// The recorder's silence-watchdog threshold, in seconds: `vike-datahub`'s `--silent-secs`,
    /// which beats this row for the run that names it (the shipped unit names none). `0` switches
    /// the whole watchdog off — the recency, rate, family and never-resolved judgements alike: no
    /// verdict, no log line, no alert — and any other value must lie within
    /// [`RECORDER_SILENT_SECS`]. `None` — the default — is 300
    /// (`crates/vike-datahub/src/recorder.rs`'s `DEFAULT_SILENT_SECS`).
    ///
    /// ⚠ Below 300 the Polymarket five-minute rotation cries wolf: a freshly opened window can be
    /// genuinely quiet for a stretch (the doc on `DEFAULT_SILENT_SECS`). The ceiling is the rate
    /// judgement's own window; at it the two judgements race instead of the recency one winning.
    /// `--exit-on-silence` with this row at `0` is refused at start, as it is with `--silent-secs 0`.
    pub recorder_silent_secs: Option<u32>,

    /// How often the recorder re-resolves its desired symbol set, and judges its liveness, in
    /// seconds, within [`RECORDER_TICK_SECS`]: `vike-datahub`'s `--tick-secs`, which beats this
    /// row for the run that names it. `None` — the default — is 30
    /// (`crates/vike-datahub/src/recorder.rs`'s `DEFAULT_TICK_SECS`).
    ///
    /// ⚠ The tick paces every watchdog verdict. The family-collapse window is time-defined and
    /// closes on the first tick that reaches 30 s, so a longer tick makes it a tick long and its
    /// detection latency doubles by 60 s and keeps growing
    /// (`crates/vike-recorder/src/liveness/family.rs`'s `FAMILY_WINDOW_MS` carries the figures, and
    /// measures a five-minute tile MISSING the 2026-08-05 incident at the wrong phase). A
    /// Polymarket window rotates every five minutes with the planner holding the next one, so a
    /// long tick also leaves fewer chances to see a new window listed before the current one
    /// expires.
    pub recorder_tick_secs: Option<u32>,

    /// Flush a recorded `(venue, symbol)` buffer once it holds this many rows, within
    /// [`RECORDER_FLUSH_MAX_ROWS`]. `None` — the default — is 5 000
    /// (`crates/vike-store/src/live_rec.rs`'s `RecorderConfig`). More rows per flush means fewer,
    /// larger store commits.
    ///
    /// ⚠ A bigger buffer is a bigger loss window on SIGKILL, an OOM kill or a power cut (a graceful
    /// stop flushes it, inside the stop budget the shipped unit's `TimeoutStopSec=` is sized
    /// against), and more resident memory under the unit's `MemoryMax=`.
    pub recorder_flush_max_rows: Option<u32>,

    /// Flush a recorded buffer once its oldest row has waited this long, in seconds, within
    /// [`RECORDER_FLUSH_MAX_AGE_SECS`]. `None` — the default — is 30
    /// (`crates/vike-store/src/live_rec.rs`'s `RecorderConfig`). Same trade, same ⚠, as
    /// [`Config::recorder_flush_max_rows`]: whichever of the two trips first flushes.
    pub recorder_flush_max_age_secs: Option<u32>,

    /// Flush a buffer of RECORDED CLOSED BARS (`flags.record_bars`) once its oldest close has waited this
    /// long, in seconds, within [`RECORDER_BAR_FLUSH_MAX_AGE_SECS`]. `None` — the default — is
    /// [`DEFAULT_RECORDER_BAR_FLUSH_MAX_AGE_SECS`], an hour: a 1m series flushes about sixty closes under one
    /// commit key instead of one each. It feeds ONLY the data daemon's live-bar recorder; the tape keeps
    /// [`Config::recorder_flush_max_age_secs`], and the row-count, day-change and shutdown flushes are the
    /// same for both.
    ///
    /// ⚠ A hard kill (SIGKILL, an OOM kill, a power cut) loses the open buffer, so up to the last hour of
    /// recorded closes at the default. That is accepted: the recorded bars are a SIDE COPY for comparing what
    /// live strategies were handed with the archive's candles, not data a strategy or a backtest depends on,
    /// and a graceful stop still flushes them.
    pub recorder_bar_flush_max_age_secs: Option<u32>,

    /// The option-chain recorder's snapshot cadence, in seconds, within
    /// [`DATAHUB_CHAIN_CADENCE_SECS`]: at most one `kind=chain` snapshot per (underlying, expiry)
    /// per this many seconds. Read only while `flags.record_chains` arms the recorder. `None` — the
    /// default — is 60 (`crates/vike-data/src/rec/chain_rec.rs`'s `DEFAULT_CHAIN_CADENCE_MS`).
    ///
    /// ⚠ The idempotency key of a snapshot is `chain:{venue}:{underlying}:{expiry}:{ts_ms /
    /// cadence_ms}` and does NOT contain the cadence, so changing this row on a series that already
    /// holds snapshots RE-NUMBERS its buckets: one extra snapshot can land in a period that already
    /// had one, and two cadences that differ by a fraction of a percent can collide on a key written
    /// days earlier for the same expiry, which drops the new snapshot. Pick it once
    /// (`crates/vike-store/src/chain_rec_tests.rs`'s
    /// `a_near_equal_cadence_can_swallow_a_snapshot_written_days_earlier` builds the collision).
    /// The recorder writes on the options lane's poll, so a cadence below
    /// [`Config::datahub_options_poll_secs`] records every poll.
    pub datahub_chain_cadence_secs: Option<u32>,

    /// How often the options lane re-polls Deribit's REST book summaries, in seconds, within
    /// [`DATAHUB_OPTIONS_POLL_SECS`]. `None` — the default — is 12
    /// (`crates/vike-datahub/src/options/gateway.rs`'s `POLL_INTERVAL`). The lane polls nothing
    /// until the first request, or from the start while `flags.record_chains` arms the recorder.
    ///
    /// ⚠ It spends Deribit's public API budget from this box's IP, in proportion: halving it doubles
    /// the requests.
    pub datahub_options_poll_secs: Option<u32>,

    /// The underlyings whose front expiry the options lane's 100 ms ticker feed streams bid/ask for, a
    /// comma list ([`parse_options_focus_underlyings`]'s grammar). `None` — unset, and there is NO
    /// compiled default (owner, 2026-11-13: no hardcoded symbols) — names none: the ticker feed
    /// streams nothing and the lane says so in one INFO line at start (the REST chain poll is
    /// unchanged). A choice, not a venue fact: one the venue does not
    /// list streams nothing. Judged with [`Config::datahub_options_focus_strikes`] against
    /// [`DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS`], at the write and at the load. Read at start.
    pub datahub_options_focus_underlyings: Option<String>,

    /// Strikes each side of spot the ticker feed streams per focus underlying, at least 1. `None` —
    /// the default — is [`DEFAULT_DATAHUB_OPTIONS_FOCUS_STRIKES`]. The pair costs underlyings ×
    /// [`DATAHUB_OPTIONS_FOCUS_INSTRUMENTS_PER_STRIKE`] × strikes instruments, refused above
    /// [`DATAHUB_OPTIONS_FOCUS_MAX_INSTRUMENTS`] (an unwritten strikes key counts at its default, an
    /// unwritten underlyings key as none). Read at start.
    pub datahub_options_focus_strikes: Option<u32>,

    /// The data.vike.io cohort ladders `vike-backend vikedata --schedule` polls, `COIN:AXIS/GRADING` items
    /// (`BTC:size/realized,BTC:pnl/unrealized`; [`parse_vikedata_items`]'s grammar). `None` — unset, and there is
    /// NO compiled default — polls none, so no install starts spending the vendor's meter by itself; the deploy
    /// writes the box's list. Read by that collector at each run.
    pub vikedata_hl_cohorts: Option<String>,

    /// The Hyperliquid bar series `vike-backend vikedata --schedule` keeps topped up from data.vike.io, their one
    /// source, in the main series every backtest reads: `COIN:INTERVAL` items (`BTC:1m,kBONK:4h`;
    /// [`parse_vikedata_items`]'s grammar). `None` polls none. Read by that collector at each run.
    pub vikedata_hl_bars: Option<String>,

    /// The Hyperliquid perpetuals whose SETTLED funding rates `vike-backend vikedata --schedule` tops up from
    /// data.vike.io, a comma list of coins (`BTC,kPEPE`; [`parse_vikedata_items`]'s grammar, no spec). `None` polls
    /// none. Read by that collector at each run.
    pub vikedata_hl_funding: Option<String>,

    /// The Hyperliquid perpetuals whose hourly open interest `vike-backend vikedata --schedule` tops up from
    /// data.vike.io's hourly asset panel, a comma list of coins (`BTC,kPEPE`; [`parse_vikedata_items`]'s grammar,
    /// no spec). `None` polls none. Read by that collector at each run.
    pub vikedata_hl_open_interest: Option<String>,

    /// The write-ahead journal's snapshot cadence, in commands, at least 1, for the journal
    /// [`Config::journal_dir`] turns on; an active run profile's `sinks.journal.snapshot_every`,
    /// when named, beats it. `None` — the default — is 1 024. Was `VIKE_JOURNAL_SNAPSHOT_EVERY`.
    pub journal_snapshot_every: Option<u32>,

    // -- The journal's ARCHIVE (decision 0304's verdict 2): the tradehub's archive thread MOVES each segment the
    //    newest durable `Snapshot` superseded out of [`Config::journal_dir`] into its `archive/` and compresses it
    //    there (`vike_journal::Journal::prune_before_latest_snap`); nothing is deleted unless the operator sets
    //    `journal_archive_full = drop_oldest`. Read once at the tradehub's start; an older binary refuses a store
    //    that carries one of these rows (unknown key), or `drop_oldest` (unknown word): unset it before downgrading.
    /// **How long a journal segment stays in the live directory**, in hours, from 0 to
    /// [`MAX_JOURNAL_KEEP_HOURS`]: a superseded segment moves to the archive once its newest record is this old.
    /// `0` moves it as soon as a durable `Snapshot` supersedes it. `None` — the default — is
    /// [`DEFAULT_JOURNAL_KEEP_HOURS`].
    pub journal_keep_hours: Option<u32>,
    /// **The journal archive's size limit**, in GiB, at least 1: at it, [`Config::journal_archive_full`] decides.
    /// `None` — the default — is [`DEFAULT_JOURNAL_ARCHIVE_MAX_GIB`].
    pub journal_archive_max_gib: Option<u32>,
    /// **The journal archive's age limit**, in days, at least 1: once its oldest file is older, the
    /// [`Config::journal_archive_full`] word decides. `None` — the default — is
    /// [`DEFAULT_JOURNAL_ARCHIVE_MAX_DAYS`].
    pub journal_archive_max_days: Option<u32>,
    /// **What the journal's archive does at either limit** (`vike_model::JournalArchiveFull`): `keep`, the default
    /// (`None` and a store written before this row read it), archives nothing more (every newer segment stays in
    /// the live directory, said at ERROR once) and touches nothing in the archive; `drop_oldest`, the operator's
    /// opt-in, DELETES the oldest compressed archived files until the archive is under its limits, each at INFO.
    pub journal_archive_full: Option<vike_model::JournalArchiveFull>,

    // -- The rows of the trading-mount batch: each one lifts a number the mount hard-coded, and each
    //    keeps today's behaviour while its row is absent (no variable ever carried any of them, so
    //    none has a `crate::REMOVED_ENV` refusal). Every reader is `vike-tradehub`'s
    //    `MountConfigRows::from_config`, which hands the value to `vike-tradehub-core` and `vike-core` as a
    //    PARAMETER (neither library reads a setting).
    // ⚠ `paper_slippage`, `paper_slippage_table` and `paper_volume_limit` stood first in this batch and are
    // RETIRED (decision 0327, `crate::config::ConfigPatch::paper_slippage`'s tombstone refuses a stored row by name):
    // a paper book's costs are its strategy's (the backtest's grammar) and its volume cap is the daemon run part's
    // `exchange.volume_limit`.
    /// The free space, in MiB, below which the startup preflight WARNS about the journal directory,
    /// from 1 to [`MAX_PREFLIGHT_DISK_MIB`] and ABOVE [`Config::preflight_disk_fail_mib`] (a pair
    /// that does not order is refused naming both keys). `None` — the default — is
    /// [`DEFAULT_PREFLIGHT_DISK_WARN_MIB`].
    ///
    /// ⚠ The disk leg watches ONE directory, the one `config.journal_dir` names, so with no journal
    /// row it has nothing to measure and neither floor is read. It never stops a venue: a FAIL is
    /// logged and the mount proceeds. It measures on unix only (elsewhere the leg warns that it
    /// cannot).
    pub preflight_disk_warn_mib: Option<u32>,

    /// The free space, in MiB, below which the startup preflight FAILS the journal directory, from
    /// 1 to [`MAX_PREFLIGHT_DISK_MIB`] and BELOW [`Config::preflight_disk_warn_mib`]. `None` — the
    /// default — is [`DEFAULT_PREFLIGHT_DISK_FAIL_MIB`]. Read with its twin; see there.
    pub preflight_disk_fail_mib: Option<u32>,

    /// The journal directory's size, in MiB, above which the tradehub's journal watch says so ONCE (a WARN line and
    /// a `journal_growth` alert), in [`JOURNAL_ALERT_MIB`]. `None` — the default — is
    /// [`DEFAULT_JOURNAL_SIZE_ALERT_MIB`]. With no `config.journal_dir` row there is nothing to measure. Read at start.
    pub journal_size_alert_mib: Option<u32>,

    /// How fast the journal directory may grow, in MiB an hour over the watch's one-hour window, before the same
    /// watch says so, in [`JOURNAL_ALERT_MIB`]. `None` — the default — is
    /// [`DEFAULT_JOURNAL_GROWTH_ALERT_MIB_PER_HOUR`]. Read with [`Config::journal_size_alert_mib`]; see there.
    pub journal_growth_alert_mib_per_hour: Option<u32>,

    /// The live core's FAST in-flight confirm, in milliseconds: an order stuck submitted-but-unacked
    /// is re-queried at the venue this often, from [`MIN_INFLIGHT_CONFIRM_MS`] to
    /// [`MAX_INFLIGHT_CONFIRM_MS`]. `0` and `None` — the default — leave it OFF
    /// (`vike_core::CoreConfig::inflight_confirm` stays `None`, the core arms no timer for it). It
    /// never synthesizes a terminal: it asks the venue and the venue's own answer folds back, so a
    /// stuck order is found in seconds instead of at `submit_ack_timeout`, at the price of extra
    /// reject-free REST reads (two on bybit) per stuck order.
    ///
    /// ⚠ It acts only on orders younger than the effective `submit_ack_timeout`; a value at or above
    /// it leaves the fast rung nothing to do, which the daemon warns about at startup but does not
    /// refuse (the timeout is the run profile's, unknown here). The LIVE mount only: a `paper` core
    /// has no venue to ask.
    ///
    /// ⚠ It also shortens the core's idle waker to half this cadence (the waker ticks at half the
    /// smallest period any enabled sweep needs, and the stuck-order watchdog's is long), and the
    /// live core journals every waker tick when `config.journal_dir` is set: a faster cadence is a
    /// faster stream of tiny no-op records, and each one counts toward the next journal snapshot.
    pub inflight_confirm_ms: Option<u32>,

    /// How often the core saves every stateful strategy mount's durable state (a breaker's trip
    /// count, an A-S accumulator) to its sidecar file WHILE IT RUNS, in milliseconds, from
    /// [`MIN_STRATEGY_STATE_SAVE_MS`] to [`MAX_STRATEGY_STATE_SAVE_MS`]. `0` and `None` — the
    /// default — leave only the save at a clean shutdown, so a crash loses everything since the
    /// start (`vike_core::CoreConfig::state_save` stays `None`, no timer is armed).
    ///
    /// ⚠ Each save is the atomic, fsynced sidecar write the shutdown save makes, per mount that has
    /// state, run by the core thread at a drain-loop boundary: a cold path, but not free. Needs the
    /// strategy-state directory the project provides (`vike_core::CoreConfig::state_dir`); with no
    /// project there is nowhere to write and the row does nothing. Both mounts read it, live and
    /// paper.
    pub strategy_state_save_ms: Option<u32>,

    /// How long a live MOMENT holds its MARKET phases for the bars it expects (decision 0307: the bars
    /// of one venue closing at one instant fold together), in milliseconds, within
    /// [`MIN_BAR_MOMENT_TIMEOUT_MS`]..=[`MAX_BAR_MOMENT_TIMEOUT_MS`]. `None` — the default — is
    /// `vike_core::MOMENT_TIMEOUT_DEFAULT_MS` (2 s). Past it the moment's fills, marks and account
    /// checks go ahead without the missing bars, said once and journaled. It never releases a
    /// strategy's DECISION (decision 0307 as amended 2026-12-13): a strategy decides only with every
    /// bar of its set (its series, its legs on any venue, the inputs a venue streams), and a step that
    /// still waits past this row says `STRATEGY WAITING` once. Both mounts read it, live and paper; a
    /// backtest never waits.
    ///
    /// ⚠ A longer timeout holds a moment's fills and account checks behind a lost bar by as much; a
    /// shorter one calls a bar late that only came a little behind its siblings, and says a strategy
    /// waiting sooner.
    pub bar_moment_timeout_ms: Option<u32>,

    /// How long a `vike-datahub` or `vike-backtesthub` connection may go WITHOUT A REQUEST FRAME
    /// before the daemon closes it, in milliseconds, within
    /// [`NODE_IDLE_READ_TIMEOUT_MIN_MS`]..=[`NODE_IDLE_READ_TIMEOUT_MAX_MS`]. `None` — the default —
    /// is `vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT` (five minutes), byte for byte what a
    /// daemon without the row has always run. Read at start by both daemons, so a write waits for
    /// the next restart of each; the bound has no environment variable and never had one.
    ///
    /// ⚠ It bounds the gap BETWEEN frames, never the length of a request: a sweep or a backfill
    /// holds its connection thread for minutes inside one request and nothing here can fire while
    /// it does (`vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT` carries why).
    ///
    /// ⚠ A SHORTER value reaps a client that holds one connection across requests: the desktop's
    /// Studio history store and the backtesthub's own reads hold theirs with no keepalive, so after
    /// any idle gap longer than this their next read dials again and repeats itself. The floor
    /// (`vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT_MIN`) is twice the
    /// slowest cadence at which a legitimate client keeps a connection warm, and a row below it is
    /// REFUSED, at the write and at the load (`Config::apply`, which both share), never clamped.
    /// It does not bound a client's wait for a REPLY (`vike-datahub-client`'s own constant does).
    pub node_idle_read_timeout_ms: Option<u32>,

    /// How often the `vike-datahub` market-data stream writes a heartbeat when it has nothing else
    /// to say, in milliseconds, within [`MARKET_DATA_HEARTBEAT_MIN_MS`]..=[`MARKET_DATA_HEARTBEAT_MAX_MS`]. `None` —
    /// the default — is `vike_datahub_client::market::MARKET_DATA_HEARTBEAT` (15 s). Read at start by the
    /// data daemon only.
    ///
    /// The period is NEGOTIATED on the wire, not agreed in advance: the server sends it in
    /// `MarketDataSubscribed.heartbeat_ms` and the client's read deadline is the larger of its own 45 s
    /// floor and three times that (`DatahubClient::market_data_subscribe`, the one door every client in this
    /// tree opens a stream through), so changing it here cannot desync a client. A longer period
    /// slows how soon a client calls a silent
    /// link dead (three periods, never under 45 s); a shorter one costs a small frame per quiet
    /// subscription per period. A row outside the range is REFUSED at the write and the load. The
    /// stored key keeps its text (`config.md_heartbeat_ms`, ruling G2).
    #[serde(rename = "md_heartbeat_ms")]
    pub market_data_heartbeat_ms: Option<u32>,

    /// How many connections to the datahub the research cloud's door holds at once (the cloud plan's row 10.5),
    /// within [`MIN_ACCESSHUB_DATAHUB_SLOTS`]..=[`MAX_ACCESSHUB_DATAHUB_SLOTS`]. `None` — the default — is
    /// [`DEFAULT_ACCESSHUB_DATAHUB_SLOTS`]. ONE row, two readers: the door waits for one of these slots before it
    /// dials (`vike_hub_protocol::slots::DialSlots`), and the datahub answers a door connection past the same count
    /// `hub.session.share_full`, the guard for a door that miscounts. Read at start; a row outside the range is
    /// REFUSED at the write and the load.
    pub accesshub_datahub_slots: Option<u32>,

    /// **How long the data daemon's maintenance pass keeps each KIND of stored series**, as
    /// `kind:days` entries joined by commas, `book:14,depth:14,trade:90`. `None`, and the empty
    /// string, are today's behaviour: the recorder profile's scalar `[maintenance].retention_days`
    /// (itself absent by default, which keeps everything) decides every kind.
    ///
    /// ⚠ **IRREVERSIBLE DELETION.** A kind named here has every part of every series of that kind
    /// whose newest row is older than its days unlinked from disk by each pass, including history a
    /// backfill filled (`bar:30` deletes backfilled bars older than 30 days too). The only way back
    /// is to fetch the window again from its provider. A listed kind uses its own days INSTEAD of the
    /// scalar, longer or shorter; a kind not listed keeps the scalar.
    ///
    /// The grammar is [`crate::retention::parse_retention_days_by_kind`]'s, and every rule in it is a
    /// REFUSAL at the write and at the load (`Config::apply`): days from 1, an unknown kind, a
    /// duplicate, whitespace and an empty entry are refused, and so is every ACCOUNT kind by name
    /// (`vike_model::StorePlane::Account`: the execution history and `equity`), because account data
    /// is the operator's own record and nothing on this row may expire it. Nothing clamps a value.
    ///
    /// Read on the DATA daemon's box, by `vike-datahub`, and only by a process that RUNS maintenance
    /// (a recording profile with `interval_secs` above zero); anywhere else the row deletes nothing and
    /// the daemon says so at startup. An older binary refuses a store that carries this row (unknown
    /// key): unset it before downgrading.
    pub recorder_retention_days_by_kind: Option<String>,

    /// How often the data daemon re-polls the NEWS feeds, in seconds, from
    /// [`MIN_FEED_POLL_SECS`] to [`MAX_FEED_POLL_SECS`]. `None` — the default — is 300. Read on the
    /// data daemon's box by its tool-feeds lane; the desktop learns the cadence from the daemon's
    /// reply and flags a feed STALE only past three times it. ⚠ The providers' rate limits are the
    /// operator's: this tree cannot verify any provider's quota, so a shorter cadence than the
    /// default is spent against a quota nobody here has measured.
    pub datahub_news_poll_secs: Option<u32>,

    /// How often the data daemon re-polls the ECONOMIC CALENDAR (ForexFactory's week), in seconds,
    /// from [`MIN_FEED_POLL_SECS`] to [`MAX_FEED_POLL_SECS`]. `None` — the default — is 1 800. See
    /// [`Config::datahub_news_poll_secs`] for who reads it and whose quota it spends.
    pub datahub_calendar_poll_secs: Option<u32>,

    /// How often the data daemon re-polls the three EQUITY calendars (Finnhub earnings, FMP
    /// dividends, Nasdaq IPOs — one cadence for all three), in seconds, from [`MIN_FEED_POLL_SECS`] to
    /// [`MAX_FEED_POLL_SECS`]. `None` — the default — is 1 800. Finnhub and FMP are KEYED: each poll
    /// spends one call of that key's quota per requested week. See [`Config::datahub_news_poll_secs`].
    pub datahub_equity_poll_secs: Option<u32>,

    /// Who the data daemon tells SEC EDGAR it is, the WHOLE `User-Agent` of every SEC download
    /// request: a name and a contact email (`Example Research admin@example.com`), the declaration
    /// SEC's fair-access policy asks of every automated client. `None` — the default, and what every
    /// install ships with — downloads NOTHING from SEC and refuses the request naming this row: SEC
    /// rate-limits per declared agent, so thousands of installs must never share one, and a user
    /// declares their own. Printable ASCII with an `@`, at most [`MAX_SEC_USER_AGENT_BYTES`] bytes
    /// ([`check_sec_user_agent`]), refused at the write and at the load. Read at the data daemon's
    /// start. An older binary refuses a store that carries this row (unknown key): unset it before
    /// downgrading.
    pub datahub_sec_user_agent: Option<String>,
    /// **What the data daemon renews once a day** (its keep-fresh scheduler, `vike-datahub`'s `renew`): entries joined
    /// by commas, `fetch:VENUE:SYMBOL:INTERVAL` (a venue series through the datahub's backfill, `SYMBOL` `*` for every
    /// series the store keeps of that venue and interval, `INTERVAL` `*` for every bar interval it keeps) and `import:dukascopy-bi5:NAME` (a Dukascopy instrument
    /// through the archive download and import, `*` for every stored one) and `vikedata:hyperliquid` (data.vike.io, a
    /// data provider: its collector's scheduled run over the `config.vikedata_hl_*` rows). A `*` never renews funding. The grammar is
    /// [`crate::datahub_renew::parse_datahub_renew`]'s, every rule a REFUSAL at the write and at the load. `None` — the
    /// default, every install's — renews nothing; the scheduler runs only beside [`Config::datahub_renew_at_utc`].
    /// Read at the data daemon's start; an older binary refuses a store that carries this row (unknown key): unset it
    /// before downgrading.
    pub datahub_renew: Option<String>,
    /// **When the data daemon renews**, `HH:MM` of the UTC day (`02:40`;
    /// [`crate::datahub_renew::parse_datahub_renew_at_utc`], refused at the write and at the load). `None` — the
    /// default — runs no renewal, whatever [`Config::datahub_renew`] lists. Read at the data daemon's start; an older
    /// binary refuses a store that carries this row (unknown key): unset it before downgrading.
    pub datahub_renew_at_utc: Option<String>,
    /// **How many days each renewal re-asks**, counted back from the run, in
    /// [`crate::datahub_renew::DATAHUB_RENEW_DAYS`] (the archive import's one-request cap); bars the store holds are
    /// skipped, so a repeat writes only what is new. `None` — the default — is
    /// [`crate::datahub_renew::DEFAULT_DATAHUB_RENEW_DAYS`]. Read at the data daemon's start; an older binary refuses a
    /// store that carries this row (unknown key): unset it before downgrading.
    pub datahub_renew_days: Option<u32>,
    /// **The pause between two renewal requests**, in milliseconds, in
    /// [`crate::datahub_renew::DATAHUB_RENEW_PAUSE_MS`]: the run is one series at a time, and this keeps it far from
    /// every venue's rate limit. `None` — the default — is [`crate::datahub_renew::DEFAULT_DATAHUB_RENEW_PAUSE_MS`].
    /// Read at the data daemon's start; an older binary refuses a store that carries this row (unknown key): unset it
    /// before downgrading.
    pub datahub_renew_pause_ms: Option<u32>,
    /// **When the data daemon UPDATES the kept instrument lists**, `HH:MM` of the UTC day (its daily update,
    /// `vike-datahub`'s `catalog_update`: every venue's full list read through the gatewayhub, only the differences
    /// written; decision 0337). The grammar is [`crate::datahub_renew::parse_datahub_renew_at_utc`]'s, refused at the
    /// write and at the load. `None` — the default — is [`DEFAULT_CATALOG_UPDATE_AT_UTC`]. Read at the data daemon's
    /// start; an older binary refuses a store that carries this row (unknown key): unset it before downgrading.
    pub catalog_update_at_utc: Option<String>,
    /// **The daily update's kill switch**: `true` starts no daily update of the kept lists (the operator's
    /// `vike-trader data catalog refresh` still writes them whole). `None` and `false` — the default — update them
    /// once a day at [`Config::catalog_update_at_utc`]. Read at the data daemon's start; an older binary refuses a store
    /// that carries this row (unknown key): unset it before downgrading.
    pub catalog_update_off: Option<bool>,
    /// How many saved BACKTEST runs of one strategy file the backtesthub keeps, the newest; it removes the
    /// older ones under `<project>/user_data/runs/` after each run it saves (`vike_runs::RunRetention`). At
    /// least 1. `None` — the default — removes nothing, which is the behaviour of a box that never heard of the
    /// key: these are the user's results, and an automatic delete is never a silent default.
    ///
    /// ⚠ **Deletion is irreversible.** Only runs of kind `backtest` that name a strategy file are counted. A run
    /// of any other kind (a study, a `forward` test) is NEVER pruned, and neither is a run a mark points at (now
    /// or in its history, a drift alert rule's reference run among them), one with a tag or a note, or one another
    /// run names by id.
    /// ⚠ A forward test's REFERENCE backtest is the run its `forward_report` recipe names (`backtest_run`);
    /// nothing records that link, so MARK that run (`vike-trader backtest tag <run> --as NAME`) to keep it.
    /// `vike-trader backtest prune --dry-run` lists what the next save would remove. Read once at the
    /// backtesthub's start; an older binary refuses a store that carries this row (unknown key): unset it
    /// before downgrading.
    pub saved_runs_per_strategy: Option<u32>,
    /// **The free-space floor of the OPTIONAL writers**, in MiB, from 1 to [`MAX_PREFLIGHT_DISK_MIB`]: below
    /// `max(this, 5% of the filesystem's size)` free, the writers whose output is worth keeping but never
    /// worth a trading core stop writing and say so (every write a user causes through the backtesthub: a saved
    /// run answered unsaved, a strategy file's save, a study or a Build refused; the
    /// datahub's live-bar and text recorders and the execution stream's forecast rows; the tradehub's forward
    /// runs), so the disk the journal and `vike.db` share is never filled by them (`vike_boot::disk_floor`,
    /// the one check). `None` — the default — is [`DEFAULT_OPTIONAL_WRITES_MIN_FREE_MIB`]. It never stops
    /// the journal, an order or a fill. Read once at each daemon's start; an older binary refuses a store
    /// that carries this row (unknown key): unset it before downgrading.
    pub optional_writes_min_free_mib: Option<u32>,
    /// **The backtesthub's bar cache**, in MiB, from 0 to [`MAX_BACKTEST_BAR_CACHE_MIB`]: the bars of past UTC
    /// days the daemon keeps after a run read them from the datahub, so a repeated run (or the next weekly
    /// chunk) over the same days reads them from memory; least recently used days leave first. `0` keeps
    /// none. `None` — the default — is [`DEFAULT_BACKTEST_BAR_CACHE_MIB`]. It counts toward the daemon's own
    /// memory cap. Read once at the backtesthub's start; an older binary refuses a store that carries this
    /// row (unknown key): unset it before downgrading.
    pub backtest_bar_cache_mib: Option<u32>,
    /// **The backtesthub's tick cache**, in MiB, from 0 to [`MAX_BACKTEST_BAR_CACHE_MIB`]: the quotes, trades and
    /// book updates of past UTC days a tick replay read, kept beside the bar cache under a budget of their own (one
    /// tick day outweighs hundreds of bar days, so a shared budget would let one tick window evict the bars);
    /// least recently used days leave first. `0` keeps none. `None` — the default — is
    /// [`DEFAULT_BACKTEST_TICK_CACHE_MIB`]. It counts toward the daemon's own memory cap. Read once at the
    /// backtesthub's start; an older binary refuses a store that carries this row (unknown key): unset it before
    /// downgrading.
    pub backtest_tick_cache_mib: Option<u32>,
    /// **The byte budget of each user's home** (`<project>/users/<id>/`), in MiB, at least 1: a write a user causes
    /// into the home (a saved run, a strategy file, a study) is refused, nothing written, once the home's files
    /// would pass it (`vike_backtesthub::backtesthub_server::user_writes`). `None` — the default, an own install's —
    /// is no budget. A hosted server writes its figure as this row; no figure lives in code. Read once at the
    /// backtesthub's start; an older binary refuses a store that carries this row (unknown key): unset it before
    /// downgrading.
    pub user_home_budget_mib: Option<u32>,
    /// **The door's public URL** (`vike-accesshub`, the research-cloud plan's rows 10.1 and 10.3): an `http://` or
    /// `https://` origin, no path, no trailing `/`. Every pass the door admits names it as its `aud`; `vike-trader access
    /// pass` mints for it and prints the address form under it; the OAuth metadata names it as its `resource` and the
    /// 401's `WWW-Authenticate` line points at it. `None` — the default, an own install's — is no door audience: the
    /// door admits no pass and serves no metadata. The hosted server's value is its row, never a
    /// constant. An older binary refuses a store that carries this row (unknown key): unset it before downgrading.
    pub accesshub_public_url: Option<String>,
    /// **The door's pass keys** (row 10.3): `kid:site|local:<base64url>` entries joined by commas, each the PUBLIC
    /// half of a key that signs passes, `site` (the site's) or `local` (one `vike-trader access pass` made before
    /// 2026-12-13, whose passes the door refuses since: decision 0320's amendment of that day; a `site` key never signs
    /// for the install's own user). The grammar is `vike_hub_protocol::pass::parse_pass_issuers`'s, a
    /// REFUSAL at the write and at the load. `None` — the default — is no key: every request is answered 401. A key
    /// leaving the row revokes its passes from the door's next request. An older binary refuses a store that carries
    /// this row (unknown key): unset it before downgrading.
    pub accesshub_pass_issuers: Option<String>,
    /// **The site's OAuth authorization server** (row 10.3): an `http://` or `https://` origin, named in the door's
    /// protected-resource metadata (RFC 9728), from which claude.ai's connector obtains the site's pass. `None` — the
    /// default, an own install's — serves no metadata. An older binary refuses a store that carries this row (unknown
    /// key): unset it before downgrading.
    pub accesshub_auth_server: Option<String>,
    /// **The site's page a PC's device registration sends its person to** (RFC 8628's `verification_uri`; the
    /// research-cloud plan's row 11.3): an `http://` or `https://` URL, a path allowed, no query and no fragment. The
    /// door answers `/v1/device/start` with it, and with `?user_code=…&dev=…&device=…` appended as
    /// `verification_uri_complete`. `None` — the default, every own install's — is no registration: the door answers
    /// every `/v1/device/*` 404. Read once at the door's start; an older binary refuses a store that carries this row
    /// (unknown key): unset it before downgrading.
    pub accesshub_device_page: Option<String>,
    /// **The research cloud's table of limits by tariff** (the cloud plan's row 4.6, in CPU units since decision
    /// 0330): `name:units/period:at_once=N:cap=N` entries joined by commas, the units (1 = one CPU-second) each tariff
    /// is credited a day or a month, how many of a user's jobs run at once and the most units one job may spend, and
    /// an optional `:id=X` its users' ledgers are kept by (its name when left out: a renamed tariff keeps its old name
    /// as its id). The grammar is [`crate::tariffs::parse_tariff_limits`]'s, every rule a REFUSAL at the write and at
    /// the load; an entry of the runs form written before units (`name:runs/period:paper`) still LOADS and meters
    /// nothing until rewritten. ⚠ A binary from before units refuses a units row: unset it before a rollback past it.
    /// `None` — the default, every own install's — is no table: a caller with no tariff has no quota. A hosted server
    /// writes its figures as this row; no figure lives in code. Read once at the backtesthub's start; an older binary
    /// refuses a store that carries this row (unknown key): unset it before downgrading.
    pub tariff_limits: Option<String>,
    /// **The daemons the supervisor runs** (`deploy/docker/entrypoint.sh`'s `serve`), comma-separated verbs of its
    /// `SERVER_RULES` roster (`strategy-builder`, `gatewayhub`, `datahub`, `backtesthub`, `accesshub`, `tradehub`,
    /// `telegram`), non-blank, started in the roster's own order whatever order the row lists them. `None` — the
    /// default — is the launch's own set: every daemon under `--server` (the server install), every one but the
    /// `gatewayhub` and `telegram` in the image's plain start (decision 0260 as amended 2026-12-11). A word naming no
    /// daemon of the roster stops the start, naming the word. Read by the supervisor once at its start: restart the
    /// container or the unit after writing it. An older binary refuses a store that carries this row (unknown key):
    /// unset it before downgrading.
    pub supervised_daemons: Option<String>,
}

/// [`Config::journal_keep_hours`]'s default, in hours (decision 0304): a day of segments stays readable in place
/// (the CI box wrote about one 64 MiB segment an hour), the rest is archived.
pub const DEFAULT_JOURNAL_KEEP_HOURS: u32 = 24;

/// The ceiling of [`Config::journal_keep_hours`] (a year): a longer window is a journal that never archives.
pub const MAX_JOURNAL_KEEP_HOURS: u32 = 8_760;

/// [`Config::journal_archive_max_gib`]'s default, in GiB (decision 0304).
pub const DEFAULT_JOURNAL_ARCHIVE_MAX_GIB: u32 = 50;

/// [`Config::journal_archive_max_days`]'s default, in days (decision 0304).
pub const DEFAULT_JOURNAL_ARCHIVE_MAX_DAYS: u32 = 90;

/// [`Config::backtest_bar_cache_mib`]'s default, in MiB (8 GiB, the owner's figure of 2026-11-18): about fifty
/// series of 1.4 M one-minute bars, inside the backtesthub's 24 GiB memory cap.
pub const DEFAULT_BACKTEST_BAR_CACHE_MIB: u32 = 8_192;

/// [`Config::backtest_tick_cache_mib`]'s default, in MiB (4 GiB): a 7-day window of binance BTCUSDT.P trades (3 to
/// 7 million a day on the CI box's store, about 73 bytes each in memory) with room to spare, and with the bar cache's
/// 8 GiB still half the backtesthub's 24 GiB memory cap.
pub const DEFAULT_BACKTEST_TICK_CACHE_MIB: u32 = 4_096;

/// The ceiling of [`Config::backtest_bar_cache_mib`] and [`Config::backtest_tick_cache_mib`], in MiB (256 GiB): more
/// RAM than any box runs this daemon with.
pub const MAX_BACKTEST_BAR_CACHE_MIB: u32 = 262_144;

/// [`Config::optional_writes_min_free_mib`]'s default, in MiB (10 GiB): twice the startup preflight's journal
/// WARN floor ([`DEFAULT_PREFLIGHT_DISK_WARN_MIB`]), so the optional writers stop well before the trading
/// core's own headroom is in question, and an operator who ignores the warning still has the journal's
/// segments and `vike.db`'s pages covered for days. The 5% share is `vike_boot::disk_floor`'s, for a
/// large disk where 10 GiB is a sliver. Derived, so a moved WARN default moves this floor with it.
pub const DEFAULT_OPTIONAL_WRITES_MIN_FREE_MIB: u32 = 2 * DEFAULT_PREFLIGHT_DISK_WARN_MIB;

/// [`Config::catalog_update_at_utc`]'s default: the data daemon updates the kept instrument lists at 03:10 UTC.
pub const DEFAULT_CATALOG_UPDATE_AT_UTC: &str = "03:10";

/// The longest [`Config::datahub_sec_user_agent`]: a name and an email, never a document.
pub const MAX_SEC_USER_AGENT_BYTES: usize = 200;

/// **The [`Config::datahub_sec_user_agent`] grammar**: printable ASCII and spaces only (it becomes an
/// HTTP header, so no control byte may reach the wire), an `@` (SEC asks for a contact email), and at
/// most [`MAX_SEC_USER_AGENT_BYTES`] bytes. `Err` is the refusal's sentence.
pub fn check_sec_user_agent(value: &str) -> Result<(), String> {
    if value.len() > MAX_SEC_USER_AGENT_BYTES {
        return Err(format!("is longer than {MAX_SEC_USER_AGENT_BYTES} bytes"));
    }
    if value.trim().is_empty() || !value.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
        return Err("must be printable ASCII and spaces: it is sent as an HTTP header".to_string());
    }
    if !value.contains('@') {
        return Err("names no contact email: SEC asks every automated client for a name and an \
                    email, such as `Example Research admin@example.com`"
            .to_string());
    }
    Ok(())
}

/// The shortest a tool feed's poll cadence may be, in seconds. The data daemon's first retry after
/// a failed poll is this long (`crates/vike-datahub/src/tool_feeds/mod.rs`'s `MIN_RETRY` is built
/// from it) and doubles up to the cadence, so a cadence below it would be shorter than the retry
/// that follows a failure.
pub const MIN_FEED_POLL_SECS: u32 = 60;

/// The longest a tool feed's poll cadence may be, in seconds: a day. A feed polled less often than
/// that is stale before it is asked again, and the desktop's staleness limit is three cadences.
pub const MAX_FEED_POLL_SECS: u32 = 86_400;

/// The range is not empty: a floor above the ceiling would refuse every cadence.
const _: () = assert!(MIN_FEED_POLL_SECS < MAX_FEED_POLL_SECS);

/// **[`Config::accesshub_pass_issuers`] refused by its grammar**: `kid:site|local:<key>` entries joined by single commas,
/// the empty row no key. A RESTATEMENT of `vike_hub_protocol::pass::parse_pass_issuers`, the door's reader, which this
/// crate cannot name (`crates/vike-boot/tests/dependency_floor.rs` pins its closure, and that crate links `ring`):
/// `crates/vike-trader/src/cmd/access/pass.rs`'s tests hold the two verdicts equal. A key is 32 bytes of base64url with
/// no padding: exactly 43 characters of that alphabet, the last carrying no bits past the 256th.
///
/// # Errors
/// [`RefusalConfig::AccesshubPassIssuerEntry`] for an entry that is no key, [`RefusalConfig::AccesshubPassIssuerTwice`].
pub fn check_pass_issuers(row: &str) -> Result<(), RefusalConfig> {
    let b64 = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    let mut kids: Vec<&str> = Vec::new();
    for entry in row.split(',').filter(|_| !row.is_empty()) {
        let refused =
            |why| RefusalConfig::AccesshubPassIssuerEntry { entry: entry.to_string(), why };
        let [kid, issuer, key] = entry.split(':').collect::<Vec<_>>()[..] else {
            return Err(refused("not three parts joined by `:`"));
        };
        if !(1..=64).contains(&kid.len())
            || !kid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(refused("its id is not 1 to 64 of letters, digits, `.`, `_` and `-`"));
        }
        if !matches!(issuer, "site" | "local") {
            return Err(refused("its tag is neither `site` nor `local`"));
        }
        let canonical = key.len() == 43
            && key.bytes().all(b64)
            && key.bytes().last().is_some_and(|last| b"AEIMQUYcgkosw048".contains(&last));
        if !canonical {
            return Err(refused("its key is not 32 bytes of base64url without padding"));
        }
        if kids.contains(&kid) {
            return Err(RefusalConfig::AccesshubPassIssuerTwice { kid: kid.to_string() });
        }
        kids.push(kid);
    }
    Ok(())
}

impl Default for Config {
    /// Every field's absence means "the caller's own fallback applies" — including
    /// `datahub_addr`, whose absence is itself the answer ("no datahub — local store") now that
    /// vike-desktop's Studio branches on its presence. The one exception is
    /// [`Config::node_ack_wait_ms`], which carries its default as a VALUE so `config show` can
    /// print what a box with no row runs.
    fn default() -> Self {
        Config {
            store_root: None,
            log_dir: None,
            journal_dir: None,
            backtest_addr: None,
            datahub_addr: None,
            tradehub_addr: None,
            datahub_advertise_addr: None,
            tradehub_account_admin: None,
            tradehub_advertise_addr: None,
            node_addr: None,
            node_ack_wait_ms: DEFAULT_NODE_ACK_WAIT_MS,
            hub_proxy: None,
            instance_origin: None,
            reconcile_policy: None,
            reconcile_interval_ms: None,
            reconcile_audit_ms: None,
            reconcile_lookback_ms: None,
            reconcile_startup_delay_ms: None,
            reconcile_balance_tol_abs: None,
            reconcile_balance_tol_rel: None,
            tradehub_control_rate: None,
            observer_frames_per_second: None,
            observer_frame_compression: None,
            pin_cores: None,
            daemon_fence: None,
            accesshub_addr: None,
            accesshub_tls_cert: None,
            accesshub_tls_client_ca: None,
            accesshub_allowed_origins: None,
            backtester_closed_data: None,
            datahub_bind_addr: None,
            gatewayhub_addr: None,
            gatewayhub_connect_wait_ms: None,
            datahub_live_resident: None,
            datahub_market_data_attach_venues: None,
            datahub_catalog_ttl_secs: None,
            recorder_silent_secs: None,
            recorder_tick_secs: None,
            recorder_flush_max_rows: None,
            recorder_flush_max_age_secs: None,
            recorder_bar_flush_max_age_secs: None,
            datahub_chain_cadence_secs: None,
            datahub_options_poll_secs: None,
            datahub_options_focus_underlyings: None,
            datahub_options_focus_strikes: None,
            vikedata_hl_cohorts: None,
            vikedata_hl_bars: None,
            vikedata_hl_funding: None,
            vikedata_hl_open_interest: None,
            journal_snapshot_every: None,
            journal_keep_hours: None,
            journal_archive_max_gib: None,
            journal_archive_max_days: None,
            journal_archive_full: None,
            preflight_disk_warn_mib: None,
            preflight_disk_fail_mib: None,
            journal_size_alert_mib: None,
            journal_growth_alert_mib_per_hour: None,
            inflight_confirm_ms: None,
            strategy_state_save_ms: None,
            bar_moment_timeout_ms: None,
            node_idle_read_timeout_ms: None,
            market_data_heartbeat_ms: None,
            accesshub_datahub_slots: None,
            recorder_retention_days_by_kind: None,
            datahub_news_poll_secs: None,
            datahub_calendar_poll_secs: None,
            datahub_equity_poll_secs: None,
            datahub_sec_user_agent: None,
            datahub_renew: None,
            datahub_renew_at_utc: None,
            datahub_renew_days: None,
            datahub_renew_pause_ms: None,
            catalog_update_at_utc: None,
            catalog_update_off: None,
            saved_runs_per_strategy: None,
            optional_writes_min_free_mib: None,
            backtest_bar_cache_mib: None,
            backtest_tick_cache_mib: None,
            user_home_budget_mib: None,
            accesshub_public_url: None,
            accesshub_pass_issuers: None,
            accesshub_auth_server: None,
            accesshub_device_page: None,
            tariff_limits: None,
            supervised_daemons: None,
        }
    }
}

/// The shared `host:port` rule every override layer enforces: non-blank, and carrying a `:`
/// separator. Deliberately NOT a full `SocketAddr` parse: `vike-datahub` is reached through an
/// SSH tunnel and a hostname is a legitimate value, so resolving here would reject a working
/// config.
///
/// This is the ONE place the rule is spelled. `check_address` (the row layer) and `apply_cli`'s
/// CLI-layer check (below) each wrap this in their own [`ConfigError`] shape — a different variant
/// with different fields per layer, which is why they cannot simply call one another — but the boolean itself lives here exactly once, so a validation gap (a
/// missing blank check, a dropped `!`) can no longer exist in one copy while the others stay
/// fixed.
fn is_host_port(v: &str) -> bool {
    !v.trim().is_empty() && v.contains(':')
}

/// An address must at least be non-blank and carry a `host:port` separator. See [`is_host_port`]
/// for the shared rule.
fn check_address(file: &Path, key: &str, v: &str) -> Result<(), ConfigError> {
    if is_host_port(v) {
        return Ok(());
    }
    Err(ConfigError::value(file, key, RefusalConfig::NotHostPort { value: v.to_string() }))
}

// ⚠ `Config`'s environment layer — its `apply_env`, and the `check_env_addr` twin of `check_address` it
// called — is DELETED (decision 0111): every key is its `config.*` row, and each former variable is
// a `crate::REMOVED_ENV` refusal.

impl CliOverride for Config {
    fn apply_cli(&mut self, cli: &CliOverrides) -> Result<(), ConfigError> {
        if let Some(v) = &cli.store_root {
            self.store_root = Some(PathBuf::from(v));
        }
        if let Some(v) = &cli.log_dir {
            self.log_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = &cli.datahub_addr {
            // Same rule as `check_address` — see `is_host_port` — wrapped in the
            // CLI layer's own error shape (a flag name, not a file/key pair).
            if !is_host_port(v) {
                return Err(ConfigError::Cli {
                    flag: "addr".to_string(),
                    value: v.clone(),
                    refusal: Box::new(RefusalConfig::CliNotHostPort),
                });
            }
            self.datahub_addr = Some(v.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
use vike_venues::venue_restore::MAX_RECONCILE_STARTUP_DELAY_MS;

#[path = "config_tests.rs"]
#[cfg(test)]
mod config_tests;
