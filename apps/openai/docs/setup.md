# Connect OpenAI API Platform

1. An **organization owner** creates an Admin API key at **platform.openai.com → Settings → Organization → Admin keys**.
2. In Wayfold, open **Apps → OpenAI API Platform → Connect** and paste the key.

Admin keys only work for administration endpoints, not for model calls.

## Runner

```sh
wayfold-runner secrets set openai
```

The runner needs outbound HTTPS to `api.openai.com`.
