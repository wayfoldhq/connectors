# Claude Console connector

For contributors. User-facing docs live in [docs/](docs/).

Members and workspaces in a **Claude Console (Anthropic API) organization** through the Admin API (`https://api.anthropic.com/v1/organizations`, header `anthropic-version: 2023-06-01`). Read from platform.claude.com on 2026-10-17.

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `organization` | `user`, `developer`, `billing`, `claude_code_user` | `POST /invites`, or `POST /users/{id}` `{role}` | `DELETE /users/{id}`, or `DELETE /invites/{id}` |
| `workspace` | `workspace_user`, `workspace_restricted_developer`, `workspace_developer`, `workspace_admin` | `POST /workspaces/{id}/members` `{user_id, workspace_role}` | `DELETE /workspaces/{id}/members/{user_id}` |

- **Admins can't be removed or given roles through the API.** That answers 400; we hint at the Console.
- Org admins are automatically workspace admins, and billing members are workspace billing. They can't be removed from workspaces while they hold those roles.
- **Removing someone:** their personal keys and Claude Code keys stop working; workspace keys keep working.
- **Access levels:** org `developer > claude_code_user > user`; workspace `workspace_admin > workspace_developer > workspace_restricted_developer > workspace_user`. `billing` and `workspace_billing` are a separate axis (billing, but no keys or Claude Code), so they're off the ladder. Owners and admins exist but can't be set through the API.
- **No `who_am_i`:** the Admin API can't tell which user an `sk-ant-admin01` key belongs to (`GET /v1/organizations/me` returns only the organization), and Anthropic doesn't document whether a Console admin key survives its creator's removal. Prefer a key from an admin account that won't be offboarded.
- Invites expire after 21 days. Pagination: `limit` + `after_id`.
- Later: `usage_report/messages` and `cost_report` for spend.

## Test

```sh
cargo test -p claude-console    # the ported tests and every fixture
task check C=claude-console     # the plugin through the host, replaying test/fixtures/lifecycle.json
```

`test/fixtures/lifecycle.json` is **synthetic**. Recording against a test organization isn't in the Rust tooling yet.
