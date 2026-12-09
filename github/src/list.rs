//! Listing accounts and grants, one GitHub page per plugin call. Each call
//! runs in a fresh instance, so the cursor carries the vouched emails (read
//! once, on the first page) and where the listing has got to.

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountStatus, AccountsPage, Grant, GrantState, GrantsPage, Result, decode_cursor, encode_cursor, escape,
};

use crate::emails::Emails;
use crate::org::{OrgInvitation, invitation_role, user_ref};
use crate::teams::{Team, team_resource};
use crate::{Connection, INVITATION, MAX_PAGES, PAGE_SIZE, User, too_long};

const ORG_ROLES: [&str; 2] = ["admin", "member"];
const TEAM_ROLES: [&str; 2] = ["maintainer", "member"];

#[derive(Serialize, Deserialize, Default)]
struct AccountsCursor {
    emails: Emails,
    step: AccountsStep,
}

#[derive(Serialize, Deserialize)]
enum AccountsStep {
    Members { page: u32 },
    Invitations,
}

impl Default for AccountsStep {
    fn default() -> Self {
        AccountsStep::Members { page: 1 }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct GrantsCursor {
    emails: Emails,
    step: GrantsStep,

    // Read once, when the listing reaches teams.
    teams: Vec<Team>,
}

#[derive(Serialize, Deserialize)]
enum GrantsStep {
    Members { role: usize, page: u32 },
    Invitations,
    Teams,
    TeamMembers { team: usize, role: usize, page: u32 },
}

impl Default for GrantsStep {
    fn default() -> Self {
        GrantsStep::Members { role: 0, page: 1 }
    }
}

/// Where a paged list goes after `page`, which held `count` items.
fn next_page(page: u32, count: usize, url: &str) -> Result<Option<u32>> {
    if count < PAGE_SIZE {
        return Ok(None);
    }

    if page >= MAX_PAGES {
        return Err(too_long(url));
    }

    Ok(Some(page + 1))
}

fn invitation_account(inv: &OrgInvitation) -> Account {
    Account {
        external_id: format!("{INVITATION}{}", inv.id),
        email: inv.email.clone().unwrap_or_default(),
        handle: inv.login.clone().unwrap_or_default(),
        status: AccountStatus::Invited as i32,
        personal: true,
        ..Default::default()
    }
}

impl Connection<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let mut state: AccountsCursor = decode_cursor(cursor)?;

        if cursor.is_empty() {
            state.emails = self.vouched_emails();
        }

        match state.step {
            AccountsStep::Members { page } => {
                let url = self.org_url("/members");
                let users: Vec<User> = self.page(&url, &[], page)?;

                let accounts = users
                    .iter()
                    .map(|user| {
                        let r = user_ref(user, Some(&state.emails));

                        Account {
                            external_id: r.external_id,
                            email: r.email,
                            handle: r.handle,
                            status: AccountStatus::Active as i32,
                            personal: true,
                            ..Default::default()
                        }
                    })
                    .collect();

                state.step = match next_page(page, users.len(), &url)? {
                    Some(page) => AccountsStep::Members { page },
                    None => AccountsStep::Invitations,
                };

                Ok(AccountsPage {
                    accounts,
                    next_cursor: encode_cursor(&state)?,
                })
            }

            AccountsStep::Invitations => {
                let accounts = self
                    .invitations()?
                    .iter()
                    .filter(|inv| invitation_role(&inv.role).is_some())
                    .map(invitation_account)
                    .collect();

                Ok(AccountsPage {
                    accounts,
                    next_cursor: Vec::new(),
                })
            }
        }
    }

    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let mut state: GrantsCursor = decode_cursor(cursor)?;

        if cursor.is_empty() {
            state.emails = self.vouched_emails();
        }

        let (grants, next) = match state.step {
            GrantsStep::Members { role, page } => self.org_members(&state.emails, role, page)?,
            GrantsStep::Invitations => (self.org_invitations()?, Some(GrantsStep::Teams)),
            GrantsStep::Teams => {
                state.teams = self.teams()?;

                let next = if state.teams.is_empty() {
                    None
                } else {
                    Some(GrantsStep::TeamMembers {
                        team: 0,
                        role: 0,
                        page: 1,
                    })
                };

                // A page may be empty; the next one starts on the members.
                (Vec::new(), next)
            }
            GrantsStep::TeamMembers { team, role, page } => {
                self.team_members(&state.emails, &state.teams, team, role, page)?
            }
        };

        let Some(next) = next else {
            return Ok(GrantsPage {
                grants,
                next_cursor: Vec::new(),
            });
        };

        state.step = next;

        Ok(GrantsPage {
            grants,
            next_cursor: encode_cursor(&state)?,
        })
    }

    /// One page of the organization's members with one role.
    fn org_members(&self, emails: &Emails, role: usize, page: u32) -> Result<(Vec<Grant>, Option<GrantsStep>)> {
        let url = self.org_url("/members");
        let users: Vec<User> = self.page(&url, &[("role", ORG_ROLES[role])], page)?;

        let grants = users
            .iter()
            .map(|user| Grant {
                account: Some(user_ref(user, Some(emails))),
                resource: Some(self.organization()),
                role: ORG_ROLES[role].to_string(),
                state: GrantState::Active as i32,
                ..Default::default()
            })
            .collect();

        let next = match next_page(page, users.len(), &url)? {
            Some(page) => GrantsStep::Members { role, page },
            None if role + 1 < ORG_ROLES.len() => GrantsStep::Members {
                role: role + 1,
                page: 1,
            },
            None => GrantsStep::Invitations,
        };

        Ok((grants, Some(next)))
    }

    fn org_invitations(&self) -> Result<Vec<Grant>> {
        let grants = self
            .invitations()?
            .iter()
            .filter_map(|inv| {
                let role = invitation_role(&inv.role)?;

                Some(self.invitation_grant(inv, role))
            })
            .collect();

        Ok(grants)
    }

    /// One page of one team's members with one role.
    fn team_members(
        &self,
        emails: &Emails,
        teams: &[Team],
        team: usize,
        role: usize,
        page: u32,
    ) -> Result<(Vec<Grant>, Option<GrantsStep>)> {
        let Some(current) = teams.get(team) else {
            return Ok((Vec::new(), None));
        };

        let url = self.org_url(&format!("/teams/{}/members", escape(&current.slug)));
        let users: Vec<User> = self.page(&url, &[("role", TEAM_ROLES[role])], page)?;

        let grants = users
            .iter()
            .map(|user| Grant {
                account: Some(user_ref(user, Some(emails))),
                resource: Some(team_resource(current)),
                role: TEAM_ROLES[role].to_string(),
                state: GrantState::Active as i32,
                ..Default::default()
            })
            .collect();

        let next = match next_page(page, users.len(), &url)? {
            Some(page) => Some(GrantsStep::TeamMembers { team, role, page }),
            None if role + 1 < TEAM_ROLES.len() => Some(GrantsStep::TeamMembers {
                team,
                role: role + 1,
                page: 1,
            }),
            None if team + 1 < teams.len() => Some(GrantsStep::TeamMembers {
                team: team + 1,
                role: 0,
                page: 1,
            }),
            None => None,
        };

        Ok((grants, next))
    }
}
