# 0003: SSTable format v2 (plan se alag kaam)

**Status:** Accepted (Day 5)

Plan ka SSTable layout simple tha (blocks, index, bloom, footer). Day 5 mein ise "har haal mein sahi" banane ke liye ye badlav kiye. Day 4 ka format abhi kisi data ke saath use nahi hua tha, isliye magic `WISEDBS2` karke seedha badal diya.

| Badlav | Kyun |
|---|---|
| Har data block, index, bloom aur footer par crc32 | Disk ki kharabi (bit rot, adhoori likhai) padhte waqt pakdi jaaye. Bina iske galat value chupchaap wapas aa sakti hai, jo database ke liye sabse bura haal hai. |
| Index mein `last_key` | Table ki range ke bahar ki keys par bina bloom/disk ke `None`; scan mein bhi table skip karna aasaan. |
| Footer mein `entries` ginti + footer crc | `verify()` ginti se mel khaata hai; kharab footer ke offsets par bharosa nahi karte. |
| Bloom ka hash `xxh3` (stable) | Disk par likhe filter ka hash kabhi nahi badalna chahiye (dekho [bloom-filter.md](../concepts/bloom-filter.md)). |
| `SsTableOptions { block_size, bloom_bits_per_key }` | Block size aur bloom tune/band kar sakein; tests mein chhote blocks se kai blocks banana aasaan. |
| Reader positional reads (`read_at`/`seek_read`) | Kai threads ek `Arc<SsTable>` bina `Mutex` ke padh sakein. Seek+read se cursor share hota aur lock chahiye hota. |
| `open` index/bloom ko poori tarah validate karta hai | Kharab ya banawati file par panic ya bade allocation ki jagah `Corruption` error. |
| `block_reads()` counter | Bloom aur range pruning ka fayda naapa ja sake (tests mein assert hota hai). |
| `codec.rs` (shared `Reader`) | WAL aur SSTable dono bounds-checked padhne ka ek hi code use karein. |

## Jo jaanbujh kar nahi kiya
- **Block cache** nahi: Day 6/12 (performance pass) mein. Abhi har `get` ek block padhta hai.
- **Compression** nahi: plan ke "baad mein" column mein hai.
- **Bloom ka bytes-based size cap** nahi: `bits_per_key` (max 64) se hi seema hai.
- **Backward compatibility** nahi: v1 files nahi khulti.
