"""Not a trial for main: does a machine that is moved and copied over and over ever stand still for good?

`kept`: Holdline keeps it and takes the points. `alone`: Holdline is off, and the points are taken here, one after another.
`memory`: Holdline is off, no points, only moves, one soon after another, and `witness.c` runs in the machine.
`kept-memory`: as `memory`, but with Holdline and its points. `kept-traced`: as `kept`, recorded as in `traced`.
`pinned`: as `memory`, and each virtax-cpu-* thread is kept on one CPU of its worker from its first moment on.
`traced`: as `memory`, and each entry into the machine is recorded, the last before a move and the first after it.
`quiet`: as `kept`, but the machine takes back that it wants to be told of each point by a non-maskable interrupt.
Every answer is asked for from outside at the machine's own public port. If none comes for 20 s, everything the server can say
of the machine is written down.
"""

import base64
import subprocess
import sys
import threading
import time

from common import FAR, HERE, KEPT, Outside, _env, log_of, on, said_by, say, ssh, start, vx, wait_until, watch_console

LASTS = 40 * 60
LOOK = r"""sudo sh -c '
for p in $(pgrep -x virtax-vmm); do
  echo "== process $p: $(tr "\0" " " < /proc/$p/cmdline | cut -c1-300)"
  for i in 1 2 3; do echo "-- threads, look $i"
    for t in /proc/$p/task/*; do echo "$(cat $t/comm) $(sed "s/.*) //" $t/stat | cut -d" " -f1,12,13) wchan=$(cat $t/wchan) syscall=$(cut -d" " -f1-3 $t/syscall)"; done; sleep 1; done
  echo "-- stacks"; for t in /proc/$p/task/*; do echo "[$(cat $t/comm)]"; head -14 $t/stack; done
  for d in /sys/kernel/debug/kvm/$p-*; do echo "-- kvm counters that change in 2 s, and those of interest"
    a=$(cd $d; grep -r . . 2>/dev/null | sort); sleep 2; b=$(cd $d; grep -r . . 2>/dev/null | sort)
    echo "$a" > /tmp/a; echo "$b" > /tmp/b; diff /tmp/a /tmp/b | head -80; echo "$b" | grep -E "halt|exits|irq|tsc|nmi|request" | head -60; done
done
echo "-- trace"; cd /sys/kernel/tracing; echo > trace; echo 1 > events/kvm/enable; sleep 1; echo 0 > events/kvm/enable; grep -v "^#" trace | cut -c1-220 | tail -120
echo "-- queues"; tc -s qdisc | tail -40; echo "-- kernel"; dmesg | tail -40; grep -m1 "model name" /proc/cpuinfo; uname -r'"""


TRACE = r"""sudo sh -c 'cd /sys/kernel/tracing; echo 0 > tracing_on; echo %d > options/overwrite; echo 20000 > buffer_size_kb
echo > trace; for e in kvm_entry kvm_exit kvm_inj_virq kvm_nested_vmexit_inject kvm_apic_accept_irq; do [ ! -d events/kvm/$e ] || echo 1 > events/kvm/$e/enable; done; echo 1 > tracing_on'"""
TRACED = "sudo sh -c 'cd /sys/kernel/tracing; echo 0 > tracing_on; grep -v ^# trace | cut -c1-230 | %s'"


PIN = """import os, time
done, vmms, n = set(), {}, 0
while True:
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if p not in vmms:
                vmms[p] = open(f"/proc/{p}/comm").read().strip() == "virtax-vmm"
            for t in os.listdir(f"/proc/{p}/task") if vmms[p] else ():
                if t not in done and open(f"/proc/{p}/task/{t}/comm").read().startswith("virtax-cpu-"):
                    os.sched_setaffinity(int(t), {n % os.cpu_count()})
                    done.add(t)
                    print("kept on CPU", n % os.cpu_count(), "thread", t, flush=True)
                    n += 1
        except OSError:
            pass
    time.sleep(0.02)
"""


