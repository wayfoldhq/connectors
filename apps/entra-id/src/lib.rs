//! Microsoft Entra ID through Microsoft Graph v1.0 (verified against
//! learn.microsoft.com on 2026-10-17).
//!
//! Two kinds of access:
//! - `tenant` / role `user`: the account can sign in. Revoking disables the
//!   account and revokes its sessions. Granting re-enables an existing account;
//!   creating users is out of scope.
//! - `group` / role `member`: direct membership of a security or Microsoft 365
//!   group. Dynamic, on-premises-synced, mail-enabled security, distribution
//!   and role-assignable groups are read-only here.
//!
//! Discovery reports third-party apps (not Microsoft's, not the tenant's own)
//! seen through delegated consents, SSO assignments and application
//! permissions. These need no premium license.
//!
//! Auth is `app_install`: the host adds the Graph token outside the plugin.

mod access;
mod discovery;
mod list;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, GrantRequest, GrantResponse, GrantsPage, Query, ResourceRef,
    Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, pb,
};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

const USER_SELECT: &str = "id,userPrincipalName,mail,displayName,accountEnabled,userType,externalUserState";
const GROUP_SELECT: &str =
    "id,displayName,groupTypes,mailEnabled,securityEnabled,onPremisesSyncEnabled,isAssignableToRole";

static TENANT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap());

pub struct EntraId;

wayfold_connector::export!(EntraId);

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct User {
    id: String,
    user_principal_name: Option<String>,
    mail: Option<String>,
    display_name: Option<String>,
    account_enabled: Option<bool>,
    external_user_state: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Group {
    id: String,
    display_name: Option<String>,
    group_types: Option<Vec<String>>,
    mail_enabled: Option<bool>,
    on_premises_sync_enabled: Option<bool>,
    is_assignable_to_role: Option<bool>,
}

/// A group member. Members can also be devices, service principals or
/// nested groups; only users count.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Member {
    #[serde(rename = "@odata.type")]
    odata_type: Option<String>,
    id: String,
    user_principal_name: Option<String>,
    mail: Option<String>,
}

impl Member {
    fn is_user(&self) -> bool {
        match self.odata_type.as_deref() {
            None | Some("") => true,
            Some(kind) => kind == "#microsoft.graph.user",
        }
    }
}

/// One page of a Graph collection.
#[derive(Deserialize)]
struct Page<T> {
    value: Vec<T>,

    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

/// Where a Graph list has got to: the URL of the page to read, and the
/// nextLinks already followed, so a server that loops is caught.
#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Pager {
    url: String,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seen: Vec<String>,
}

impl Pager {
    fn new(url: impl Into<String>) -> Pager {
        Pager {
            url: url.into(),
            seen: Vec::new(),
        }
    }
}

/// One call's view of the connection: the tenant it manages, and the API.
pub(crate) struct Connection<'a> {
    ctx: &'a Ctx,
    tenant_id: String,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let tenant_id = ctx.config("tenant_id")?;

        if !TENANT_ID.is_match(tenant_id) {
            let message = format!("tenant_id should be the directory (tenant) ID, a GUID, not {tenant_id:?}");

            return Err(Error::new(Code::InvalidRequest, message));
        }

        Ok(Connection {
            ctx,
            tenant_id: tenant_id.to_string(),
        })
    }

    fn tenant(&self) -> ResourceRef {
        ResourceRef {
            kind: "tenant".into(),
            external_id: self.tenant_id.clone(),
            name: String::new(),
        }
    }

    /// One page of a list, and the pager for the next one, if any.
    fn page<T: DeserializeOwned>(&self, pager: &Pager) -> Result<(Vec<T>, Option<Pager>)> {
        let page: Page<T> = self.ctx.http.get(&pager.url, &[])?;

        let Some(next) = page.next_link.filter(|link| !link.is_empty()) else {
            return Ok((page.value, None));
        };

        if pager.seen.contains(&next) {
            return Err(Error::new(Code::Upstream, "Graph returned the same nextLink twice"));
        }

        let mut seen = pager.seen.clone();
        seen.push(next.clone());

        Ok((page.value, Some(Pager { url: next, seen })))
    }

    /// Follows @odata.nextLink until the last page, calling `each` for every
    /// item. Items of a page are handled before the next page is read.
    fn each<T: DeserializeOwned>(&self, url: &str, mut each: impl FnMut(T) -> Result<()>) -> Result<()> {
        let mut pager = Pager::new(url);

        loop {
            let (items, next) = self.page(&pager)?;

            for item in items {
                each(item)?;
            }

            let Some(next) = next else {
                return Ok(());
            };

            pager = next;
        }
    }

    fn get<T: DeserializeOwned>(&self, url: &str, query: Query) -> Result<T> {
        self.ctx.http.get(url, query)
    }
}

