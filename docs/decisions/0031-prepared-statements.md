# 0031: Prepared statements aur params

Day 37 (`docs/plan/master-plan.md`).

## Problem
Values text ke andar jaati thin: app ek quote escape karna bhoole to user dusra statement chala sakta tha. Har request par dobara lex + parse.

## Faisla
- **Marker** language file se: `[meta] param` (optional, ek token; kisi aur token / punctuation se takraaye to load error). Sirf positional, `$1` jaisa numbering nahi.
- **Prepare** = lex + har statement ka command ek baar pehchano. Tokens aur command ka index rakhte hain, `Op` nahi.
- **Bind** = wahi command dobara match, marker ki jagah seedha `Datum`. Value kabhi lex nahi hoti, isliye injection ka rasta hi nahi. Koi naya `Datum` variant ya sentinel nahi; executor aur Raft ko pata bhi nahi (bound `Op` wahi hai).
- **Schema version / invalidation nahi chahiye** (plan mein tha): cache mein koi plan ya schema nahi, planning har execute par hoti hai.
- Marker: value, vector slot (poora vector) aur `int` slot (k, limit). Schema (vector ka dim) aur naam param nahi.
- NaN / infinity mana (text se bhi nahi likhe ja sakte). Kharab JSON param error (chup Null nahi).
- Proto: `Prepare` RPC; `ExecuteRequest` / `OpenCursorRequest` mein `statement_id`, `params` (naye field numbers, purane client chalte rahenge). `text + params` bina Prepare ke bhi.
- Cache har session mein, LRU, `--max-prepared` 256. Cluster mein node-local (session ki tarah).
- CLI: `--param kism:value` (script mode). Plan mein "docs/instagram example" tha; repo mein aisa example nahi hai.

## Seema
- Named session ke bina `Prepare` nahi.
- Cache statements ki ginti se bandha hai, bytes se nahi: 256 bade (MB wale) statements zyada RAM le sakte hain.
- Bind abhi bhi command ka pattern chalata hai (parse ka chhota hissa), tree cache nahi.
- Text parse khud dheema hai (point query ~80 us, 1536-d vector ~19 ms): lexer har position par symbols ke liye allocate karta hai. Theek nahi kiya.
