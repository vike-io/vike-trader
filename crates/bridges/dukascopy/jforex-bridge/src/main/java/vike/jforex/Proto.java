package vike.jforex;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.PrintStream;

/**
 * The stdio protocol: parse Rust commands from stdin lines, write envelope lines to
 * stdout. ALL stdout writes go through one synchronized writer (spec: interleaved
 * thread writes must never corrupt a line — a corrupted line is a silently dropped
 * fill). stderr is for humans; never write protocol there.
 */
final class Proto {
    private final PrintStream out;

    Proto(PrintStream out) {
        this.out = out;
    }

    /** Parse a stdin line; null = unparseable/unknown (caller logs + skips, never exits).
     *  `cmd` must be a string primitive — `{"cmd":{...}}` or `{"cmd":123}` is null too. */
    static JsonObject parseCommand(String line) {
        try {
            var el = JsonParser.parseString(line);
            if (!el.isJsonObject()) return null;
            JsonObject obj = el.getAsJsonObject();
            var cmd = obj.get("command");
            if (cmd == null || !cmd.isJsonPrimitive() || !cmd.getAsJsonPrimitive().isString()) {
                return null;
            }
            return obj;
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** A numeric field of a stdin command, or {@code NaN} when it is absent or JSON null (serde omits a
     *  term the Rust side did not set, and a foreign writer may send null). */
    static double optionalDouble(JsonObject obj, String key) {
        var el = obj.get(key);
        if (el == null || el.isJsonNull() || !el.isJsonPrimitive()) return Double.NaN;
        try {
            return el.getAsDouble();
        } catch (RuntimeException e) {
            return Double.NaN;
        }
    }

    synchronized void writeLine(JsonObject envelope) {
        out.println(envelope); // Gson JsonObject#toString is compact single-line JSON
        out.flush();
    }

    /** The {@code symbols} array of a {@code subscribe} / {@code unsubscribe} command: the strings in it, in order;
     *  an absent key, a non-array and a non-string element contribute nothing (the dispatch never exits on bad input). */
    static java.util.List<String> symbols(JsonObject cmd) {
        java.util.List<String> out = new java.util.ArrayList<>();
        var el = cmd.get("symbols");
        if (el == null || !el.isJsonArray()) return out;
        for (var s : el.getAsJsonArray()) {
            if (s.isJsonPrimitive() && s.getAsJsonPrimitive().isString()) out.add(s.getAsString());
        }
        return out;
    }

    /** Capabilities this jar announces beyond the original protocol. The Rust client reads them from the READY
     *  line, so a client that needs one can refuse in words when talking to a jar that lacks it: "modify" = the
     *  {@code modify} command (a modify of a resting order, {@link StrategyBridge#handleModify}); "ticks" = the
     *  {@code subscribe} / {@code unsubscribe} commands and the {@code tick} envelope ({@link TickLane}); "tick-acks" =
     *  every symbol of a {@code subscribe} is answered with a {@code subscription} envelope ({@link #subscription}),
     *  so a client that reads the word may wait for the answer and one that does not never does; "adopt" = at start this
     *  jar adopts the orders the venue already lists (the label names the order_client_id), sends a {@code position}
     *  line per instrument and then ONE {@code adopted} census ({@link #adopted}), and answers a stop it is sent again
     *  with the take-over of the price the order already carries ({@link StrategyBridge#adoptOpenOrders}); "take-profit" = a
     *  reduce-only {@code limit} is the native take-profit of the open orders ({@link Protection#TAKE_PROFIT}), never a
     *  resting order that could open a position; "recon" = the {@code recon} command, answered with ONE {@code recon}
     *  envelope: what the venue lists now (every order with its stop-loss and take-profit) and the net position per
     *  instrument ({@link ReconSnapshot}, {@link StrategyBridge#handleRecon}), the node's reconcile client's only source;
     *  "terms" = at an instrument's first tick this jar writes a {@code terms}
     *  line with what the venue states about its amounts and price grid ({@link InstrumentTerms}), and a CFD is spelled
     *  with the SDK's slashed name on every line ({@link OrderMap#canonicalSymbol}); "trigger-entry" = a {@code stop_limit}
     *  and a {@code take_profit} are the venue's own conditional ENTRY orders ({@link TriggerEntry}: a stop or a limit
     *  command with a slippage), modified by {@code setOpenPrice(trigger, slippage)}, and the recon query names their kind
     *  ({@code order_type}). ONE line: the Rust tests read the words off the line that declares the array. */
    static final String[] FEATURES = {"modify", "ticks", "tick-acks", "adopt", "take-profit", "recon", "terms", "trigger-entry"};

    /** The READY line. {@code currency} is the account's currency code ({@code IAccount.getAccountCurrency()}); a
     *  null or blank one is OMITTED, never sent as a default, because the Rust side reads an absent key as "not
     *  stated" (and refuses a foreign-quoted pair for it), exactly as it reads a jar from before the field. */
    void ready(String account, double balance, String currency) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "ready");
        o.addProperty("account", account);
        o.addProperty("balance", balance);
        com.google.gson.JsonArray features = new com.google.gson.JsonArray();
        for (String f : FEATURES) features.add(f);
        o.add("features", features);
        if (currency != null && !currency.isBlank()) o.addProperty("currency", currency.trim());
        writeLine(o);
    }

