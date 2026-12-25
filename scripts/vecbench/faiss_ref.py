"""Reference (sirf tulna, dependency nahi): FAISS HNSWFlat usi machine aur usi data par.

Use: python -I faiss_ref.py <data_dir> <l2|cosine> <out.csv> [M] [efConstruction]
CSV ke columns vecbench jaise (recall10, qps_1t) taaki `vecbench chart` mein saath dikh sake.
"""

import sys
import time
from pathlib import Path

import faiss
import numpy as np


def read(path, dtype):
    raw = np.fromfile(path, dtype=np.int32)
    dim = raw[0]
    return raw.reshape(-1, dim + 1)[:, 1:].copy().view(dtype)


def main():
    data, metric, out = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
    m = int(sys.argv[4]) if len(sys.argv) > 4 else 16
    efc = int(sys.argv[5]) if len(sys.argv) > 5 else 200
    base = read(data / "base.fvecs", np.float32)
    query = read(data / "query.fvecs", np.float32)
    truth = read(data / "gt.ivecs", np.int32)
    kind = faiss.METRIC_L2
    if metric == "cosine":
        faiss.normalize_L2(base)
        faiss.normalize_L2(query)
        kind = faiss.METRIC_INNER_PRODUCT
    index = faiss.IndexHNSWFlat(base.shape[1], m, kind)
    index.hnsw.efConstruction = efc
    start = time.perf_counter()
    index.add(base)  # saare cores
    build = time.perf_counter() - start
    faiss.omp_set_num_threads(1)
    rows = ["variant,m,ef_construction,ef,recall10,qps_1t,build_s_all_cores"]
    for ef in [10, 20, 40, 80, 160, 320, 640]:
        index.hnsw.efSearch = ef
        qps = []
        for _ in range(3):
            start = time.perf_counter()
            # Ek-ek query, vecbench jaisa (Python call ka thoda overhead shamil).
            found = [index.search(query[i : i + 1], 10)[1][0] for i in range(len(query))]
            qps.append(len(query) / (time.perf_counter() - start))
        recall = np.mean([len(set(f) & set(t[:10])) / 10 for f, t in zip(found, truth)])
        rows.append(f"faiss_hnsw,{m},{efc},{ef},{recall:.4f},{sorted(qps)[1]:.0f},{build:.1f}")
        print(rows[-1], flush=True)
    Path(out).write_text("\n".join(rows) + "\n")


if __name__ == "__main__":
    main()
