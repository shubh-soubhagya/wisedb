# Day 59 ablation: ek graph banta hai, har flag spec sirf layout / flags badal kar usi par naapa jaata hai, aur 3 runs
# mein specs baari-baari chalte hain (`vecbench run --base`). Dekho crates/wisedb-vecbench/src/ab.rs.
# Use: powershell -File ablation.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = "Stop"
$common = "legacy", "legacy+vec", "legacy+links", "legacy+pool", "legacy+simd", "legacy+prefetch", "legacy+sorted",
    "all", "all-prefetch", "all+sorted"
$sets = @(
    # naam, folder, metric, base limit, base graph, extra specs
    @("sift200k", "sift1m", "l2", 200000, "all", @()),
    # Cosine: base bina normalize ke, taaki dono roop usi graph se ban sakein.
    @("dbpedia50k", "dbpedia100k", "cosine", 50000, "all-norm", @("legacy+norm", "all-norm", "all+f16"))
)
foreach ($s in $sets) {
    $variants = ($common + $s[5]) -join ","
    & $Exe run --data (Join-Path $Data "$($s[1])\vecs") --name $s[0] --metric $s[2] --limit $s[3] --queries 2000 `
        --base $s[4] --variants $variants --m 16 --efc 200 --ef 10,40,80,160 --out $Out
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
}