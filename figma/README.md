# Figma connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17, not built yet)

**Best tier: config-only SCIM** on **Organization or Enterprise**. SAML SSO must be set up first.
- Base URL `https://www.figma.com/scim/v2/{tenantId}`, with the tenant ID from Admin settings → SAML SSO. The token is shown once.
- Users: filter `userName eq` only; `count` up to 3000 (the ServiceProviderConfig says 200). `POST` binds an existing Figma account with the same email. `active:false` removes the person from the org and is reversible; `DELETE` permanently deletes the user.
- Seat type (`roles`: Full, Dev, Collab, View) and `figmaAdmin` are **Enterprise only**. On Organization, seat changes are manual.
- Groups link by exact `displayName` to Figma workspaces or billing groups.
- Quirks: group responses use `external_id`, some booleans are strings ("true").

**The REST API has no member endpoints at all.** The only org scopes are for activity logs (Enterprise) and discovery.

**Starter and Professional: no API.** Adding and removing team members is only possible in the UI, which makes Figma Professional the first real target for the **browser-agent** tier.

Sources: help.figma.com/hc/en-us/articles/360048514653, developers.figma.com/docs/rest-api/scim, developers.figma.com/docs/rest-api/scopes.
