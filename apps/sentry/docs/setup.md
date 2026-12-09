# Connect Sentry

1. In Sentry, go to **Settings → Auth** and set up SAML single sign-on if it isn't already.
2. Turn on **SCIM** on the same page. Sentry shows a SCIM token and the SCIM URL.
3. In Wayfold, open **Apps → Sentry → Connect**. Enter your organization slug (from the SCIM URL, e.g. `acme`) and paste the token.

## Runner

```sh
wayfold-runner secrets set sentry
```

The runner needs outbound HTTPS to `sentry.io`.
