"""The server a machine runs on loses power, and the machine with it.

`own` has the labels `holdline` and `holdline-keep`, and is carried on by the other server with its connections open.
`shared` is virtax as it is. Nothing here helps: this opens connections, cuts the power and watches from outside.
"""

import sys
import time

from common import KEPT, Outside, cut_power, log_of, packets, say, start_talking, verdict, wait_until, wait_until_dead


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT, "shared": {}})
    time.sleep(3)
    begin = time.monotonic()
    time.sleep(4)
    before = outside.phase("before", begin, "own", "shared")

    begin = time.monotonic()
    cut_power("worker-0")
    say("worker-0 loses power, with both machines on it")
    wait_until_dead("worker-0")
    wait_until(lambda: outside.all_answer("own"), 45)
    lost = outside.phase("from the cut until all answer again", begin, "own", "shared")
    waited = [packets(node)["kept for a machine that is away"] for node in ("ingress-0", "ingress-1")]
    say(f"the ingress nodes kept {' and '.join(map(str, waited))} packets for own while it was away")

    begin = time.monotonic()
    time.sleep(6)
    after = outside.phase("after it", begin, "own", "shared")
    say("the agent on worker-1 says:\n" + log_of("worker-1", 60))
    held = all(phase["own"].well for phase in (before, lost, after))
    broke = after["shared"].going == 0
    return verdict("SERVER LOST", held and broke, f"own held: {held}; virtax as it is broke: {broke}")


if __name__ == "__main__":
    sys.exit(main())
