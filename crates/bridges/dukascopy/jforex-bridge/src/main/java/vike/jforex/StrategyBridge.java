package vike.jforex;

import com.dukascopy.api.IAccount;
import com.dukascopy.api.IBar;
import com.dukascopy.api.IContext;
import com.dukascopy.api.IEngine;
import com.dukascopy.api.IMessage;
import com.dukascopy.api.IOrder;
import com.dukascopy.api.IStrategy;
import com.dukascopy.api.Instrument;
import com.dukascopy.api.JFException;
import com.dukascopy.api.Period;
import com.dukascopy.api.ITick;
import com.google.gson.JsonObject;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.Deque;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

/**
 * The JForex strategy: executes commands (marshalled onto the strategy thread via
 * IContext.executeTask by Bridge) and maps IMessage callbacks to canonical events.
 *
 * Net-position emulation (spec): JForex is position-per-order — an opposite-side
 * market order would OPEN a hedged second position. So a submit that opposes an
 * existing FILLED order first closes it via IOrder.close(amount) and reports the
 * closing fill under the SUBMITTING order_client_id; any remainder becomes a fresh
 * order. Lifecycle contract when netting engages: a synthetic OrderAccepted goes out
 * first, every non-final close leg is OrderPartiallyFilled, and exactly ONE terminal
 * event per order client id ends the plan (final leg or remainder order's full fill).
 *
 * Fill accounting (C1): IOrder.getAmount() on a FILLED order is the CUMULATIVE filled
 * amount, but the core's OrderRecord.accumulate_fill adds last_qty as a PER-FILL
 * DELTA — so every emitted fill carries getAmount() minus the last reported cumulative
 * (tracked per order id in lastCumulativeAmount).
 */
public final class StrategyBridge implements IStrategy {
    /** A3 replay history window backdate: query order history from slightly before the disconnect
     *  so a fill right at the boundary is included (the delta guard dedups any overlap). */
    private static final long RECONNECT_HISTORY_SLACK_MS = 5 * 60 * 1000; // 5 min

    /** Oldest fill first, the id breaking a tie: the one order a net-close ({@link #handleSubmit}) and a stop-loss
     *  ({@code handleStop}) take the open orders in, as every venue that plans its own closes does (FIFO). The
     *  venue's {@code getOrders} order is not relied on. */
    static final Comparator<IOrder> OLDEST_FILL_FIRST = Comparator.comparingLong(IOrder::getFillTime)
            .thenComparing(IOrder::getId, Comparator.nullsLast(Comparator.<String>naturalOrder()));

    private final Proto proto;
    /** Written by the strategy thread in onStart, read by the stdin thread — volatile. */
    private volatile IContext context;
    private volatile IEngine engine;
    private final AtomicLong labelSeq = new AtomicLong();
    /** JForex order id -> submitting order_client_id. NOTE: the platform assigns
     *  IOrder.getId() ASYNCHRONOUSLY — it is null right after submitOrder returns
     *  (live-observed NPE on ConcurrentHashMap.put). Submission therefore keys by OUR
     *  label ({@link #labelOrderClientId}); onMessage backfills this map once the id exists. */
    private final Map<String, String> orderOrderClientId = new ConcurrentHashMap<>();
    /** Our order label -> submitting order_client_id (labels are ours, known at submit). */
    private final Map<String, String> labelOrderClientId = new ConcurrentHashMap<>();
    /** JForex order id -> per-order ENTRY fill sequence (trade_id dedup). Process-local: closing fills do NOT use
     *  it, because they reach orders from before this process ({@link OrderMap#closeTradeId}). */
    private final Map<String, Integer> fillSeq = new ConcurrentHashMap<>();
    /** JForex order id -> cumulative filled amount (millions) already reported (C1). */
    private final Map<String, Double> lastCumulativeAmount = new ConcurrentHashMap<>();
    /** JForex order id -> the last {@code IOrder.getCommission()} figure (account currency, NEGATIVE for a charge)
     *  a fill was reported against: a fill carries the charge since it, in the engine's sign, never the figure
     *  again. Seeded for an order from before this process ({@link #seedCommissionBaseline}). */
    private final Map<String, Double> lastCommission = new ConcurrentHashMap<>();
    /** Orders we asked to cancel (OPENED) — ORDER_CLOSE_OK => OrderCanceled. */
    private final Map<String, String> cancelRequested = new ConcurrentHashMap<>();
    /** Orders we asked to net-close (FILLED) -> FIFO of close intents (C3: a second
     *  opposing submit may target the same order before its ORDER_CLOSE_OK arrives —
     *  intents must queue, never overwrite). ORDER_CLOSE_OK pops the head. */
    private final Map<String, Deque<JsonObject>> closeRequested = new ConcurrentHashMap<>();
    /** order_client_id -> live JForex order (for cancel routing). */
    private final Map<String, IOrder> orderClientIdOrder = new ConcurrentHashMap<>();
    /** order client ids whose OrderAccepted already went out (synthetic net-accept or venue) —
     *  the remainder order's ORDER_SUBMIT_OK must not emit a second one (C2). */
    private final Set<String> acceptedSent = ConcurrentHashMap.newKeySet();
    /** order client id -> outstanding netting plan progress (C2). Strategy-thread only. */
    private final Map<String, NettingState> netting = new ConcurrentHashMap<>();

    /** Per-order-client-id netting progress: how many close legs are still awaiting ORDER_CLOSE_OK
     *  and whether a remainder order still has to fill. Terminal (OrderFilled) is
     *  emitted only when both reach zero/false — exactly one terminal per order client id. */
    private static final class NettingState {
        int legsOutstanding;
        boolean remainderPending;
    }

    /** The price lane: which instruments the Rust side asked quotes for (see {@link TickLane}). */
    private final TickLane ticks;

    /** Where the account's instrument list comes from ({@code IClient.getAvailableInstruments()}): set by {@link Bridge}
     *  before the strategy starts, read once in {@link #onStart}. {@code null} (a test's bridge, no client): no line. */
    private volatile java.util.function.Supplier<Set<Instrument>> available;

    public StrategyBridge(Proto proto) {
        this.proto = proto;
        this.ticks = new TickLane(proto);
    }

    /** The source of the account's instrument list, written once just before {@code ready} ({@link #writeInstrumentList}). */
    void listInstrumentsFrom(java.util.function.Supplier<Set<Instrument>> source) {
        this.available = source;
    }

    /** The {@code instruments} line ({@link InstrumentList}): the account's list as this login received it. Never fatal: a
     *  failure is said on stderr, and the Rust side then reads no list (every grid "not now", in words). */
    void writeInstrumentList() {
        java.util.function.Supplier<Set<Instrument>> source = available;
        if (source == null) return;
        try {
            proto.writeLine(InstrumentList.envelope(source.get()));
        } catch (RuntimeException e) {
            System.err.println("bridge: the account's instrument list could not be written: " + e);
        }
    }

    /**
     * The {@code subscribe} command: mark the instruments for the price lane and have the SDK subscribe them
     * WITHOUT waiting for the feed. {@link #handleSubmit} waits ({@code setSubscribedInstruments(.., true)}), and
     * that wait holds this thread, and every submit and cancel queued behind it, until the feed is live; a price
     * subscription must never delay an order, so its ticks simply arrive through {@link #onTick} whenever the
     * feed does. Every requested name is ANSWERED with a {@code subscription} envelope (ok, or declined with the
     * reason: unknown instrument, past the cap, the SDK refusing), which the Rust side waits for when this jar
     * announces {@code tick-acks}. Runs ON THE STRATEGY THREAD (Bridge marshals via context.executeTask).
     */
    void handleSubscribe(List<String> symbols) {
        TickLane.Wanted wanted = ticks.want(symbols);
        String sdkFailure = null;
        if (!wanted.marked.isEmpty()) {
            try {
                Set<Instrument> subscribed = new java.util.HashSet<>(context.getSubscribedInstruments());
                // The instruments the SDK did not hold are the ones this lane may give back on an unsubscribe.
                List<Instrument> fresh = new ArrayList<>();
                for (Instrument instrument : wanted.added()) {
                    if (!subscribed.contains(instrument)) fresh.add(instrument);
                }
                if (!fresh.isEmpty()) {
                    subscribed.addAll(fresh);
                    context.setSubscribedInstruments(subscribed, false);
                    ticks.owned(fresh);
                }
            } catch (RuntimeException e) {
                // The SDK would not subscribe them: they must not hold a place under the cap.
                ticks.drop(wanted.added());
                sdkFailure = "the SDK refused the subscription: " + e;
                System.err.println("bridge: subscribe failed for " + wanted.added() + ": " + e);
            }
        }
        // One answer per requested name, however it ended (a client that announced `tick-acks` waits for it).
        for (String symbol : wanted.marked.keySet()) {
            if (sdkFailure == null) proto.subscription(symbol, true, null);
            else proto.subscription(symbol, false, sdkFailure);
        }
        for (String symbol : wanted.already) proto.subscription(symbol, true, null);
        for (Map.Entry<String, String> declined : wanted.declined.entrySet()) {
            proto.subscription(declined.getKey(), false, declined.getValue());
        }
    }

    /** The {@code unsubscribe} command: stop forwarding the ticks, and give the SDK back the subscriptions this lane
     *  itself took for those instruments when no order needs them (see {@link TickLane}). Runs ON THE STRATEGY
     *  THREAD so it stays in order with {@link #handleSubscribe}. */
    void handleUnsubscribe(List<String> symbols) {
        List<Instrument> release = ticks.takeOwned(ticks.unwant(symbols));
        IContext ctx = this.context;
        IEngine eng = this.engine;
        if (release.isEmpty() || ctx == null || eng == null) return;
        try {
            Set<Instrument> subscribed = new java.util.HashSet<>(ctx.getSubscribedInstruments());
            boolean changed = false;
            for (Instrument instrument : release) {
                // An instrument with orders (resting, open or filled) keeps its subscription: JForex delivers their
                // messages only while it is subscribed, and the order path may have come to rely on this one.
                if (!eng.getOrders(instrument).isEmpty()) {
                    System.err.println("bridge: kept the SDK subscription of " + instrument + " (it has orders)");
                } else if (subscribed.remove(instrument)) {
                    changed = true;
                }
            }
            if (changed) ctx.setSubscribedInstruments(subscribed, false);
        } catch (JFException | RuntimeException e) {
            System.err.println("bridge: giving back the SDK subscription of " + release + " failed (kept): " + e);
        }
    }

    /**
     * After a RECONNECT (called by {@link Bridge}'s {@code onDisconnect} on the strategy thread): have the SDK
     * subscribe the price lane's instruments again. It is UNMEASURED whether the SDK keeps instrument subscriptions
     * across a reconnect; if it does not, the ticks would stop with no signal at all, and this puts them back. The set
     * handed to the SDK is the one it holds NOW plus the lane's, so nothing the order path holds is dropped. Never
     * throws: the order replay that follows must still run.
     */
    void reassertPriceSubscriptions() {
        List<Instrument> wanted = ticks.wanted();
        IContext ctx = this.context;
        if (wanted.isEmpty() || ctx == null) return;
        try {
            Set<Instrument> subscribed = new java.util.HashSet<>(ctx.getSubscribedInstruments());
            subscribed.addAll(wanted);
            ctx.setSubscribedInstruments(subscribed, false);
            System.err.println("bridge: re-subscribed the price lane's instruments after the reconnect: " + wanted);
        } catch (RuntimeException e) {
            System.err.println("bridge: re-subscribing the price lane's instruments after the reconnect failed: " + e);
        }
    }

    IContext context() {
        return context;
    }

    @Override
    public void onStart(IContext context) {
        this.context = context;
        this.engine = context.getEngine();
        IAccount account = context.getAccount();
        // The account's instrument list, just BEFORE `ready` (the one line the client takes before it: it moves no
        // order, and the start is then told it succeeded with the list in hand). It rides the login's own properties, so
        // writing it asks the venue nothing.
        writeInstrumentList();
        proto.ready(account.getAccountId(), account.getBalance(), accountCurrency(account));
        // After `ready` (the client drops every line before it) and before any command is served (a command is a task
        // on this same thread, queued behind this method): the new process takes up what the dead one left.
        adoptOpenOrders();
    }

    /** The sequence a partly filled order from before this process resumes its entry fills from: the dead process's
     *  count is unknown, so a number no real order reaches keeps the new trade ids apart from the old ones. */
    static final int ADOPTED_FILL_SEQ = 1_000_000;

