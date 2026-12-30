"""What the trials share: the far side of every connection, the cluster's command line, and how to break a server."""

import hashlib
import json
import os
import resource
import shlex
import socket
import socketserver
import struct
import subprocess
import sys
import threading
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Iterable

RIG = Path("/var/lib/rig")
HERE = Path(__file__).parent
FAR = "203.0.113.200"  # a server on the outside: this host
OWN = "203.0.113.50"  # the address the machine asks for
LANS = {"ctl-0": 10, "worker-0": 20, "worker-1": 21, "ingress-0": 30, "ingress-1": 31}
OWN_ADDRESS = {"holdline": OWN}
KEPT = {"holdline": OWN, "holdline-keep": "yes"}
TICKS, LOADS = 4, 2  # what inside.py opens in each machine
KINDS = "tick", "load"
STUCK = 5.0  # a connection silent this long at the end of a phase is lost
SLOW = 60.0  # a start that takes longer than this is looked into
STARTS = 480.0  # so long a machine may take to start: on some of GitHub's computers one of plain virtax takes three minutes
BLOCK = 1024  # times a SHA-256, in one piece of a download
BYTES_ACKED = 120  # where the kernel says so in its struct tcp_info

_begun = time.monotonic()
_env = dict(os.environ)
for _line in (RIG / "vx.env").read_text().replace("export ", "").split():
    _name, _, _value = _line.partition("=")
    _env[_name] = _value


def say(*words: object) -> None:
    print(f"{time.monotonic() - _begun:7.2f}", *words, flush=True)


class Strain(threading.Thread):
    """Notes how long this computer, which is all five servers, had to wait for itself. One that is rented may stand still
    for a while, and what fails then says little about the machines on it."""

    EVERY = 10.0
    WAITS = {"for a processor": "cpu", "for the disk": "io", "for memory": "memory"}

    def __init__(self) -> None:
        super().__init__(daemon=True)
        self.rows: list[str] = []

    def _now(self) -> tuple[float, dict[str, float], float]:
        waited = {}
        for what, file in self.WAITS.items():
            some = Path(f"/proc/pressure/{file}").read_text().splitlines()[0]  # "some avg10=... total=<microseconds>"
            waited[what] = int(some.rpartition("=")[2]) / 1e6
        ticks = [int(word) for word in Path("/proc/stat").read_text().splitlines()[0].split()[1:9]]
        return time.monotonic(), waited, ticks[7] / os.sysconf("SC_CLK_TCK") / (os.cpu_count() or 1)

    def run(self) -> None:
        try:
            then, waited, taken = self._now()
            while True:
                time.sleep(self.EVERY)
                now, more, gone = self._now()
                shares = ", ".join(f"{what} {(more[what] - waited[what]) / (now - then):4.0%}" for what in self.WAITS)
                away = (gone - taken) / (now - then)
                self.rows.append(f"{then - _begun:7.2f} to {now - _begun:7.2f}  {shares}, taken by its own host {away:4.0%}")
                then, waited, taken = now, more, gone
        except OSError as error:
            self.rows.append(f"not known: {error}")


_strain = Strain()
_strain.start()


def verdict(name: str, passed: bool, *why: object) -> int:
    if not passed:
        say("how much of the time something here had to wait:\n" + "\n".join(_strain.rows))
    say(name, "PASSED" if passed else "FAILED", *why)
    return 0 if passed else 1


def vx(*words: str) -> Any:
    done = subprocess.run(["vx", "--json", *words], env=_env, capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"vx {' '.join(words[:3])}: {done.stdout} {done.stderr}")
    return json.loads(done.stdout) if done.stdout.strip().startswith(("{", "[")) else done.stdout


def machines() -> list[dict]:
    return vx("machine", "list")["machines"]


def points() -> list[dict]:
    return vx("point", "list")["points"]


def ssh(node: str, command: str) -> list[str]:
    return ["ssh", "-F", str(RIG / "ssh_config"), f"10.77.0.{LANS[node]}", command]


def on(node: str, command: str) -> str:
    """Runs a command on one of the cluster's nodes."""
    return subprocess.run(ssh(node, command), capture_output=True, text=True).stdout


