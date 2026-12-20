# 0013: Key encoding aur catalog

**Faisle**
1. **Schema serde_json + version byte**, bincode nahi. bincode project band ho chuka hai; schema chhota hai; JSON debug karna aasaan. Version byte se format baad mein badal sakta hai. (Plan mein bincode tha: jaanbujh kar alag.)
2. **Json aur Vector key nahi bante** (`NotKeyable`): inka natural total order nahi, aur bade bytes key ko phula denge.
3. **Descending = byte inversion**, alag comparator nahi: engine sirf bytewise sort jaanta hai.
4. **Float NaN canonical**: sab NaN ek hi bytes, warna Eq/Ord tootega.
5. **Table id ek counter key se**, transaction ke andar. Do saath bani tables counter par write-write conflict dengi (SI), to id dohrata nahi.
6. **Key columns non-nullable**: Null key mein ghus sakta hai (tag 0x00) par primary key mein ambiguity se bachne ke liye schema roke.

**Chhoda:** length-prefix strings (order toot-ta hai, `mvcc-keys` jaisa).
