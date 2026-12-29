//! The refusals both command-line programs (`vike-trader` and `vike-mcp`) make alike, declared once
//! (`vike_errors::error_enum!`, decision 0301) and shown through the macro's `rendered()`. Every
//! `RefusalClientOrderGate` is NOT SENT (each id's `outcome NotSent`): nothing left this box, and sending it again
//! changes nothing until the input does.

vike_errors::error_enum! {
    /// A backtest call both programs refuse before any run starts.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientBacktestCall with ids RefusalClientBacktestCallId {
        /// An inline strategy SOURCE (MCP's `script`, the CLI's `--script`): a strategy is a FILE under the
        /// strategies/ folder, named by the profile's `[strategy] file`. The source used to ride the profile as
        /// `[strategy.params].src`, which the run drops unread (`crates/vike-backtest/src/run/strategy_builder.rs`'s
        /// `rhai_overrides`), so the run went ahead on the file and said nothing. `argument` is the surface's own
        /// spelling of it.
        ScriptUnsupported { argument: &'static str } => "backtest.script_unsupported":
            "{argument} is no longer supported: put the strategy in a file under strategies/ and name it with \
             `[strategy] file`",
    }
}

vike_errors::error_enum! {
    /// An argument or flag a call names under the spelling it had before the 2026-11-24 naming pass (the strategy
    /// file is `strategy` / `--strategy` on every door, MCP's mount id `mount_id`). REFUSED naming the new one: never
    /// read as the new one (a symbol has one name, root `CLAUDE.md`) and never read as absent, where an explicit
    /// mount id would become the derived one in silence. Shown through the macro's `rendered()`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientRenamedArgument with ids RefusalClientRenamedArgumentId {
        /// `old` and `new` are the surface's own spellings (`--file` / `--strategy`, `file` / `strategy`).
        Renamed { old: &'static str, new: &'static str } => "call.argument_renamed":
            "`{old}` is now `{new}`: send it under its new name",
    }
}

vike_errors::error_enum! {
    /// An order or a node command THIS BOX refuses before its first byte: NOT SENT (decision 0303). Decided once,
    /// by `crate::order_gate::judge` (and, for a pinned id, `crate::verbs::order_client_id_refusal`), for both
    /// doors; each door adds only its own tail after the rendered line.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalClientOrderGate with ids RefusalClientOrderGateId {
        OverMaxNotional { notional: f64, max: f64 } => outcome NotSent, "order.edge.over_max_notional":
            "not sent: notional {notional} is over this box's policy.order_value_max {max}; nothing went to \
             the node",
        VenueBlank => outcome NotSent, "order.edge.venue_blank":
            "not sent: the command names no venue, so the node would apply it to whichever book it runs first",
        VenueNotMounted { venue: String, mounted: String } => outcome NotSent, "order.edge.venue_not_mounted":
            "not sent: venue `{venue}` is not mounted on the node, which mounts: {mounted}",
        AccountNotMounted { venue: String, account: String, mounted: String }
            => outcome NotSent, "order.edge.account_not_mounted":
            "not sent: account `{account}` of venue `{venue}` is not mounted on the node, which mounts: {mounted}",
        /// `sentence` is `vike_tradehub_client::wire::names_no_account_refusal`'s, the node's and the desktop's
        /// one wording (decision 0254).
        BareVenueOfSeveralAccounts { sentence: String } => outcome NotSent, "order.edge.bare_venue_of_several_accounts":
            "{sentence}",
        /// `why` is `vike_tradehub_client::venue_routing::venue_routing_verdict`'s reason, the desktop's too.
        NodeDoesNotRoute { why: String } => outcome NotSent, "order.edge.node_does_not_route":
            "not sent: {why}",
        BareSubmitToOlderNode { venue: String } => outcome NotSent, "order.edge.bare_submit_to_older_node":
            "not sent: this node predates the one-account rule (no `one-account-venue`); on venue `{venue}` of \
             several accounts it would answer accepted and place nothing. Name the account",
        /// `charset` is always `crate::verbs::ORDER_CLIENT_ID_CHARSET` (a template holds only field holes).
        OrderClientIdCharset { id: String, charset: &'static str }
            => outcome NotSent, "order.edge.order_client_id_charset":
            "{id:?} is not a usable order_client_id: it must be {charset} (the strictest charset every venue \
             accepts)",
        /// A bracket's pinned id that is no group stem (`vike_model::orders::client_id::OrderClientIdStem::given`): the
        /// core would refuse the bracket whole only after the node's answer.
        BracketStemShape { id: String } => outcome NotSent, "order.edge.bracket_stem_shape":
            "{id:?} is not a bracket's group stem: a bracket's order client id is the stem its first send showed \
             (a v2 order client id through its unique part, `group=<stem>` in the CLI's preview), from which the \
             node derives the three legs' ids",
    }
}

