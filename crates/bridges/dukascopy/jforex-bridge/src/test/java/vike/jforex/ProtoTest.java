package vike.jforex;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import org.junit.jupiter.api.Test;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

/** Protocol parsing + envelope writing — pure, no JForex connection. */
class ProtoTest {

    // --- parseCommand ------------------------------------------------------------

    @Test
    void parseCommandAcceptsWellFormedCommands() {
        JsonObject submit = Proto.parseCommand(
                "{\"command\":\"submit\",\"order\":{\"order_client_id\":\"c1\"}}");
        assertNotNull(submit);
        assertEquals("submit", submit.get("command").getAsString());

        JsonObject shutdown = Proto.parseCommand("{\"command\":\"shutdown\"}");
        assertNotNull(shutdown);
        assertEquals("shutdown", shutdown.get("command").getAsString());
    }

    @Test
    void parseCommandRejectsMalformedInput() {
        assertNull(Proto.parseCommand("not json"));
        assertNull(Proto.parseCommand(""));
        assertNull(Proto.parseCommand("{}")); // no cmd
        assertNull(Proto.parseCommand("[1,2,3]")); // not an object
        assertNull(Proto.parseCommand("{\"command\":null}"));
    }

    @Test
    void parseCommandRejectsNonStringCmd() {
        assertNull(Proto.parseCommand("{\"command\":123}"));
        assertNull(Proto.parseCommand("{\"command\":{\"nested\":true}}"));
        assertNull(Proto.parseCommand("{\"command\":[\"submit\"]}"));
        assertNull(Proto.parseCommand("{\"command\":true}"));
    }

    // --- envelope writers ----------------------------------------------------------

    /** Capture what one Proto call writes; assert it is exactly one JSON line. */
    private static JsonObject captureLine(java.util.function.Consumer<Proto> call) {
        JsonObject[] lines = captureLines(call);
        assertEquals(1, lines.length, "expected exactly one line");
        return lines[0];
    }

    /** Capture every JSON line one Proto call writes (a fill dual-publishes two). */
    private static JsonObject[] captureLines(java.util.function.Consumer<Proto> call) {
        ByteArrayOutputStream buf = new ByteArrayOutputStream();
        Proto proto = new Proto(new PrintStream(buf, true, StandardCharsets.UTF_8));
        call.accept(proto);
        String out = buf.toString(StandardCharsets.UTF_8);
        assertTrue(out.endsWith(System.lineSeparator()), "line-terminated: " + out);
        String[] bodies = out.strip().split("\\R"); // split on any line break
        JsonObject[] objs = new JsonObject[bodies.length];
        for (int i = 0; i < bodies.length; i++) {
            objs[i] = JsonParser.parseString(bodies[i]).getAsJsonObject();
        }
        return objs;
    }

    @Test
    void readyEnvelopeShape() {
        JsonObject o = captureLine(p -> p.ready("DEMO1", 100000.0, "USD"));
        assertEquals("ready", o.get("kind").getAsString());
        // the account's currency (multi-currency money): the code as the SDK states it
        assertEquals("USD", o.get("currency").getAsString());
        // the modify-era jar announces what it can do; the Rust client refuses a modify for a jar that does not
        assertEquals("modify", o.getAsJsonArray("features").get(0).getAsString());
        // ...and the price lane: the Rust client refuses a price subscription for a jar that lacks it
        assertEquals("ticks", o.getAsJsonArray("features").get(1).getAsString());
        // ...and its answers to a subscribe: the Rust client waits for one only from a jar that says so
        assertEquals("tick-acks", o.getAsJsonArray("features").get(2).getAsString());
        // ...and that it takes up the orders the venue lists at its start (and answers a stop sent again with the
        // take-over of its price): the Rust client lifts its "stranded" refusal and sends its resting stops again only
        // for a jar that says so
        assertEquals("adopt", o.getAsJsonArray("features").get(3).getAsString());
        // ...and that a reduce-only limit is the native take-profit: the Rust client sends one only to a jar that says so
        assertEquals("take-profit", o.getAsJsonArray("features").get(4).getAsString());
        // ...and that it answers the `recon` query (the venue's own orders and positions): the Rust client hands the
        // node a reconcile client only for a jar that says so
        assertEquals("recon", o.getAsJsonArray("features").get(5).getAsString());
        // ...and that it writes the venue's terms of an instrument (and spells a CFD with the SDK's slashed name): the
        // Rust client admits a metal or a CFD only on a jar that says so
        assertEquals("terms", o.getAsJsonArray("features").get(6).getAsString());
        // ...and that a stop_limit and a take_profit are the venue's own conditional entry orders: the Rust client sends
        // one only to a jar that says so (an older jar refuses them as "unsupported order_type")
        assertEquals("trigger-entry", o.getAsJsonArray("features").get(7).getAsString());
        assertEquals(8, o.getAsJsonArray("features").size());
        assertEquals("DEMO1", o.get("account").getAsString());
        assertEquals(100000.0, o.get("balance").getAsDouble(), 1e-9);
    }