/// The trimmed, lower-cased value, or `None` when there's nothing left.
fn lower(s: Option<&str>) -> Option<String> {
    let s = s?.trim().to_lowercase();

    if s.is_empty() {
        return None;
    }

    Some(s)
}

/// The mail, else the sign-in name unless it is a guest's `#EXT#` one.
fn user_email(mail: Option<&str>, upn: Option<&str>) -> Option<String> {
    if let Some(mail) = lower(mail) {
        return Some(mail);
    }

    if upn.is_some_and(|upn| upn.contains("#EXT#")) {
        return None;
    }

    lower(upn)
}

fn account_ref(id: &str, mail: Option<&str>, upn: Option<&str>) -> AccountRef {
    AccountRef {
        external_id: id.to_string(),
        email: user_email(mail, upn).unwrap_or_default(),
        handle: upn.unwrap_or_default().to_string(),
    }
}

fn user_ref(u: &User) -> AccountRef {
    account_ref(&u.id, u.mail.as_deref(), u.user_principal_name.as_deref())
}

fn member_ref(m: &Member) -> AccountRef {
    account_ref(&m.id, m.mail.as_deref(), m.user_principal_name.as_deref())
}

fn group_resource(id: &str, display_name: Option<&str>) -> ResourceRef {
    ResourceRef {
        kind: "group".into(),
        external_id: id.to_string(),
        name: display_name.unwrap_or_default().to_string(),
    }
}

/// An OData string literal: quotes doubled.
fn odata_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Which kind of access a grant is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tenant,
    Group,
}

impl Connection<'_> {
    fn assert_resource(&self, resource: Option<&ResourceRef>, role: &str) -> Result<Kind> {
        let resource = resource.cloned().unwrap_or_default();

        if resource.kind == "tenant" {
            if resource.external_id != self.tenant_id {
                let message = format!(
                    "This connection manages tenant {}, not {}",
                    self.tenant_id, resource.external_id
                );

                return Err(Error::new(Code::InvalidRequest, message));
            }

            if role != "user" {
                return Err(Error::new(
                    Code::InvalidRequest,
                    format!("The tenant role is \"user\", not \"{role}\""),
                ));
            }

            return Ok(Kind::Tenant);
        }

        if resource.kind == "group" {
            if role != "member" {
                return Err(Error::new(
                    Code::InvalidRequest,
                    format!("The group role is \"member\", not \"{role}\""),
                ));
            }

            return Ok(Kind::Group);
        }

        Err(Error::new(
            Code::InvalidRequest,
            format!("Unknown resource kind \"{}\"", resource.kind),
        ))
    }
}

impl Connector for EntraId {
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Connection::new(ctx)?.list_accounts(cursor)
    }

    /// Sign-in access of every enabled user, then the members of every group.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Connection::new(ctx)?.list_grants(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let c = Connection::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();

        match c.assert_resource(want.resource.as_ref(), &want.role)? {
            Kind::Tenant => c.grant_tenant(&want),
            Kind::Group => c.grant_group(&want),
        }
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let c = Connection::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();

        match c.assert_resource(grant.resource.as_ref(), &grant.role)? {
            Kind::Tenant => c.revoke_tenant(&grant),
            Kind::Group => c.revoke_group(&grant),
        }
    }

    /// Reads one user or one group instead of re-listing the directory.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        Connection::new(ctx)?.verify(req)
    }

    /// Entra has no dates for these signals in v1.0 without P1 sign-in
    /// logs, so `since` is ignored.
    fn list_discovered_apps(
        &self,
        ctx: &Ctx,
        _since: Option<&wayfold_connector::prost_types::Timestamp>,
        cursor: &[u8],
    ) -> Result<pb::DiscoveredAppsPage> {
        Connection::new(ctx)?.discover(cursor, discovery::APPS_PER_PAGE)
    }
}
