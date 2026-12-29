//! **The roots of the refusal frame's walk, and what moves with each hub**: the tables `crate::frame_walk` and
//! `crate::r5_check` are run over, and `crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs` holds to the tree.
//!
//! A ROOT is the payload type of a call of a frame, pipe or journal writer in a file that is no test, with its
//! concrete type arguments. [`WRITER_SITES`] has one row per such file: the roots it writes, or why it writes none of
//! ours. The gate fails a file that calls a writer and has no row, and a row whose file calls none, so the roots are
//! found by the calls and never by memory. A row names a GROUP of roots (a wire's whole message set), not the one
//! type of each call: the walk takes the union, so naming a file's wire is as exact as naming its calls and does not
//! rot when a call moves between two files of one wire.
//!
//! [`BUMP_TABLE`] is R5's: per hub, the version constant a change of its bytes must move, and its golden files.
//! [`PIN_SETS`] names every `vike_hub_protocol::test_support::wire_text` pin table, with the hub whose bytes its rows
//! describe: the gate reads a row's reason as the proof for a word field, and `r5-check` reads a row that left as
//! bytes that moved.

/// A wire's roots: the hub whose version its bytes move with ([`BUMP_TABLE`]'s `hub`; empty for a wire both of
/// whose ends are one build, and for the handshake every hub shares), and the root types, each by full path with
/// its generic arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    pub name: &'static str,
    pub hub: &'static str,
    pub roots: &'static [&'static str],
}

/// The handshake and the refusal frame, which every hub speaks. The tunnels carry these and raw hub bytes and have
/// no serde type of their own.
pub const HANDSHAKE: Wire = Wire {
    name: "handshake",
    hub: "",
    roots: &[
        "vike_hub_protocol::handshake::HandshakeFrame",
        "vike_hub_protocol::handshake::HandshakeReply",
        "vike_hub_protocol::refusal::HubRefusal",
    ],
};

/// The tradehub's control wire and its observe snapshot.
pub const TRADEHUB: Wire = Wire {
    name: "tradehub",
    hub: "tradehub",
    roots: &[
        "vike_tradehub_client::proto::Request",
        "vike_tradehub_client::proto::Response",
        "vike_tradehub_client::wire::CoreSnapshotWire",
    ],
};

/// The tradehub's strategy child pipe (one build at both ends).
pub const SANDBOX_PIPE: Wire = Wire {
    name: "sandbox pipe",
    hub: "",
    roots: &[
        "vike_tradehub_core::remote_strategy::protocol::ToChild",
        "vike_tradehub_core::remote_strategy::protocol::FromChild",
    ],
};

/// The datahub's request and reply frames and its market-data frame.
pub const DATAHUB: Wire = Wire {
    name: "datahub",
    hub: "datahub",
    roots: &[
        "vike_datahub_client::proto::Request",
        "vike_datahub_client::proto::Response",
        "vike_datahub_client::market::MarketDataFrame",
    ],
};

/// The execution stream the tradehub writes to the datahub.
pub const EXECUTION_STREAM: Wire = Wire {
    name: "execution stream",
    hub: "datahub",
    roots: &[
        "vike_datahub_client::execution_stream::ExecutionStreamUp",
        "vike_datahub_client::execution_stream::ExecutionStreamDown",
        "vike_datahub_client::execution_stream::ExecutionRecordWire",
    ],
};

/// The market stream.
pub const MARKET_STREAM: Wire = Wire {
    name: "market stream",
    hub: "datahub",
    roots: &["vike_market_stream::wire::StreamUp", "vike_market_stream::wire::StreamDown"],
};

/// The gatewayhub's request and reply frames.
pub const GATEWAYHUB: Wire = Wire {
    name: "gatewayhub",
    hub: "gatewayhub",
    roots: &["vike_gatewayhub_client::proto::Request", "vike_gatewayhub_client::proto::Response"],
};

/// The trade lease between the tradehub and the gatewayhub.
pub const TRADE_LEASE: Wire = Wire {
    name: "trade lease",
    hub: "gatewayhub",
    roots: &[
        "vike_gatewayhub_client::proto::trade::TradeUp",
        "vike_gatewayhub_client::proto::trade::TradeDown",
        "vike_gatewayhub_client::proto::trade::TradeBye",
    ],
};

/// The backtesthub's request and reply frames.
pub const BACKTESTHUB: Wire = Wire {
    name: "backtesthub",
    hub: "backtesthub",
    roots: &["vike_backtesthub_client::proto::Request", "vike_backtesthub_client::proto::Response"],
};