    /** A currency the SDK did not state is OMITTED, never defaulted: the Rust side reads the absent key as "not
     *  stated" and refuses a foreign-quoted pair for it. A padded code is trimmed. */
    @Test
    void readyOmitsACurrencyTheSdkDidNotState() {
        for (String none : new String[] {null, "", "   "}) {
            JsonObject o = captureLine(p -> p.ready("DEMO1", 1.0, none));
            assertFalse(o.has("currency"), "currency=" + none);
            assertEquals("ready", o.get("kind").getAsString());
            assertEquals(8, o.getAsJsonArray("features").size());
        }
        assertEquals("EUR", captureLine(p -> p.ready("DEMO1", 1.0, " EUR ")).get("currency").getAsString());
    }

    /** The census line, byte for byte what the Rust reader (`Envelope::Adopted`) is pinned to parse. */
    @Test
    void adoptedCensusShape() {
        JsonObject o = captureLine(p -> p.adopted(
                java.util.List.of(new Proto.Adopted("abc123", "1165850288", "USDJPY", 1, "FILLED", 1000.0, 1000.0, 156.5, 0.0)),
                2));
        assertEquals("{\"kind\":\"adopted\",\"orders\":[{\"order_client_id\":\"abc123\",\"order_id\":\"1165850288\","
                + "\"symbol\":\"USDJPY\",\"side\":1,\"state\":\"FILLED\",\"amount\":1000.0,\"requested\":1000.0,"
                + "\"stop_loss\":156.5,\"take_profit\":0.0}],\"foreign\":2}", o.toString());
    }

    /** The unsettled line, byte for byte what the Rust reader parses (`crates/bridges/dukascopy/src/transport.rs`'s
     *  `an_unsettled_line_is_what_the_java_writes` holds the same bytes): a modify's names the terms it asked for. */
    @Test
    void anUnsettledChangeIsItsOwnLineNamingTheVerbAndTheAskedTerms() {
        JsonObject modify = captureLine(p -> p.unsettled(Proto.VERB_MODIFY, "c1", "no answer", 2000.0, 1.1, null));
        assertEquals("{\"kind\":\"unsettled\",\"verb\":\"modify\",\"order_client_id\":\"c1\",\"reason\":\"no answer\","
                + "\"new_qty\":2000.0,\"new_price\":1.1}", modify.toString());
        JsonObject cancel = captureLine(p -> p.unsettled(Proto.VERB_CANCEL, "s1", "no answer", null, null, null));
        assertEquals("{\"kind\":\"unsettled\",\"verb\":\"cancel\",\"order_client_id\":\"s1\",\"reason\":\"no answer\"}",
                cancel.toString());
    }

