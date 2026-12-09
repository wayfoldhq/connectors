//! PostHog organization members, their levels, and their project access.
//! API: PostHog's REST API (<https://posthog.com/docs/api>) and its OpenAPI
//! schema (<https://us.posthog.com/api/schema/>), checked on 2026-12-10.
//!
//! Quirks that shape this connector:
//! - US and EU clouds are separate hosts (us.posthog.com, eu.posthog.com);
//!   the connection's `region` picks one. Self-hosted isn't supported yet.
//! - `@current` means the organization the key's owner last opened in the
//!   UI, so the organization is named in the config, or found when the key
//!   sees only one.
//! - Membership levels are numbers: 1 member, 8 admin, 15 owner.
//! - The members list leaves out deactivated users and internal bots.
//! - Invitations stay listed after they expire (`is_expired`); only live
//!   ones are pending.
//! - One request, `members/project_access`, gives every member's access to
//!   every project with the rule behind it. Organization admins and owners
//!   reach every project; the manifest's `inherits` says so, so their
//!   bypass (`source: org_admin`) isn't a grant of its own.

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Code, Connector, Ctx, Error, Grant, GrantState, GrantsPage,
    ResourceRef, Result, decode_cursor, encode_cursor, escape,
};

use regex_lite::Regex;

const PAGE_SIZE: usize = 100;

const KEY_HINT: &str = "Use a personal API key (PostHog → Settings → Personal API keys) with read access to organization members, organization, projects and access control.";

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$").unwrap()
});

pub struct PostHog;

wayfold_connector::export!(PostHog);

/// Where a paged list is: the organization, which list, and how far in.
#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    #[serde(default)]
    organization: String,

    #[serde(default)]
    phase: Phase,

    #[serde(default)]
    offset: usize,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Members,
    Invites,
    Projects,
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default)]
    next: Option<String>,

    results: Vec<T>,
}

#[derive(Deserialize)]
struct Organization {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Member {
    id: String,
    user: User,
    level: u8,
}

#[derive(Deserialize)]
struct User {
    #[serde(default)]
    first_name: String,

    #[serde(default)]
    last_name: String,

    #[serde(default)]
    email: String,
}

#[derive(Deserialize)]
struct Invite {
    id: String,
    target_email: String,

    #[serde(default)]
    first_name: String,

    level: u8,

    #[serde(default)]
    is_expired: bool,
}

#[derive(Deserialize)]
struct ProjectAccess {
    results: Vec<MemberAccess>,
}

#[derive(Deserialize)]
struct MemberAccess {
    organization_membership_id: String,
    projects: Vec<ProjectEntry>,
}

#[derive(Deserialize)]
struct ProjectEntry {
    team_id: i64,
    team_name: String,

    /// none, member or admin.
    access_level: String,

    #[serde(default)]
    resolved: Option<Resolved>,
}

#[derive(Deserialize)]
struct Resolved {
    #[serde(default)]
    source: String,
}

/// PostHog's membership level as a role.
fn level_name(level: u8) -> String {
    match level {
        15 => "owner".into(),
        8 => "admin".into(),
        1 => "member".into(),
        other => format!("level {other}"),
    }
}

/// One call's view of the connection: the API's base URL.
struct Connection<'a> {
    ctx: &'a Ctx,
    base: String,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let region = ctx.config("region").unwrap_or("us");

        if region != "us" && region != "eu" {
            return Err(Error::new(
                Code::InvalidRequest,
                format!("region should be us or eu, not {region:?}"),
            ));
        }

        Ok(Connection {
            ctx,
            base: format!("https://{region}.posthog.com/api"),
        })
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.ctx
            .http
            .get(&format!("{}{path}", self.base), query)
            .map_err(with_key_hint)
    }

    /// The organization: the cursor's, the config's, or the only one the key
    /// sees.
    fn organization(&self, cursor: &Cursor) -> Result<String> {
        if !cursor.organization.is_empty() {
            return Ok(cursor.organization.clone());
        }

        if let Ok(id) = self.ctx.config("organization_id") {
            if !UUID.is_match(id) {
                return Err(Error::new(
                    Code::InvalidRequest,
                    format!("organization_id should be a PostHog organization id (a UUID), not {id:?}"),
                ));
            }

            return Ok(id.to_string());
        }

        let all: Page<Organization> = self.get("/organizations/", &[("limit", "100")])?;

        match all.results.as_slice() {
            [only] => Ok(only.id.clone()),
            [] => Err(Error::new(Code::PermissionDenied, "The key sees no PostHog organization").with_hint(KEY_HINT)),
            several => {
                let names: Vec<String> = several.iter().map(|o| format!("{} ({})", o.name, o.id)).collect();

                Err(Error::new(
                    Code::InvalidRequest,
                    format!(
                        "The key sees {} organizations; set organization_id to one of: {}",
                        several.len(),
                        names.join(", ")
                    ),
                ))
            }
        }
    }

    fn page<T: serde::de::DeserializeOwned>(&self, organization: &str, list: &str, offset: usize) -> Result<Page<T>> {
        let limit = PAGE_SIZE.to_string();
        let offset = offset.to_string();
        let path = format!("/organizations/{}/{list}/", escape(organization));

        self.get(&path, &[("limit", &limit), ("offset", &offset), ("order", "joined_at")])
    }

    fn members(&self, organization: &str, offset: usize) -> Result<Page<Member>> {
        self.page(organization, "members", offset)
    }

    fn invites(&self, organization: &str, offset: usize) -> Result<Page<Invite>> {
        let limit = PAGE_SIZE.to_string();
        let offset = offset.to_string();
        let path = format!("/organizations/{}/invites/", escape(organization));

        self.get(&path, &[("limit", &limit), ("offset", &offset)])
    }
}

