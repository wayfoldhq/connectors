# SCIM plugin, and the generic SCIM app

One plugin for every app with a standard SCIM 2.0 endpoint (RFC 7643, RFC 7644). A SCIM connector is a folder like [`sentry-scim/`](../sentry-scim/) or [`slack/`](../slack/) with a manifest whose `scim:` block describes the endpoint, plus docs, a logo and fixtures, and no code.

This folder is also a connector itself: **SCIM app** ([`manifest.yaml`](manifest.yaml)), for apps Wayfold has no connector for. Its `scim:` settings are `{key}` placeholders, so the admin gives the endpoint and the rest when connecting.

The host sends the connector's manifest with every call (`CallContext.manifest`), and this plugin reads its `scim:` block, `id`, `name` and `config` patterns from it. When connectors are published, each SCIM connector's artifact carries a copy of this plugin, so the host runs it like any other.

## What it does

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `app` (the connector's id) | `user` | Create the user, or reactivate them | Deactivate (`active=false`) or delete, per `deprovision` |
| `group` (a SCIM Group id) | `member` | Add to the group | Remove from the group |

Listing runs one SCIM page per plugin call. The grants cursor carries the users seen so far, so group members (only ids in SCIM) come back with their email.

## The `scim:` block

| Setting | Default | |
|---|---|---|
| `base_url` | | The endpoint root; `{config_key}` is filled from the connection's settings |
| `user_lookup` | `filter` | `list` for servers that can't filter: every user is read and matched by email |
| `user_filter` | `userName eq "{email}"` | `{email}` is replaced, escaped |
| `groups` | `true` | Expose SCIM Groups as `group` resources |
| `group_members_in_list` | `true` | Otherwise each group is read for its members |
| `deprovision` | `deactivate` | Or `delete` |
| `patch` | `true` | Without it, a change is a GET and a PUT of the whole resource |
| `page_size` | `100` | |
| `content_type` | `application/scim+json` | Or `application/json` |
| `require_name` | `false` | Send `name.givenName` and `name.familyName` when creating a user |

## Test

```sh
cargo test -p scim             # a fake SCIM server, and Sentry's and Slack's fixtures
task check C=sentry-scim          # through the host, with the real manifest
```

## The generic SCIM app

A `scim:` setting whose whole value is `{key}` takes that connection setting: `"{base_url}"`, `"{user_lookup}"`, `"{groups}"`. `true`, `false` and numbers become JSON ones; a setting the connection leaves out takes its default. Placeholders inside a value (`…/organizations/{organization_slug}/…`) are filled escaped, as before.

It's `status: planned`, and `task check` skips it, because the host can't run it safely yet:

1. **Allowed hosts come from the manifest**, and this one's are empty. For this connector, the host should allow the endpoint's own host (https only, taken from `base_url`, never typed separately).
2. **Egress must refuse internal addresses** (private, loopback, link-local), checked after DNS resolution. Otherwise an admin-entered endpoint reaches services inside our cloud, or inside a customer's network on their runner.
3. **Connecting reads the users first**, as a test, before Wayfold changes anything.

The logo is a placeholder.
