# Sentry connector

For contributors. User-facing docs live in [docs/](docs/).

Lists the people in a [Sentry](https://sentry.io) organization through Sentry's regular API, on any plan: members and pending invitations, each one's organization role, and the teams they're in with their team role. Inviting and removing come later. For SCIM (Business or Enterprise with SAML), see [`sentry-scim/`](../sentry-scim/).

API: Sentry's REST API ([docs](https://docs.sentry.io/api/)), checked against its OpenAPI schema ([getsentry/sentry-api-schema](https://github.com/getsentry/sentry-api-schema)) on 2026-12-10.

## Test

```sh
task test C=sentry
```

The tests answer from **example responses written from the schema**, not a recording. Replace them with a recording from a real organization when there is one.

## API quirks

- **Two regions, two hosts.** `us.sentry.io` and `de.sentry.io`; the connection's `region` picks one: `us` (the default) or `eu`, which Sentry calls `de` (both work).
- **Pages are in the `Link` header.** There is always a `rel="next"` link; `results="true"` says it has more, and its `cursor` is the next page's. `per_page` is at most 100.
- **The members list includes invitations** (`pending`), expired ones (`expired`), and requests to join or to be invited (`inviteStatus` other than `approved`), which aren't access. Only approved, live invitations are listed, as invited.
- **Someone without an account is named by their email**; that name is left out.
- **A team member's `teamRole` is null** when it's the lowest their organization role gives: `admin` for an admin, `contributor` otherwise.
- **Owners and managers are global**: they reach every team as team admin (the schema's role list, `isGlobal` and `minimumTeamRole`). The manifest's `inherits` says so, and their team memberships aren't grants of their own. `admin` is retired but still held by some members; it isn't global.
- **Teams are listed with `detailed=0`**, which leaves out each team's projects and their stats. A team's members are read in full, every page, in the call that lists the team: about one request per team.
- **Errors are `{ detail }`.** A missing scope gets 403.
- *Unconfirmed:* the rate limits for these endpoints (Sentry limits per token and endpoint and says so in `X-Sentry-Rate-Limit-*` headers).
