# Connect Mistral

1. An organization admin opens the Mistral **Backoffice** (backoffice.mistral.ai) and creates an **Admin API key**. Regular API keys don't work.
2. In Wayfold, open **Apps → Mistral → Connect** and paste the key.

## Runner

```sh
wayfold-runner secrets set mistral
```

The runner needs outbound HTTPS to `api.mistral.ai`.
