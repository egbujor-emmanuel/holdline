"""Runs in the machine, and measures what the outside asks it to: round trips, a full-speed download, or an upload."""

import json
import socket
import sys
import time

name, far = sys.argv[1], (sys.argv[2], 9000)
TRIPS, SECONDS, PIECE = 1500, 3, 1 << 18


def connect(what: str) -> socket.socket:
    while True:
        try:
            s = socket.create_connection(far, 10)
            break
        except OSError:
            time.sleep(0.5)
    s.settimeout(None)
    s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    s.sendall(what.ljust(16).encode())
    return s


def trips(s: socket.socket) -> dict[str, float]:
    took = []
    for _ in range(TRIPS):
        begin = time.perf_counter()
        s.sendall(b"x")
        s.recv(1)
        took.append((time.perf_counter() - begin) * 1e6)
    took.sort()
    return {"median, us": took[TRIPS // 2], "p99, us": took[TRIPS * 99 // 100]}


def down(s: socket.socket) -> dict[str, float]:
    begin, got = time.perf_counter(), 0
    while piece := s.recv(PIECE):
        got += len(piece)
    return {"Mbit/s": got * 8e-6 / (time.perf_counter() - begin)}


def up(s: socket.socket) -> dict[str, float]:
    begin, sent, piece = time.perf_counter(), 0, bytes(PIECE)
    while time.perf_counter() - begin < SECONDS:
        s.sendall(piece)
        sent += len(piece)
    s.shutdown(socket.SHUT_WR)
    s.recv(1)
    return {"Mbit/s": sent * 8e-6 / (time.perf_counter() - begin)}


orders = connect(f"order {name}").makefile("rw")
for line in orders:
    what = line.strip()
    with connect(what) as s:
        print(json.dumps({"trips": trips, "down": down, "up": up}[what](s)), file=orders, flush=True)
