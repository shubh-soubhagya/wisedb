# Baseline / full-set runs: SIFT1M, GloVe-100, DBpedia-100k (M=16, efC=200).
# Use: powershell -File baseline.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Tag name]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [string]$Variants = "flat,hnsw_flat"
)
$ErrorActionPreference = "Stop"
foreach ($d in @(@("sift1m", "l2"), @("glove100", "cosine"), @("dbpedia100k", "cosine"))) {
    & $Exe run --data (Join-Path $Data "$($d[0])\vecs") --name $d[0] --metric $d[1] --variants $Variants `
        --m 16 --efc 200 --recall100 --out $Out
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($d[0])" }
}
