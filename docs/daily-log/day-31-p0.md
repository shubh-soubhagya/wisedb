# Day 31: P0 hardening (production gaps)

Gaps list ke teeno P0 maine pehle code mein verify kiye, phir fix.

1. **Raft apply fail-stop.** Pehli koshish ka test hollow nikla: mere failing applier ne marker write bhi fail kiya, to purane code mein bhi `Err` aata tha. Test ko "sirf ek commit fail" banaya; ab mutation (check hata do) par purana bug reproduce hota hai: `Ok(CommandResult{error: Some("disk full")})`, write chupchap gayab.
2. **Parser depth.** Pehle test: 100k `not` / `(` / `and` chain par `STATUS_STACK_OVERFLOW` (process abort), fix ke baad parse error. Dhyaan: serde_json ki recursion limit 128 ka dhyan rakh kar limit 64.
3. **Session expiry.** `SessionTable` + reaper thread; 3 gRPC tests; mutation (sweep band) par 2 fail.

**Checks:** dekho test-log. **Limit:** cluster-mode expiry ka alag end-to-end test nahi. Baaki list: [docs/production-gaps.md](../production-gaps.md).
