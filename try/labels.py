"""Labels taken off and put back while the machine runs, and new machines that get a private address the moment a kept one
gives it up: none of them may be taken for the one before, and fall silent for it. And one that is older than the machine
that has an address asks for the same: it does not get it."""

import json
import sys
import time

from common import KEPT, OWN, OWN_ADDRESS, Outside, on, private, say, start, start_talking, verdict, vx, wait_until


def relabel(machine: str, labels: dict[str, str]) -> None:
    vx("machine", "update", machine, *(word for key, value in labels.items() for word in ("--label", f"{key}={value}")))


def main() -> int:
    outside, fine = Outside(), []
    older = start_talking(outside, {"older": {}})["older"]
    first = start_talking(outside, {"first": KEPT})["first"]
    time.sleep(2)

    def go_on(what: str) -> None:
        begin = time.monotonic()
        time.sleep(5)
        fine.append(outside.phase(what, begin, "first")["first"].well)

    go_on("kept")
    relabel(first, OWN_ADDRESS)
    go_on("not kept any more")
    relabel(first, KEPT)
    go_on("kept again")
    relabel(older, KEPT)
    go_on("an older one asks for its address")
    refused = json.loads(on("worker-0", "sudo holdline status --json"))["refused"]
    say("refused:", refused)
    fine.append([machine for machine, _ in refused] == [older] and OWN not in outside.sources["older"])
    vx("machine", "stop", older, "--wait", "--force")
    vx("machine", "remove", older)
    address = private(first)

    # The lowest address that is free is the next one's: one that is made now and stays has the older one's.
    start("beside", {}, "sleep", "3600")

    for name, labels in (("second", OWN_ADDRESS), ("third", KEPT), ("fourth", {})):
        for machine in (m for m in vx("machine", "list")["machines"] if m["name"] != "beside"):
            vx("machine", "stop", machine["id"], "--wait", "--force")
            vx("machine", "remove", machine["id"])
        machine = start_talking(outside, {name: labels})[name]
        same = private(machine) == address
        wait_until(lambda: outside.all_answer(name), 15)
        begin = time.monotonic()
        time.sleep(5)
        went = outside.phase(f"{name}, at the {'same' if same else 'BAD: another'} address", begin, name)[name]
        sources = {flow.source for flow in outside.of(name)}
        fine.append(same and went.well and (sources == {OWN}) == bool(labels))
    # Without any label a machine is virtax's alone again, and new connections leave as they always did.
    relabel(machine, KEPT)
    time.sleep(3)
    vx("machine", "update", machine, "--no-labels")
    time.sleep(3)
    outside.sources.clear()
    fine.append(wait_until(lambda: outside.sources.get("fourth"), 10) and OWN not in outside.sources["fourth"])
    say("with its labels taken off, new connections come from", outside.sources)
    return verdict("LABELS", all(fine))


if __name__ == "__main__":
    sys.exit(main())
