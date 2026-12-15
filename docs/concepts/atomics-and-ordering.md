# AtomicUsize, Ordering aur Interior Mutability

## Interior mutability
Normal Rust mein badalne ke liye `&mut self` chahiye, jo ek waqt mein sirf ek hi ho sakta hai. `Arc<MemTable>` ko kai threads share karte hain, to sab ke paas sirf `&self` hota hai.

**Interior mutability** ka matlab hai: `&self` hote hue bhi andar ki cheez safely badalna. `AtomicUsize` aur `SkipMap`, dono yahi karte hain. Isi wajah se `put(&self, ...)` likha ja sakta hai.

## AtomicUsize
Ek integer jise multiple threads bina `Mutex` ke safely badal sakte hain. `fetch_add(n, ordering)` ek hi, adhoora-na-hone-wale (indivisible) step mein `n` jod deta hai. Do threads ek saath jodein to koi update kho nahi jaata.

Hum isse `approx_size` ke liye use karte hain: har `put`/`delete` par key + value ke bytes jodte hain. Flush kab karna hai (Day 4), ye isi se tay hoga.

## Ordering::Relaxed kyun kaafi hai?
`Ordering` batata hai ki ek thread ke atomic operation ke aas-paas ke baaki memory operations dusre threads ko kis kram mein dikhein.

- `Relaxed`: sirf itni guarantee ki **ye atomic khud** sahi rahega (koi update kho nahi jaayega). Dusre data ke saath koi ordering ki guarantee nahi.
- `Acquire`/`Release`/`SeqCst`: dusre data ke saath ordering bhi dete hain, par mehenge hain.

Hamare counter se koi aur data protect nahi ho raha. Wo sirf ek **andaaza** hai, aur thoda purana number padh lena bhi theek hai. Isliye `Relaxed` sahi aur sabse sasta hai.

> Agar kabhi counter ke aadhar par kisi **doosre data** ko dekhna ho (jaise "flag set hai to data ready hai"), tab `Acquire`/`Release` chahiye hoga.

## Overwrite par size kyun nahi ghatta?
Humne purani entry ke bytes ghatane ka kaam nahi kiya, kyunki iske liye purani value padhni padegi aur do atomic steps (padho, phir badlo) race kar sakte hain. Flush ke faisle ke liye thoda zyada andaaza chalta hai, isliye `approx_size` ek upper-bound jaisa hai.
