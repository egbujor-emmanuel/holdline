"""Labels taken off and put back while the machine runs, and new machines that get a private address the moment a kept one
gives it up: none of them may be taken for the one before, and fall silent for it. And one that is older than the machine
that has an address asks for the same, and one that had it before says that it has it still: neither gets it."""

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
        fine.append(same and went.well and (sources == {OWN} if labels else OWN not in sources))
    # Without any label a machine is virtax's alone again, and new connections leave as they always did.
    relabel(machine, KEPT)
    time.sleep(3)
    saved = vx("machine", "get", machine)["labels"].get("holdline-has", "")
    vx("machine", "update", machine, "--no-labels")
    time.sleep(3)
    outside.sources.clear()
    fine.append(wait_until(lambda: outside.sources.get("fourth"), 10) and OWN not in outside.sources["fourth"])
    say("with its labels taken off, new connections come from", outside.sources)
    # The agents' own note of when it had the address, saved by its owner and put back once another machine has it.
    start_talking(outside, {"fifth": OWN_ADDRESS})
    relabel(machine, OWN_ADDRESS | {"holdline-has": saved})
    outside.sources.clear()
    begin = time.monotonic()
    time.sleep(6)
    went = outside.phase("another puts back an old note", begin, "fifth")["fifth"]
    fine.append(went.well and bool(saved) and OWN not in outside.sources.get("fourth", {OWN}))
    return verdict("LABELS", all(fine))


if __name__ == "__main__":
    sys.exit(main())
