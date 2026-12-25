# Stardust

Stardust is an experimental JavaScript engine written in Rust for Equicord-2 plugins. It uses Oxc to parse JavaScript and runs its own bytecode.

**JavaScript support is incomplete. Do not run untrusted plugins.**

## Getting started

```sh
cargo build --locked --bin stardust-worker
cargo test --locked
```

The [loader example](examples/loader.rs) starts one worker process per plugin. Each plugin has its own heap, instruction budget and deadline. File access requires explicit permission from the host.

Compile untrusted source in a worker, not with `Program::compile` in your own process. Deeply nested source close to the 1 MiB limit can use about 700 MiB of stack. The worker closes if its source is nested too deeply.

| Platform | Worker limits |
| --- | --- |
| Windows | No access to your files or the network, no new processes, 256 MiB of memory. It can still read Windows and Program Files. The first start adds an app container profile named `Stardust.Worker`. |
| Linux | No access to files or the network, no new processes, 256 MiB of memory. |
| macOS | No access to files or the network, no new processes. Memory is not limited. Not yet tested on a Mac. |

Other platforms have no such limits.

From Rust, use `Worker::call` for JSON or `Worker::call_bytes` for binary data. Both wait for promises within the call deadline. Cancelling a call through `Worker::cancellation_handle()` closes the worker.

## Equicord-2

Run these PowerShell commands from Stardust with Equicord-2 in `../Equicord-2` and its plugins bundled.

### Try a plugin

```powershell
$plugins = "../Equicord-2/dist/plugins"
$prelude = "../Equicord-2/crates/equicord-loader/src/bridge/stardust/prelude.js"
'{"t":"READY","d":{"user":{"flags":16}}}' |
    cargo run --locked --example loader -- target/debug/stardust-worker.exe $prelude "$plugins/experiments.js"
```

Experiments changes `flags` to `17`. The loader reads one JSON packet per line and prints the resulting packet or `null` if a plugin drops it.

### Profile-guided builds

Every push to `main` builds optimized workers for Windows, Linux and macOS and tests them with the Equicord-2 loader. Pushing a `v*` tag also publishes them as a release. To build the loader against one, unpack its archive and set `STARDUST_DIR` to that folder.

To build one locally, run `rustup component add llvm-tools` once, then `./scripts/pgo.ps1`. It trains on offline Equicord plugins and synthetic events, then prints the optimized worker path.

### Precompile plugins

Stardust precompiles its built-ins. To embed plugin source and bytecode too, set `STARDUST_PRECOMPILE` to a list of bundle paths. Changed bundles compile at runtime until you rebuild.

```powershell
$env:STARDUST_PRECOMPILE = @(
    "../Equicord-2/dist/plugins/experiments.js"
    "../Equicord-2/dist/plugins/imageLink.js"
) -join [IO.Path]::PathSeparator
cargo build --locked --release --bin stardust-worker
Remove-Item Env:STARDUST_PRECOMPILE
```

### Build the loader without QuickJS

```powershell
$env:STARDUST_DIR = (Get-Location).Path
cargo build --locked --manifest-path ../Equicord-2/Cargo.toml -p equicord-loader --no-default-features --features stardust
```

The loader looks for `stardust-worker.exe` in the Equicord home directory.

### Plugin permissions

Equicord-2 supplies the JavaScript API and saves plugin settings. Built-in plugins get storage, styles, UI extensions, logging, plugin status and soundpack names by default.

Set `stardust.grants.<plugin>.<method>` to `true` for each required method. Common grants include the following.

| Method | Access |
| --- | --- |
| `equicord.stores.message`, `equicord.stores.messages` | Read cached messages. |
| `equicord.messages.updateMessage` | Edit a message locally. |
| `host.image` | Process up to 5 MiB of binary data in each direction. |
| `host.fetch` | List exact origins in `stardust.fetchOrigins.<plugin>`, e.g. `["https://example.org"]`. The plugin handles redirects. Requests time out after 1.5 seconds. Responses are capped at 2 MiB. |
| `host.webSocket` | List ports in `stardust.wsPorts.<plugin>`, e.g. `[6888]`. Up to eight loopback text connections per plugin. |

### Integration tests

```powershell
cargo test --locked -- --ignored
cargo run --locked --example equicord -- ../Equicord-2
```

The ignored tests also accept `EQUICORD_DIR` for a different checkout.

Run the native loader tests in a scratch profile. The lifecycle test enables all implemented grants.

```powershell
$env:STARDUST_DIR = (Get-Location).Path
$env:STARDUST_TEST_WORKER = (Resolve-Path target/debug/stardust-worker.exe).Path
$env:EQUICORD_HOME = (New-Item -ItemType Directory "target/test-$([guid]::NewGuid())").FullName
cargo test --locked --manifest-path ../Equicord-2/Cargo.toml -p equicord-loader --no-default-features --features stardust -- bridge::engine:: --include-ignored --test-threads=1
```

[GPL-3.0-or-later](LICENSE)
