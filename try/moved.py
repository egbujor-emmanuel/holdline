"""A live move, then the loss of the server moved off, then the cluster's cable of the ingress node that carries the
address, whose card to the outside goes on answering, and last the power of the other one.

`own` has the label `holdline`; `shared` is virtax as it is, and shows what the first two do without it. The last two are not on
its way: what it sends leaves by its worker, and no ingress node has a part in that.
"""

import sys
import time

from common import OWN, OWN_ADDRESS, Outside, cable, carrier, cut_power, say, start_talking, verdict, vx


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
    cable(node, there=False)
    say(f"{node}, which carries {OWN}, is cut off from the cluster and not from the outside")
    time.sleep(10)
    went.append(outside.phase("the node with the address is cut off", begin, "own"))
    cable(node, there=True)
    say(f"the cut is mended; {OWN} is carried by {carrier()}")
    time.sleep(6)

    begin, node = time.monotonic(), carrier()
    cut_power(node)
    say(f"{node}, which carries {OWN} now, loses power")
    time.sleep(10)
    went.append(outside.phase("the node with the address is lost", begin, "own"))

    say("new connections all came from", outside.sources)
    held = all(phase["own"].well for phase in went) and outside.sources["own"] == {OWN}
    broke = not went[2]["shared"].well
    return verdict("MOVED, THEN BOTH LOST", held and broke, f"own held: {held}; virtax as it is broke: {broke}")


if __name__ == "__main__":
    sys.exit(main())
