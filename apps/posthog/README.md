# PostHog connector

For contributors. User-facing docs live in [docs/](docs/).

Lists the people in a [PostHog](https://posthog.com) organization: members and pending invitations, each one's membership level, and each member's access to each project. Inviting and removing come later.

API: PostHog's REST API ([docs](https://posthog.com/docs/api), [access control](https://posthog.com/docs/settings/access-control)), checked against its OpenAPI schema (`https://us.posthog.com/api/schema/`) on 2026-12-10.

## Test

```sh
task test C=posthog
```

The tests answer from **example responses written from the schema**, not a recording. Replace them with a recording from a real organization when there is one.

## API quirks

- **Two clouds, two hosts.** `us.posthog.com` and `eu.posthog.com`; the connection's `region` picks one (`us` by default). Self-hosted isn't supported: its host isn't known ahead of time.
- **`@current` is the UI's last organization**, not the key's. The organization is named (`organization_id`), or found with `GET /api/organizations/` when the key sees only one; with several, the error lists them.
- **Levels are numbers:** 1 member, 8 admin, 15 owner.
- **Pages are `limit`/`offset`** with a `next` URL. The next offset is what was read so far, so a page shorter than the limit doesn't skip anyone.
- **The members list leaves out deactivated users** and internal bots.
- **Invitations stay listed after they expire.** `is_expired` is checked; only live ones are pending.
- **Project access is one request:** `GET /api/organizations/{id}/members/project_access/` gives every member's access to every project the key can reach (`none`, `member`, `admin`) and the rule behind it (`resolved.source`). An owner's or admin's access (`source: org_admin`) isn't a grant of its own: the manifest's `inherits` says those levels reach every project. `none` is left out.
- **Errors are `{ type, code, detail }`.** A bad key gets 401, `authentication_failed`, "Personal API key found in request Authorization header is invalid." (seen 2026-12-10; the docs say `invalid_personal_api_key`); a missing scope 403 naming the scope.
- *Unconfirmed:* the scopes `members/project_access` needs beyond `organization_member:read`, and what it returns on plans without access control (every member should then be `member` through the default). Run `wayfold --debug accounts posthog` and check its line.
- Rate limits: 480 requests a minute and 4,800 an hour per key. A page is 100 members, so an organization costs about two requests per 100 people, plus one.
