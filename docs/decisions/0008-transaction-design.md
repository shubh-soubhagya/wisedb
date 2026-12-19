# 0008: Transactions

## Faisle
1. **Alag crate `wisedb-txn`**, `wisedb-storage` par depend karta hai (workspace dependency). Storage ko transactions ka pata nahi.
2. **Snapshot Isolation, write-write conflict.** PDF ke commit niyam ke mutabiq (written keys). Plan ke `read_keys` set ko nahi rakha: SI ko uski zaroorat nahi, wo serializable ke liye hota.
3. **`commit` ek Mutex ke andar disk write tak.** Simple aur sahi (ts order = commit order). Kami: commits serialize hote hain, har ek ka fsync alag. Group commit performance pass (Day 12) mein.
4. **`last_ts` ek reserved key mein, usi batch ke saath.** Restart par ts storage se milta hai bina poora data scan kiye. Reserved prefix `\0wisedb\0` user ke liye band (`ReservedKey`).
5. **Conflict history in-memory.** Restart par khaali, aur theek hai: naye transactions ka `read_ts >= last_ts`, to purane commits se conflict ho hi nahi sakta.
6. **`put`/`delete` `Result` lautate hain** (reserved key ke liye); PDF mein `()` tha.
7. **Ek `MvccDb` par ek hi `TxnManager`.**

## Seemayein
- Write skew (SI).
- `Txn` mein `scan` nahi (PDF API mein nahi tha).
- Purane versions ka GC Day 11 mein.