def log_of(node: str, seconds: int, unit: str = "holdline") -> str:
    return on(node, f"sudo journalctl -u {unit} -o cat --no-pager --since -{seconds}s | tail -200")


def watch_console(machine: str, to: str) -> subprocess.Popen:
    """Writes down all that the machine's own kernel says, each line with its time, through moves and restarts."""
    follow = f"while true; do vx machine console {machine} < /dev/null 2>&1; echo; echo '(attached again)'; sleep 1; done"
    stamp = "import sys, time\nfor l in sys.stdin.buffer:\n    print(time.strftime('%H:%M:%S', time.gmtime()), l.decode(errors='replace').rstrip(), flush=True)"
    command = f"({follow}) | python3 -u -c {shlex.quote(stamp)} > {to}"
    return subprocess.Popen(["sh", "-c", command], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=_env, start_new_session=True)


def words_of(machine: str) -> str:
    """The last of what the program in the machine has written."""
    done = subprocess.run(["vx", "machine", "logs", machine, "--tail", "20"], env=_env, capture_output=True, text=True)
    return done.stdout + done.stderr


def private(machine: str) -> str:
    """The machine's address in the cluster."""
    return next(net["address"] for net in vx("machine", "get", machine)["shape"]["devices"] if net.get("address"))


def said_by(port: dict, within: float = 8) -> str:
    """What a machine says to who comes in by one of its public ports."""
    try:
        with socket.create_connection((port["address"], port["port"]), within) as s:
            return s.recv(64).decode()
    except OSError as error:
        return repr(error)


def packets(node: str) -> dict[str, int] | None:
    """What the agent on a node has counted, by what became of the packet; none while it is not reached."""
    said = on(node, "sudo holdline status --json")
    return json.loads(said)["packets"] if said.strip() else None


def carrier() -> str:
    """The ingress node that carries the machine's address, as the workers see it."""
    told = [json.loads(said) for node in ("worker-0", "worker-1") if (said := on(node, "sudo holdline status --json"))]
    newest = max(told, key=lambda state: state["at"]["secs_since_epoch"])
    return next(address["carrier"] for address in newest["addresses"] if address["address"] == OWN)


def cable(node: str, there: bool) -> None:
    """Pulls the node's cable in the cluster's own network, or puts it back. Its card to the outside stays as it is."""
    words = ["master", "lan"] if there else ["nomaster"]
    subprocess.run(["ip", "link", "set", f"l{LANS[node]}", *words], check=True)


def cut_power(node: str) -> None:
    """The node is a virtual machine of this host, and ends at once, as a server does when its power is cut."""
    subprocess.run(["systemctl", "kill", "-s", "KILL", f"rig-{node}"], check=True)


def kill_agent(node: str) -> None:
    on(node, "sudo systemctl kill -s KILL holdline")


def wait_until(what: Callable[[], object], within: float, every: float = 0.2) -> bool:
    until = time.monotonic() + within
    while time.monotonic() < until:
        if what():
            return True
        time.sleep(every)
    return False


def wait_until_dead(node: str) -> None:
    def dead() -> bool:
        return any(n["name"] == node and n["health"] == "dead" for n in vx("node", "list")["members"])

    say(f"the cluster says {node} is dead" if wait_until(dead, 90) else f"the cluster never gave {node} up")


@dataclass
class Flow:
    """One connection a machine opened, as the far side sees it."""

    machine: str
    kind: str  # tick: a number and its echo, over and over; load: a download without an end
    source: str
    port: int  # the machine's end of it
    at: list[float] = field(default_factory=list)  # when something was exchanged
    end: str | None = None
    wrong: str | None = None

    def silence(self, begin: float, end: float) -> float:
        times = [begin, *(at for at in self.at if begin <= at <= end), end]
        return max(b - a for a, b in zip(times, times[1:]))

    def goes_on(self, now: float, within: float = STUCK) -> bool:
        return self.end is None and self.wrong is None and bool(self.at) and self.at[-1] > now - within


