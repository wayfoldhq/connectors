# Linear connector

For contributors. User-facing docs live in [docs/](docs/).

Lists the people in a [Linear](https://linear.app) workspace: members and pending invitations, each member's workspace role, and the teams they're in. Inviting and removing come later.

API: Linear's GraphQL API, `POST https://api.linear.app/graphql` ([docs](https://linear.app/developers/graphql), schema in `packages/sdk/src/schema.graphql` of [linear/linear](https://github.com/linear/linear)). Checked against the schema on 2026-12-10.

## Test

```sh
task test C=linear
```

The tests answer from **example responses written from the schema**, not a recording. Replace them with a recording from a real workspace when there is one.

## API quirks

- **A personal API key goes in `Authorization` as is**, without `Bearer` (an OAuth token would need it). The manifest's `inject` says so.
- **Errors can come with HTTP 200.** Every answer's `errors` is checked; `extensions.code` says what kind (`RATELIMITED`, `AUTHENTICATION_ERROR`, `FORBIDDEN`…). A bad key gets HTTP 401 with code `AUTHENTICATION_ERROR` (seen 2026-12-10).
- **A user has no role field.** `owner`, `admin`, `guest` and `app` are booleans; an owner is also an admin. Invitations do have a role (`owner`, `admin`, `user`, `guest`, `app`); `user` is shown as `member`.
- **`users` leaves out deactivated users** unless `includeDisabled: true`; they're listed as suspended.
- **`organizationInvites` includes accepted invitations.** Only those without `acceptedAt` are listed. An expired invitation can't be told apart (a plugin has no clock), so it shows as invited until someone revokes it.
- **Team memberships are their own list** (`teamMemberships`), read after the users and invitations for grants. A team membership's `owner` is team ownership, not workspace ownership.
- **Projects aren't access.** A project lives in a team; its members are the people working on it, not a permission. Teams (private ones especially) are what gate access.
- *Unconfirmed:* whether a key of a plain member can list invitations. If Linear refuses, the call fails with permission denied.
- Rate limits: 2,500 requests an hour per user for API keys. A page is 250 users, so a workspace costs about three requests per 250 people.
