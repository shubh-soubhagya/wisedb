# 0004: LSM engine (Db) ke design faisle

**Status:** Accepted (Day 6)

Plan ke `LsmEngine` ko maine `Db` ke naam se hi rakha (Day 3 ke `Db` ko badhaya, naya type nahi banaya). Plan se alag ya aage ke faisle:

| Faisla | Kyun |
|---|---|
| Manifest ek record = ek **atomic edit** (table jodo + `min_log`) | "SSTable add hui" aur "purana WAL bekaar hua" alag-alag likhte to beech ke crash par ya data dobara dikhta ya kho jaata. Ek crc-wala record: ya dono, ya koi nahi. |
| `Db` ka state ek `Arc<LsmState>` snapshot, swap hota hai | Readers bina lock ke padhte hain; flush ke dauran data kabhi gayab nahi dikhta. Plan ka `RwLock<Arc<LsmState>>` hi hai, par padhai lock ke bahar. |
| Flush: SSTable fsync -> manifest fsync -> swap -> WAL delete | Har beech ka crash point safe hai (dekho [lsm-read-write-path.md](../concepts/lsm-read-write-path.md)). |
| Startup par replay ka data seedha nayi L0 SSTable mein, purane WAL hata do (LevelDB jaisa) | Adhoora WAL tukda kabhi naye WAL ke saath nahi milta; recovery ke baad WAL chhota. Nuksaan: har restart par ek chhoti SSTable banti hai (compaction, Day 8, unhe milaega). Is wajah se Day 3 ka "WAL ko `valid_len` par kaato" wala tarika hat gaya. |
| Manifest ki SSTable gayab/kharab ho to **open fail** | Chupchaap data chhod dena sabse bura haal hai. |
| Manifest mein na hone wali `.sst` aur har `.tmp` startup par hata di jaati hai | Ye flush ke beech crash ka bacha kachra hai; uska data WAL mein hai. |
| `LOCK` file par exclusive lock (`File::try_lock`) | Do Db ek folder kholein to WAL/manifest dono bigad jaate. |
| `max_immutables` backpressure | Flush dheema ho to memory unbounded na badhe. |
| Background error par **fail-stop** (writes `Err`) | Aage badhna aur baad mein data khona is se bura hai. Data WAL mein surakshit rehta hai. |
| Rotation fail ho to wo write `Ok` aur Db fail-stop | Write to WAL + MemTable mein ho chuka tha; usko `Err` kehna jhooth hota. |
| Rotation par purana WAL `sync_all` | Naya WAL shuru hone par purane mein "ched" (beech ka adhoora hissa) na rahe. |
| WAL aur SSTable ke ids ek hi counter se | Id kabhi dobara use nahi hota; restart par `max(manifest, dir mein dikhti files) + 1`. |
| Directory `sync_dir` (unix) file banne/rename ke baad | File ki entry bhi power cut par bachi rahe. Windows par kuch nahi karta (NTFS sambhalta hai, aur std se directory sync nahi hoti). |
| `Drop` par flusher ko roko aur `join` karo | File handles band hon (Windows par reopen/delete ke liye zaroori). Bache frozen MemTables flush nahi hote, WAL se wapas aate hain. |

## Seemayein (jaanbujh kar)
- **Sirf L0.** Manifest mein `level` hai (aage ke liye), par `level != 0` par abhi open error deta hai.
- **`scan` poora nateeja memory mein.** Day 7 mein lazy merge iterator.
- **Manifest kabhi chhota nahi hota** (har flush par ek chhota record). Compaction ke saath rewrite karna hai.
- **Batch ki isolation nahi**: crash par atomic hai, par ek concurrent reader aadha batch dekh sakta hai.
- **Windows par directory fsync nahi.**