@dataclass(frozen=True)
class Went:
    """How the connections of one machine did in a phase of a trial."""

    going: int
    all: int
    silence: float

    @property
    def well(self) -> bool:
        return self.going == self.all == TICKS + LOADS


def tcp_of(flow: Flow) -> str:
    """The far side's kernel on a connection: what it has sent and not heard of, and when it means to send it again."""
    return subprocess.run(["ss", "-tinom", "dst", flow.source, "dport", "=", f":{flow.port}"], capture_output=True, text=True).stdout


def _note_answers(s: socket.socket, flow: Flow) -> None:
    """Notes when the machine has said that it has more of a download. That more fits into this side's own buffer says less:
    after a silence TCP begins slowly, and it may take ten seconds until a buffer that was full has room for a block."""
    before = None
    while flow.end is None:
        try:
            has = struct.unpack_from("Q", s.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 128), BYTES_ACKED)[0]
        except OSError:
            return
        if has != before:
            flow.at.append(time.monotonic())
            before = has
        time.sleep(0.02)


class Outside:
    """The far side. It holds its end of each connection open and never opens one itself."""

    def __init__(self) -> None:
        resource.setrlimit(resource.RLIMIT_NOFILE, (4096, 4096))
        self.flows: list[Flow] = []
        self.sources: dict[str, set[str]] = {}  # of the new connection each machine makes every second
        outside = self

        class Handler(socketserver.BaseRequestHandler):
            def handle(self) -> None:
                outside._serve(self.request, *self.client_address)

        class Server(socketserver.ThreadingTCPServer):
            allow_reuse_address = daemon_threads = True
            request_queue_size = 4096

        threading.Thread(target=Server((FAR, 9000), Handler).serve_forever, daemon=True).start()

    def _serve(self, s: socket.socket, source: str, port: int) -> None:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 131072)
        lines = s.makefile("rb")
        what, machine, _ = lines.readline().decode().split()
        if what == "new":
            self.sources.setdefault(machine, set()).add(source)
            return
        flow = Flow(machine, what, source, port)
        self.flows.append(flow)
        try:
            (self._echo if what == "tick" else self._send)(s, lines, flow)
            flow.end = flow.end or "closed"
        except OSError as error:
            flow.end = str(error)

    @staticmethod
    def _echo(s: socket.socket, lines: Iterable[bytes], flow: Flow) -> None:
        for i, line in enumerate(lines):
            if line != b"%d\n" % i:
                flow.wrong = f"{line[:40]!r} in place of {i}"
                return
            s.sendall(line)
            flow.at.append(time.monotonic())

    @staticmethod
    def _send(s: socket.socket, _: Iterable[bytes], flow: Flow) -> None:
        threading.Thread(target=_note_answers, args=(s, flow), daemon=True).start()
        for i in range(sys.maxsize):
            s.sendall(hashlib.sha256(b"%d" % i).digest() * BLOCK)
            time.sleep(0.05)

    def of(self, machine: str) -> list[Flow]:
        return [flow for flow in self.flows if flow.machine == machine]

    def all_say_more(self, machine: str, within: float) -> bool:
        """Waits until every connection has carried two more numbers there and, as it should, back, and says how it went."""
        begin, flows = time.monotonic(), self.of(machine)
        before = [len(flow.at) for flow in flows]
        left = lambda: sum(len(flow.at) < was + 3 for flow, was in zip(flows, before))  # noqa: E731
        done = wait_until(lambda: not left(), within)
        end = time.monotonic()
        broken = [flow for flow in flows if flow.end or flow.wrong]
        say(
            f"{len(flows) - left()} of {len(flows)} connections said more within {end - begin:.1f} s, {len(broken)} are broken,"
            f" longest silence {max((flow.silence(begin, end) for flow in flows), default=0):.2f} s"
        )
        if broken:
            say("why they broke:", dict(Counter(flow.wrong or flow.end for flow in broken).most_common(5)))
        return done and not broken

    def all_answer(self, machine: str, within: float = 1.0) -> bool:
        now = time.monotonic()
        return all(flow.goes_on(now, within) for flow in self.of(machine))

    def back(self, name: str, lost: str, within: float) -> bool:
        """Waits until a copy of the lost machine runs, and every connection has said more since. An answer from just before
        the loss does not count, however soon the cluster sees that a server is gone."""
        copied = lambda: any(m["name"] == name and m["id"] != lost and m["phase"] == "running" for m in machines())  # noqa: E731
        copies, since = wait_until(copied, within), time.monotonic()
        return copies and wait_until(lambda: all(flow.at and flow.at[-1] > since for flow in self.of(name)), within)

    def phase(self, what: str, begin: float, *names: str) -> dict[str, Went]:
        """Says how each machine's connections did from `begin` until now."""
        end, went = time.monotonic(), {}
        for name in names:
            flows = self.of(name)
            going = sum(flow.goes_on(end) for flow in flows)
            quietest = {kind: max((f.silence(begin, end) for f in flows if f.kind == kind), default=0) for kind in KINDS}
            went[name] = Went(going, len(flows), max(quietest.values()))
            say(
                f"{what:44} {name:7} {going} of {len(flows)} connections go on, longest silence"
                f" {went[name].silence:5.2f} s ({', '.join(f'{kind} {quiet:.2f}' for kind, quiet in quietest.items())}),"
                f" seen from {', '.join(sorted({flow.source for flow in flows}))}"
            )
            for flow in flows:
                if not flow.goes_on(end) and not flow.end:
                    say(f"this one, a {flow.kind}, has been still for {end - max(flow.at, default=begin):.1f} s; what TCP here says of it:\n{tcp_of(flow)}")
        return went


