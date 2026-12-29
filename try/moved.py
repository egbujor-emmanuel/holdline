"""A live move, then the loss of the server moved off, then of the ingress node that carries the address. `own` has the
label `holdline`, `shared` is virtax as it is."""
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
                for line in f: s.sendall(line); me["at"].append(time.monotonic())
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
    for who in ("own", "shared"):
        d = vx("disk", "copy", disk, "--name", f"gate-{who}"); disks.append(d["id"])
        m = vx("machine", "create", d["id"], "--name", who, "--cpus", "1", "--memory", "512M", "--on", "worker-0", "--net", f"eth0={net}",
               *(["--label", f"holdline={OWN}"] if who == "own" else []), "--", "python3", "-c", code, who, FAR)
        ids[who] = m["id"]
    open("/root/gate-ids.json", "w").write(json.dumps({"machines": list(ids.values()), "disks": disks}))
    say("machines", ids)
    until = time.monotonic() + 25
    while len(flows) < 12 and time.monotonic() < until: time.sleep(0.2)
    say(f"{len(flows)} of 12 connections open")
    if len(flows) < 12:
        say({k: v["from"] for k, v in flows.items()})
        return 1
    time.sleep(3); t = time.monotonic(); time.sleep(4); r = [phase("before", t, time.monotonic())]
    t = time.monotonic(); moves = [subprocess.Popen(["vx", "machine", "move", i, "--to", "worker-1", "--wait"], env=env, stdout=subprocess.DEVNULL) for i in ids.values()]
    say("moves over, exit codes", [m.wait() for m in moves]); time.sleep(7); r.append(phase("moved to worker-1", t, time.monotonic()))
    say("they run on", [vx("machine", "get", i).get("on") for i in ids.values()])
    t = time.monotonic(); subprocess.run(["systemctl", "kill", "-s", "KILL", "rig-worker-0"]); say("worker-0 loses power"); time.sleep(12); r.append(phase("worker-0 (moved off) lost", t, time.monotonic()))
    log = ssh(30, "sudo journalctl -u holdline -o cat --no-pager | grep 'is carried by' | tail -1"); carrier = "ingress-0" if "ingress-0" in log else "ingress-1"
    t = time.monotonic(); subprocess.run(["systemctl", "kill", "-s", "KILL", f"rig-{carrier}"]); say(carrier, "carries", OWN, "and loses power"); time.sleep(12); r.append(phase("its ingress node lost", t, time.monotonic()))
    for who in ids: say(who, "says", json.dumps(said.get(who)), "new connections lately from", sorted({a for w, a in froms.get(who, []) if w > t}))
    held = all(p["own"][0] == 4 and p["own"][2] == 2 for p in r)
    broke = r[2]["shared"][0] < 4
    say("MOVED, THEN BOTH LOST", "PASSED" if held and broke else "FAILED", f"own held: {held}; virtax as it is broke at the lost worker: {broke}")
    return 0 if held else 1
sys.exit(run())
