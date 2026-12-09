# Troubleshooting Microsoft Entra ID

**"Insufficient privileges" when disabling someone**
They are an administrator. Microsoft only lets highly privileged roles change administrators. Turn off their sign-in in the Entra admin center, then mark the task done in Wayfold.

**"Wayfold can't change membership of …"**
The group is dynamic, synced from on-premises AD, a distribution list, or can hold admin roles. Change it where the message says.

**"… has no Entra account"**
Wayfold doesn't create accounts. Create it in Entra ID or your HR system, then run onboarding again.

**Token request failed (AADSTS…)**
The app's credentials are wrong or expired, or admin consent was removed. Reconnect Entra ID. On a runner, set the credentials again with `wayfold-runner secrets set entra-id`.

**A change doesn't show up straight away**
Entra ID can take a little while to show changes everywhere. Wayfold checks again before marking a step failed.
