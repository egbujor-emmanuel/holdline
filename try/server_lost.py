"""The server a machine runs on loses power, and the machine with it.

`own` has the labels `holdline` and `holdline-keep`, and is carried on by the other server with its connections open.
`shared` is virtax as it is. Nothing here helps: this opens connections, cuts the power and watches from outside.
"""

import sys
import time

from common import KEPT, Outside, Told, cut_power, log_of, say, start_talking, verdict, wait_until, wait_until_dead


def main() -> int:
    outside, told = Outside(), Told()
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
    unreachable, sent_round = told.since(begin, Told.UNREACHABLE), told.since(begin, Told.REDIRECT)
    say(
        f"{len(unreachable)} times the senders were told that own cannot be reached,",
        f"first {min(unreachable, default=float('nan')):.2f} s after the cut; sent on in place of that: {len(sent_round)}",
    )

    begin = time.monotonic()
    time.sleep(6)
    after = outside.phase("after it", begin, "own", "shared")
    say("the agent on worker-1 says:\n" + log_of("worker-1", 60))
    held = all(phase["own"].well for phase in (before, lost, after))
    broke = after["shared"].going == 0
    honest = bool(unreachable) and not sent_round
    why = f"own held: {held}; virtax as it is broke: {broke}; senders told: {honest}"
    return verdict("SERVER LOST", held and broke and honest, why)


if __name__ == "__main__":
    sys.exit(main())