    void fatal(String reason) {
        fatal(reason, null);
    }

    /**
     * {@link #fatal(String)} naming the class of the throwable it reports ({@code class}, additive: a reader that
     * does not know the field ignores it, and a fatal with no throwable sends none), so the Rust side tells a
     * failure to reach Dukascopy from a refusal by its type ({@code fatal_kind}), not by the JDK's words alone.
     */
    void fatal(String reason, String throwableClass) {
        fatal(reason, throwableClass, null, null);
    }

    /** {@code failure}: every attempt to fetch the platform descriptor (JNLP) missed, so the login step was never reached. */
    static final String FAILURE_DESCRIPTOR_UNREACHABLE = "descriptor_unreachable";
    /** {@code failure}: the SDK neither connected nor refused within the session poll. */
    static final String FAILURE_LOGIN_TIMED_OUT = "login_timed_out";
    /**
     * {@code failure}: the login threw; {@code class} and {@code message} say whether it reached a server. Sent by a jar
     * older than the two words below only: this one says which ({@code Bridge.reachedNoServer}).
     */
    static final String FAILURE_LOGIN_FAILED = "login_failed";
    /** {@code failure}: the login threw, and it or a cause of it is the JDK's failure of a socket that reached no server. */
    static final String FAILURE_LOGIN_UNREACHABLE = "login_unreachable";
    /** {@code failure}: the login threw, and nothing in its cause chain is a failure to reach a server (a refused login). */
    static final String FAILURE_LOGIN_REFUSED = "login_refused";

