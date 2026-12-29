"""Where a thousand connections spend their time. look.py stock|own|quiet|noisy [rate]"""
import statistics, sys, time, json
from common import FAR, HERE, KEPT, OWN_ADDRESS, STARTS, Outside, on, private, say, start, verdict, vx, wait_until, packets
import subprocess

kind = sys.argv[1]; many = int(sys.argv[2]) if len(sys.argv) > 2 else 1000
outside = Outside()
say(subprocess.run("grep -m1 'model name' /proc/cpuinfo; nproc", shell=True, capture_output=True, text=True).stdout.strip())
labels = {"stock": {}, "own": OWN_ADDRESS, "quiet": KEPT, "noisy": KEPT}[kind]
second = vx("disk", "create", "1G", "--name", "trial-second")["id"]; vx("disk", "wait", second)
lost = start("own", labels, "python3", "-c", (HERE / "inside_crowd.py").read_text(), "own", FAR, str(many), options=("--block", f"data={second}:/data"))
wait_until(lambda: len(outside.of("own")) >= many, STARTS)
say(len(outside.of("own")), "open")
if kind == "noisy":
    start("noisy", KEPT | {"holdline": "203.0.113.51"}, "python3", "-c", (HERE / "inside_noisy.py").read_text(), FAR, private(lost))
    time.sleep(8)
LOOK = """sudo sh -c 'head -3 /proc/stat; for p in /proc/[0-9]*; do for t in $p/task/*; do cut -d" " -f2,14,15 $t/stat 2>/dev/null | sed "s#^#$(basename $p) $(basename $t) #"; done; done; grep -E "^(ctxt|procs_running)" /proc/stat'"""
def cpu():
    lines = on("worker-0", LOOK).splitlines(); seen = {}
    for l in lines[3:]:
        w = l.split()
        if len(w) >= 5 and w[0].isdigit() and w[-1].isdigit(): seen[(w[0], w[1], " ".join(w[2:-2]))] = int(w[-1]) + int(w[-2])
    return seen, [l.split() for l in lines[:3]]
def retrans(): return subprocess.run("nstat -az TcpRetransSegs TcpExtTCPTimeouts TcpExtTCPSpuriousRTOs | grep -v '^#' | awk '{print $1,$2}' | tr '\\n' ' '", shell=True, capture_output=True, text=True).stdout
flows = outside.of("own"); a, stat_a = cpu(); begin = time.monotonic(); had = [len(f.at) for f in flows]; r0 = retrans()
taps = "sudo sh -c 'for d in /sys/class/net/virtax-x*; do echo $(basename $d) qlen $(cat $d/tx_queue_len) to $(cat $d/statistics/tx_packets) lost $(cat $d/statistics/tx_dropped) from $(cat $d/statistics/rx_packets); done'"
say("taps\n" + on("worker-0", taps)); say(retrans())
for _ in range(9):
    t = time.monotonic(); n = sum(len(f.at) for f in flows); time.sleep(5); say("exchanges a second", round((sum(len(f.at) for f in flows) - n) / (time.monotonic() - t)))
b, stat_b = cpu(); took = time.monotonic() - begin
say("taps\n" + on("worker-0", taps)); say(r0, "|", retrans())
got = sorted(len(f.at) - h for f, h in zip(flows, had)); say("exchanges in", round(took), "s: least", got[0], "median", got[len(got) // 2], "most", got[-1], "longest silence", round(max(f.silence(begin, time.monotonic()) for f in flows), 1))
for x, y in zip(stat_a, stat_b): say(x[0], "user nice system idle iowait irq softirq steal guest %", [round((int(q) - int(p)) / took / (2 if x[0] == "cpu" else 1)) for p, q in zip(x[1:10], y[1:10])])
for k, v in sorted(((k, v - a.get(k, 0)) for k, v in b.items()), key=lambda kv: -kv[1])[:16]: say(f"{v / took:5.1f} %", *k)
log = on("worker-0", "sudo journalctl -u holdline -o cat --no-pager --since -45s | grep -E 'a round|WARN|ERROR' | tail -40"); say("rounds\n" + log)
say(json.dumps({k: v for k, v in (packets("worker-0") or {}).items() if v}))
sys.exit(verdict("LOOK", True))
