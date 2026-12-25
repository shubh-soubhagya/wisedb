"""Dataset ko vecbench ke format mein badlo: base.fvecs, query.fvecs, gt.ivecs.

Use (dataset files untrusted hain: -I ke saath, script dataset folder ke bahar):
    python -I convert.py hdf5 <file.hdf5> <out_dir>                     # ann-benchmarks format
    python -I convert.py parquet <train.parquet> <test.parquet> <out_dir>  # ground truth brute force (cosine)
Chahiye: numpy, h5py, pyarrow (apne venv mein).
"""

import sys
from pathlib import Path

import numpy as np


def write_vecs(path, rows):
    """Har row ke aage uski lambai (int32), phir 4-byte values."""
    n, dim = rows.shape
    out = np.empty((n, dim + 1), dtype=np.int32)
    out[:, 0] = dim
    out[:, 1:] = rows.view(np.int32)
    out.tofile(path)


def from_hdf5(src, out):
    import h5py  # sirf is raaste mein chahiye

    with h5py.File(src, "r") as f:
        write_vecs(out / "base.fvecs", np.asarray(f["train"], dtype=np.float32))
        write_vecs(out / "query.fvecs", np.asarray(f["test"], dtype=np.float32))
        write_vecs(out / "gt.ivecs", np.asarray(f["neighbors"], dtype=np.int32))


def from_parquet(train, test, out):
    import pyarrow.parquet as pq

    def vectors(path):
        # `embedding` column: har row mein f32 little-endian bytes (binary), ya floats ki list.
        column = pq.read_table(path, columns=["embedding"])["embedding"].combine_chunks()
        if "binary" in str(column.type):
            flat = np.frombuffer(b"".join(column.to_pylist()), dtype="<f4")
        else:
            flat = column.flatten().to_numpy(zero_copy_only=False).astype(np.float32)
        return flat.reshape(len(column), -1)

    base, query = vectors(train), vectors(test)
    write_vecs(out / "base.fvecs", base)
    write_vecs(out / "query.fvecs", query)
    # Cosine ground truth: normalize karke dot, top-100.
    nb = base / np.linalg.norm(base, axis=1, keepdims=True)
    nq = query / np.linalg.norm(query, axis=1, keepdims=True)
    truth = np.empty((len(nq), 100), dtype=np.int32)
    for start in range(0, len(nq), 256):
        sims = nq[start : start + 256] @ nb.T
        top = np.argpartition(-sims, 100, axis=1)[:, :100]
        order = np.argsort(-np.take_along_axis(sims, top, axis=1), axis=1)
        truth[start : start + 256] = np.take_along_axis(top, order, axis=1)
    write_vecs(out / "gt.ivecs", truth)
    # File ke apne neighbors se milao (sirf jaanch).
    theirs = pq.read_table(test, columns=["neighbors"])["neighbors"].to_pylist()
    same = np.mean([len(set(a[:10]) & set(b[:10].tolist())) / 10 for a, b in zip(theirs, truth)])
    print("file neighbors vs brute force, top-10 overlap:", round(float(same), 4))
    print("base", base.shape, "query", query.shape)


if __name__ == "__main__":
    kind, *paths = sys.argv[1:]
    out = Path(paths[-1])
    out.mkdir(parents=True, exist_ok=True)
    if kind == "hdf5":
        from_hdf5(paths[0], out)
    else:
        from_parquet(paths[0], paths[1], out)
    print("ok:", out)
