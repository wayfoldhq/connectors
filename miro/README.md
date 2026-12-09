# Miro connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17, not built yet)

**Best tier: config-only SCIM** on **Enterprise**. SAML SSO must be enabled first.
- Base URL `https://miro.com/api/v1/scim/` (no org segment). The token is generated under Company settings → Enterprise integrations.
- Users: rich filters, `count` max 1000. Only organization members are listed; guests are excluded. `active:false` deactivates; `DELETE` removes the person from the organization and gives their boards to the oldest team admin. The last admin can't be removed.
- License (`userType`: Full, Collaborate, Accelerate) can't be downgraded through SCIM. Roles go in `roles` (organization internal admin or user, plus admin roles).
- Groups are user groups, with **no PUT**. Team access comes from assigning groups to teams, outside SCIM.

**Optional code connector:** the Enterprise REST v2 APIs (OAuth, Company Admin). They list org members with `lastActivityAt`, add and remove team members and change team roles, and read audit logs.

**Lower plans:** no membership API. Changes become manual tasks.

Sources: developers.miro.com/reference/scim-introduction, developers.miro.com/reference/enterprise-get-organization-members.