    /** A refusal of the jar's own names its {@code code} beside its unchanged words, per verb; JForex's words (no code)
     *  carry no key. The Rust reader maps exactly these words ({@code JarCode}'s, held equal to the {@code CODE_*}
     *  constants by {@code the_jars_cancel_words_are_the_nodes}). The old {@code refusal_id} key is written no more. */
    @Test
    void aRefusalOfTheJarsOwnNamesItsCodePerVerb() {
        JsonObject submit = captureLine(p -> p.orderRejected("c1", "unknown instrument: XYZ", 7L, null,
                Proto.CODE_UNKNOWN_INSTRUMENT)).getAsJsonObject("event");
        assertEquals("unknown instrument: XYZ", submit.get("reason").getAsString());
        assertEquals("unknown_instrument", submit.get("code").getAsString());
        assertFalse(submit.has("cause"));
        JsonObject typed = captureLine(p -> p.orderRejected("c1", "nothing open", 7L, Proto.CAUSE_NOTHING_TO_REDUCE,
                Proto.CODE_NETTING_REFUSED)).getAsJsonObject("event");
        assertEquals("nothing_to_reduce", typed.get("cause").getAsString(), "the cause and the code side by side");
        assertEquals("netting_refused", typed.get("code").getAsString());

        JsonObject cancel = captureLine(p -> p.orderCancelRejected("c1", "words", 7L, Proto.CODE_UNKNOWN_ORDER))
                .getAsJsonObject("event");
        assertEquals("words", cancel.get("reason").getAsString());
        assertEquals("unknown_order", cancel.get("code").getAsString());
        JsonObject modify = captureLine(p -> p.orderModifyRejected("c1", "words", 7L, Proto.CODE_MODIFY_NOT_APPLICABLE))
                .getAsJsonObject("event");
        assertEquals("words", modify.get("reason").getAsString());
        assertEquals("modify_not_applicable", modify.get("code").getAsString());

        for (JsonObject venue : new JsonObject[] {
                captureLine(p -> p.orderRejected("c1", "words", 7L)).getAsJsonObject("event"),
                captureLine(p -> p.orderRejected("c1", "words", 7L, null, null)).getAsJsonObject("event"),
                captureLine(p -> p.orderCancelRejected("c1", "words", 7L)).getAsJsonObject("event"),
                captureLine(p -> p.orderCancelRejected("c1", "words", 7L, null)).getAsJsonObject("event"),
                captureLine(p -> p.orderModifyRejected("c1", "words", 7L)).getAsJsonObject("event"),
                captureLine(p -> p.orderModifyRejected("c1", "words", 7L, null)).getAsJsonObject("event")}) {
            assertFalse(venue.has("code"), "no code is sent for JForex's words: " + venue);
            assertFalse(venue.has("refusal_id"), "the refusal_id key is gone: " + venue);
        }
    }

    @Test
    void cancelRejectedIsAnOrderCancelRejectedEvent() {
        JsonObject o = captureLine(p -> p.orderCancelRejected("c1", "words", 7L));
        assertEquals("event", o.get("kind").getAsString());
        JsonObject e = o.getAsJsonObject("event");
        assertEquals("OrderCancelRejected", e.get("type").getAsString());
        assertEquals("c1", e.get("order_client_id").getAsString());
        assertEquals("words", e.get("reason").getAsString());
        assertEquals(7L, e.get("timestamp").getAsLong());
    }

    @Test
    void fatalEnvelopeShape() {
        JsonObject o = captureLine(p -> p.fatal("login failed"));
        assertEquals("fatal", o.get("kind").getAsString());
        assertEquals("login failed", o.get("reason").getAsString());
        assertFalse(o.has("class"), "a fatal with no throwable names no class");
    }

    @Test
    void fatalEnvelopeNamesTheThrowablesClass() {
        JsonObject o = captureLine(p -> p.fatal("login failed: platform.dukascopy.com",
                java.net.UnknownHostException.class.getName()));
        assertEquals("login failed: platform.dukascopy.com", o.get("reason").getAsString());
        assertEquals("java.net.UnknownHostException", o.get("class").getAsString());
        assertFalse(o.has("failure"), "the two-argument fatal names no failure word");
        assertFalse(o.has("message"));
    }

