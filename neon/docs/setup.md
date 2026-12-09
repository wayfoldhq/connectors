# Connect Neon

1. Find your **organization ID** in the Neon Console under organization settings. It looks like `org-morning-bread-81040908`.
2. Create an API key.
   - **Read only:** an organization API key (Organization settings → API keys) is enough to list members and change roles.
   - **Invite and remove people:** use a **personal API key** of an organization admin (Account settings → API keys). Neon doesn't let organization API keys invite or remove members.
3. In Wayfold, open **Apps → Neon → Connect** and paste the organization ID and key.

A personal key acts as that person. If they leave, reconnect with someone else's key before offboarding them; Wayfold warns you about this.

## Runner

If Neon runs on your runner, set the key there instead:

```sh
wayfold-runner secrets set neon
```

The runner needs outbound HTTPS to `console.neon.tech`.
