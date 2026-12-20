# Hybrid query: filter + vector, ek snapshot par

"category = X ho aur query vector ke sabse nazdeek 10." Relational filter aur vector search ek hi transaction (snapshot) par.

## Do strategies
| | PreFilter | FilteredAnn |
|---|---|---|
| Kaise | filter (secondary index) se matching pks, sirf unpar **exact** distance | HNSW search mein filter closure (`node -> pk matching set mein?`) |
| Sahi? | bilkul exact | approximate (recall ~ HNSW jaisa) |
| Graph chahiye? | nahi (build bhi nahi hota) | haan |
| Kab jeet-ta hai | matching kam | matching zyada |

`Auto`: matching ki ginti <= `prefilter_threshold` (default 1000) to PreFilter, warna FilteredAnn.

## FilteredAnn ka ef-doubling
Filter selective ho to beam (`ef`) mein `k` matching nodes na aayein. Isliye: search -> `k` se kam mile aur `ef < live nodes` -> `ef *= 2`, dobara. (Closure ke saath graph traverse sab hota hai, sirf matching ginte hain; isliye bahut selective filter par ye poore graph tak pahunch sakta hai: ye PreFilter ka kaam hona chahiye.)

## Snapshot sahi kaise
- Matching set `index_lookup_pks` se **isi transaction** ke snapshot (+ apni likhi hui) par.
- Candidates (graph ya matching pks) + apne pending upserts -> har candidate ka vector snapshot se dobara padho -> distance wahin se. Row bhi wahin se (`get_row`).
- Isse: baad ke commits nahi dikhte, apni uncommitted insert dikhti hai, category badalne par row sahi filter mein, delete / rollback sahi.

## Naap (30k x 16d uniform, L2, k=10, release)
| Filter | Matching | PreFilter | FilteredAnn |
|---|---|---|---|
| rare | 300 | **2.9 ms** | 11.7 ms |
| mid | 2,700 | 22.8 ms | **6.6 ms** |
| big | 12,000 | 100 ms | **20 ms** |
| huge | 15,000 | 124 ms | **26 ms** |

Crossover ~ 1000 ke aaspaas: default threshold sahi baithta hai. Recall: PreFilter 1.0; FilteredAnn 0.995 se 1.0.
Dhyan: PreFilter ka waqt matching rows ke saath seedha badhta hai (har row ka vector `get`).