    /**
     * A NEW sidecar knows nothing of the old one's orders (its label, order and fill maps are in-process), so before
     * this it could neither cancel nor modify an order the dead one placed, nor report its fill, nor hear its close,
     * and the position it built showed only as a loud disagreement at the next fill. At its start it now lists the
     * orders the VENUE holds ({@code engine.getOrders()}), takes up every one whose label is ours ({@link
     * OrderMap#orderClientIdOfLabel}: a label names the order_client_id it was made from) and leaves every other alone (an
     * order opened in the platform, another tool's: never touched, only counted).
     *
     * <p>Taking an order up is filling the maps the live process would have filled when it placed it:
     * label to order client id, order id to order client id, order client id to order (so a cancel or a modify finds it), the order client id as already
     * accepted (the venue's later message must not announce it a second time), the cumulative amount already filled
     * (the next fill reports only the DELTA), a fill sequence above anything the dead process reached (a partly filled
     * order must not re-mint a trade id the dead process reported), the commission figure it already carries (its
     * entry fee was reported by the process that filled it, see {@link #seedCommissionBaseline}), and the label
     * sequence above its own (a new label must not repeat a live one). The instruments are subscribed (an order's
     * messages arrive only while its instrument is), without waiting for the feed.
     *
     * <p>Then ONE {@code position} line per instrument the venue lists an order on (the venue's truth at the start:
     * the client re-anchors its fold against it, or says loudly that it cannot) and ONE {@code adopted} census (what
     * was taken up, each with the stop-loss and take-profit price it carries, and how many were foreign). The stop-loss
     * of an adopted order has no order_client_id here (the venue stores none): the Rust client, which knows its
     * resting stops, sends them again and {@link StopPlan} takes the price over.
     *
     * <p>Best effort and never fatal: a failure is logged, and what was not adopted stays as unknown as it was before.
     * Strategy thread only.
     */
    void adoptOpenOrders() {
        long ts = System.currentTimeMillis();
        List<Proto.Adopted> taken = new ArrayList<>();
        Set<Instrument> instruments = new java.util.LinkedHashSet<>();
        int foreign = 0;
        long maxSeq = 0;
        try {
            for (IOrder o : engine.getOrders()) {
                String id = o.getId();
                IOrder.State state = o.getState();
                if (id == null
                        || (state != IOrder.State.OPENED && state != IOrder.State.FILLED && state != IOrder.State.CREATED)) {
                    continue;
                }
                instruments.add(o.getInstrument());
                String label = o.getLabel();
                String orderClientId = OrderMap.orderClientIdOfLabel(label);
                if (orderClientId == null) {
                    foreign++;
                    continue;
                }
                labelOrderClientId.put(label, orderClientId);
                orderOrderClientId.put(id, orderClientId);
                orderClientIdOrder.putIfAbsent(orderClientId, o);
                acceptedSent.add(orderClientId);
                double amount = o.getAmount();
                if (amount > 0) {
                    lastCumulativeAmount.put(id, amount);
                    fillSeq.put(id, ADOPTED_FILL_SEQ);
                }
                double fee = o.getCommission();
                if (Double.isFinite(fee)) lastCommission.put(id, fee);
                maxSeq = Math.max(maxSeq, OrderMap.seqOfLabel(label));
                taken.add(new Proto.Adopted(orderClientId, id, OrderMap.canonicalSymbol(o.getInstrument()), o.isLong() ? 1 : -1,
                        state.name(), OrderMap.units(amount), OrderMap.units(o.getRequestedAmount()),
                        Math.max(o.getStopLossPrice(), 0.0), Math.max(o.getTakeProfitPrice(), 0.0)));
            }
        } catch (JFException | RuntimeException e) {
            // No census, no position lines: a census that is not whole would read as "flat" to the client.
            System.err.println("bridge: adopting the venue's open orders failed after " + taken.size()
                    + " order(s), so nothing is announced and the rest stays unknown: " + e);
            return;
        }
        if (maxSeq > labelSeq.get()) labelSeq.set(maxSeq);
        if (!instruments.isEmpty()) {
            try {
                Set<Instrument> subscribed = new java.util.HashSet<>(context.getSubscribedInstruments());
                if (subscribed.addAll(instruments)) context.setSubscribedInstruments(subscribed, false);
            } catch (RuntimeException e) {
                System.err.println("bridge: subscribing the instruments of the adopted orders failed: " + e);
            }
        }
        for (Instrument instrument : instruments) emitPositionState(instrument, ts);
        for (Proto.Adopted a : taken) {
            System.err.println("bridge: adopted order " + a.orderId() + " (order client id " + a.orderClientId() + ") " + a.symbol()
                    + " " + a.state() + " " + a.amountUnits() + "/" + a.requestedUnits() + " units, stop-loss "
                    + a.stopLoss() + ", take-profit " + a.takeProfit());
        }
        System.err.println("bridge: adoption done: " + taken.size() + " order(s) taken up, " + foreign
                + " foreign left alone, " + instruments.size() + " instrument(s)");
        proto.adopted(taken, foreign);
    }

    /**
     * The {@code recon} command: answer, as ONE {@code recon} envelope carrying {@code id}, what the VENUE lists now
     * ({@code engine.getOrders()}: every order in the state CREATED, OPENED or FILLED, with its stop-loss and
     * take-profit price) and the net position per instrument that has a FILLED order ({@link ReconSnapshot}). It
     * reads, it never changes: no label, no map, no order. A listing the SDK would not give is an {@code error}
     * envelope in words and never an empty list, which the node would read as a flat venue. Runs ON THE STRATEGY
     * THREAD (Bridge marshals via context.executeTask).
     */
    void handleRecon(long id) {
        IEngine eng = this.engine;
        if (eng == null) {
            proto.writeLine(ReconSnapshot.error(id, "the sidecar has no engine yet (it has not started)"));
            return;
        }
        List<ReconSnapshot.Row> rows = new ArrayList<>();
        try {
            for (IOrder o : eng.getOrders()) {
                IOrder.State state = o.getState();
                if (state != IOrder.State.OPENED && state != IOrder.State.FILLED && state != IOrder.State.CREATED) {
                    continue;
                }
                TriggerEntry.Kind kind = restingEntryKind(o);
                rows.add(new ReconSnapshot.Row(o.getId(), o.getLabel(), OrderMap.canonicalSymbol(o.getInstrument()),
                        o.isLong(), state.name(), o.getOrderCommand().name(), o.getAmount(), o.getRequestedAmount(),
                        o.getOpenPrice(), o.getStopLossPrice(), o.getTakeProfitPrice(), o.getCommission(),
                        o.getCreationTime(), o.getFillTime(), kind == null ? null : kind.orderType));
            }
        } catch (JFException | RuntimeException e) {
            System.err.println("bridge: the recon query could not read the venue's orders: " + e);
            proto.writeLine(ReconSnapshot.error(id, "the venue's orders could not be read: " + e));
            return;
        }
        com.google.gson.JsonObject answer = ReconSnapshot.answer(id, rows, System.currentTimeMillis());
        proto.writeLine(answer);
        // The venue's own list as this sidecar read it, on stderr (the gatewayhub's journal), only when it CHANGES: a pass
        // asks three times a minute. A live proof compares the node's books with it.
        String summary = ReconSnapshot.summary(answer);
        if (!summary.equals(lastReconSummary)) {
            lastReconSummary = summary;
            System.err.println("bridge: recon answer changed: " + summary);
        }
    }

    /** The last {@link ReconSnapshot#summary} printed (strategy thread only). */
    private String lastReconSummary = "";

    /**
     * The kind of a RESTING order of ours that is a conditional entry ({@link TriggerEntry#kindOf}), else null: a
     * FILLED order is a position whatever it was placed as, and an order whose label is not ours is never read as one
     * of ours. The comment is read only where it decides (a limit command).
     */
    static TriggerEntry.Kind restingEntryKind(IOrder o) {
        if (o.getState() == IOrder.State.FILLED || OrderMap.orderClientIdOfLabel(o.getLabel()) == null) return null;
        IEngine.OrderCommand command = o.getOrderCommand();
        boolean limitCommand = command == IEngine.OrderCommand.BUYLIMIT || command == IEngine.OrderCommand.SELLLIMIT;
        return TriggerEntry.kindOf(command, limitCommand ? o.getComment() : null, true);
    }

    /** The account's currency code ({@code IAccount.getAccountCurrency()}), or null when the SDK states none or
     *  throws: a failure here must never cost the READY handshake (the Rust side then refuses a foreign-quoted
     *  pair, which is the safe direction). */
    private static String accountCurrency(IAccount account) {
        try {
            com.dukascopy.api.ICurrency currency = account.getAccountCurrency();
            return currency == null ? null : currency.getCurrencyCode();
        } catch (RuntimeException e) {
            System.err.println("bridge: the account currency could not be read: " + e);
            return null;
        }
    }

    /** Instruments whose venue-stated trade terms were already logged (see {@link #logTerms}). */
    private final Set<Instrument> termsLogged = ConcurrentHashMap.newKeySet();

    /**
     * ONE stderr line per instrument, at its first tick: what the VENUE states about the amount (the SDK's own
     * defaults are "overridden in runtime after instrument subscription", so by the first tick these are the
     * venue's): the minimum, the increment, the maximum and the amount per contract. The stderr line is
     * DIAGNOSTIC: it reaches the gatewayhub's journal, never the protocol, and a failure here is swallowed, so it
     * can cost no event. It is what a drill reads to learn the unit of a metal's amount (the metal measurement plan)
     * and the real increment of the currency pairs. The same figures also go out as a {@code terms} protocol line
     * ({@link InstrumentTerms}), the one place the node reads a metal's or a CFD's terms from; a figure the SDK
     * changes after the instrument's first tick is not announced again until the next sidecar start.
     */
    private void logTerms(Instrument instrument) {
        if (!termsLogged.add(instrument)) return;
        try {
            System.err.println("bridge: venue terms " + instrument + " type=" + instrument.getType()
                    + " min_amount=" + instrument.getMinTradeAmount()
                    + " amount_increment=" + instrument.getTradeAmountIncrement()
                    + " max_amount=" + instrument.getMaxTradeAmount()
                    + " amount_per_contract=" + instrument.getAmountPerContract()
                    + " pip=" + instrument.getPipValue());
            // The same figures as a protocol line (feature word `terms`): the node admits a metal or a CFD on them,
            // so they are written BEFORE the tick that follows this call and the reader has them when it hears it.
            proto.writeLine(InstrumentTerms.of(instrument));
        } catch (RuntimeException e) {
            System.err.println("bridge: venue terms of " + instrument + " could not be read: " + e);
        }
    }

    /**
     * ONE stderr line with what the VENUE says about an order at a moment of the lifecycle ({@code where}): the
     * amount it holds (millions), the prices, and the profit/loss and commission in the ACCOUNT's currency. At a
     * net close this is the venue's own realized figure, the number a multi-currency drill compares the engine's
     * realized PnL with. DIAGNOSTIC ONLY (stderr, never the protocol); any failure is swallowed.
     */
    private void logVenueFigures(String where, IOrder order) {
        try {
            IContext ctx = this.context;
            String ccy = ctx == null ? null : accountCurrency(ctx.getAccount());
            System.err.println("bridge: venue figures [" + where + "] order=" + order.getId()
                    + " instrument=" + order.getInstrument() + " state=" + order.getState()
                    + " requested_m=" + order.getRequestedAmount() + " amount_m=" + order.getAmount()
                    + " open=" + order.getOpenPrice() + " close=" + order.getClosePrice()
                    + " account_currency=" + ccy
                    + " pl_account_ccy=" + order.getProfitLossInAccountCurrency()
                    + " pl_pips=" + order.getProfitLossInPips()
                    + " commission=" + order.getCommission()
                    + " account[" + (ctx == null ? "no context" : accountFigures(ctx.getAccount())) + "]");
        } catch (RuntimeException e) {
            System.err.println("bridge: venue figures [" + where + "] could not be read: " + e);
        }
    }

    /**
     * ONE stderr line with the venue's own words for a NOTIFICATION or an {@code ORDER_SUBMIT_OK}: the platform's
     * "Order ACCEPTED: ... LIMIT BUY ... IF ASK &lt;= P" line is the only place the venue states what it made of an
     * order (a limit with a slippage reads "MIT BUY ... @ LIMIT" P plus the slippage), because the SDK states no
     * slippage back.
     * What a drill reads to see how a plain limit and a conditional entry were taken. DIAGNOSTIC ONLY; never throws.
     */
    private static void logVenueMessage(IMessage message) {
        try {
            IMessage.Type type = message.getType();
            if (type != IMessage.Type.NOTIFICATION && type != IMessage.Type.ORDER_SUBMIT_OK) return;
            IOrder order = message.getOrder();
            System.err.println("bridge: venue message " + type
                    + (order == null ? "" : " order=" + order.getId() + " label=" + order.getLabel()) + ": "
                    + message.getContent());
        } catch (RuntimeException e) {
            System.err.println("bridge: a venue message could not be read: " + e);
        }
    }

