# Skiplist aur Tombstone

## MemTable kya hai?
LSM tree mein naye writes pehle RAM ki ek sorted table mein jaate hain, jise **MemTable** kehte hain. RAM mein likhna disk se bahut tez hai. Jab ye table bhar jaati hai, tab ise disk par ek **SSTable** (sorted file) ke roop mein flush kiya jaata hai.

## Skiplist kya hai?
Skiplist ek sorted linked list hai jisme upar kai "express lanes" hoti hain. Search karte waqt pehle upar ki lane par bade kadam lete hain, phir neeche aakar bareeki se dhoondhte hain. Isse search/insert average O(log n) mein hota hai, aur data sorted rehta hai.

### `SkipMap` kyun, `BTreeMap + RwLock` kyun nahi?
| | `BTreeMap` + `RwLock` | `crossbeam_skiplist::SkipMap` |
|---|---|---|
| Thread-safe | Lock se | Lock-free, andar se |
| Do writers ek saath | Nahi, ek ko rukna padta hai | Haan |
| Writer ke dauran readers | Ruk jaate hain | Chalte rehte hain |
| Sorted range scan | Haan | Haan |

Database mein bahut saare threads ek saath padhte aur likhte hain, isliye lock par intezaar mehenga padta hai.

## Tombstone kya hai?
Delete par hum key ko map se **hatate nahi**, balki ek marker `Entry::Delete` likhte hain. Isse **tombstone** kehte hain.

### Key hata dena kyun galat hai?
Maan lo:
1. Key `"a" = 1` purani SSTable (disk) mein pehle se hai.
2. User `"a"` ko delete karta hai, aur hum MemTable se bas hata dete hain (ya MemTable mein `"a"` tha hi nahi).
3. Read aati hai: MemTable mein `"a"` milta hi nahi, to read neeche SSTable tak jaati hai.
4. SSTable mein `"a" = 1` mil jaata hai. **Deleted key wapas zinda dikh gayi.**

Tombstone ke saath: MemTable mein `"a" -> Delete` milta hai, read wahin ruk jaati hai aur "not found" deti hai.

### `get` ke teen jawab
| Jawab | Matlab | Aage kya |
|---|---|---|
| `Some(Entry::Put(v))` | Value mili | Wahi lauta do |
| `Some(Entry::Delete)` | Pakka delete hai | Aage mat dhoondho, "not found" do |
| `None` | MemTable ko pata nahi | Neeche ki SSTables mein dhoondho |

Tombstone jab disk ki sabse neechi level tak pahunch jaata hai (compaction), tab use hataya ja sakta hai.
