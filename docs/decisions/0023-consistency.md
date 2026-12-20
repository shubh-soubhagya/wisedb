# 0023: Tunable consistency

1. **Do level: STRONG aur EVENTUAL.** STRONG = linearizable (leader + ReadIndex barrier), EVENTUAL = local, kisi bhi node par.
2. **Default STRONG.** Pehle (Day 24-25) leader par local read thi bina barrier ke: kata hua purana leader stale data de sakta tha. Ab surakshit default; sasta level maangna padta hai.
3. **ReadIndex, LeaseRead nahi.** LeaseRead clock drift ke nagany hone par tikta hai; ReadIndex sirf majority par. Seekhne wale project ke liye sahi cheez pehle.
4. **STRONG follower par redirect**, follower-read-with-barrier nahi (extra RPC aur complexity; baad mein).
5. **Barrier fail = error, stale fallback nahi.** Majority na mile to read mana (CP, availability nahi).
6. **Single-node mode:** level sirf session mein yaad rakha jaata hai (sab pehle se strong hai).
