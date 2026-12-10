# Connect Dash0

1. As an admin in Dash0, create an auth token with all permissions under **Settings → Auth Tokens**.
2. Find your organization's region under **Settings → Endpoints**: the part of the API URL after `api.`, such as `eu-west-1` in `api.eu-west-1.aws.dash0.com`.
3. Add the app to `wayfold.yaml`:

   ```yaml
   apps:
     dash0:
       connector: dash0
       config: { region: eu-west-1 }
   ```

4. Store the token with `wayfold secrets set dash0`, then run `wayfold accounts dash0`.
