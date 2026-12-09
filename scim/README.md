# SCIM plugin

One plugin for every app with a standard SCIM 2.0 endpoint (RFC 7643, RFC 7644). It isn't a connector itself: it has no manifest. A SCIM connector is a folder like [`sentry/`](../sentry/) or [`slack/`](../slack/) with a manifest whose `scim:` block describes the endpoint, plus docs, a logo and fixtures, and no code.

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
task check C=sentry            # through the host, with the real manifest
```
