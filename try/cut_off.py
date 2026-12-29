"""The server a machine runs on is cut off from every other, and runs on: so does the machine on it, which knows nothing.

A copy carries on elsewhere. Then the cut is mended, and the old machine must not say a word: two of it would speak with
one address. Nothing here helps: this opens connections, cuts, mends and watches from outside.
"""

import sys
import time

from common import KEPT, Outside, cable, log_of, packets, say, start_talking, verdict, wait_until, wait_until_dead


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT})
    time.sleep(3)
    begin = time.monotonic()
    time.sleep(4)
    before = outside.phase("before", begin, "own")["own"]

    begin = time.monotonic()
    cable("worker-0", there=False)
    say("worker-0 is cut off, and runs on with the machine on it")
    wait_until_dead("worker-0")
    wait_until(lambda: outside.all_answer("own"), 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]

    cable("worker-0", there=True)
    say("the cut is mended")
    wait_until(lambda: packets("worker-0") is not None, 10)
    begin, first = time.monotonic(), packets("worker-0")
    time.sleep(12)
    after, last = outside.phase("the 12 s after it is mended", begin, "own")["own"], packets("worker-0")
    held, let_go, left = "held until a point is safe", "let go", "left the machine"
    say(f"of the old machine, just after and at the end: {held}: {first[held]}, {last[held]}; {let_go}: {first[let_go]}, {last[let_go]}")
    say("the agent on worker-0 says:\n" + log_of("worker-0", 60))
    went_on = before.well and lost.well and after.well
    quiet = 0 < first[let_go] == last[let_go] and first[left] == last[left]
    return verdict("CUT OFF, THEN MENDED", went_on and quiet, f"connections held: {went_on}; the old one is quiet: {quiet}")


if __name__ == "__main__":
    sys.exit(main())
