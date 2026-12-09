# xAI API connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17)

**Members: UI only.** The console's Users page invites and removes people by email (roles Admin and Member). A verified domain allows auto-join. No member API is on docs.x.ai; endpoints seen on third-party mirrors are unconfirmed.

**Important for offboarding: a removed person's API keys stay with the team.** A connector must also disable or delete their keys. The **Management API** can do that:
- Base URL `https://management-api.x.ai`, with `Authorization: Bearer <management key>` (Settings → Management Keys, Read + Write).
- `GET /auth/teams/{teamId}/api-keys` returns keys with `userId`. `PUT /auth/api-keys/{id}` with a `fieldMask` disables a key; `DELETE /auth/api-keys/{id}` deletes it permanently.
- Billing is under `/v1/billing/teams/{team_id}` (`POST /usage`, invoices, spending limits), in USD cents.

Plan: a code connector that lists members via keys' `userId`, disables keys on revoke, and leaves member removal as a manual (or browser) step. Sources: docs.x.ai/developers/rest-api-reference/management, docs.x.ai/developers/faq/team-management.
