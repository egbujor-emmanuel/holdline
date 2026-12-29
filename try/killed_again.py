"""Moves a kept machine live, kills the agent there, and does so again and again (not for main)."""
import random
import sys
import time

from common import KEPT, Outside, kill_agent, log_of, points, say, start_talking, verdict, vx, wait_until

TIMES = 14


def main() -> int:
    outside = Outside()
    machine, slow = start_talking(outside, {"own": KEPT})["own"], []
    for turn in range(TIMES):
        to = f"worker-{(turn + 1) % 2}"
        begin = time.monotonic()
        vx("machine", "move", machine, "--to", to, "--wait")
        time.sleep(5)
        wait_until(lambda: outside.all_answer("own", 1.5), 60)
        outside.phase(f"{turn}: moved live to {to}", begin, "own")
        time.sleep(random.uniform(0, 3))
        begin = time.monotonic()
        kill_agent(to)
        time.sleep(7)
        quick = wait_until(lambda: outside.all_answer("own", 1.5), 5)
        if not quick:
            say("STILL SILENT, the points are:")
            for p in points():
                say(p["id"], p["state"], p["labels"], {k: v for k, v in p.items() if k in ("bytes", "taken", "made", "at")})
            wait_until(lambda: outside.all_answer("own", 1.5), 90)
        went = outside.phase(f"{turn}: the agent there is killed", begin, "own")["own"]
        if not quick or went.silence > 8:
            slow.append(turn)
            seconds = int(time.monotonic() - begin) + 15
            say(f"its agent:\n{log_of(to, seconds)}")
            say(f"virtax there:\n{log_of(to, seconds, '"virtax-*"')}")
            say(f"virtax on ctl-0:\n{log_of('ctl-0', seconds, '"virtax-*"')}")
    say("slow after a kill:", slow or "never")
    return verdict("KILLED AGAIN", not slow)


if __name__ == "__main__":
    sys.exit(main())
