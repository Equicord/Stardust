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

## Security model

Stardust bounds what a plugin can consume and blocks direct access to the host. It does not validate data on the host's behalf. Integrators must follow the rules below.

### The prelude is not a security boundary

After the built-ins and the supplied prelude are loaded, the engine freezes the bootstrap objects and prototypes and makes the existing global bindings read-only. Plugin code still runs in the same global scope as the prelude, can shadow names locally, and can call every granted host function directly. A check written in prelude JavaScript can therefore be skipped. Every host function must validate its arguments in Rust: types, ranges, permissions and the identity of the calling plugin. Heap objects reach callbacks only as `Value::Opaque`, which carries no identity and cannot be passed back into the VM. Use `register_json` when a callback needs structured data.

### Host callbacks must not block

A Rust callback cannot be cancelled. The VM deadline is checked before and after a callback, not during it. Each worker runs granted calls one at a time on a single callback thread, and both sides of the IPC wait at most two seconds. A blocked callback still holds that thread until it returns. Callbacks must return quickly, must not take locks that the caller of `Loader`/`Worker` may hold, and must tolerate outliving their worker: shutdown kills the process without joining the pipe threads. Loader deadlines (`after_with_timeout`, `stop_all`) also cannot preempt a running callback.

### URLs from plugins

`URL` follows the WHATWG URL Standard. It accepts any scheme (`file:`, `javascript:`, `data:`, ...) and normalizes non-canonical IPv4 forms (`http://0x7f.1/` and `http://2130706433/` both mean `127.0.0.1`). Never validate a URL string from a plugin with string matching. The host must:

1. reparse the value with a WHATWG parser (for example the `url` crate) and use only the parsed result;
2. allow-list schemes (usually only `https:`) and hosts;
3. check the resolved IP at connect time against private, loopback and link-local ranges, so that DNS rebinding cannot bypass the check;
4. re-apply these checks to every redirect hop.

As the specification requires, assigning an invalid value to `protocol`, `host`, `hostname`, `port`, `username` or `password` leaves the URL unchanged without throwing. Only `href` throws. Read the property back, or build a new `URL(...)` and catch the error, to find out whether an assignment took effect. `username` and `password` are readable but not enumerable, and `JSON.stringify(url)` returns `href`, credentials included.

### File names and dialogs

`host.saveFile` and `host.saveBytes` reject path separators and their Unicode lookalikes (U+2215, U+2044, U+FF0F, U+FF3C), `..`, alternate data streams, control and format characters (Cc, Cf, Zl, Zp, which covers the U+202E right-to-left override and zero-width characters), names that start with `.` or a space, and reserved device names including `COM0`-`COM9` and `LPT0`-`LPT9`. The engine accepts any extension. The host must:

- allow-list extensions per permission (refuse `.exe`, `.lnk`, `.hta`, `.scr`, ... unless explicitly needed), and show the final name in a native dialog rather than writing silently;
- rate-limit dialogs per plugin. Request ids are unique for the lifetime of a sandbox, but the plugin still decides how often it asks;
- treat the `extensions` list of `pickFiles` as authoritative. An empty filter is rejected in the engine and must never be read as "all files".

### Resource limits and OS containment

Each plugin has a heap budget, an instruction budget per call that all hooks of one dispatch share, a deadline, a rolling timer CPU budget, a 4 ms minimum for deeply nested timeouts, and a cap of 128 host calls per second (the worker is closed on the 129th). Sources nested deeper than 256 levels are rejected before parsing, and parsing runs on a 64 MiB stack. Worker-to-host frames are capped at 1 MiB and 32,768 JSON nodes.

The worker process is not an OS sandbox. It starts with an empty environment in a fresh empty working directory (0700 on Unix), which is removed when the worker is dropped.

| Platform | Containment |
|---|---|
| Linux and other Unix | `setrlimit`: address space 256 MiB, CPU 3600 s over the process lifetime, NPROC 1, NOFILE 32, core dumps 0. No landlock or seccomp. |
| macOS | The same rlimits, except that Darwin rejects a 256 MiB address space: the limit is raised in powers of two up to 1 TiB, so it is not a real memory cap. No Seatbelt profile. |
| Windows | Job object: 256 MiB memory, 1 process, 3600 s user CPU time. No AppContainer or restricted token. |

On every platform the worker keeps the user's filesystem and network rights. NPROC depends on the OS and user and does not confine a process tree. The engine does no file or network I/O itself, so this only matters if a VM or dependency bug gives a plugin code execution. Run untrusted plugins under an external sandbox.

### Known gaps

- Compiled regexes (up to about 1 MiB each, transient) and the parser arena are allocated outside the heap budget. Compile time is charged as fuel.
- Worker and host must be upgraded together: the IPC frames now carry request ids and are not compatible with earlier builds.

[GPL-3.0-or-later](LICENSE)