    /**
     * The account's own money figures, for a drill to read beside an order's: {@code balance} is the previous
     * end-of-day balance (the vendor's words; it does not move within a day), {@code base_equity} is the equity
     * without open profit/loss (it does move at a realized close, and a commission is charged against it), and
     * {@code global} says which commission semantics {@code IOrder.getCommission} has. Updated by the platform
     * about every 5 seconds, so a figure read at a fill is the one BEFORE it. Never throws.
     */
    private static String accountFigures(IAccount account) {
        try {
            return "balance=" + account.getBalance() + " base_equity=" + account.getBaseEquity()
                    + " equity=" + account.getEquity() + " global=" + account.isGlobal();
        } catch (RuntimeException e) {
            return "unreadable: " + e;
        }
    }

    /** The last {@code balance} and {@code base_equity} {@link #onAccount} printed (platform thread only). */
    private double loggedBalance = Double.NaN;
    private double loggedBaseEquity = Double.NaN;

    /**
     * The commission the NEXT fill of `order` reports, in the ENGINE's sign (a charge is positive): what its
     * cumulative commission, which the venue states NEGATIVE for a charge, has fallen by since the last fill that
     * reported it ({@link OrderMap#commissionAdvance}). Consumed by exactly the fills that are emitted, so a
     * duplicate message that emits nothing leaves the figure for the real one. The figure read is the new
     * baseline whatever it was (a rise included), so a reset of the venue's accumulation is not held against a
     * later charge.
     */
    private double commissionToReport(IOrder order, String id) {
        double cumulative = order.getCommission();
        double charge = OrderMap.commissionAdvance(cumulative, lastCommission.getOrDefault(id, 0.0));
        if (Double.isFinite(cumulative)) lastCommission.put(id, cumulative);
        return charge;
    }

    /**
     * An order this process did not fill (it is listed at the venue from before the sidecar started) has had its
     * ENTRY fee reported by the process that filled it, so the figure it already carries is the baseline: a
     * closing leg then reports the fee of the close alone. Without this the restarted sidecar's empty memory
     * reported the whole cumulative figure at the close, the entry fee a second time. An order this process
     * reported a fill of keeps the baseline that fill set, and so does one this process SUBMITTED whose fill
     * message is still queued behind this call (its entry fee is reported when that message is handled).
     * Strategy thread only, like every caller.
     */
    private void seedCommissionBaseline(IOrder order) {
        String id = order.getId();
        if (id == null || lastCumulativeAmount.containsKey(id) || orderOrderClientId.containsKey(id)) return;
        String label = order.getLabel();
        if (label != null && labelOrderClientId.containsKey(label)) return;
        double figure = order.getCommission();
        if (Double.isFinite(figure)) lastCommission.putIfAbsent(id, figure);
    }

    /** Millions of `orderId` already spoken for by in-flight close intents (C3). */
    private double inflightReserved(String orderId) {
        Deque<JsonObject> q = closeRequested.get(orderId);
        if (q == null) return 0.0;
        double sum = 0.0;
        for (JsonObject intent : q) sum += intent.get("amount").getAsDouble();
        return sum;
    }

    /** Whether the order carries {@code reduce_only: true} (a flatten, a margin call, an exit, a stop or a take-profit). */
    private static boolean isReduceOnly(JsonObject order) {
        var reduceOnly = order.get("reduce_only");
        return reduceOnly != null && reduceOnly.isJsonPrimitive() && reduceOnly.getAsBoolean();
    }

    /** Runs ON THE STRATEGY THREAD (Bridge marshals via context.executeTask). */
    void handleSubmit(JsonObject order) {
        String orderClientId = null;
        long ts = 0L;
        try {
            orderClientId = order.get("order_client_id").getAsString();
            ts = order.has("timestamp") ? order.get("timestamp").getAsLong() : 0L;
            Instrument instrument = OrderMap.instrument(order.get("symbol").getAsString());
            if (instrument == null) {
                proto.orderRejected(orderClientId, "unknown instrument: " + order.get("symbol").getAsString(), ts, null,
                        Proto.CODE_UNKNOWN_INSTRUMENT);
                return;
            }
            double qty = order.get("qty").getAsDouble();
            // The venue's own terms for THIS instrument (a currency pair: 1000 units, as ever; a metal: its ounces).
            // The SDK states them per instrument and overrides them once the instrument is subscribed, so the same
            // question is asked again below after the subscription.
            String termsWhy = OrderMap.termsViolation(instrument, qty);
            if (termsWhy != null) {
                proto.orderRejected(orderClientId, termsWhy, ts, null, Proto.CODE_OUTSIDE_TERMS);
                return;
            }
            int side = order.get("side").getAsInt();
            String orderType = order.get("order_type").getAsString();
            if ("stop".equals(orderType)) { // a reduce-only stop = the stop-loss of the open orders (handleStop)
                handleStop(order, orderClientId, instrument, qty, side, ts, Protection.STOP_LOSS);
                return;
            }
            boolean isLimit = "limit".equals(orderType);
            if (isLimit && isReduceOnly(order)) {
                // A reduce-only limit is the TAKE-PROFIT of the open orders, never a resting order: such an order would
                // OPEN an opposite position when hit (the Rust client refuses to send one to a jar without this).
                handleStop(order, orderClientId, instrument, qty, side, ts, Protection.TAKE_PROFIT);
                return;
            }
            // A stop-limit or an if-touched order is the venue's own conditional ENTRY order (TriggerEntry): planned
            // and, when it cannot be held, refused here, before the instrument is subscribed or anything is sent.
            TriggerEntry entry = null;
            if ("stop_limit".equals(orderType) || "take_profit".equals(orderType)) {
                entry = TriggerEntry.plan(orderType, side, isReduceOnly(order),
                        Proto.optionalDouble(order, "trigger_price"), Proto.optionalDouble(order, "price"), instrument);
                if (entry.rejectReason != null) {
                    proto.orderRejected(orderClientId, entry.rejectReason, ts, null, Proto.CODE_TRIGGER_ENTRY_REFUSED);
                    return;
                }
            }
            if (entry == null && !isLimit && !"market".equals(orderType)) {
                proto.orderRejected(orderClientId, "unsupported order_type: " + orderType, ts, null, Proto.CODE_NOT_WIRED);
                return;
            }

            // JForex requires an instrument subscription before trading it (live-observed
            // rejection: "Not subscribed to the instrument [EUR/USD]").
            java.util.Set<Instrument> subscribed = context.getSubscribedInstruments();
            if (!subscribed.contains(instrument)) {
                subscribed.add(instrument);
                context.setSubscribedInstruments(subscribed, true); // block until live
            }
            // The engine prices orders off the instrument's last cached tick; submitting
            // before the first tick after a fresh subscription NPEs inside the SDK
            // (live-observed: Saturday's closed market -> no tick ever -> "submit
            // failed: null"; open market -> same race in the first milliseconds).
            // Bounded wait on the strategy thread: first-order-per-instrument only,
            // normally <1s on an open market.
            ITick tick = context.getHistory().getLastTick(instrument);
            for (int i = 0; tick == null && i < 100; i++) { // <= 10s
                try {
                    Thread.sleep(100);
                } catch (InterruptedException ie) {
                    Thread.currentThread().interrupt();
                    break;
                }
                tick = context.getHistory().getLastTick(instrument);
            }
            if (tick == null) {
                proto.orderRejected(orderClientId,
                        "no market data for " + instrument + " (market closed or feed not live)", ts);
                return;
            }
            // The terms the subscription just brought (a no-op for a pair: the venue states the floor the SDK did).
            termsWhy = OrderMap.termsViolation(instrument, qty);
            if (termsWhy != null) {
                proto.orderRejected(orderClientId, termsWhy, ts, null, Proto.CODE_OUTSIDE_TERMS);
                return;
            }

            double remainingMillions = OrderMap.amountMillions(qty);
            NettingState st = null;
            if (!isLimit && entry == null) { // a resting order (a limit, a conditional entry) nets nothing at placement
                // Net-position emulation: plan first (pure — NettingPlan), then act.
                List<NettingPlan.Candidate> candidates = new ArrayList<>();
                Map<String, IOrder> byId = new HashMap<>();
                List<IOrder> filled = new ArrayList<>();
                for (IOrder open : engine.getOrders(instrument)) {
                    if (open.getState() == IOrder.State.FILLED) filled.add(open);
                }
                filled.sort(OLDEST_FILL_FIRST); // the plan takes them in list order
                for (IOrder open : filled) {
                    seedCommissionBaseline(open); // before any close leg can report its fee
                    candidates.add(new NettingPlan.Candidate(
                            open.getId(), open.isLong(), open.getAmount(), inflightReserved(open.getId())));
                    byId.put(open.getId(), open);
                }
                boolean closeOnly = isReduceOnly(order); // a flatten / margin call / exit: it may only close
                NettingPlan plan = NettingPlan.compute(side, remainingMillions, candidates, closeOnly,
                        OrderMap.minUnits(instrument));
                if (plan.rejectReason != null) {
                    // All-or-nothing: close NOTHING when the remainder would be doomed. A reduce-only close that
                    // found nothing open says so as a TYPED cause: the venue's own word that the node's book
                    // holds a position the venue does not (the core holds it for the operator).
                    proto.orderRejected(orderClientId, plan.rejectReason, ts,
                            plan.nothingToReduce ? Proto.CAUSE_NOTHING_TO_REDUCE : null, Proto.CODE_NETTING_REFUSED);
                    return;
                }
                if (!plan.closes.isEmpty()) {
                    // Lifecycle contract: the order client id must be Accepted BEFORE any close
                    // fill arrives, or the fills are invalid FSM transitions.
                    acceptedSent.add(orderClientId);
                    proto.orderAccepted(orderClientId, "net:" + plan.closes.get(0).orderId(), ts);
                    st = new NettingState();
                    st.remainderPending = plan.remainderMillions > 0;
                    netting.put(orderClientId, st);
                    for (NettingPlan.Close close : plan.closes) {
                        JsonObject intent = new JsonObject();
                        intent.addProperty("order_client_id", orderClientId);
                        intent.addProperty("side", side);
                        intent.addProperty("amount", close.amountMillions());
                        intent.addProperty("timestamp", ts);
                        Deque<JsonObject> q =
                                closeRequested.computeIfAbsent(close.orderId(), k -> new ArrayDeque<>());
                        q.addLast(intent);
                        try {
                            byId.get(close.orderId()).close(close.amountMillions());
                            st.legsOutstanding++;
                        } catch (JFException | RuntimeException e) {
                            q.remove(intent); // that leg never went out
                            System.err.println("bridge: net-close leg failed for " + orderClientId + " on order "
                                    + close.orderId() + ": " + e + " — plan continues with remaining legs");
                        }
                    }
                    if (st.legsOutstanding == 0 && plan.remainderMillions <= 0) {
                        // Every leg failed synchronously, nothing else pends: Accepted
                        // already went out, so terminate via OrderCanceled (never
                        // OrderRejected after Accepted — FSM).
                        netting.remove(orderClientId);
                        proto.orderCanceled(orderClientId, "net-close failed: no close leg accepted", ts,
                                Proto.CANCEL_REFUSED, Proto.CODE_NET_CLOSE_NO_LEG);
                        return;
                    }
                    remainingMillions = plan.remainderMillions;
                    if (remainingMillions <= 0) return; // fully netted; fills arrive via ORDER_CLOSE_OK
                }
            }

            String label = OrderMap.label(orderClientId, labelSeq.incrementAndGet());
            labelOrderClientId.put(label, orderClientId);
            try {
                IOrder placed;
                if (entry != null) {
                    // No stop-loss, no take-profit (0 = none), good till cancelled (0); the comment names the kind, the
                    // one way it is read back (the SDK states no slippage).
                    placed = engine.submitOrder(label, instrument, entry.command, remainingMillions, entry.trigger,
                            entry.slippagePips, 0.0, 0.0, 0L, entry.kind.comment);
                    System.err.println("bridge: " + entry.kind.noun + " " + orderClientId + " sent: " + entry.command + " at "
                            + entry.trigger + ", slippage " + entry.slippagePips + " pips");
                } else {
                    // A plain limit's price as the node signed it, on the datahub's grid (decision 0337): no second
                    // snap here, as for every price the node sends.
                    placed = isLimit
                            ? engine.submitOrder(label, instrument, OrderMap.command(side, true),
                                    remainingMillions, order.get("price").getAsDouble())
                            : engine.submitOrder(label, instrument, OrderMap.command(side, false),
                                    remainingMillions);
                }
                orderClientIdOrder.put(orderClientId, placed);
                String vid = placed.getId(); // usually still null here (assigned async)
                if (vid != null) {
                    orderOrderClientId.put(vid, orderClientId);
                }
            } catch (JFException | RuntimeException e) {
                labelOrderClientId.remove(label); // that label never went out
                if (st == null) throw e; // plain submit: outer catch -> OrderRejected
                // Remainder order of an engaged netting plan: Accepted already went
                // out, so never OrderRejected. Drop the remainder from the plan; the
                // final close leg (or this, if none pend) terminates the order client id.
                st.remainderPending = false;
                System.err.println("bridge: net remainder submit failed for " + orderClientId + ": " + e
                        + " — order will terminate short of requested qty");
                if (st.legsOutstanding == 0) {
                    netting.remove(orderClientId);
                    proto.orderCanceled(orderClientId, "net remainder submit failed: " + e, ts, Proto.CANCEL_REFUSED,
                            Proto.CODE_NET_REMAINDER_SUBMIT_FAILED);
                }
            }
        } catch (JFException | RuntimeException e) {
            if (orderClientId == null) {
                // Malformed order object: even order_client_id is unreadable — nothing
                // to reject under. Log and skip (spec: never exit on bad input).
                System.err.println("bridge: submit with unreadable order_client_id skipped: " + e);
                return;
            }
            // Synchronous failure: no order may silently vanish (spec). `e` (not
            // getMessage()) — JFException's message can be null; keep the class name.
            // Full trace to stderr: a bare class name cost a live session to diagnose.
            e.printStackTrace();
            proto.orderRejected(orderClientId, "submit failed: " + e, ts);
        }
    }

