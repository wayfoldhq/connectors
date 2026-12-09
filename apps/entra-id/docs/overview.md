# Microsoft Entra ID

See everyone in your Microsoft Entra ID (Azure AD) directory, add and remove people from groups, and turn off sign-in when someone leaves. Wayfold also shows the third-party apps your team has connected with their work accounts.

**Plan needed:** any Entra ID plan, including Free. Nothing here needs P1 or P2.

**What Wayfold does when someone leaves**

1. Turns off sign-in for their account.
2. Signs them out everywhere (revokes sessions).
3. Removes them from groups Wayfold manages.

**Apps your team uses**

Wayfold lists third-party apps that:
- people signed in to and gave access to their data,
- are set up for single sign-on, or
- an admin gave access to the whole directory.

You see who uses each app and what it can access, so you can connect it to Wayfold or remove it. Microsoft's own apps and apps your company built are left out.

**What it can't do**

- Create or delete accounts. Use Entra ID or your HR system for that.
- Change administrators. Microsoft only allows that with highly privileged roles, which Wayfold doesn't ask for.
- Change dynamic groups, groups synced from on-premises Active Directory, distribution lists, or groups that can hold admin roles.
- Sign guests out. Microsoft doesn't support revoking guest sessions.
- See when an app was last used. That needs Entra ID P1 sign-in logs (coming later).

<!-- @manifest:capabilities -->
