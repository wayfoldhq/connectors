# Grok connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17)

**Best tier: SCIM** on **Enterprise** (through sales). Set up at console.x.ai/organization, by org admins only.
- SSO: Okta, Azure AD, Google Workspace. It's enforced for domain emails.
- SCIM: roles (name, slug, priority) map from IdP groups at sso.x.ai, and teams, ACLs and licenses attach to roles. "Member" is the default role.
- **The SCIM endpoint and token aren't published.** We need them from a real org before this can be config-only.
- Unassigning a license returns it to the pool, and the person loses access immediately.
- **Business tier** (below Enterprise): manual or the browser-agent tier.

Sources: docs.x.ai/grok/organization, docs.x.ai/grok/management, x.ai/news/grok-business.