    /** Runs ON THE STRATEGY THREAD. */
    void handleCancel(String orderClientId) {
        StopBook.Stop stop = stops.get(orderClientId);
        if (stop != null) {
            handleStopCancel(stop);
            return;
        }
        IOrder order = orderClientIdOrder.get(orderClientId);
        if (order == null) {
            System.err.println("bridge: cancel for unknown order_client_id " + orderClientId + " — refused by name");
            // Used to be silence (the spec had no cancel-reject), which left the node waiting for ever on an order it
            // could not tell was unknown here. A sidecar that adopts finds most of what a dead one left, so an id it
            // still does not know is worth saying: nothing was cancelled.
            proto.orderCancelRejected(orderClientId, "dukascopy: the JForex sidecar knows no order with this order_client_id (it"
                    + " was placed before this sidecar started and its label could not be read back, or it is already"
                    + " over), so the cancel was NOT sent: look at the order in the JForex platform",
                    System.currentTimeMillis(), Proto.CODE_UNKNOWN_ORDER);
            return;
        }
        IOrder.State st = order.getState();
        if (st != IOrder.State.OPENED && st != IOrder.State.CREATED) {
            System.err.println("bridge: cancel on " + st + " order " + orderClientId + " — skipped (fill wins)");
            // Used to be silence (S4b DK-3): the node waited on a cancel nothing would answer. The order no longer rests,
            // so nothing is cancelled; its own fill or close message ends it on the node.
            proto.orderCancelRejected(orderClientId, "dukascopy: the order is " + st + " at the venue, so there is"
                    + " nothing to cancel (its fill or its close ends it); the cancel was NOT sent",
                    System.currentTimeMillis(), Proto.CODE_NOT_RESTING);
            return;
        }
        try {
            cancelRequested.put(order.getId(), orderClientId);
            order.close(); // cancels a pending entry order (javadoc)
        } catch (JFException | RuntimeException e) {
            if (order.getId() != null) cancelRequested.remove(order.getId()); // a null id is the put's own failure
            System.err.println("bridge: cancel failed for " + orderClientId + ": " + e.getMessage());
            // Refused before anything reached the server (a JFException is synchronous): the order rests on.
            proto.orderCancelRejected(orderClientId, "dukascopy: JForex refused the cancel: " + e
                    + "; the order keeps resting", System.currentTimeMillis());
        }
    }

    /** How long ONE JForex change ({@code setOpenPrice} or {@code setRequestedAmount}) may wait for its
     *  ORDER_CHANGED_OK / ORDER_CHANGED_REJECTED before it is reported as unanswered. */
    private static final long MODIFY_WAIT_MS = 2_000;

    /** JForex allows one update of an order per second: two changes (price then size, or two modifies in a row)
     *  are spaced by at least this, a little over the second. Strategy thread only, like every modify. */
    private static final long CHANGE_SPACING_MS = 1_100;
    private long lastChangeNanos;
    private boolean anyChangeYet;

    /** Set by {@link #changeAndWait} and {@link #setProtectionAndWait} when the change they returned a reason for got
     *  NO answer within {@link #MODIFY_WAIT_MS} and the order's read-back at the bound could not tell: its OUTCOME is
     *  UNKNOWN (decision 0303), said as {@link Proto#unsettled}, never as a refusal. Strategy thread only. */
    private boolean lastChangeUnanswered;

    /** A change JForex left unanswered at the bound, until its late answer ({@link #onMessage}): {@code want} the reason
     *  an {@code ORDER_CHANGED_OK} must carry ({@code null}: any, a slippage change), {@code changed} what the node is told
     *  then, {@code refused} what it is told of a late {@code ORDER_CHANGED_REJECTED} (given the venue's words). */
    private record LateChange(IMessage.Reason want, Runnable changed, java.util.function.Consumer<String> refused) {}

    /** The changes JForex left unanswered, by JForex order id. shortcut: ONE per order (a later change of the same order
     *  replaces it, its own answer then being the node's, and the order's close drops it); key it by the changed term
     *  too if a stop-loss and a take-profit of one order are ever changed while one of them is unanswered. */
    private final Map<String, LateChange> lateChanges = new ConcurrentHashMap<>();

    /** The modify of {@code orderClientId} whose change of {@code order} JForex left unanswered: its late
     *  {@code ORDER_CHANGED_OK} carrying {@code want} sends {@code modified} (the terms the order then holds), and a late
     *  {@code ORDER_CHANGED_REJECTED} is the modify's refusal in the venue's words. */
    private void answerLateModify(String orderClientId, IOrder order, IMessage.Reason want, Runnable modified, long ts) {
        if (order.getId() == null) return; // a resting order is numbered; the node's venue read is the answer otherwise
        lateChanges.put(order.getId(), new LateChange(want, modified, content -> proto.orderModifyRejected(
                orderClientId, "Dukascopy rejected the change after the " + (MODIFY_WAIT_MS / 1000) + "s bound: "
                        + content, ts)));
    }

    /** Wait (through {@code waitForUpdate}, so the platform keeps delivering messages) until
     *  {@link #CHANGE_SPACING_MS} have passed since the last change request of any order. */
    private void spaceFromLastChange(IOrder order) {
        if (!anyChangeYet) return;
        long due = lastChangeNanos + CHANGE_SPACING_MS * 1_000_000L;
        while (true) {
            long leftMs = (due - System.nanoTime()) / 1_000_000L;
            if (leftMs <= 0) return;
            order.waitForUpdate(leftMs, TimeUnit.MILLISECONDS);
        }
    }

    /** `price` on `instrument`'s price grid, a tenth of a pip ({@code getTickScale} decimals, half to even): only for a
     *  price THIS process derives (a limit from its slippage, {@code TriggerEntry.limitOf}); a price the node sends is
     *  already on the datahub's grid (decision 0337) and is never snapped again. Only for a finite price. */
    static double onGrid(Instrument instrument, double price) {
        return java.math.BigDecimal.valueOf(price)
                .setScale(instrument.getTickScale(), java.math.RoundingMode.HALF_EVEN).doubleValue();
    }

    private static boolean approx(double a, double b) {
        return Math.abs(a - b) <= 1e-9 * Math.max(1.0, Math.abs(b));
    }

    /**
     * Modify a RESTING order in place. JForex has no modify request: a pending order's price is
     * {@link IOrder#setOpenPrice(double)} and its size {@link IOrder#setRequestedAmount(double)}, each of
     * which is answered asynchronously by an ORDER_CHANGED_OK (reason ORDER_CHANGED_PRICE /
     * ORDER_CHANGED_AMOUNT) or ORDER_CHANGED_REJECTED message. Both only work while the order is OPENED, and
     * the platform wants at most one change per second per order, so the two changes are made ONE AFTER THE
     * OTHER, each waited for ({@link #changeAndWait}). {@code NaN} = that term is not part of the modify;
     * {@code newQtyUnits} is the new TOTAL quantity in UNITS.
     *
     * <p>Every outcome is an event: {@code OrderModified} with the terms the order now holds, and/or a
     * non-terminal {@code OrderModifyRejected} with the reason. Nothing is accepted in silence. A change JForex answers
     * neither way within {@link #MODIFY_WAIT_MS}, its read-back unable to tell, is OUTCOME UNKNOWN: an unsettled line
     * ({@link Proto#unsettled}), never a refusal, and its late answer is sent when it comes ({@link #answerLateModify}).
     *
     * <p>Runs ON THE STRATEGY THREAD (Bridge marshals via context.executeTask), where
     * {@code waitForUpdate} is legal; it blocks that thread for at most two {@link #MODIFY_WAIT_MS} plus the
     * {@link #CHANGE_SPACING_MS} before each change (about 6 s worst case), during which {@link #onMessage} still
     * delivers fills. WARNING: a submit or cancel queued behind a modify waits for it: making the modify asynchronous
     * (answers handled in {@code onMessage}) is the cure and a larger change.
     */
    void handleModify(String orderClientId, double newQtyUnits, double newPrice, long ts) {
        handleModify(orderClientId, newQtyUnits, newPrice, Double.NaN, ts);
    }

