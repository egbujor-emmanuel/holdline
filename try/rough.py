"""Everything goes wrong for a kept machine, one thing after another.

The agent beside it is killed, and the next one finds a queue left of a machine long gone. The machine is moved live,
the agent is killed there, its server loses power, and the agent that carries it on is killed half way through. The
first word says when: `planned`, once it has written down what it is about to do; `stopped`, once it has stopped the lost
machine and not removed it yet; `removed`, or nothing, once the lost machine is removed; `queued`, while it makes the queue
that the copy's output is to wait in. A port given back at that moment must not keep the copy from being finished. With
`copied` the agent is killed once the copy is made, and the copy's owner removes it: then no other may be made. Nothing here helps: this opens connections, breaks things and watches from outside.
"""

import subprocess
import sys
import time

from common import KEPT, Outside, cut_power, kill_agent, log_of, machines, on, points, said_by, say, ssh, start_talking, verdict, vx, wait_until

# The whole rescue takes about a second, and its steps a few milliseconds each. So what the cluster answers this one agent is
# late from here on: a step that is done is seen at once from outside, and the agent takes the next one only when it hears so.
LATE = "0.5s"
ANSWER_LATE = f"""sudo sh -c 'tc qdisc del dev eth0 root 2>/dev/null; tc qdisc add dev eth0 root handle 1: prio bands 4 && tc qdisc add dev eth0 parent 1:4 netem delay {LATE} &&
tc filter add dev eth0 parent 1: protocol ip u32 match ip dst 10.77.0.20/32 match ip sport 7400 0xffff flowid 1:4 && echo late'"""
ANSWER_AT_ONCE = "sudo tc qdisc del dev eth0 root"
# Watched on the node itself: the queue is made within a few milliseconds.
KILL_AT_THE_QUEUE = """sudo sh -c 'agent=$(pidof holdline)
until set -- /sys/class/net/hl*; [ -e "$1" ]; do :; done; kill -9 $agent; pkill -9 -x tc; pkill -9 -x ip; echo killed'"""
LEFT = "hl4000000000"  # as the agent names the queue of a tap; none has a number this high


def said_of_points(node: str) -> str:
    """What virtax there wrote about points, and what it warned of, in the last minute."""
    command = "sudo journalctl -u virtax-worker -o short-precise --no-pager --since -60s | grep -E 'captured|in the pool|WARN|ERROR' | cut -c1-400 | tail -60"
    return on(node, command)


def stands(machine: str) -> str:
    """How far the rescue has come: the last of its steps that is done."""
    there = {m["id"]: m for m in machines()}
    if machine not in there:
        # Made is not enough: what counts is that it is written down.
        noted = any("holdline-copy" in p["labels"] for p in points())
        return "copied" if noted else "made" if there else "removed"
    if there[machine]["wanted"] != "running":
        return "stopped"
    return "planned" if any(p["labels"].get("holdline-taking") for p in points()) else "begun"