    /**
     * {@link #fatal(String, String)} naming what the start failure IS ({@code failure}, one of the {@code FAILURE_*}
     * words) and, for a login that threw, the throwable's own message ({@code message}): the Rust side
     * ({@code fatal_kind}) decides on these, never on the reason's words, which are for a person and may be reworded.
     * Additive: a reader that does not know a field ignores it, and a null one is not sent.
     */
    void fatal(String reason, String throwableClass, String failure, String message) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "fatal");
        o.addProperty("reason", reason);
        if (throwableClass != null) o.addProperty("class", throwableClass);
        if (failure != null) o.addProperty("failure", failure);
        if (message != null) o.addProperty("message", message);
        writeLine(o);
    }

    void event(JsonObject event) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "event");
        o.add("event", event);
        writeLine(o);
    }

    // --- canonical vt_model Event constructors (tag = "type") ---

    void orderAccepted(String orderClientId, String venueOrderId, long ts) {
        JsonObject e = evt("OrderAccepted", orderClientId, ts);
        e.addProperty("venue_order_id", venueOrderId);
        event(e);
    }

    void orderRejected(String orderClientId, String reason, long ts) {
        orderRejected(orderClientId, reason, ts, null);
    }

    /**
     * A refusal with a TYPED cause. {@code cause} is the Rust {@code RejectCause} in snake case
     * ({@link #CAUSE_NOTHING_TO_REDUCE}); {@code null} omits the key, which is every other rejection and every jar
     * from before it. An older node ignores the key; a newer node reading none types nothing.
     */
    void orderRejected(String orderClientId, String reason, long ts, String cause) {
        orderRejected(orderClientId, reason, ts, cause, null);
    }

    /**
     * {@link #orderRejected(String, String, long, String)} naming, for a refusal of this jar's OWN (a guard, a sentence
     * it wrote), which one ({@code code}, a {@code CODE_*} word the Rust side maps to its catalog id). {@code null}
     * omits the key: JForex's or the SDK's own words, which the Rust side relays as the venue's. Additive both ways.
     */
    void orderRejected(String orderClientId, String reason, long ts, String cause, String code) {
        JsonObject e = evt("OrderRejected", orderClientId, ts);
        e.addProperty("reason", reason);
        if (cause != null) e.addProperty("cause", cause);
        if (code != null) e.addProperty("code", code);
        event(e);
    }

    /** {@code RejectCause::NothingToReduce}: the venue holds nothing in the closing direction for a reduce-only close. */
    static final String CAUSE_NOTHING_TO_REDUCE = "nothing_to_reduce";

    /**
     * A terminal cancel: {@code reason} the sentence it always carried, {@code cause} WHY as a type (a {@code CANCEL_*}
     * word, the Rust {@code CancelCause} in snake case) and, for a refusal or a guard of this jar's own, {@code code}
     * which one (a {@code CODE_*} word, which the Rust side maps to its catalog id). {@code null} omits the key.
     * Additive: an older reader ignores both keys, and a line without them is a jar from before them (the Rust side
     * then reads the cancel's cause from its words, as it always did).
     */
    void orderCanceled(String orderClientId, String reason, long ts, String cause, String code) {
        JsonObject e = evt("OrderCanceled", orderClientId, ts);
        e.addProperty("reason", reason);
        if (cause != null) e.addProperty("cause", cause);
        if (code != null) e.addProperty("code", code);
        event(e);
    }

    /** {@code CancelCause::User}: the cancel the node sent took (JForex closed the pending order, or took the price off). */
    static final String CANCEL_USER = "user";
    /** {@code CancelCause::Venue}: JForex closed an order of ours that no request of ours closed, and named no reason. */
    static final String CANCEL_VENUE = "venue";
    /** {@code CancelCause::Oco}: the other protection on the same order fired and took this one with the order. */
    static final String CANCEL_OCO = "oco";
    /** {@code CancelCause::ReduceOnly}: the order a protection sat on was closed by something else: nothing is left to close. */
    static final String CANCEL_REDUCE_ONLY = "reduce_only";
    /** {@code CancelCause::Refused}: the venue refused an order the node holds accepted. No {@code code}: JForex's own
     *  words; a {@code code}: a refusal of the SDK this jar names. */
    static final String CANCEL_REFUSED = "refused";
    /** {@code CancelCause::Node}: this jar ended it by a guard of its own; the {@code code} says which. */
    static final String CANCEL_NODE = "node";

    /** {@code code} of a net-close whose every close leg the SDK refused ({@code IOrder.close} threw), with nothing
     *  else pending: Rust {@code dukascopy.order.net_close_no_leg}. */
    static final String CODE_NET_CLOSE_NO_LEG = "net_close_no_leg";
    /** {@code code} of a net-close's remainder order the SDK refused at its submit ({@code submitOrder} threw): Rust
     *  {@code dukascopy.order.net_remainder_submit_failed}. */
    static final String CODE_NET_REMAINDER_SUBMIT_FAILED = "net_remainder_submit_failed";
    /** {@code code} of a stop-loss or take-profit that could not be set on one of its orders (JForex or the SDK refused
     *  it, or the order closed): Rust {@code dukascopy.order.protection_not_set}. */
    static final String CODE_PROTECTION_NOT_SET = "protection_not_set";
    /** {@code code} of a stop-loss or take-profit whose change on one of its orders JForex answered neither way within the
     *  wait (this jar's bound ended it: {@code CANCEL_NODE} after another leg fired, else an orderRejected), so that
     *  order may hold the price: Rust {@code dukascopy.order.protection_unanswered}, outcome unknown (decision 0303). */
    static final String CODE_PROTECTION_UNANSWERED = "protection_unanswered";
    // The codes of this jar's own refusals (orderRejected, orderModifyRejected, orderCancelRejected); a stop-loss or
    // take-profit refused on one of its orders before any leg fired is CODE_PROTECTION_NOT_SET's orderRejected.
    /** {@code code} of an order naming an instrument the SDK does not know: Rust {@code dukascopy.order.unknown_instrument}. */
    static final String CODE_UNKNOWN_INSTRUMENT = "unknown_instrument";
    /** {@code code} of an order this jar does not wire (an order type it does not know, a stop or take-profit that is
     *  not reduce-only): Rust {@code dukascopy.order.not_wired}. */
    static final String CODE_NOT_WIRED = "not_wired";
    /** {@code code} of a quantity outside the venue's terms of the instrument ({@link OrderMap#termsViolation}): Rust
     *  {@code dukascopy.order.outside_terms}. */
    static final String CODE_OUTSIDE_TERMS = "outside_terms";
    /** {@code code} of a price or trigger that is not a positive number (on the instrument's grid): Rust
     *  {@code dukascopy.order.price_not_positive}. */
    static final String CODE_PRICE_NOT_POSITIVE = "price_not_positive";
    /** {@code code} of a stop-limit or if-touched order, or a move of one, the venue cannot hold as asked
     *  ({@link TriggerEntry}'s refusal): Rust {@code dukascopy.order.trigger_entry_refused}. */
    static final String CODE_TRIGGER_ENTRY_REFUSED = "trigger_entry_refused";
    /** {@code code} of a market order the net-position plan refuses whole ({@link NettingPlan}'s refusal): Rust
     *  {@code dukascopy.order.netting_refused}. */
    static final String CODE_NETTING_REFUSED = "netting_refused";
    /** {@code code} of a stop-loss or take-profit the open orders cannot carry as asked ({@link StopPlan}'s refusal):
     *  Rust {@code dukascopy.order.protection_plan_refused}. */
    static final String CODE_PROTECTION_PLAN_REFUSED = "protection_plan_refused";
    /** {@code code} of a cancel or a modify of an order this sidecar does not know: Rust
     *  {@code dukascopy.order.unknown_order}. */
    static final String CODE_UNKNOWN_ORDER = "unknown_order";
    /** {@code code} of a cancel or a modify of an order that no longer rests at the venue: Rust
     *  {@code dukascopy.order.not_resting}. */
    static final String CODE_NOT_RESTING = "not_resting";
    /** {@code code} of a modify that asks nothing this order can change (nothing named, a stop's size, a trigger an
     *  order does not have or moves by its price): Rust {@code dukascopy.modify.not_applicable}. */
    static final String CODE_MODIFY_NOT_APPLICABLE = "modify_not_applicable";

    /**
     * A modify JForex confirmed ({@code ORDER_CHANGED_OK}): the terms the order now holds. A term that was
     * not part of the modify is passed as {@code null} and OMITTED (serde reads a missing key as "unchanged").
     * {@code newQtyUnits} is the new TOTAL quantity in units (the engine's convention), not JForex millions.
     */
    void orderModified(String orderClientId, String venueOrderId, Double newQtyUnits, Double newPrice, long ts) {
        orderModified(orderClientId, venueOrderId, newQtyUnits, newPrice, null, ts);
    }

    /** {@link #orderModified(String, String, Double, Double, long)} with the TRIGGER a stop-limit or an if-touched
     *  order now holds ({@code new_trigger_price}; {@code null} omits it, the line every other modify writes). */
    void orderModified(String orderClientId, String venueOrderId, Double newQtyUnits, Double newPrice, Double newTrigger,
            long ts) {
        JsonObject e = evt("OrderModified", orderClientId, ts);
        if (venueOrderId != null) e.addProperty("venue_order_id", venueOrderId);
        if (newQtyUnits != null) e.addProperty("new_qty", newQtyUnits);
        if (newPrice != null) e.addProperty("new_price", newPrice);
        if (newTrigger != null) e.addProperty("new_trigger_price", newTrigger);
        event(e);
    }

    /** A modify that did not happen, in words. NON-terminal: the order keeps (or may keep) its terms. */
    void orderModifyRejected(String orderClientId, String reason, long ts) {
        orderModifyRejected(orderClientId, reason, ts, null);
    }

    /** {@link #orderModifyRejected(String, String, long)} naming, for a refusal of this jar's own, which one ({@code code},
     *  a {@code CODE_*} word); {@code null} omits the key: JForex's or the SDK's own words. */
    void orderModifyRejected(String orderClientId, String reason, long ts, String code) {
        JsonObject e = evt("OrderModifyRejected", orderClientId, ts);
        e.addProperty("reason", reason);
        if (code != null) e.addProperty("code", code);
        event(e);
    }

    /** A cancel that did not happen, in words. NON-terminal: the order keeps (or may keep) resting. */
    void orderCancelRejected(String orderClientId, String reason, long ts) {
        orderCancelRejected(orderClientId, reason, ts, null);
    }

    /** {@link #orderCancelRejected(String, String, long)} naming, for a refusal of this jar's own, which one ({@code code},
     *  a {@code CODE_*} word); {@code null} omits the key: JForex's or the SDK's own words. */
    void orderCancelRejected(String orderClientId, String reason, long ts, String code) {
        JsonObject e = evt("OrderCancelRejected", orderClientId, ts);
        e.addProperty("reason", reason);
        if (code != null) e.addProperty("code", code);
        event(e);
    }

    /** The {@link #unsettled} verb of a cancel. */
    static final String VERB_CANCEL = "cancel";
    /** The {@link #unsettled} verb of a modify. */
    static final String VERB_MODIFY = "modify";

    /**
     * A cancel or a modify whose OUTCOME JForex left OPEN (kind "unsettled", decision 0303): neither
     * {@code ORDER_CHANGED_OK} nor {@code ORDER_CHANGED_REJECTED} within {@code StrategyBridge.MODIFY_WAIT_MS}, and a read of
     * the order at the bound that cannot tell. Never a refusal: the Rust side answers it as an unknown outcome and reads
     * the venue, and JForex's late answer ({@code StrategyBridge.onMessage}) settles it. {@code newQtyUnits},
     * {@code newPrice} and {@code newTrigger} are what the unanswered change asked JForex for (a modify's; none for a
     * cancel), each omitted when null. Additive: an old Rust reader logs and skips the unknown kind.
     */
    void unsettled(String verb, String orderClientId, String reason, Double newQtyUnits, Double newPrice,
            Double newTrigger) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "unsettled");
        o.addProperty("verb", verb);
        o.addProperty("order_client_id", orderClientId);
        o.addProperty("reason", reason);
        if (newQtyUnits != null) o.addProperty("new_qty", newQtyUnits);
        if (newPrice != null) o.addProperty("new_price", newPrice);
        if (newTrigger != null) o.addProperty("new_trigger_price", newTrigger);
        writeLine(o);
    }

    /** One order of the {@link #adopted} census: what the venue lists of an order this sidecar found at its start. */
    record Adopted(String orderClientId, String orderId, String symbol, int side, String state, double amountUnits,
            double requestedUnits, double stopLoss, double takeProfit) {}

    /**
     * The adoption census (kind "adopted"), written ONCE per sidecar, right after its {@code ready} and its
     * {@code position} lines: every order of ours the venue listed at the start ({@code orders}, a label of ours
     * names the order client id) and how many it could not name ({@code foreign}: opened in the platform or by another tool,
     * left alone). It ends the start's position lines, so the client reads a symbol it got no line for as flat at the
     * venue. Additive: a client that reads none keeps the old behaviour, and only a jar that announced the "adopt"
     * feature sends it.
     */
    void adopted(java.util.List<Adopted> orders, int foreign) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "adopted");
        com.google.gson.JsonArray list = new com.google.gson.JsonArray();
        for (Adopted a : orders) {
            JsonObject e = new JsonObject();
            e.addProperty("order_client_id", a.orderClientId());
            e.addProperty("order_id", a.orderId());
            e.addProperty("symbol", a.symbol());
            e.addProperty("side", a.side());
            e.addProperty("state", a.state());
            e.addProperty("amount", a.amountUnits());
            e.addProperty("requested", a.requestedUnits());
            e.addProperty("stop_loss", a.stopLoss());
            e.addProperty("take_profit", a.takeProfit());
            list.add(e);
        }
        o.add("orders", list);
        o.addProperty("foreign", foreign);
        writeLine(o);
    }

    /**
     * Dual-publish contract (mirrors the crypto venue mappers): a fill emits BOTH the bare
     * FillEvent (the core Account folds it into position/PnL — it is the SOLE writer of
     * position/realized PnL, reached only via this lane) AND the wrapping OrderFilled/
     * OrderPartiallyFilled (the order FSM applies it), in that order, both carrying the same
     * fill. full=true -> OrderFilled wrap, else OrderPartiallyFilled. The two share the fill's
     * trade_id so the core's separate Account/FSM dedup sets each key correctly on a replay.
     */
    void orderFilled(boolean full, String orderClientId, JsonObject fill, long ts) {
        // Bare FillEvent lane: the event object IS the fill fields, tagged "FillEvent"
        // (the Event enum's wire tag for the bare-fill variant). deepCopy so tagging it
        // does not mutate the fill embedded in the wrap below.
        JsonObject bare = fill.deepCopy();
        bare.addProperty("type", "FillEvent");
        event(bare);
        // Wrapping lane: the order FSM.
        JsonObject e = evt(full ? "OrderFilled" : "OrderPartiallyFilled", orderClientId, ts);
        e.add("fill", fill);
        event(e);
    }

    /**
     * The venue-authoritative net position line (kind "position", netting-truth law A7): signed
     * size in UNITS + the signed-amount-weighted average entry of the remaining orders
     * ({@link NetPosition}). Emitted after every fill so the Rust side can re-anchor its blended
     * fold to the per-order attribution this venue actually realized. Additive: an old Rust
     * reader treats the unknown kind as an unparseable line and logs-and-skips.
     */
    void positionState(String symbol, double sizeUnits, double avgPx, long ts) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "position");
        o.addProperty("symbol", symbol);
        o.addProperty("size", sizeUnits);
        o.addProperty("average_price", avgPx);
        o.addProperty("timestamp", ts);
        writeLine(o);
    }

    /**
     * A live quote of an instrument the Rust side asked prices for (kind "tick"; the price lane, {@link TickLane}):
     * canonical symbol (EURUSD form), the best bid and ask, and the tick's OWN time in epoch ms. Additive: an old
     * Rust reader treats the unknown kind as an unparseable line and logs-and-skips, and this jar emits it only after
     * a {@code subscribe} command an old Rust never sends.
     */
    void tick(String symbol, double bid, double ask, long time) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "tick");
        o.addProperty("symbol", symbol);
        o.addProperty("bid", bid);
        o.addProperty("ask", ask);
        o.addProperty("time", time);
        writeLine(o);
    }

    /**
     * The answer to ONE symbol of a {@code subscribe} command (kind "subscription"; the price lane, {@link TickLane}):
     * {@code symbol} is the string the command carried, {@code ok} says the instrument is priced now, and a decline
     * carries its {@code reason} (an ack omits the key). Announced by the {@code tick-acks} feature word, so an old
     * Rust reader (which would log-and-skip the unknown kind) never has to wait for one.
     */
    void subscription(String symbol, boolean ok, String reason) {
        JsonObject o = new JsonObject();
        o.addProperty("kind", "subscription");
        o.addProperty("symbol", symbol);
        o.addProperty("ok", ok);
        if (reason != null && !reason.isEmpty()) o.addProperty("reason", reason);
        writeLine(o);
    }

    private static JsonObject evt(String type, String orderClientId, long ts) {
        JsonObject e = new JsonObject();
        e.addProperty("type", type);
        e.addProperty("order_client_id", orderClientId);
        e.addProperty("timestamp", ts);
        return e;
    }
}