    /**
     * {@link #handleModify(String, double, double, long)} with a new TRIGGER ({@code NaN} = none): a stop-limit's or an
     * if-touched order's, by {@code setOpenPrice(newTrigger, slippage)}, {@code newPrice} then naming the limit to keep
     * (none for a market-if-touched order, whose slippage stays NaN). The {@code OrderModified} carries
     * {@code new_trigger_price}.
     */
    void handleModify(String orderClientId, double newQtyUnits, double newPrice, double newTrigger, long ts) {
        try {
            StopBook.Stop stop = stops.get(orderClientId);
            if (stop != null) {
                if (!Double.isNaN(newTrigger)) { // a stop's trigger rides `new_price`; the core never sends this
                    proto.orderModifyRejected(orderClientId, "a stop's trigger is moved by the modify's price, not a trigger price", ts,
                            Proto.CODE_MODIFY_NOT_APPLICABLE);
                    return;
                }
                handleStopModify(stop, newQtyUnits, newPrice, ts);
                return;
            }
            IOrder order = orderClientIdOrder.get(orderClientId);
            if (order == null) {
                proto.orderModifyRejected(orderClientId,
                        "no resting order for this order_client_id in this session", ts, Proto.CODE_UNKNOWN_ORDER);
                return;
            }
            IOrder.State state = order.getState();
            if (state != IOrder.State.OPENED) {
                proto.orderModifyRejected(orderClientId,
                        "only a resting (OPENED) order can be modified; this one is " + state, ts, Proto.CODE_NOT_RESTING);
                return;
            }
            // setRequestedAmount(0) CANCELS the pending part, so a zero (or any sub-minimum) size must never get
            // as far as the call.
            if (!Double.isNaN(newQtyUnits)) {
                String termsWhy = OrderMap.termsViolation(order.getInstrument(), newQtyUnits);
                if (termsWhy != null) {
                    proto.orderModifyRejected(orderClientId, termsWhy, ts, Proto.CODE_OUTSIDE_TERMS);
                    return;
                }
            }
            if (!Double.isNaN(newPrice) && !(newPrice > 0.0 && !Double.isInfinite(newPrice))) {
                proto.orderModifyRejected(orderClientId, "price must be a positive number", ts, Proto.CODE_PRICE_NOT_POSITIVE);
                return;
            }
            if (Double.isNaN(newQtyUnits) && Double.isNaN(newPrice) && Double.isNaN(newTrigger)) {
                proto.orderModifyRejected(orderClientId, "a modify names neither a new quantity nor a new price", ts,
                        Proto.CODE_MODIFY_NOT_APPLICABLE);
                return;
            }
            // A stop-limit's or an if-touched order's limit is its SLIPPAGE from the trigger (TriggerEntry): a price-only
            // modify moves the limit and keeps the trigger (the order's open price); a trigger modify moves the trigger and
            // keeps the limit it names (the SDK states no slippage back, so the slippage is recomputed from the two).
            // Refused before anything changes where the venue cannot hold it. The kind is read off the order itself, so
            // an adopted order is modified alike.
            int side = order.isLong() ? 1 : -1;
            TriggerEntry moved = null;
            if (!Double.isNaN(newTrigger)) {
                TriggerEntry.Kind kind = restingEntryKind(order);
                if (kind == null) {
                    proto.orderModifyRejected(orderClientId, "this order has no trigger to move (a plain limit, or a stop-limit the"
                            + " venue has already turned into its limit); nothing was modified", ts,
                            Proto.CODE_MODIFY_NOT_APPLICABLE);
                    return;
                }
                moved = TriggerEntry.movedTrigger(kind, side, newTrigger, newPrice, order.getInstrument());
            } else if (!Double.isNaN(newPrice)) {
                TriggerEntry.Kind kind = restingEntryKind(order);
                if (kind != null) {
                    moved = TriggerEntry.withLimit(kind, side, order.getOpenPrice(), newPrice, order.getInstrument());
                }
            }
            if (moved != null && moved.rejectReason != null) {
                proto.orderModifyRejected(orderClientId, moved.rejectReason + "; nothing was modified", ts,
                        Proto.CODE_TRIGGER_ENTRY_REFUSED);
                return;
            }
            Double reportedQty = null;
            Double reportedPrice = null;
            Double reportedTrigger = null;
            String why = null;
            // What a change JForex left unanswered asked for: the terms of the unsettled line.
            Double askedQty = null;
            Double askedPrice = null;
            Double askedTrigger = null;
            if (moved != null) {
                // No "already there": the SDK states no slippage back, so the change is always asked for. A
                // market-if-touched order's slippage is NaN ("no slippage is used"), as at its submit.
                Double limit = Double.isNaN(moved.slippagePips) ? null
                        : TriggerEntry.limitOf(side, moved.trigger, moved.slippagePips, order.getInstrument());
                why = changeAndWait(order, true, moved.trigger, moved.slippagePips, limit);
                if (why == null) {
                    if (limit != null) reportedPrice = limit;
                    if (!Double.isNaN(newTrigger)) reportedTrigger = moved.trigger;
                } else if (lastChangeUnanswered) {
                    Double trigger = Double.isNaN(newTrigger) ? null : moved.trigger;
                    askedPrice = limit;
                    askedTrigger = trigger;
                    answerLateModify(orderClientId, order, null,
                            () -> proto.orderModified(orderClientId, order.getId(), null, limit, trigger, ts), ts);
                }
            } else if (!Double.isNaN(newPrice)) {
                if (approx(order.getOpenPrice(), newPrice)) {
                    reportedPrice = order.getOpenPrice(); // already there: nothing to ask JForex
                } else {
                    why = changeAndWait(order, true, newPrice);
                    if (why == null) {
                        reportedPrice = order.getOpenPrice();
                    } else if (lastChangeUnanswered) {
                        askedPrice = newPrice;
                        answerLateModify(orderClientId, order, IMessage.Reason.ORDER_CHANGED_PRICE,
                                () -> proto.orderModified(orderClientId, order.getId(), null, order.getOpenPrice(), ts),
                                ts);
                    }
                }
            }
            if (why == null && !Double.isNaN(newQtyUnits)) {
                double wanted = OrderMap.amountMillions(newQtyUnits);
                if (approx(order.getRequestedAmount(), wanted)) {
                    reportedQty = OrderMap.units(order.getRequestedAmount());
                } else {
                    why = changeAndWait(order, false, wanted);
                    if (why == null) {
                        reportedQty = OrderMap.units(order.getRequestedAmount());
                    } else if (lastChangeUnanswered) {
                        askedQty = newQtyUnits;
                        answerLateModify(orderClientId, order, IMessage.Reason.ORDER_CHANGED_AMOUNT,
                                () -> proto.orderModified(orderClientId, order.getId(),
                                        OrderMap.units(order.getRequestedAmount()), null, ts),
                                ts);
                    }
                }
            }
            if (reportedQty != null || reportedPrice != null || reportedTrigger != null) {
                proto.orderModified(orderClientId, order.getId(), reportedQty, reportedPrice, reportedTrigger, ts);
            }
            if (why != null) {
                boolean partly = reportedQty != null || reportedPrice != null || reportedTrigger != null;
                String rest = lastChangeUnanswered ? "the rest is unanswered: " : "the rest failed: ";
                String words = partly ? "part of the modify was applied (reported just before); " + rest + why : why;
                // An unanswered change is OUTCOME UNKNOWN (decision 0303, S4b DK-4): it used to be this refusal, and its
                // late ORDER_CHANGED_OK was never read. Now onMessage sends that late answer (answerLateModify).
                if (lastChangeUnanswered) {
                    proto.unsettled(Proto.VERB_MODIFY, orderClientId, words, askedQty, askedPrice, askedTrigger);
                } else {
                    proto.orderModifyRejected(orderClientId, words, ts);
                }
            }
        } catch (RuntimeException e) {
            e.printStackTrace();
            proto.orderModifyRejected(orderClientId, "modify failed: " + e, ts);
        }
    }

    /**
     * One change to a resting order and the wait for JForex's answer. Returns {@code null} when the change
     * took effect, else the reason it did not. A timeout is NOT trusted either way: the order's own state
     * is read, because the confirmation can beat the wait.
     */
    private String changeAndWait(IOrder order, boolean price, double value) {
        return changeAndWait(order, price, value, null, null);
    }

    /** How often a wait that also watches for the venue's replacement notice ({@link ReplacementWatch}) looks at it. */
    private static final long WATCH_SLICE_MS = 50;

    /**
     * A LIMIT move with the trigger kept, in flight ({@link #changeAndWait}): the order and the limit it must come to rest
     * at. {@link #onMessage} marks it seen on the venue's notification of the replacement child at that limit
     * ({@link TriggerEntry#announcesReplacementAt}). Strategy thread only (the SDK delivers {@code onMessage} on it while
     * {@code waitForUpdate} blocks).
     */
    private static final class ReplacementWatch {
        final String orderId;
        final double limit;
        boolean seen;

        ReplacementWatch(String orderId, double limit) {
            this.orderId = orderId;
            this.limit = limit;
        }

        void note(IMessage message) {
            if (message.getType() != IMessage.Type.NOTIFICATION) return;
            IOrder about = message.getOrder();
            if (about != null && orderId.equals(about.getId())
                    && TriggerEntry.announcesReplacementAt(message.getContent(), limit)) {
                seen = true;
            }
        }
    }

    private ReplacementWatch replacementWatch;

    /**
     * {@link #changeAndWait(IOrder, boolean, double)}, where a non-null {@code slippagePips} makes the price change
     * {@code setOpenPrice(value, slippagePips)}: a stop-limit's or an if-touched order's limit ({@link TriggerEntry}).
     * The SDK states no slippage back, so any {@code ORDER_CHANGED_OK} is the change, and a timeout is read off the
     * order only when its open price MOVED to {@code value}: a limit moved with the trigger kept is never a success by
     * read-back ("may still have been modified").
     *
     * <p>⚠ For exactly that move ({@code expectedLimit} given, the trigger kept) the venue's own notification of the
     * replacement child at {@code expectedLimit} is a confirmation too. Measured 2026-11-09 (11.1, an ADOPTED
     * limit-if-touched order): the venue replaced the child at the new limit in 30 ms and the SDK took the reply into the
     * order (its cancel then named the new child), but raised no {@code ORDER_CHANGED_OK}, so the modify read "no answer"
     * although it had happened. Every other change waits as it always did.
     */
    private String changeAndWait(IOrder order, boolean price, double value, Double slippagePips, Double expectedLimit) {
        lastChangeUnanswered = false;
        if (order.getId() != null) lateChanges.remove(order.getId()); // this change's own answer supersedes it
        spaceFromLastChange(order);
        lastChangeNanos = System.nanoTime();
        anyChangeYet = true;
        double before = price ? order.getOpenPrice() : order.getRequestedAmount();
        ReplacementWatch watch = slippagePips != null && expectedLimit != null && order.getId() != null
                && approx(before, value) ? new ReplacementWatch(order.getId(), expectedLimit) : null;
        try {
            if (price && slippagePips != null) {
                order.setOpenPrice(value, slippagePips);
            } else if (price) {
                order.setOpenPrice(value);
            } else {
                order.setRequestedAmount(value);
            }
        } catch (JFException | RuntimeException e) {
            return "JForex refused the change: " + e;
        }
        IMessage.Reason want =
                price ? IMessage.Reason.ORDER_CHANGED_PRICE : IMessage.Reason.ORDER_CHANGED_AMOUNT;
        long deadline = System.nanoTime() + MODIFY_WAIT_MS * 1_000_000L;
        replacementWatch = watch;
        try {
            while (true) {
                if (watch != null && watch.seen) {
                    sayConfirmed(order, "the venue's replacement notice (the SDK raised no ORDER_CHANGED_OK)");
                    return null;
                }
                long leftMs = (deadline - System.nanoTime()) / 1_000_000L;
                if (leftMs <= 0) break;
                IMessage m = order.waitForUpdate(watch == null ? leftMs : Math.min(leftMs, WATCH_SLICE_MS),
                        TimeUnit.MILLISECONDS);
                if (m == null) {
                    if (watch == null) break;
                    continue; // a slice ended: look at the watch, then wait on to the deadline
                }
                switch (m.getType()) {
                    case ORDER_CHANGED_OK -> {
                        if (m.getReasons().contains(want) || slippagePips != null) {
                            if (slippagePips != null) sayConfirmed(order, "ORDER_CHANGED_OK");
                            return null;
                        }
                    }
                    case ORDER_CHANGED_REJECTED -> {
                        return "Dukascopy rejected the change: " + m.getContent();
                    }
                    default -> {
                        if (order.getState() != IOrder.State.OPENED) {
                            return "the order is no longer resting (" + order.getState() + ")";
                        }
                    }
                }
            }
        } finally {
            replacementWatch = null;
        }
        if (slippagePips != null && approx(before, value)) {
            lastChangeUnanswered = true;
            return "no answer from Dukascopy within " + (MODIFY_WAIT_MS / 1000)
                    + "s; the limit may still have been moved - check the order in JForex";
        }
        boolean there = price ? approx(order.getOpenPrice(), value)
                : approx(order.getRequestedAmount(), value);
        if (there && slippagePips != null) sayConfirmed(order, "a read-back of the moved trigger at the 2 s bound");
        lastChangeUnanswered = !there;
        return there ? null : "no answer from Dukascopy within " + (MODIFY_WAIT_MS / 1000)
                + "s; the order may still have been modified - check it in JForex";
    }

    /** ONE stderr line per stop-limit or if-touched modify that took effect: which confirmation answered it (the SDK's
     *  {@code ORDER_CHANGED_OK}, the venue's replacement notice, or a read-back). What a drill reads to tell an adopted
     *  order's answer from an own one's. DIAGNOSTIC ONLY; never throws. */
    private static void sayConfirmed(IOrder order, String how) {
        try {
            System.err.println("bridge: modify of order " + order.getId() + " label=" + order.getLabel()
                    + " confirmed by " + how);
        } catch (RuntimeException e) {
            System.err.println("bridge: a modify's confirmation could not be described: " + e);
        }
    }

    // ---------------------------------------------------------------------------------------------------
    // Native stop-loss: a reduce-only `stop` is the stop-loss PRICE of the open orders it protects.
    // ---------------------------------------------------------------------------------------------------

    /** The stops this process set (see {@link StopBook}). Strategy thread only. */
    private final StopBook stops = new StopBook();

