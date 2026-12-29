"""Runs in the machine: many connections, opened once and never again, each with a number and its echo every second."""

import asyncio
import os
import resource
import sys
from pathlib import Path

name, far, many = sys.argv[1], (sys.argv[2], 9000), int(sys.argv[3])
resource.setrlimit(resource.RLIMIT_NOFILE, (many + 64,) * 2)
with open("/data/was_here", "a") as mark:  # on its second disk
    mark.write("on the disk\n")


async def tick(n: int) -> None:
    answers, s = await asyncio.open_connection(*far)
    s.write(f"tick {name} {n}\n".encode())
    for i in range(sys.maxsize):
        s.write(b"%d\n" % i)
        if await answers.readline() != b"%d\n" % i:
            sys.exit("a wrong answer")
        await asyncio.sleep(1)


async def read_again(_: asyncio.StreamReader, s: asyncio.StreamWriter) -> None:
    """Says what is on the second disk now, and not what this machine remembers of it."""
    os.sync()
    Path("/proc/sys/vm/drop_caches").write_text("3")
    s.write(Path("/data/was_here").read_bytes())
    await s.drain()
    s.close()


async def main() -> None:
    await asyncio.start_server(read_again, "", 8000)
    await asyncio.gather(*map(tick, range(many)))


asyncio.run(main())
