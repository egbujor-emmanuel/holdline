"""What it costs to be kept: how long the outside waits for each answer, and how much comes through, for `own`, which is
kept, and `shared`, which is virtax as it is, side by side on one worker. Nothing is broken."""

import statistics
import sys
import time

from common import BLOCK, KEPT, LOADS, Outside, on, say, start_talking

SECONDS = 20
PAUSE = 0.05  # inside.py says the next number this long after the last answer, and as long goes between two blocks


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT, "shared": {}})
    time.sleep(3)
    begin = time.monotonic()
    time.sleep(SECONDS)
    end = time.monotonic()
    for name in ("own", "shared"):
        ticks = [flow.at for flow in outside.of(name) if flow.kind == "tick"]
        waits = [b - a - PAUSE for at in ticks for a, b in zip(at, at[1:]) if begin <= a and b <= end]
        parts = statistics.quantiles(waits, n=100)
        blocks = sum(begin <= at <= end for flow in outside.of(name) if flow.kind == "load" for at in flow.at)
        say(
            f"{name:7} an answer takes: median {parts[49] * 1000:.0f}, p90 {parts[89] * 1000:.0f}, p99 {parts[98] * 1000:.0f} ms"
            f" of {len(waits)}; downloads: {blocks * 32 * BLOCK / (end - begin) / 1e6:.2f} MB/s"
            f" of the {LOADS * 32 * BLOCK / PAUSE / 1e6:.2f} the far side offers"
        )
    say("on worker-0:\n" + on("worker-0", "sudo holdline status"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
