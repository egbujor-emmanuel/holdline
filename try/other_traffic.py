"""What is not a plain TCP connection: UDP, ping, packets in pieces, a narrow link on the way, the rules for what a machine
may send, neighbours, public ports, and what nobody asked for. `own` has the label `holdline`; `shared` is virtax as it is."""

import json
import socket
import subprocess
import sys
import threading
import time
from typing import Callable

from common import FAR, HERE, OWN, OWN_ADDRESS, STARTS, say, start, verdict, vx, wait_until

GATEWAY, NARROW = "203.0.113.1", "198.51.100.2"
SINK = """
import hashlib, socket
server = socket.create_server(("198.51.100.2", 9000))
while True:
    s, _ = server.accept()
    s.settimeout(15)
    try:
        lines = s.makefile("rb")
        s.sendall(hashlib.sha256(lines.read(int(lines.readline()))).hexdigest().encode() + b"\\n")
    except (OSError, ValueError):
        pass
    s.close()
"""
told: dict[str, dict] = {}
knocks: dict[str, dict] = {}
sources: dict[str, set[str]] = {}
done: set[str] = set()


def forever(do: Callable[[], None]) -> None:
    threading.Thread(target=do, daemon=True).start()


def listen() -> None:
    server = socket.create_server((FAR, 9000), backlog=64)
    while True:
        s, (source, _) = server.accept()
        threading.Thread(target=hear, args=(s, source), daemon=True).start()


def hear(s: socket.socket, source: str) -> None:
    with s:
        said = json.loads(s.makefile("rb").read() or "null")
    if not said:
        return
    name = said["name"]
    knocks[name] = said["knocks"]
    sources.setdefault(name, set()).add(source)
    told[name] = said["told"]
    if said["what"] == "tried":
        done.add(name)


def udp_socket(port: int = 0) -> socket.socket:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((FAR, port))
    return s


def echo(port: int) -> None:
    s = udp_socket(port)
    while True:
        body, caller = s.recvfrom(65000)
        s.sendto(caller[0].encode() + b"|" + body, caller)


def answer_twice() -> None:
    asked, other = udp_socket(9002), udp_socket(9003)
    while True:
        _, caller = asked.recvfrom(100)
        other.sendto(b"stranger", caller)
        time.sleep(0.2)
        asked.sendto(b"friend", caller)


def narrow_link(there: bool) -> None:
    """A network behind this host, on a link that takes no packet over 1200 bytes."""
    quiet = {"shell": True, "stderr": subprocess.DEVNULL}
    subprocess.run("ip netns pids narrow | xargs -r kill; ip netns del narrow; ip link del narrow0", **quiet)
    if not there:
        return
    for command in (
        "netns add narrow",
        "link add narrow0 mtu 1200 type veth peer name out mtu 1200 netns narrow",
        "addr add 198.51.100.1/24 dev narrow0",
        "link set narrow0 up",
        "-n narrow addr add 198.51.100.2/24 dev out",
        "-n narrow link set out up",
        "-n narrow route add default via 198.51.100.1 advmss 1400",  # or it would ask for small packets itself
    ):
        subprocess.run(["ip", *command.split()], check=True)
    subprocess.Popen(["ip", "netns", "exec", "narrow", sys.executable, "-c", SINK])


def knock() -> bool:
    """Tries what nobody asked for at the machine's own address: whether anything answered."""
    with socket.socket() as s:
        s.bind((FAR, 0))
        s.settimeout(3)
        opened = s.connect_ex((OWN, 8000)) == 0
    with udp_socket() as s:
        for _ in range(5):
            s.sendto(b"hello", (OWN, 5353))
    pinged = subprocess.run(["ping", "-c", "2", "-W", "1", "-I", FAR, OWN], capture_output=True).returncode == 0
    return opened or pinged


def greeted(machine: str) -> str:
    port = vx("port", "allocate", "ports", "tcp", "--to", f"{machine}:eth0:8000")
    time.sleep(2)
    try:
        with socket.create_connection((port["address"], port["port"]), 5) as s:
            return s.recv(100).decode()
    except OSError as error:
        return str(error)
    finally:
        vx("port", "release", port["id"])


def main() -> int:
    for do in (listen, lambda: echo(9001), lambda: echo(9999), answer_twice):
        forever(do)
    code = (HERE / "inside_other.py").read_text()
    ids = {}
    for name, peer, labels in (("own", "shared", OWN_ADDRESS), ("shared", "own", {})):
        options = ("--known-as", f"eth0={name}", "--egress", f"eth0=deny {FAR}/32 udp 9999")
        ids[name] = start(name, labels, "python3", "-c", code, name, FAR, NARROW, peer, options=options)
    if not wait_until(lambda: len(done) == 2, STARTS + 75):
        return verdict("OTHER TRAFFIC", False, f"all is tried on {done or 'none'} of two; heard so far:", told)
    public = greeted(ids["own"])
    before = dict(knocks["own"])
    answered = knock()
    time.sleep(2.5)

    own, shared = told["own"], told["shared"]
    checks = {
        "leaves from its own address": sources["own"] == {OWN} and OWN not in sources["shared"],
        "udp": own["udp"] == [5, 5, OWN],
        "udp in pieces": own["udp in pieces"] == [5, 5, OWN],
        "udp that its rules deny": own["udp that its rules deny"][0] == 0,
        "ping": own["ping"] == [FAR, 0],
        "ping in pieces": own["ping in pieces"] == [FAR, 0],
        "path": [NARROW, 0] in own["path"] and [GATEWAY, 11] in own["path"],
        "narrow link": own["narrow link"] == [True, 1200],
        "a name": own["a name"] is True,
        "neighbour": own["neighbour"].startswith("shared 10."),
        "a neighbour finds it": shared["neighbour"].startswith("own 10."),
        "answers to an open flow": own["answers to an open flow"] == ["friend"],
        "a public port of virtax's": public.startswith("own "),
        "what nobody asked for": not answered and before == knocks["own"],
    }
    for what, good in checks.items():
        say(f"{'ok ' if good else 'BAD'} {what:28} own {own.get(what, '-')}   shared {shared.get(what, '-')}")
    say("came to the doors of own before and after a stranger knocked:", before, knocks["own"], "public port:", public)
    return verdict("OTHER TRAFFIC", all(checks.values()))


if __name__ == "__main__":
    narrow_link(True)
    try:
        code = main()
    finally:
        narrow_link(False)
    sys.exit(code)
