"""Runs in the machine: everything that is not a plain TCP connection to the outside, tried once, and told to the outside."""

import errno
import hashlib
import json
import os
import socket
import struct
import sys
import threading
import time
from typing import Callable

name, far, narrow, peer = sys.argv[1:5]
told: dict[str, object] = {}
knocks = {"tcp": 0, "udp": 0}  # what came to the doors below from the outside
ECHO, UNREACHABLE, TOO_LATE = 0, 3, 11
TCP_MTU = 14  # IP_MTU


def tcp_door() -> None:
    with socket.create_server(("", 8000)) as door:
        while True:
            s, (source, _) = door.accept()
            with s:
                s.sendall(f"{name} {source}".encode())
            knocks["tcp"] += source == far


def udp_door() -> None:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as door:
        door.bind(("", 5353))
        while True:
            door.recvfrom(9000)
            knocks["udp"] += 1


def tried(what: str, do: Callable[[], object]) -> None:
    try:
        told[what] = do()
    except OSError as error:
        told[what] = f"failed: {errno.errorcode.get(error.errno or 0, error)}"
    tell("so far")


def udp(port: int, size: int, times: int = 5) -> list[object]:
    """How many of so many came back whole, and the address the far side saw them come from."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.settimeout(1)
        s.connect((far, port))
        good, seen = 0, b""
        for i in range(times):
            body = hashlib.sha256(b"%d" % i).digest() * (size // 32)
            s.send(body)
            try:
                seen, _, back = s.recv(65000).partition(b"|")
            except TimeoutError:
                continue
            good += back == body
        return [good, times, seen.decode()]


def checksum(data: bytes) -> int:
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total >> 16) + (total & 0xFFFF)
    return ~total & 0xFFFF


def ping(to: str, number: int, size: int = 56, ttl: int = 64) -> list[object] | None:
    """Who answered an echo, and with which message."""
    mine = os.getpid() & 0xFFFF
    body = b"h" * size
    head = struct.pack("!BBHHH", 8, 0, checksum(struct.pack("!BBHHH", 8, 0, 0, mine, number) + body), mine, number)
    with socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP) as s:
        s.setsockopt(socket.IPPROTO_IP, socket.IP_TTL, ttl)
        s.sendto(head + body, (to, 0))
        end = time.monotonic() + 1
        while (left := end - time.monotonic()) > 0:
            s.settimeout(left)
            try:
                packet, (who, _) = s.recvfrom(65000)
            except TimeoutError:
                return None
            message = packet[(packet[0] & 15) * 4 :]
            about = message
            if message[0] in (UNREACHABLE, TOO_LATE):  # quotes the packet it is about
                about = message[8 + (message[8] & 15) * 4 :]
            if message[0] in (ECHO, UNREACHABLE, TOO_LATE) and struct.unpack("!HH", about[4:8]) == (mine, number):
                return [who, message[0]]
    return None


def send_through_narrow_link() -> list[object]:
    """A megabyte through a link narrower than ours. It arrives only if the outside's "too big" finds its way back."""
    body = os.urandom(1 << 20)
    with socket.create_connection((narrow, 9000), 5) as s:
        s.settimeout(10)
        s.sendall(b"%d\n" % len(body) + body)
        whole = s.makefile().readline().strip() == hashlib.sha256(body).hexdigest()
        return [whole, s.getsockopt(socket.IPPROTO_IP, TCP_MTU)]


def neighbour() -> str:
    for left in reversed(range(20)):
        try:
            with socket.create_connection((peer, 8000), 5) as s:
                return s.recv(100).decode()
        except OSError:
            if not left:
                raise
            time.sleep(1)
    return ""


def answers_to_an_open_flow() -> list[str]:
    """The far side answers from the port that was asked, and from another one."""
    got: list[str] = []
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.settimeout(2)
        s.sendto(b"both", (far, 9002))
        try:
            while True:
                got.append(s.recv(100).decode())
        except TimeoutError:
            return got


def tell(what: str) -> None:
    try:
        with socket.create_connection((far, 9000), 5) as s:
            s.sendall(json.dumps({"name": name, "what": what, "told": told, "knocks": knocks}).encode())
    except OSError:
        pass  # what is told next has it all again


for door in (tcp_door, udp_door):
    threading.Thread(target=door, daemon=True).start()
tried("udp", lambda: udp(9001, 512))
tried("udp in pieces", lambda: udp(9001, 4096))
tried("udp that its rules deny", lambda: udp(9999, 512, 2))
tried("ping", lambda: ping(far, 1))
tried("ping in pieces", lambda: ping(far, 2, 4000))
tried("path", lambda: [ping(narrow, 10 + ttl, ttl=ttl) for ttl in range(1, 5)])
tried("narrow link", send_through_narrow_link)
tried("a name", lambda: bool(socket.gethostbyname("example.com")))
tried("neighbour", neighbour)
tried("answers to an open flow", answers_to_an_open_flow)
while True:
    tell("tried")
    time.sleep(1)
