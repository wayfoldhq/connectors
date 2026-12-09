//! GitHub organization membership, teams and repository collaborators,
//! through a GitHub App installed on the organization.
//! API: <https://docs.github.com/en/rest> (2022-11-28).
//!
//! Quirks that shape this connector:
//! - Accounts are personal: Wayfold invites, never creates. They are known by
//!   id and login (username); the member list carries no email.
//! - Emails come only from places the organization controls: single sign-on
//!   (SAML name id) and verified domains. Never a user's public email.
//! - Inviting by email works, but GitHub doesn't say which account accepted.
//!   Once the invitation is gone and didn't fail, it was accepted; linking the
//!   account (`wayfold people link`) makes later steps exact.
//! - Teams and repositories need the login: they can't be granted by email.
//! - Repository access lists only direct collaborators and their invitations,
//!   not access through teams or the organization's base permission.
//! - Repository levels are named read/write in responses, pull/push in requests.

mod emails;
mod list;
mod org;
mod repos;
mod teams;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantsPage,
    Http, Query, ResourceRef, Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, WhoAmIResponse,
    escape,
};

const BASE_URL: &str = "https://api.github.com";

const HEADERS: &[(&str, &str)] = &[
    ("accept", "application/vnd.github+json"),
    ("x-github-api-version", "2022-11-28"),
];

const PAGE_SIZE: usize = 100;
const MAX_PAGES: u32 = 100;

/// An email invitation's account, until someone accepts it.
const INVITATION: &str = "invitation:";

const LINK_HINT: &str = "Link their GitHub account once: wayfold people link <person> github:<username>. Then retry.";

static ORGANIZATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$").unwrap());
static INSTALLATION_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{1,20}$").unwrap());

pub struct GitHub;

wayfold_connector::export!(GitHub);

#[derive(Deserialize, Clone)]
pub(crate) struct User {
    id: u64,
    login: String,
}

/// One call's view of the connection: the organization it manages, and the
/// API client with GitHub's headers.
struct Connection<'a> {
    ctx: &'a Ctx,
    org: String,
    api: Http,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let org = ctx.config("organization")?;

        if !ORGANIZATION.is_match(org) {
            let message = format!("organization should be a GitHub organization login like acme-inc, not {org:?}");

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let installation = ctx.config("installation_id")?;

        if !INSTALLATION_ID.is_match(installation) {
            let message = format!("installation_id should be the GitHub App installation id, not {installation:?}");

            return Err(Error::new(Code::InvalidRequest, message));
        }

        Ok(Connection {
            ctx,
            org: org.to_string(),
            api: ctx.http.with_headers(HEADERS),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{BASE_URL}{path}")
    }

    fn org_url(&self, path: &str) -> String {
        format!("{BASE_URL}/orgs/{}{path}", escape(&self.org))
    }

    fn repo_url(&self, repo: &str, path: &str) -> String {
        format!("{BASE_URL}/repos/{}/{}{path}", escape(&self.org), escape(repo))
    }

    fn organization(&self) -> ResourceRef {
        ResourceRef {
            kind: "organization".into(),
            external_id: self.org.clone(),
            name: String::new(),
        }
    }

    /// One page of a list (`page`/`per_page`).
    fn page<T: DeserializeOwned>(&self, url: &str, query: Query, page: u32) -> Result<Vec<T>> {
        let page = page.to_string();
        let per_page = PAGE_SIZE.to_string();

        let mut all: Vec<(&str, &str)> = query.to_vec();
        all.push(("per_page", &per_page));
        all.push(("page", &page));

        self.api.get(url, &all)
    }

    /// Every item of a list.
    fn all_pages<T: DeserializeOwned>(&self, url: &str, query: Query) -> Result<Vec<T>> {
        let mut items = Vec::new();

        for page in 1..=MAX_PAGES {
            let batch: Vec<T> = self.page(url, query, page)?;
            let last = batch.len() < PAGE_SIZE;

            items.extend(batch);

            if last {
                return Ok(items);
            }
        }

        Err(too_long(url))
    }

    /// The first item of a list that `wanted` accepts, reading no further
    /// pages than it takes.
    fn find_in_pages<T: DeserializeOwned>(
        &self,
        url: &str,
        query: Query,
        wanted: impl Fn(&T) -> bool,
    ) -> Result<Option<T>> {
        for page in 1..=MAX_PAGES {
            let batch: Vec<T> = self.page(url, query, page)?;
            let last = batch.len() < PAGE_SIZE;

            if let Some(found) = batch.into_iter().find(|item| wanted(item)) {
                return Ok(Some(found));
            }

            if last {
                return Ok(None);
            }
        }

        Err(too_long(url))
    }

    /// The account's login: given, looked up by user id, or by an email the
    /// organization vouches for.
    fn login_of(&self, account: &AccountRef) -> Result<Option<String>> {
        if !account.handle.is_empty() {
            return Ok(Some(account.handle.trim_start_matches('@').to_string()));
        }

        if is_user_id(&account.external_id) {
            let url = self.url(&format!("/user/{}", account.external_id));
            let user: Option<User> = self.api.find(&url, &[])?;

            if let Some(user) = user {
                return Ok(Some(user.login));
            }
        }

        if account.email.is_empty() {
            return Ok(None);
        }

        Ok(self.vouched_emails().login_for(&account.email))
    }

    /// The login, or a task for a person to link the account.
    fn require_login(&self, account: &AccountRef, doing: &str) -> Result<String> {
        if let Some(login) = self.login_of(account)? {
            return Ok(login);
        }

        let who = if account.email.is_empty() {
            "this person"
        } else {
            &account.email
        };
        let message = format!("{doing} needs their GitHub username, and {who} isn't linked to one");

        Err(Error::new(Code::Unsupported, message).with_hint(LINK_HINT))
    }
}

fn too_long(url: &str) -> Error {
    let limit = MAX_PAGES as usize * PAGE_SIZE;

    Error::new(Code::Upstream, format!("{url} has more than {limit} items"))
}

fn is_user_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn lower(s: &str) -> String {
    s.trim().to_lowercase()
}

/// The levels each kind of resource has, least access first.
fn levels(kind: &str) -> &'static [&'static str] {
    match kind {
        "organization" => &["member", "admin"],
        "team" => &["member", "maintainer"],
        "repository" => &["read", "triage", "write", "maintain", "admin"],
        _ => &[],
    }
}

