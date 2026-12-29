"""Runs in the machine: outside connections that are opened once and never again."""
import hashlib, json, socket, sys, threading, time
name, far = sys.argv[1], (sys.argv[2], 9000)
state = {"name": name, "ticks": {}, "loads": {}}
def tick(n):
    s = socket.create_connection(far, 20); s.settimeout(None)
    s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    f = s.makefile("rb"); at = state["ticks"][n] = {"answered": 0, "error": None}
    try:
        s.sendall(f"tick {name} {n}\n".encode())
        for i in range(10**9):
            s.sendall(b"%d\n" % i)
            if f.readline() != b"%d\n" % i: raise OSError("wrong or no answer")
            at["answered"] = i + 1; time.sleep(0.05)
    except OSError as e: at["error"] = str(e)
def load(n):
    s = socket.create_connection(far, 20); s.settimeout(None)
    f = s.makefile("rb"); at = state["loads"][n] = {"bytes": 0, "error": None}
    try:
        s.sendall(f"load {name} {n}\n".encode())
        for i in range(10**9):
            if f.read(32768) != hashlib.sha256(b"%d" % i).digest() * 1024: raise OSError("wrong or no bytes")
            at["bytes"] += 32768
    except OSError as e: at["error"] = str(e)
def greet():
    with socket.create_server(("", 8000)) as door:
        while True:
            s, _ = door.accept(); s.sendall(name.encode()); s.close()
threading.Thread(target=greet, daemon=True).start()
for n in range(4): threading.Thread(target=tick, args=(n,), daemon=True).start()
for n in range(2): threading.Thread(target=load, args=(n,), daemon=True).start()
while True:
    time.sleep(1)
    try:
        with socket.create_connection(far, 3) as s: s.sendall(b"said x x\n" + json.dumps(state).encode())
    except OSError: pass
