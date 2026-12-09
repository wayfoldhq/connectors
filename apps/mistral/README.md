# Mistral connector

For contributors. User-facing docs live in [docs/](docs/).

Mistral organization members and seats through the **Mistral Admin API** (`https://api.mistral.ai/v1/admin`). It's Enterprise only, and the API is in **Preview**, so fields may change. Verified against docs.mistral.ai on 2026-10-17.

| Resource | Role | Grant | Revoke |
|---|---|---|---|
| `organization` | `member`, `billing_manager`, `organization_admin` | Invite (`POST /users-invite`), or `PATCH /users/{uuid}` with `role_names` | `DELETE /users/{uuid}`, or cancel the invitation (`DELETE /users-invite/{uuid}`) |
| `product` `chat` / `mistral_code` | `user` | Add to `subscription_types` | Remove from `subscription_types` |

## Test

```sh
cargo test -p mistral
task check C=mistral
```

`cargo test` runs the unit tests and replays `test/fixtures/lifecycle.json`; `task check` builds the plugin and replays the same lifecycle through the host.

`test/fixtures/lifecycle.json` is **synthetic** (shaped from the API docs). Re-record it against a test organization before relying on it.

## API quirks

- **Auth header is unclear.** The guide says `x-api-key`; the generated reference shows `Authorization: Bearer`. We use `x-api-key`. If a live recording fails with 401, switch `auth.inject` in the manifest.
- **User objects** carry roles as `raw_role` / `raw_roles`. Requests use `role_names`.
- `GET /users` returns `members` (and also `invites`). We read invitations from `GET /users-invite`, which returns a top-level array of `{email, invite_uuid, role, roles}`.
- **Inviting an existing member isn't an error.** The answer is 200 with them in `already_members`.
- `DELETE /users/{uuid}` answers **200** with a message, not 204.
- The `email` filter's matching rules aren't documented, so we compare emails exactly ourselves.
- Invitations expire after 7 days, and the API shows no expiry field.
- Not documented: what removing a member does to their API keys and data.
