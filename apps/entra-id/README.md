# Microsoft Entra ID connector

For contributors. User-facing docs live in [docs/](docs/).

Uses Microsoft Graph v1.0 with app-only (client-credentials) tokens. Verified against learn.microsoft.com on 2026-10-17.

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `tenant` (the directory) | `user` | Re-enable an existing account | Disable the account + revoke sign-in sessions |
| `group` | `member` | `POST /groups/{id}/members/$ref` | `DELETE /groups/{id}/members/{user}/$ref` |

Discovery (`list_discovered_apps`) reports third-party apps from delegated consents (`oauth2PermissionGrants`), SSO assignments (`appRoleAssignedTo` on apps with a single sign-on mode), and application permissions (`appRoleAssignments`). It leaves out Microsoft's apps, the tenant's own apps and managed identities. The first page reads the directory (users, service principals, consents); each page then looks closer at up to 20 apps, with what the first page read carried in the cursor.

## Test

```sh
cargo test -p entra-id
task check C=entra-id
```

`cargo test` replays the fixtures and the inline Graph answers in `src/tests.rs`; `task check` also builds the plugin and runs the lifecycle through the real host.

Both fixtures are **synthetic** (shaped from the Graph docs). Re-record them against a test tenant with the lifecycle in `test/scenario.yaml` pointing at a test user and group (it adds a person to a group and removes them again). Redact names and emails before committing.

## Graph quirks

- **Always use `/$ref` when removing a member.** Without it, Graph deletes the member object itself.
- **Adding an existing member returns 400** ("…references already exist…"). We treat that as `no_change`.
- **Read-only groups:** dynamic (`DynamicMembership`), on-premises synced (`onPremisesSyncEnabled`), role-assignable (`isAssignableToRole`), and mail-enabled security or distribution groups. Changes to these throw `unsupported` with a hint.
- **Admins:** disabling or changing administrators needs a privileged directory role on the app. We don't ask for one. Graph answers 403, which we pass on with a hint.
- **Guests:** `revokeSignInSessions` doesn't affect guest users.
- **Eventual consistency:** a read straight after a write can lag. `verify` reads one user or one group.
- **`clientId` on oauth2PermissionGrants** is the service principal's object id, not its appId. We report the appId.
- **No timestamps for discovery** in v1.0 without P1 sign-in logs, so `first_seen`/`last_seen` are empty and `since` is ignored.
- **Throttling:** per app and tenant, 3,500–8,000 resource units per 10 s for reads and 3,000 writes per 2.5 min. The manifest throttles to 1,200 requests/min, and 429 `Retry-After` is honoured.

## Open questions (test on a real tenant)

1. Whether `DelegatedPermissionGrant.Read.All` is enough to list `oauth2PermissionGrants` (the docs list Directory.Read.All as least-privileged).
2. Whether disabling or revoking ordinary users app-only also needs a directory role on the service principal.
3. Whether Graph rejects membership writes on on-premises synced groups. We treat them as read-only either way.