def the_disk() -> str:
    return next(d["id"] for d in vx("disk", "list")["disks"] if d["name"] == "python")


def the_network() -> str:
    return next(n["id"] for n in vx("network", "list")["networks"] if n["name"] == "web")


def start(name: str, labels: dict[str, str], *command: str, options: Iterable[str] = (), node: str = "worker-0") -> str:
    """Starts a machine on a worker and gives its id."""
    disk = vx("disk", "copy", the_disk(), "--name", f"trial-{name}")["id"]
    marked = [word for key, value in labels.items() for word in ("--label", f"{key}={value}")]
    size = ["--cpus", "1", "--memory", "512M", "--on", node, "--net", f"eth0={the_network()}"]
    return vx("machine", "create", disk, "--name", name, *size, *marked, *options, "--", *command)["id"]


def look_into(outside: Outside, ids: dict[str, str]) -> None:
    """Says how far each machine has come whose connections are not all open, and what the servers know of it."""
    phases = {m["id"]: m["phase"] for m in machines()}
    for name, machine in ids.items():
        say(
            f"slow to start: {name} ({machine}, {private(machine)}) is {phases.get(machine, 'gone')}, {len(outside.of(name))} of"
            f" {TICKS + LOADS} connections open, new ones seen from {sorted(outside.sources.get(name, ()))}; it says:\n{words_of(machine)}"
        )
    for node in "worker-0", "worker-1", "ingress-0", "ingress-1":
        say(f"holdline on {node}:\n{on(node, 'sudo holdline status')}\n{log_of(node, 120)}")
    say("virtax on worker-0:\n" + log_of("worker-0", 120, "virtax-worker"))
    say("the queues on worker-0:\n" + on("worker-0", "sudo tc -s qdisc show | grep -A3 -E 'plug|tap'"))


def start_talking(outside: Outside, asked: dict[str, dict[str, str]]) -> dict[str, str]:
    """Starts machines that open six connections each, and gives their ids once all are open."""
    code = (HERE / "inside.py").read_text()
    ids = {name: start(name, labels, "python3", "-c", code, name, FAR) for name, labels in asked.items()}
    wanted = (TICKS + LOADS) * len(asked)
    count = lambda: sum(len(outside.of(name)) for name in asked)  # noqa: E731
    if not wait_until(lambda: count() >= wanted, SLOW):
        look_into(outside, ids)
        wait_until(lambda: count() >= wanted, STARTS - SLOW)
    say(f"{count()} of {wanted} connections open, from {', '.join(asked)}")
    if count() < wanted:
        sys.exit("the machines did not open their connections")
    return ids
