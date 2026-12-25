# Datasets download + checksum. Repo ke bahar rakhte hain (kabhi commit nahi).
# Use: powershell -File scripts\vecbench\download.ps1 [-Dir C:\Users\me\wisedb-datasets]
param([string]$Dir = (Join-Path $env:USERPROFILE "wisedb-datasets"))
$ErrorActionPreference = "Stop"

# DBpedia text embeddings (OpenAI ada-002, 1536d, 100k) — Hugging Face ka ek pakka commit.
$hf = "https://huggingface.co/datasets/trengrj/ann-datasets/resolve/3f080e8f8e2d5d18cc396c6a5df53ca0d1e3132a/dbpedia-openai-ada002-1536-angular-100k"

# folder, file, url, sha256
$files = @(
    @("sift1m", "sift-128-euclidean.hdf5", "http://ann-benchmarks.com/sift-128-euclidean.hdf5", "DD6F0A6ED6B7EBB8934680F861A33ED01FF33991EAEE4FD60914D854A0CA5984"),
    @("glove100", "glove-100-angular.hdf5", "http://ann-benchmarks.com/glove-100-angular.hdf5", "544AF1D5E84E112CD4749571DCFD8CA109818A572F850AF75A3A09E093A953C4"),
    @("dbpedia100k", "train.parquet", "$hf/train/train.parquet", "8EEC558533B2D059C64C3B296AFD4BBA8DC516FEA4C69CC859E6A0146912AB04"),
    @("dbpedia100k", "test.parquet", "$hf/test/test.parquet", "3D33F662DA5A504013A0D832F08216AB9570D66E117C5B3EA6EB759E4D8666C8")
)

foreach ($f in $files) {
    $folder = Join-Path $Dir $f[0]
    New-Item -ItemType Directory -Force $folder | Out-Null
    $path = Join-Path $folder $f[1]
    if (-not (Test-Path $path)) {
        curl.exe -sSfL -o $path $f[2]
        if ($LASTEXITCODE -ne 0) { throw "download fail: $($f[2])" }
    }
    $got = (Get-FileHash $path -Algorithm SHA256).Hash
    if ($got -ne $f[3]) { throw "checksum galat: $path ($got)" }
    Write-Output "ok $path"
}
# Aage: python -I scripts\vecbench\convert.py hdf5 <file.hdf5> <dataset folder>\vecs
