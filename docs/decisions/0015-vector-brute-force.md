# 0015: Vector storage aur brute-force pehle

1. **Vector alag key space mein** (row mein bhi): search poori row decode na kare. Cost: dobara storage.
2. **Distance = "chhota behtar"** teeno metrics ke liye (Dot ko negate): ek hi heap logic.
3. **f64 accumulation**, f32 result.
4. **NaN/infinity write par mana**, query par bhi: total order tootta hai.
5. **Zero vector par cosine = 1.0**, error nahi: ek zero embedding poori query fail na kare.
6. **vector_cols sirf relational** par (wide/document par abhi nahi).
7. **Brute-force pehle**: exact hai, simple hai, aur HNSW ke recall ka ground truth banega.