/// The backtesthub's strategy sandbox pipe (one build at both ends). `ChildRequest`'s arguments are its one
/// instantiation's, `crates/vike-backtesthub/src/strategy_sandbox.rs`'s `first`.
pub const BACKTEST_PIPE: Wire = Wire {
    name: "backtest sandbox pipe",
    hub: "",
    roots: &[
        "vike_backtesthub::strategy_sandbox::wire::ChildRequest<vike_backtesthub_client::proto::Request, String, \
         std::collections::BTreeMap<String, String>>",
        "vike_backtesthub::strategy_sandbox::wire::ChildFrame",
        "vike_backtesthub::strategy_sandbox::wire::StoreRead",
        "vike_backtesthub::strategy_sandbox::wire::ReadAnswerFrame<()>",
    ],
};

/// The backtesthub's study pipe (one build at both ends): its opening message, and the messages a study file and
/// its host exchange.
pub const STUDY_PIPE: Wire = Wire {
    name: "study pipe",
    hub: "",
    roots: &[
        "vike_backtesthub::study_sandbox::Open",
        "vike_user_research::file::wire::Start",
        "vike_user_research::file::wire::Call",
        "vike_user_research::file::wire::Finished",
        "vike_user_research::file::wire::SimAnswer",
        "vike_user_research::file::wire::Train",
        "vike_user_research::file::wire::Model",
        "vike_user_research::file::wire::Importance",
        "vike_user_research::file::wire::KnownPoint",
        "vike_user_research::file::wire::StoreRequest",
    ],
};

/// The strategy builder's request and reply messages.
pub const BUILDER: Wire = Wire {
    name: "builder",
    hub: "builder",
    roots: &["vike_strategy_builder::builder::Request", "vike_strategy_builder::builder::Response"],
};

/// The journal's record.
pub const JOURNAL: Wire =
    Wire { name: "journal", hub: "journal", roots: &["vike_journal::record::JournalRecord"] };

/// Every wire [`WRITER_SITES`] may name.
pub const WIRES: &[Wire] = &[
    HANDSHAKE,
    TRADEHUB,
    SANDBOX_PIPE,
    DATAHUB,
    EXECUTION_STREAM,
    MARKET_STREAM,
    GATEWAYHUB,
    TRADE_LEASE,
    BACKTESTHUB,
    BACKTEST_PIPE,
    STUDY_PIPE,
    BUILDER,
    JOURNAL,
];

