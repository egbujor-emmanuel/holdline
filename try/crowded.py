"""The server of a machine that has a lot is lost: a thousand connections, twelve public ports, twenty labels, tags and a
second disk. Beside it another machine waits for the same address and must not get it, its owner has taken a point of
their own, which must stay, and a kept neighbour on the same server opens tens of thousands of connections, half of them in
its name, to push its own out of what the agents know. Nothing here helps: this opens connections, cuts the power and looks at what is there after."""

import sys
import time

from common import (
    FAR, HERE, KEPT, OWN, STARTS, Outside, cut_power, log_of, on, packets, points, private, said_by, say, start, verdict, vx, wait_until,
    wait_until_dead, words_of,
)

MANY, PORTS = 1000, 12
NEXT = "203.0.113.51"  # the neighbour's address
PAST = "opened a connection past its share, which a takeover will not know"
LABELS = KEPT | {f"team-{n:02}": "payments " * 20 for n in range(18)}
TAGS = {"nightly", "eu"}


def machine_named(name: str) -> dict:
    return next(m for m in vx("machine", "list")["machines"] if m["name"] == name)


def disks() -> list[dict]:
    return vx("disk", "list")["disks"]


THREADS = "sudo sh -c 'for t in /proc/[0-9]*/task/*; do grep -q virtax-cpu $t/comm 2>/dev/null && echo $(echo $t | cut -d/ -f3) $(sed \"s/.*) //\" $t/stat | cut -d\" \" -f12,13,41); done; head -1 /proc/stat'"


def watch(outside, node, seconds) -> None:
    """The processors of the node's machines (process, user, system, guest ticks) and what was exchanged, every five seconds."""
    for _ in range(seconds // 5):
        n, t = sum(len(f.at) for f in outside.of("own")), time.monotonic(); time.sleep(5)
        say("exchanges a second", round((sum(len(f.at) for f in outside.of("own")) - n) / (time.monotonic() - t)), "|", on(node, THREADS).replace("\n", " ; "))


def main() -> int:
    apart = sys.argv[1]
    for node in ("worker-0", "worker-1"):
        say(on(node, f"sudo mkdir -p /etc/systemd/system/holdline.service.d; printf '[Service]\\nEnvironment=HOLDLINE_APART_MS={apart}\\n' | sudo tee /etc/systemd/system/holdline.service.d/apart.conf; sudo systemctl daemon-reload; sudo systemctl restart holdline"))
    time.sleep(5)
    outside = Outside()
    second = vx("disk", "create", "1G", "--name", "trial-second")["id"]
    vx("disk", "wait", second)
    options = ("--block", f"data={second}:/data", *(word for tag in TAGS for word in ("--tag", tag)))
    code = (HERE / "inside_crowd.py").read_text()
    lost = start("own", LABELS, "python3", "-c", code, "own", FAR, str(MANY), options=options)
    wait_until(lambda: len(outside.of("own")) >= MANY, STARTS)
    say(f"{len(outside.of('own'))} of {MANY} connections are open")
    if len(outside.of("own")) < MANY:
        say(f"the machine is {machine_named('own')['phase']}, and says:\n{words_of(lost)}")
        say("the agent on worker-0 says:\n" + log_of("worker-0", int(STARTS)))
        return verdict("CROWDED", False, "the machine did not open its connections")
    led_to = {8000 + n: vx("port", "allocate", "ports", "tcp", "--to", f"{lost}:eth0:{8000 + n}") for n in range(PORTS)}
    ports, first_port = {port["id"]: to for to, port in led_to.items()}, led_to[8000]
    start("waiting", KEPT, "python3", "-c", (HERE / "inside.py").read_text(), "waiting", FAR, node="worker-1")
    noisy = (HERE / "inside_noisy.py").read_text()
    start("noisy", KEPT | {"holdline": NEXT}, "python3", "-c", noisy, FAR, private(lost))
    owners = vx("machine", "capture", lost, "--name", "the owners own")["id"]
    wait_until(lambda: any(p["id"] == owners and p["ready"] for p in points()), 30)
    before = len(outside.of("own")) == MANY and outside.all_say_more("own", 90)
    say("connections the neighbour opened past its share:", (packets("worker-0") or {}).get(PAST))

    watch(outside, "worker-0", 30)
    say("rounds\n" + on("worker-0", "sudo journalctl -u holdline -o cat --no-pager --since -40s | grep -E 'a round|WARN|ERROR' | tail -40"))
    say({k: v for k, v in (packets("worker-0") or {}).items() if v})
    cut_power("worker-0")
    say("worker-0 loses power; the machine that waits for the address runs on worker-1")
    wait_until_dead("worker-0")
    after = outside.all_say_more("own", 120)

    if any(f.end or f.wrong for f in outside.of("own")):
        time.sleep(60); outside.all_say_more("own", 5)  # does it spread
    begin, on_the_disk = time.monotonic(), said_by(first_port, 40)
    say(f"asked for what is on its second disk, it says {on_the_disk!r} after {time.monotonic() - begin:.1f} s")
    copy = machine_named("own")
    led = {port["id"]: port["to"] for port in vx("port", "list")["ports"]}
    labels = {key: value for key, value in copy["labels"].items() if key not in ("holdline-carried", "holdline-has")}
    in_use = {device["disk"] for m in vx("machine", "list")["machines"] for device in m["shape"]["devices"] if "disk" in device}
    checks = {
        "every connection goes on": before and after and len(outside.of("own")) == MANY,
        "it has every label and tag": labels == LABELS and set(copy["tags"]) == TAGS,
        "every public port leads to it": all(led[p]["machine"] == copy["id"] and led[p]["port"] == to for p, to in ports.items()),
        "the one that waits got out, and never by the address": OWN not in outside.sources.get("waiting", {OWN}),
        "what was written on the second disk is there": on_the_disk == "on the disk\n",
        "the owner's own point is there": any(p["id"] == owners for p in points()),
        "no point of the agents' is left of the lost one": not [
            p for p in points() if p["of"] == lost and "holdline-on" in p["labels"]
        ],
        "no disk is left over": all(d["id"] in in_use for d in disks() if "holdline-for" in d["labels"]),
    }
    for what, good in checks.items():
        say("ok " if good else "BAD", what)
    if not after:
        say(f"the copy is {copy['phase']}, and says:\n{words_of(copy['id'])}")
    say("the agent on worker-1 says:\n" + on("worker-1", "sudo journalctl -u holdline -o cat --no-pager --since -300s | grep -vE 'a round|not kept on that worker yet' | tail -60; sudo journalctl -u holdline -o cat --no-pager --since -120s | grep 'a round' | head -50"))
    return verdict("CROWDED", all(checks.values()))


if __name__ == "__main__":
    sys.exit(main())
