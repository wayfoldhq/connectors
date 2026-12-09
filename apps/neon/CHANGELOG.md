# Neon

## 0.2.0

- Project access is listed as grants: roles granted on each project itself (viewer, editor, admin), and the older project sharing (collaborator; revoked shares left out). Someone outside the organization can have a project shared with them.
- The manifest says which organization roles reach every project (`inherits`): admin, editor, member and viewer do; collaborator doesn't.
- Per-project roles need a personal API key: with an organization API key the connector warns once and reads only the older sharing.

## 0.1.0

- Organization membership: list members and pending invitations, invite, change role, remove.
