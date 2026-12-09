# Troubleshooting Sentry

**401 or 403**: SCIM was turned off or the token changed. Turn SCIM on in Settings → Auth and reconnect with the new token.

**Someone removed in Sentry shows up as new when they come back**: that's expected. Sentry deletes members instead of deactivating them.

**Team names look different**: Sentry turns team names into slugs, e.g. "Backend Team" becomes `backend-team`.