vike_errors::error_enum! {
    /// A built submit's terms, refused by the one rule both doors judge a submit by after
    /// `crate::verbs::unsizeable_submit_refusal` (`crate::verbs::submit_rules_refusal`, its variants in the order they
    /// bite), or its peg anchor's word (`crate::verbs::peg_of_word`, the last variant). Each `why` is the `vike_model` rule's own refusal
    /// (a `vike_model::RefusalOrderTerms`), the rule the node's door applies again, and its variant `carries` it: a
    /// door brackets the rule's own id (`order.terms.*`, the owner's B2), its `shown_id()`. NOT SENT.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalClientSubmitRule with ids RefusalClientSubmitRuleId {
        /// A trail on a kind that does not trail: the node's paper book would lower it as a trailing stop.
        TrailOffKind { kind: String, trail: f64 } => "order.submit.trail_off_kind":
            "a trail belongs to a trailing, trailing_limit or trailing_take_profit order; this {kind} order states \
             {trail}",
        /// Its prices for its kind (`vike_model::order_terms_refusal`).
        Terms { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.terms": "{why}",
        /// Its display quantity (`vike_model::display_refusal`).
        Display { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.display": "{why}",
        /// A limit's attributes (`vike_model::attributes_refusal`).
        Attributes { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.attributes": "{why}",
        /// A stop's adjustment (`vike_model::stop_adjust_refusal`).
        StopAdjust { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.stop_adjust": "{why}",
        /// Its lifetime and a `gtd` expiry (`vike_model::lifetime_refusal`).
        Lifetime { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.lifetime": "{why}",
        /// Its release moment, with that lifetime (`vike_model::lifetime_refusal` over the release).
        Release { why: vike_model::RefusalOrderTerms } => carries why, "order.submit.release": "{why}",
        /// A peg anchor word that names none of the four, in any case. `accepted` is
        /// `vike_model::OrderPegAnchor::accepted_words`.
        PegAnchor { word: String, accepted: String } => "order.submit.peg_anchor":
            "{word:?} is not a peg anchor: expected one of {accepted} (any case)",
    }
}

vike_errors::error_enum! {
    /// A modify both doors refuse before anything is sent (`crate::verbs::modify_of`). NOT SENT.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RefusalClientModify with ids RefusalClientModifyId {
        /// No new qty, price or trigger price: a modify that changes nothing is an authoring mistake, not a command.
        NothingToChange => "order.modify.nothing_to_change":
            "nothing to change: a modify names a new qty, a new price or a new trigger price, at least one",
    }
}

vike_errors::error_enum! {
    /// No tradehub to dial: no `--node` and no `config.node_addr` row (`crate::resolved::node_dial_address`, every
    /// node-facing door's one ladder). NOT SENT: nothing was dialled.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientNodeAddress with ids RefusalClientNodeAddressId {
        Unset => "dial.node.unset":
            "no vike-tradehub to dial: no --node <host:port> was given and this box's config.node_addr row is not \
             set. `vike-trader backend connect` attaches this box to a node and writes the row (or `vike-trader config \
             set config.node_addr HOST:PORT`)",
    }
}

vike_errors::error_enum! {
    /// An order list whose protective leg is not named exactly one way, refused by the one builder both doors call
    /// (`crate::verbs`' `oco_list`, `oto_list`, `ladder_list`) before anything is sent. A trailing leg trails by a
    /// distance in price from the moment it is live and takes no limit: the list leg carries no limit offset.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RefusalClientOrderList with ids RefusalClientOrderListId {
        OcoStopLeg => "order.list.oco_stop_leg":
            "an OCO's second leg is exactly one of a stop at its trigger (a stop-limit with its limit too) or a \
             trailing stop by its trail; a trailing stop takes no limit",
        OtoOneExit => "order.list.oto_one_exit":
            "an OTO names exactly one exit: a stop at its trigger, a limit at its price or a trailing stop by its trail",
        LadderStopLeg => "order.list.ladder_stop_leg":
            "a ladder names exactly one protective leg for its whole size: a stop-loss at its trigger or a trailing \
             stop by its trail",
    }
}

vike_errors::error_enum! {
    /// A tool name the MCP door served before the 2026-11-24 naming pass (`crates/vike-mcp/src/refusals.rs`'s
    /// `RENAMED_TOOLS`: `modify` is `modify_order`, `market_exit` is `close_all`). REFUSED naming the new one, on a
    /// call and on `--deny-tool` alike: never an alias, and never "unknown tool", which would tell an agent the
    /// operation is gone. Declared here, beside the other door's spellings, so the workspace's `refusals.json`
    /// walks it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientRenamedTool with ids RefusalClientRenamedToolId {
        /// `was` is the name the call used, `now` the name the server serves that tool under.
        Renamed { was: &'static str, now: &'static str } => "mcp.tool.renamed":
            "the tool `{was}` is now `{now}`: use the new name",
    }
}

