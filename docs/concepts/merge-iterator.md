# Merge iterator

## Problem
Ek key-range ke liye data kai jagah hota hai: active MemTable, frozen MemTables, kai SSTables. Har ek sorted hai, par sab alag. Humein ek sorted stream chahiye, bina sab kuch memory mein load kiye.

## Idea: k-way merge
Python mein `heapq.merge(*sorted_lists)` jaisa. Min-heap mein har source ki **agli** entry rakho. Sabse chhoti key nikaalo, phir usi source se agli entry heap mein daalo.

- Memory: har source ki sirf 1 entry.
- Lazy: `take(10)` sirf shuru ke blocks padhta hai (test `merge_is_lazy_over_sstables`).
- Time: har entry par O(log k).

## Same key kai sources mein
Sources **nayi se purani** order mein hain. Heap ka order `(key, rank)` hai, rank chhota = nayi. Same key par nayi pehle nikalti hai; baaki (purani) entries nikaal kar phenk di jaati hain aur unke sources aage badhte hain.

## Tombstone
`MergeIterator` tombstone ko **guzarne deta hai**. Scan unhe filter karta hai ("deleted"), compaction (Day 8) unhe tab tak rakhega jab tak neeche purani value ho sakti hai.

## Error
Source se `Err` aaye to wahi turant return hota hai aur iterator band. Aage chalna galat hoga: kharab source ki entry purani values ko dabati, to baad ka data bharose ka nahi.

## Owned cursors
`Db::scan` ka iterator `Db` ko borrow nahi karta. Isliye `SsTable::range_owned` (`Arc<SsTable>` rakhta hai) aur `MemTableCursor` (har `next` par fresh `first_in` lookup) hain.