    /**
     * A reduce-only {@code stop}: the stop-loss price ({@code IOrder.setStopLossPrice}) is set on the open (FILLED)
     * orders it protects, oldest fill first ({@link StopPlan}), and the VENUE then holds and executes it, with no
     * client attached: it survives a tradehub outage, a sidecar crash and a gatewayhub restart. JForex has no
     * reduce-only stop ORDER; BUYSTOP / SELLSTOP are entry orders (they would OPEN a position), so they are not
     * what a stop-loss is: a stop that is not reduce-only is refused (an entry stop is wired only as a stop-limit's,
     * {@link TriggerEntry}).
     *
     * <p>Lifecycle: {@code OrderAccepted} (venue id {@code sl:<order id>[,..]}) once EVERY leg holds the
     * stop-loss (all-or-nothing: one refused leg takes the others' stop-loss back off and the stop is
     * {@code OrderRejected}); a fired stop-loss is {@code ORDER_CLOSE_OK} with reason {@code ORDER_CLOSED_BY_SL}
     * ({@link #onStopLegClosed}), reported as a closing fill of the STOP's order client id, one per leg, the last one
     * terminal; {@link #handleStopCancel} takes the stop-loss off; {@link #handleStopModify} moves it.
     *
     * <p>The same path places a TAKE-PROFIT ({@code kind}): a reduce-only {@code limit} is the take-profit PRICE
     * ({@code IOrder.setTakeProfitPrice}) of the open orders, planned, attached, taken back, cancelled, modified and
     * reported exactly like the stop-loss (its trigger is the order's {@code price}, and a take-profit that fires is
     * {@code ORDER_CLOSE_OK} with {@code ORDER_CLOSED_BY_TP}). An order may carry one of each; the venue closes the
     * order at whichever is reached first and drops the other.
     *
     * <p>⚠ The restart gap, and how it closes: the venue keeps the price, this process forgets the stop (the book is
     * empty) and the venue stores no order client id for it (a comment or label cannot be set on a FILLED order). A fire after a
     * restart is the close of an ADOPTED order ({@link #adoptOpenOrders}), reported as the entry's own closing fill;
     * and the Rust client sends the stops it holds resting again to the new process, where the price the order
     * already carries is TAKEN OVER (nothing is changed at the venue) and the stop is this process's once more. A
     * stop whose price is gone (it fired while no sidecar listened) is refused as "no open ... order to protect".
     *
     * <p>Runs ON THE STRATEGY THREAD. Blocks it while a protection change is answered (about 1 s per leg).
     */
    void handleStop(JsonObject order, String orderClientId, Instrument instrument, double qty, int side, long ts,
            Protection kind) throws JFException {
        if (!isReduceOnly(order)) {
            proto.orderRejected(orderClientId, kind == Protection.STOP_LOSS
                    ? "a Dukascopy stop is the stop-loss of an open position: send it reduce-only"
                            + " (a stop that opens a position is not wired)"
                    : "a Dukascopy take-profit is a reduce-only limit", ts, null, Proto.CODE_NOT_WIRED);
            return;
        }
        double trigger = kind == Protection.STOP_LOSS
                ? Proto.optionalDouble(order, "trigger_price") : Proto.optionalDouble(order, "price");
        if (!(trigger > 0.0) || Double.isInfinite(trigger)) {
            proto.orderRejected(orderClientId, kind == Protection.STOP_LOSS ? "a stop needs a positive trigger price"
                    : "a take-profit needs a positive limit price", ts, null, Proto.CODE_PRICE_NOT_POSITIVE);
            return;
        }
        // The trigger is the node's, already on the datahub's grid (decision 0337): it is compared with a stop-loss the
        // venue holds (the take-over) or sent as it came.
        if (stops.get(orderClientId) != null) {
            System.err.println("bridge: " + kind.noun + " " + orderClientId + " is already set - duplicate submit skipped");
            return;
        }
        // Messages of an instrument arrive only while it is subscribed, and a stop may be placed on an order from
        // before this process (nothing subscribed yet).
        java.util.Set<Instrument> subscribed = context.getSubscribedInstruments();
        if (!subscribed.contains(instrument)) {
            subscribed.add(instrument);
            context.setSubscribedInstruments(subscribed, true);
        }
        List<IOrder> open = new ArrayList<>();
        for (IOrder o : engine.getOrders(instrument)) {
            if (o.getState() == IOrder.State.FILLED && o.getId() != null) open.add(o);
        }
        open.sort(OLDEST_FILL_FIRST);
        List<StopPlan.Candidate> candidates = new ArrayList<>();
        Map<String, IOrder> byId = new HashMap<>();
        for (IOrder o : open) {
            String id = o.getId();
            // An order this process did not fill has had its ENTRY fee reported by the process that did: the fee it
            // carries now is the baseline, so the stop-loss's closing fill reports the close fee alone.
            String label = o.getLabel();
            if (!lastCumulativeAmount.containsKey(id) && !orderOrderClientId.containsKey(id)
                    && !(label != null && labelOrderClientId.containsKey(label))) {
                double fee = o.getCommission();
                if (Double.isFinite(fee)) lastCommission.putIfAbsent(id, fee);
            }
            boolean busy = stops.ofOrder(kind, id) != null || inflightReserved(id) > NettingPlan.EPS;
            candidates.add(new StopPlan.Candidate(id, o.isLong(), o.getAmount(), kind.priceOn(o), busy));
            byId.put(id, o);
        }
        StopPlan plan = StopPlan.compute(side, OrderMap.amountMillions(qty), trigger, candidates, kind);
        if (plan.rejectReason != null) {
            proto.orderRejected(orderClientId, plan.rejectReason, ts, null, Proto.CODE_PROTECTION_PLAN_REFUSED);
            return;
        }
        // Registered BEFORE the first change, so a protection that fires during the attach is this stop's.
        StopBook.Stop stop = new StopBook.Stop(orderClientId, side, kind, trigger);
        stops.add(stop, plan.orderIds);
        List<String> attached = new ArrayList<>(); // the legs whose price THIS stop set (a taken-over one is not undone)
        for (String id : plan.orderIds) {
            // A price already at this level (a stop re-sent after a restart) is taken over: nothing to change.
            IOrder target = byId.get(id);
            boolean takenOver = StopPlan.samePrice(kind.priceOn(target), trigger);
            String why = takenOver ? null : setProtectionAndWait(target, kind, trigger);
            if (why != null) {
                boolean unanswered = lastChangeUnanswered; // read before the take-backs below change it
                for (String done : attached) {
                    IOrder doneLeg = byId.get(done);
                    if (doneLeg.getState() != IOrder.State.FILLED) continue; // it fired or closed meanwhile
                    String undo = setProtectionAndWait(doneLeg, kind, 0.0);
                    if (undo != null) {
                        System.err.println("bridge: LOUD - " + kind.noun + " " + orderClientId + ": taking the " + kind.word
                                + " back off order " + done + " failed (" + undo + "), it STILL HOLDS the "
                                + kind.word + " at " + trigger);
                    }
                }
                stops.drop(orderClientId);
                String reason = kind.word + " not set on order " + id + ": " + why
                        + (attached.isEmpty() ? "" : " (the " + kind.word + " set on " + attached.size()
                                + " other order(s) was taken back)");
                stop.terminal = true;
                if (acceptedSent.contains(orderClientId)) { // a leg fired meanwhile
                    proto.orderCanceled(orderClientId, reason, ts, unanswered ? Proto.CANCEL_NODE : Proto.CANCEL_REFUSED,
                            unanswered ? Proto.CODE_PROTECTION_UNANSWERED : Proto.CODE_PROTECTION_NOT_SET);
                } else {
                    // A change JForex left unanswered is OUTCOME UNKNOWN, never a refusal: that order may hold the price
                    // (decision 0303), which `protection_unanswered` says.
                    proto.orderRejected(orderClientId, reason, ts, null,
                            unanswered ? Proto.CODE_PROTECTION_UNANSWERED : Proto.CODE_PROTECTION_NOT_SET);
                }
                return;
            }
            if (!takenOver) attached.add(id);
        }
        System.err.println("bridge: " + kind.word + " " + trigger + " set for " + orderClientId + " on orders " + plan.orderIds
                + (attached.size() < plan.orderIds.size() ? " (" + (plan.orderIds.size() - attached.size())
                        + " already held it: taken over)" : ""));
        if (acceptedSent.add(orderClientId)) proto.orderAccepted(orderClientId, venueId(kind, plan.orderIds), ts);
    }

    /** The venue order id a protection is accepted under: {@code sl:<order id>[,..]} / {@code tp:<order id>[,..]}. */
    private static String venueId(Protection kind, List<String> orderIds) {
        return (kind == Protection.STOP_LOSS ? "sl:" : "tp:") + String.join(",", orderIds);
    }

    /** The {@code cancel} of a stop: its price comes off every leg still standing. A leg whose order is
     *  closing already is left to its own {@code ORDER_CLOSE_OK} (the fill wins). A leg whose price could not be taken
     *  off answers the cancel (it used to be a stderr line alone, S4b DK-3): refused in the venue's words, or, when JForex
     *  answered neither way, OUTCOME UNKNOWN ({@link Proto#unsettled}), settled by its late answer ({@link #answerLateCancel}). */
    private void handleStopCancel(StopBook.Stop stop) {
        String refused = null;
        String unanswered = null;
        for (String id : stops.legsOf(stop)) {
            IOrder leg = engine.getOrderById(id);
            if (leg == null || leg.getState() != IOrder.State.FILLED) continue;
            String why = setProtectionAndWait(leg, stop.kind, 0.0);
            if (why == null) {
                stops.endLeg(stop.kind, id);
            } else {
                System.err.println("bridge: LOUD - cancel of " + stop.kind.noun + " " + stop.orderClientId + ": the "
                        + stop.kind.word + " of order " + id + " could not be taken off (" + why + "), it STILL HOLDS");
                String words = "the " + stop.kind.word + " of order " + id + " could not be taken off: " + why;
                if (lastChangeUnanswered) {
                    unanswered = words;
                    answerLateCancel(stop, id, leg);
                } else if (refused == null) {
                    refused = words;
                }
            }
        }
        if (stop.legs.isEmpty() && !stop.terminal) {
            stop.terminal = true;
            proto.orderCanceled(stop.orderClientId, "", System.currentTimeMillis(), Proto.CANCEL_USER, null);
        } else if (refused != null) {
            proto.orderCancelRejected(stop.orderClientId, "dukascopy: " + refused + "; the " + stop.kind.noun
                    + " still holds there", System.currentTimeMillis());
        } else if (unanswered != null) {
            proto.unsettled(Proto.VERB_CANCEL, stop.orderClientId, unanswered, null, null, null);
        }
    }

    /** The cancel of {@code stop} whose take-off of the price on {@code leg} (order {@code id}) JForex left unanswered:
     *  its late {@code ORDER_CHANGED_OK} that leaves the order without the price ends that leg, and the stop with its last
     *  one ({@code OrderCanceled}); a late {@code ORDER_CHANGED_REJECTED} is the cancel's refusal in the venue's words. */
    private void answerLateCancel(StopBook.Stop stop, String id, IOrder leg) {
        lateChanges.put(id, new LateChange(stop.kind.changed, () -> {
            if (stop.kind.priceOn(leg) > 0.0) return; // another price was put on it: not this take-off
            stops.endLeg(stop.kind, id);
            if (stop.legs.isEmpty() && !stop.terminal) {
                stop.terminal = true;
                proto.orderCanceled(stop.orderClientId, "", System.currentTimeMillis(), Proto.CANCEL_USER, null);
            }
        }, content -> proto.orderCancelRejected(stop.orderClientId, "dukascopy: Dukascopy rejected taking the "
                + stop.kind.word + " off order " + id + " after the " + (MODIFY_WAIT_MS / 1000) + "s bound: " + content
                + "; the " + stop.kind.noun + " still holds there", System.currentTimeMillis())));
    }

    /** The {@code modify} of a stop: the new TRIGGER price (the modify verb's {@code new_price}) goes onto every
     *  leg; a refused leg puts the legs already moved back. A stop's size cannot change (cancel and place a new one). */
    private void handleStopModify(StopBook.Stop stop, double newQtyUnits, double newPrice, long ts) {
        if (!Double.isNaN(newQtyUnits)) {
            proto.orderModifyRejected(stop.orderClientId,
                    "a stop's size cannot be modified: cancel it and place a new stop", ts, Proto.CODE_MODIFY_NOT_APPLICABLE);
            return;
        }
        if (!(newPrice > 0.0) || Double.isInfinite(newPrice)) {
            proto.orderModifyRejected(stop.orderClientId, "the new trigger price must be a positive number", ts,
                    Proto.CODE_PRICE_NOT_POSITIVE);
            return;
        }
        List<String> legIds = stops.legsOf(stop); // the new trigger is the node's, on the datahub's grid (`handleStop`)
        double old = stop.triggerPrice;
        List<IOrder> moved = new ArrayList<>();
        for (String id : legIds) {
            IOrder leg = engine.getOrderById(id);
            boolean open = leg != null && leg.getState() == IOrder.State.FILLED;
            String why = open ? setProtectionAndWait(leg, stop.kind, newPrice) : "the order " + id + " is no longer open";
            if (why != null) {
                boolean unanswered = open && lastChangeUnanswered; // read before the put-backs below change it
                for (IOrder back : moved) {
                    String undo = setProtectionAndWait(back, stop.kind, old);
                    if (undo != null) {
                        System.err.println("bridge: LOUD - modify of " + stop.kind.noun + " " + stop.orderClientId
                                + ": putting order " + back.getId() + " back to " + old + " failed (" + undo + ")");
                    }
                }
                // An unanswered leg is OUTCOME UNKNOWN (decision 0303), never a refusal. shortcut: no late answer is read
                // for a stop's modify (its legs were put back, so a late change splits the stop); the node's reconcile
                // report of the protection shows it. Read one if a multi-leg stop is ever modified live.
                if (unanswered) {
                    proto.unsettled(Proto.VERB_MODIFY, stop.orderClientId, why, null, newPrice, null);
                } else {
                    proto.orderModifyRejected(stop.orderClientId, why, ts);
                }
                return;
            }
            moved.add(leg);
        }
        stop.triggerPrice = newPrice;
        proto.orderModified(stop.orderClientId, venueId(stop.kind, stops.legsOf(stop)), null, newPrice, ts);
    }

