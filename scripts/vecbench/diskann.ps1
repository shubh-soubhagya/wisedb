# Day 65: DiskANN (file ek baar banti hai) vs HNSW f32 / sq8, phir RAM mein vamana / nsg / hnsw_flat, phir shards wala build.
# Use: powershell -File diskann.ps1 -Exe <vecbench.exe> -Data <wisedb-datasets> -Out <results dir> -Work <index files ka folder>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Data,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string]$Work,
    [ValidateSet("build", "disk", "hnsw", "graphs", "shards")][string[]]$Steps = @("build", "disk", "hnsw", "graphs", "shards"),
    [int]$Threads = 6,
    [int]$Queries = 1000,
    [int]$Runs = 3
)
$ErrorActionPreference = "Stop"
$common = @("run", "--data", (Join-Path $Data "sift1m\vecs"), "--name", "sift1m", "--metric", "l2",
    "--build-threads", $Threads, "--threads", $Threads, "--out", $Out, "--queries", $Queries, "--runs", $Runs)
function Invoke-Bench([string[]]$More) {
    & $Exe @common @More
    if ($LASTEXITCODE -ne 0) { throw "vecbench fail: $More" }
}
$disk = @("--disk", (Join-Path $Work "sift_r64"), "--r", "64", "--l", "100")
foreach ($step in $Steps) {
    switch ($step) {
        # Sirf file banao (ek chhota sweep saath mein).
        "build" { Invoke-Bench ($disk + @("--beams", "1", "--ef", "10")) }
        "disk" { Invoke-Bench ($disk + @("--beams", "1,2,4,8", "--ef", "10,20,40,60,100,160,250", "--direct", "1")) }
        "hnsw" { Invoke-Bench @("--quant", "none,sq8", "--rerank", "4", "--m", "16", "--efc", "200", "--ef", "10,20,40,80,160,320") }
        "graphs" { Invoke-Bench @("--variants", "vamana,nsg,hnsw_flat", "--m", "32", "--efc", "100", "--ef", "10,20,40,80,160,320") }
        "shards" {
            Invoke-Bench @("--disk", (Join-Path $Work "sift_r64_shards"), "--r", "64", "--l", "100", "--build-mb", "400",
                "--beams", "2", "--ef", "10,20,40,60,100,160,250", "--direct", "1")
        }
    }
}
