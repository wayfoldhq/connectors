# GitHub

Invite people's personal GitHub accounts to your organization, put them on teams, give repository access, and remove them when they leave. It connects as a GitHub App installed on the organization, so it isn't tied to anyone's account: offboarding the person who connected it doesn't break it.

What Wayfold sees:
- **Organization:** members (admin or member) and pending invitations.
- **Teams:** maintainers and members.
- **Repositories:** direct collaborators and their invitations, when a role names the repository. Access through teams or the organization's base permission isn't counted.

GitHub accounts are known by username. Wayfold matches them to people by:
- the email from your single sign-on (GitHub Enterprise Cloud with SAML), or a verified-domain email, when the organization has them;
- invitations Wayfold sent and someone accepted;
- links you make once: `wayfold people link <person> github:<username>`.
