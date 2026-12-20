# 0019: Command layer

1. **Language = TOML data**; parser mein koi word hard-coded nahi. (User ne pehle hi kaha: command words woh khud define karega; main koi keyword nahi daalta.) Template `lang/wisedb.lang.toml` khaali, tests `lang/test.lang.toml` (dummy words) se.
2. **Patterns mein literal words directly** (plan ka `{{KW_*}}` inline), alag keyword table nahi: ek jagah likho, wahi reserved.
3. **Lexer symbols language se seekhta hai** (longest match), sirf `( ) , . [ ]` fixed. Isse `==`, `>>>`, `**` jaisi cheezein bina code badle chalti hain.
4. **Ambiguity = error** (first-match-wins nahi): patterns takrayein to load/parse par pata chale, chup-chaap galat command na chale.
5. **Optional group mein keyword mila = committed**: galat input par asli wajah dikhe.
6. **`literal_list` kind nahi** (koi Op use nahi karta); `projection`, `assignments`, `level` explicit kinds.
7. **Unfilled template = ek error, poori list**: user ko ek baar mein saare placeholders dikhen.
8. **`Remove`/`Modify` mein filter zaroori**: galti se poori table na ud jaye (Op ka niyam, language ka nahi).
9. **Types ke words language ke** (`[types]`), `vector ( dim )` ka bracket form fixed.
