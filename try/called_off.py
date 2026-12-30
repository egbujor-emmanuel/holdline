"""A live move is called off by virtax after it has turned the machine's packets to the other server.

They are turned back, and the machine goes on where it was, at the tap it had. Its connections must go on, and still be known,
for later the server it stayed on loses power. To have the move called off, virtax's storage server is stopped as soon as the
machine's memory is on its way: virtax holds the machine still, turns its packets, waits a second for the disk and gives up.
"""

import shlex
import socket
import subprocess
import sys
import time

from common import KEPT, LANS, Outside, cut_power, log_of, on, say, ssh, start_talking, verdict, vx, wait_until, wait_until_dead

TRIES = 8
STILL_FOR = 2.5  # longer than the second that virtax holds a machine still
MEMORY = 256 * 1024  # more than two workers say to each other in a second, less than any machine's memory
ANY_PROTOCOL = 3
# What virtax's worker says as it turns the packets and as it gives up, and the agent once it has seen the first.
TURNED, GIVEN_UP = "go to the worker it moves to from now on", "the move is called off"
SEEN = "leaves this worker"
STOP = f"""import os, signal, subprocess, sys, time
storage = int(subprocess.run(["systemctl", "show", "-p", "MainPID", "--value", "virtax-storage"], capture_output=True).stdout)
print("ready", flush=True)
if sys.stdin.readline().strip() == "stop":
    os.kill(storage, signal.SIGSTOP)
    time.sleep({STILL_FOR})
    os.kill(storage, signal.SIGCONT)
"""


def is_moving(machine: str) -> bool:
    return bool(vx("machine", "get", machine).get("moving"))


def memory_flows(card: socket.socket, start: str, to: str, within: float) -> bool:
    """Waits until the first worker has sent the other one more than a word: the machine's memory is on its way."""
    ends = socket.inet_aton(f"10.77.0.{LANS[start]}") + socket.inet_aton(f"10.77.0.{LANS[to]}")
    until, sent = time.monotonic() + within, 0
    card.settimeout(0.5)
    while sent < MEMORY and time.monotonic() < until:
        try:
            head = bytearray(34)
            size = card.recv_into(head, 0, socket.MSG_TRUNC)
        except TimeoutError:
            continue
        # The two addresses of an IPv4 packet, after the 14 bytes of its Ethernet frame.
        sent += size if head[26:34] == ends else 0
    return sent >= MEMORY


def move_and_stop(machine: str, start: str, to: str, wait: float) -> bool:
    """Begins a move and stops the storage under it. Says whether it was called off with the packets turned already."""
    begin = time.monotonic()
    command = f"sudo python3 -u -c {shlex.quote(STOP)}"
    with (
        socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(ANY_PROTOCOL)) as card,
        subprocess.Popen(ssh(start, command), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as storage,
    ):
        card.bind((f"l{LANS[start]}", 0))
        assert storage.stdin and storage.stdout
        storage.stdout.readline()
        vx("machine", "move", machine, "--to", to)
        flowed = memory_flows(card, start, to, 20)
        time.sleep(wait)
        print("stop" if flowed else "no", file=storage.stdin, flush=True)
    ended = wait_until(lambda: not is_moving(machine), 60)
    since = int(time.monotonic() - begin) + 1
    words = on(start, f"sudo journalctl -u virtax-worker -o cat --no-pager --since -{since}s | grep -e '{TURNED}' -e '{GIVEN_UP}'")
    turned, given_up = TURNED in words, GIVEN_UP in words
    seen, stayed = SEEN in log_of(start, since), vx("machine", "get", machine)["on"] == start
    say(f"its memory was on its way to {to}: {flowed}; its packets were turned: {turned}; the agent saw it leave: {seen}")
    say(f"the move was called off: {given_up}; it ended: {ended}; the machine is on {start}: {stayed}")
    return turned and given_up and ended and seen and stayed


def main() -> int:
    outside, held, came_back, n = Outside(), True, False, 0
    machine = start_talking(outside, {"own": KEPT})["own"]
    time.sleep(4)
    while held and not came_back and n < TRIES:
        start = vx("machine", "get", machine)["on"]
        to = "worker-1" if start == "worker-0" else "worker-0"
        begin = time.monotonic()
        # How long the memory takes differs from computer to computer, so each try waits a little longer than the last.
        came_back = move_and_stop(machine, start, to, n * 0.01)
        n += 1
        time.sleep(8)
        held = outside.phase(f"move {n}, to {to}", begin, "own")["own"].well
    on_it = vx("machine", "get", machine)["on"]
    say(f"the agent on {on_it} says:\n" + log_of(on_it, 60))

    time.sleep(6)
    begin = time.monotonic()
    cut_power(on_it)
    say(f"{on_it} loses power, with the machine on it")
    wait_until_dead(on_it)
    outside.back("own", machine, 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]
    begin = time.monotonic()
    time.sleep(6)
    after = outside.phase("after it", begin, "own")["own"]
    why = f"a move was called off after its packets were turned: {came_back}; held over it: {held}; carried on: {lost.well and after.well}"
    return verdict("CALLED OFF", came_back and held and lost.well and after.well, why)


if __name__ == "__main__":
    sys.exit(main())
