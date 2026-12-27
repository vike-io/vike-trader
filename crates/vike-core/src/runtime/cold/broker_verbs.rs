//! COLD: the inherent verbs of [`LiveBrokerState`], live-only, off the portable `OrderBroker` surface (a strategy calls
//! them on its `LiveBroker`, which derefs to the state): the order kinds (a protective, a trailing or a reduce-only
//! stop, a stop-limit, a take-profit, an attributed, a timed or a held order), the mass cancel, brackets, order lists,
//! ladders and combos. A usual run calls none of them. The verbs' contract is
//! `crates/vike-core/src/runtime/hot/broker_verbs.rs`'s `//!`; the role's root page
//! `crates/vike-core/src/runtime/broker/mod.rs`.

use vike_model::SymbolId;

use super::*;

impl LiveBrokerState {
    /// Arm a protective STOP in the core-owned ConditionalArms (`ConditionalArms::add_stop`). Checked per closed bar
    /// BEFORE `on_bar`; fires as a market through the gate, flagged
    /// `reduce_only` for what the position covers (`submit_fired`), plain for what can open. Only ONE
    /// stop closes a position: what the closes already in flight cover is opened plain instead, so of
    /// two stops of the position's size the first closes it and the second opens the opposite position.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_stop(&mut self, side: i32, qty: f64, price: f64) {
        self.buffer_past_submissions().order_emulation_arms.push(BufferedConditional {
            symbol: None,
            side,
            qty,
            price: Some(price),
            trail: None,
            limit_offset: None,
        });
    }

    /// Arm a TRAILING stop: the extreme seeds from
    /// the current mark at drain time; refused (surfaced in recent-events) without a mark.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_trailing(&mut self, side: i32, qty: f64, trail: f64) {
        self.buffer_past_submissions().order_emulation_arms.push(BufferedConditional {
            symbol: None,
            side,
            qty,
            price: None,
            trail: Some(trail),
            limit_offset: None,
        });
    }

    /// Arm a TRAILING-LIMIT stop in the core-owned book, as [`Self::submit_trailing`] arms its trailing
    /// stop (the extreme seeds from the mark at drain time; refused without one): it fires by the
    /// trailing law at its stop level P and releases a LIMIT at P − `limit_offset` for a sell, P +
    /// `limit_offset` for a buy, never a market. Plain, the stop twin's flagging at the fire included.
    /// `OrderBrokerSimulator::submit_trailing_limit` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_trailing_limit(&mut self, side: i32, qty: f64, trail: f64, limit_offset: f64) {
        self.buffer_past_submissions().order_emulation_arms.push(BufferedConditional {
            symbol: None,
            side,
            qty,
            price: None,
            trail: Some(trail),
            limit_offset: Some(limit_offset),
        });
    }

    /// Reduce-only TRAILING stop (live-only; not on the portable [`OrderBroker`] surface), the trailing twin
    /// of [`Self::submit_stop_reduce`]: `trail` behind the best price since `activation` was reached
    /// (`None`: since now), and with a `limit_offset` a trailing-LIMIT whose fire is a limit that far past
    /// its stop level. An ORDER through the capability row: a row that takes the kind reduce-only rests it
    /// natively, one that refuses it has the CORE hold it (its fire capped to the position), and a refusal
    /// reaches the strategy as an `OrderRejected` in the capability preflight's words. A trail that is not
    /// a finite number above zero, an activation not above zero or a negative offset is refused by the
    /// drain (`vike_model::order_terms_refusal`).
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_trailing_reduce(
        &mut self,
        side: i32,
        qty: f64,
        trail: f64,
        activation: Option<f64>,
        limit_offset: Option<f64>,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            symbol: None,
            side,
            qty,
            order_type: if limit_offset.is_some() {
                vike_model::OrderType::TrailingLimit
            } else {
                vike_model::OrderType::Trailing
            },
            price: None,
            trigger: activation,
            reduce_only: true,
            time_in_force: vike_model::TimeInForce::Gtc,
            terms: Some(Box::new(BufferedSubmitTerms {
                trail: Some(trail),
                limit_offset,
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// Reduce-only market order (live-only concept; not on the portable [`OrderBroker`] surface).
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_market_reduce(&mut self, side: i32, qty: f64) {
        self.buffer().submissions.push(BufferedSubmit {
            symbol: None,
            side,
            qty,
            order_type: vike_model::OrderType::Market,
            price: None,
            trigger: None,
            reduce_only: true,
            time_in_force: vike_model::TimeInForce::Gtc,
            ..Default::default()
        });
    }

    /// Reduce-only STOP at `trigger` (live-only; not on the portable [`OrderBroker`] surface): it may only
    /// shrink the position it meets, so one that fires after the position was closed another way
    /// cannot OPEN a new one. Unlike [`LiveBrokerState::submit_stop`] (always the core's own book, a plain
    /// market at the cross) this goes through the order path as an operator's `--type stop
    /// --reduce-only` does: a venue whose capability row lists `stop` among its `reduce_only_kinds`
    /// rests a native reduce-only stop, one whose row refuses it (IG, polymarket) has the CORE hold it
    /// and fire a reduce-only market capped to the position, and a paper account's book holds it as
    /// the simulator does. A refusal reaches the strategy as an `OrderRejected` lifecycle event in the
    /// capability preflight's words; the core's own hold is said on the operator's ring only.
    /// `OrderBrokerSimulator::submit_stop_reduce` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_stop_reduce(&mut self, side: i32, qty: f64, trigger: f64) {
        self.buffer().submissions.push(BufferedSubmit {
            symbol: None,
            side,
            qty,
            order_type: vike_model::OrderType::Stop,
            price: None,
            trigger: Some(trigger),
            reduce_only: true,
            time_in_force: vike_model::TimeInForce::Gtc,
            ..Default::default()
        });
    }

    /// A STOP-LIMIT: once `trigger` trades it rests as a limit at `limit` (live-only; not on the portable
    /// [`OrderBroker`] surface, decision 0237's shape). It is an ORDER through the capability row, as
    /// [`LiveBrokerState::submit_stop_reduce`] is: a venue whose row lists `stop_limit` rests it natively, owned by
    /// the mount; a row that does not refuses it by name (`TRIGGER_UNSUPPORTED: kind=stop_limit venue=…`, an
    /// `OrderRejected` the strategy hears), never a plain stop or a market; a stated `paper` engine sends it to
    /// the simulator. A trigger or limit that is not a finite number above zero is refused by the drain
    /// (`vike_model::order_terms_refusal`) before anything is minted. Plain, not reduce-only.
    /// `OrderBrokerSimulator::submit_stop_limit` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_stop_limit(&mut self, side: i32, qty: f64, trigger: f64, limit: f64) {
        self.push_trigger_order(vike_model::OrderType::StopLimit, side, qty, trigger, Some(limit));
    }

    /// A TAKE-PROFIT (if-touched) at `trigger`: with a `limit` it rests as a limit there once touched
    /// (limit-if-touched), without one it is a market once touched (market-if-touched). Routed and refused
    /// exactly as [`LiveBrokerState::submit_stop_limit`]. Plain, not reduce-only. `OrderBrokerSimulator::submit_take_profit` is
    /// the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_take_profit(&mut self, side: i32, qty: f64, trigger: f64, limit: Option<f64>) {
        self.push_trigger_order(vike_model::OrderType::TakeProfit, side, qty, trigger, limit);
    }

    /// The one buffered row of the two trigger-kind verbs above: no id, on the mount's own symbol, `Gtc`.
    ///
    /// How often: once per stop-limit or take-profit a strategy submits; never on a usual run.
    fn push_trigger_order(
        &mut self,
        order_type: vike_model::OrderType,
        side: i32,
        qty: f64,
        trigger: f64,
        limit: Option<f64>,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            symbol: None,
            side,
            qty,
            order_type,
            price: limit,
            trigger: Some(trigger),
            reduce_only: false,
            time_in_force: vike_model::TimeInForce::Gtc,
            ..Default::default()
        });
    }

    /// A LIMIT with order ATTRIBUTES (all-or-none, sweep-to-fill, a discretionary amount: decision 0267),
    /// on the mount's own symbol, `Gtc`. An ORDER through the capability row in decision 0237's shape: a
    /// venue whose row lists every attribute it carries rests it natively, owned by the mount; any other
    /// refuses it BY NAME (`ATTRIBUTE_UNSUPPORTED: venue=… attribute=…`, an `OrderRejected` the strategy
    /// hears), never a plain limit. Terms `vike_model::attributes_refusal` refuses (a discretion that is not
    /// a finite number above zero) are a `Denied` from the drain. Live-only; `OrderBrokerSimulator::submit_limit_attributed`
    /// is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_limit_attributed(
        &mut self,
        side: i32,
        qty: f64,
        price: f64,
        attributes: vike_model::OrderAttributes,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            side,
            qty,
            order_type: vike_model::OrderType::Limit,
            price: Some(price),
            terms: Some(Box::new(BufferedSubmitTerms {
                attributes: Some(attributes),
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// A TRAILING TAKE-PROFIT (IB `TRAIL MIT`; with a `limit_offset`, `TRAIL LIT`): a sell tracks the lowest
    /// price since it rests and fires when the price rises `trail` off it, a buy mirrors it; the fire is a
    /// market, or a limit `limit_offset` past the trigger. Through the capability row as
    /// [`LiveBrokerState::submit_stop_limit`] is; `reduce_only`, a row that refuses the kind has the CORE hold it
    /// as the mount's own exit (its fire capped to the position, a limit fire only where the row takes a
    /// reduce-only limit). Not cover for a position (it closes a winner). Live-only;
    /// `OrderBrokerSimulator::submit_trailing_take_profit` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_trailing_take_profit(
        &mut self,
        side: i32,
        qty: f64,
        trail: f64,
        limit_offset: Option<f64>,
        reduce_only: bool,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            side,
            qty,
            order_type: vike_model::OrderType::TrailingTakeProfit,
            reduce_only,
            terms: Some(Box::new(BufferedSubmitTerms {
                trail: Some(trail),
                limit_offset,
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// A trailing order whose distance is `percent` of its extreme (above 0, below 100): `order_type` is one
    /// of the three trailing kinds, as `OrderBrokerSimulator::submit_trailing_percent` takes it (its backtest twin) — a
    /// `trailing` stop, a `trailing_limit` with its `limit_offset`, or a `trailing_take_profit` with an
    /// optional one — from `activation` once reached (`None`: from now; a trailing take-profit takes none).
    /// Any other kind, or terms the order-terms rule refuses, is a `Denied` from the drain. Through the
    /// capability row's `percent_trail_kinds` (a row that lists the kind there rests it natively; a price
    /// trail is [`LiveBrokerState::submit_trailing_reduce`]'s or [`LiveBrokerState::submit_trailing_take_profit`]'s);
    /// `reduce_only`, a row that refuses it has the CORE hold it. Live-only.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_trailing_percent(
        &mut self,
        order_type: vike_model::OrderType,
        side: i32,
        qty: f64,
        percent: f64,
        activation: Option<f64>,
        limit_offset: Option<f64>,
        reduce_only: bool,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            side,
            qty,
            order_type,
            trigger: activation,
            reduce_only,
            terms: Some(Box::new(BufferedSubmitTerms {
                limit_offset,
                trail_percent: Some(percent),
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// An ADJUSTABLE STOP at `trigger` (with a `limit`, a stop-limit): once the price reaches `adjust.at`
    /// it becomes `adjust.to` in place, once (another stop, a stop-limit, or a trailing stop: the auto
    /// trailing stop). Through the capability row (the attribute word `adjust`); `reduce_only`, a row that
    /// refuses it has the CORE hold it. Terms `vike_model::stop_adjust_refusal` refuses are a `Denied` from the
    /// drain. Live-only; `OrderBrokerSimulator::submit_stop_adjustable` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_stop_adjustable(
        &mut self,
        side: i32,
        qty: f64,
        trigger: f64,
        limit: Option<f64>,
        adjust: vike_model::OrderStopAdjust,
        reduce_only: bool,
    ) {
        self.buffer().submissions.push(BufferedSubmit {
            side,
            qty,
            order_type: if limit.is_some() {
                vike_model::OrderType::StopLimit
            } else {
                vike_model::OrderType::Stop
            },
            price: limit,
            trigger: Some(trigger),
            reduce_only,
            terms: Some(Box::new(BufferedSubmitTerms {
                adjust: Some(adjust),
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// A limit order with a LIFETIME other than the default `Gtc` (`Day`, `Ioc`, `Fok`, `PostOnly`; `Gtd`
    /// with its `gtd_expiry`, epoch ms). `symbol` as in [`vike_model::OrderBroker::place`]
    /// ([`SymbolId::OWN`] = this mount's own).
    ///
    /// The order goes through the core's preflight like any other: a lifetime the venue's capability row does
    /// not carry is refused BY NAME (`TIF_UNSUPPORTED: tif=… venue=…`, a terminal `OrderRejected` the strategy
    /// hears as `Rejected`), never sent as a plain GTC limit. Before that the drain refuses, as a `Denied`, a `Gtd`
    /// with no expiry or one not after the dispatch's `now` and an expiry on any other lifetime
    /// (`vike_model::lifetime_refusal`); how near a future expiry may be is the venue's bridge's question
    /// (binance's perp lane refuses one under ten minutes). Live-only: the simulator's
    /// twin is `OrderBrokerSimulator::submit_limit_post_only` (the one lifetime the backtest models).
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_limit_time_in_force(
        &mut self,
        symbol: SymbolId,
        side: i32,
        qty: f64,
        price: f64,
        tif: vike_model::TimeInForce,
        gtd_expiry: Option<i64>,
    ) {
        let symbol = self.key_of(symbol);
        self.buffer().submissions.push(BufferedSubmit {
            symbol,
            side,
            qty,
            order_type: vike_model::OrderType::Limit,
            price: Some(price),
            trigger: None,
            reduce_only: false,
            time_in_force: tif,
            terms: gtd_expiry.map(|e| {
                Box::new(BufferedSubmitTerms { gtd_expiry: Some(e), ..Default::default() })
            }),
            ..Default::default()
        });
    }

    /// A MARKET order the core HOLDS until `release` holds, then sends (a time release, and with a
    /// `vike_model::OrderReleasePrice` a conditional order). `symbol` as in [`vike_model::OrderBroker::place`].
    /// Held by the core and not the venue (`held_release.rs` in this crate): the capability row judges it
    /// now, the pre-trade gate at the release; it survives a restart; the strategy hears nothing until the
    /// venue answers the released order. A release not after the dispatch's `now` is refused by the drain
    /// (`vike_model::lifetime_refusal`) as a `Denied`. Live-only.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_market_at(
        &mut self,
        symbol: SymbolId,
        side: i32,
        qty: f64,
        release: vike_model::OrderRelease,
    ) {
        let symbol = self.key_of(symbol);
        self.buffer().submissions.push(BufferedSubmit {
            symbol,
            side,
            qty,
            order_type: vike_model::OrderType::Market,
            price: None,
            trigger: None,
            reduce_only: false,
            time_in_force: vike_model::TimeInForce::Gtc,
            terms: Some(Box::new(BufferedSubmitTerms {
                release: Some(release),
                ..Default::default()
            })),
            ..Default::default()
        });
    }

    /// A LIMIT order held until `release` holds, as [`LiveBrokerState::submit_market_at`], with the lifetime
    /// [`LiveBrokerState::submit_limit_time_in_force`] takes: a `Day` order's day starts at its release, a `Gtd` must
    /// expire after it, and one whose expiry passes while it is held expires instead of being sent.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_limit_at(
        &mut self,
        symbol: SymbolId,
        side: i32,
        qty: f64,
        price: f64,
        tif: vike_model::TimeInForce,
        gtd_expiry: Option<i64>,
        release: vike_model::OrderRelease,
    ) {
        self.submit_limit_time_in_force(symbol, side, qty, price, tif, gtd_expiry);
        if let Some(s) = self.buffer().submissions.last_mut() {
            s.terms.get_or_insert_with(Default::default).release = Some(release);
        }
    }

    /// A MAKER-ONLY limit order: it rests, or the venue REFUSES it (a terminal `OrderRejected` whose cause
    /// is `RejectCause::PostOnlyWouldCross`, or an `OrderCanceled` whose cause is `CancelCause::PostOnly`
    /// where the venue accepts then cancels) — it is never
    /// executed as a taker. A venue with no post-only order refuses it by name. See
    /// [`LiveBrokerState::submit_limit_time_in_force`].
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_limit_post_only(&mut self, symbol: SymbolId, side: i32, qty: f64, price: f64) {
        self.submit_limit_time_in_force(
            symbol,
            side,
            qty,
            price,
            vike_model::TimeInForce::PostOnly,
            None,
        );
    }

    /// Cancel ALL of this engine's live orders (pull-all-quotes) after the handler returns (HFT).
    /// Drained AFTER this call's submits/modifications.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn mass_cancel(&mut self) {
        *self.buffer_past_submissions().mass_cancel = true;
    }

    /// Submit a BRACKET (entry + protective stop-loss + take-profit).
    /// `entry_price` None = market entry. The runtime mints the three order client ids at drain time and wires
    /// the OTO/OCO contingency via [`vike_model::build_bracket`]; the exits are reduce-only,
    /// opposite-side, sized to `qty`.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_bracket(
        &mut self,
        side: i32,
        qty: f64,
        entry_price: Option<f64>,
        stop_loss: f64,
        take_profit: f64,
    ) {
        self.buffer_past_submissions().brackets.push(BufferedBracket {
            symbol: None,
            side,
            qty,
            entry_price,
            stop_loss,
            take_profit,
        });
    }

    /// Submit an ORDER LIST on the mount's own symbol: `legs` linked by index as
    /// `vike_model::OrderListLeg` states (OTO through `parent`, OCO or OUO through `contingency` and
    /// `linked`). The drain mints one order client id per leg and lowers the list
    /// as ONE `OrderIntent::OrderList` (decision 0254: every leg on the mount's one account); a leg's
    /// terms or lifetime the drain's rules refuse (`vike_model::order_terms_refusal`,
    /// `vike_model::lifetime_refusal`), or links `vike_model::build_order_list` cannot resolve, refuse
    /// the WHOLE list in words, before anything is minted (an inherent verb mints no id, so the refusal reaches the
    /// ring and `denied_orders`, no order event; `OrderBroker::place_group`'s list is heard under each leg's id).
    /// `OrderBrokerSimulator::submit_group` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_group(&mut self, legs: Vec<vike_model::OrderListLeg>) {
        self.buffer_past_submissions().order_lists.push(BufferedOrderList {
            legs: Ok(legs),
            ids: Vec::new(),
            labels: Vec::new(),
            symbol: None,
        });
    }

    /// Submit `a` and `b` as ONE-CANCELS-OTHER: the first fill of either cancels the other. Their own
    /// links are replaced (no parent, OCO, each linked to the other); the rest is
    /// [`Self::submit_group`]. `OrderBrokerSimulator::submit_oco` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_oco(&mut self, a: vike_model::OrderListLeg, b: vike_model::OrderListLeg) {
        let link = |mut leg: vike_model::OrderListLeg, other: usize| {
            leg.parent = None;
            leg.contingency = Some(vike_model::ContingencyType::Oco);
            leg.linked = vec![other];
            leg
        };
        self.submit_group(vec![link(a, 1), link(b, 0)]);
    }

    /// Submit a BRACKET LADDER: [`Self::submit_bracket`]'s entry and protective stop for the whole
    /// `qty`, and one reduce-only limit take-profit per target, the exits linked OUO
    /// (`vike_model::build_ladder`, whose refusal in words the mount hears as a `Denied`). The rest is
    /// [`Self::submit_group`]. `OrderBrokerSimulator::submit_ladder` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_ladder(
        &mut self,
        side: i32,
        qty: f64,
        entry_price: Option<f64>,
        stop_loss: f64,
        targets: Vec<vike_model::LadderTarget>,
    ) {
        // the drain stamps the venue and symbol; `build_ladder` only carries them, so these are placeholders
        let spec = vike_model::LadderSpec {
            venue: vike_model::Venue::Sim,
            symbol: vike_marketdata::Symbol::default(),
            side,
            qty,
            entry_price,
            stop_loss,
            targets,
            account: None,
        };
        let legs = vike_model::build_ladder(&spec).map(|list| list.legs);
        self.buffer_past_submissions().order_lists.push(BufferedOrderList {
            legs,
            ids: Vec::new(),
            labels: Vec::new(),
            symbol: None,
        });
    }

    /// Submit a COMBO on the mount's own account: `legs` (two or more, each an instrument and its SIGNED ratio,
    /// with its own limit when the combo is priced by its legs) traded as ONE order, `side` +1 buying it and -1
    /// selling it, `qty` combo units, `net_limit` the signed net per unit or `None` (a market combo, or one priced
    /// by its legs). The drain stamps the mount's venue, routes the combo by the mount
    /// (its one account, decision 0254, the bracket's way) and lowers it as ONE `OrderIntent::Combo`, whose one order client id
    /// the runtime mints; a combo `vike_model::OrderCombo::validate` refuses is refused WHOLE in its words (the ring,
    /// `denied_orders`: it minted no id, so no order event), before anything is minted. Whether its venue takes it is
    /// the core's verdict (`lower_combo`).
    /// `OrderBrokerSimulator::submit_combo` is the backtest twin.
    ///
    /// How often: once per call a strategy makes: a live-only verb, off the portable `OrderBroker` surface, which no
    /// usual run calls.
    pub fn submit_combo(
        &mut self,
        side: i32,
        qty: f64,
        legs: Vec<vike_model::OrderComboLeg>,
        net_limit: Option<f64>,
    ) {
        self.buffer_past_submissions().combos.push(BufferedCombo { side, qty, legs, net_limit });
    }
}
