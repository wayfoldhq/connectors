//! Listing, one page per plugin call: each page of members, then the
//! invitations. Each call runs in a fresh instance, so the cursor carries
//! where the listing has got to and the members' emails seen so far (an
//! invitation whose email is a member's isn't pending).

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountStatus, AccountsPage, Ctx, Grant, GrantState, GrantsPage, Result, decode_cursor, encode_cursor,
};

use crate::{Invite, PAGE_SIZE, PRODUCTS, User, UsersPage, invites, org_resource, product_resource, url};

#[derive(Default, Serialize, Deserialize)]
struct ListCursor {
    step: Step,
    seen: Vec<String>,
}

#[derive(Serialize, Deserialize)]
enum Step {
    Members { page: u32 },
    Invites,
}

impl Default for Step {
    fn default() -> Self {
        Step::Members { page: 1 }
    }
}

/// One page of the listing: members, or the invitations no member has
/// accepted.
enum Page {
    Members(Vec<User>),
    Invites(Vec<Invite>),
}

fn is_last(page: u32, users: &UsersPage) -> bool {
    if users.members.len() < PAGE_SIZE {
        return true;
    }

    users
        .total
        .is_some_and(|total| f64::from(page) * PAGE_SIZE as f64 >= total)
}

fn read_page(ctx: &Ctx, cursor: &[u8]) -> Result<(Page, Vec<u8>)> {
    let mut state: ListCursor = decode_cursor(cursor)?;

    match state.step {
        Step::Members { page } => {
            let number = page.to_string();
            let page_size = PAGE_SIZE.to_string();
            let query = [("page", number.as_str()), ("page_size", page_size.as_str())];
            let users: UsersPage = ctx.http.get(&url("/users"), &query)?;

            state.seen.extend(users.members.iter().map(User::email));
            state.step = if is_last(page, &users) {
                Step::Invites
            } else {
                Step::Members { page: page + 1 }
            };

            Ok((Page::Members(users.members), encode_cursor(&state)?))
        }

        Step::Invites => {
            let pending = invites(ctx)?
                .into_iter()
                .filter(|i| !state.seen.contains(&i.email()))
                .collect();

            Ok((Page::Invites(pending), Vec::new()))
        }
    }
}

pub(crate) fn list_accounts(ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
    let (page, next_cursor) = read_page(ctx, cursor)?;

    let accounts = match page {
        Page::Members(users) => users
            .iter()
            .map(|u| Account {
                external_id: u.uuid.clone(),
                email: u.email(),
                display_name: u.display_name(),
                status: AccountStatus::Active as i32,
                ..Default::default()
            })
            .collect(),

        Page::Invites(invites) => invites
            .iter()
            .map(|i| Account {
                external_id: i.invite_uuid.clone(),
                email: i.email(),
                status: AccountStatus::Invited as i32,
                ..Default::default()
            })
            .collect(),
    };

    Ok(AccountsPage { accounts, next_cursor })
}

pub(crate) fn list_grants(ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
    let (page, next_cursor) = read_page(ctx, cursor)?;
    let mut grants = Vec::new();

    match page {
        Page::Members(users) => {
            for u in &users {
                grants.push(Grant {
                    account: Some(u.account()),
                    resource: Some(org_resource()),
                    role: u.role(),
                    state: GrantState::Active as i32,
                    expires_at: None,
                });

                for (id, kind) in PRODUCTS {
                    if !u.has_seat(kind) {
                        continue;
                    }

                    grants.push(Grant {
                        account: Some(u.account()),
                        resource: Some(product_resource(id)),
                        role: "user".into(),
                        state: GrantState::Active as i32,
                        expires_at: None,
                    });
                }
            }
        }

        Page::Invites(invites) => {
            for i in &invites {
                grants.push(Grant {
                    account: Some(i.account()),
                    resource: Some(org_resource()),
                    role: i.role(),
                    state: GrantState::Pending as i32,
                    expires_at: None,
                });
            }
        }
    }

    Ok(GrantsPage { grants, next_cursor })
}
