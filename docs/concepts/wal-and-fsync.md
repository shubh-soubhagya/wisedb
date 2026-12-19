# WAL, fsync aur crc32

## WAL (Write-Ahead Log) kya hai?
MemTable RAM mein hai. Process crash ya bijli chali jaye to RAM ka sab data ud jaata hai. Isliye har write **pehle** disk par ek append-only file (log) mein likhte hain, **phir** MemTable mein. Crash ke baad log ko shuru se dobara chalate hain (**replay**), aur MemTable wapas ban jaata hai.

```
put("a", "1")
   1. WAL file mein record likho   <- pehle disk
   2. MemTable mein daalo          <- phir RAM
```

Order ulta kar diya (pehle RAM, phir log) to beech mein crash hone par write kho jaayega, par user ko "ho gaya" bola ja chuka hoga.

## "Likha" ke teen darje (flush vs fsync)

Jab hum `write_all` karte hain, data sidha disk par nahi jaata. Raaste mein teen jagah hain:

| Jagah | Kaise pahunchta hai | Process crash par? | Bijli jaane (power cut) par? |
|---|---|---|---|
| 1. Hamare program ka buffer (`BufWriter`) | `write_all` | Kho jaata hai | Kho jaata hai |
| 2. OS ka page cache | `BufWriter::flush()` | **Bachta hai** | Kho sakta hai |
| 3. Asli disk | `File::sync_all()` (fsync) | Bachta hai | **Bachta hai** |

- **`flush()`** sirf hamare buffer ka data OS ko de deta hai. Isse OS ko pata hai, par disk par pakka nahi.
- **`sync_all()`** OS se kehta hai "ye data physical disk par likh ke batao". Ye **dheema** hai (milliseconds), kyunki disk ka intezaar karta hai.

WiseDB mein har append ke baad `flush()` hota hai (process crash se bachne ke liye), aur `sync_all()` `SyncMode` ke hisaab se.

## SyncMode: throughput vs durability
`sync_all` jitni baar chalega utna surakshit, par utna dheema.

| Mode | Kab sync | Fayda | Nuksaan |
|---|---|---|---|
| `EveryWrite` | Har write ke baad | "Ho gaya" matlab disk par hai | Sabse dheema |
| `EveryN(n)` | Har `n` writes ke baad | Tez, kuch surakshit | Power cut par aakhri `n-1` writes ja sakte hain |
| `OsDecides` | Kabhi nahi (OS khud) | Sabse tez | Power cut par kuch bhi ja sakta hai |

Ye ek **knob** hai: use case ke hisaab se chuno. Tests mein hum `OsDecides` use karte hain, warna 10,000 fsync bahut der lete.

## Record format (little-endian)

```
| crc32 (4B) | len (4B) | type (1B) | payload (len bytes) |
```

**Little-endian** matlab number ka sabse chhota byte pehle. `11` (u32) ke bytes: `[11, 0, 0, 0]`. x86 aur ARM dono par yahi naturally hota hai, aur Rust mein `to_le_bytes()` / `from_le_bytes()` se milta hai. Format ek baar tay ho jaaye to har machine par wahi bytes likhe/padhe jaate hain.

| type | Matlab | Payload |
|---|---|---|
| 1 | Put | `key_len (4B) key val_len (4B) val` |
| 2 | Delete | `key_len (4B) key` |
| 3 | Batch | `op_count (4B)` phir har op: `type (1B)` + uska payload |

## crc32 (checksum) kya hai?
Bytes ka ek chhota "fingerprint" (4 bytes). Likhte waqt `len | type | payload` ka crc nikal ke saath store karte hain. Padhte waqt dobara nikaalte hain: agar match na kare, to koi byte badal gaya ya adhoora likha gaya.

crc32 galti **pakadta** hai, thik nahi karta, aur kisi ne jaan-boojh kar chhed-chhad ki ho to ye security nahi deta.

## Torn write (adhoora likha record)
Crash ke waqt aakhri record aadha hi disk par pahunch sakta hai. Replay mein:
- bytes kam hain (record poora hone jitne nahi) **ya**
- bytes poore hain par crc galat hai, aur uske baad **kuch nahi** hai

to ye normal crash hai: wahin ruk jao, error nahi. Aakhri record ka user ko "ho gaya" nahi bola gaya tha (agar `EveryWrite` tha), isliye use khona theek hai.

## Beech ki corruption
Agar galat crc ke **baad bhi** sahi records hain, to ye crash nahi, asli kharabi hai (disk ya software bug). Tab `StorageError::Corruption` dete hain, chupchaap aage nahi badhte, kyunki beech ka data kho jaana "normal" nahi hai.

## Batch atomicity
Poora batch **ek record** hai, aur uska **ek crc**. Crash mein file kahin bhi kat sakti hai:
- batch record poora likha gaya -> saare operations replay honge.
- batch record aadha kata -> crc/length poora nahi, **poora record chhut jaata hai**, koi bhi op nahi.

Beech ka haal (aadha batch) mumkin hi nahi.

> Ye **durability** ki atomicity hai. Kisi doosre thread ko `get` karte waqt aadha batch dikh sakta hai (abhi isolation nahi hai).

## Adhoora tukda kaatna kyun zaroori hai
Maan lo crash ke baad file mein aakhir mein adhoora record pada hai. Agar hum seedha uske baad naye records append kar dein, to agli baar replay mein wo adhoora record "beech mein" aa jaayega, aur uske baad sahi records hain: yaani "beech ki corruption" jaisa lagega. Isliye replay ke baad adhoora tukda hatana padta hai. Day 6 mein ye aise hota hai: `Db::open` bache hue WAL replay karke unka data ek nayi SSTable mein likh deta hai, purane WAL hata deta hai, aur naya khaali WAL shuru karta hai, isliye adhoora tukda kabhi naye records ke saath nahi milta. (Manifest apna adhoora tukda `set_len` se kaat deta hai.)

## Mutex vs lock-free
- **MemTable (SkipMap)**: lock-free, kai threads ek saath padh/likh sakte hain.
- **WAL**: file ek hi hai aur order matter karta hai, isliye `Mutex<Wal>`. Lock ko WAL append **aur** MemTable apply, dono ke beech pakde rakhte hain, taaki do threads ka WAL order aur MemTable order alag na ho jaaye. Nahi to replay ke baad wo key alag value par aa sakti thi jo crash se pehle live thi.
- **Reads** `Mutex` chhoote hi nahi, to writers par rukte nahi.
