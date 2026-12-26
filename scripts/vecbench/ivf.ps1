# Day 64: IVF-Flat (lists = 1, 4, 16 x sqrt(n)) vs HNSW f32 / sq8 vs flat, wahi queries; phir drift.
# Resumable: jis dataset ka `done.txt` hai use chhod deta hai.
# Use: powershell -File ivf.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Threads 6]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [int]$Threads = 6,
    [string]$Only = ""
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "safe.ps1")
$sets = @(@("sift1m", "l2"), @("dbpedia100k", "cosine"), @("glove100", "cosine"))
foreach ($s in $sets) {
    if ($Only -and $Only -ne $s[0]) { continue }
    $done = Join-Path $Out "$($s[0])\done.txt"
    if (Test-Path $done) { continue }
    Wait-AcPower
    $common = @("run", "--data", (Join-Path $Data "$($s[0])\vecs"), "--name", $s[0], "--metric", $s[1],
        "--build-threads", $Threads, "--threads", $Threads, "--out", $Out)
    & $Exe @common --variants "ivf_flat@x1,ivf_flat@x4,ivf_flat@x16" --ef "1,2,4,8,16,32,64,128" `
        --queries 1000 --runs 3 --targets "0.9,0.95,0.99"
    if ($LASTEXITCODE -ne 0) { throw "ivf fail: $($s[0])" }
    Suspend-ForCooling
    & $Exe @common --variants flat --flat-queries 100 --queries 1000 --runs 1
    if ($LASTEXITCODE -ne 0) { throw "flat fail: $($s[0])" }
    & $Exe @common --quant "none,sq8" --rerank 4 --m 16 --efc 200 --ef "10,20,40,80,160,320,640" `
        --queries 1000 --runs 3
    if ($LASTEXITCODE -ne 0) { throw "hnsw fail: $($s[0])" }
    Suspend-ForCooling
    & $Exe @common --drift x4 --ef "4,8,16,32,64" --queries 1000 --runs 1
    if ($LASTEXITCODE -ne 0) { throw "drift fail: $($s[0])" }
    Set-Content -Path $done -Value "threads=$Threads" -Encoding ascii
    Suspend-ForCooling
}
