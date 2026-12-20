# 0021: Server aur CLI

1. **Client text bhejta hai, server parse karta hai**: language ek jagah (server). Client ko sirf `statement_end` ke liye language file chahiye (REPL multi-line).
2. **Poora script pehle parse**: syntax galti par adhi script nahi chalti.
3. **Runtime error par rukna**, nateeje aur error dono lautana (kya ho chuka dikhe).
4. **Session = client ka `session_id`**; khaali = ek-baar. Server-side `HashMap`, har session ka `Mutex`.
5. **`spawn_blocking`**: executor sync/blocking hai.
6. **`protoc-bin-vendored`**: user ko protoc install nahi karna (Windows par aasaan, CI par bhi).
7. **Ek RPC abhi** (Execute); `Raft` RPC Day 24 mein.
8. **CLI args haath se parse** (bahari crate nahi): sirf 3-4 flags.
9. **Server band hone par graph rebuild**: HNSW graph disk par nahi rakha (plan ka optional stretch), restart par pehli ANN query par bunta hai.
