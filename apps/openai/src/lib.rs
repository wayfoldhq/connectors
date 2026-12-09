//! OpenAI API Platform organization through the Admin API
//! (OpenAPI spec github.com/openai/openai-openapi, read 2026-10-17).
//!
//! - `organization` / owner | reader: membership. Invite, change role, remove.
//! - `project` / owner | member: project membership (org members only).
//!
//! Quirks that shape this connector:
//! - Lists page with `limit` + `after`, until `has_more` is false; `last_id`
//!   is the next `after`. Users can be filtered with `emails[]`.
//! - Invites have a `status` (pending, accepted, expired); only pending ones
//!   count as pending access.
//! - A pending invitation's role can't be changed.

mod list;
mod org;
mod projects;

#[cfg(test)]
mod tests;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantsPage,
    Query, ResourceRef, Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, escape,
};

const BASE_URL: &str = "https://api.openai.com/v1";

const PAGE_SIZE: &str = "100";

/// How many pages a lookup reads before giving up, as the TypeScript
/// connector did.
const MAX_PAGES: usize = 10_000;

const ORG_ROLES: &[&str] = &["owner", "reader"];
const PROJECT_ROLES: &[&str] = &["owner", "member"];

pub struct OpenAi;

wayfold_connector::export!(OpenAi);

#[derive(Deserialize, Clone)]
pub(crate) struct OrgUser {
    id: String,
    email: String,
    name: Option<String>,
    role: String,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Invite {
    id: String,
    email: String,
    role: String,
    status: String,
}

#[derive(Deserialize, Serialize, Clone)]
pub(crate) struct Project {
    id: String,
    name: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct ProjectUser {
    id: String,
    email: Option<String>,
    role: String,
}

/// One page of a list: `data`, and `has_more` / `last_id` for the next.
#[derive(Deserialize)]
pub(crate) struct Page<T> {
    data: Vec<T>,
    has_more: Option<bool>,
    last_id: Option<String>,
}

impl<T> Page<T> {
    /// The `after` of the next page, or `None` after the last.
    fn next(&self) -> Option<String> {
        if self.has_more != Some(true) {
            return None;
        }

        self.last_id.clone().filter(|id| !id.is_empty())
    }
}

/// One call's view of the connection.
pub(crate) struct Api<'a> {
    ctx: &'a Ctx,
}

impl Api<'_> {
    fn url(&self, path: &str) -> String {
        format!("{BASE_URL}{path}")
    }

    /// One page of a list, after `after` (empty for the first page).
    fn page<T: DeserializeOwned>(&self, path: &str, query: Query, after: &str) -> Result<Page<T>> {
        let mut all: Vec<(&str, &str)> = vec![("limit", PAGE_SIZE)];
        all.extend_from_slice(query);
        all.push(("after", after));

        self.ctx.http.get(&self.url(path), &all)
    }

    /// The first item of a list that `wanted` accepts, reading no further
    /// pages than it takes.
    fn find_in_pages<T: DeserializeOwned>(
        &self,
        path: &str,
        query: Query,
        wanted: impl Fn(&T) -> bool,
    ) -> Result<Option<T>> {
        let mut after = String::new();

        for _ in 0..MAX_PAGES {
            let page: Page<T> = self.page(path, query, &after)?;
            let next = page.next();

            if let Some(found) = page.data.into_iter().find(|item| wanted(item)) {
                return Ok(Some(found));
            }

            let Some(next) = next else {
                return Ok(None);
            };

            after = next;
        }

        Ok(None)
    }

    /// The organization member, by email, or by user id when there's no
    /// email.
    fn find_user(&self, account: &AccountRef) -> Result<Option<OrgUser>> {
        if account.email.is_empty() && !account.external_id.is_empty() {
            let url = self.url(&format!("/organization/users/{}", escape(&account.external_id)));

            return self.ctx.http.find(&url, &[]);
        }

        let email = email_of(account)?;

        self.find_in_pages("/organization/users", &[("emails[]", &email)], |u: &OrgUser| {
            lower(&u.email) == email
        })
    }

    fn find_pending_invite(&self, email: &str) -> Result<Option<Invite>> {
        self.find_in_pages("/organization/invites", &[], |i: &Invite| {
            i.status == "pending" && lower(&i.email) == email
        })
    }
}

pub(crate) fn lower(s: &str) -> String {
    s.trim().to_lowercase()
}

pub(crate) fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.to_string(),
        ..Default::default()
    }
}

pub(crate) fn org_resource() -> ResourceRef {
    ResourceRef {
        kind: "organization".into(),
        external_id: "openai".into(),
        name: "OpenAI organization".into(),
    }
}

pub(crate) fn project_resource(id: &str, name: Option<&str>) -> ResourceRef {
    ResourceRef {
        kind: "project".into(),
        external_id: id.to_string(),
        name: name.unwrap_or_default().to_string(),
    }
}

/// An account by user id, with its email when there is one.
pub(crate) fn user_ref(id: &str, email: Option<&str>) -> AccountRef {
    AccountRef {
        external_id: id.to_string(),
        email: email.map(lower).unwrap_or_default(),
        ..Default::default()
    }
}

fn email_of(account: &AccountRef) -> Result<String> {
    let email = lower(&account.email);

    if email.is_empty() {
        return Err(Error::new(Code::InvalidRequest, "OpenAI identifies people by email"));
    }

    Ok(email)
}

fn check(roles: &[&str], role: &str, what: &str) -> Result<()> {
    if roles.contains(&role) {
        return Ok(());
    }

    let message = format!("{what} role must be one of {}", roles.join(", "));

    Err(Error::new(Code::InvalidRequest, message))
}

#[derive(PartialEq)]
enum Kind {
    Organization,
    Project,
}

fn kind_of(grant: &Grant) -> Result<Kind> {
    let kind = grant.resource.as_ref().map(|r| r.kind.as_str()).unwrap_or_default();

    match kind {
        "organization" => Ok(Kind::Organization),
        "project" => Ok(Kind::Project),
        _ => Err(Error::new(
            Code::InvalidRequest,
            format!("Unknown resource kind {kind:?}"),
        )),
    }
}

impl Connector for OpenAi {
    /// Members, pending invitations, then every active project's members.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Api { ctx }.list_grants(cursor)
    }

    /// Members, then pending invitations of people who aren't members.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Api { ctx }.list_accounts(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let api = Api { ctx };
        let want = req.grant.clone().unwrap_or_default();

        if kind_of(&want)? == Kind::Organization {
            return api.grant_org(&want);
        }

        api.grant_project(&want)
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let api = Api { ctx };
        let grant = req.grant.clone().unwrap_or_default();

        if kind_of(&grant)? == Kind::Organization {
            return api.revoke_org(&grant);
        }

        api.revoke_project(&grant)
    }

    /// One user, one invite or one project membership instead of re-listing
    /// everything.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let api = Api { ctx };
        let want = req.grant.clone().unwrap_or_default();

        let observed = if kind_of(&want)? == Kind::Organization {
            api.observe_org(&want)?
        } else {
            api.observe_project(&want)?
        };

        let matches = if req.expectation() == Expectation::Present {
            observed.as_ref().is_some_and(|g| g.role == want.role)
        } else {
            observed.is_none()
        };

        Ok(VerifyResponse { matches, observed })
    }
}
