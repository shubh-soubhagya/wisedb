# Day 62: poore datasets par ek parallel-built graph, us par har quantizer x rerank guna x ef (rerank RAM ke f32 se).
# Resumable: jis dataset ka `done.txt` hai use chhod deta hai.
# Use: powershell -File quant.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Threads 6]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [int]$Threads = 6
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "safe.ps1")
$sets = @(
    # naam (folder bhi), metric, quantizers
    @("sift1m", "l2", "none,sq8,pq,pq16,binary"),
    @("dbpedia100k", "cosine", "none,sq8,pq,pq192,binary"),
    @("glove100", "cosine", "none,sq8,pq,binary")
)
foreach ($s in $sets) {
    $done = Join-Path $Out "$($s[0])\done.txt"
    if (Test-Path $done) { continue }
    Wait-AcPower
    & $Exe run --data (Join-Path $Data "$($s[0])\vecs") --name $s[0] --metric $s[1] --quant $s[2] `
        --rerank 0,1,2,4,8,16,beam --m 16 --efc 200 --ef 10,20,40,80,160,320,640 --queries 1000 `
        --build-threads $Threads --threads $Threads --runs 3 --out $Out
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
    Set-Content -Path $done -Value "threads=$Threads" -Encoding ascii
    Suspend-ForCooling
}
