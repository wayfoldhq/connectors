# Slack connector (config-only SCIM)

For contributors. User-facing docs live in [docs/](docs/).

No code: `manifest.yaml`'s `scim` block drives the shared SCIM 2.0 plugin ([`scim/`](../scim/)). The host sends this manifest with every call. Verified against docs.slack.dev on 2026-10-17.

## Test

```sh
task check C=slack    # the SCIM plugin through the host, replaying test/fixtures/lifecycle.json
cargo test -p scim    # the plugin's own tests, including this fixture
```

`test/fixtures/lifecycle.json` is **synthetic**. Recording against a test workspace isn't in the Rust tooling yet.

## Slack SCIM quirks

- **Plan:** Business+ or Enterprise. Otherwise the error is `plus_teams_only`.
- **The v2 API is marked "work in progress"** by Slack.
- **No filtering in v2**, so users are found by listing them (`user_lookup: list`).
- **The token acts as its installer.** An Admin's token can't change Owners. Owner/Admin rights can't be set via SCIM. The Primary Owner can't be deactivated (`cannot_disable_primary_owner`).
- **Users are never deleted.** `DELETE` and `active:false` both deactivate, and `active:true` reactivates. A deactivated user's email stays taken.
- **`userName` is a handle** of at most 21 characters (an email gets converted). We match people by email, never by `userName`.
- **Groups are user groups** (`S…` ids). The list may not include members, so each group is fetched (`group_members_in_list: false`). Auto-generated groups like "Team Admins" can't be changed.
- **Concurrent writes** to the same user or group return 429 (`resource_locked`). We retry with `Retry-After`.
- Single-channel guests can't be provisioned via SCIM.
