# SCIM app

Connect any app that has a standard SCIM 2.0 API, even one Wayfold has no connector for. Wayfold uses it to create and deactivate accounts and to manage group membership.

**Status: planned.** It isn't available to connect yet.

What you'll need:

- The app's SCIM endpoint (the base URL, ending before `/Users`) and a SCIM token.
- Whether the app can filter users by email. If you're not sure, choose list: slower, but it works everywhere.
- What the app should do when someone leaves: deactivate the account, or delete it.

Wayfold reads the app's users when you connect, before it changes anything. Apps that bend the SCIM standard may need a connector of their own.
