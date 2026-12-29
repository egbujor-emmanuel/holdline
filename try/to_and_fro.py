"""A kept machine is moved live from one server to the other and back, over and over, and then the one it is on loses power.

Every move takes it to a server that has had it a moment before, and has points and memory of it from then. No connection may
end over that, and the copy in the end must come from a point of its last stay.
"""

import sys
import time

from common import KEPT, Outside, cut_power, log_of, points, say, start_talking, verdict, vx, wait_until, wait_until_dead

MOVES = 12


def main() -> int:
    outside, held = Outside(), True
    machine = start_talking(outside, {"own": KEPT})["own"]
    time.sleep(4)
    for n in range(1, MOVES + 1):
        to = "worker-1" if n % 2 else "worker-0"
        begin = time.monotonic()
        vx("machine", "move", machine, "--to", to, "--wait")
        time.sleep(6)
        went = outside.phase(f"move {n}, to {to}", begin, "own")["own"]
        if not went.well:
            held = False
            say("its points:", [(p["id"], p.get("ready"), p["labels"]) for p in points()])
            say(f"the agent on {to} says:\n" + log_of(to, 60))
            break

    begin, on, other = time.monotonic(), vx("machine", "get", machine)["on"], {"worker-0": "worker-1", "worker-1": "worker-0"}
    cut_power(on)
    say(f"{on} loses power, with the machine on it")
    wait_until_dead(on)
    wait_until(lambda: outside.all_answer("own"), 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]
    begin = time.monotonic()
    time.sleep(6)
    after = outside.phase("after it", begin, "own")["own"]
    say(f"the agent on {other[on]} says:\n" + log_of(other[on], 60))
    return verdict("TO AND FRO", held and lost.well and after.well, f"{n} moves held: {held}; carried on: {lost.well and after.well}")


if __name__ == "__main__":
    sys.exit(main())
