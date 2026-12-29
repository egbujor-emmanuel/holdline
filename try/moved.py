"""A live move, then the loss of the server moved off, then of the ingress node that carries the address.

`own` has the label `holdline`; `shared` is virtax as it is, and shows what the same faults do without it.
"""

import sys
import time

from common import OWN, OWN_ADDRESS, Outside, cut_power, log_of, say, start_talking, verdict, vx


def carrier() -> str:
    told = [line for line in log_of("ingress-0", 600).splitlines() if "is carried by" in line and OWN in line]
    return "ingress-0" if told and "ingress-0" in told[-1] else "ingress-1"


def main() -> int:
    outside = Outside()
    ids = start_talking(outside, {"own": OWN_ADDRESS, "shared": {}})
    both, went = ("own", "shared"), []
    time.sleep(2)
    begin = time.monotonic()
    time.sleep(3)
    went.append(outside.phase("before", begin, *both))

    begin = time.monotonic()
    for name in both:
        vx("machine", "move", ids[name], "--to", "worker-1", "--wait")
    say("both run on", {vx("machine", "get", i)["on"] for i in ids.values()})
    time.sleep(6)
    went.append(outside.phase("moved to worker-1", begin, *both))

    begin = time.monotonic()
    cut_power("worker-0")
    say("worker-0, which they moved off, loses power")
    time.sleep(10)
    went.append(outside.phase("the server moved off is lost", begin, *both))

    begin, node = time.monotonic(), carrier()
    cut_power(node)
    say(f"{node}, which carries {OWN}, loses power")
    time.sleep(10)
    went.append(outside.phase("the node with the address is lost", begin, *both))

    say("new connections all came from", outside.sources)
    held = all(phase["own"].well for phase in went) and outside.sources["own"] == {OWN}
    broke = not went[2]["shared"].well
    return verdict("MOVED, THEN BOTH LOST", held and broke, f"own held: {held}; virtax as it is broke: {broke}")


if __name__ == "__main__":
    sys.exit(main())
