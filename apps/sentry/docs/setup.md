# Connect Sentry

1. In Sentry, create an auth token with the scopes `member:read`, `team:read` and `org:read`: under **User settings → Personal Tokens**, or as an internal integration (**Settings → Developer Settings → Custom Integrations**) for a token that isn't tied to a person.
2. Add the app to `wayfold.yaml` with your organization slug, the part after `sentry.io/organizations/` in your Sentry URL. For an organization stored in the EU, add `region: de`.

   ```yaml
   apps:
     sentry:
       connector: sentry
       config: { organization_slug: acme }
   ```

3. Store the token with `wayfold secrets set sentry`, then run `wayfold accounts sentry`.
