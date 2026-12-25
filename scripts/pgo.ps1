param([string]$Equicord = "../Equicord-2")

$ErrorActionPreference = "Stop"
$target = rustc --print host-tuple
$profdata = Get-Command "$(rustc --print target-libdir)/../bin/llvm-profdata", "llvm-profdata" -ErrorAction SilentlyContinue | Select-Object -First 1
if (!$profdata) { throw "llvm-profdata not found. Run: rustup component add llvm-tools" }
$dir = (New-Item -ItemType Directory -Force "$PSScriptRoot/../target/pgo").FullName
$run = (New-Item -ItemType Directory "$dir/$([guid]::NewGuid())").FullName
$release = "$dir/$target/release"
$flags = $env:CARGO_ENCODED_RUSTFLAGS
$profile = $env:LLVM_PROFILE_FILE
$encoding = $OutputEncoding
Push-Location "$PSScriptRoot/.."
try {
    $OutputEncoding = [Text.UTF8Encoding]::new($false)
    $env:CARGO_ENCODED_RUSTFLAGS = "-Cprofile-generate=$dir/raw$([char]31)--cfg=profiling"
    $env:LLVM_PROFILE_FILE = "$run/%m-%p.profraw"
    cargo build --release --locked --target $target --target-dir $dir --bin stardust-worker --example equicord
    if ($LASTEXITCODE) { throw "Instrumented build failed" }
    $worker = (Get-Command "$release/stardust-worker").Source
    & "$release/examples/equicord" $Equicord $worker
    if ($LASTEXITCODE) { throw "Plugin and worker training failed" }

    & $profdata merge -o "$run.profdata" $run
    if ($LASTEXITCODE) { throw "Profile merge failed" }
    $env:CARGO_ENCODED_RUSTFLAGS = "-Cprofile-use=$run.profdata"
    cargo build --release --locked --target $target --target-dir $dir --bin stardust-worker
    if ($LASTEXITCODE) { throw "Optimized build failed" }
    (Get-Command "$release/stardust-worker").Source
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags
    $env:LLVM_PROFILE_FILE = $profile
    $OutputEncoding = $encoding
    Pop-Location
}