def pin(node: str) -> None:
    begin = "cat > /root/pin.py; systemctl stop pin; systemctl reset-failed pin; systemd-run -q --unit pin python3 /root/pin.py"
    subprocess.run(ssh(node, f"sudo sh -c '{begin}' 2>/dev/null"), input=PIN, text=True, check=True)


def quiet(*words):
    try:
        return vx(*words)
    except SystemExit as error:
        say("refused:", str(error)[:300])
        return None


def points_over_and_over(machine: str, ended: threading.Event, count: list[int]) -> None:
    last = None
    while not ended.is_set():
        point = quiet("machine", "capture", machine, "--name", "alone")
        if point:
            count[0] += 1
            if last:
                quiet("point", "remove", last)
            last = point.get("id") or point.get("point")
        time.sleep(0.3)


def look(machine: str, port: dict) -> None:
    where = vx("machine", "get", machine)["on"]
    say(f"FROZEN on {where}; what the server says:\n" + on(where, LOOK))
    inside = subprocess.run(["timeout", "15", "vx", "machine", "exec", machine, "--", "cat", "/proc/uptime", "/proc/interrupts"], env=_env, capture_output=True, text=True)
    say("a program in it says:", inside.returncode, inside.stdout, inside.stderr)
    say("its points:", [(p["id"], p.get("ready"), p.get("failed"), p["labels"]) for p in vx("point", "list")["points"]])
    say("its console:\n" + subprocess.run(["timeout", "15", "vx", "machine", "logs", machine, "--tail", "40"], env=_env, capture_output=True, text=True).stdout)
    for node in ("worker-0", "worker-1"):
        say(f"virtax on {node}:\n" + on(node, "sudo journalctl -u virtax-worker -o short-precise --no-pager --since -90s | cut -c1-600 | tail -400"))
        say(f"threads kept on one CPU of {node}:\n" + on(node, "sudo journalctl -u pin -o cat --no-pager | tail -5"))
        say(f"the agent on {node}:\n" + log_of(node, 90))
    time.sleep(45)
    say("its kernel says:\n" + "".join(open("/tmp/kernel").readlines()[-400:]))
    say("a while later later its public port answers:", said_by(port, 10))
    say("and once more:\n" + on(where, LOOK)[:12000])


