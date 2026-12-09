//! Linear workspace members, their roles, and their teams.
//! API: Linear's GraphQL API, <https://linear.app/developers/graphql>, and
//! its schema (packages/sdk/src/schema.graphql in github.com/linear/linear),
//! checked on 2026-12-10.
//!
//! Quirks that shape this connector:
//! - One endpoint, POST https://api.linear.app/graphql. A personal API key
//!   goes in Authorization as is, without "Bearer" (the manifest says so).
//! - Errors can come with HTTP 200: the answer has `errors` and maybe partial
//!   `data`, so every answer's `errors` is checked.
//! - A user has no role field: owner, admin, guest and app are booleans.
//!   An invitation has a role (UserRoleType: owner, admin, user, guest, app).
//! - `users` leaves out deactivated users unless includeDisabled is set.
//! - `organizationInvites` lists accepted invitations too; only those with
//!   no acceptedAt are pending. An expired one can't be told apart here: a
//!   plugin has no clock, so it shows as pending until it is revoked.
//! - Team membership is its own list (`teamMemberships`), read for grants.

mod graphql;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::json;
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Connector, Ctx, Grant, GrantState, GrantsPage, ResourceRef,
    Result, WhoAmIResponse, decode_cursor, encode_cursor,
};

use crate::graphql::query;

/// Linear allows 1 to 250 per page.
const PAGE_SIZE: u32 = 250;

pub struct Linear;

wayfold_connector::export!(Linear);

/// Where a paged list is: which list, and Linear's cursor within it.
#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    #[serde(default)]
    phase: Phase,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<String>,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Users,
    Invites,
    Teams,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,

    #[serde(default)]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Connection<T> {
    nodes: Vec<T>,

    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
}

#[derive(Clone, Deserialize)]
struct Workspace {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    id: String,
    name: String,
    display_name: String,
    email: String,
    active: bool,
    admin: bool,
    owner: bool,
    guest: bool,
    app: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invite {
    id: String,
    email: String,
    role: String,

    #[serde(default)]
    accepted_at: Option<String>,
}

#[derive(Deserialize)]
struct TeamMembership {
    owner: bool,
    team: Team,
    user: MemberRef,
}

#[derive(Deserialize)]
struct Team {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct MemberRef {
    id: String,
    email: String,
}

const USERS: &str = "query Users($first: Int!, $after: String) {
  organization { id name }
  users(first: $first, after: $after, includeDisabled: true) {
    nodes { id name displayName email active admin owner guest app }
    pageInfo { hasNextPage endCursor }
  }
}";

const INVITES: &str = "query Invites($first: Int!, $after: String) {
  organization { id name }
  organizationInvites(first: $first, after: $after) {
    nodes { id email role acceptedAt }
    pageInfo { hasNextPage endCursor }
  }
}";

const TEAMS: &str = "query Teams($first: Int!, $after: String) {
  teamMemberships(first: $first, after: $after) {
    nodes { owner team { id name } user { id email } }
    pageInfo { hasNextPage endCursor }
  }
}";

#[derive(Deserialize)]
struct UsersData {
    organization: Workspace,
    users: Connection<User>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InvitesData {
    organization: Workspace,
    organization_invites: Connection<Invite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamsData {
    team_memberships: Connection<TeamMembership>,
}

impl User {
    fn account(&self) -> Account {
        let status = if self.active {
            AccountStatus::Active
        } else {
            AccountStatus::Suspended
        };

        Account {
            external_id: self.id.clone(),
            email: self.email.clone(),
            // Linear's displayName is the short @-handle; name is the full name.
            handle: self.display_name.clone(),
            display_name: self.name.clone(),
            status: status as i32,
            personal: false,
        }
    }

    fn reference(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.email.clone(),
            handle: self.display_name.clone(),
        }
    }

    /// The workspace role: owner, admin, member, guest, or app for an
    /// installed application.
    fn role(&self) -> &'static str {
        if self.app {
            return "app";
        }

        if self.owner {
            return "owner";
        }

        if self.admin {
            return "admin";
        }

        if self.guest {
            return "guest";
        }

        "member"
    }
}

impl Invite {
    fn pending(&self) -> bool {
        self.accepted_at.is_none()
    }

    fn account(&self) -> Account {
        Account {
            external_id: self.id.clone(),
            email: self.email.clone(),
            handle: String::new(),
            display_name: String::new(),
            status: AccountStatus::Invited as i32,
            personal: false,
        }
    }

    fn reference(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.email.clone(),
            handle: String::new(),
        }
    }
}

