"""Runs in the machine: many connections, opened once and never again, each with a number and its echo every second."""

import asyncio
import resource
import sys

name, far, many = sys.argv[1], (sys.argv[2], 9000), int(sys.argv[3])
resource.setrlimit(resource.RLIMIT_NOFILE, (many + 64,) * 2)
with open("/data/was_here", "a") as mark:  # on its second disk
    mark.write("started\n")


async def tick(n: int) -> None:
    answers, s = await asyncio.open_connection(*far)
    s.write(f"tick {name} {n}\n".encode())
    for i in range(sys.maxsize):
        s.write(b"%d\n" % i)
        if await answers.readline() != b"%d\n" % i:
            sys.exit("a wrong answer")
        await asyncio.sleep(1)


async def main() -> None:
    await asyncio.gather(*map(tick, range(many)))


asyncio.run(main())
