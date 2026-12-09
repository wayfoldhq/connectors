# OpenAI API Platform connector

For contributors. User-facing docs live in [docs/](docs/).

Members and project access in an **OpenAI API organization** through the Admin API (`https://api.openai.com/v1/organization`). Field names come from OpenAI's OpenAPI spec (github.com/openai/openai-openapi), read 2026-10-17.

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `organization` | `owner`, `reader` | `POST /invites`, or `POST /users/{id}` `{role}` | `DELETE /users/{id}`, or `DELETE /invites/{id}` (pending only) |
| `project` | `owner`, `member` | `POST /projects/{id}/users` `{user_id, role}` (org members only) | `DELETE /projects/{id}/users/{user_id}` |

- Pagination: `limit` + `after`, with `has_more` / `last_id`. Users can be filtered with `emails[]`.
- Invites have a `status` (pending, accepted, expired); only pending ones are shown as pending access.
- Not documented: whether removing someone revokes their personal project API keys, and whether the last owner is protected.
- Later: `GET /organization/costs` and `/organization/usage/*` (with `group_by=user_id`) for Wayfold's spend view; RBAC groups and custom roles.

## Test

```sh
cargo test -p openai
task check C=openai
```

`cargo test` runs the Rust tests in `src/tests.rs` natively; `task check` also builds the WebAssembly plugin and runs the lifecycle through the host.

`test/fixtures/lifecycle.json` is **synthetic**. It was recorded from the TypeScript connector, which made the same requests in the same order; re-record against a test organization before relying on it.
