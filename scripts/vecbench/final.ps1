# Day 60: poore datasets par ek parallel-built graph, us par: before/after (legacy vs all), reorder (BFS/RCM),
# early termination, chhote faisle (sorted queue, visited pool, prefetch) aur ef auto-tune.
# Resumable: jis dataset ka `done.txt` hai use chhod deta hai.
# Use: powershell -File final.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Threads 6]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [int]$Threads = 6
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "safe.ps1")
$specs = "legacy,all,all+bfs,all+rcm,all+patience16,all+patience48"
$sets = @(
    # naam, folder, metric, base graph, specs
    @("sift1m", "sift1m", "l2", "all", "$specs,all+sorted,all-pool"),
    # Cosine: base bina normalize, taaki legacy bhi usi graph se bane.
    @("dbpedia100k", "dbpedia100k", "cosine", "all-norm", $specs),
    @("glove100", "glove100", "cosine", "all-norm", "legacy,all,all+rcm,all+patience48")
)
foreach ($s in $sets) {
    $done = Join-Path $Out "$($s[0])\done.txt"
    if (Test-Path $done) { continue }
    Wait-AcPower
    & $Exe run --data (Join-Path $Data "$($s[1])\vecs") --name $s[0] --metric $s[2] --base $s[3] --variants $s[4] `
        --m 16 --efc 200 --ef 10,20,40,80,160,320,640 --build-threads $Threads `
        --threads $Threads --targets 0.9,0.95,0.99 --out $Out
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
    Set-Content -Path $done -Value "threads=$Threads" -Encoding ascii
    Suspend-ForCooling
}