"""Everything goes wrong for a kept machine, one thing after another.

The agent beside it is killed, and the next one finds a queue left of a machine long gone. The machine is moved live,
the agent is killed there, its server loses power, and the agent that carries it on is killed half way through. The
first word says when: `planned`, once it has written down what it is about to do; `stopped`, once it has stopped the lost
machine and not removed it yet; `removed`, or nothing, once the lost machine is removed; `queued`, while it makes the queue
that the copy's output is to wait in. Nothing here helps: this opens connections, breaks things and watches from outside.
"""

import socket
import sys
import time
from typing import Callable

from common import KEPT, Outside, cut_power, kill_agent, log_of, machines, on, points, say, start_talking, verdict, vx, wait_until


# Watched on the node itself: the queue is made within a few milliseconds.
KILL_AT_THE_QUEUE = """sudo sh -c 'agent=$(pidof holdline)
until set -- /sys/class/net/hl*; [ -e "$1" ]; do :; done; kill -9 $agent; pkill -9 -x tc; pkill -9 -x ip; echo killed'"""
LEFT = "hl4000000000"  # as the agent names the queue of a tap; none has a number this high


def greeted(port: dict) -> str:
    try:
        with socket.create_connection((port["address"], port["port"]), 8) as s:
            return s.recv(64).decode()
    except OSError as error:
        return repr(error)


def moment(machine: str) -> Callable[[], bool]:
    """When the agent that carries the machine on is to be killed."""
    if "planned" in sys.argv:
        return lambda: any(p["labels"].get("holdline-taking") for p in points())
    if "stopped" in sys.argv:
        return lambda: any(m["id"] == machine and m["wanted"] != "running" for m in machines())
    return lambda: all(m["id"] != machine for m in machines())


def main() -> int:
    outside, fine = Outside(), []
    machine = start_talking(outside, {"own": KEPT})["own"]
    port = vx("port", "allocate", "ports", "tcp", "--to", f"{machine}:eth0:8000")
    say("its public port answers:", greeted(port))

    def then(what: str, begin: float, least: float, within: float = 20) -> None:
        time.sleep(least)
        wait_until(lambda: outside.all_answer("own", 1.5), within)
        fine.append(outside.phase(what, begin, "own")["own"].well)

    time.sleep(4)
    begin = time.monotonic()
    on("worker-0", f"sudo ip link add {LEFT} type dummy")
    kill_agent("worker-0")
    then("its agent is killed", begin, 7)
    tidy = not on("worker-0", f"ls -d /sys/class/net/{LEFT} 2>/dev/null").strip()
    say("the queue left of a machine long gone is", "removed" if tidy else "STILL THERE")

    begin = time.monotonic()
    vx("machine", "move", machine, "--to", "worker-1", "--wait")
    then(f"moved live to {vx('machine', 'get', machine)['on']}", begin, 5)

    begin = time.monotonic()
    kill_agent("worker-1")
    then("the agent there is killed", begin, 7)

    begin = time.monotonic()
    cut_power("worker-1")
    say("worker-1 loses power")
    if "queued" in sys.argv:
        in_time = "killed" in on("worker-0", KILL_AT_THE_QUEUE)
    else:
        in_time = wait_until(moment(machine), 60, 0.01)
        kill_agent("worker-0")
    # Killed too late it proves nothing: then the whole of it was done already.
    in_time = in_time and "carried on" not in log_of("worker-0", 60)
    say(f"the agent that carries it on is killed, {'in time' if in_time else 'TOO LATE'}; machines now:")
    say([(m["name"], m["phase"], f"to be {m['wanted']}") for m in machines()])
    then("its server lost, its rescue killed half way", begin, 0, 45)
    then("after it", time.monotonic(), 6)

    there = greeted(port)
    say("its public port answers:", there)
    vx("port", "release", port["id"])
    say("the agent on worker-0 says:\n" + log_of("worker-0", 60))
    return verdict("ONE THING AFTER ANOTHER", all(fine) and tidy and in_time and there == "own")


if __name__ == "__main__":
    sys.exit(main())
