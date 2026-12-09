//! Neon organization membership and project sharing.
//! API: <https://neon.com/api_spec/release/v2.json> (verified 2026-10-17).
//!
//! Quirks that shape this connector:
//! - Member paths use the membership id (`member.id`), not `user_id`.
//! - Members carry only an email (no name); a single-member GET has no email.
//! - Invitations have no status and the list may include accepted ones, so
//!   "pending" means an invitation whose email is not a member.
//! - There is no API to cancel an invitation.
//! - Organization API keys cannot invite or remove; a personal admin key can.
//! - Projects can be shared with an email. There is no level, so the only
//!   access level for a project is "collaborator". A grant can name the
//!   project by id or by name.

mod org;
mod projects;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::Deserialize;
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, GrantRequest, GrantResponse, GrantsPage, ResourceRef,
    Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, WhoAmIResponse, escape,
};

const BASE_URL: &str = "https://console.neon.tech/api/v2";

const PAGE_SIZE: &str = "100";

/// The only access level for a shared project.
const PROJECT_LEVEL: &str = "collaborator";

const KEY_HINT: &str = "Inviting and removing members needs a personal API key of an organization admin. Organization API keys can only read and change roles.";

static ORG_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9-]{1,60}$").unwrap());
static PERSONAL_KEY_MESSAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)personal api key").unwrap());

pub struct Neon;

wayfold_connector::export!(Neon);

/// One call's view of the connection: the organization it manages, and the
/// API client.
struct Connection<'a> {
    ctx: &'a Ctx,
    org_id: String,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let org_id = ctx.config("org_id")?;

        if !ORG_ID.is_match(org_id) {
            let message =
                format!("org_id should be a Neon organization id like org-morning-bread-81040908, not {org_id:?}");

            return Err(Error::new(Code::InvalidRequest, message));
        }

        Ok(Connection {
            ctx,
            org_id: org_id.to_string(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{BASE_URL}{path}")
    }

    fn org_url(&self, path: &str) -> String {
        format!("{BASE_URL}/organizations/{}{path}", escape(&self.org_id))
    }

    fn organization(&self) -> ResourceRef {
        ResourceRef {
            kind: "organization".into(),
            external_id: self.org_id.clone(),
            name: String::new(),
        }
    }
}

/// Adds the key hint when Neon refuses an admin-only write. Neon says so
/// with 401 or 403, and for organization API keys with a 404 ("This endpoint
/// requires a personal API key").
fn with_key_hint(err: Error) -> Error {
    let refused = matches!(err.status, Some(401) | Some(403));
    let wrong_key = err.status == Some(404) && PERSONAL_KEY_MESSAGE.is_match(&err.message);

    if refused || wrong_key {
        return err.with_hint(KEY_HINT);
    }

    err
}

fn is_project(resource: Option<&ResourceRef>) -> bool {
    resource.is_some_and(|r| r.kind == "project")
}

impl Connector for Neon {
    /// The organization only: listing project shares would read every project.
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

        if is_project(want.resource.as_ref()) {
            return c.share_project(&want);
        }

        c.grant_org(&want)
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let c = Connection::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();

        if is_project(grant.resource.as_ref()) {
            return c.unshare_project(&grant);
        }

        c.revoke_org(&grant)
    }

    /// One project's shares, or the organization's members and invitations.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let c = Connection::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();

        if is_project(grant.resource.as_ref()) {
            return c.verify_project(&grant, req.expectation());
        }

        c.verify_org(&grant, req.expectation())
    }

    /// A personal API key acts as its user; an organization key as no one.
    fn who_am_i(&self, ctx: &Ctx) -> Result<WhoAmIResponse> {
        let c = Connection::new(ctx)?;

        #[derive(Deserialize)]
        struct Auth {
            auth_method: String,
        }

        #[derive(Deserialize)]
        struct Me {
            id: String,
            email: String,
        }

        let auth: Auth = c.ctx.http.get(&c.url("/auth"), &[])?;

        if auth.auth_method != "api_key_user" {
            return Ok(WhoAmIResponse {
                account: None,
                personal: false,
            });
        }

        let me: Me = c.ctx.http.get(&c.url("/users/me"), &[])?;
        let account = AccountRef {
            external_id: me.id,
            email: me.email,
            handle: String::new(),
        };

        Ok(WhoAmIResponse {
            account: Some(account),
            personal: true,
        })
    }
}
