# Transactions (Snapshot Isolation)

## Idea
`begin` par snapshot (`read_ts`) milta hai. Transaction ko poori umar wahi duniya dikhti hai, chahe baad mein doosre commit karein. Writes local buffer mein; `commit` par sab ek saath.

## Conflict (first-committer-wins)
Commit par dekho: kya kisi ne **meri likhi hui key** ko mere `read_ts` ke baad commit kiya? Haan to `Conflict`, client dobara try kare (naye snapshot par). Isse lost update nahi hota: do transactions `counter` padh kar +1 karein to ek fail hota hai (test `concurrent_counter_has_no_lost_updates`).

## Commit ka kram (ek lock ke andar)
1. Conflict check (`recent` map: key -> aakhri commit ts).
2. `commit_ts = last_committed + 1`.
3. Ek atomic batch: user ki writes + reserved key `last_ts`. `write_batch_at(batch, commit_ts)`.
4. `recent` update, `last_committed = commit_ts`.

Lock ke andar isliye ki commit order = ts order, aur naya transaction kabhi aadha commit na dekhe.

## Crash
Batch = ek WAL record: ya poora, ya bilkul nahi (test `torn_commit_record_loses_the_whole_transaction`). `last_ts` usi batch mein hai, to restart par ts sahi, aur adhoora commit ho to ts bhi wapas.

## Conflict history ki safai
`recent` ko chalte transactions ke sabse purane `read_ts` tak hi chahiye. Transaction khatam hote hi (commit/rollback/drop) purani history hat jaati hai.

## Write skew (SI ki seema)
Do transactions ek doosre ki key padhkar apni-apni alag key likhein to dono commit ho jaate hain, jo serial order mein nahi hota. Fix: read-set validation (serializable). Abhi nahi.