vike_errors::error_enum! {
    /// A `profile_template` call (the MCP door's read of the published backtest-profile schema) naming no table of
    /// the profile. Declared here, beside the other door's refusals, so the workspace's `refusals.json` walks it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientProfileTemplate with ids RefusalClientProfileTemplateId {
        /// `tables` is every table's name, in the schema's order, the top level spelled `""`.
        UnknownTable { table: String, tables: String } => "mcp.profile_template.unknown_table":
            "the backtest profile has no table `{table}`; its tables are: {tables}",
    }
}

vike_errors::error_enum! {
    /// An indicator listing (`vike-trader indicators`; MCP's `list_indicators`, narrowing the backtesthub's strategy
    /// catalogue) naming what the Rhai host cannot call. The rows' miss is `vike_rhai::indicator_rows`'s typed answer
    /// (`find_bound`, `filter_by_category`, the catalogue's `held_back`); both doors word it here, once.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientIndicatorList with ids RefusalClientIndicatorListId {
        /// A real registry indicator the host binds under no spelling; `why` is the host's own reason.
        NotCallable { name: String, why: String } => "indicators.not_callable":
            "'{name}' is a vike-indicators indicator a Rhai script cannot call: {why}",
        /// No indicator of the registry, and none of the user's own, has the name.
        NoSuchIndicator { name: String } => "indicators.no_such_indicator":
            "no indicator named '{name}'",
        /// `known` is every category the bound indicators have, sorted.
        NoSuchCategory { category: String, known: String } => "indicators.no_such_category":
            "no category '{category}' — this build has: {known}",
    }
}

impl RefusalClientIndicatorList {
    /// `vike_rhai::indicator_rows::find_bound`'s miss of `name`: `why` the host's reason a real indicator is held
    /// back, `None` no indicator of that name.
    #[must_use]
    pub fn missed(name: &str, why: Option<&str>) -> Self {
        let name = name.trim().to_string();
        match why {
            Some(why) => RefusalClientIndicatorList::NotCallable { name, why: why.to_string() },
            None => RefusalClientIndicatorList::NoSuchIndicator { name },
        }
    }
}