    @Test
    void fatalEnvelopeNamesTheFailureByItsWordAndTheThrowablesMessage() {
        JsonObject o = captureLine(p -> p.fatal("login failed: Connection refused",
                java.net.ConnectException.class.getName(), Proto.FAILURE_LOGIN_FAILED, "Connection refused"));
        assertEquals("login failed: Connection refused", o.get("reason").getAsString());
        assertEquals("login_failed", o.get("failure").getAsString());
        assertEquals("Connection refused", o.get("message").getAsString());

        JsonObject timedOut = captureLine(p -> p.fatal("login timed out", null, Proto.FAILURE_LOGIN_TIMED_OUT, null));
        assertEquals("login_timed_out", timedOut.get("failure").getAsString());
        assertFalse(timedOut.has("class"), "a null field is not sent");
        assertFalse(timedOut.has("message"), "a null field is not sent");
    }

    @Test
    void orderAcceptedEnvelopeShape() {
        JsonObject o = captureLine(p -> p.orderAccepted("c1", "42", 7L));
        assertEquals("event", o.get("kind").getAsString());
        JsonObject e = o.getAsJsonObject("event");
        assertEquals("OrderAccepted", e.get("type").getAsString());
        assertEquals("c1", e.get("order_client_id").getAsString());
        assertEquals("42", e.get("venue_order_id").getAsString());
        assertEquals(7L, e.get("timestamp").getAsLong());
    }

    @Test
    void orderRejectedAndCanceledEnvelopeShapes() {
        JsonObject r = captureLine(p -> p.orderRejected("c1", "why", 1L)).getAsJsonObject("event");
        assertEquals("OrderRejected", r.get("type").getAsString());
        assertEquals("why", r.get("reason").getAsString());
        assertFalse(r.has("cause"), "an ordinary rejection carries no cause key: the Rust side reads none as untyped");

        // The typed refusal: the Rust `RejectCause::NothingToReduce`, snake case, on the same event.
        JsonObject typed = captureLine(p -> p.orderRejected("c3", "nothing open", 3L, Proto.CAUSE_NOTHING_TO_REDUCE))
                .getAsJsonObject("event");
        assertEquals("OrderRejected", typed.get("type").getAsString());
        assertEquals("nothing open", typed.get("reason").getAsString());
        assertEquals("nothing_to_reduce", typed.get("cause").getAsString());

        JsonObject c = captureLine(p -> p.orderCanceled("c2", "", 2L, null, null)).getAsJsonObject("event");
        assertEquals("OrderCanceled", c.get("type").getAsString());
        assertEquals("c2", c.get("order_client_id").getAsString());
        assertFalse(c.has("cause"), "a null cause is not sent: the Rust side reads none as a jar from before it");
        assertFalse(c.has("code"), "a null code is not sent");
    }

    /** The cancel's typed fields, beside the sentence it always carried: {@code cause} alone, and {@code cause} with the
     *  {@code code} of a refusal of the jar's own. The Rust reader maps exactly these words ({@code CancelCause}'s words
     *  and {@code JarCode}'s, held equal to these constants by {@code the_jars_cancel_words_are_the_nodes}). */
    @Test
    void orderCanceledCarriesItsCauseAndTheCodeOfAJarRefusalBesideItsWords() {
        JsonObject user = captureLine(p -> p.orderCanceled("c1", "", 1L, Proto.CANCEL_USER, null))
                .getAsJsonObject("event");
        assertEquals("", user.get("reason").getAsString(), "the sentence is kept as it was");
        assertEquals("user", user.get("cause").getAsString());
        assertFalse(user.has("code"), "a cause alone carries no code");

        JsonObject own = captureLine(p -> p.orderCanceled("c2", "net-close failed: no close leg accepted", 2L,
                Proto.CANCEL_REFUSED, Proto.CODE_NET_CLOSE_NO_LEG)).getAsJsonObject("event");
        assertEquals("OrderCanceled", own.get("type").getAsString());
        assertEquals("net-close failed: no close leg accepted", own.get("reason").getAsString());
        assertEquals("refused", own.get("cause").getAsString());
        assertEquals("net_close_no_leg", own.get("code").getAsString());
        assertEquals(2L, own.get("timestamp").getAsLong());

        // every word, pinned: the Rust side reads these and no other
        assertEquals("user", Proto.CANCEL_USER);
        assertEquals("venue", Proto.CANCEL_VENUE);
        assertEquals("oco", Proto.CANCEL_OCO);
        assertEquals("reduce_only", Proto.CANCEL_REDUCE_ONLY);
        assertEquals("refused", Proto.CANCEL_REFUSED);
        assertEquals("node", Proto.CANCEL_NODE);
        assertEquals("net_close_no_leg", Proto.CODE_NET_CLOSE_NO_LEG);
        assertEquals("net_remainder_submit_failed", Proto.CODE_NET_REMAINDER_SUBMIT_FAILED);
        assertEquals("protection_not_set", Proto.CODE_PROTECTION_NOT_SET);
        assertEquals("protection_unanswered", Proto.CODE_PROTECTION_UNANSWERED);
    }

