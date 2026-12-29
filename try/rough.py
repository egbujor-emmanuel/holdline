"""Everything goes wrong for a kept machine, one thing after another: the agent beside it is killed, it is moved live, the
agent is killed there, its server loses power, and the agent that carries it on is killed half way through. Nothing here
helps it: this opens connections, breaks things and watches from outside. `planned` as the first word kills that last agent
once it has written down what it is about to do, and `removed`, or nothing, once the lost machine is removed."""
import hashlib, json, os, socket, socketserver, subprocess, sys, threading, time
FAR, OWN = "203.0.113.200", "203.0.113.50"
T0 = time.monotonic()
def say(*w): print(f"{time.monotonic()-T0:7.2f}", *w, flush=True)
env = dict(os.environ)
for line in open("/root/vx.env").read().replace("export ", "").split(): k, v = line.split("=", 1); env[k] = v
def vx(*w, ok=True):
    r = subprocess.run(["vx", "--json", *w], env=env, capture_output=True, text=True)
    if r.returncode and ok: sys.exit(f"vx {' '.join(w[:3])}: {r.stdout} {r.stderr}")
    return json.loads(r.stdout) if r.stdout.strip().startswith(("{", "[")) else r.stdout
def ssh(at, cmd): return subprocess.run(["ssh", "-F", "/var/lib/rig/ssh_config", f"10.77.0.{at}", cmd], capture_output=True, text=True).stdout
flows, said, froms = {}, {}, {}
class Far(socketserver.BaseRequestHandler):
    def handle(self):
        s = self.request; s.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 131072); f = s.makefile("rb"); what, name, n = f.readline().decode().split()
        if what == "said": d = json.loads(f.read()); said[d["name"]] = d; froms.setdefault(d["name"], []).append((time.monotonic(), self.client_address[0])); return
        me = flows[(name, what, n)] = {"from": self.client_address[0], "at": [], "end": None}
        try:
            if what == "tick":
                for i, line in enumerate(f):
                    if line != b"%d\n" % i: me["wrong"] = (i, line[:40]); return
                    s.sendall(line); me["at"].append(time.monotonic())
            else:
                i = 0
                while True: s.sendall(hashlib.sha256(b"%d" % i).digest() * 1024); i += 1; me["at"].append(time.monotonic()); time.sleep(0.05)
        except OSError as e: me["end"] = str(e)
        me["end"] = me["end"] or "closed"
class Server(socketserver.ThreadingTCPServer): allow_reuse_address = daemon_threads = True; request_queue_size = 64
server = Server((FAR, 9000), Far); threading.Thread(target=server.serve_forever, daemon=True).start()
def phase(what, begin, end):
    out = {}
    for who in ("own", "shared"):
        mine = [f for (w, k, _), f in flows.items() if w == who and k == "tick"]; gaps = []; lost = 0
        for f in mine:
            t = [begin] + [x for x in f["at"] if begin <= x <= end] + [end]
            gaps.append(max(b - a for a, b in zip(t, t[1:]))); lost += end - t[-2] > 5 or f["end"] is not None
        loads = [f for (w, k, _), f in flows.items() if w == who and k == "load"]
        now = said.get(who, {}).get("loads", {})
        stuck = sum(1 for f in loads if f["end"] or not f["at"] or end - max(f["at"]) > 5)
        out[who] = (len(mine) - lost, len(mine), len(loads) - stuck, len(loads), max(gaps, default=0))
        say(f"{what:34} {who:7} ticks alive {len(mine)-lost}/{len(mine)}  downloads alive {len(loads)-stuck}/{len(loads)}  longest silence {max(gaps, default=0):.2f} s  seen from {sorted({f['from'] for f in mine+loads})}")
    return out