class Rescuer:
    """The agent on worker-0, which is to be killed in the middle of a rescue."""

    def __init__(self) -> None:
        late = on("ctl-0", ANSWER_LATE).strip()
        kill = "read -r _; sudo systemctl kill -s KILL holdline; echo killed"
        self.killer = subprocess.Popen(ssh("worker-0", kill), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        say("what the cluster answers worker-0 is", late or "NOT late")

    def is_killed(self, machine: str, when: str) -> bool:
        """Whether it was killed with that step done and the next one not."""
        wait_until(lambda: stands(machine) == when, 60, every=0)
        killed, _ = self.killer.communicate("now\n")
        found = stands(machine)
        on("ctl-0", ANSWER_AT_ONCE)
        say("when the agent that carries it on was killed, the lost machine was", found)
        return "killed" in killed and found == when


def is_left_alone(lost: str) -> bool:
    """Its owner removes the copy; then whether, a while later, none is there again and nothing of the rescue is left."""
    for copy in machines():
        vx("machine", "stop", copy["id"], "--wait", "--force")
        vx("machine", "remove", copy["id"])
    say("the owner has removed the copy")
    time.sleep(12)
    left = [p["id"] for p in points() if p["of"] == lost and {"holdline-on", "holdline-past"} & p["labels"].keys()]
    say("12 s later there are", [m["name"] for m in machines()], "machines, and of the rescue", left)
    say("the agent on worker-0 says:\n" + log_of("worker-0", 40))
    return not machines() and not left


def main() -> int:
    outside, fine = Outside(), []
    machine = start_talking(outside, {"own": KEPT})["own"]
    port, given_back = (vx("port", "allocate", "ports", "tcp", "--to", f"{machine}:eth0:8000") for _ in range(2))
    say("its public port answers:", said_by(port))

    def then(what: str, begin: float, least: float, within: float = 20) -> None:
        time.sleep(least)
        wait_until(lambda: outside.all_answer("own", 1.5), within)
        fine.append(outside.phase(what, begin, "own")["own"].well)
        if not fine[-1]:
            for node in ("worker-0", "worker-1"):
                say(f"the agent on {node} says:\n" + log_of(node, 60))
                say(f"virtax on {node} says:\n" + said_of_points(node))

    time.sleep(4)
    begin = time.monotonic()
    on("worker-0", f"sudo ip link add {LEFT} type dummy")
    kill_agent("worker-0")
    then("its agent is killed", begin, 7)
    tidy = not on("worker-0", f"ls -d /sys/class/net/{LEFT} 2>/dev/null").strip()
    say("the queue left of a machine long gone is", "removed" if tidy else "STILL THERE")

    begin = time.monotonic()
    vx("machine", "move", machine, "--to", "worker-1", "--wait")
    then(f"moved live to {vx('machine', 'get', machine)['on']}", begin, 5)
    kept_on = {p["labels"]["holdline-on"] for p in points() if "holdline-on" in p["labels"]}
    fine.append(kept_on == {"worker-1"})
    say("the points to carry it on from were taken on", *kept_on)

    begin = time.monotonic()
    kill_agent("worker-1")
    then("the agent there is killed", begin, 7)

    begin = time.monotonic()
    when = sys.argv[1] if len(sys.argv) > 1 else "removed"
    rescuer = None if when == "queued" else Rescuer()
    if rescuer is None:  # or the whole of it is over before the kill has come
        on("ctl-0", ANSWER_LATE)
    cut_power("worker-1")
    say("worker-1 loses power")
    # Killed too late it proves nothing: then the whole of it was done already.
    if rescuer is None:
        in_time = "killed" in on("worker-0", KILL_AT_THE_QUEUE) and "carried on" not in log_of("worker-0", 60)
        on("ctl-0", ANSWER_AT_ONCE)
    else:
        in_time = rescuer.is_killed(machine, when)
    say(f"the agent that carries it on is killed, {'in time' if in_time else 'TOO LATE'}; machines now:")
    say([(m["name"], m["phase"], f"to be {m['wanted']}") for m in machines()])
    vx("port", "release", given_back["id"])
    if when == "copied":
        return verdict("ONE THING AFTER ANOTHER", all(fine) and tidy and in_time and is_left_alone(machine))
    # From the copy on no connection is left to wake by itself, which TCP does only after half a minute or so.
    wait_until(lambda: any(m["id"] != machine and m["phase"] == "running" for m in machines()), 45)
    then("its server lost, its rescue killed half way", begin, 0, 10)
    then("after it", time.monotonic(), 6)

    there = said_by(port)
    say("its public port answers:", there)
    vx("port", "release", port["id"])
    say("the agent on worker-0 says:\n" + log_of("worker-0", 60))
    return verdict("ONE THING AFTER ANOTHER", all(fine) and tidy and in_time and there == "own")


if __name__ == "__main__":
    sys.exit(main())
