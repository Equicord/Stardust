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
    & "$release/examples/equicord" $Equicord
    if ($LASTEXITCODE) { throw "Plugin training failed" }

    $bridge = "$Equicord/crates/equicord-loader/src/bridge/stardust"
    $prelude = ("fetch", "prelude", "optional" | ForEach-Object {
        Get-Content "$bridge/$_.js" -Raw -Encoding utf8
    }) -join "`n"
    foreach ($name in "iLoveSpam", "experiments", "imageLink") {
        $source = Get-Content "$Equicord/dist/plugins/$name.js" -Raw -Encoding utf8
        $load = ConvertTo-Json -Compress -Depth 5 -InputObject @("load", $source, @(@{}, @(), $prelude))
        $event = switch ($name) {
            "iLoveSpam" { '["before","USER_UPDATE",{"flags":1048580,"public_flags":1048576}]' }
            "experiments" { '["before","READY",{"user":{"flags":16}}]' }
            "imageLink" { '["before","MESSAGE_CREATE",{"content":"https://example.invalid/image.png","embeds":[{"type":"image","url":"https://example.invalid/image.png"}],"attachments":[],"author":{"id":"1"}}]' }
        }
        $messages = @($load) + (@($event) * 1000) + @('["stop"]')
        $responses = $messages | & "$release/stardust-worker"
        if ($LASTEXITCODE -or $responses.Count -ne $messages.Count -or $responses -match '^\{"error":') {
            throw "Worker training failed for $name"
        }
    }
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
