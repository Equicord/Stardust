# Stardust

Experimental JavaScript engine for sandboxed plugins. Oxc parses JavaScript. Stardust compiles it to bytecode and runs it in a Rust VM.

Each plugin has its own heap, instruction budget and deadline. The loader example runs each plugin in a separate worker process. File access requires explicit host permissions. JavaScript support is partial. Do not use this build for untrusted plugins.

```sh
cargo test
cargo build --bin stardust-worker
```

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

The loader expects `stardust-worker.exe` in the Equicord home directory. Built-in plugins get private JSON storage, style registration, logging and soundpack names. Store queries require per-plugin grants under `stardust.grants.<plugin>.<method>`. The native UI bridge is incomplete.

[GPL-3.0-or-later](LICENSE)
