"""The server of a machine that has a lot is lost: a thousand connections, twelve public ports, twenty labels, tags and a
second disk. Beside it another machine waits for the same address and must not get it, and its owner has taken a point of
their own, which must stay. Nothing here helps: this opens connections, cuts the power and looks at what is there after."""

import sys
import time

from common import FAR, HERE, KEPT, OWN, Outside, cut_power, log_of, points, say, start, verdict, vx, wait_until, wait_until_dead

MANY, PORTS = 1000, 12
LABELS = KEPT | {f"team-{n:02}": "payments " * 20 for n in range(18)}
TAGS = {"nightly", "eu"}


def machine_named(name: str) -> dict:
    return next(m for m in vx("machine", "list")["machines"] if m["name"] == name)


def disks() -> list[dict]:
    return vx("disk", "list")["disks"]


def main() -> int:
    outside = Outside()
    second = vx("disk", "create", "1G", "--name", "trial-second")["id"]
    vx("disk", "wait", second)
    options = ("--block", f"data={second}:/data", *(word for tag in TAGS for word in ("--tag", tag)))
    code = (HERE / "inside_crowd.py").read_text()
    lost = start("own", LABELS, "python3", "-c", code, "own", FAR, str(MANY), options=options)
    wait_until(lambda: len(outside.of("own")) >= MANY, 60)
    say(f"{len(outside.of('own'))} of {MANY} connections are open")
    ports = {vx("port", "allocate", "ports", "tcp", "--to", f"{lost}:eth0:{8000 + n}")["id"]: 8000 + n for n in range(PORTS)}
    waiting = start("waiting", KEPT, "python3", "-c", (HERE / "inside.py").read_text(), "waiting", FAR)
    owners = vx("machine", "capture", lost, "--name", "the owners own")["id"]
    wait_until(lambda: any(p["id"] == owners and p["ready"] for p in points()), 30)
    time.sleep(5)
    begin = time.monotonic()
    time.sleep(5)
    before = outside.phase("before", begin, "own", wanted=MANY)["own"]

    begin = time.monotonic()
    vx("machine", "move", waiting, "--to", "worker-1", "--wait")
    cut_power("worker-0")
    say("worker-0 loses power; the machine that waits for the address runs on worker-1")
    wait_until_dead("worker-0")
    wait_until(lambda: outside.all_answer("own", 2.5), 60)
    after_the_cut = outside.phase("from the cut until all answer again", begin, "own", wanted=MANY)["own"]
    begin = time.monotonic()
    time.sleep(8)
    after = outside.phase("after it", begin, "own", wanted=MANY)["own"]

    copy = machine_named("own")
    led = {port["id"]: port["to"] for port in vx("port", "list")["ports"]}
    labels = {key: value for key, value in copy["labels"].items() if key != "holdline-carried"}
    in_use = {device["disk"] for m in vx("machine", "list")["machines"] for device in m["shape"]["devices"] if "disk" in device}
    checks = {
        "every connection goes on": before.well and after_the_cut.well and after.well,
        "it has every label and tag": labels == LABELS and set(copy["tags"]) == TAGS,
        "every public port leads to it": all(led[p]["machine"] == copy["id"] and led[p]["port"] == to for p, to in ports.items()),
        "the one that waits never had the address": OWN not in outside.sources.get("waiting", set()),
        "the owner's own point is there": any(p["id"] == owners for p in points()),
        "no point of the agents' is left of the lost one": not [
            p for p in points() if p["of"] == lost and "holdline-on" in p["labels"]
        ],
        "no disk is left over": all(d["id"] in in_use for d in disks() if "holdline-for" in d["labels"]),
    }
    for what, good in checks.items():
        say("ok " if good else "BAD", what)
    say("the agent on worker-1 says:\n" + log_of("worker-1", 90))
    return verdict("CROWDED", all(checks.values()))


if __name__ == "__main__":
    sys.exit(main())
