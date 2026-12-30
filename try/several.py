"""Not a trial for main: which machines beside it keep a kept one from getting its connections open?

Each combination starts from a clean cluster. A machine whose connections are not all open after 60 s is looked into.
"""

import subprocess
import sys
import threading
import time
from collections import Counter

from common import FAR, HERE, LOADS, TICKS, Outside, look_into, say, start, wait_until, watch_console
from starts import points_over_and_over

# a machine: kind, the server it starts on, the last number of its address
ALL = {
    "one, .50": [("kept", 0, 50)],
    "one, .51": [("kept", 0, 51)],
    "two on one server": [("kept", 0, 50), ("kept", 0, 51)],
    "one on each server": [("kept", 0, 50), ("kept", 1, 51)],
    "one, and points by hand of another": [("kept", 0, 50), ("points", 0, 0)],
    "one, and its console is watched": [("kept", 0, 50), ("watched", 0, 0)],
    "one of each on one server": [("plain", 0, 0), ("points", 0, 0), ("kept", 0, 50)],
    "one of each on each server": [(kind, at, 50 + at) for at in (0, 1) for kind in ("plain", "points", "kept")],
}


def main() -> int:
    outside, code, went = Outside(), (HERE / "inside.py").read_text(), []
    for turn, (what, wanted) in enumerate(ALL.items()):
        ended, ids, hands, watching, begin = threading.Event(), {}, [], [], time.monotonic()
        for kind, at, address in wanted:
            name = f"{kind}-{turn}-{at}-{address}"
            labels = {"holdline": f"203.0.113.{address}", "holdline-keep": "yes"} if kind == "kept" else {}
            ids[name] = start(name, labels, "python3", "-c", code, name, FAR, node=f"worker-{at}")
            if kind == "points":
                hands.append(threading.Thread(target=points_over_and_over, args=(ids[name], ended, Counter()), daemon=True))
                hands[-1].start()
        if "watched" in what:
            watching = [watch_console(machine, f"/tmp/console-{name}") for name, machine in ids.items()]
        open_ = lambda name: len(outside.of(name)) == TICKS + LOADS  # noqa: E731
        well = wait_until(lambda: all(map(open_, ids)), 60)
        if not well:
            say(f"NOT WELL: {what}")
            look_into(outside, ids)
            well = wait_until(lambda: all(map(open_, ids)), 120)
        went.append(f"{what}: {'all open' if well else 'NOT open: ' + ', '.join(n for n in ids if not open_(n))} after {time.monotonic() - begin:.1f} s")
        say(went[-1])
        ended.set()
        for hand in hands:
            hand.join(40)
        for watch in watching:
            watch.kill()
        subprocess.run(["bash", str(HERE / "cluster/clean.sh")], capture_output=True)
    say("SEVERAL PASSED\n" + "\n".join(went))
    return 0


if __name__ == "__main__":
    sys.exit(main())
