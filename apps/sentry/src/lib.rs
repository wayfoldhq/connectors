//! Sentry organization members, their roles, and their teams, through
//! Sentry's regular API (<https://docs.sentry.io/api/>), checked against its
//! OpenAPI schema (github.com/getsentry/sentry-api-schema) on 2026-12-10.
//! For SCIM, see `sentry-scim`.
//!
//! Quirks that shape this connector:
//! - US and EU are separate hosts (us.sentry.io, de.sentry.io); the
//!   connection's `region` picks one: us, or eu (also de).
//! - Pages are in the `Link` header, not the body: `rel="next"` with
//!   `results="true"` while there is more, and the next `cursor`.
//! - The members list includes invitations (`pending`), expired ones
//!   (`expired`), and requests to join, which aren't access.
//! - A team member's `teamRole` is null when it's the lowest their
//!   organization role gives: admin for an admin, contributor otherwise.
//! - Owners and managers reach every team as admin; the manifest's
//!   `inherits` says so, so their team memberships aren't grants of their
//!   own.

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Answer, Code, Connector, Ctx, Error, Grant, GrantState,
    GrantsPage, ResourceRef, Result, decode_cursor, encode_cursor, escape,
};

const KEY_HINT: &str = "Use an auth token with member:read, team:read and org:read: a personal token (User settings → Personal Tokens) or an internal integration's token.";

/// Owners and managers reach every team; their team memberships come with
/// the role.
const GLOBAL_ROLES: &[&str] = &["owner", "manager"];

static SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,49}$").unwrap());

pub struct Sentry;

wayfold_connector::export!(Sentry);

/// Where a list is: which one, and Sentry's cursor in it.
#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    #[serde(default)]
    phase: Phase,

    #[serde(default, skip_serializing_if = "String::is_empty")]
    cursor: String,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Members,
    Teams,
}

#[derive(Deserialize)]
struct Member {
    id: String,

    #[serde(default)]
    email: String,

    #[serde(default)]
    name: String,

    #[serde(default)]
    user: Option<User>,

    #[serde(default, rename = "orgRole")]
    org_role: String,

    #[serde(default)]
    pending: bool,

    #[serde(default)]
    expired: bool,

    #[serde(default, rename = "inviteStatus")]
    invite_status: Option<String>,

    /// Only in a team's member list.
    #[serde(default, rename = "teamRole")]
    team_role: Option<String>,
}

#[derive(Deserialize)]
struct User {
    #[serde(default = "yes", rename = "isActive")]
    is_active: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Team {
    id: String,
    slug: String,

    #[serde(default)]
    name: String,
}

impl Member {
    /// A request to join, or to be invited, is waiting for an admin: no
    /// access yet. An expired invitation is none either.
    fn counts(&self) -> bool {
        let approved = self.invite_status.as_deref().is_none_or(|s| s == "approved");

        approved && !(self.pending && self.expired)
    }

    fn account(&self) -> Account {
        let status = if self.pending {
            AccountStatus::Invited
        } else if self.user.as_ref().is_some_and(|u| !u.is_active) {
            AccountStatus::Suspended
        } else {
            AccountStatus::Active
        };

        // Sentry names someone without an account by their email.
        let name = if self.name == self.email {
            String::new()
        } else {
            self.name.clone()
        };

        Account {
            external_id: self.id.clone(),
            email: self.email.clone(),
            handle: String::new(),
            display_name: name,
            status: status as i32,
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

    fn state(&self) -> i32 {
        if self.pending {
            GrantState::Pending as i32
        } else {
            GrantState::Active as i32
        }
    }

    /// The team role, or the lowest one the organization role gives.
    fn team_role(&self) -> String {
        match self.team_role.as_deref() {
            Some(role) if !role.is_empty() => role.to_string(),
            _ if self.org_role == "admin" => "admin".into(),
            _ => "contributor".into(),
        }
    }
}

/// The next page's cursor from a `Link` header, or empty when there is no
/// more. Sentry always sends a next link; `results="false"` says it's empty.
fn next_cursor(link: Option<&str>) -> String {
    let Some(link) = link else {
        return String::new();
    };

    for part in link.split(',') {
        if !part.contains("rel=\"next\"") || !part.contains("results=\"true\"") {
            continue;
        }

        for attribute in part.split(';') {
            if let Some(value) = attribute.trim().strip_prefix("cursor=") {
                return value.trim_matches('"').to_string();
            }
        }
    }

    String::new()
}

/// One call's view of the connection.
struct Connection<'a> {
    ctx: &'a Ctx,
    base: String,
    organization: String,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        // Sentry's EU region is de.sentry.io; people call it eu.
        let region = match ctx.config("region").unwrap_or("us") {
            "us" => "us",
            "eu" | "de" => "de",
            other => {
                return Err(Error::new(
                    Code::InvalidRequest,
                    format!("region should be us or eu, not {other:?}"),
                ));
            }
        };

        let organization = ctx.config("organization_slug")?;

        if !SLUG.is_match(organization) {
            return Err(Error::new(
                Code::InvalidRequest,
                format!(
                    "organization_slug should be your Sentry organization's slug, such as acme, not {organization:?}"
                ),
            ));
        }

        Ok(Connection {
            ctx,
            base: format!("https://{region}.sentry.io/api/0"),
            organization: escape(organization),
        })
    }

