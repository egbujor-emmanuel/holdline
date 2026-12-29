"""The server a machine runs on is cut off from every other, and runs on: so does the machine on it, which knows nothing.

A copy carries on elsewhere. Then the cut is mended, and the old machine must not say a word: two of it would speak with
one address. Nothing here helps: this opens connections, cuts, mends and watches from outside, and on the server that is cut
off it notes ten times a second what the agent has counted there.
"""

import json
import subprocess
import sys
import time

from common import KEPT, Outside, cable, log_of, on, packets, say, ssh, start_talking, verdict, wait_until, wait_until_dead

HELD, LET_GO, LEFT = "held until a point is safe", "let go", "left the machine"
# What came as far as the way out was not held, whatever became of it there.
OUT = LEFT, "dropped: no ingress node carries the address", "dropped: machine has no address of its own"
NOTES = "/tmp/notes"
WATCH = f"""import json, pathlib, subprocess, time
with open({NOTES!r}, "w") as notes:
    while True:
        said = json.loads(subprocess.run(["holdline", "status", "--json"], capture_output=True).stdout)
        runs = subprocess.run(["pgrep", "-x", "virtax-vmm"], capture_output=True).returncode == 0
        print(json.dumps([time.time(), runs, said["packets"]]), file=notes, flush=True)
        time.sleep(0.1)
"""
# What was let go in the instant of the cut may still be counted.
AT_ONCE = 1.0


def begin_notes() -> float:
    """Has notes taken on worker-0 from now on, and says how far its clock is ahead of this one."""
    begin = "cat > /root/notes.py; systemctl stop notes; systemctl reset-failed notes; systemd-run -q --unit notes python3 /root/notes.py"
    subprocess.run(ssh("worker-0", f"sudo sh -c '{begin}' 2>/dev/null"), input=WATCH, text=True, check=True)
    return float(on("worker-0", "date +%s.%N")) - time.time()


def was_quiet(cut: float, mended: float) -> bool:
    """Whether the old machine ran on and spoke between the two times, and nothing of it got out from the first one on."""
    notes = [json.loads(line) for line in on("worker-0", f"cat {NOTES}").splitlines()[:-1]]
    behind = [note for note in notes if cut + AT_ONCE < note[0] < mended]
    after = [note for note in notes if note[0] >= mended]
    if len(behind) < 10 or not after:
        say(f"BAD: only {len(behind)} notes were taken behind the cut, and {len(after)} after it")
        return False
    first, last, end = behind[0], behind[-1], after[-1]
    ran = max((note[0] - cut for note in notes if note[1]), default=0)
    say(f"the old machine ran on for {ran:.1f} s after the cut; noted {len(behind)} times behind it and {len(after)} times after")
    for what in (HELD, LET_GO, *OUT):
        say(f"  {what}: {first[2][what]} {AT_ONCE:.0f} s after the cut, {last[2][what]} at its end, {end[2][what]} at last")
    spoke = last[2][HELD] > first[2][HELD]
    return spoke and all(end[2][what] == first[2][what] for what in (LET_GO, *OUT))


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT})
    time.sleep(3)
    begin = time.monotonic()
    time.sleep(4)
    before = outside.phase("before", begin, "own")["own"]

    # Before the cut, for nobody gets there after it.
    ahead = begin_notes()

    begin, cut = time.monotonic(), time.time() + ahead
    cable("worker-0", there=False)
    say("worker-0 is cut off, and runs on with the machine on it")
    wait_until_dead("worker-0")
    wait_until(lambda: outside.all_answer("own"), 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]

    begin, mended = time.monotonic(), time.time() + ahead
    cable("worker-0", there=True)
    say("the cut is mended")
    time.sleep(12)
    after = outside.phase("the 12 s after it is mended", begin, "own")["own"]
    wait_until(lambda: packets("worker-0") is not None, 10)
    quiet = was_quiet(cut, mended)
    on("worker-0", "sudo systemctl stop notes")
    say("the agent on worker-0 says:\n" + log_of("worker-0", 60))
    went_on = before.well and lost.well and after.well
    return verdict("CUT OFF, THEN MENDED", went_on and quiet, f"connections held: {went_on}; the old one is quiet: {quiet}")


if __name__ == "__main__":
    sys.exit(main())
