# Day 60: (1) build time 1 / 4 / 12 threads, (2) M x ef_construction grid, dimension ke default chunne ke liye.
# Sab **subsets** par (SIFT 200k / 100k, GloVe 100k, DBpedia 50k).
# Use: powershell -File grid.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = "Stop"
foreach ($t in 1, 4, 12) {
    & $Exe run --data (Join-Path $Data "sift1m\vecs") --name sift200k --metric l2 --limit 200000 --queries 2000 `
        --variants hnsw_flat --m 16 --efc 200 --ef 40,80 --build-threads $t --out (Join-Path $Out "build_t$t")
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: build $t" }
}
$sets = @(
    @("sift100k", "sift1m", "l2", 100000),
    @("glove100k", "glove100", "cosine", 100000),
    @("dbpedia50k", "dbpedia100k", "cosine", 50000)
)
foreach ($s in $sets) {
    & $Exe run --data (Join-Path $Data "$($s[1])\vecs") --name $s[0] --metric $s[2] --limit $s[3] --queries 2000 `
        --variants hnsw_flat --m 8,16,32,48 --efc 100,200,400 --ef 10,20,40,80,160,320,640 --build-threads 12 `
        --out (Join-Path $Out "grid")
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
}