# ModelStore: teen models, ek engine

`ModelStore` stateless hai: har call ko `&mut Txn` aur `&TableSchema` milta hai. Isliye ek transaction mein row + uske index entries (ya alag models ke writes) **ek saath atomic** commit ya rollback hote hain.

## Relational
- Key: `02 table_id enc(pk...)`; value: sab columns `encode_datum` se (`Vec<Datum>`).
- `insert_row` (duplicate par `RowExists`), `upsert_row`, `get_row`, `delete_row`, `scan_rows` (pk order, negative ints pehle).
- **Secondary index:** key `05 index_id enc(col_val) enc(pk)`, value khaali. `col_val` ke baad pk lagane se (a) ek value ki saari rows ek prefix ke neeche aati hain, (b) har entry ki key unique rehti hai. Upsert / delete purani entry hataate hain; `create_index` maujooda rows ka **backfill** karta hai. `find_by_index` prefix scan karke pk se row laata hai.

## Wide-column
- Cell key: `03 table_id enc(partition) enc(clustering, asc/desc) enc(col_name)`; value: ek datum.
- Ek partition ek prefix; `scan_partition` consecutive cells ko clustering key ke hisaab se `WideRow` mein jodta hai.
- `clustering_desc` true ho to us column ke bytes invert hote hain (latest pehle).

## Document
- Key: `04 coll_id enc(doc_id)`; value: JSON bytes. Document JSON **object** hona chahiye; id key-able (Json/Vector nahi).

## Txn::scan (Day 16 ka naya primitive)
Apni likhi hui (abhi uncommitted) keys bhi scan mein dikhni chahiye, warna `put_row` ke baad `scan_rows` row na dikhaye. `Txn::scan` snapshot scan aur local `BTreeMap` ko lazily merge karta hai: barabari par local jeet-ta hai, local delete key hata deta hai.

## Limits
- Scans abhi poora `Vec` collect karte hain (limit ke saath). Lazy streaming baad mein.
- Index sirf relational par, ek column ka. Unique index nahi.
