# Connect Microsoft Entra ID

You need to be a Global Administrator, Cloud Application Administrator, or Privileged Role Administrator to approve Wayfold.

1. In Wayfold, open **Apps → Microsoft Entra ID → Connect**.
2. Sign in with your Microsoft admin account and review the permissions.
3. Approve. Wayfold reads your directory first. Changes (groups, sign-in) are only turned on when you enable provisioning for Entra ID.

| Permission | Why |
|---|---|
| User.Read.All | See people and whether they can sign in |
| GroupMember.Read.All | See groups and who is in them |
| Application.Read.All | See enterprise apps (for "apps your team uses") |
| DelegatedPermissionGrant.Read.All | See which apps people gave access to |
| GroupMember.ReadWrite.All | Add and remove group members (provisioning only) |
| User.EnableDisableAccount.All | Turn sign-in off and on (provisioning only) |
| User.RevokeSessions.All | Sign people out when they leave (provisioning only) |

## Runner

If Entra ID runs on your runner, register your own app in Entra ID with the permissions above (application permissions, admin consent). Then store its credentials on the runner:

```sh
echo '{"client_id":"…","client_secret":"…"}' | wayfold-runner secrets set entra-id
```

The runner exchanges them for a short-lived token for each job. It needs outbound HTTPS to `login.microsoftonline.com` and `graph.microsoft.com`.

Microsoft recommends certificates over client secrets. Certificate credentials are coming.
