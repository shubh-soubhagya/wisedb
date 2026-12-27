# 0061: Async commit ka thread scaling (nishaane wala wakeup + MemTable insert lock ke bahar)

0033 (commit pipeline) aur 0037 (durability) ke upar. Phase P, Kaam B.

## Dikkat (timers se naapi, `bench_durability --features write-timers`)

Async throughput threads ke saath girta tha. 64 threads par ek commit 1,861 us leta tha:

| kahan | hissa |
|---|---|
| chhote ts ka intezaar: sona aur jaagna | 62% (har commit par 5.35 baar) |
| storage ka `write` lock | 24% |
| `pending` lock | 10% (har commit par 13.7 baar) |

Pehli wajah: har commit `progress.notify_all()` karta tha. Saare sote threads jaagte, `pending` lock par line lagti, aur
zyadatar wapas so jaate. Doosri: `write` lock ke andar encode + MemTable insert.

## Faisle

1. **Har ts ki apni ghanti** (`pipeline::Acks`, 64 lines). Prefix `a` se `b` badhe to sirf `a+1..=b` ke sone wale jaagte hain.
2. **Async commit `pending` lock nahi leta.** Wo map sirf fsync-baaki Strict commits ka hai.
3. **WAL encode + crc `write` lock se pehle.** Bytes kisi aur record par nahi tike.
4. **MVCC writes ka MemTable insert `write` lock ke bahar.** Lock ke andar: seq, WAL buffer mein copy, size ki ginti, freeze ka
   faisla. Freeze karna ho to insert lock ke andar hi hota hai.

## Safe kyun

- **Reader ko chhed nahi dikhta:** commit apna ts `applied` / `durable` mein insert ke BAAD mark karta hai, aur `read_ts` prefix hai.
- **WAL order = seq order:** dono `write` lock ke andar. Encode bahar hone se order nahi badalta.
- **Freeze ke beech insert:** `inserting` ginti lock ke andar badhti hai; `rotate` freeze se pehle `settle` mein uske 0 hone tak
  rukta hai. Iske bina record flush ho chuke MemTable mein girta, uska WAL mit jaata, aur ack hua data gum ho jaata.
- **DDL:** `declare_family` / `extend_family` bhi `settle` karte hain, warna "prefix khaali hai" jhooth nikalta.
- **Deadlock nahi:** insert karne wala `write` lock dobara nahi maangta.
- **Aam `Db::put`** purane raaste par: ek hi key ke do writes ka MemTable order WAL order se ulta ho sakta tha. MVCC key mein
  commit ts hota hai, wahan do alag commits ek key nahi likhte.
- **Wakeup nahi khota:** sone wala pehle `sleepers` badhata hai phir shart dekhta hai; jagane wala pehle haalat badalta hai phir
  `sleepers` dekhta hai. Naya Strict commit sabko jagata hai, taaki bada Async ts uska fsync chala sake.

## Numbers (writes/s, 3 runs ka median, `docs/benchmark.md` mein min/max aur p99)

| threads | pehle | sirf 3+4 (purana wakeup) | sab (chuna) |
|---|---|---|---|
| 1 | 115,119 | 126,344 | 134,033 |
| 4 | 71,524 | 205,035 | 228,340 |
| 16 | 37,197 | 104,954 | 199,261 |
| 64 | 36,526 | 75,865 | 205,122 |

Sirf wakeup (1+2) akela kuch nahi deta (screening ka ek run, machine par doosra kaam bhi tha): `write` lock tab bhi sabko rokta hai. Dono milkar hi kaam karte hain, isliye dono rakhe.

## Keemat

Likhna ab flush se tez hai: 16+ threads par MemTable flush ka intezaar (`max_immutables`) lagta hai, to sabse lambi ek commit
4-8 ms se badhkar 65-180 ms ho sakti hai. p99 phir bhi pehle se kam hai.

## Khula: Async lag ka spike

Screening ke ek run mein (machine par doosra kaam bhi tha) Async lag 588 ms tak gaya. **Wajah abhi naapi nahi**: disk ka dheema fsync ya
naye code ki koi deri, dono mumkin. 0056 ka code nahi badla, par loss window na badhne ka saboot is naap ke baad hi. Numbers: `docs/benchmark.md`.

## Zimmedari

`write` lock lekar MemTable badalne / jaanchne wala naya code pehle `settle` bulaye. Day 68 ka checkpoint install (`swap_in`)
`drain` ke baad bulata hai; `begin_checkpoint` ko `rotate` se milta hai.

## Format

Disk format nahi badla.