/// Adds the key hint when PostHog refuses the key or a scope.
fn with_key_hint(err: Error) -> Error {
    if matches!(err.status, Some(401) | Some(403)) {
        return err.with_hint(KEY_HINT);
    }

    err
}

fn organization_resource(id: &str) -> ResourceRef {
    ResourceRef {
        kind: "organization".into(),
        external_id: id.to_string(),
        name: String::new(),
    }
}

/// The cursor for what comes after a page: more of this list, the next
/// list, or nothing.
fn next<T>(cursor: &Cursor, page: &Page<T>, then: Option<Phase>) -> Result<Vec<u8>> {
    if page.next.is_some() && !page.results.is_empty() {
        return encode_cursor(&Cursor {
            organization: cursor.organization.clone(),
            phase: cursor.phase,
            offset: cursor.offset + page.results.len(),
        });
    }

    match then {
        Some(phase) => encode_cursor(&Cursor {
            organization: cursor.organization.clone(),
            phase,
            offset: 0,
        }),
        None => Ok(Vec::new()),
    }
}

impl Member {
    fn account(&self) -> Account {
        let name = format!("{} {}", self.user.first_name, self.user.last_name);

        Account {
            external_id: self.id.clone(),
            email: self.user.email.clone(),
            handle: String::new(),
            display_name: name.trim().to_string(),
            status: AccountStatus::Active as i32,
            personal: false,
        }
    }

    fn reference(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.user.email.clone(),
            handle: String::new(),
        }
    }
}

impl Invite {
    fn account(&self) -> Account {
        Account {
            external_id: self.id.clone(),
            email: self.target_email.clone(),
            handle: String::new(),
            display_name: self.first_name.clone(),
            status: AccountStatus::Invited as i32,
            personal: false,
        }
    }

    fn reference(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.target_email.clone(),
            handle: String::new(),
        }
    }
}

impl Connector for PostHog {
    /// Members, then invitations that haven't expired.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        let c = Connection::new(ctx)?;
        let mut cursor: Cursor = decode_cursor(cursor)?;

        cursor.organization = c.organization(&cursor)?;

        if cursor.phase == Phase::Members {
            let page = c.members(&cursor.organization, cursor.offset)?;

            return Ok(AccountsPage {
                accounts: page.results.iter().map(Member::account).collect(),
                next_cursor: next(&cursor, &page, Some(Phase::Invites))?,
            });
        }

        let page = c.invites(&cursor.organization, cursor.offset)?;

        Ok(AccountsPage {
            accounts: page
                .results
                .iter()
                .filter(|i| !i.is_expired)
                .map(Invite::account)
                .collect(),
            next_cursor: next(&cursor, &page, None)?,
        })
    }

    /// Each member's level in the organization, each live invitation's, then
    /// each member's access to projects, other than an organization admin's.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        let c = Connection::new(ctx)?;
        let mut cursor: Cursor = decode_cursor(cursor)?;

        cursor.organization = c.organization(&cursor)?;

        let organization = organization_resource(&cursor.organization);

        match cursor.phase {
            Phase::Members => {
                let page = c.members(&cursor.organization, cursor.offset)?;

                let grants = page
                    .results
                    .iter()
                    .map(|m| Grant {
                        account: Some(m.reference()),
                        resource: Some(organization.clone()),
                        role: level_name(m.level),
                        state: GrantState::Active as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: next(&cursor, &page, Some(Phase::Invites))?,
                })
            }
            Phase::Invites => {
                let page = c.invites(&cursor.organization, cursor.offset)?;

                let grants = page
                    .results
                    .iter()
                    .filter(|i| !i.is_expired)
                    .map(|i| Grant {
                        account: Some(i.reference()),
                        resource: Some(organization.clone()),
                        role: level_name(i.level),
                        state: GrantState::Pending as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: next(&cursor, &page, Some(Phase::Projects))?,
                })
            }
            Phase::Projects => {
                let path = format!(
                    "/organizations/{}/members/project_access/",
                    escape(&cursor.organization)
                );
                let access: ProjectAccess = c.get(&path, &[])?;

                let mut grants = Vec::new();

                for member in &access.results {
                    for p in &member.projects {
                        let bypass = p.resolved.as_ref().is_some_and(|r| r.source == "org_admin");

                        if p.access_level == "none" || bypass {
                            continue;
                        }

                        grants.push(Grant {
                            account: Some(AccountRef {
                                external_id: member.organization_membership_id.clone(),
                                email: String::new(),
                                handle: String::new(),
                            }),
                            resource: Some(ResourceRef {
                                kind: "project".into(),
                                external_id: p.team_id.to_string(),
                                name: p.team_name.clone(),
                            }),
                            role: p.access_level.clone(),
                            state: GrantState::Active as i32,
                            expires_at: None,
                        });
                    }
                }

                Ok(GrantsPage {
                    grants,
                    next_cursor: Vec::new(),
                })
            }
        }
    }
}
