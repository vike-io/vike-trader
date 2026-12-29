"""`compare/`'s `backtesting_py` engine: backtesting.py, an event loop calling the strategy's `next()` on every bar
over averages its `I` precomputes. Long and short: `exclusive_orders` makes each new order close the one before, so a
cross below reverses the long into a short. Its `run()` builds the equity curve, every metric and the trade list at
once, so it has one pass, all four parts. A cross is vike's `Cross`: above now, at or below on the bar before (the
library's `crossover` wants STRICTLY below before, so it misses a cross out of a tie, and real prices tie).

usage: compare/run.sh --engines backtesting_py (the contract's arguments: `compare/README.md`)
"""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "common"))
import bench  # noqa: E402
import pandas as pd  # noqa: E402
from backtesting import Backtest, Strategy  # noqa: E402

if not bench.SIZE.is_integer():
    sys.exit(f"backtesting.py reads a size below 1 as a share of the equity, not {bench.SIZE} units")
SIZE = int(bench.SIZE)


def sma(v, n):
    return pd.Series(v).rolling(n).mean()


def crossover(a, b):
    return a[-1] > b[-1] and a[-2] <= b[-2]


class Sma(Strategy):
    def init(self):
        self.f = self.I(sma, self.data.Close, bench.FAST)
        self.s = self.I(sma, self.data.Close, bench.SLOW)

    def next(self):
        if crossover(self.f, self.s):
            self.buy(size=SIZE)
        elif crossover(self.s, self.f):
            self.sell(size=SIZE)


def fills(st):
    out = []
    for t in st["_trades"].itertuples():
        d = 1 if t.Size > 0 else -1
        out += [(int(t.EntryBar), d, abs(float(t.Size)), float(t.EntryPrice)),
                (int(t.ExitBar), -d, abs(float(t.Size)), float(t.ExitPrice))]
    for t in st["_strategy"].trades:  # still open at the end: its entry fill
        out.append((int(t.entry_bar), 1 if t.size > 0 else -1, abs(float(t.size)), float(t.entry_price)))
    return bench.merge_reversals(out)  # a reversal is a close and an open here, one order elsewhere


def run(df, ctx, parts):
    st = Backtest(df, Sma, cash=bench.CASH, commission=0.0, finalize_trades=False, exclusive_orders=True).run()
    return lambda: fills(st), st["_equity_curve"]["Equity"].to_numpy()


if __name__ == "__main__":
    bench.main(run, can=lambda parts: parts == frozenset(bench.PARTS), libs=("backtesting",))