/// What a file that calls a writer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// The roots of these wires.
    Roots(&'static [Wire]),
    /// No root of ours, for this reason.
    Out(&'static str),
}

const THE_WRITER: Writes =
    Writes::Out("the writer itself: generic over its payload, which each caller's row names");

/// One row per file that calls a frame, pipe or journal writer and is no test (the module doc), sorted by path.
pub const WRITER_SITES: &[(&str, Writes)] = &[
    (
        "crates/bridges/ctrader/src/transport/connection/mod.rs",
        Writes::Out(
            "a bridge's own framing: cTrader's length-prefixed protobuf, a function of the same name",
        ),
    ),
    ("crates/vike-accesshub/src/tunnel.rs", Writes::Roots(&[HANDSHAKE])),
    ("crates/vike-backtesthub-client/src/msgpack_body.rs", Writes::Roots(&[BACKTESTHUB])),
    ("crates/vike-backtesthub/src/backtesthub_server/connection.rs", Writes::Roots(&[BACKTESTHUB])),
    ("crates/vike-backtesthub/src/strategy_sandbox/pipe_store.rs", Writes::Roots(&[BACKTEST_PIPE])),
    ("crates/vike-backtesthub/src/strategy_sandbox/relay.rs", Writes::Roots(&[BACKTEST_PIPE])),
    ("crates/vike-backtesthub/src/strategy_sandbox/witness.rs", Writes::Roots(&[BACKTEST_PIPE])),
    ("crates/vike-backtesthub/src/study_sandbox.rs", Writes::Roots(&[STUDY_PIPE])),
    ("crates/vike-client/src/attach.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-cloud-tunnel/src/lib.rs", Writes::Roots(&[HANDSHAKE])),
    ("crates/vike-core/src/runtime/cold/broker_drain.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/closes.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/conditionals.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/denial_streaks.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/journal_records.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/moment.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/order_list.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/publish.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/rebalance.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/risk.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/submit.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/timers.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/watchdog_orders.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-core/src/runtime/cold/write_ahead.rs", Writes::Roots(&[JOURNAL])),
    (
        "crates/vike-datahub-client/src/execution_stream/names.rs",
        Writes::Roots(&[EXECUTION_STREAM]),
    ),
    ("crates/vike-datahub/src/execution_stream.rs", Writes::Roots(&[EXECUTION_STREAM])),
    ("crates/vike-datahub/src/instrument_lists.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-datahub/src/market_data/hub.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-datahub/src/server/connection.rs", Writes::Roots(&[DATAHUB, HANDSHAKE])),
    ("crates/vike-datahub/src/server/market_data.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-datahub/src/server/series_list.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-datahub/src/server/upload.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-datahub/src/strat/session.rs", Writes::Roots(&[DATAHUB])),
    ("crates/vike-gatewayhub-client/src/client.rs", Writes::Roots(&[GATEWAYHUB, HANDSHAKE])),
    ("crates/vike-gatewayhub-client/src/proto/compact.rs", Writes::Roots(&[GATEWAYHUB])),
    ("crates/vike-gatewayhub-client/src/trade/link.rs", Writes::Roots(&[TRADE_LEASE])),
    ("crates/vike-gatewayhub/src/server/trade.rs", Writes::Roots(&[TRADE_LEASE])),
    ("crates/vike-hub-protocol/src/child_pipe.rs", THE_WRITER),
    ("crates/vike-hub-protocol/src/conn.rs", Writes::Roots(&[HANDSHAKE])),
    ("crates/vike-hub-protocol/src/frame.rs", THE_WRITER),
    ("crates/vike-hub-protocol/src/handshake.rs", Writes::Roots(&[HANDSHAKE])),
    ("crates/vike-journal/src/writer/append.rs", Writes::Roots(&[JOURNAL])),
    ("crates/vike-market-stream/src/frame.rs", Writes::Roots(&[MARKET_STREAM])),
    ("crates/vike-market-stream/src/writer.rs", Writes::Roots(&[MARKET_STREAM])),
    (
        "crates/vike-store/src/datafusion_hist/delta.rs",
        Writes::Out("its own `encode_frame`: an arrow delta file's frame, no hub's wire"),
    ),
    ("crates/vike-strategy-builder/src/builder.rs", Writes::Roots(&[BUILDER])),
    ("crates/vike-strategy-builder/src/client.rs", Writes::Roots(&[BUILDER, HANDSHAKE])),
    ("crates/vike-tradehub-client/src/handshake.rs", Writes::Roots(&[TRADEHUB, HANDSHAKE])),
    ("crates/vike-tradehub-client/src/tradehub_control.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-tradehub-client/src/tradehub_handle.rs", Writes::Roots(&[TRADEHUB])),
    (
        "crates/vike-tradehub-core/src/remote_strategy/protocol/fixed.rs",
        Writes::Roots(&[SANDBOX_PIPE]),
    ),
    ("crates/vike-tradehub-core/src/remote_strategy/serve.rs", Writes::Roots(&[SANDBOX_PIPE])),
    ("crates/vike-tradehub-core/src/remote_strategy/supervisor.rs", Writes::Roots(&[SANDBOX_PIPE])),
    ("crates/vike-tradehub/src/execution_stream/link.rs", Writes::Roots(&[EXECUTION_STREAM])),
    ("crates/vike-tradehub/src/publish/projection.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-tradehub/src/server/observer_push.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-tradehub/src/server/session.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-tradehub/src/server/starting.rs", Writes::Roots(&[TRADEHUB])),
    ("crates/vike-trader/src/cmd/trade/write.rs", Writes::Roots(&[TRADEHUB])),
];

/// Every root type [`WRITER_SITES`] names, sorted, once each.
#[must_use]
pub fn roots() -> Vec<&'static str> {
    let mut roots: Vec<&str> = Vec::new();
    for (_, writes) in WRITER_SITES {
        if let Writes::Roots(wires) = writes {
            roots.extend(wires.iter().flat_map(|wire| wire.roots.iter().copied()));
        }
    }
    roots.sort_unstable();
    roots.dedup();
    roots
}

/// One hub's row of R5's bump check: the constant a change of its bytes must move (`version`: the file and the
/// constant's name) and its golden files (`goldens`: a directory and the file-name prefix of this hub's files in
/// it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bump {
    pub hub: &'static str,
    pub version: (&'static str, &'static str),
    pub goldens: &'static [(&'static str, &'static str)],
}

