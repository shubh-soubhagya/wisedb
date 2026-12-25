# Day 60: (1) build time 1 / 4 / 12 threads, (2) M x ef_construction grid, dimension ke default chunne ke liye.
# Sab **subsets** par (SIFT 200k / 100k, GloVe 100k, DBpedia 50k). Resumable: poori CSV wale config chhod deta hai.
# Use: powershell -File grid.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> [-Threads 6]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [int]$Threads = 6
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "safe.ps1")

# Poori CSV = header + har ef ki ek line. Kati hui (power cut) CSV dobara banti hai.
function Test-Complete($csv, $lines) { (Test-Path $csv) -and (@(Get-Content $csv).Count -ge $lines) }

foreach ($t in 1, 4, 12) {
    if (Test-Complete (Join-Path $Out "build_t$t\sift200k\hnsw_flat\M16_efc200.csv") 3) { continue }
    Wait-AcPower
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
    $ran = $false
    foreach ($m in 8, 16, 32, 48) {
        foreach ($efc in 100, 200, 400) {
            if (Test-Complete (Join-Path $Out "grid\$($s[0])\hnsw_flat\M${m}_efc$efc.csv") 8) { continue }
            Wait-AcPower
            & $Exe run --data (Join-Path $Data "$($s[1])\vecs") --name $s[0] --metric $s[2] --limit $s[3] --queries 2000 `
                --variants hnsw_flat --m $m --efc $efc --ef 10,20,40,80,160,320,640 --build-threads $Threads `
                --threads $Threads --out (Join-Path $Out "grid")
            if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $($s[0])" }
            $ran = $true
        }
    }
    if ($ran) { Suspend-ForCooling }
}
