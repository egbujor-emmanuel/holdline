"""Does a machine start slowly on this processor by itself, or by being kept? One of each, on servers of their own."""
import subprocess, sys, time
from common import FAR, HERE, KEPT, Outside, log_of, on, packets, say, start, verdict, vx, words_of

outside = Outside(); code = (HERE / "inside_crowd.py").read_text(); ids = {}
say(subprocess.run("grep -m1 'model name' /proc/cpuinfo; nproc; uptime", shell=True, capture_output=True, text=True).stdout.strip())
for name, labels, node in (("plain", {}, "worker-1"), ("own", KEPT, "worker-0")):
    d = vx("disk", "create", "1G", "--name", f"trial-{name}")["id"]; vx("disk", "wait", d); t = time.monotonic()
    ids[name] = start(name, labels, "python3", "-c", code, name, FAR, "1000", node=node, options=("--block", f"data={d}:/data")); say(name, ids[name], "asked for in", round(time.monotonic() - t, 1), "s")
TAPS = "for d in /sys/class/net/virtax-x*; do echo from $(cat $d/statistics/rx_packets) to $(cat $d/statistics/tx_packets) lost $(cat $d/statistics/tx_dropped); done; head -1 /proc/stat"
for _ in range(24):
    time.sleep(8); say({n: (len(outside.of(n)), sum(len(f.at) for f in outside.of(n))) for n in ids}, "| plain", on("worker-1", TAPS).replace("\n", " "), "| own", on("worker-0", TAPS).replace("\n", " "))
    if min(sum(len(f.at) for f in outside.of(n)) for n in ids) > 4000: break
for n, node in (("plain", "worker-1"), ("own", "worker-0")):
    say(n, "says:\n" + words_of(ids[n])); say("its server, busiest:\n" + on(node, "top -b -n1 -w 200 | head -16; uptime")); say(node, "agent:\n" + "\n".join(log_of(node, 300).splitlines()[-90:]))
    say(node, "virtax:\n" + on(node, "sudo journalctl -u 'virtax*' -o cat --no-pager --since -300s | tail -60")); say(node, "kernel:\n" + on(node, "sudo dmesg | tail -15")); say({k: v for k, v in (packets(node) or {}).items() if v})
sys.exit(verdict("LOOK", True))
