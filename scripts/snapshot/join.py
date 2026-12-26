"""Day 68: naya node snapshot se judne ka asli naap (do alag `wisedb-server` processes, gRPC, loopback).

    python scripts/snapshot/join.py load|join --server target/release/wisedb-server.exe --cli target/release/wisedb-cli.exe
        --work <khaali folder> --batches 6500 --rows 8 [--bytes 1000]

1. `load`: ek node ka cluster bhar kar band karo (batches > 5000 ho, tabhi log purge aur snapshot zaroori hota hai).
2. `join` (machine khaali chahiye): leader dobara chalu (taaki peak RAM mein bharne ka kharcha na aaye), phir khaali node `--join` se.
3. "shamil hua" aane tak dono ki working set har 20 ms par. Sirf Windows (working set psapi se).
"""

import argparse
import ctypes
import json
import os
import random
import re
import socket
import subprocess
import sys
import threading
import time
from ctypes import wintypes

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
LANG = os.path.join(ROOT, "lang", "test.lang.toml")


class Counters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (n, ctypes.c_size_t)
        for n in ("peak_ws", "ws", "a", "b", "c", "d", "pagefile", "peak_pagefile", "private")
    ]


def memory(proc):
    """(working set, private bytes) MB mein. mmap ke pages working set mein aate hain, private mein nahi."""
    c = Counters()
    c.cb = ctypes.sizeof(c)
    f = ctypes.WinDLL("psapi").GetProcessMemoryInfo
    f.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
    f(int(proc._handle), ctypes.byref(c), c.cb)
    return c.ws / 1e6, c.private / 1e6


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Node:
    def __init__(self, exe, data, args):
        self.lines = []
        NODES.append(self)
        self.proc = subprocess.Popen(
            [exe, "--data", data, "--lang", LANG, *args],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf8", errors="replace",
        )
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            self.lines.append(line.rstrip())

    def wait_for(self, pat, secs, tick=lambda: None):
        end = time.time() + secs
        while time.time() < end:
            if any(re.search(pat, x) for x in list(self.lines)):
                return True
            if self.proc.poll() is not None:
                break
            tick()
            time.sleep(0.02)
        return False

    def stop(self):
        self.proc.kill()
        self.proc.wait()


def size_mb(path):
    return sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(path) for f in fs) / 1e6


def cli(a, addr, script, node):
    r = subprocess.run([a.cli, "--addr", f"http://{addr}", "--lang", LANG, "-f", script],
                       capture_output=True, text=True, encoding="utf8", errors="replace")
    need(r.returncode == 0, f"load fail: {(r.stdout + r.stderr)[-300:]}", node)


NODES = []


def need(ok, why, node):
    """Kuch bhi galat ho to turant bahar: khaali database ka naap kisi kaam ka nahi."""
    if not ok:
        for n in NODES:
            n.stop()
        sys.exit(f"RUKA: {why}\n" + "\n".join(node.lines[-5:]))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("stage", choices=["load", "join"])
    p.add_argument("--server", required=True)
    p.add_argument("--cli", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--batches", type=int, default=6500)
    p.add_argument("--rows", type=int, default=8)
    p.add_argument("--bytes", type=int, default=1000)
    p.add_argument("--timeout", type=int, default=600)
    a = p.parse_args()
    d1, d2 = os.path.join(a.work, "n1"), os.path.join(a.work, "n2")
    saved = os.path.join(a.work, "ports.json")  # leader ka address uski membership mein hai: join mein wahi chahiye
    if a.stage == "load":
        os.makedirs(a.work)  # maujood ho to error: kisi ka data nahi chhoona
        with open(saved, "w", encoding="utf8") as f:
            json.dump([f"127.0.0.1:{port()}" for _ in range(4)], f)
    with open(saved, encoding="utf8") as f:
        c1, p1, c2, p2 = json.load(f)
    one = ["--id", "1", "--peers", f"1={p1}#{c1}"]
    if a.stage == "load":
        load(a, c1, d1, one)
    else:
        join(a, c2, p1, p2, d1, d2, one)


def load(a, c1, d1, one):
    rnd = random.Random(68)
    script = os.path.join(a.work, "load.txt")
    leader = Node(a.server, d1, one)
    need(leader.wait_for("cluster initialize hua", 60), "cluster nahi bana", leader)
    time.sleep(2)
    t = time.time()
    # Har script ek gRPC request hai (seema 16 MB text, 30 s), par uska har statement apni Raft entry: chhote hisson mein.
    make = "kw_make kw_tbl t ( id t_int, v t_text ) kw_key ( id );\n"
    for start in range(0, a.batches, 100):
        with open(script, "w", encoding="utf8") as f:
            f.write(make if start == 0 else "")
            for b in range(start, min(start + 100, a.batches)):
                rows = ", ".join(f"({b * a.rows + i}, '{rnd.randbytes(a.bytes // 2).hex()}')" for i in range(a.rows))
                f.write(f"kw_put t ( id, v ) kw_rows {rows};\n")
        cli(a, c1, script, leader)
    print(f"bhara: {time.time() - t:.0f} s, {a.batches} entries, {a.batches * a.rows} rows")
    os.remove(script)
    time.sleep(5)
    leader.stop()


def join(a, c2, p1, p2, d1, d2, one):
    leader = Node(a.server, d1, one)
    need(leader.wait_for("sunn raha hai", 120), "leader dobara nahi utha", leader)
    time.sleep(10)
    base = memory(leader.proc)
    print(f"leader ka folder: {size_mb(d1):.0f} MB; join se pehle leader RAM (ws, private): {base[0]:.0f}, {base[1]:.0f} MB")
    peak = {"leader": [0, 0], "naya": [0, 0]}
    t = time.time()
    new = Node(a.server, d2, ["--id", "2", "--join", f"http://{p1}", "--addr", c2, "--peer-addr", p2])

    def tick():
        for name, n in (("leader", leader), ("naya", new)):
            peak[name] = [max(x, y) for x, y in zip(peak[name], memory(n.proc))]

    new.wait_for("transport error|shamil hua", 15, tick)
    need(not any("transport error" in x for x in new.lines), "naya node leader tak nahi pahuncha", new)
    ok = new.wait_for("shamil hua|join fail", a.timeout, tick)
    took = time.time() - t
    joined = any("shamil hua" in x for x in new.lines)
    print(f"juda: {joined} ({took:.1f} s, timeout={not ok}); naye ka folder: {size_mb(d2):.0f} MB")
    for k, (w, m) in peak.items():
        print(f"{k}: peak working set {w:.0f} MB, peak private {m:.0f} MB")
    for x in new.lines[-4:] + leader.lines[-4:]:
        print("  log:", x[:200])
    new.stop()
    leader.stop()


main()
