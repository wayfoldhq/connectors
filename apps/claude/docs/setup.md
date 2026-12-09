# Connect Claude

1. The **primary owner** opens **claude.ai → Organization settings → API** and creates a key with `read:members`, `write:members`, `read:rbac_groups` and `write:rbac_groups`.
2. In Wayfold, open **Apps → Claude → Connect** and paste the key.

The key belongs to the organization, not the person who created it.

## Runner

```sh
wayfold-runner secrets set claude
```

The runner needs outbound HTTPS to `api.anthropic.com`.