def run():
    disk = [d for d in vx("disk", "list")["disks"] if d["name"] == "m1"][0]["id"] if isinstance(vx("disk", "list"), dict) else [d for d in vx("disk", "list") if d["name"] == "m1"][0]["id"]
    nets = vx("network", "list"); nets = nets["networks"] if isinstance(nets, dict) else nets; net = [n for n in nets if n["name"] == "web"][0]["id"]
    code = open("/home/boxd/inside.py").read(); ids = {}; disks = []
    for who in ("own",):
        d = vx("disk", "copy", disk, "--name", f"gate-{who}"); disks.append(d["id"])
        m = vx("machine", "create", d["id"], "--name", who, "--cpus", "1", "--memory", "512M", "--on", "worker-0", "--net", f"eth0={net}",
               *(["--label", f"holdline={OWN}", "--label", "holdline-keep=yes"] if who == "own" else []), "--", "python3", "-c", code, who, FAR)
        ids[who] = m["id"]
    open("/root/gate-ids.json", "w").write(json.dumps({"machines": list(ids.values()), "disks": disks}))
    say("machines", ids)
    until = time.monotonic() + 30
    while sum(k[0] == "own" for k in flows) < 6 and time.monotonic() < until: time.sleep(0.2)
    mine = [f for (w, _, _), f in flows.items() if w == "own"]; say(f"{len(mine)} of 6 connections open")
    if len(mine) < 6: return 1
    port = vx("port", "allocate", "ports", "tcp", "--to", f"{ids['own']}:eth0:8000")
    def greeted():
        try:
            with socket.create_connection((port["address"], port["port"]), 8) as s: return s.recv(64).decode()
        except OSError as e: return repr(e)
    say("its published port answers:", greeted())
    fine = []
    def answers(what, within, begin):
        for _ in range(int(within * 5)):
            time.sleep(0.2)
            if all(f["at"] and f["at"][-1] > begin + 1 and f["at"][-1] > time.monotonic() - 1.5 for f in mine): break
        now = time.monotonic(); longest = max(max(b - a for a, b in zip([begin] + [x for x in f["at"] if x > begin], [x for x in f["at"] if x > begin] + [now])) for f in mine)
        good = all(f["end"] is None and "wrong" not in f and f["at"][-1] > now - 5 for f in mine); fine.append(good)
        say(f"{what:46} {'all 6 go on' if good else 'BROKEN'}, longest silence {longest:.2f} s")
    kill = "sudo systemctl kill -s KILL holdline"
    time.sleep(5); t = time.monotonic(); ssh(20, kill); say("the agent on worker-0 is killed"); time.sleep(8); answers("its agent killed", 20, t)
    t = time.monotonic(); vx("machine", "move", ids["own"], "--to", "worker-1", "--wait"); say("moved live to", vx("machine", "get", ids["own"]).get("on")); time.sleep(6); answers("moved live", 20, t)
    t = time.monotonic(); ssh(21, kill); time.sleep(6); answers("the agent on worker-1 killed", 20, t); time.sleep(3)
    t = time.monotonic(); subprocess.run(["systemctl", "kill", "-s", "KILL", "rig-worker-1"]); say("worker-1 loses power")
    if "planned" in sys.argv:
        while not any("holdline-plan" in p["labels"] for p in vx("point", "list")["points"]): time.sleep(0.02)
    else:
        while any(m["id"] == ids["own"] for m in vx("machine", "list")["machines"]): time.sleep(0.02)
    ssh(20, kill); say("the agent that carries it on is killed"); say("machines now:", [(m["name"], m["on"] if "on" in m else None, m["phase"]) for m in vx("machine", "list")["machines"]])
    answers("its server lost, the rescue killed half way", 45, t); u = time.monotonic(); time.sleep(6); answers("after it", 10, u)
    there = greeted(); fine.append(there == "own"); say("its published port answers:", there); vx("port", "release", port["id"])
    say("points of the machine that is gone:", [p["id"] for p in vx("point", "list")["points"] if p["of"] == ids["own"]])
    say(ssh(20, "sudo journalctl -u holdline -o cat --no-pager --since -100s | grep -vE 'DEBUG|systemd|service'"))
    say("ONE THING AFTER ANOTHER", "PASSED" if all(fine) else "FAILED"); return 0 if all(fine) else 1
sys.exit(run())
