# Wayfold connectors

The connectors Wayfold uses to manage people's access to apps. **[The catalog](apps/README.md)** lists every one.

Each connector is a folder in [`apps/`](apps/): a `manifest.yaml`, docs, a logo, test fixtures, and either a Rust crate built into a WebAssembly plugin or, for apps with a standard SCIM API, a `scim:` block run by the shared plugin in [`apps/scim/`](apps/scim/). The plugin host and the SDK live in [wayfoldhq/wayfold](https://github.com/wayfoldhq/wayfold).

## Working on connectors

Needs Rust with the `wasm32-unknown-unknown` target, Go, [Task](https://taskfile.dev), and a checkout of `wayfold` beside this one.

```sh
task test            # native tests against the fixtures
task check C=neon    # one connector through the plugin host
task ci              # everything CI runs
task catalog         # rewrite apps/README.md after changing a manifest
```