fn check_level(resource: &ResourceRef, role: &str) -> Result<()> {
    let levels = levels(&resource.kind);

    if levels.contains(&role) {
        return Ok(());
    }

    let mut names: Vec<&str> = levels.to_vec();
    names.reverse();

    let message = format!(
        "A GitHub {} has no level {role:?}; use one of {}",
        resource.kind,
        names.join(", ")
    );

    Err(Error::new(Code::InvalidRequest, message))
}

/// Whether what was observed is what was expected.
fn matches(observed: &Option<Grant>, want: &Grant, expectation: Expectation) -> VerifyResponse {
    let matches = match expectation {
        Expectation::Absent => observed.is_none(),
        _ => observed.as_ref().is_some_and(|g| g.role == want.role),
    };

    VerifyResponse {
        matches,
        observed: observed.clone(),
    }
}

fn kind_of(grant: &Grant) -> &str {
    grant.resource.as_ref().map(|r| r.kind.as_str()).unwrap_or_default()
}

impl Connector for GitHub {
    /// The organization and its teams. Repository collaborators would mean
    /// reading every repository.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Connection::new(ctx)?.list_grants(cursor)
    }

    /// Members, then invitations not yet accepted.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Connection::new(ctx)?.list_accounts(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let c = Connection::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();
        let resource = want.resource.clone().unwrap_or_default();

        check_level(&resource, &want.role)?;

        match resource.kind.as_str() {
            "organization" => c.grant_org(&want),
            "team" => c.grant_team(&want),
            _ => c.grant_repo(&want),
        }
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let c = Connection::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();

        match kind_of(&grant) {
            "organization" => c.revoke_org(&grant),
            "team" => c.revoke_team(&grant),
            _ => c.revoke_repo(&grant),
        }
    }

    /// Targeted: one membership, one team, or one repository's direct access.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let c = Connection::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();
        let expectation = req.expectation();

        let observed = match kind_of(&want) {
            "organization" => c.observe_org(&want, expectation)?,
            "team" => c.observe_team(&want)?,
            _ => c.observe_repo(&want)?,
        };

        Ok(matches(&observed, &want, expectation))
    }

    /// An installation token belongs to the App, not to a person.
    fn who_am_i(&self, _ctx: &Ctx) -> Result<WhoAmIResponse> {
        Ok(WhoAmIResponse {
            account: None,
            personal: false,
        })
    }
}
