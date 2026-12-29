"""The server a machine runs on loses power. `own` has the labels `holdline` and `holdline-keep`, `shared` is virtax as
it is. Nothing here helps either of them: this opens connections, cuts the power and watches from outside."""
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
    for who in ("own", "shared"):
        d = vx("disk", "copy", disk, "--name", f"gate-{who}"); disks.append(d["id"])
        m = vx("machine", "create", d["id"], "--name", who, "--cpus", "1", "--memory", "512M", "--on", "worker-0", "--net", f"eth0={net}",
               *(["--label", f"holdline={OWN}", "--label", "holdline-keep=yes"] if who == "own" else []), "--", "python3", "-c", code, who, FAR)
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
    t = time.monotonic(); subprocess.run(["systemctl", "kill", "-s", "KILL", "rig-worker-0"]); say("worker-0 loses power, with both machines on it")
    while not any(n["name"] == "worker-0" and n["health"] == "dead" for n in vx("node", "list")["members"]): time.sleep(0.2)
    say("the cluster says worker-0 is dead")
    for _ in range(45):
        time.sleep(1); mine = [f for (w, _, _), f in flows.items() if w == "own"]
        if all(f["at"][-1] > time.monotonic() - 1 for f in mine): break
    say("every connection answers again" if all(f["at"][-1] > time.monotonic() - 1 for f in mine) else "some connections stay silent")
    phase("from the cut until now", t, time.monotonic()); u = time.monotonic(); time.sleep(6); r.append(phase("after it", u, time.monotonic()))
    say("wrong lines seen outside:", [f.get("wrong") for f in flows.values() if f.get("wrong")])
    for who in ids: say(who, "says", json.dumps(said.get(who)))
    say(ssh(21, "sudo holdline status | grep -v ' 0  '; sudo journalctl -u holdline -o cat --no-pager --since -80s"))
    held = all(p["own"][0] == 4 and p["own"][2] == 2 for p in r) and not any(f.get("wrong") for f in flows.values())
    say("SERVER LOST", "PASSED" if held else "FAILED"); return 0 if held else 1
sys.exit(run())
