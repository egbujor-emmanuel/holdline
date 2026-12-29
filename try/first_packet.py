"""A machine started from a point runs from its first moment on, and sends at once: that has to leave under its own
address as well, and not only what it sends once the agent has had time to look."""

import socket
import sys
import threading
import time

from common import FAR, KEPT, OWN, OWN_ADDRESS, STARTS, points, say, start, the_network, verdict, vx, wait_until

TIMES = 4
ENOUGH = 300
# A new connection's worth of traffic every 5 ms: each datagram is from a port that was not used before.
CODE = f"""import itertools, socket, time
for i in itertools.count():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.sendto(b'%d' % i, ('{FAR}', 9001))
    s.close()
    time.sleep(0.005)"""


class Heard:
    """Whom each datagram came from, and its number."""

    def __init__(self) -> None:
        self.all: list[tuple[str, int]] = []
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.bind((FAR, 9001))
        threading.Thread(target=self._listen, daemon=True).start()

    def _listen(self) -> None:
        while True:
            number, (source, _) = self.socket.recvfrom(64)
            self.all.append((source, int(number)))


def main() -> int:
    heard, fine = Heard(), []
    first = start("first", {}, "python3", "-c", CODE)
    if not wait_until(lambda: heard.all, STARTS):
        return verdict("FROM THE FIRST PACKET", False, "nothing was sent")
    say("a machine without labels sends from", {source for source, _ in heard.all})
    point = vx("machine", "capture", first, "--name", "sends")["id"]
    wait_until(lambda: any(p["id"] == point and p["ready"] for p in points()), 30)
    disk = next(disk["disk"] for disk in vx("point", "get", point)["disks"] if disk["name"] == "boot")
    vx("machine", "stop", first, "--wait", "--force")
    vx("machine", "remove", first)
    for labels in (OWN_ADDRESS, KEPT) * (TIMES // 2):
        time.sleep(1.5)
        heard.all.clear()
        copy = vx("disk", "copy", disk, "--name", "trial-copy")["id"]
        vx("disk", "wait", copy)
        marked = [word for key, value in labels.items() for word in ("--label", f"{key}={value}")]
        machine = vx(
            "machine", "create", copy, "--point", point, "--name", "own", "--on", "worker-0",
            "--net", f"eth0={the_network()}", *marked, "--wait",
        )["id"]  # fmt: skip
        enough = wait_until(lambda: len(heard.all) >= ENOUGH, 60)
        came = list(heard.all)
        strange, numbers = sum(source != OWN for source, _ in came), sorted({number for _, number in came})
        lost = numbers[-1] - numbers[0] + 1 - len(numbers) if numbers else 0
        say(
            f"started with {', '.join(labels)}: {len(came)} datagrams from number {min(numbers, default=None)} on,",
            f"{lost} missing between them, {strange} not from {OWN}",
        )
        fine.append(enough and not strange and not lost)
        vx("machine", "stop", machine, "--wait", "--force")
        vx("machine", "remove", machine)
    return verdict("FROM THE FIRST PACKET", all(fine))


if __name__ == "__main__":
    sys.exit(main())
