# Connect ChatGPT

1. A **workspace owner** opens the ChatGPT **Admin Console → Credentials → Admin keys** and creates a key with these scopes: user read/write, invite read/write, directory read/write.
2. Copy the **workspace ID** from the Admin Console.
3. In Wayfold, open **Apps → ChatGPT → Connect**, then paste the key and the workspace ID.

## Runner

```sh
wayfold-runner secrets set chatgpt
```

The runner needs outbound HTTPS to `api.chatgpt.com`.