vike_errors::error_enum! {
    /// A background run of the MCP door: a run tool called with `background: true`, a JOB of the backtest daemon,
    /// then `run_status` and `cancel_run` by its run id (`crates/vike-mcp/src/backtest_tools.rs`'s
    /// `start_in_the_background`), and `read_trades`, a summarized run's trades page by page. The CLI has none (a
    /// command runs in its shell); declared here, beside `RefusalClientRenamedTool`, so the workspace's
    /// `refusals.json` walks it. An id the daemon does not hold is ITS refusal (`backtest.job.unknown`), passed
    /// through.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientBackgroundRun with ids RefusalClientBackgroundRunId {
        /// `background` is no boolean; `got` is the JSON value the call sent.
        NotABoolean { got: String } => "mcp.run.background_not_a_boolean":
            "`background` must be true or false, got {got}",
        /// `run_status` or `cancel_run` (`tool`) named no run: no `run_id`, or one that is no text.
        NoRunId { tool: &'static str } => "mcp.run.no_run_id":
            "{tool} requires a `run_id` string argument: the id a `background: true` call answered",
        /// A `run_id` that is no `<tool>:<job id>` of a run tool, so no daemon is asked.
        NotARunId { run_id: String } => "mcp.run.not_a_run_id":
            "{run_id:?} is no run id a `background: true` call answered: one reads `<tool>:<job id>`, the tool \
             run_backtest, run_sweep or run_walk_forward. Nothing was asked of the backtest daemon",
        /// `build_strategy_file` with `background: true`: a build is no job of the daemon (it waits on cargo there),
        /// so nothing would keep its answer for `run_status`.
        BuildInTheForegroundOnly => "mcp.run.build_in_the_foreground_only":
            "build_strategy_file runs in the foreground only: a build is no job of the backtest daemon, so nothing \
             would keep its answer for run_status. Call it without `background`. Nothing was built",
        /// `run_walk_forward` with `background: true` and `include_curve: true`: no argument of a background run is
        /// kept, so `run_status` cannot add the curve to the job's answer.
        CurveInTheForegroundOnly => "mcp.run.curve_in_the_foreground_only":
            "`include_curve: true` is answered in the foreground only: a background run keeps none of its arguments, \
             so run_status could not add the curve. Call run_walk_forward without `background`, or without \
             `include_curve`. Nothing was started",
        /// `read_trades` named no run: no `run`, or one that is no text.
        NoRun => "mcp.run.no_run":
            "read_trades requires a `run` string argument: the `summary.run` a run_backtest answered",
        /// `read_trades`' `page` or `page_size` (`argument`) is no whole number of 0 or more; `got` is the JSON value
        /// the call sent.
        PageNotANumber { argument: &'static str, got: String } => "mcp.run.page_not_a_number":
            "read_trades: `{argument}` must be a whole number of 0 or more, got {got}",
    }
}

vike_errors::error_enum! {
    /// A preview token a confirming call of the MCP door presented and the gate refused, nothing done
    /// (`crates/vike-mcp/src/preview.rs`'s `PendingPreviews`). `tool` names the tool to call again for a fresh
    /// preview. Declared here, beside `RefusalClientRenamedTool`, so the workspace's `refusals.json` walks it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientPreviewToken with ids RefusalClientPreviewTokenId {
        Unknown { token: String, tool: &'static str } => "mcp.preview.token_unknown":
            "preview_token {token:?} is unknown or already used: a token fires at most once. Nothing was done. \
             Call {tool} WITHOUT `confirm` for a fresh preview, then confirm with the `preview_token` it returns.",
        /// `window_s` is the server's `PREVIEW_WINDOW`.
        Expired { token: String, window_s: u64, tool: &'static str } => "mcp.preview.token_expired":
            "preview_token {token:?} EXPIRED (a preview stays confirmable for {window_s}s). Nothing was done. Call \
             {tool} WITHOUT `confirm` for a fresh preview.",
        /// The token was issued for another call: another tool, or the same tool with other arguments.
        Mismatch { tool: &'static str } => "mcp.preview.token_mismatch":
            "preview_token was issued for a DIFFERENT call, and a token is bound to what it previewed. Nothing was \
             done. Preview the {tool} call you intend, then confirm with THAT token.",
    }
}

vike_errors::error_enum! {
    /// A strategy-file tool of the MCP door (`read_strategy_file`, `save_strategy_file`, `build_strategy_file`:
    /// the backtest daemon's strategies/ folder, `crates/vike-mcp/src/strategy_files.rs`) refused before anything
    /// is written. The daemon's own refusals (a path outside the folder, a key-less daemon) come in its words.
    /// Declared here, beside `RefusalClientRenamedTool`, so the workspace's `refusals.json` walks it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientStrategyFile with ids RefusalClientStrategyFileId {
        /// `argument` (`file` or `text`) is absent or no text.
        NoArgument { tool: &'static str, argument: &'static str } => "mcp.strategy_file.no_argument":
            "{tool} requires a `{argument}` string argument",
        /// `sdk` is no SDK number; `got` is the JSON value the call sent.
        SdkNotANumber { got: String } => "mcp.strategy_file.sdk_not_a_number":
            "`sdk` must be a strategy SDK's number, a whole number of 0 or more, got {got}",
        /// `to` (the SDK `migrate_strategy_file` moves a text to) is no SDK number; `got` is the JSON value sent.
        TargetNotANumber { got: String } => "mcp.strategy_file.to_not_a_number":
            "`to` must be a strategy SDK's number, a whole number of 0 or more, got {got}",
        /// A confirmed save whose file no longer holds what its preview read (`then`), now `now`: someone saved
        /// there since, or the preview could not read the folder at all. Nothing was written, the token is spent.
        FolderMoved { file: String, then: String, now: String } => "mcp.strategy_file.folder_moved":
            "strategy file {file:?} is not what the preview showed: the preview read {then}, and the backtest \
             daemon's strategies/ folder now holds {now}. Nothing was saved, and the preview_token is spent: \
             preview again, read what it shows, then confirm.",
        /// A confirmed `save_home_file` or `delete_home_file` whose path no longer holds what its preview read
        /// (`then`), now `now`. Nothing was written or removed, the token is spent.
        HomeMoved { path: String, then: String, now: String } => "mcp.home_file.moved":
            "{path:?} is not what the preview showed: the preview read {then}, and your home on the backtest daemon \
             now holds {now}. Nothing was written or removed, and the preview_token is spent: preview again, read \
             what it shows, then confirm.",
    }
}

vike_errors::error_enum! {
    /// Why a hub dial has nothing to sign with: this box's device key was not read (decision 0288 item 8). Every door
    /// answers it from `crate::hubkeys::HubKeyring::absent_refusal` (`vike-trader` after its command's opening line,
    /// `vike-mcp` whole, the Telegram channel in its log), shown through the macro's `rendered()`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientDeviceKey with ids RefusalClientDeviceKeyId {
        /// No project above the working directory, so no settings database was read at all: the key may well
        /// exist, so the cure is where the program starts, never a new key.
        NoSettingsDirectory => "dial.device_key.no_settings_directory":
            "this box's device key could not be read: this program resolved no settings directory (no project \
             above its working directory), so it has no settings database to read. Start it from inside the \
             project folder, or set VIKE_SETTINGS_DIR.",
        /// The settings database holds no `device_key` row. `store` is its path, `state` whether the file is there,
        /// `cure` the hub protocol's one cure for where the node is (`vike_hub_protocol::conn::no_device_key_cure`).
        NotInStore { store: String, state: &'static str, cure: &'static str } => "dial.device_key.not_in_store":
            "this box's device key is not in its settings database ({store}: {state}). {cure}.",
    }
}

vike_errors::error_enum! {
    /// A connect target this build will not attach to. `vike-trader connect` and the desktop's Server line read a target
    /// through ONE parser (`crate::attach::target::parse_target`), so both refuse it there, in these words, before
    /// anything runs or is written. A web address (`https://…`) is the research cloud's door (row 11.3), which both
    /// reach through `crate::attach::cloud`; a field that takes an address line alone (the desktop's Access group)
    /// refuses it as [`Self::CloudNotAnAddressLine`]. The disconnect both run is refused here too.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientConnect with ids RefusalClientConnectId {
        CloudNotAnAddressLine => "connect.cloud.not_an_address_line":
            "a web address is the research cloud's door, not a server's address line: Connect takes it (the desktop's \
             Server line, or `vike-trader connect https://…`), and its access list is the site's; here give the \
             address line the server printed (`vikectl status`: user@host:/folder). Nothing was done.",
        /// A web address that is no door's: `why` is `vike_hub_protocol::device::door_base`'s rule in words.
        NotADoor { why: String } => "connect.cloud.not_a_door": "{why}. Nothing was done.",
        /// The cloud tunnel's record could not be written: the cloud tunnel runs only while it is there.
        CloudTunnelRecord { path: String, why: String } => "connect.cloud.tunnel_record":
            "could not write the cloud tunnel's record {path} ({why}): the cloud tunnel runs only while it is there. \
             Nothing was started.",
        /// The cloud tunnel did not come up: its port did not answer, or no hub greeted through it.
        CloudTunnelNotUp { door: String, why: String } => "connect.cloud.tunnel_not_up":
            "the cloud tunnel did not carry this computer's hub connections to {door} ({why}). Nothing was left \
             running.",
        /// A disconnect (`crate::attach::disconnect`) could not run `pkill`, which closes the ssh tunnel on every box
        /// but Windows.
        DisconnectNoPkill { why: String } => "connect.disconnect.no_pkill":
            "could not run `pkill` to close the tunnel: {why}",
        /// The ssh connect's proof (`crate::attach::hub_answers::hubs_verify`): a hub answered and refused this
        /// device's key, which no "not running" ever is.
        HubsKeyRefused { key_id: String } => "connect.hubs.key_refused":
            "the server refused this device's key {key_id}: its access list does not admit it (never registered, or \
             revoked). `vike-trader backend connect HOST --server-project DIR` registers it, or its owner sends a \
             new invitation.",
        /// The ssh connect's proof: none of the three hubs answered. `tradehub` is its dial, `why` its call's error.
        HubsNoneAnswered { tradehub: String, why: String } => outcome NotNow, "connect.hubs.none_answered":
            "no hub answered (the tradehub at {tradehub}: {why}). The tunnel may be up while no hub runs on the \
             server: start its hubs and connect again.",
        /// `target` is the text as typed, trimmed: an ssh destination, never a value.
        NotAnSshHost { target: String } => "connect.target.not_an_ssh_host":
            "'{target}' is not an ssh host: give the address line the server printed (`vikectl status`: \
             user@host:/folder), or a host your ssh logs in to",
        NotAnAddressLine => "connect.target.not_an_address_line":
            "the address line is user@host:/folder, as `vikectl install` or `vikectl status` prints it on the server",
        HostNotSsh => "connect.target.host_not_ssh":
            "the address line is user@host:/folder, as `vikectl install` or `vikectl status` prints it on the \
             server: the part before ':' is not an ssh host",
        FolderNotPlain => "connect.target.folder_not_plain":
            "the address line is user@host:/folder, as `vikectl install` or `vikectl status` prints it on the \
             server: the folder after ':' is not an absolute path of plain characters",
    }
}

