# Day 63: filtered search ke modes (selectivity x near / far / random). f32 aur sq8 graph dono.
# Resumable: har workload ki file poori hone par hi banti hai, aur `done.txt` wala dataset chhoot jaata hai.
# Use: powershell -File filter.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Threads 6] [-Only sift1m]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [int]$Threads = 6,
    [string]$Only = "",
    # Ek saath 4 graphs + f32 base RAM mein: 16 GB laptop par poora 1M nahi samata.
    [string]$Gamma = "2,4",
    [int]$Scale = 1
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "safe.ps1")
foreach ($s in @(@("sift1m", "l2", 300000), @("dbpedia100k", "cosine", 50000), @("glove100", "cosine", 300000))) {
    if ($Only -and $s[0] -ne $Only) { continue }
    $done = Join-Path $Out "$($s[0])\done.txt"
    if (Test-Path $done) { continue }
    Wait-AcPower
    & $Exe run --data (Join-Path $Data "$($s[0])\vecs") --name $s[0] --metric $s[1] --filter none,sq8 `
        --limit ($s[2] * $Scale) --gamma $Gamma --m 16 --efc 200 --ef 10,20,40,80,160,320,640,1280 --queries 500 `
        --build-threads $Threads --threads $Threads --runs 3 --out $Out
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
    Set-Content -Path $done -Value "threads=$Threads" -Encoding ascii
    if (-not $Only) { Suspend-ForCooling }
}
