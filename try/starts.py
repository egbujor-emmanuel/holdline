"""Not a trial for main: does the program in a machine crash soon after the machine starts, and does that take a point?

Before each round the power of worker-0 is cut, and once it is back two machines start there: `plain`, and in turns `points` or `kept`. `plain` is virtax as it is and nothing touches it, of `points` virtax is
asked for one point after another from here, with nothing of Holdline's, and `kept` is Holdline's. All run the same program.
"""

import os
import signal
import subprocess
import sys
import threading
import time
from collections import Counter

from common import FAR, HERE, LOADS, TICKS, Outside, _env, cut_power, log_of, machines, on, say, start, vx, wait_until_dead, watch_console

LASTS = 55 * 60
WITHIN = 90.0  # a machine that has not opened its connections by then is looked into
SEEN = 3.0  # and one that has is watched for so long after


def points_over_and_over(machine: str, ended: threading.Event, taken: Counter) -> None:
    last = None
    while not ended.is_set():
        try:
            point = vx("machine", "capture", machine, "--name", "alone")
        except SystemExit:
            time.sleep(0.1)
            continue
        taken["points"] += 1
        if last:
            subprocess.run(["vx", "point", "remove", last], env=_env, capture_output=True)
        last = point.get("id") or point.get("point")
        time.sleep(0.3)


def main() -> int:
    outside, code = Outside(), (HERE / "inside.py").read_text()
    until, tried, bad, taken, turn = time.monotonic() + LASTS, Counter(), Counter(), Counter(), 0
    while time.monotonic() < until:
        turn += 1
        ended, ids, watching, hands = threading.Event(), {}, [], []
        try:
            node = "worker-0"
            for at, arm in enumerate(("kept" if turn % 2 else "points", "plain")):
                name = f"{arm}-{turn}-{at}"
                labels = {"holdline": "203.0.113.50", "holdline-keep": "yes"} if arm == "kept" else {}
                ids[name] = start(name, labels, "python3", "-c", code, name, FAR, node=node)
                watching.append(watch_console(ids[name], f"/tmp/console-{name}"))
                if arm == "points":
                    hands.append(threading.Thread(target=points_over_and_over, args=(ids[name], ended, taken), daemon=True))
                    hands[-1].start()
        except SystemExit as error:
            say(f"round {turn}: not every machine was made: {str(error)[:300]}")
        begin, whole = time.monotonic(), None
        ran: set[str] = set()  # a machine that has not begun to run yet is `stopped` as well
        crashed = False
        while time.monotonic() < begin + WITHIN and not crashed and (whole is None or time.monotonic() < whole + SEEN):
            if whole is None and all(len(outside.of(name)) == TICKS + LOADS for name in ids):
                whole = time.monotonic()
            now = {m["id"]: m["phase"] for m in machines() if m["id"] in ids.values()}
            crashed = any(phase != "running" and machine in ran for machine, phase in now.items())
            ran |= {machine for machine, phase in now.items() if phase == "running"}
            time.sleep(0.5)
        phases = {m["id"]: m["phase"] for m in machines()}
        for name, machine in ids.items():
            arm = name.split("-")[0]
            tried[arm] += 1
            opened, phase = len(outside.of(name)), phases.get(machine, "gone")
            if opened == TICKS + LOADS and phase == "running":
                continue
            node = "worker-0"
            how = on(node, f"sudo journalctl -u virtax-worker -o cat --no-pager --since -300s | grep 'command ended' | grep {machine}")
            if crashed and not how:
                tried[arm] -= 1
                continue  # the other one crashed, and this one was still on its way
            bad[f"{arm} CRASHED" if how else f"{arm} not open"] += 1
            say(f"BAD {name} ({machine}): {phase}, {'CRASHED: ' + how[-200:].strip() if how else 'not open'}, {opened} connections were open; its console:\n" + "".join([line for line in open(f"/tmp/console-{name}") if "attached" not in line and "phase" not in line][-25:]))
            said = [line for line in log_of(node, 90, "virtax-worker").splitlines() if machine in line or "WARN" in line or "ERROR" in line]
            say(f"virtax on {node}:\n" + "\n".join(line[:400] for line in said[-60:]))
            say(f"holdline on {node}:\n" + log_of(node, 90)[-3000:])
            say(f"the kernel of {node}:\n" + on(node, "sudo dmesg | tail -5"))
        ended.set()
        if turn % 15 == 0:
            say(f"round {turn}: " + f"tried {dict(tried)}, bad {dict(bad)}" + f", {taken['points']} points by hand")
        for hand in hands:
            hand.join(40)
        for watch in watching:
            os.killpg(watch.pid, signal.SIGTERM)
        cut_power("worker-0")  # the crash was seen on a server that had just come back
        wait_until_dead("worker-0")
        subprocess.run(["bash", str(HERE / "cluster/clean.sh")], capture_output=True)
    say("STARTS PASSED: " + f"tried {dict(tried)}, bad {dict(bad)}" + f", {taken['points']} points by hand")
    return 0


if __name__ == "__main__":
    sys.exit(main())