    @Test
    void orderFilledDualPublishesBareFillThenWrap() {
        JsonObject fill = new JsonObject();
        fill.addProperty("trade_id", "o1:1");
        fill.addProperty("order_client_id", "c1");

        // Dual-publish contract (mirrors the crypto venue mappers): a fill emits BOTH the
        // bare FillEvent (wire tag "FillEvent"; the core Account folds it into position/PnL)
        // AND the OrderFilled/OrderPartiallyFilled wrap (the order FSM applies it), in that
        // order, both carrying the same fill.
        JsonObject[] full = captureLines(p -> p.orderFilled(true, "c1", fill.deepCopy(), 3L));
        assertEquals(2, full.length, "a fill must emit bare Fill + wrap");
        JsonObject bare = full[0].getAsJsonObject("event");
        assertEquals("FillEvent", bare.get("type").getAsString()); // the Account-fold lane
        assertEquals("o1:1", bare.get("trade_id").getAsString());
        assertEquals("c1", bare.get("order_client_id").getAsString());
        JsonObject wrap = full[1].getAsJsonObject("event");
        assertEquals("OrderFilled", wrap.get("type").getAsString());
        assertEquals("o1:1", wrap.getAsJsonObject("fill").get("trade_id").getAsString());

        JsonObject[] partial = captureLines(p -> p.orderFilled(false, "c1", fill.deepCopy(), 3L));
        assertEquals(2, partial.length);
        assertEquals("FillEvent", partial[0].getAsJsonObject("event").get("type").getAsString());
        assertEquals("OrderPartiallyFilled", partial[1].getAsJsonObject("event").get("type").getAsString());
    }

    // --- modify --------------------------------------------------------------------

    @Test
    void orderModifiedCarriesOnlyTheTermsThatWereModified() {
        JsonObject both = captureLine(p -> p.orderModified("c1", "ORD-9", 2000.0, 1.2345, 77L));
        assertEquals("event", both.get("kind").getAsString());
        JsonObject ev = both.getAsJsonObject("event");
        assertEquals("OrderModified", ev.get("type").getAsString());
        assertEquals("c1", ev.get("order_client_id").getAsString());
        assertEquals("ORD-9", ev.get("venue_order_id").getAsString());
        assertEquals(2000.0, ev.get("new_qty").getAsDouble(), 1e-9);
        assertEquals(1.2345, ev.get("new_price").getAsDouble(), 1e-12);
        assertEquals(77L, ev.get("timestamp").getAsLong());

        // serde reads a missing key as "unchanged", so an unmodified term is OMITTED, never zero
        JsonObject priceOnly = captureLine(p -> p.orderModified("c1", "ORD-9", null, 1.3, 0L))
                .getAsJsonObject("event");
        assertFalse(priceOnly.has("new_qty"));
        assertEquals(1.3, priceOnly.get("new_price").getAsDouble(), 1e-12);
        JsonObject qtyOnly = captureLine(p -> p.orderModified("c1", null, 3000.0, null, 0L))
                .getAsJsonObject("event");
        assertFalse(qtyOnly.has("new_price"));
        assertFalse(qtyOnly.has("venue_order_id"));
    }