def main() -> int:
    traced, memory = "traced" in sys.argv[1], sys.argv[1] in ("memory", "pinned", "traced", "kept-memory")
    kept, quietly = sys.argv[1] not in ("alone", "memory", "pinned", "traced"), sys.argv[1] == "quiet"
    Outside()  # what it downloads from
    code = (HERE / "inside.py").read_text()
    again = "def forever(what, n):\n    while True:\n        try:\n            what(n)\n        except OSError:\n            pass\n        time.sleep(0.2)\n\n\nthreading.Thread(target=greet"
    code = code.replace("s.settimeout(None)", "s.settimeout(6)").replace("threading.Thread(target=greet", again, 1)
    code = code.replace("target=tick, args=(n,)", "target=forever, args=(tick, n)").replace("target=load, args=(n,)", "target=forever, args=(load, n)")
    if quietly:  # `knows` in virtax's page (worker/vmm/src/vm/comeback.rs), which its module sets once as it loads
        code = "import mmap, os, struct\nm = mmap.mmap(os.open('/dev/mem', os.O_RDWR | os.O_SYNC), 4096, offset=0xd0000)\nprint('PAGE', m[:12], struct.unpack_from('<I', m, 96), flush=True)\nstruct.pack_into('<I', m, 96, 0)\nprint('PAGE now', struct.unpack_from('<I', m, 96), flush=True)\n" + code
    if memory:
        subprocess.run(["gcc", "-O2", "-static", "-nostdlib", "-ffreestanding", "-fno-stack-protector", "-fcf-protection=none", "-s", "-o", "/tmp/witness", str(HERE / "witness.c")], check=True)
        here = subprocess.run(["timeout", "4", "/tmp/witness"], capture_output=True, text=True).stdout
        say("on this computer itself, for 4 s:\n" + here[-400:])
        if "off by" in here or "begins" not in here:
            say("FROZEN memory FAILED: the witness itself is wrong")
            return 1
        program = base64.b64encode(open("/tmp/witness", "rb").read()).decode()
        code = f"import base64, os, subprocess\nopen('/tmp/witness', 'wb').write(base64.b64decode('{program}'))\nos.chmod('/tmp/witness', 0o755)\nsubprocess.Popen(['/tmp/witness'])\n" + code
    if sys.argv[1] == "pinned":
        pin("worker-0")
        pin("worker-1")
    machine = start("own", KEPT if kept else {}, "python3", "-c", code, "own", FAR)
    watch_console(machine, "/tmp/kernel")
    port = vx("port", "allocate", "ports", "tcp", "--to", f"{machine}:eth0:8000")
    if not wait_until(lambda: said_by(port, 3) == "own", 90):
        say("it never answered")
        return 1
    said = subprocess.run(["timeout", "15", "vx", "machine", "logs", machine, "--tail", "10"], env=_env, capture_output=True, text=True)
    say("it says:", said.stdout, said.stderr)
    ended, count = threading.Event(), [0]
    if not kept and not memory:
        threading.Thread(target=points_over_and_over, args=(machine, ended, count), daemon=True).start()
    until, moves, worst, told = time.monotonic() + (LASTS / 2 if memory else LASTS), 0, 0.0, set()
    while time.monotonic() < until:
        here = vx("machine", "get", machine)["on"]
        to = "worker-1" if here == "worker-0" else "worker-0"
        if traced:  # the old server keeps the newest of what it sees, the new one the oldest
            on(here, TRACE % 1)
            on(to, TRACE % 0)
        if quiet("machine", "move", machine, "--to", to, "--wait") is None:
            time.sleep(5)
            continue
        moves += 1
        again = [n for n in ("worker-0", "worker-1") if "restarted itself" in on(n, "sudo journalctl -u virtax-worker -o cat --no-pager --since -40s | grep 'restarted itself'")]
        if again or any("Linux version" in line or "panic" in line or "RIP:" in line for line in open("/tmp/kernel")):
            ended.set()
            say(f"its kernel has crashed or booted again after {moves} moves and {count[0]} points")
            look(machine, port)
            say(f"FROZEN {sys.argv[1]} FAILED: {moves} moves")
            return 1
        since = asked = time.monotonic()
        while asked - since < (3 if memory else 14):
            begin = time.monotonic()
            if not wait_until(lambda: said_by(port, 3) == "own", 20):
                ended.set()
                say(f"after {moves} moves and {count[0]} points it does not answer any more, {begin - since:.1f} s after the move to {to}")
                if traced:
                    say(f"the last {here} saw of it:\n" + on(here, TRACED % "tail -150"))
                    say(f"the first {to} saw of it:\n" + on(to, TRACED % "head -400"))
                look(machine, port)
                say(f"FROZEN {sys.argv[1]} FAILED: {moves} moves")
                return 1
            asked = time.monotonic()
            worst = max(worst, asked - begin)
            time.sleep(0.5)
        if memory:
            said = subprocess.run(["timeout", "15", "vx", "machine", "logs", machine, "--tail", "60"], env=_env, capture_output=True, text=True).stdout
            new = [line for line in said.splitlines() if "WITNESS" in line and line not in told]
            told.update(new)
            if any("off by" in line or "SAW" in line for line in new):
                say(f"move {moves}, to {to}, and the memory is not what the processor left:\n" + "\n".join(new))
        if moves % 10 == 0:
            say(f"{moves} moves, {count[0]} points, the longest wait for an answer {worst:.1f} s")
    ended.set()
    if memory:
        seen = [line for line in told if "SAW" in line]
        say("the last it said:", *sorted(line for line in told if "at round" in line)[-1:])
        say(f"FROZEN {sys.argv[1]} {'FAILED' if seen else 'PASSED'}: {moves} moves, {len(seen)} times the memory was not what the processor left")
        return 1 if seen else 0
    say(f"FROZEN {sys.argv[1]} PASSED: {moves} moves, {count[0]} points, never still for 20 s, the longest wait {worst:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
