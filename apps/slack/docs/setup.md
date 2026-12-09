# Connect Slack

1. A Slack **Owner or Admin** (an **Org Owner** on Enterprise) creates a Slack app with the `admin` scope and installs it. On Enterprise, install it at the org level.
2. Copy the app's OAuth token (`xoxp-…`).
3. In Wayfold, open **Apps → Slack → Connect** and paste the token.

The token acts as the person who installed the app. It can only change people with the same or lower permissions. If that person leaves Slack, reconnect with someone else's token first.

## Runner

```sh
wayfold-runner secrets set slack
```

The runner needs outbound HTTPS to `api.slack.com`.
