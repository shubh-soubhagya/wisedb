# Day 68: checkpoint aur tukdon mein snapshot

- Storage: `db/checkpoint.rs`. `Db::checkpoint(dir)` ek lamhe ka poora database hard links se; `prepare_install` +
  `commit_install` chalte database ka data manifest ke ek rename se badalte hain.
- Txn: `replace_data`, generation number, naya error `Replaced` (client ko `CONFLICT`). Commit ts peeche nahi jaata.
- Model: `checkpoint.rs`, `indexer/install.rs`: vector graph files saath jaati hain, purana graph kabhi naye data par nahi.
- Raft: `snapshot.rs`: `snap_begin` / `snap_chunk` / `snap_end`; tukde aur file dono ka crc, `SsTable::verify`, marker ki jaanch,
  tooti koshish wahin se aage. Peer catch up kar raha ho to log purge rukta hai.
- Server: snapshot ka apna gRPC connection har peer ke liye; `--join` ki deadline pragati ke saath khisakti hai.
- `--join host:port` (bina `http://`) ab chalta hai: pehle README wala roop hamesha "transport error" deta tha.
- Naap: 520 MB wala node 12.2 s mein juda, dono taraf ~30 MB RAM. Pehle 52 MB par bhi nahi judta tha aur leader 1.2 GB leta tha.
- Purana JSON snapshot padha jaata hai, aur purane node ko 64 MiB tak JSON hi jaata hai.
- Plan se alag: folder rename nahi kiya (Windows par khuli files), manifest badla.
- Faisla: `docs/decisions/0060-chunked-snapshot.md`. Naap: `docs/benchmark.md` "Day 68", `scripts/snapshot/join.py`.
