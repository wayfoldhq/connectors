# Sentry connector, SCIM (config-only)

For contributors. User-facing docs live in [docs/](docs/).

For organizations on Business or Enterprise with SAML, where people are managed through the identity provider. For listing members and roles on any plan, use [`sentry/`](../sentry/), Sentry's regular API.

No code: `manifest.yaml`'s `scim` block drives the shared SCIM 2.0 plugin ([`scim/`](../scim/)). The host sends this manifest with every call. Verified against docs.sentry.io on 2026-10-17.

## Test

```sh
task check C=sentry-scim   # the SCIM plugin through the host, replaying test/fixtures/lifecycle.json
cargo test -p scim    # the plugin's own tests, including this fixture
```

`test/fixtures/lifecycle.json` is **synthetic**. Recording against a test workspace isn't in the Rust tooling yet.

## Sentry SCIM quirks

- **Plan:** Business or Enterprise (not Trial), with SAML SSO enabled first.
- **Base URL** includes the organization slug. Only `/scim/v2` exists. EU-hosted organizations may use a different host (unconfirmed); `hosts` only allows `sentry.io`.
- **Removing is permanent.** `DELETE` and `active:false` both remove the member; there is no deactivated state. We use `deprovision: delete`, and granting again re-creates the member.
- **No PUT**, and user PATCH only supports `active:false`. Team PATCH supports add/remove/replace members.
- **userName is the email.** Names come back as `"N/A"`.
- **Groups are teams.** They're created with no members, and team names get slugified.
- **Roles:** `sentryOrgRole` (`billing`, `member`, `manager`; `admin` is no longer assignable on Business/Enterprise) isn't set yet. New members get the organization's default role.
- **Page size max 100.** The filter supports `eq` only.
