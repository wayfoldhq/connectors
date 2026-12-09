# Connect Claude Console

1. An organization **admin** creates an **Admin API key** at **platform.claude.com → Settings → Admin keys** (`sk-ant-admin01-…`).
2. In Wayfold, open **Apps → Claude Console → Connect** and paste the key.

## Runner

```sh
wayfold-runner secrets set claude-console
```

The runner needs outbound HTTPS to `api.anthropic.com`.
