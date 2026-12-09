# ChatGPT connector

For contributors. User-facing docs live in [docs/](docs/).

Workspace members and groups in **ChatGPT Enterprise / Edu** through the ChatGPT Admin API (`https://api.chatgpt.com/v1/manage/workspaces/{workspace_id}`). Field names come from the API spec v2.5.39 (2026-10-15). **ChatGPT Business has no Admin API.**

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `workspace` | `member`, `admin`, `owner`, `analytics_viewer` | `POST /invites`, or `POST /users/{id}` `{role}` | `DELETE /users/{id}`, or `DELETE /invites/{id}` |
| `group` | `member` | `POST /groups/{id}/users` `{user_id}` | `DELETE /groups/{id}/users/{user_id}` |

- **Admin keys** (`sk-admin-…`) are workspace-scoped with scopes, created in the Admin Console → Credentials. There's one key per workspace.
- **SCIM-managed** members, invites and groups answer 409 `scim_managed_resource`. We say "change it in your identity provider".
- `GET /users?email=` is an exact match and can't be combined with `after`. Users list max is 1000; groups use `cursor`.
- Removing someone only removes their membership; their OpenAI account and workspace data stay. Projects and GPTs move to an owner.
- **Codex tokens** are suspended, not revoked, when Codex access ends. Revoke them at chatgpt.com/admin/access-tokens.
- Rate limit: 100/min per endpoint per workspace.
- Later: `seat_type` (chatgpt or codex), per-user usage analytics, and usage limits.

## Test

```sh
cargo test -p chatgpt
task check C=chatgpt
```

`cargo test` runs the Rust tests in `src/tests.rs` natively; `task check` also builds the WebAssembly plugin and runs the lifecycle through the host.

`test/fixtures/lifecycle.json` is **synthetic**. It was recorded from the TypeScript connector, which made the same requests in the same order; re-record against a test workspace before relying on it.
