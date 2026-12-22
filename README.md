# Stardust

Experimental JavaScript engine for sandboxed plugins. Oxc parses JavaScript. Stardust compiles it to bytecode and runs it in a Rust VM.

Each plugin has its own heap, instruction budget and deadline. The loader example runs each plugin in a separate worker process. File access requires explicit host permissions. JavaScript support is partial. Do not use this build for untrusted plugins.

```sh
cargo test
cargo build --bin stardust-worker
```

Use `Worker::call` for JSON and `Worker::call_bytes` for binary data. Both wait for promises within the call deadline. Cancelling through `Worker::cancellation_handle()` closes the worker. Start a new worker for later calls.

## Equicord-2

Equicord-2 supplies its plugin API and grants when it starts each worker. The ignored integration tests read its prelude from `../Equicord-2` or `EQUICORD_DIR`.

With both checkouts side by side and the plugins bundled, run the integration checks and build the loader without QuickJS.

```sh
cargo test -- --ignored
cargo run --example equicord -- ../Equicord-2
cargo run --example loader -- target/debug/stardust-worker.exe ../Equicord-2/crates/equicord-loader/src/bridge/stardust/prelude.js ../Equicord-2/dist/plugins/alwaysAnimate.js
```

The loader example reads one JSON packet per line from stdin and writes the result or `null` for a dropped packet. Omit `.exe` outside Windows.

```powershell
$env:STARDUST_DIR = (Get-Location).Path
cargo build --locked --bin stardust-worker
cargo build --locked --manifest-path ../Equicord-2/Cargo.toml -p equicord-loader --no-default-features
```

The loader expects `stardust-worker.exe` in the Equicord home directory. Built-in plugins get private JSON storage, styles, UI extensions, logging, plugin status and soundpack names. Store queries, user settings, surface events, notifications and audio require grants under `stardust.grants.<plugin>.<method>`.

JSON settings written by a plugin persist across restarts. Local message reads and edits require separate `equicord.stores.message`, `equicord.stores.messages` and `equicord.messages.updateMessage` grants. Image operations require `host.image` and accept up to 5 MiB of binary data each way.

Plugin fetch requires `stardust.grants.<plugin>.host.fetch` set to `true` and exact origins in `stardust.fetchOrigins.<plugin>`, such as `["https://example.org"]`. Redirects are returned to the plugin. Requests have a 1.5 second timeout and a 2 MiB response limit.

Local text WebSockets require `stardust.grants.<plugin>.host.webSocket` set to `true` and ports in `stardust.wsPorts.<plugin>`, such as `[6888]`. Each plugin can open up to eight loopback connections.

Run the native worker checks with a scratch profile. The lifecycle test enables all implemented grants and supplies a test user and notification sink.

```powershell
$env:STARDUST_TEST_WORKER = (Resolve-Path target/debug/stardust-worker.exe).Path
$env:EQUICORD_HOME = (New-Item -ItemType Directory "target/test-$([guid]::NewGuid())").FullName
cargo test --locked --manifest-path ../Equicord-2/Cargo.toml -p equicord-loader --no-default-features -- bridge::engine:: --include-ignored --test-threads=1
```

[GPL-3.0-or-later](LICENSE)
