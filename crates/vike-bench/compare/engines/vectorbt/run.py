"""`compare/`'s `vectorbt` engine, two variants. `signals`: `Portfolio.from_signals` over the averages' crosses
(`vbt.MA`), vectorized. `events`: `Portfolio.from_order_func`, a numba callback deciding on every bar over the same
precomputed averages (as backtesting.py's `I` precomputes its own). Long and short: a cross below reverses the long
into a short. `engine` is the portfolio and its value curve; `metrics` `returns_stats()`; `block` `trades.stats()`;
`list` `trades.records` (vectorbt builds both lazily, on first access, so each is asked for inside the timer).

usage: compare/run.sh --engines vectorbt:signals,vectorbt:events (the contract's arguments: `compare/README.md`)
"""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "common"))
import bench  # noqa: E402
import vectorbt as vbt  # noqa: E402
from numba import njit  # noqa: E402
from vectorbt.portfolio.enums import NoOrder  # noqa: E402
from vectorbt.portfolio.nb import order_nb  # noqa: E402


@njit
def order_func_nb(c, open_, fast, slow, size):
    i = c.i
    if i < 2:
        return NoOrder
    up = fast[i - 1] > slow[i - 1] and fast[i - 2] <= slow[i - 2]
    down = fast[i - 1] < slow[i - 1] and fast[i - 2] >= slow[i - 2]
    target = size if up else (-size if down else c.position_now)
    if target != c.position_now:
        return order_nb(size=target - c.position_now, price=open_[i])  # the cross on the last bar, at this open
    return NoOrder


def run(df, ctx, parts):
    c = df["Close"]
    if ctx.variant == "signals":
        fast, slow = vbt.MA.run(c, bench.FAST), vbt.MA.run(c, bench.SLOW)
        entries = fast.ma_crossed_above(slow).shift(1, fill_value=False)  # filled at the next bar's open
        exits = fast.ma_crossed_below(slow).shift(1, fill_value=False)
        pf = vbt.Portfolio.from_signals(c, entries, exits, price=df["Open"], size=bench.SIZE, size_type="amount",
                                        init_cash=bench.CASH, fees=0.0, freq=ctx.freq, direction="both")
    elif ctx.variant == "events":
        fast = vbt.MA.run(c, bench.FAST).ma.to_numpy()
        slow = vbt.MA.run(c, bench.SLOW).ma.to_numpy()
        pf = vbt.Portfolio.from_order_func(c, order_func_nb, df["Open"].to_numpy(), fast, slow, bench.SIZE,
                                           init_cash=bench.CASH, freq=ctx.freq)
    else:
        raise SystemExit(f"--variant {ctx.variant}: signals or events")
    equity = pf.value().to_numpy()
    if "metrics" in parts:
        pf.returns_stats()
    if "block" in parts:
        pf.trades.stats()
    if "list" in parts:
        pf.trades.records
    orders = lambda: [(int(x["idx"]), 1 if x["side"] == 0 else -1, float(x["size"]), float(x["price"]))  # noqa: E731
                      for x in pf.orders.values]
    return orders, equity


if __name__ == "__main__":
    bench.main(run, libs=("vectorbt", "numba"))
