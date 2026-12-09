<div align="center">
  <a href="https://wayfold.dev">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/assets/wayfold-logo-white.svg">
      <img src=".github/assets/wayfold-logo.svg" alt="Wayfold" height="48">
    </picture>
  </a>
  <h1>Connectors</h1>
  <p><strong>Every app Wayfold manages access in, each one a small sandboxed plugin.</strong></p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/wayfoldhq/connectors?color=1667FD" alt="License"></a>
    <img src="https://img.shields.io/badge/plugins-Rust%20%E2%86%92%20WebAssembly-1667FD" alt="Rust to WebAssembly">
  </p>

  <p>
    <a href="https://wayfold.dev"><strong>Website</strong></a> ·
    <a href="apps/README.md"><strong>Catalog</strong></a> ·
    <a href="https://github.com/wayfoldhq/wayfold/blob/main/sdk/rust/README.md"><strong>Write a connector</strong></a> ·
    <a href="https://github.com/wayfoldhq/wayfold"><strong>Plugin host and SDK</strong></a>
  </p>
</div>

<br>

[Wayfold](https://wayfold.dev) handles onboarding, offboarding and access for engineering teams. A connector is how it reaches one app: it lists who has an account and what access they hold, grants and revokes that access, and checks that a change really happened.

This repository has every connector, in [`apps/`](apps/). **[The catalog](apps/README.md)** lists them with what each one does.

## Why plugins?

- **Sandboxed.** Each connector is Rust compiled to WebAssembly, with no WASI: no files, no clock, no network of its own. Its only way out is the host, which sends a request only to the hosts its manifest names, and only over https.
- **No credentials inside.** A connector never sees a secret. The host strips any credential a connector tries to send; the real one is added outside the plugin.
- **A fresh start every call.** Each call runs in a new instance, so nothing leaks from one call, or one workspace, to the next. Lists come back a page at a time, with everything needed for the next page in the cursor.
- **Small and fast.** Neon, measured on the plugin host: **0.37 ms** to start a call (p95), **2.1 MB** peak memory, a **0.30 MB** module.
- **Tested against real traffic.** Each connector replays recorded API traffic: in its own tests, and through the real plugin host for the whole lifecycle — list, grant, verify, revoke, verify.

## Two kinds of connector

**Code.** A Rust crate using the [Wayfold SDK](https://github.com/wayfoldhq/wayfold/tree/main/sdk/rust):

```rust
impl Connector for Neon {
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> { … }
    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> { … }
    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> { … }
}

wayfold_connector::export!(Neon);
```

**Configuration.** An app with a standard SCIM 2.0 API needs no code: a `scim:` block in its manifest drives the shared plugin in [`apps/scim/`](apps/scim/).

```yaml
scim:
  base_url: https://api.slack.com/scim/v2
  user_lookup: list            # Slack can't filter users
  deprovision: deactivate
```

## What a connector looks like

```
apps/neon/
  manifest.yaml        # id, version, hosts, auth, capabilities: what Wayfold shows and enforces
  Cargo.toml  src/     # the plugin (none for SCIM connectors)
  test/fixtures/       # recorded API traffic
  test/scenario.yaml   # the lifecycle the host replays
  docs/  logo.svg  README.md  CHANGELOG.md
```

## Working on connectors

Needs Rust with the `wasm32-unknown-unknown` target, Go, [Task](https://taskfile.dev), and a checkout of [`wayfold`](https://github.com/wayfoldhq/wayfold) beside this one.

```bash
task test            # every connector's tests, against its fixtures
task check C=neon    # one connector through the plugin host
task ci              # everything CI runs
task catalog         # rewrite the catalog after changing a manifest
```

## Versions

Each connector has its own version, in its manifest:

```yaml
id: neon
version: 0.1.0
contract: 1          # the plugin contract it's built for
```

A change to a connector raises its version and adds a `## <version>` entry to its `CHANGELOG.md`. `task version:check` (part of `task ci`) fails if a connector changed since its latest tag, `<id>/v<version>`, without a new version. A change to the shared SCIM plugin counts as a change to every SCIM connector. Planned connectors are `0.0.0`, never released.

- **Major:** something the admin must act on: a new resource kind, a changed `config` key, new permissions in `auth.modes`, a new `contract`.
- **Minor:** new capabilities, roles or discovery.
- **Patch:** fixes and docs.

Releases will tag each new version on merge to `main` and publish that connector, signed. That workflow isn't built yet.

## License

[Apache License 2.0](LICENSE). App names and logos belong to their owners: see [TRADEMARKS.md](TRADEMARKS.md).
