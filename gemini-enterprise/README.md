# Gemini Enterprise connector (planned)

Listed in the catalog; not built yet.

## Access (researched 2026-10-17)

**Best tier: code** on the Discovery Engine API (Google OAuth, Gemini Enterprise Admin role).
- Assign: `POST https://{us|eu|global}-discoveryengine.googleapis.com/v1/projects/{PROJECT_ID}/locations/{LOCATION}/userStores/default_user_store:batchUpdateUserLicenses` with `inlineSource.userLicenses[]{userPrincipal, licenseConfig}`, `inlineSource.updateMask` and `deleteUnassignedUserLicenses`.
- Unassign: the same call with only `userPrincipal`. The person loses access immediately.
- List: `GET .../userStores/default_user_store/userLicenses`.
- The host is regional (`us-`, `eu-`, `global-`), so the manifest needs per-location hosts or a config-driven region.

**Related:**
- The **Gemini app** in Workspace is switched on per OU or group in the Admin console; it belongs in the Google Workspace connector.
- The **Gemini API / AI Studio** is controlled by Cloud project IAM; that's a Cloud IAM connector.

Source: docs.cloud.google.com/gemini/enterprise/docs/licenses.
