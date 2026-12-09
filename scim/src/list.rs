//! Listing, one SCIM page per plugin call. Each call runs in a fresh
//! instance, so the cursor says where the listing is and, for grants,
//! carries the users seen so far: group members are only ids, and the
//! cursor turns them back into accounts with an email.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Grant, GrantState, GrantsPage, Result, decode_cursor,
    encode_cursor,
};

use crate::Connection;
use crate::groups::ScimGroup;
use crate::users::ScimUser;

#[derive(Serialize, Deserialize)]
struct AccountsCursor {
    start: u64,
}

impl Default for AccountsCursor {
    fn default() -> Self {
        AccountsCursor { start: 1 }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct GrantsCursor {
    step: GrantsStep,

    /// Email and handle by user id.
    users: BTreeMap<String, (String, String)>,
}

#[derive(Serialize, Deserialize)]
enum GrantsStep {
    Users { start: u64 },
    Groups { start: u64 },
}

impl Default for GrantsStep {
    fn default() -> Self {
        GrantsStep::Users { start: 1 }
    }
}

impl Connection<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let state: AccountsCursor = decode_cursor(cursor)?;
        let (users, next): (Vec<ScimUser>, _) = self.page("/Users", state.start)?;

        let accounts = users
            .iter()
            .map(|u| {
                let status = if u.is_active() {
                    AccountStatus::Active
                } else {
                    AccountStatus::Suspended
                };

                Account {
                    external_id: u.id.clone(),
                    email: u.email(),
                    handle: u.user_name.clone().unwrap_or_default(),
                    display_name: u.display_name.clone().unwrap_or_default(),
                    status: status as i32,
                    ..Default::default()
                }
            })
            .collect();

        let next_cursor = match next {
            Some(start) => encode_cursor(&AccountsCursor { start })?,
            None => Vec::new(),
        };

        Ok(AccountsPage { accounts, next_cursor })
    }

    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let mut state: GrantsCursor = decode_cursor(cursor)?;

        let (grants, next) = match state.step {
            GrantsStep::Users { start } => self.app_grants(&mut state.users, start)?,
            GrantsStep::Groups { start } => self.group_grants(&state.users, start)?,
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

    /// One page of users: a grant for each active one.
    fn app_grants(
        &self,
        seen: &mut BTreeMap<String, (String, String)>,
        start: u64,
    ) -> Result<(Vec<Grant>, Option<GrantsStep>)> {
        let (users, next): (Vec<ScimUser>, _) = self.page("/Users", start)?;
        let mut grants = Vec::new();

        for u in &users {
            seen.insert(u.id.clone(), (u.email(), u.user_name.clone().unwrap_or_default()));

            if !u.is_active() {
                continue;
            }

            grants.push(Grant {
                account: Some(u.account()),
                resource: Some(self.app()),
                role: "user".into(),
                state: GrantState::Active as i32,
                ..Default::default()
            });
        }

        let next = match next {
            Some(start) => Some(GrantsStep::Users { start }),
            None if self.settings.groups => Some(GrantsStep::Groups { start: 1 }),
            None => None,
        };

        Ok((grants, next))
    }

    /// One page of groups: a grant for each member.
    fn group_grants(
        &self,
        seen: &BTreeMap<String, (String, String)>,
        start: u64,
    ) -> Result<(Vec<Grant>, Option<GrantsStep>)> {
        let (listed, next): (Vec<ScimGroup>, _) = self.page("/Groups", start)?;
        let mut grants = Vec::new();

        for listed in listed {
            // Some servers leave members out of the list.
            let group = if self.settings.group_members_in_list {
                listed
            } else {
                self.get_group(&listed.id)?
            };

            for m in group.members.as_deref().unwrap_or_default() {
                let (email, handle) = seen.get(&m.value).cloned().unwrap_or_default();

                grants.push(Grant {
                    account: Some(AccountRef {
                        external_id: m.value.clone(),
                        email,
                        handle,
                    }),
                    resource: Some(group.resource()),
                    role: "member".into(),
                    state: GrantState::Active as i32,
                    ..Default::default()
                });
            }
        }

        Ok((grants, next.map(|start| GrantsStep::Groups { start })))
    }
}
