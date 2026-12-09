# Perplexity connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17)

**Best tier: SCIM** on Enterprise Pro/Max with **50+ seats or at least one Enterprise Max user**, plus verified domains. Setup is under Settings → My Organization (IdPs: Okta, Entra ID, Google Workspace, "Custom SCIM").
- **The SCIM base URL and token are not published.** We need one from a real org before this can be a config-only connector.
- Exactly two IdP groups map to **Admin** and **Member**; no other groups. SCIM-managed users can't be edited in Perplexity's UI.
- What deprovisioning does isn't documented.
- **No admin REST API** for Enterprise seats was found.
- Below the SCIM threshold, member changes need the browser-agent tier or a manual task.
- The **API Portal** (console.perplexity.ai) invites Admin or Member through the UI only.

Source: intercom.help/perplexity-ai/en/articles/11652604-scim-based-user-account-management, docs.perplexity.ai/getting-started/api-groups. No official brand page found; the color is unverified.
