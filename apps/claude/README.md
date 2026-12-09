# Claude connector

For contributors. User-facing docs live in [docs/](docs/).

Members and groups in **Claude Enterprise** (claude.ai organizations) through the Admin API (`https://api.anthropic.com/v1/organizations`, header `anthropic-version: 2023-06-01`). Read from platform.claude.com on 2026-10-17. **Claude Team has no API**; there, membership changes are manual.

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `organization` | `user`, `managed` | `POST /invites`, or `POST /users/{id}` `{role}` | `DELETE /users/{id}`, or `DELETE /invites/{id}` |
| `group` (RBAC group) | `member` | `POST /rbac_groups/{id}/members` `{user_id}` | `DELETE /rbac_groups/{id}/members/{user_id}` |

- **Roles** reported: `primary_owner`, `owner`, `membership_admin`, `user`, `managed`. `managed` is the claude.ai "Custom" role, whose access comes entirely from the custom roles on the person's groups, so it isn't ranked against `user`.
- **Seats:** an invitation takes a seat from the lowest tier with one free, and a pending invite holds it until accepted, revoked or expired (21 days). Removing a member returns the seat to the pool immediately, but the plan's seat count only drops at renewal.
- **`who_am_i`:** Enterprise API keys belong to the organization and keep working when their creator leaves, so a connection never depends on one person.
- **Keys** are created by the primary owner in claude.ai → Organization settings → API, with fixed scopes (`read/write:members`, `read/write:rbac_groups`). They belong to the organization and keep working when their creator leaves.
- `owner`, `membership_admin` and `primary_owner` can't be changed through the API. When the IdP manages membership (SCIM/JIT), invites, removals and role changes answer **400**. We explain this in the hint.
- Removing someone returns their seat to the pool. Invites fail with 400 if no seat is free.
- RBAC groups page with `page` / `next_page`; users and invites use `after_id`.
- **IdP-synced groups** (`source_type: "scim"`) are read-only. We refuse changes to them up front, with a hint, instead of waiting for the API's 400. Users carry no such marker; for them the 400 is the only signal.
- Tests: `lifecycle` (group add/remove), `sync` (users over two pages, a stale invite ignored, group members over two pages), and `onboard` → `accepted` → `offboard`.

## Test

```sh
cargo test -p claude    # the ported tests and every fixture
task check C=claude     # the plugin through the host, replaying test/fixtures/lifecycle.json
```

`test/fixtures/lifecycle.json` is **synthetic**. Recording against a test organization isn't in the Rust tooling yet.
