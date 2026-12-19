# 0007: MVCC alag wrapper mein

## Faisle
1. **`MvccDb` wrapper, `Db` nahi badla.** Har version ek normal key-value hai. Day 1-8 ke tests aur disk format jaise ke taise; MVCC ka bug `Db` ko nahi chhuta. (Aapne ye option chuna.)
2. **Order-preserving escape, length-prefix nahi** (plan ka sujhav tha). Length-prefix user keys ka order tod deta hai, to `scan_at` ki range galat hoti. Test `internal_order_is_user_key_then_newest_first` order ko proptest se check karta hai.
3. **Delete = tombstone version** (tag byte), `Db::delete` nahi. `Db` ka tombstone key ke saare versions chhupa deta, ts-wise nahi.
4. **`write_batch_at` = ek `Db` batch**, to ek WAL record: atomic.
5. **`get_at` = lazy scan ka pehla item**, range us key ke versions tak seemit.

## Seemayein
- Purane versions jama hote hain (GC Day 11).
- `get_at` har baar scan banata hai (merge heap); Bloom filter ka fayda nahi milta kyunki key mein ts hai. Performance pass (Day 12) mein dekhna.
- `MvccDb` mein sirf MVCC keys honi chahiye; `inner()` se seedhi `Db` writes mix na karein.
