"""CSV se markdown tables (report ke numbers haath se nahi likhte).

    python -I table.py curve <file.csv>                      # har ef ki ek line
    python -I table.py at <label=file.csv>...                # recall 0.95 / 0.99 par QPS, ek line per file
    python -I table.py quant <folder> [target]               # Day 62: quantizer x rerank

"Recall par QPS": do paas ke ef points ke beech log(QPS) ko recall ke saath seedha maan kar. Curve us recall tak na
pahunche (ya pehla point hi usse upar ho) to "n/a" ya ">=" likhte hain: andaaza bahar tak nahi badhate.
"""

import csv
import math
import os
import sys


def rows(path):
    with open(path, newline="") as f:
        return [r for r in csv.DictReader(f) if r.get("recall10")]


def at_recall(data, target, col):
    pts = sorted((float(r["recall10"]), float(r[col])) for r in data if r.get(col))
    if not pts or pts[-1][0] < target:
        return "n/a"
    for (r0, q0), (r1, q1) in zip(pts, pts[1:]):
        if r0 <= target <= r1:
            t = 0.0 if r1 == r0 else (target - r0) / (r1 - r0)
            return f"{math.exp(math.log(q0) * (1 - t) + math.log(q1) * t):.0f}"
    return f">={pts[0][1]:.0f}"  # sabse chhota ef bhi target se upar


def curve(path):
    cols = ["ef", "recall1", "recall10", "recall100", "qps_1t", "qps_mt", "p50_us", "p99_us", "dist_per_query"]
    data = rows(path)
    cols = [c for c in cols if c in data[0]]
    print("| " + " | ".join(cols) + " |")
    print("|" + "---|" * len(cols))
    for r in data:
        print("| " + " | ".join(r[c] for c in cols) + " |")


def at(pairs):
    print("| config | QPS@0.95 1t | QPS@0.99 1t | QPS@0.95 all | QPS@0.99 all | p99 us (recall>=0.95) | bytes/vec | build s |")
    print("|---|---|---|---|---|---|---|---|")
    for pair in pairs:
        label, path = pair.split("=", 1)
        data = rows(path)
        good = [r for r in data if float(r["recall10"]) >= 0.95]
        first = min(good, key=lambda r: int(r["ef"])) if good else None
        cells = [at_recall(data, t, c) if c in data[0] else "n/a" for c in ("qps_1t", "qps_mt") for t in (0.95, 0.99)]
        print(
            f"| {label} | {' | '.join(cells)} | {first['p99_us'] if first and 'p99_us' in first else 'n/a'} "
            f"| {data[0].get('bytes_per_vec', 'n/a')} | {data[0].get('build_s', data[0].get('build_s_all_cores', 'n/a'))} |"
        )


def quant(folder, target=0.95):
    """Har quantizer ki ek line: size, waqt, aur har rerank guna par `QPS@target` (na pahunche to sabse unchi recall)."""
    target = float(target)
    with open(os.path.join(folder, "quantize.csv"), newline="") as f:
        codecs = list(csv.DictReader(f))
    reranks = ["0", "1", "2", "4", "8", "16", "beam"]
    for title, col in ((f"QPS@{target} 1 thread", "qps_1t"), (f"QPS@{target} sab threads", "qps_mt")):
        print(f"{title}; bracket = target nahi mila, sabse unchi recall:\n")
        print("| quantizer | graph bytes/vec | train+encode s | " + " | ".join(f"x{r}" for r in reranks) + " |")
        print("|" + "---|" * (3 + len(reranks)))
        for c in codecs:
            cells = []
            for r in reranks:
                path = os.path.join(folder, f"{c['codec']}_x{r}.csv")
                if not os.path.exists(path):
                    cells.append("-")
                    continue
                data = rows(path)
                got = at_recall(data, target, col)
                best = max(float(p["recall10"]) for p in data)
                cells.append(f"({best:.3f})" if got == "n/a" else got)
            print(f"| {c['codec']} | {c['graph_bytes_per_vec']} | {c['quantize_s']} | " + " | ".join(cells) + " |")
        print()


if __name__ == "__main__":
    mode, *args = sys.argv[1:]
    if mode == "quant":
        quant(*args)
    else:
        curve(args[0]) if mode == "curve" else at(args)
