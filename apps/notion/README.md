# Notion connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17, not built yet)

**Best tier: config-only SCIM** on **Enterprise**.
- Base URL `https://api.notion.com/scim/v2/` (the token identifies the workspace).
- **The token is tied to the org owner who created it.** If that owner leaves or changes role, the token is revoked. Recommend a dedicated service owner account.
- Users: list/filter by email, `count` max 100. `POST` with an existing email adds that account to the workspace. `DELETE` and `active:false` both remove the person from the workspace and end their sessions; the Notion account itself remains.
- Roles via the `urn:ietf:params:scim:schemas:extension:notion:2.0:User` `role`: owner, membership_admin, member, restricted_member.
- Groups: probably permission groups (inferred, unconfirmed). Guests can't be managed by SCIM.

**Optional code connector:** the Enterprise **Admin API** (`https://api.notion.com/admin`, org bot token with scopes). It lists users with their membership type, manages permission-group members (not SCIM-owned ones), revokes sessions and personal access tokens, and has user-activity reports. It has no endpoint to invite or remove workspace members.

**Lower plans:** the public API's `GET /v1/users` is read-only and excludes guests. Invites and removals become manual tasks.

Sources: notion.com/help/provision-users-and-groups-with-scim, developers.notion.com/reference/admin/intro.
