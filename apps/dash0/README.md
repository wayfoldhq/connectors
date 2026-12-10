# Dash0 connector

For contributors. User-facing docs live in [docs/](docs/).

Lists the people in a [Dash0](https://www.dash0.com) organization: members and pending invitations, each one's role, and the teams they're in. Inviting and removing come later.

API: Dash0's REST API ([reference](https://www.dash0.com/docs/api-reference)), checked against its OpenAPI schema (`https://www.dash0.com/docs/api-reference/openapi.json`) on 2026-12-10.

## Test

```sh
task test C=dash0
```

The tests answer from **example responses written from the schema**, not a recording. Replace them with a recording from a real organization when there is one.

## API quirks

- **One host per region.** `api.<region>.aws.dash0.com`, or `api.europe-west4.gcp.dash0.com`; the connection's `region` picks it. There's no default: a wrong region only answers 401.
- **Lists aren't paged.** `GET /api/members`, `/api/members/invitations` and `/api/teams` each return a plain array, whole.
- **Shaped like Kubernetes objects.** A member's id and role are labels (`dash0.com/id`, `dash0.com/role`); their email and name are in `spec.display`. Roles are lowercased.
- **Invitations are their own list**, admin-only. An invitee isn't in `/api/members` until they accept. An invitation may have `dash0.com/expires-at`, but a plugin has no clock, so an expired one still shows as invited.
- **The teams list has only five members of each team.** `GET /api/teams/{id}` has all of them: one request per team, 25 teams a call.
- **Teams have no roles**: a team membership is `member`.
- **Errors are `{ error: { code, type, message } }`.**
- *Not covered:* dataset access (read, edit, maintain), granted per dataset to members, teams and roles; admins maintain every dataset.
- *Unconfirmed:* which token permissions the members and teams endpoints need. The docs describe admin roles, not token permissions, so the setup asks for an admin's token with all permissions.
