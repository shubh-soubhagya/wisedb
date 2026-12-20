# 0014: ModelStore design

1. **Stateless store, `&mut Txn` argument.** Store cache nahi rakhta; schema caller deta hai (`Catalog::get_table`). Index aur row ek hi transaction mein, to atomic.
2. **`Txn::scan` add kiya** (txn crate mein, additive: API freeze ke andar). Binary-merge local writes + snapshot; guard test mein signature freeze.
3. **Index entry ki value khaali, pk key mein.** Row ko dobara `get_row` se laate hain (ek extra read) par index chhota aur update saaf.
4. **`TableSchema` mein naye fields** `indexes`, `clustering_desc` `#[serde(default)]`: purane stored schemas load hote rahenge.
5. **Index ids catalog counter se**, table ids ke saath: ek hi sequence, koi key space overlap nahi.
6. **Cell `Null` mana**: "hataana" aur "Null likhna" alag ho jaate hain; delete ke liye `delete_wide_row`.
