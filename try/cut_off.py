"""The server a machine runs on is cut off from every other, and runs on: so does the machine on it, which knows nothing.

A copy carries on elsewhere. Then the cut is mended, and the old machine must not say a word: two of it would speak with
one address. Nothing here helps: this opens connections, cuts, mends and watches from outside.
"""

import json
import subprocess
import sys
import time

from common import KEPT, Outside, log_of, on, say, start_talking, verdict, wait_until, wait_until_dead


def cable(*to: str) -> None:
    subprocess.run(["ip", "link", "set", "l20", *to], check=True)


def let_go() -> int | None:
    """How many packets the agent on worker-0 ever let out of a kept machine; none while it is not reached."""
    said = on("worker-0", "sudo holdline status --json")
    return json.loads(said)["packets"]["let go"] if said.strip() else None


def main() -> int:
    outside = Outside()
    start_talking(outside, {"own": KEPT})
    time.sleep(3)
    begin = time.monotonic()
    time.sleep(4)
    before = outside.phase("before", begin, "own")["own"]

    begin = time.monotonic()
    cable("nomaster")
    say("worker-0 is cut off, and runs on with the machine on it")
    wait_until_dead("worker-0")
    wait_until(lambda: outside.all_answer("own"), 45)
    lost = outside.phase("from the cut until all answer again", begin, "own")["own"]

    cable("master", "lan")
    say("the cut is mended")
    wait_until(lambda: let_go() is not None, 10)
    begin, first = time.monotonic(), let_go()
    time.sleep(12)
    after, last = outside.phase("the 12 s after it is mended", begin, "own")["own"], let_go()
    say(f"packets of the old machine let go: {first} just after, {last} at the end")
    say("the agent on worker-0 says:\n" + log_of("worker-0", 60))
    held, quiet = before.well and lost.well and after.well, first is not None and first == last
    return verdict("CUT OFF, THEN MENDED", held and quiet, f"connections held: {held}; the old one is quiet: {quiet}")


if __name__ == "__main__":
    sys.exit(main())