    /**
     * One protection change on one FILLED order and the wait for JForex's answer ({@code ORDER_CHANGED_OK}, or
     * {@code ORDER_CHANGED_REJECTED} with the venue's words). {@code price <= 0} takes the price off.
     * Returns {@code null} when it took effect, else the reason; a timeout is not trusted either way, the
     * order's own price is read. Same one-change-a-second spacing as {@link #changeAndWait}.
     */
    private String setProtectionAndWait(IOrder order, Protection kind, double price) {
        lastChangeUnanswered = false;
        if (order.getId() != null) lateChanges.remove(order.getId()); // this change's own answer supersedes it
        spaceFromLastChange(order);
        lastChangeNanos = System.nanoTime();
        anyChangeYet = true;
        try {
            kind.setOn(order, price);
        } catch (JFException | RuntimeException e) {
            return "JForex refused the " + kind.word + " change: " + e;
        }
        long deadline = System.nanoTime() + MODIFY_WAIT_MS * 1_000_000L;
        while (true) {
            long leftMs = (deadline - System.nanoTime()) / 1_000_000L;
            if (leftMs <= 0) break;
            IMessage m = order.waitForUpdate(leftMs, TimeUnit.MILLISECONDS);
            if (m == null) break;
            switch (m.getType()) {
                case ORDER_CHANGED_OK -> {
                    if (m.getReasons().contains(kind.changed) || approx(kind.priceOn(order), price)) {
                        return null;
                    }
                }
                case ORDER_CHANGED_REJECTED -> {
                    return "Dukascopy rejected the " + kind.word + ": " + m.getContent();
                }
                default -> {
                    if (order.getState() != IOrder.State.FILLED) {
                        return "the order is no longer open (" + order.getState() + ")";
                    }
                }
            }
        }
        boolean there = approx(kind.priceOn(order), Math.max(price, 0.0));
        lastChangeUnanswered = !there;
        return there ? null
                : "no answer from Dukascopy within " + (MODIFY_WAIT_MS / 1000)
                        + "s; the " + kind.word + " may still have been changed - check the order in JForex";
    }

    /**
     * An order that carries a stop of ours was closed. Returns true when one of its protections FIRED
     * ({@code ORDER_CLOSE_OK} with reason {@code ORDER_CLOSED_BY_SL} / {@code ORDER_CLOSED_BY_TP}) and the closing fill
     * went out under THAT stop's order client id (trade id {@code <order id>:c:<stop order client id>}, the net-close leg's scheme): the
     * caller must not report the order's close a second time. Any other close of such an order (our own net-close, the
     * UI) only ends the leg, saying so, and returns false so the existing paths report it as they always did; a stop is
     * {@code OrderCanceled} when that was its last leg. The OTHER protection on a closed order (the take-profit when
     * the stop-loss fired, and the reverse) ends with it, the venue having dropped it with the order.
     */
    private boolean onStopLegClosed(String id, IOrder order, IMessage message, long ts) {
        StopBook.Stop sl = stops.ofOrder(Protection.STOP_LOSS, id);
        StopBook.Stop tp = stops.ofOrder(Protection.TAKE_PROFIT, id);
        if (sl == null && tp == null) return false;
        StopBook.Stop fired = null;
        if (sl != null && message.getReasons().contains(Protection.STOP_LOSS.closedBy)) fired = sl;
        else if (tp != null && message.getReasons().contains(Protection.TAKE_PROFIT.closedBy)) fired = tp;
        for (StopBook.Stop stop : new StopBook.Stop[] {sl, tp}) {
            if (stop == null) continue;
            stops.endLeg(stop.kind, id);
            boolean last = stop.legs.isEmpty();
            if (stop == fired) continue;
            if (fired == null) {
                System.err.println("bridge: LOUD - order " + id + " was closed by " + message.getReasons()
                        + ", not by the " + stop.kind.word + " of stop " + stop.orderClientId + ": that leg of the stop is gone"
                        + (last ? " (its last)" : ""));
            }
            if (last && !stop.terminal && acceptedSent.contains(stop.orderClientId)) {
                stop.terminal = true;
                proto.orderCanceled(stop.orderClientId, fired == null
                        ? "the protected order was closed by another request"
                        : "the protected order was closed by its " + fired.kind.word + ", which takes this "
                                + stop.kind.word + " with it", ts,
                        fired == null ? Proto.CANCEL_REDUCE_ONLY : Proto.CANCEL_OCO, null);
            }
        }
        if (fired == null) return false;
        boolean last = fired.legs.isEmpty();
        if (last) fired.terminal = true;
        if (acceptedSent.add(fired.orderClientId)) proto.orderAccepted(fired.orderClientId, venueId(fired.kind, List.of(id)), ts); // fired mid-attach
        JsonObject fill = OrderMap.fill(OrderMap.closeTradeId(id, fired.orderClientId), fired.orderClientId, order.getInstrument(),
                fired.side, closedAmount(order), order.getClosePrice(), commissionToReport(order, id), ts);
        proto.orderFilled(last, fired.orderClientId, fill, ts);
        logVenueFigures(fired.kind.word, order); // diagnostic stderr only: the venue's own close price and figures
        emitPositionState(order.getInstrument(), ts);
        return true;
    }

    /** The amount (millions) the last close of `order` closed: its close history's last entry, else its amount. */
    private static double closedAmount(IOrder order) {
        try {
            List<com.dukascopy.api.ICloseOrder> history = order.getCloseHistory();
            if (history != null && !history.isEmpty()) return history.get(history.size() - 1).getAmount();
        } catch (RuntimeException e) {
            System.err.println("bridge: close history of order " + order.getId() + " could not be read: " + e);
        }
        return order.getAmount();
    }

    /**
     * Emit the per-fill CUMULATIVE delta for `order` if its filled amount advanced since we last
     * reported it (C1: `getAmount()` is cumulative; the core adds `last_qty` as a per-fill delta).
     * Idempotent via `lastCumulativeAmount` — a duplicate/replayed message (or the A3 reconnect
     * replay re-scanning an already-reported order) sees `delta <= 0` and emits nothing. Shared by
     * `ORDER_FILL_OK` and `replayAfterReconnect`. Returns true iff a fill was emitted.
     */
    private boolean emitFillDeltaIfAny(IOrder order, String id, String orderClientId, long ts) {
        double cumulative = order.getAmount();
        double last = lastCumulativeAmount.getOrDefault(id, 0.0);
        double delta = cumulative - last;
        if (delta <= 0) {
            return false;
        }
        lastCumulativeAmount.put(id, cumulative);
        boolean orderFull = order.getState() == IOrder.State.FILLED
                && order.getAmount() >= order.getRequestedAmount();
        int seq = fillSeq.merge(id, 1, Integer::sum);
        JsonObject fill = OrderMap.fill(OrderMap.entryTradeId(id, seq), orderClientId, order.getInstrument(),
                order.isLong() ? 1 : -1, delta, order.getOpenPrice(),
                commissionToReport(order, id), ts);
        boolean full;
        NettingState st = netting.get(orderClientId);
        if (st != null) {
            // C2: netting plan's remainder order — terminal only when the remainder is done AND
            // no close legs are outstanding.
            if (orderFull) st.remainderPending = false;
            full = orderFull && st.legsOutstanding == 0;
            if (full) netting.remove(orderClientId);
        } else {
            full = orderFull;
        }
        proto.orderFilled(full, orderClientId, fill, ts);
        emitPositionState(order.getInstrument(), ts);
        return true;
    }

    /**
     * Audit A3 (post-reconnect gap closure): a fill that lands while the JForex session is
     * disconnected does not fire `onMessage`, so it would be lost. Unlike the crypto WS pumps the
     * sidecar PROCESS survives the reconnect (see {@link Bridge}), so `lastCumulativeAmount` is
     * intact: re-scan our tracked orders (current open orders + orders that closed in the gap
     * window) and emit any cumulative delta via {@link #emitFillDeltaIfAny} — the EXACT same
     * per-fill-delta path as live, so a replayed fill folds byte-identically. The delta guard makes
     * this idempotent, so it is safe even if the SDK itself re-fires the missed messages after
     * reconnect. Runs ON THE STRATEGY THREAD (Bridge marshals it via executeTask).
     *
     * Scope: recovers gap FILLS (the primary A3 case — position/PnL). Gap close/cancel terminal
     * recovery during a disconnect is a further follow-up.
     */
    void replayAfterReconnect(long disconnectedAtMs) {
        IContext ctx = this.context;
        if (ctx == null || engine == null) return; // never started
        long to = System.currentTimeMillis();
        long from = Math.max(0L, disconnectedAtMs - RECONNECT_HISTORY_SLACK_MS);
        // De-dup orders across the open + history scans by id (a just-closed order can appear in
        // both), preserving encounter order.
        Map<String, IOrder> byId = new java.util.LinkedHashMap<>();
        for (Instrument instr : ctx.getSubscribedInstruments()) {
            try {
                for (IOrder o : engine.getOrders(instr)) {
                    if (o.getId() != null) byId.putIfAbsent(o.getId(), o);
                }
            } catch (JFException | RuntimeException e) {
                System.err.println("bridge: A3 replay getOrders(" + instr + ") failed: " + e);
            }
            try {
                for (IOrder o : ctx.getHistory().getOrdersHistory(instr, from, to)) {
                    if (o.getId() != null) byId.putIfAbsent(o.getId(), o);
                }
            } catch (JFException | RuntimeException e) {
                System.err.println("bridge: A3 replay history(" + instr + ") failed: " + e);
            }
        }
        int emitted = 0;
        for (IOrder order : byId.values()) {
            String id = order.getId();
            String orderClientId = orderOrderClientId.get(id);
            if (orderClientId == null) {
                String label = order.getLabel();
                if (label != null) orderClientId = labelOrderClientId.get(label);
            }
            if (orderClientId == null) continue; // not one of ours (e.g. opened in the UI)
            if (emitFillDeltaIfAny(order, id, orderClientId, order.getFillTime() > 0 ? order.getFillTime() : to)) {
                emitted++;
            }
        }
        System.err.println("bridge: A3 reconnect replay scanned " + byId.size()
                + " tracked orders, recovered " + emitted + " gap fill(s)");
    }

    /** Emit one closing fill (position-close direction = opposite of the order). */
    private void emitClosingFill(String orderClientId, IOrder order, double amountMillions, long ts) {
        JsonObject fill = OrderMap.fill(OrderMap.closeTradeId(order.getId(), orderClientId), orderClientId, order.getInstrument(),
                order.isLong() ? -1 : 1, amountMillions, order.getClosePrice(),
                commissionToReport(order, order.getId()), ts);
        proto.orderFilled(true, orderClientId, fill, ts);
        emitPositionState(order.getInstrument(), ts);
    }

    /**
     * Emit the AUTHORITATIVE net position of `instrument` (netting-truth law A7): the signed sum
     * and signed-weighted average entry of its FILLED orders ({@link NetPosition}), right after
     * every fill this bridge reports. JForex realizes netted closes at each order's OWN entry, so
     * the Rust blended fold drifts in (realized, avg) after a partial net-close while net size
     * agrees — this line is what the Rust side re-anchors against (see execution/netting.rs). Runs ON THE
     * STRATEGY THREAD (every caller already does). Best-effort: a failed scan only skips the
     * line (the Rust side simply keeps its blend until the next one).
     */
    private void emitPositionState(Instrument instrument, long ts) {
        try {
            List<NetPosition.OpenOrder> open = new ArrayList<>();
            for (IOrder o : engine.getOrders(instrument)) {
                if (o.getState() != IOrder.State.FILLED) continue;
                open.add(new NetPosition.OpenOrder(o.isLong(), o.getAmount(), o.getOpenPrice()));
            }
            NetPosition net = NetPosition.of(open);
            proto.positionState(OrderMap.canonicalSymbol(instrument),
                    OrderMap.units(net.sizeMillions()), net.avgPx(), ts);
        } catch (JFException | RuntimeException e) {
            System.err.println("bridge: position-state emit failed for " + instrument + ": " + e);
        }
    }

