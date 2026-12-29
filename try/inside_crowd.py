"""Runs in the machine: many connections, opened once and never again, each with a number and its echo every second."""

import resource
import socket
import sys
import time

name, far, many = sys.argv[1], (sys.argv[2], 9000), int(sys.argv[3])
resource.setrlimit(resource.RLIMIT_NOFILE, (many + 64,) * 2)
with open("/data/was_here", "a") as mark:  # on its second disk
    mark.write("started\n")


def connect(n: int) -> socket.socket:
    s = socket.create_connection(far, 20)
    s.settimeout(None)
    s.sendall(f"tick {name} {n}\n".encode())
    return s


all_of_them = [(s, s.makefile("rb")) for s in map(connect, range(many))]
for i in range(sys.maxsize):
    round_begins = time.monotonic()
    for s, _ in all_of_them:
        s.sendall(b"%d\n" % i)
    for _, answers in all_of_them:
        if answers.readline() != b"%d\n" % i:
            sys.exit("a wrong answer")
    time.sleep(max(0.0, 1 - (time.monotonic() - round_begins)))
