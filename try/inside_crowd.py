"""Runs in the machine: many connections, opened once and never again. Each says a number and hears its echo every EVERY
seconds, each at a moment of its own, as connections do that are held open for long."""

import asyncio
import os
import resource
import sys
import time
from pathlib import Path

name, far, many = sys.argv[1], (sys.argv[2], 9000), int(sys.argv[3])
EVERY = 10  # one processor of a virtual machine in a virtual machine is to manage them all, with room to spare
resource.setrlimit(resource.RLIMIT_NOFILE, (many + 64,) * 2)
with open("/data/was_here", "a") as mark:  # on its second disk
    mark.write("on the disk\n")


async def tick(n: int) -> None:
    try:
        await really_tick(n)
    except BaseException as error:
        print("CONNECTION", n, f"{time.time():.1f}", repr(error), flush=True)
        raise


async def really_tick(n: int) -> None:
    answers, s = await asyncio.open_connection(*far)
    s.write(f"tick {name} {n}\n".encode())
    await asyncio.sleep(EVERY * n / many)
    for i in range(sys.maxsize):
        s.write(b"%d\n" % i)
        if await answers.readline() != b"%d\n" % i:
            sys.exit("a wrong answer")
        await asyncio.sleep(EVERY)


def counts() -> str:
    """What this kernel has counted of TCP, and how many of its connections are in which state."""
    lines = Path("/proc/net/netstat").read_text().splitlines() + Path("/proc/net/snmp").read_text().splitlines()
    said = {}
    for names, values in zip(lines[::2], lines[1::2]):
        said |= {k: v for k, v in zip(names.split()[1:], values.split()[1:]) if names.startswith("Tcp") and v != "0"}
    left = {k: v for k, v in said.items() if k.startswith(("TCPAbort", "Estab", "Attempt", "Active", "PAWS", "TCPTimeouts", "Retrans", "OutRsts", "InErrs", "TCPReqQ", "ListenDrops", "TCPSynRetrans", "TCPChallenge", "InSegs", "OutSegs", "CurrEstab", "TCPSYNChallenge", "TCPACKSkipped", "TCPSpurious"))}
    states = {}
    for line in Path("/proc/net/tcp").read_text().splitlines()[1:]:
        state = line.split()[3]
        states[state] = states.get(state, 0) + 1
    return f"{time.time():.1f} up {Path('/proc/uptime').read_text().split()[0]} states {states} {left}"


async def count() -> None:
    while True:
        now = counts()
        print("COUNTS", now, flush=True)
        await asyncio.sleep(5)


async def read_again(_: asyncio.StreamReader, s: asyncio.StreamWriter) -> None:
    """Says what is on the second disk now, and not what this machine remembers of it."""
    os.sync()
    Path("/proc/sys/vm/drop_caches").write_text("3")
    s.write(Path("/data/was_here").read_bytes())
    await s.drain()
    s.close()


async def main() -> None:
    await asyncio.start_server(read_again, "", 8000)
    await asyncio.gather(count(), *map(tick, range(many)))


asyncio.run(main())
