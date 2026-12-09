# Connect GitHub

1. Run `wayfold apps connect github` (or **Apps → GitHub → Connect**). Wayfold opens GitHub.
2. Pick the **organization** and install the Wayfold GitHub App. You need to be an organization owner.
3. GitHub asks you to authorize Wayfold once; this proves the installation is yours. Wayfold doesn't keep that sign-in.
4. Back in Wayfold, the connection is ready and a first sync starts.

The App asks for:
- **Members:** read and write, to invite, change roles, manage teams and remove people.
- **Administration (repositories):** read and write, to add and remove repository collaborators.
- **Metadata:** read, which every GitHub App has.

It never reads code, deletes repositories or touches billing.

One organization per workspace. To move Wayfold to another organization, disconnect GitHub (`wayfold apps disconnect github`), uninstall the App on GitHub, and connect again.

## Matching accounts

If your organization uses SAML single sign-on or has a verified domain, Wayfold reads those emails and matches people automatically. Otherwise link existing accounts once:

```sh
wayfold people link kari@acme.com github:kari-dev
```

People onboarded through Wayfold afterwards are linked when they accept their invitation, if they were invited by username. Invited by email, GitHub doesn't tell which account accepted, so link them once too.
