# Troubleshooting Slack

**`plus_teams_only`**: your plan doesn't include SCIM. Upgrade to Business+ or Enterprise.

**`cannot_modify_owner` / `cannot_disable_primary_owner`**: Slack doesn't let SCIM change Owners or the Primary Owner. Do this in Slack's admin settings.

**`email_taken` when adding someone**: a deactivated account still has that email. Wayfold reactivates it if it finds the account. Otherwise change the old account's email in Slack.

**`non_org_teams_only`**: on Enterprise, the app must be installed at the org level.
