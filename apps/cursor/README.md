# Cursor connector

For contributors. User-facing docs live in [docs/](docs/).

Cursor team members through the **Cursor Admin API** (`https://api.cursor.com`). Verified against cursor.com/docs on 2026-10-17.

- **Auth:** HTTP Basic, with the admin key as the username and an empty password (`auth.inject.format: basic`). Keys are created at cursor.com/dashboard → API Keys with scope `admin:*`.
- **List:** `GET /teams/members` returns `{teamMembers: [{id, email, name, role, isRemoved}]}`. Roles include `member` and `owner` (`free-owner` is mentioned). Removed members can be listed with `isRemoved: true`, so we filter them out.
- **Remove (Enterprise only):** `POST /teams/remove-member` with exactly one of `{userId}` or `{email}`. Someone who isn't a member gets `{"error": "User is not a member of this team"}`, which we treat as no change. At least one paid member and one owner must remain.
- **No invite or change-role endpoint.** People join through SSO/SCIM or an invite link, so granting access is a manual or SSO step in Wayfold.
- **Rate limit:** about 20 requests/min per team (50/min for remove-member).
- **Later:** spend (`POST /teams/spend`), usage events and audit logs could feed Wayfold's spend view. SCIM (Enterprise, endpoint from the setup wizard) could make onboarding automatic.

## Test

```sh
cargo test -p cursor
```

There are no fixtures, so no recorded lifecycle: the tests answer from interactions written in `src/tests.rs`.
