# Connect Cursor

1. A team admin opens **cursor.com/dashboard → API Keys** and creates a new key with **admin** access. Copy it right away; it isn't shown again.
2. In Wayfold, open **Apps → Cursor → Connect** and paste the key.

## Runner

```sh
wayfold-runner secrets set cursor
```

The runner needs outbound HTTPS to `api.cursor.com`.
