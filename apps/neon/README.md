# Neon connector

For contributors. User-facing docs live in [docs/](docs/).

Manages **organization membership** in [Neon](https://neon.com): list members and pending invitations, invite, change role, remove. **Project access**: list per-project roles and who each project is shared with; share and unshare. Postgres roles are not covered.

API reference: `https://neon.com/api_spec/release/v2.json` (base URL `https://console.neon.tech/api/v2`). Verified against the spec on 2026-10-17.

## Test

```sh
bun test connectors/neon
```

`test/fixtures/lifecycle.json` is **synthetic** (shaped from the OpenAPI spec). Re-record it against a test organization before relying on it:

```sh
WAYFOLD_RECORD=1 \
WAYFOLD_RECORD_TOKEN=<personal API key of a test-org admin> \
WAYFOLD_RECORD_CONFIG='{"org_id":"org-…"}' \
bun test connectors/neon -t lifecycle
```

Recording makes real changes: the lifecycle test changes the role of `ola@example.com` and then removes them. Edit the `intent` in `test/neon.test.ts` to point at a throwaway member of your test org, and redact real emails before committing.

## API quirks

- **Paths use the membership id** (`member.id`), not `user_id`.
- **Email only.** Members have no name. `GET /members/{id}` returns no email, so we always go through the list.
- **Invitations have no status.** The spec says the list may include accepted invitations; we treat an invitation as pending when its email is not a member. *Unconfirmed:* whether accepted invitations stay listed after the member is removed. If they do, a removed member will show as "invited". Check this with a live recording.
- **No way to cancel an invitation** through the API. `revoke` on a pending invitation throws `unsupported` with a hint, and the engine turns it into a manual task.
- **Organization API keys can't invite or remove.** Only a personal API key of an org admin can. Reads and role changes work with either.
- **Roles:** `admin`, `editor`, `viewer`, `collaborator`; legacy orgs use `member` (alias for `editor`). Which ones an org accepts depends on its permission model.
- The last admin cannot be removed or downgraded. Neon returns an error that we surface as-is.
- **No expiring access.** Neon has no native expiry for org membership; Wayfold's engine handles expiry.
- **Rate limit:** 700 requests/min per account; the manifest throttles to 600.
- OAuth exists (`oauth2.neon.tech`), but only for Neon's commercial partners, so customers connect with an API key.
- **Two kinds of project access.** Per-project roles (`GET /projects/{id}/members`): only `grant_source: explicit` is a grant; `org_role_default` and `org_admin_override` come with the organization role, which the manifest's `inherits` describes (admin, editor/member and viewer reach every project; collaborator doesn't). And the older project sharing (`GET /projects/{id}/permissions`, being deprecated), for people outside the organization.
- **Per-project roles need a personal API key.** To an organization API key Neon answers 404, "Project permissions can only be managed by user-backed requests" (seen 2026-12-10); the connector then warns once and skips the rest of the projects' roles. A 404 without that message means the organization has no per-project roles.
- **Listing project access reads every project.** `GET /projects?org_id=…` pages by cursor (a page shorter than the limit is the last), then two requests per project (one with an organization key). 25 projects per call, so at most 51 requests a call.
- **A project can be shared with anyone's email**, not only members. Such a person has no organization account; the share is their only grant.
