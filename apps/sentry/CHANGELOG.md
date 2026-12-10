# Sentry

## 0.1.0

- Organization members and pending invitations, with their organization role (owner, manager, admin, member, billing). Expired invitations and requests to join are left out; deactivated users are suspended.
- Team memberships as grants with their team role (admin, contributor), other than owners' and managers', which reach every team (`inherits`).
- US and EU (`region: eu`, or `de` as Sentry calls it). Any plan; the SCIM connector moved to `sentry-scim`.
