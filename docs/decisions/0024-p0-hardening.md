# 0024: P0 hardening

1. **Fail-stop on node-local errors in replicated apply.** Command ki galti (har node par wahi) aur node ka apna error (disk/IO/corruption, conflict) alag cheezein hain. Pehla "apply ho gaya, kuch nahi likha" maana ja sakta hai; doosra nahi, warna replicas hamesha ke liye alag. `ExecError::is_node_local()` batata hai kaun sa. Keemat: disk full par node ruk jaata hai (restart/operator chahiye), par data galat nahi hota.
2. **Expression depth 64.** Parser ki recursion aur tree ki gehrai dono par seema (chain wali `and`/`or` bhi). 64 isliye ki Raft log serde_json se jaata hai (recursion limit 128, Op/Command ki apni nesting ke saath).
3. **Script size 16 MiB.** Lex se pehle mana.
4. **Session expiry, do seemayein.** Idle TTL (sessions ka map badhta na rahe) aur txn max age (active client bhi GC watermark na rok sake). Reaper `Weak` pakadta hai, table girte hi thread khatam. Default 300 s dono.
5. **Server-side rollback ka sanket:** abort hone ke baad client ka `Commit` "koi transaction khuli nahi hai" error paata hai. Alag error code abhi nahi (gaps list ka "error code enum" item).
