//! Listing accounts and grants, one API page per plugin call. Each call runs
//! in a fresh instance, so the cursor carries what later pages need: the
//! members' emails (to skip stale invitations and fill in group members
//! listed without one), the page of groups being read, and where the listing
//! has got to.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, GrantState, GrantsPage, ResourceRef, Result, decode_cursor,
    encode_cursor, escape,
};

use crate::{Api, Group, GroupMember, GroupPage, Invite, Page, User, grant_of, lower, organization, user_ref};

const PENDING: &[(&str, &str)] = &[("statuses[]", "pending")];

#[derive(Serialize, Deserialize, Default)]
struct AccountsCursor {
    // Members' emails, so an invitation for someone already in isn't listed.
    seen: BTreeSet<String>,
    step: AccountsStep,
}

#[derive(Serialize, Deserialize)]
enum AccountsStep {
    Users { after: Option<String> },
    Invites { after: Option<String> },
}

impl Default for AccountsStep {
    fn default() -> Self {
        AccountsStep::Users { after: None }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct GrantsCursor {
    // Member id to email.
    emails: BTreeMap<String, String>,
    step: GrantsStep,

    // The page of groups whose members are being read, and the next one.
    groups: Vec<GroupRef>,
    groups_next: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum GrantsStep {
    Users { after: Option<String> },
    Invites { after: Option<String> },
    Groups { page: Option<String> },
    Members { group: usize, page: Option<String> },
}

impl Default for GrantsStep {
    fn default() -> Self {
        GrantsStep::Users { after: None }
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct GroupRef {
    id: String,
    name: String,
}

impl GroupRef {
    fn resource(&self) -> ResourceRef {
        ResourceRef {
            kind: "group".into(),
            external_id: self.id.clone(),
            name: self.name.clone(),
        }
    }
}

impl Api<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let mut state: AccountsCursor = decode_cursor(cursor)?;

        match state.step {
            AccountsStep::Users { after } => {
                let page: Page<User> = self.page("/users", &[], after.as_deref())?;
                let mut accounts = Vec::new();

                for u in &page.data {
                    state.seen.insert(lower(&u.email));

                    let r = user_ref(u);

                    accounts.push(Account {
                        external_id: r.external_id,
                        email: r.email,
                        display_name: u.name.clone().unwrap_or_default(),
                        status: AccountStatus::Active as i32,
                        ..Default::default()
                    });
                }

                state.step = match page.next() {
                    Some(after) => AccountsStep::Users { after: Some(after) },
                    None => AccountsStep::Invites { after: None },
                };

                Ok(AccountsPage {
                    accounts,
                    next_cursor: encode_cursor(&state)?,
                })
            }

            AccountsStep::Invites { after } => {
                let page: Page<Invite> = self.page("/invites", PENDING, after.as_deref())?;

                let accounts = page
                    .data
                    .iter()
                    .filter(|i| i.status == "pending" && !state.seen.contains(&lower(&i.email)))
                    .map(|i| Account {
                        external_id: i.id.clone(),
                        email: lower(&i.email),
                        status: AccountStatus::Invited as i32,
                        ..Default::default()
                    })
                    .collect();

                let Some(after) = page.next() else {
                    return Ok(AccountsPage {
                        accounts,
                        next_cursor: Vec::new(),
                    });
                };

                state.step = AccountsStep::Invites { after: Some(after) };

                Ok(AccountsPage {
                    accounts,
                    next_cursor: encode_cursor(&state)?,
                })
            }
        }
    }

    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let mut state: GrantsCursor = decode_cursor(cursor)?;
        let mut grants = Vec::new();

        let next = match std::mem::take(&mut state.step) {
            GrantsStep::Users { after } => {
                let page: Page<User> = self.page("/users", &[], after.as_deref())?;

                for u in &page.data {
                    state.emails.insert(u.id.clone(), lower(&u.email));
                    grants.push(grant_of(user_ref(u), organization(), &u.role, GrantState::Active));
                }

                match page.next() {
                    Some(after) => Some(GrantsStep::Users { after: Some(after) }),
                    None => Some(GrantsStep::Invites { after: None }),
                }
            }

            GrantsStep::Invites { after } => {
                let page: Page<Invite> = self.page("/invites", PENDING, after.as_deref())?;

                for i in &page.data {
                    let email = lower(&i.email);

                    // A stale pending invite for someone who is already a member is not pending access.
                    if i.status != "pending" || state.emails.values().any(|e| *e == email) {
                        continue;
                    }

                    let account = AccountRef {
                        external_id: i.id.clone(),
                        email,
                        ..Default::default()
                    };

                    grants.push(grant_of(account, organization(), &i.role, GrantState::Pending));
                }

                match page.next() {
                    Some(after) => Some(GrantsStep::Invites { after: Some(after) }),
                    None => Some(GrantsStep::Groups { page: None }),
                }
            }

            GrantsStep::Groups { page } => {
                let groups: GroupPage<Group> = self.group_page("/rbac_groups", page.as_deref())?;

                state.groups_next = groups.next();
                state.groups = groups
                    .data
                    .into_iter()
                    .map(|g| GroupRef {
                        id: g.id,
                        name: g.name.unwrap_or_default(),
                    })
                    .collect();

                // A page may be empty; the next one starts on the members.
                if !state.groups.is_empty() {
                    Some(GrantsStep::Members { group: 0, page: None })
                } else {
                    state
                        .groups_next
                        .take()
                        .map(|page| GrantsStep::Groups { page: Some(page) })
                }
            }

            GrantsStep::Members { group, page } => self.group_members(&mut state, &mut grants, group, page)?,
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

    /// One page of one group's members.
    fn group_members(
        &self,
        state: &mut GrantsCursor,
        grants: &mut Vec<wayfold_connector::Grant>,
        group: usize,
        page: Option<String>,
    ) -> Result<Option<GrantsStep>> {
        let Some(current) = state.groups.get(group).cloned() else {
            return Ok(None);
        };

        let path = format!("/rbac_groups/{}/members", escape(&current.id));
        let members: GroupPage<GroupMember> = self.group_page(&path, page.as_deref())?;

        for m in &members.data {
            // A member listed without an email gets it from the user list.
            let email = match m.email.as_deref().filter(|e| !e.is_empty()) {
                Some(email) => lower(email),
                None => state.emails.get(&m.user_id).cloned().unwrap_or_default(),
            };

            let account = AccountRef {
                external_id: m.user_id.clone(),
                email,
                ..Default::default()
            };

            grants.push(grant_of(account, current.resource(), "member", GrantState::Active));
        }

        if let Some(page) = members.next() {
            return Ok(Some(GrantsStep::Members {
                group,
                page: Some(page),
            }));
        }

        if group + 1 < state.groups.len() {
            return Ok(Some(GrantsStep::Members {
                group: group + 1,
                page: None,
            }));
        }

        Ok(state
            .groups_next
            .take()
            .map(|page| GrantsStep::Groups { page: Some(page) }))
    }
}
