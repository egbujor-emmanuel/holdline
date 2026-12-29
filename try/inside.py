"""Runs in the machine. It opens connections to the outside once and never again, and checks every byte that comes."""

import hashlib
import socket
import sys
import threading
import time

name, far = sys.argv[1], (sys.argv[2], 9000)


def connect(what: str) -> socket.socket:
    s = socket.create_connection(far, 20)
    s.settimeout(None)
    s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    s.sendall(what.encode())
    return s


def tick(n: int) -> None:
    """Says the next number once the last has come back. Ends, and with it the connection, at a wrong answer."""
    with connect(f"tick {name} {n}\n") as s:
        answers = s.makefile("rb")
        for i in range(sys.maxsize):
            s.sendall(b"%d\n" % i)
            if answers.readline() != b"%d\n" % i:
                return
            time.sleep(0.05)


def load(n: int) -> None:
    """A download that never ends. Ends, and with it the connection, at a wrong byte."""
    with connect(f"load {name} {n}\n") as s:
        body = s.makefile("rb")
        for i in range(sys.maxsize):
            if body.read(32768) != hashlib.sha256(b"%d" % i).digest() * 1024:
                return


def greet() -> None:
    """For who comes in by a public port."""
    with socket.create_server(("", 8000)) as door:
        while True:
            s, _ = door.accept()
            with s:
                s.sendall(name.encode())


threading.Thread(target=greet, daemon=True).start()
for n in range(4):
    threading.Thread(target=tick, args=(n,), daemon=True).start()
for n in range(2):
    threading.Thread(target=load, args=(n,), daemon=True).start()
while True:
    time.sleep(1)
    try:
        connect(f"new {name} 0\n").close()
    except OSError:
        pass
