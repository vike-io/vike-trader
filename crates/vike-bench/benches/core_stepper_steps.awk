# The step breakdown of `crates/vike-bench/benches/core_stepper.rs` (its module doc): reads
# `perf script -F ip,sym | c++filt` of one `perf record -g` run of the bench (the workspace's symbols are v0-mangled,
# which perf does not demangle and binutils' `c++filt` does) and prints each step's share of the ENGINE's samples (a
# stack through `run_sim` or `run_core`; bar generation and the rest are counted apart) with its ns/bar
# (`-v ns=<the run's ns_per_bar>`; `-v unit=<label>` names another figure passed as `ns`, such as instructions per
# step), then the engine's top leaf functions. A sample goes to the step of the frame
# NEAREST THE LEAF that matches a rule below, after the crate hashes and the generic arguments are stripped from every
# name (so `CoreThread<ExecutionClientPaper>::dispatch` is the fold's, not the paper book's), and to step 8 when none
# matches. The rules are tried in their order on each frame.

function strip(s,    out, i, c, depth, prev, raw) {
    gsub(/\[[0-9a-f]+\]/, "", s)
    if (match(s, /::h[0-9a-f]+$/) && RLENGTH == 19) s = substr(s, 1, RSTART - 1)
    out = ""; depth = 0; prev = ""; raw = ""
    for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (depth > 0) {
            if (c == "<") depth++
            else if (c == ">" && raw != "-") depth--
            raw = c
            continue
        }
        if (c == "<" && prev ~ /[A-Za-z0-9_]/) { depth = 1; raw = c; continue }
        # a turbofish too: `get_index_of::<(Symbol, Symbol)>` is the map's, not the symbol module's
        if (c == "<" && substr(out, length(out) - 1) == "::") {
            out = substr(out, 1, length(out) - 2); prev = substr(out, length(out)); depth = 1; raw = c; continue
        }
        out = out c; prev = c; raw = c
    }
    return out
}

function step_of(f, raw) {
    if (raw ~ /drop_in_place::<vike_core::history::CoreStepper|drop_in_place::<vike_simulator::engine::StrategyEngine/) return "8"
    if (f ~ /note_event|RecentNote|RecentLine|publish_guarded|>::publish$|OrderWindows|snapshot::build|mount_views/) return "7"
    if (f ~ />::boundary$|drive_due_timers|check_stop|sweep_mount_budgets|release_due_moments|drive_modifies/) return "6"
    if (f ~ /dispatch_applied_fills|deliver_fill|deliver_order_event|StrategyEngineMounts as .*>::on_(fill|order_event)$/) return "5d"
    if (f ~ /ExecutionClientPaper.*>::submit$|drain_broker|lower_strategy_intent|apply_intent|lower_submit|submit_order|submit_judged|register_or_deny|OrderRegistry|pump_client|EventBus|EventHandler>::on_event|OrderBroker>::place|TradeIdLedger|id_order$|file_id$|retire_id$|own_order_client_id|drain_delivered|RiskGate|fiat_quote_of|OrderClientId|status_gate|gate_order|push_pending|order_si$/) return "3"
    if (f ~ /ExecutionClientPaper|vike_paper::|vike_fills::|dispatch_fill|bar_fills/) return "2"
    if (f ~ /::Account>::|::Account as |set_mark_from|book_closed_trade|PriceBoard|resolved_equity|unrealized_at|mode_equity|TradeClosedLedger|vike_trade_ledger::|fold_fill|equity_of|apply_fill|sizing_equity|settle_equity|reprice_term|rebuild_running|running_unrealized|unrealized_total|sample_mount_curves|mount_valuation|attribute_fill/) return "4"
    if (f ~ /step_mount_on_bar_over|mount_hears|LiveBroker>::new|>::moment_(mark|account_checks|steps)$|StrategyEngineMounts/) return "5c"
    if (f ~ /vike_tactics::|vike_indicators::|ema_cross::|core_stepper::Probe|RuleRun/) return "5"
    if (f ~ /ClockLive|clock_gettime|>::teardown$|>::finish$|assemble_core|prepare_engines|CoreStepper>::new$|StrategyEngine>::new/) return "8"
    if (f ~ />::dispatch$|>::handle$|>::fold_moment$|>::moment_(intake|fill_at_open|append)$|series_id|CoreSeries|Symbol>::new$|vike_marketdata::symbol::|engines_of_venue|core_stepper::run_core(_folio)?($|::<)|StrategyEngine>::run$|BarSeriesShared|new_shared|CoreStepper>::send$|CoreStepper>::moment$/) return "1"
    return ""
}

function flush(    i, s, st, engine, gen) {
    if (n == 0) return
    engine = 0; gen = 0
    for (i = 1; i <= n; i++) {
        # `run_core` is generic over its per-step probe: its turbofish follows the name
        if (name[i] ~ /core_stepper::run_(sim|core)(_folio)?($|::<)/) engine = 1
        if (name[i] ~ /core_stepper::bars$/) gen = 1
    }
    if (!engine) { if (gen) bars_gen++; else outside++; n = 0; return }
    total++
    leaf[name[1]]++
    s = "8"
    for (i = 1; i <= n; i++) {
        st = step_of(name[i], rawname[i])
        if (st != "") { s = st; break }
    }
    count[s]++
    n = 0
}

/^[ \t]*$/ { flush(); next }
{
    line = $0
    sub(/^[ \t]*[0-9a-f]+[ \t]+/, "", line)
    sub(/[ \t]+\([^)]*\)$/, "", line)
    n++
    rawname[n] = line
    gsub(/\[[0-9a-f]+\]/, "", rawname[n])
    name[n] = strip(line)
}
END {
    flush()
    split("1 2 3 4 5 5c 5d 6 7 8", order, " ")
    label["1"] = "bar intake"; label["2"] = "fills in the book"; label["3"] = "order lifecycle"
    label["4"] = "account and equity"; label["5"] = "the strategy's own code"; label["5c"] = "mount fan-out, LiveBroker per step"
    label["5d"] = "fill and event delivery"; label["6"] = "boundary and timers"; label["7"] = "ring and publish"
    label["8"] = "the rest"
    if (unit == "") unit = "ns/bar"
    printf "| step | samples | share | %s |\n|---|---|---|---|\n", unit
    for (k = 1; k <= 10; k++) {
        s = order[k]
        share = total ? count[s] / total : 0
        printf "| %s. %s | %d | %.1f%% | %.0f |\n", s, label[s], count[s], 100 * share, share * ns
    }
    printf "| engine total | %d | 100%% | %.0f |\n", total, ns
    printf "(outside the engine: %d samples of bar generation, %d of the rest)\n", bars_gen, outside
    printf "top leaf functions (self samples, share of the engine's):\n"
    for (k = 1; k <= 15; k++) {
        best = ""; most = 0
        for (f in leaf) if (leaf[f] > most) { best = f; most = leaf[f] }
        if (best == "") break
        printf "  %5.1f%%  %s\n", 100 * most / total, substr(best, 1, 150)
        delete leaf[best]
    }
}