    @Test
    void orderModifyRejectedIsANonTerminalEventWithItsReason() {
        JsonObject ev = captureLine(p -> p.orderModifyRejected("c1", "Dukascopy rejected the change", 5L))
                .getAsJsonObject("event");
        assertEquals("OrderModifyRejected", ev.get("type").getAsString());
        assertEquals("c1", ev.get("order_client_id").getAsString());
        assertEquals("Dukascopy rejected the change", ev.get("reason").getAsString());
    }

    // --- the price lane ------------------------------------------------------------

    @Test
    void tickEnvelopeShape() {
        JsonObject o = captureLine(p -> p.tick("EURUSD", 1.1, 1.1002, 1760000000123L));
        assertEquals("tick", o.get("kind").getAsString());
        assertEquals("EURUSD", o.get("symbol").getAsString());
        assertEquals(1.1, o.get("bid").getAsDouble(), 1e-12);
        assertEquals(1.1002, o.get("ask").getAsDouble(), 1e-12);
        assertEquals(1760000000123L, o.get("time").getAsLong());
    }

    /** Exactly the lines the Rust side's {@code Envelope::Subscription} reads (its test pins the same two strings). */
    @Test
    void subscriptionEnvelopeShape() {
        ByteArrayOutputStream buf = new ByteArrayOutputStream();
        Proto proto = new Proto(new PrintStream(buf, true, StandardCharsets.UTF_8));
        proto.subscription("EURUSD", true, null);
        proto.subscription("NOPEXX", false, "unknown instrument");
        proto.subscription("GBPUSD", true, "");
        String[] lines = buf.toString(StandardCharsets.UTF_8).strip().split("\\R");
        assertEquals(3, lines.length);
        assertEquals("{\"kind\":\"subscription\",\"symbol\":\"EURUSD\",\"ok\":true}", lines[0]);
        assertEquals(
                "{\"kind\":\"subscription\",\"symbol\":\"NOPEXX\",\"ok\":false,\"reason\":\"unknown instrument\"}",
                lines[1]);
        assertEquals("{\"kind\":\"subscription\",\"symbol\":\"GBPUSD\",\"ok\":true}", lines[2],
                "an empty reason is omitted like a missing one");
    }

    @Test
    void symbolsReadsTheStringsOfTheArrayAndNothingElse() {
        JsonObject cmd = Proto.parseCommand(
                "{\"command\":\"subscribe\",\"symbols\":[\"EURUSD\",7,null,{\"a\":1},\"XAUUSD\"]}");
        assertEquals(java.util.List.of("EURUSD", "XAUUSD"), Proto.symbols(cmd));
        assertTrue(Proto.symbols(Proto.parseCommand("{\"command\":\"subscribe\"}")).isEmpty(), "no key");
        assertTrue(Proto.symbols(Proto.parseCommand("{\"command\":\"subscribe\",\"symbols\":\"EURUSD\"}")).isEmpty(),
                "a bare string is not an array");
    }

    @Test
    void optionalDoubleReadsAPresentNumberAndAnythingElseIsNaN() {
        JsonObject cmd = JsonParser.parseString(
                "{\"command\":\"modify\",\"new_qty\":2000.0,\"new_price\":null,\"junk\":\"x\",\"obj\":{}}")
                .getAsJsonObject();
        assertEquals(2000.0, Proto.optionalDouble(cmd, "new_qty"), 1e-9);
        assertTrue(Double.isNaN(Proto.optionalDouble(cmd, "new_price")), "JSON null = absent");
        assertTrue(Double.isNaN(Proto.optionalDouble(cmd, "missing")));
        assertTrue(Double.isNaN(Proto.optionalDouble(cmd, "junk")), "a non-number is absent, not a crash");
        assertTrue(Double.isNaN(Proto.optionalDouble(cmd, "obj")));
    }
}