vike_errors::error_enum! {
    /// A refusal of a cloud connect (`crate::attach::cloud`, the research-cloud plan's row 11.3), which `vike-trader
    /// connect https://…` and the desktop's Server line both run. Each id is the one `vike-trader` published while the
    /// body was its own (`cli.cloud.*`): the ids moved down with it, unchanged.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalClientCloud with ids RefusalClientCloudId {
        /// This program's own path, which the cloud tunnel and the registration run again, could not be read.
        OwnPath { why: String } => "cli.cloud.own_path": "could not find this program's own path: {why}",
        /// This program would not start again in its cloud-tunnel mode to register.
        TunnelNotRun { path: String, why: String } => "cli.cloud.tunnel_not_run": "could not run {path}: {why}",
        /// The registration did not reach the door.
        RegisterUnreached { door: String } => "cli.cloud.register_unreached":
            "the door at {door} was not reached to register this box (the registration's words are above)",
        /// The door refused the registration, or the person did not confirm it in time.
        RegisterRefused { door: String } => "cli.cloud.register_refused":
            "the door at {door} did not register this box (the registration's words are above). The cloud tunnel \
             stays up: connecting to {door} again registers anew.",
        /// The door refused this box's key through the cloud tunnel.
        Refused { door: String, why: String, key_id: String } => "cli.cloud.refused":
            "the door at {door} refused this box: {why}. Its device key id is {key_id}.",
        /// Nothing answered through the cloud tunnel.
        Unreached { door: String, why: String } => outcome NotNow, "cli.cloud.unreached":
            "nothing answered through the cloud tunnel: {why}. The door at {door} may be down or unreachable from \
             here.",
        /// The backtest hub answered something else than whom it works for.
        Answered { door: String, why: String } => "cli.cloud.answered":
            "the cloud at {door} answered, but not with this box's account: {why}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id is the contract and the text names the surface's own spelling.
    #[test]
    fn the_script_refusal_names_its_argument_under_its_id() {
        let refusal = RefusalClientBacktestCall::ScriptUnsupported { argument: "--script" };
        assert_eq!(refusal.id(), RefusalClientBacktestCallId::ScriptUnsupported);
        assert_eq!(
            refusal.rendered(),
            "error [backtest.script_unsupported]: --script is no longer supported: put the strategy in \
             a file under strategies/ and name it with `[strategy] file`"
        );
    }

    /// A renamed spelling is refused under its one id, naming both spellings.
    #[test]
    fn a_renamed_argument_names_its_new_spelling_under_its_id() {
        let refusal = RefusalClientRenamedArgument::Renamed { old: "--file", new: "--strategy" };
        assert_eq!(refusal.id(), RefusalClientRenamedArgumentId::Renamed);
        assert_eq!(
            vike_utility::errors::render_refusal(refusal.id().word(), &refusal),
            "error [call.argument_renamed]: `--file` is now `--strategy`: send it under its new name"
        );
    }
}