    /// One page of a list, and the cursor of the next.
    fn page<T: DeserializeOwned>(&self, path: &str, cursor: &str) -> Result<(Vec<T>, String)> {
        let url = format!("{}{path}", self.base);
        let answer: Answer<Vec<T>> = self
            .ctx
            .http
            .get_answer(&url, &[("per_page", "100"), ("cursor", cursor)])
            .map_err(with_key_hint)?;

        let next = next_cursor(answer.header("link"));

        Ok((answer.body, next))
    }

    fn members(&self, cursor: &str) -> Result<(Vec<Member>, String)> {
        self.page(&format!("/organizations/{}/members/", self.organization), cursor)
    }

    fn teams(&self, cursor: &str) -> Result<(Vec<Team>, String)> {
        // detailed=0 leaves out each team's projects and their stats.
        self.page(
            &format!("/organizations/{}/teams/?detailed=0", self.organization),
            cursor,
        )
    }

    /// Everyone in a team, every page.
    fn team_members(&self, team: &Team) -> Result<Vec<Member>> {
        let path = format!("/teams/{}/{}/members/", self.organization, escape(&team.slug));
        let mut all = Vec::new();
        let mut cursor = String::new();
        let mut seen: Vec<String> = Vec::new();

        loop {
            let (members, next) = self.page::<Member>(&path, &cursor)?;

            all.extend(members);

            if next.is_empty() {
                return Ok(all);
            }

            if seen.contains(&next) {
                return Err(Error::new(
                    Code::Upstream,
                    "Sentry returned the same team members cursor twice",
                ));
            }

            seen.push(next.clone());
            cursor = next;
        }
    }
}

/// Adds the key hint when Sentry refuses the token or a scope.
fn with_key_hint(err: Error) -> Error {
    if matches!(err.status, Some(401) | Some(403)) {
        return err.with_hint(KEY_HINT);
    }

    err
}

fn after(phase: Phase, next: String, then: Option<Phase>) -> Result<Vec<u8>> {
    if !next.is_empty() {
        return encode_cursor(&Cursor { phase, cursor: next });
    }

    match then {
        Some(phase) => encode_cursor(&Cursor {
            phase,
            cursor: String::new(),
        }),
        None => Ok(Vec::new()),
    }
}

impl Connector for Sentry {
    /// Members and live invitations.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        let c = Connection::new(ctx)?;
        let cursor: Cursor = decode_cursor(cursor)?;
        let (members, next) = c.members(&cursor.cursor)?;

        Ok(AccountsPage {
            accounts: members.iter().filter(|m| m.counts()).map(Member::account).collect(),
            next_cursor: after(Phase::Members, next, None)?,
        })
    }

    /// Each member's organization role, then each team's members with their
    /// team role, other than owners' and managers'.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        let c = Connection::new(ctx)?;
        let cursor: Cursor = decode_cursor(cursor)?;

        if cursor.phase == Phase::Members {
            let (members, next) = c.members(&cursor.cursor)?;
            let organization = ResourceRef {
                kind: "organization".into(),
                external_id: ctx.config("organization_slug")?.to_string(),
                name: String::new(),
            };

            let grants = members
                .iter()
                .filter(|m| m.counts())
                .map(|m| Grant {
                    account: Some(m.reference()),
                    resource: Some(organization.clone()),
                    role: m.org_role.clone(),
                    state: m.state(),
                    expires_at: None,
                })
                .collect();

            return Ok(GrantsPage {
                grants,
                next_cursor: after(Phase::Members, next, Some(Phase::Teams))?,
            });
        }

        let (teams, next) = c.teams(&cursor.cursor)?;
        let mut grants = Vec::new();

        for team in &teams {
            let resource = ResourceRef {
                kind: "team".into(),
                external_id: team.id.clone(),
                name: if team.name.is_empty() {
                    team.slug.clone()
                } else {
                    team.name.clone()
                },
            };

            for m in c.team_members(team)? {
                if !m.counts() || GLOBAL_ROLES.contains(&m.org_role.as_str()) {
                    continue;
                }

                grants.push(Grant {
                    account: Some(m.reference()),
                    resource: Some(resource.clone()),
                    role: m.team_role(),
                    state: m.state(),
                    expires_at: None,
                });
            }
        }

        Ok(GrantsPage {
            grants,
            next_cursor: after(Phase::Teams, next, None)?,
        })
    }
}
