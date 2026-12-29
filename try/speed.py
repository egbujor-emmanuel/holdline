"""What an address of its own costs while nothing goes wrong: round trips and full speed both ways, for `own`, which has the
label `holdline` and is not kept, and `shared`, which is virtax as it is. One at a time on one worker, turn about."""

import json
import socket
import socketserver
import statistics
import sys
import threading
import time

from common import FAR, HERE, OWN_ADDRESS, STARTS, say, start, wait_until

ROUNDS = 5
SECONDS, PIECE = 3, 1 << 18
orders: dict[str, socket.SocketIO] = {}


class Handler(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        s: socket.socket = self.request
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        what, *name = s.recv(16, socket.MSG_WAITALL).decode().split()
        if what == "order":
            orders[name[0]] = s.makefile("rw")
            say(name[0], "is seen from", self.client_address[0])
            threading.Event().wait()
        elif what == "trips":
            while byte := s.recv(1):
                s.sendall(byte)
        elif what == "down":
            begin, piece = time.monotonic(), bytes(PIECE)
            while time.monotonic() - begin < SECONDS:
                s.sendall(piece)
        else:
            while s.recv(PIECE):
                pass
            s.sendall(b"k")


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = daemon_threads = True


def main() -> int:
    threading.Thread(target=Server((FAR, 9000), Handler).serve_forever, daemon=True).start()
    code = (HERE / "inside_speed.py").read_text()
    for name, labels in (("own", OWN_ADDRESS), ("shared", {})):
        start(name, labels, "python3", "-c", code, name, FAR)
    if not wait_until(lambda: len(orders) == 2, STARTS):
        sys.exit("the machines did not call")
    time.sleep(4)
    got: dict[tuple[str, str], dict[str, list[float]]] = {}
    for n in range(ROUNDS):
        for name in (("own", "shared"), ("shared", "own"))[n % 2]:
            for what in ("trips", "down", "up"):
                print(what, file=orders[name], flush=True)
                for unit, value in json.loads(orders[name].readline()).items():
                    got.setdefault((what, unit), {}).setdefault(name, []).append(value)
    for (what, unit), by in got.items():
        own, shared = statistics.median(by["own"]), statistics.median(by["shared"])
        each = "   ".join(f"{name} {[round(value) for value in values]}" for name, values in by.items())
        say(f"{what:5} {unit:10} own {own:6.0f}   shared {shared:6.0f}   own/shared {own / shared:.2f}   ({each})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
