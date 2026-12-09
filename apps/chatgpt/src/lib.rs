//! ChatGPT Enterprise / Edu workspace through the ChatGPT Admin API
//! (chatgpt.com/public/admin/api-reference, spec v2.5.39, read 2026-10-17).
//! ChatGPT Business has no Admin API.
//!
//! - `workspace` / member | admin | owner | analytics_viewer
//! - `group` / member: a workspace group
//!
//! Members and groups managed by the customer's IdP (SCIM) answer 409
//! `scim_managed_resource`; those changes belong in the IdP.
//!
//! Other quirks that shape this connector:
//! - Users and invites page with `limit` + `after` (`has_more` / `last_id`),
//!   at most 1000 a page; groups page with `cursor`.
//! - `GET /users?email=` is an exact match and can't be combined with `after`.
//! - A pending invitation's role can't be changed.

mod groups;
mod list;
mod workspace;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantsPage,
    Query, ResourceRef, Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, escape,
};

const BASE_URL: &str = "https://api.chatgpt.com/v1/manage/workspaces";

/// Users, invites and a group's members.
const PAGE_SIZE: &str = "1000";

/// Groups.
const GROUPS_PAGE_SIZE: &str = "100";

/// How many pages a lookup reads before giving up, as the TypeScript
/// connector did.
const MAX_PAGES: usize = 10_000;

const ROLES: &[&str] = &["member", "admin", "owner", "analytics_viewer"];

static WORKSPACE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-fA-F-]{36}$").unwrap());
static SCIM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)scim").unwrap());

pub struct ChatGpt;

wayfold_connector::export!(ChatGpt);

#[derive(Deserialize, Clone)]
pub(crate) struct User {
    id: String,
    email: String,
    role: String,
    name: Option<String>,
}

/// A group's member: email and role may be missing.
#[derive(Deserialize, Clone)]
pub(crate) struct GroupMember {
    id: String,
    email: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Invite {
    id: String,
    email: String,
    role: String,
}

#[derive(Deserialize, Serialize, Clone)]
pub(crate) struct Group {
    id: String,
    name: Option<String>,
}

/// One page of a list paged with `after`.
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

/// A list that isn't paged.
#[derive(Deserialize)]
pub(crate) struct List<T> {
    data: Vec<T>,
}

/// One call's view of the connection: the workspace it manages.
pub(crate) struct Api<'a> {
    ctx: &'a Ctx,
    workspace_id: String,
}

impl<'a> Api<'a> {
    fn new(ctx: &'a Ctx) -> Result<Api<'a>> {
        let workspace_id = ctx.config("workspace_id")?;

        if !WORKSPACE_ID.is_match(workspace_id) {
            let message =
                format!("Invalid connection config: workspace_id should be a workspace UUID, not {workspace_id:?}");

            return Err(Error::new(Code::InvalidRequest, message));
        }

        Ok(Api {
            ctx,
            workspace_id: workspace_id.to_string(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{BASE_URL}/{}{path}", escape(&self.workspace_id))
    }

    fn workspace(&self) -> ResourceRef {
        ResourceRef {
            kind: "workspace".into(),
            external_id: self.workspace_id.clone(),
            name: "ChatGPT workspace".into(),
        }
    }

    /// One page of a list paged with `after` (empty for the first page).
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

    /// The workspace member, by email, or by user id when there's no email.
    fn find_user(&self, account: &AccountRef) -> Result<Option<User>> {
        let email = lower(&account.email);

        if email.is_empty() && !account.external_id.is_empty() {
            let url = self.url(&format!("/users/{}", escape(&account.external_id)));

            return self.ctx.http.find(&url, &[]);
        }

        // `email` is an exact match and can't be combined with `after`.
        let email = email_of(account)?;
        let res: List<User> = self.ctx.http.get(&self.url("/users"), &[("email", &email)])?;

        Ok(res.data.into_iter().find(|u| lower(&u.email) == email))
    }

    fn find_pending_invite(&self, email: &str) -> Result<Option<Invite>> {
        self.find_in_pages("/invites", &[("status", "pending")], |i: &Invite| {
            lower(&i.email) == email
        })
    }

    /// Checks that a workspace grant names this connection's workspace.
    fn kind_of(&self, grant: &Grant) -> Result<Kind> {
        let resource = grant.resource.clone().unwrap_or_default();

        match resource.kind.as_str() {
            "workspace" if resource.external_id != self.workspace_id => {
                let message = format!("This connection manages workspace {}", self.workspace_id);

                Err(Error::new(Code::InvalidRequest, message))
            }
            "workspace" => Ok(Kind::Workspace),
            "group" => Ok(Kind::Group),
            kind => Err(Error::new(
                Code::InvalidRequest,
                format!("Unknown resource kind {kind:?}"),
            )),
        }
    }
}

#[derive(PartialEq)]
enum Kind {
    Workspace,
    Group,
}

/// 409 `scim_managed_resource` → the IdP owns this change. Like the
/// TypeScript connector, this looks for "scim" anywhere in the response body.
pub(crate) fn scim_managed<T>(result: Result<T>) -> Result<T> {
    let Err(err) = result else {
        return result;
    };

    let detail = err.body.as_ref().map(|b| b.to_string()).unwrap_or_default();

    if err.status != Some(409) || !SCIM.is_match(&detail) {
        return Err(err);
    }

    let message = "This member or group is managed by your identity provider (SCIM)";
    let hint = "Make this change in your identity provider; ChatGPT doesn't allow it through the API.";

    Err(Error::new(Code::Conflict, message).with_hint(hint))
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

pub(crate) fn user_ref(user: &User) -> AccountRef {
    AccountRef {
        external_id: user.id.clone(),
        email: lower(&user.email),
        ..Default::default()
    }
}

fn email_of(account: &AccountRef) -> Result<String> {
    let email = lower(&account.email);

    if email.is_empty() {
        return Err(Error::new(Code::InvalidRequest, "ChatGPT identifies people by email"));
    }

    Ok(email)
}

impl Connector for ChatGpt {
    /// Members, pending invitations, then every group's members.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Api::new(ctx)?.list_grants(cursor)
    }

    /// Members, then pending invitations of people who aren't members.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Api::new(ctx)?.list_accounts(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let api = Api::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();

        if api.kind_of(&want)? == Kind::Workspace {
            return api.grant_workspace(&want);
        }

        api.grant_group(&want)
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let api = Api::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();

        if api.kind_of(&grant)? == Kind::Workspace {
            return api.revoke_workspace(&grant);
        }

        api.revoke_group(&grant)
    }

    /// One user, one invite or one user's groups instead of re-listing
    /// everything.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let api = Api::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();

        let observed = if api.kind_of(&want)? == Kind::Workspace {
            api.observe_workspace(&want)?
        } else {
            api.observe_group(&want)?
        };

        let matches = if req.expectation() == Expectation::Present {
            observed.as_ref().is_some_and(|g| g.role == want.role)
        } else {
            observed.is_none()
        };

        Ok(VerifyResponse { matches, observed })
    }
}
