"""virtax itself stops on the server a machine runs on, and goes on later: the machine and Holdline's agent never stop.

The cluster gives the server up and a copy carries on elsewhere. Then virtax is there again, and ends the old machine. From
the moment the copy speaks until the old machine is gone it must not say a word. Nothing here helps: this opens connections,
stops virtax, lets it go on, and on that server notes ten times a second what the agent has counted there.
"""

import sys
import time

from common import KEPT, Outside, log_of, on, say, start_talking, verdict, wait_until, wait_until_dead
from cut_off import begin_notes, was_quiet


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT})
    time.sleep(3)
    ahead = begin_notes()
    begin = time.monotonic()
    on("worker-0", "sudo systemctl kill --kill-whom=main -s STOP virtax-worker")
    say("virtax's worker is stopped on worker-0; the machine on it and the agent beside it run on")
    wait_until_dead("worker-0")
    # The agent there is heard all the time, so the others wait for the cluster to change its mind.
    # Any worker's agent may do it, that one's as well.
    copied = wait_until(lambda: any("carried on" in log_of(worker, 60) for worker in ("worker-0", "worker-1")), 60)
    say("a copy carries on" if copied else "BAD: nothing is carried on")
    wait_until(lambda: outside.all_answer("own"), 30)
    since = time.time() + ahead
    lost = outside.phase("until all answer again", begin, "own")["own"]
    time.sleep(20)  # the old machine asks again and again, and more and more rarely

    begin, goes_on = time.monotonic(), time.time() + ahead
    on("worker-0", "sudo systemctl kill --kill-whom=main -s CONT virtax-worker")
    say("virtax's worker goes on there")
    time.sleep(15)
    after = outside.phase("the 15 s after that", begin, "own")["own"]
    quiet = was_quiet(since, goes_on)
    on("worker-0", "sudo systemctl stop notes")
    for worker in ("worker-0", "worker-1"):
        say(f"the agent on {worker} says:\n" + log_of(worker, 90))
    went_on = copied and lost.well and after.well
    return verdict("STALLED", went_on and quiet, f"connections held: {went_on}; the old one is quiet: {quiet}")


if __name__ == "__main__":
    sys.exit(main())
