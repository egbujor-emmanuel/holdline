"""The server that a machine is being moved to is cut off in the middle of the move, so virtax calls the move off.

By then the packets for the machine have been turned to the other server, and are turned back: the machine goes on where it
was, at the tap it had. Its connections must go on, and still be known, for later the server it stayed on loses power.
"""

import subprocess
import sys
import time

from common import KEPT, Outside, cable, cut_power, log_of, say, ssh, start_talking, verdict, vx, wait_until, wait_until_dead

TRIES = 8
# What virtax's worker says as it turns the packets, and the agent once it has seen that.
TURNED = "go to the worker it moves to from now on"
SEEN = "leaves this worker"


def is_moving(machine: str) -> bool:
    return bool(vx("machine", "get", machine).get("moving"))


def move_and_cut(machine: str, start: str, to: str) -> bool:
    """Begins a move and cuts off the server it goes to once the packets are turned. Says whether the machine came back."""
    follow = f"sudo journalctl -f -n 0 -u virtax-worker -o cat | grep -m1 --line-buffered '{TURNED}'"
    with subprocess.Popen(ssh(start, follow), stdout=subprocess.PIPE, text=True) as worker:
        time.sleep(1)
        vx("machine", "move", machine, "--to", to)
        turned = bool(worker.stdout and worker.stdout.readline())
        cable(to, there=False)
        worker.terminate()
    time.sleep(4)
    cable(to, there=True)
    ended = wait_until(lambda: not is_moving(machine), 60)
    seen, stayed = SEEN in log_of(start, 60), vx("machine", "get", machine)["on"] == start
    say(f"its packets were turned to {to}: {turned}; the move ended: {ended}; the agent saw it leave: {seen}; it is on {start}: {stayed}")
    return turned and ended and seen and stayed


def main() -> int:
    outside, held, came_back, n = Outside(), True, False, 0
    machine = start_talking(outside, {"own": KEPT})["own"]
    time.sleep(4)
    while held and not came_back and n < TRIES:
        n += 1
        # What the agent said about a try before must not be taken for this one's.
        time.sleep(60 if n > 1 else 0)
        start = vx("machine", "get", machine)["on"]
        to = "worker-1" if start == "worker-0" else "worker-0"
        begin = time.monotonic()
        came_back = move_and_cut(machine, start, to)
        time.sleep(8)
        held = outside.phase(f"move {n}, to {to}, which was cut off", begin, "own")["own"].well
    on = vx("machine", "get", machine)["on"]
    say(f"the agent on {on} says:\n" + log_of(on, 60))

    time.sleep(10)
    begin = time.monotonic()
    cut_power(on)
    say(f"{on} loses power, with the machine on it")
    wait_until_dead(on)
    outside.back("own", machine, 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]
    begin = time.monotonic()
    time.sleep(6)
    after = outside.phase("after it", begin, "own")["own"]
    why = f"a move was called off after its packets were turned: {came_back}; held over it: {held}; carried on: {lost.well and after.well}"
    return verdict("CALLED OFF", came_back and held and lost.well and after.well, why)


if __name__ == "__main__":
    sys.exit(main())
