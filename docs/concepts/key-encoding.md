# Key encoding (order-preserving)

**Problem:** engine sirf bytes ko *bytewise* sort karta hai. Hum chahte hain `Int(-5) < Int(3)`, `Float`, `Text` sab apne asli order mein sort hon. Isliye har type ko aise bytes mein badlo ki **bytes ka order = value ka order**.

## Har type ka encoding
| Type | Tag | Encoding | Kyun |
|---|---|---|---|
| Null | 0x00 | sirf tag | sabse chhota |
| Bool | 0x01 | 0/1 | |
| Int | 0x02 | i64 big-endian, **sign bit flip** | two's complement mein negative bade dikhte hain; flip se -ve < +ve |
| Float | 0x03 | f64 bits: +ve ka sign bit flip, -ve ke **saare** bits flip | IEEE bits ko total order dena; NaN ek canonical |
| Text/Bytes | 0x04/0x05 | `00 -> 00 FF` escape, end par `00 00` | "ab" < "abc" rahe aur composite key mein boundary saaf rahe |
| Json | 0x06 | escaped text | **key nahi bana sakta** (sirf value) |
| Vector | 0x07 | len + f32 | **key nahi bana sakta** |

Tag ka matlab: alag types ka order fix hai (Null < Bool < Int < Float < Text < Bytes ...). `Datum` ka `Ord` bhi yahi order deta hai, aur proptest dono ko match karta hai.

## Composite keys
`encode_key(&[a, b])` = `enc(a) ++ enc(b)`. Terminator `00 00` ki wajah se `("a", "b")` aur `("ab", "")` mix nahi hote. Test: `a.cmp(b) == enc(a).cmp(enc(b))` Vec<Datum> par bhi.

## Descending
Clustering column desc ho to uske **har byte ko invert** (`!b`). Order ulta ho jaata hai, aur decode mein wapas invert.

## Key scheme (pehla byte = kind)
Catalog 01, Row 02, Wide cell 03, Document 04, Secondary index 05, Vector 06, HNSW 07. Ids 4 byte big-endian. Ek table ki sab keys ek hi prefix ke neeche, to scan = `prefix .. prefix_end(prefix)`.

## Hostile input
Decode kabhi panic nahi karta: bada vector length bytes se check hota hai (allocation nahi), kharab escape / UTF-8 par `Decode` error.
