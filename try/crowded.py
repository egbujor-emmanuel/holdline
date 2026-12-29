"""The server of a machine that has a lot is lost: two hundred connections, twelve public ports, twenty labels, tags and a
second disk. Beside it another machine waits for the same address and must not get it, its owner has taken a point of
their own, which must stay, and a kept neighbour on the same server opens tens of thousands of connections, half of them in
its name, to push its own out of what the agents know. Nothing here helps: this opens connections, cuts the power and looks at what is there after."""

import subprocess
import sys
import time

from common import (
    _env, FAR, HERE, KEPT, OWN, STARTS, Outside, cut_power, log_of, on, points, private, said_by, say, ssh, start, verdict, vx, wait_until,
    wait_until_dead, watch_console, words_of,
)

MANY, PORTS = 200, 12
SPEAKS = 120  # so long a slow computer may take until each has spoken; how long it was is said
NEXT = "203.0.113.51"  # the neighbour's address
LABELS = KEPT | {f"team-{n:02}": "payments " * 20 for n in range(18)}
TAGS = {"nightly", "eu"}


def machine_named(name: str) -> dict:
    return next(m for m in vx("machine", "list")["machines"] if m["name"] == name)


def disks() -> list[dict]:
    return vx("disk", "list")["disks"]


def main() -> int:
    ends = subprocess.Popen(["tcpdump", "-ni", "any", "-tt", "-l", "tcp port 9000 and (tcp[tcpflags] & (tcp-rst|tcp-fin) != 0) and host 203.0.113.50"], stdout=open("/tmp/ends", "w"), stderr=subprocess.DEVNULL)
    subprocess.Popen(["tcpdump", "-ni", "wan", "-s", "100", "-U", "-w", "/tmp/far.pcap", "tcp port 9000 and host 203.0.113.50"], stderr=subprocess.DEVNULL)
    on("worker-0", "sudo pkill tcpdump; sudo rm -f /tmp/own.pcap; which tcpdump || sudo apt-get install -yqq tcpdump; sudo systemd-run -q --unit cap-$RANDOM tcpdump -ni any -s 100 -U -Z root -w /tmp/own.pcap tcp port 9000")
    outside = Outside()
    second = vx("disk", "create", "1G", "--name", "trial-second")["id"]
    vx("disk", "wait", second)
    options = ("--block", f"data={second}:/data", *(word for tag in TAGS for word in ("--tag", tag)))
    code = (HERE / "inside_crowd.py").read_text()
    lost = start("own", LABELS, "python3", "-c", code, "own", FAR, str(MANY), options=options)
    subprocess.Popen(["vx", "machine", "logs", lost, "--follow"], stdout=open("/tmp/console", "w"), stderr=subprocess.STDOUT, env=_env)
    watch_console(lost, "/tmp/kernel")
    wait_until(lambda: len(outside.of("own")) >= MANY, STARTS)
    say(f"{len(outside.of('own'))} of {MANY} connections are open")
    if len(outside.of("own")) < MANY:
        say(f"the machine is {machine_named('own')['phase']}, and says:\n{words_of(lost)}")
        say("the agent on worker-0 says:\n" + log_of("worker-0", int(STARTS)))
        say("virtax on worker-0 says:\n" + log_of("worker-0", int(STARTS) + 20, "virtax-worker"))
        return verdict("CROWDED", False, "the machine did not open its connections")
    led_to = {8000 + n: vx("port", "allocate", "ports", "tcp", "--to", f"{lost}:eth0:{8000 + n}") for n in range(PORTS)}
    ports, first_port = {port["id"]: to for to, port in led_to.items()}, led_to[8000]
    start("waiting", KEPT, "python3", "-c", (HERE / "inside.py").read_text(), "waiting", FAR, node="worker-1")
    noisy = (HERE / "inside_noisy.py").read_text()
    start("noisy", KEPT | {"holdline": NEXT}, "python3", "-c", noisy, FAR, private(lost))
    flooded = wait_until(lambda: "flooded" in outside.sources, STARTS)
    say("the neighbour has said that it opens 20,000 connections, and as many in the other's name:", flooded)
    owners = vx("machine", "capture", lost, "--name", "the owners own")["id"]
    wait_until(lambda: any(p["id"] == owners and p["ready"] for p in points()), 30)
    before = len(outside.of("own")) == MANY and outside.all_say_more("own", SPEAKS)

    if not before:
        say("the machine says:", words_of(lost)[-1500:])
        say("the ends so far:\n" + "".join(open("/tmp/ends").readlines()[:20]))
        say("rounds on worker-0:\n" + log_of("worker-0", 150)[-9000:])
        say("load on worker-0:", on("worker-0", "uptime; top -bn1 | head -14; tc -s qdisc show | grep -A3 plug"))
    subprocess.run(ssh("worker-0", "sudo cat /tmp/own.pcap"), stdout=open("/tmp/own.pcap", "wb"))
    say("the owner of the connections says:\n" + "".join(open("/tmp/console").readlines()[-60:]))
    say("its kernel says:\n" + "".join(open("/tmp/kernel").readlines()[-150:]))
    cut_power("worker-0")
    say("worker-0 loses power; the machine that waits for the address runs on worker-1")
    wait_until_dead("worker-0")
    after = outside.all_say_more("own", SPEAKS)

    say("the ends of connections as the network saw them:\n" + "".join(open("/tmp/ends").readlines()[:20]))
    if any(f.end or f.wrong for f in outside.of("own")):
        own = outside.of("own")
        say("each: place, how many said, how long ago, why", [(own.index(f), len(f.at), round(time.monotonic() - f.at[-1], 1) if f.at else None, f.wrong or f.end) for f in own if f.end or f.wrong][:20])
        for node in ("ingress-0", "ingress-1", "worker-1"): say(node, log_of(node, 300)[-6000:])
    begin, on_the_disk = time.monotonic(), said_by(first_port, 40)
    say(f"asked for what is on its second disk, it says {on_the_disk!r} after {time.monotonic() - begin:.1f} s")
    copy = machine_named("own")
    led = {port["id"]: port["to"] for port in vx("port", "list")["ports"]}
    labels = {key: value for key, value in copy["labels"].items() if key not in ("holdline-carried", "holdline-has")}
    in_use = {device["disk"] for m in vx("machine", "list")["machines"] for device in m["shape"]["devices"] if "disk" in device}
    checks = {
        "the neighbour got to say more than its share": flooded,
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
    say("the agent on worker-1 says:\n" + log_of("worker-1", 90))
    return verdict("CROWDED", all(checks.values()))


if __name__ == "__main__":
    sys.exit(main())
