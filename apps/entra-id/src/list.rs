//! Listing accounts and grants, one Graph page per plugin call. Each call
//! runs in a fresh instance, so the cursor carries the next page's URL
//! (Graph's `@odata.nextLink`) and, for grants, the groups still to read.

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountStatus, AccountsPage, Grant, GrantState, GrantsPage, Result, decode_cursor, encode_cursor,
};

use crate::access::members_url;
use crate::{
    Connection, GRAPH, Group, Member, Pager, USER_SELECT, User, group_resource, member_ref, user_email, user_ref,
};

const PENDING_ACCEPTANCE: &str = "PendingAcceptance";

fn users_url() -> String {
    format!("{GRAPH}/users?$select={USER_SELECT}&$top=999")
}

fn groups_url() -> String {
    format!("{GRAPH}/groups?$select=id,displayName&$top=999")
}

#[derive(Serialize, Deserialize, Default)]
struct AccountsCursor {
    pager: Option<Pager>,
}

/// A group whose members are still to be read.
#[derive(Serialize, Deserialize, Clone)]
struct GroupRef {
    id: String,

    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
}

#[derive(Serialize, Deserialize)]
enum GrantsCursor {
    Users(Pager),
    Groups(Pager),

    /// The members of `group`; then the rest of the groups page, then the
    /// next groups page.
    Members {
        group: GroupRef,
        pager: Pager,
        rest: Vec<GroupRef>,
        groups: Option<Pager>,
    },
}

impl Default for GrantsCursor {
    fn default() -> Self {
        GrantsCursor::Users(Pager::new(users_url()))
    }
}

fn account(u: &User) -> Account {
    let status = if u.account_enabled == Some(false) {
        AccountStatus::Suspended
    } else if u.external_user_state.as_deref() == Some(PENDING_ACCEPTANCE) {
        AccountStatus::Invited
    } else {
        AccountStatus::Active
    };

    Account {
        external_id: u.id.clone(),
        email: user_email(u.mail.as_deref(), u.user_principal_name.as_deref()).unwrap_or_default(),
        handle: u.user_principal_name.clone().unwrap_or_default(),
        display_name: u.display_name.clone().unwrap_or_default(),
        status: status as i32,
        ..Default::default()
    }
}

/// The members step for the first of `groups`, or `None` when there are no
/// groups left.
fn next_group(mut groups: Vec<GroupRef>, next_groups: Option<Pager>) -> Option<GrantsCursor> {
    if groups.is_empty() {
        return next_groups.map(GrantsCursor::Groups);
    }

    let group = groups.remove(0);
    let pager = Pager::new(members_url(&group.id));

    Some(GrantsCursor::Members {
        group,
        pager,
        rest: groups,
        groups: next_groups,
    })
}

fn page_of(grants: Vec<Grant>, next: Option<GrantsCursor>) -> Result<GrantsPage> {
    let next_cursor = match next {
        Some(next) => encode_cursor(&next)?,
        None => Vec::new(),
    };

    Ok(GrantsPage { grants, next_cursor })
}

impl Connection<'_> {
    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let state: AccountsCursor = decode_cursor(cursor)?;
        let pager = state.pager.unwrap_or_else(|| Pager::new(users_url()));

        let (users, next) = self.page::<User>(&pager)?;
        let accounts = users.iter().map(account).collect();

        let next_cursor = match next {
            Some(pager) => encode_cursor(&AccountsCursor { pager: Some(pager) })?,
            None => Vec::new(),
        };

        Ok(AccountsPage { accounts, next_cursor })
    }

    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let state: GrantsCursor = decode_cursor(cursor)?;

        match state {
            GrantsCursor::Users(pager) => {
                let (users, next) = self.page::<User>(&pager)?;

                // Disabled accounts can't sign in: no grant.
                let grants = users
                    .iter()
                    .filter(|u| u.account_enabled != Some(false))
                    .map(|u| self.sign_in_grant(u))
                    .collect();

                let next = match next {
                    Some(pager) => GrantsCursor::Users(pager),
                    None => GrantsCursor::Groups(Pager::new(groups_url())),
                };

                page_of(grants, Some(next))
            }

            GrantsCursor::Groups(pager) => {
                let (groups, next) = self.page::<Group>(&pager)?;

                let groups = groups
                    .into_iter()
                    .map(|g| GroupRef {
                        id: g.id,
                        name: g.display_name.unwrap_or_default(),
                    })
                    .collect();

                // A page may be empty; the next one starts on the members.
                page_of(Vec::new(), next_group(groups, next))
            }

            GrantsCursor::Members {
                group,
                pager,
                rest,
                groups,
            } => {
                let (members, next) = self.page::<Member>(&pager)?;
                let resource = group_resource(&group.id, Some(&group.name));

                let grants = members
                    .iter()
                    .filter(|m| m.is_user())
                    .map(|m| Grant {
                        account: Some(member_ref(m)),
                        resource: Some(resource.clone()),
                        role: "member".into(),
                        state: GrantState::Active as i32,
                        ..Default::default()
                    })
                    .collect();

                let next = match next {
                    Some(pager) => Some(GrantsCursor::Members {
                        group,
                        pager,
                        rest,
                        groups,
                    }),
                    None => next_group(rest, groups),
                };

                page_of(grants, next)
            }
        }
    }

    fn sign_in_grant(&self, u: &User) -> Grant {
        let state = if u.external_user_state.as_deref() == Some(PENDING_ACCEPTANCE) {
            GrantState::Pending
        } else {
            GrantState::Active
        };

        Grant {
            account: Some(user_ref(u)),
            resource: Some(self.tenant()),
            role: "user".into(),
            state: state as i32,
            ..Default::default()
        }
    }
}