    @Override
    public void onMessage(IMessage message) {
        logVenueMessage(message);
        ReplacementWatch watch = replacementWatch;
        if (watch != null) watch.note(message);
        IOrder order = message.getOrder();
        if (order == null) return;
        String id = order.getId(); // may STILL be null on early callbacks — never a map key
        String orderClientId = id != null ? orderOrderClientId.get(id) : null;
        if (orderClientId == null) {
            String label = order.getLabel();
            if (label != null) {
                orderClientId = labelOrderClientId.get(label);
                if (orderClientId != null && id != null) {
                    orderOrderClientId.put(id, orderClientId); // backfill: close-intent lookups key by id
                }
            }
        }
        long ts = message.getCreationTime();
        // Fill/close handling keys maps by id — a null id there is abnormal; skip loudly.
        switch (message.getType()) {
            case ORDER_FILL_OK, ORDER_CLOSE_OK, ORDER_CLOSE_REJECTED, ORDER_FILL_REJECTED -> {
                if (id == null) {
                    System.err.println("bridge: " + message.getType() + " with null order id — skipped");
                    return;
                }
            }
            default -> { }
        }
        switch (message.getType()) {
            case ORDER_SUBMIT_OK -> {
                // acceptedSent guard: a netting remainder order's order client id was already
                // Accepted synthetically — never emit a second OrderAccepted (C2).
                if (orderClientId != null && acceptedSent.add(orderClientId)) proto.orderAccepted(orderClientId, id, ts);
                logVenueFigures("submit-ok", order); // diagnostic stderr only: the amount the venue booked
            }
            case ORDER_SUBMIT_REJECTED -> {
                if (orderClientId == null) return;
                NettingState st = netting.get(orderClientId);
                if (st == null) {
                    proto.orderRejected(orderClientId, String.valueOf(message.getContent()), ts);
                    return;
                }
                // Netting remainder rejected by the venue AFTER the synthetic Accepted:
                // OrderRejected is FSM-invalid now. Drop the remainder from the plan;
                // outstanding legs (their fills already booked/incoming) finish the order client id.
                st.remainderPending = false;
                System.err.println("bridge: net remainder venue-rejected for " + orderClientId + ": "
                        + message.getContent() + " — order will terminate short of requested qty");
                if (st.legsOutstanding == 0) {
                    netting.remove(orderClientId);
                    proto.orderCanceled(orderClientId, "net remainder rejected: " + message.getContent(), ts,
                            Proto.CANCEL_REFUSED, null);
                }
            }
            case ORDER_FILL_REJECTED -> {
                if (orderClientId == null) return;
                NettingState st = netting.get(orderClientId);
                if (st == null) {
                    // After the venue's ORDER_SUBMIT_OK the node holds the order Accepted, where the core DROPS a
                    // rejection (it folds one only from Initialized/Submitted): the order stayed Accepted for ever.
                    String reason = "fill rejected: " + message.getContent();
                    if (acceptedSent.contains(orderClientId)) proto.orderCanceled(orderClientId, reason, ts, Proto.CANCEL_REFUSED, null);
                    else proto.orderRejected(orderClientId, reason, ts);
                    return;
                }
                st.remainderPending = false; // same FSM constraint as ORDER_SUBMIT_REJECTED
                System.err.println("bridge: net remainder fill-rejected for " + orderClientId + ": "
                        + message.getContent() + " — order will terminate short of requested qty");
                if (st.legsOutstanding == 0) {
                    netting.remove(orderClientId);
                    proto.orderCanceled(orderClientId, "net remainder fill rejected: " + message.getContent(), ts,
                            Proto.CANCEL_REFUSED, null);
                }
            }
            case ORDER_FILL_OK -> {
                if (orderClientId == null) return;
                // diagnostic stderr only: the fill-time commission, to read against the net-close line's
                logVenueFigures("fill-ok", order);
                if (!emitFillDeltaIfAny(order, id, orderClientId, ts)) {
                    System.err.println("bridge: ORDER_FILL_OK on " + id + " (order client id " + orderClientId
                            + ") with non-positive cumulative delta (cumulative " + order.getAmount()
                            + ", last reported " + lastCumulativeAmount.getOrDefault(id, 0.0)
                            + ") — duplicate/replayed message, dropped");
                }
            }
            case ORDER_CHANGED_OK -> {
                // JForex's late answer to a change it left unanswered at the bound (S4b DK-4): it settles the modify or the
                // cancel the node was told is of unknown outcome. Inside a change's own wait there is no entry for it.
                LateChange late = id == null ? null : lateChanges.get(id);
                if (late != null && (late.want() == null || message.getReasons().contains(late.want()))) {
                    lateChanges.remove(id);
                    late.changed().run();
                }
            }
            case ORDER_CHANGED_REJECTED -> {
                LateChange late = id == null ? null : lateChanges.remove(id);
                if (late != null) late.refused().accept(String.valueOf(message.getContent()));
            }
            case ORDER_CLOSE_OK -> {
                lateChanges.remove(id); // the order is over: no change of it is answered any more
                if (onStopLegClosed(id, order, message, ts)) return; // a fired stop-loss: reported under the stop's order client id
                Deque<JsonObject> q = closeRequested.get(id);
                JsonObject intent = (q == null) ? null : q.pollFirst();
                if (q != null && q.isEmpty()) closeRequested.remove(id, q);
                if (intent != null) {
                    // Net-close leg: report the closing fill under the SUBMITTING order client id.
                    String submitOrderClientId = intent.get("order_client_id").getAsString();
                    int side = intent.get("side").getAsInt();
                    long its = intent.get("timestamp").getAsLong();
                    // The closed order may be from BEFORE this process (the venue still lists it): its id is
                    // keyed by the submitting order client id, never by a counter that restarted with the sidecar.
                    JsonObject fill = OrderMap.fill(OrderMap.closeTradeId(id, submitOrderClientId), submitOrderClientId,
                            order.getInstrument(),
                            side, intent.get("amount").getAsDouble(), order.getClosePrice(),
                            commissionToReport(order, id), its);
                    NettingState st = netting.get(submitOrderClientId);
                    boolean finalLeg = true;
                    if (st != null) {
                        // C2: OrderFilled only on the FINAL piece of the plan; every
                        // earlier close leg is OrderPartiallyFilled.
                        st.legsOutstanding--;
                        finalLeg = st.legsOutstanding <= 0 && !st.remainderPending;
                        if (finalLeg) netting.remove(submitOrderClientId);
                    }
                    proto.orderFilled(finalLeg, submitOrderClientId, fill, its);
                    logVenueFigures("net-close", order); // diagnostic stderr only: the venue's own realized figure
                    // The netted close realized at THIS order's own entry — the exact moment
                    // the Rust blend starts to drift; the position line lets it re-anchor.
                    emitPositionState(order.getInstrument(), its);
                    return;
                }
                String cancelOrderClientId = cancelRequested.remove(id);
                if (cancelOrderClientId != null) {
                    // I3 TOCTOU: a fill can land between handleCancel's state check and
                    // close() — the "cancel" then market-closed a live position. Detect
                    // at confirmation and report the economics, never a fake Canceled.
                    double cum = lastCumulativeAmount.getOrDefault(id, 0.0);
                    boolean positionClosed = order.getClosePrice() > 0
                            || (order.getState() == IOrder.State.CLOSED && cum > 0);
                    if (positionClosed && cum > 0) {
                        System.err.println("bridge: LOUD — cancel of " + cancelOrderClientId + " raced a fill;"
                                + " order " + id + " was position-closed at market ("
                                + cum + "M @ " + order.getClosePrice()
                                + ") — emitting closing fill, NOT OrderCanceled");
                        emitClosingFill(cancelOrderClientId, order, cum, ts);
                    } else {
                        proto.orderCanceled(cancelOrderClientId, "", ts, Proto.CANCEL_USER, null);
                    }
                    return;
                }
                // No intent of ours (C1 safety + I6): venue- or externally-initiated
                // close of an order we placed, or of something foreign. Never silent.
                if (orderClientId != null) {
                    double cum = lastCumulativeAmount.getOrDefault(id, 0.0);
                    if (order.getClosePrice() > 0 && cum > 0) {
                        // I6: externally closed position (e.g. UI) — emit the closing
                        // fill so the order client id still reaches a terminal state.
                        System.err.println("bridge: LOUD — external close of tracked order " + id
                                + " (order client id " + orderClientId + ", " + cum + "M @ " + order.getClosePrice()
                                + ") — emitting closing fill");
                        emitClosingFill(orderClientId, order, cum, ts);
                    } else {
                        // C1 safety: venue canceled the unfilled remainder (e.g. after a
                        // partial fill) — the order must still terminate.
                        System.err.println("bridge: LOUD — venue/external ORDER_CLOSE_OK on order " + id
                                + " (order client id " + orderClientId + ", cumulative " + cum + "M of requested "
                                + order.getRequestedAmount() + "M) — emitting OrderCanceled");
                        // JForex names no reason for a close it made itself; one it names (a merge, a protection on an
                        // order this process never saw fill) is not this jar's to name: no cause, the node keeps the words.
                        proto.orderCanceled(orderClientId, "venue closed/canceled unfilled remainder", ts,
                                message.getReasons().isEmpty() ? Proto.CANCEL_VENUE : null, null);
                    }
                } else {
                    System.err.println("bridge: LOUD — external close of untracked order " + id
                            + " (no order_client_id mapping; e.g. opened manually in the UI) — dropped");
                }
            }
            case ORDER_CLOSE_REJECTED -> {
                Deque<JsonObject> q = closeRequested.get(id);
                JsonObject intent = (q == null) ? null : q.pollFirst();
                if (q != null && q.isEmpty()) closeRequested.remove(id, q);
                if (intent != null) {
                    String submitOrderClientId = intent.get("order_client_id").getAsString();
                    NettingState st = netting.get(submitOrderClientId);
                    if (st == null) {
                        proto.orderRejected(submitOrderClientId, "close rejected: " + message.getContent(), ts);
                        return;
                    }
                    // Accepted already went out for this order client id — OrderRejected is
                    // FSM-invalid. Drop the leg; terminate now if nothing else pends.
                    st.legsOutstanding--;
                    System.err.println("bridge: net-close leg rejected for " + submitOrderClientId + " on order "
                            + id + ": " + message.getContent());
                    if (st.legsOutstanding <= 0 && !st.remainderPending) {
                        netting.remove(submitOrderClientId);
                        proto.orderCanceled(submitOrderClientId, "close rejected: " + message.getContent(), ts,
                                Proto.CANCEL_REFUSED, null);
                    }
                    return;
                }
                String cancelOrderClientId = cancelRequested.remove(id);
                if (cancelOrderClientId != null) {
                    // The venue refused our cancel: the order rests on. It used to be dropped in silence (S4b DK-3).
                    proto.orderCancelRejected(cancelOrderClientId, "dukascopy: Dukascopy rejected the cancel: "
                            + message.getContent(), ts);
                }
            }
            default -> { /* ticks/account/etc — not order lifecycle */ }
        }
    }

    @Override public void onTick(Instrument instrument, ITick tick) {
        if (!termsLogged.contains(instrument)) logTerms(instrument); // once per instrument, stderr only
        ticks.onTick(instrument, tick);
    }
    @Override public void onBar(Instrument instrument, Period period, IBar askBar, IBar bidBar) {}
    /**
     * The platform's account update (about every 5 seconds): ONE stderr line when the balance or the base equity
     * moved since the last line, so the venue's own money change of a close (realized profit and commission) is
     * on record beside the {@code venue figures} lines. DIAGNOSTIC ONLY; open profit/loss moves {@code equity}
     * with every tick and is deliberately not a trigger. Never throws.
     */
    @Override public void onAccount(IAccount account) {
        try {
            double balance = account.getBalance();
            double baseEquity = account.getBaseEquity();
            if (balance == loggedBalance && baseEquity == loggedBaseEquity) return;
            loggedBalance = balance;
            loggedBaseEquity = baseEquity;
            System.err.println("bridge: venue account figures " + accountFigures(account));
        } catch (RuntimeException e) {
            System.err.println("bridge: venue account figures could not be read: " + e);
        }
    }
    @Override public void onStop() {}
}