/// Linear calls a plain member "user"; Wayfold says member.
fn role_name(role: &str) -> String {
    match role {
        "user" => "member".into(),
        other => other.into(),
    }
}

fn workspace(w: &Workspace) -> ResourceRef {
    ResourceRef {
        kind: "workspace".into(),
        external_id: w.id.clone(),
        name: w.name.clone(),
    }
}

fn variables(after: &Option<String>) -> serde_json::Value {
    json!({ "first": PAGE_SIZE, "after": after })
}

/// The cursor for the next page: more of this list, the next list, or done.
fn next(phase: Phase, page: &PageInfo, then: Option<Phase>) -> Result<Vec<u8>> {
    if page.has_next_page {
        return encode_cursor(&Cursor {
            phase,
            after: page.end_cursor.clone(),
        });
    }

    match then {
        Some(phase) => encode_cursor(&Cursor { phase, after: None }),
        None => Ok(Vec::new()),
    }
}

fn users_page(ctx: &Ctx, after: &Option<String>) -> Result<UsersData> {
    query(ctx, USERS, variables(after))
}

fn invites_page(ctx: &Ctx, after: &Option<String>) -> Result<InvitesData> {
    query(ctx, INVITES, variables(after))
}

impl Connector for Linear {
    /// Users (deactivated ones as suspended), then pending invitations.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        let cursor: Cursor = decode_cursor(cursor)?;

        if cursor.phase == Phase::Users {
            let data = users_page(ctx, &cursor.after)?;

            return Ok(AccountsPage {
                accounts: data.users.nodes.iter().map(User::account).collect(),
                next_cursor: next(Phase::Users, &data.users.page_info, Some(Phase::Invites))?,
            });
        }

        let data = invites_page(ctx, &cursor.after)?;
        let invites = data.organization_invites;

        Ok(AccountsPage {
            accounts: invites
                .nodes
                .iter()
                .filter(|i| i.pending())
                .map(Invite::account)
                .collect(),
            next_cursor: next(Phase::Invites, &invites.page_info, None)?,
        })
    }

    /// Each user's workspace role, each pending invitation's, then every
    /// team membership (owner or member of the team).
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        let cursor: Cursor = decode_cursor(cursor)?;

        match cursor.phase {
            Phase::Users => {
                let data = users_page(ctx, &cursor.after)?;
                let resource = workspace(&data.organization);

                let grants = data
                    .users
                    .nodes
                    .iter()
                    .map(|u| Grant {
                        account: Some(u.reference()),
                        resource: Some(resource.clone()),
                        role: u.role().into(),
                        state: GrantState::Active as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: next(Phase::Users, &data.users.page_info, Some(Phase::Invites))?,
                })
            }
            Phase::Invites => {
                let data = invites_page(ctx, &cursor.after)?;
                let resource = workspace(&data.organization);
                let invites = data.organization_invites;

                let grants = invites
                    .nodes
                    .iter()
                    .filter(|i| i.pending())
                    .map(|i| Grant {
                        account: Some(i.reference()),
                        resource: Some(resource.clone()),
                        role: role_name(&i.role),
                        state: GrantState::Pending as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: next(Phase::Invites, &invites.page_info, Some(Phase::Teams))?,
                })
            }
            Phase::Teams => {
                let data: TeamsData = query(ctx, TEAMS, variables(&cursor.after))?;
                let memberships = data.team_memberships;

                let grants = memberships
                    .nodes
                    .iter()
                    .map(|m| Grant {
                        account: Some(AccountRef {
                            external_id: m.user.id.clone(),
                            email: m.user.email.clone(),
                            handle: String::new(),
                        }),
                        resource: Some(ResourceRef {
                            kind: "team".into(),
                            external_id: m.team.id.clone(),
                            name: m.team.name.clone(),
                        }),
                        role: if m.owner { "owner" } else { "member" }.into(),
                        state: GrantState::Active as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: next(Phase::Teams, &memberships.page_info, None)?,
                })
            }
        }
    }

    /// A personal API key acts as its user.
    fn who_am_i(&self, ctx: &Ctx) -> Result<WhoAmIResponse> {
        #[derive(Deserialize)]
        struct Viewer {
            id: String,
            email: String,
        }

        #[derive(Deserialize)]
        struct Data {
            viewer: Viewer,
        }

        let data: Data = query(ctx, "query Me { viewer { id email } }", json!({}))?;

        Ok(WhoAmIResponse {
            account: Some(AccountRef {
                external_id: data.viewer.id,
                email: data.viewer.email,
                handle: String::new(),
            }),
            personal: true,
        })
    }
}
