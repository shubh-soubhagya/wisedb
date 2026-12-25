# 0056: Async durability ka lag aur loss window (backpressure)

0037 ke upar. Dikkat: 16 threads par `async_lag_max_ms` 401 ms napa jabki `--async-sync-ms` 10 tha.

## Wajah (naapi hui)

Fsync se pehle aur baad ka waqt alag-alag chhapa (temporary instrumentation, `lead()` mein):

- Khaali machine par lag hamesha 21-58 ms (8+ runs). Disk par bahari load (compile, ya 256 MB files fsync karta script) ho to 170 ms se 1.4 s.
- Atke samay `write_all` 0.2-5 ms, par `sync_all` akela 373 ms tak. Yaani device / OS ka fsync dheema, WiseDB ka kaam nahi. Us waqt Strict commits bhi 17-30 fsync/s par gir jaate hain.
- Doosra hissa: group commit mein ek waqt par ek hi fsync chalta hai, to naya Async write pehle chal rahe fsync ke khatam hone ka intezaar karta hai, phir apne ka. Napa: lag 416 ms = 373 ms pichhle fsync ke peeche + 41 ms apna.

Isliye asli seema `async_sync_ms + 2 fsync` hai (0037 ka "ek fsync" galat tha), aur fsync ki seema software se tay nahi hoti.

## Faisle

1. **Backpressure (`async_max_late_ms`, `--async-max-late-ms`, default 100, 0 = band).** Sabse purani bina-fsync Async write (chal rahe fsync wali samet) `async_sync_ms + async_max_late_ms` se purani ho, to naya Async write ack se pehle khud durable hone tak rukta hai.
2. **Wada:** crash mein jaane wale saare acked Async writes ek dusre ke `async_sync_ms + async_max_late_ms` ke andar ack hue the, fsync kitna bhi dheema ho. (Pehle ye window disk atke rehne tak badhti rehti thi.) Ye wada **nahi** hai ki crash se itni der pehle ka data bacha hi hoga: 1 s ka fsync aaye to us batch ka data 1 s tak durable nahi.
3. **Lag metric** (`async_lag_ms`) ab chal rahe fsync wali writes bhi ginta hai (pehle unhe chhod deta tha, to atki disk par 0 dikh sakta tha). Naya counter `async_backpressure`.

## Jo nahi kiya

- Do fsync ek saath (pehle wale ke peeche intezaar hatane ke liye): leader ke write aur sync alag karne padte, rotation ka `drain` bhi; Windows par ek file ke do `FlushFileBuffers` sach mein saath chalte hain ya nahi, verify nahi. Faayda zyada se zyada 2x, sirf atki disk par.
- WAL preallocation: replay ko aakhir ke zero bytes samajhne padte (format ka sawaal).

## Numbers (`bench_durability`, synthetic disk load ke saath, 3-4 runs)

Lag ka max load ke saath donon taraf 0.2-1.4 s hi raha (wahi fsync latency); backpressure lag ghatata nahi, loss window seemit karta hai. Khaali machine par `backpressured=0`, throughput wahi.

## Format

Disk format nahi badla. `DbOptions` mein naya field (default ke saath), `MetricsSnapshot` mein naya counter.
