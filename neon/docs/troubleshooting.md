# Troubleshooting Neon

**"Inviting and removing members needs a personal API key"**
You connected an organization API key. Reconnect with a personal API key of an organization admin.

**"Neon has no API to cancel the pending invitation"**
Cancel the invitation in the Neon Console, then mark the task done in Wayfold.

**"already has a pending invitation as …"**
Neon can't change the role on an invitation. Wait until the person accepts, then change their role, or cancel the invitation in the Console and try again.

**Role rejected (`editor`, `viewer`)**
Your organization still uses Neon's older permission model (`admin`, `member`, `collaborator`). Use `member` instead of `editor`.

**Can't remove or downgrade someone**
Neon won't remove or downgrade the last admin. Make someone else an admin first.
