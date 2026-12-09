# GitHub connector

Organization membership, teams and repository collaborators, through a GitHub App (`auth: app_install`). The platform mints a one-hour installation token per call from the App's private key; the connector never sees it.

- API: REST 2022-11-28, plus GraphQL for single sign-on and verified-domain emails (optional: without the permission, the connector works by username only).
- Paging: `page`/`per_page` (the SDK's client returns bodies only, not `Link` headers). Each page of a listing runs in its own plugin call; the cursor carries the vouched emails and where the listing is.
- Accounts: `externalId` is the user id, `handle` the login. Email invitations are `invitation:<id>` until accepted.
- Tests: synthetic fixtures shaped from the docs. Re-record against a test organization.

## Copilot seats (researched 2026-10-17)

GitHub Copilot access belongs in this connector, as a separate resource (e.g. `copilot_seat`).
- **Plan:** Copilot Business or Enterprise. Org owners only; the endpoints are in public preview.
- **Auth:** token scope `manage_billing:copilot` (or `admin:org` / `read:org`), and `X-GitHub-Api-Version`.
- **List:** `GET /orgs/{org}/copilot/billing/seats` returns `seats[]` with `assignee`, `assigning_team`, `last_activity_at` and `pending_cancellation_date`.
- **Add:** `POST /orgs/{org}/copilot/billing/selected_users` with `{selected_usernames}`.
- **Remove:** `DELETE` on the same path. The seat goes to pending cancellation and access ends at the end of the billing cycle. Returns 422 if the seat came through a team.

Source: docs.github.com/en/rest/copilot/copilot-user-management.
