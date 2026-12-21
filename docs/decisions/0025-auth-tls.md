# 0025: Token auth + optional TLS

1. **Shared bearer token, tonic interceptor.** Sabse chhota kaam jo "koi bhi network se data badal sakta hai" band karta hai. Execute aur Raft dono par ek hi interceptor: Raft RPC ko alag chhodna cluster bigaadne ka raasta chhodna hota.
2. **Token file mein, flag mein nahi** (process list). Kam se kam 16 characters.
3. **Safe default:** bina token non-loopback par start nahi hota (`--insecure` se khatre ke saath chalta hai). Galti se khula DB network par na jaaye.
4. **TLS optional, rustls (`tls-ring`)**, cert/key files se; `rcgen` sirf tests mein. mTLS baad mein (token pehchaan ke liye kaafi maana).
5. **Error wajah nahi batata** ("auth fail"): guess karne waale ko token ke baare mein kuch nahi milta.
6. **Jo bacha:** server-generated session ids, Raft alag port + mTLS, per-user auth. (docs/production-gaps.md)
