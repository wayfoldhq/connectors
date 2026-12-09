//! Listing accounts and grants, one OpenAI page per plugin call. Each call
//! runs in a fresh instance, so the cursor carries where the listing has got
//! to and the members' emails, to leave out invitations already accepted and
//! to fill in project members' emails.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountStatus, AccountsPage, Grant, GrantState, GrantsPage, Result, decode_cursor, encode_cursor, escape,
};

use crate::org::invite_grant;
use crate::{Api, Invite, OrgUser, Page, Project, ProjectUser, lower, org_resource, project_resource, user_ref};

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

    /// The current page of active projects, and the one being listed.
    projects: Vec<Project>,
    project: usize,

    /// The `after` of the next page of projects, if there is one.
    projects_after: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
enum GrantsStep {
    #[default]
    Users,
    Invites,
    Projects,
    ProjectUsers,
}

fn encode_or_done<T: Serialize>(state: &T, done: bool) -> Result<Vec<u8>> {
    if done {
        return Ok(Vec::new());
    }

    encode_cursor(state)
}

impl Api<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let mut state: AccountsCursor = decode_cursor(cursor)?;

        match state.step {
            AccountsStep::Users => {
                let page: Page<OrgUser> = self.page("/organization/users", &[], &state.after)?;

                let accounts = page
                    .data
                    .iter()
                    .map(|u| {
                        state.seen.push(lower(&u.email));

                        let r = user_ref(&u.id, Some(&u.email));

                        Account {
                            external_id: r.external_id,
                            email: r.email,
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
                let page: Page<Invite> = self.page("/organization/invites", &[], &state.after)?;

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
            GrantsStep::Projects => (Vec::new(), self.next_projects(&mut state)?),
            GrantsStep::ProjectUsers => self.project_grants(&mut state)?,
        };

        Ok(GrantsPage {
            grants,
            next_cursor: encode_or_done(&state, done)?,
        })
    }

    fn member_grants(&self, state: &mut GrantsCursor) -> Result<Vec<Grant>> {
        let page: Page<OrgUser> = self.page("/organization/users", &[], &state.after)?;

        let grants = page
            .data
            .iter()
            .map(|u| {
                state.emails.insert(u.id.clone(), lower(&u.email));

                Grant {
                    account: Some(user_ref(&u.id, Some(&u.email))),
                    resource: Some(org_resource()),
                    role: u.role.clone(),
                    state: GrantState::Active as i32,
                    ..Default::default()
                }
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
        let page: Page<Invite> = self.page("/organization/invites", &[], &state.after)?;

        let grants = page
            .data
            .iter()
            .filter(|i| i.status == "pending" && !state.emails.values().any(|e| *e == lower(&i.email)))
            .map(|i| invite_grant(&i.id, &lower(&i.email), &i.role))
            .collect();

        match page.next() {
            Some(after) => state.after = after,
            None => {
                state.step = GrantsStep::Projects;
                state.after = String::new();
            }
        }

        Ok(grants)
    }

    /// Reads the next page of projects, leaving out archived ones. Returns
    /// true when there's nothing more to list.
    fn next_projects(&self, state: &mut GrantsCursor) -> Result<bool> {
        let after = state.projects_after.clone().unwrap_or_default();
        let page: Page<Project> = self.page("/organization/projects", &[], &after)?;

        state.projects_after = page.next();
        state.projects = page
            .data
            .into_iter()
            .filter(|p| p.status.as_deref() != Some("archived"))
            .collect();
        state.project = 0;
        state.after = String::new();

        if !state.projects.is_empty() {
            state.step = GrantsStep::ProjectUsers;

            return Ok(false);
        }

        Ok(state.projects_after.is_none())
    }

    /// One page of one project's members. Returns them, and true when
    /// there's nothing more to list.
    fn project_grants(&self, state: &mut GrantsCursor) -> Result<(Vec<Grant>, bool)> {
        let Some(project) = state.projects.get(state.project).cloned() else {
            return Ok((Vec::new(), true));
        };

        let path = format!("/organization/projects/{}/users", escape(&project.id));
        let page: Page<ProjectUser> = self.page(&path, &[], &state.after)?;

        let grants = page
            .data
            .iter()
            .map(|pu| {
                let email = pu
                    .email
                    .as_deref()
                    .or_else(|| state.emails.get(&pu.id).map(String::as_str));

                Grant {
                    account: Some(user_ref(&pu.id, email)),
                    resource: Some(project_resource(&project.id, project.name.as_deref())),
                    role: pu.role.clone(),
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
        state.project += 1;

        if state.project < state.projects.len() {
            return Ok((grants, false));
        }

        if state.projects_after.is_some() {
            state.step = GrantsStep::Projects;

            return Ok((grants, false));
        }

        Ok((grants, true))
    }
}