/// The hubs whose bytes carry a version (the module doc).
pub const BUMP_TABLE: &[Bump] = &[
    Bump {
        hub: "tradehub",
        version: ("crates/vike-tradehub-client/src/proto.rs", "NODE_PROTO_VERSION"),
        goldens: &[],
    },
    Bump {
        hub: "gatewayhub",
        version: ("crates/vike-gatewayhub-client/src/proto.rs", "GATEWAYHUB_PROTO_VERSION"),
        goldens: &[("fixtures/gatewayhub_wire/", "")],
    },
    Bump {
        hub: "datahub",
        version: ("crates/vike-datahub-client/src/proto.rs", "PROTO_VERSION"),
        goldens: &[("fixtures/datahub_wire/", "v1_"), ("fixtures/stream_wire/", "")],
    },
    Bump {
        hub: "backtesthub",
        version: ("crates/vike-backtesthub-client/src/proto.rs", "PROTO_VERSION"),
        goldens: &[("fixtures/datahub_wire/", "v7_")],
    },
    Bump {
        hub: "builder",
        version: ("crates/vike-strategy-builder/src/builder.rs", "PROTO_VERSION"),
        goldens: &[],
    },
    Bump {
        hub: "journal",
        version: ("crates/vike-journal/src/format.rs", "VERSION"),
        goldens: &[],
    },
];

/// One `wire_text` pin table: the file that declares it, the constant's name and the hub whose bytes its rows
/// describe ([`Wire::hub`]'s words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinSet {
    pub file: &'static str,
    pub table: &'static str,
    pub hub: &'static str,
}

/// Every pin table of the workspace (the gate fails a `(&str, &str)` table named `*_TEXT` that is missing here).
pub const PIN_SETS: &[PinSet] = &[
    PinSet {
        file: "crates/vike-backtesthub-client/tests/backtest_plane_wire_pin.rs",
        table: "BACKTESTHUB_TEXT",
        hub: "backtesthub",
    },
    PinSet {
        file: "crates/vike-backtesthub/src/strategy_sandbox_tests.rs",
        table: "BACKTEST_PIPE_TEXT",
        hub: "",
    },
    PinSet {
        file: "crates/vike-datahub-client/src/proto/wire_forms_tests.rs",
        table: "DATAHUB_TEXT",
        hub: "datahub",
    },
    PinSet {
        file: "crates/vike-datahub-client/tests/execution_stream_wire.rs",
        table: "EXECUTION_STREAM_TEXT",
        hub: "datahub",
    },
    PinSet {
        file: "crates/vike-gatewayhub-client/src/proto/compact_tests.rs",
        table: "COMPACT_TEXT",
        hub: "gatewayhub",
    },
    PinSet {
        file: "crates/vike-gatewayhub-client/tests/wire_tag_fixtures.rs",
        table: "GATEWAYHUB_TEXT",
        hub: "gatewayhub",
    },
    PinSet {
        file: "crates/vike-journal/src/codec_tests/journal_text.rs",
        table: "JOURNAL_TEXT",
        hub: "journal",
    },
    PinSet {
        file: "crates/vike-market-stream/tests/stream_tag_fixtures.rs",
        table: "STREAM_TEXT",
        hub: "datahub",
    },
    PinSet {
        file: "crates/vike-tradehub-client/src/proto_tests.rs",
        table: "TRADEHUB_TEXT",
        hub: "tradehub",
    },
    PinSet {
        file: "crates/vike-tradehub-core/src/remote_strategy_tests.rs",
        table: "SANDBOX_PIPE_TEXT",
        hub: "",
    },
];

/// The `(site, reason)` rows of the pin table `table` in `source` (a Rust file's text): every `("..", REASON)` pair
/// from the constant's name to its item's end, the reason as its last word (`DEBT`, `wire_text::USER`, a local
/// constant's name). `None` when `source` declares no such constant.
#[must_use]
pub fn pin_rows(source: &str, table: &str) -> Option<Vec<(String, String)>> {
    let tokens = crate::sdk::items::tokens(source)?;
    let at = (1..tokens.len()).find(|&i| tokens[i] == table && tokens[i - 1] == "const")?;
    let mut rows = Vec::new();
    let mut depth = 0i32;
    let mut i = at;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            ";" if depth == 0 => break,
            _ => {}
        }
        let literal = |token: &String| {
            token.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).map(str::to_string)
        };
        if tokens[i] == "("
            && tokens.get(i + 2).is_some_and(|comma| comma == ",")
            && let Some(site) = tokens.get(i + 1).and_then(literal)
        {
            let close = (i + 3..tokens.len()).find(|&j| tokens[j] == ")").unwrap_or(i + 3);
            let last = &tokens[close.saturating_sub(1)];
            let reason = if last == "," { &tokens[close.saturating_sub(2)] } else { last };
            rows.push((site, reason.clone()));
        }
        i += 1;
    }
    Some(rows)
}
