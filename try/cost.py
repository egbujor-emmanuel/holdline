"""What it costs to be kept: how long the outside waits for each answer, and how much comes through, for `own`, which is
kept, and `shared`, which is virtax as it is, side by side on one worker. Then how much two other machines get done that
work without a pause and say so every 50 ms, one after the other. Nothing is broken."""

import socket
import statistics
import sys
import time

from common import BLOCK, FAR, HERE, KEPT, LOADS, Outside, on, say, start, start_talking, vx

SECONDS = 20
PAUSE = 0.05  # inside.py says the next number this long after the last answer, and as long goes between two blocks
WORKS_ON = 4  # MiB


def work_done(name: str, labels: dict[str, str], server: socket.socket) -> float:
    """How many thousand writes a second a machine makes that never rests."""
    machine = start(name, labels, "python3", "-c", (HERE / "inside_work.py").read_text(), FAR, str(WORKS_ON), name)
    s, _ = server.accept()
    said = s.makefile()
    said.readline()
    begin = time.monotonic()
    marks = []
    while (now := time.monotonic()) < begin + 3 + SECONDS:
        done = int(said.readline())
        if now > begin + 3:
            marks.append((time.monotonic(), done))
    vx("machine", "stop", machine, "--force", "--wait")
    (first, before), (last, after) = marks[0], marks[-1]
    return (after - before) / (last - first) / 1000


def main() -> int:
    outside = Outside()
    ids = start_talking(outside, {"own": KEPT, "shared": {}})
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
    for machine in ids.values():
        vx("machine", "stop", machine, "--force", "--wait")
    vx("machine", "remove", ids["own"])  # its address is for the next one
    with socket.create_server((FAR, 9001)) as server:
        kept, stock = work_done("own-works", KEPT, server), work_done("shared-works", {}, server)
    say(f"work without a pause on {WORKS_ON} MiB: kept {kept:.0f}, stock {stock:.0f} thousand writes/s: {kept / stock:.0%}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
