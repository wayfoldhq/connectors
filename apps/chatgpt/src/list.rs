//! Listing accounts and grants, one ChatGPT page per plugin call. Each call
//! runs in a fresh instance, so the cursor carries where the listing has got
//! to and the members' emails, to leave out invitations already accepted and
//! to fill in group members' emails.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Grant, GrantState, GrantsPage, ResourceRef, Result,
    decode_cursor, encode_cursor, escape,
};

use crate::{Api, GROUPS_PAGE_SIZE, Group, GroupMember, Invite, Page, User, lower};

const PENDING: &[(&str, &str)] = &[("status", "pending")];

#[derive(Serialize, Deserialize, Default)]
struct AccountsCursor {
    step: AccountsStep,

    /// The `after` of the next page in the current step.
    after: String,

    /// Members' emails, lowercased.
    seen: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
enum AccountsStep {
    #[default]
    Users,
    Invites,
}

#[derive(Serialize, Deserialize, Default)]
struct GrantsCursor {
    step: GrantsStep,

    /// The `after` of the next page in the current step.
    after: String,

    /// Members' emails by user id, lowercased.
    emails: BTreeMap<String, String>,

    /// The current page of groups, and the one being listed.
    groups: Vec<Group>,
    group: usize,

    /// The `cursor` of the next page of groups, if there is one.
    groups_cursor: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
enum GrantsStep {
    #[default]
    Users,
    Invites,
    Groups,
    GroupMembers,
}

/// One page of groups: they page with `cursor`, not `after`.
#[derive(Deserialize)]
struct GroupsPage {
    data: Vec<Group>,
    has_more: Option<bool>,
    cursor: Option<String>,
}

fn encode_or_done<T: Serialize>(state: &T, done: bool) -> Result<Vec<u8>> {
    if done {
        return Ok(Vec::new());
    }

    encode_cursor(state)
}

fn group_resource(group: &Group) -> ResourceRef {
    ResourceRef {
        kind: "group".into(),
        external_id: group.id.clone(),
        name: group.name.clone().unwrap_or_default(),
    }
}

impl Api<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let mut state: AccountsCursor = decode_cursor(cursor)?;

        match state.step {
            AccountsStep::Users => {
                let page: Page<User> = self.page("/users", &[], &state.after)?;

                let accounts = page
                    .data
                    .iter()
                    .map(|u| {
                        state.seen.push(lower(&u.email));

                        Account {
                            external_id: u.id.clone(),
                            email: lower(&u.email),
                            display_name: u.name.clone().unwrap_or_default(),
                            status: AccountStatus::Active as i32,
                            ..Default::default()
                        }
                    })
                    .collect();

                match page.next() {
                    Some(after) => state.after = after,
                    None => {
                        state.step = AccountsStep::Invites;
                        state.after = String::new();
                    }
                }

                Ok(AccountsPage {
                    accounts,
                    next_cursor: encode_cursor(&state)?,
                })
            }

            AccountsStep::Invites => {
                let page: Page<Invite> = self.page("/invites", PENDING, &state.after)?;

                let accounts = page
                    .data
                    .iter()
                    .filter(|i| !state.seen.contains(&lower(&i.email)))
                    .map(|i| Account {
                        external_id: i.id.clone(),
                        email: lower(&i.email),
                        status: AccountStatus::Invited as i32,
                        ..Default::default()
                    })
                    .collect();

                let next = page.next();
                let done = next.is_none();

                state.after = next.unwrap_or_default();

                Ok(AccountsPage {
                    accounts,
                    next_cursor: encode_or_done(&state, done)?,
                })
            }
        }
    }

    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let mut state: GrantsCursor = decode_cursor(cursor)?;

        let (grants, done) = match state.step {
            GrantsStep::Users => (self.member_grants(&mut state)?, false),
            GrantsStep::Invites => (self.invite_grants(&mut state)?, false),
            GrantsStep::Groups => (Vec::new(), self.next_groups(&mut state)?),
            GrantsStep::GroupMembers => self.group_grants(&mut state)?,
        };

        Ok(GrantsPage {
            grants,
            next_cursor: encode_or_done(&state, done)?,
        })
    }

    fn member_grants(&self, state: &mut GrantsCursor) -> Result<Vec<Grant>> {
        let page: Page<User> = self.page("/users", &[], &state.after)?;

        let grants = page
            .data
            .iter()
            .map(|u| {
                state.emails.insert(u.id.clone(), lower(&u.email));

                self.member_grant(u, &u.role)
            })
            .collect();

        match page.next() {
            Some(after) => state.after = after,
            None => {
                state.step = GrantsStep::Invites;
                state.after = String::new();
            }
        }

        Ok(grants)
    }

    fn invite_grants(&self, state: &mut GrantsCursor) -> Result<Vec<Grant>> {
        let page: Page<Invite> = self.page("/invites", PENDING, &state.after)?;

        let grants = page
            .data
            .iter()
            .filter(|i| !state.emails.values().any(|e| *e == lower(&i.email)))
            .map(|i| self.invite_grant(&i.id, &lower(&i.email), &i.role))
            .collect();

        match page.next() {
            Some(after) => state.after = after,
            None => {
                state.step = GrantsStep::Groups;
                state.after = String::new();
            }
        }

        Ok(grants)
    }

    /// Reads the next page of groups. Returns true when there's nothing
    /// more to list.
    fn next_groups(&self, state: &mut GrantsCursor) -> Result<bool> {
        let cursor = state.groups_cursor.clone().unwrap_or_default();
        let query = [("limit", GROUPS_PAGE_SIZE), ("cursor", cursor.as_str())];
        let page: GroupsPage = self.ctx.http.get(&self.url("/groups"), &query)?;

        state.groups_cursor = page.cursor.filter(|c| page.has_more == Some(true) && !c.is_empty());
        state.groups = page.data;
        state.group = 0;
        state.after = String::new();

        if !state.groups.is_empty() {
            state.step = GrantsStep::GroupMembers;

            return Ok(false);
        }

        Ok(state.groups_cursor.is_none())
    }

    /// One page of one group's members. Returns them, and true when there's
    /// nothing more to list.
    fn group_grants(&self, state: &mut GrantsCursor) -> Result<(Vec<Grant>, bool)> {
        let Some(group) = state.groups.get(state.group).cloned() else {
            return Ok((Vec::new(), true));
        };

        let path = format!("/groups/{}/users", escape(&group.id));
        let page: Page<GroupMember> = self.page(&path, &[], &state.after)?;

        let grants = page
            .data
            .iter()
            .map(|m| {
                let email = match m.email.as_deref() {
                    Some(email) if !email.is_empty() => lower(email),
                    _ => state.emails.get(&m.id).cloned().unwrap_or_default(),
                };

                Grant {
                    account: Some(AccountRef {
                        external_id: m.id.clone(),
                        email,
                        ..Default::default()
                    }),
                    resource: Some(group_resource(&group)),
                    role: "member".into(),
                    state: GrantState::Active as i32,
                    ..Default::default()
                }
            })
            .collect();

        if let Some(after) = page.next() {
            state.after = after;

            return Ok((grants, false));
        }

        state.after = String::new();
        state.group += 1;

        if state.group < state.groups.len() {
            return Ok((grants, false));
        }

        if state.groups_cursor.is_some() {
            state.step = GrantsStep::Groups;

            return Ok((grants, false));
        }

        Ok((grants, true))
    }
}
