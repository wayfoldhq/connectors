# ADR 0024 spike: connector language

Neon, written once in Go (built two ways) and once in Rust. Same fixtures, same plugin host (`wayfold/host`, Extism Go SDK on wazero), same limits.

**Outcome: Rust.** Connectors are written in Rust with the SDK in `wayfold/sdk/rust`. The Go SDK and Neon in Go were removed after the spike; they are in the history (`wayfold` cd28dc2, `connectors` 1805ba6). The host, runner and CLI stay in Go.

## Results (2026-12-09)

**All three builds pass the lifecycle fixture under the plugin host, and the same 22 native tests in each language.**

| | ADR limit | Standard Go 1.27.1 | TinyGo 0.45.0 | Rust 1.100 |
|---|---|---|---|---|
| Empty call, p95 (instance, runtime start, decode) | < 10 ms | 8.8 ms | 2.8 ms | **0.37 ms** |
| Peak memory per call | < 32 MB | 8.0 MB | 2.5 MB | **2.1 MB** |
| Module size | < 10 MB | 9.7 MB | 4.1 MB | **0.30 MB** |
| WASI | | needed, faked | needed, faked | **none** |
| Compile once (cached by digest later) | | 1.8 s | 1.0 s | 56 ms |
| One page of 100 members, p50 | | 15.4 ms | 6.9 ms | 1.3 ms |
| 10,000 accounts in 100 pages, p50 | | 1.54 s | 0.69 s | 0.13 s |
| Rebuild the plugin after a change | | ~2 s | 15.6 s | 0.7 s |
| Native tests | | 0.8 s | (same code) | 1.0 s |
| Connector code, tests not counted | | 781 lines | (same code) | 671 lines |
| SDK code | | 1,189 lines | (same code) | 1,072 lines |

Measured on an Apple M3 Pro (18 GB), 20 runs, with fixture replay in the same process, so network time is zero. Not yet on the reference machine (open question in the ADR). Peak memory includes Extism's own kernel memory, about the same for every plugin.

**Escape tests** (`wayfold/host/plugin/escape_test.go`) pass. A plugin that tries each way out:

| Attempt | Result |
|---|---|
| A host outside the manifest, through `wayfold.http_request` | `permission_denied` from the host |
| Extism's own HTTP | refused by Extism (no `allowed_hosts`) |
| Read `/etc/passwd` | no file system |
| Read the environment | empty |
| Read the clock | fake: 2022-01-01 |
| Loop forever | stopped at the deadline |
| Allocate 1 GiB | stopped at the 64 MiB cap |

The escape plugin is a bare Go module (go-pdk only, no SDK), because files, environment and clock only exist with WASI. A Rust plugin built for `wasm32-unknown-unknown` has no WASI imports at all, and the host runs it with WASI off: a module that asks for WASI then fails to start (`module[wasi_snapshot_preview1] not instantiated`), so those three can't even be attempted.

## What we learned

### Both languages

- **The SDK owns the exports.** A connector implements methods and registers once (`sdk.Register` in Go, `export!` in Rust); it never touches the PDK.
- **Native tests against the same fixtures** run in about a second in either language, without building WebAssembly. Both SDKs carry their own replay with the same matching rules as the TypeScript one.
- **A fresh instance per page moves state into the cursor.** Neon's pending invitations are "invitations whose email isn't a member", which needs every member. The connector reads invitations with the first page and carries the unmatched ones in the cursor. Other connectors will meet the same thing; both SDKs have cursor helpers.
- **Not done yet:** escape attempts aren't written to the audit log; neither SDK retries 429/5xx (the host should, since it sees the response first); `wasm-opt` not tried.

### Go

- **Standard Go only just meets the limits.** Start time and module size are within 10% of the limits, before the connector has grown.
- **TinyGo 0.44 doesn't work; 0.45 does.** With 0.44 the runtime crashed while starting as a reactor (`_initialize`). 0.45 fixed it, and its more complete `reflect` is enough for protobuf and `encoding/json`. CI would have to pin TinyGo ≥ 0.45.0.
- **The same Go source builds both ways**, with no build tags.
- **The plugin's clock is fake** (2022-01-01). Anything a connector does with `time.Now()` gets that date. The host should pass the time in the call context.
- **One language with the host, runner and CLI:** a connector author already knows the code that runs it.

### Rust

- **An order of magnitude smaller and faster to start:** 0.3 MB and under half a millisecond per instance, against 4–10 MB and 3–9 ms. The instance-per-call design (0004) costs almost nothing.
- **The strictest sandbox:** no WASI at all, so there is nothing to fake or forget to fake.
- **Shorter connector code.** `let … else`, `?` and `match` on slices keep early returns short; serde does the JSON shapes. The Neon port compiled on the first try apart from one moved value in a test.
- **Fastest edit–build loop:** 0.7 s to rebuild the plugin.
- **Two languages in the project:** connectors and their SDK in Rust, the host, runner, CLI and platform in Go. The conformance suite stays in Go, but contributors run it as `wayfold connector test` without installing Go.

## Run it

```sh
task test C=neon    # native tests
task check C=neon   # build the plugin, replay the lifecycle through the host
task bench          # the Rust numbers above
```

The 10,000-member fixture is generated by `cargo run -p neon --example benchfixture`, not committed. To rerun the Go builds, check out the commits above.
